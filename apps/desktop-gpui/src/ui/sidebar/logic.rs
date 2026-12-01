//! The sidebar's pure rules: `threadSelectionStore.ts`, the drop planning and projection in
//! `Sidebar.logic.ts` and `Sidebar.drag.ts`, `packages/shared/src/pinOrderKey.ts` and
//! `planPinnedReorder` from `packages/client-runtime/src/state/threadSort.ts`.

use crate::i18n::{t_ctx, t_with};
use crate::i18n::t_jsx;
use crate::model::{Section, ThreadShell};
use std::collections::{HashMap, HashSet};

// ---- Order keys -------------------------------------------------------------------------------

const DIGITS: &[u8; 26] = b"abcdefghijklmnopqrstuvwxyz";
/// `LEADING_ORDER_TIER`: sorts before every plain key (`activeThreadSortKey`'s implied keys).
const TIER: &str = "0";

fn valid_key(key: &str) -> bool {
    let key = key.strip_prefix(TIER).unwrap_or(key);
    // A trailing minimum digit leaves no room before the key; generators never produce one.
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_lowercase()) && !key.ends_with('a')
}

fn digit_index(byte: u8) -> usize {
    (byte - b'a') as usize
}

/// `pinOrderMidpoint`: the digit string halfway between `a` and `b` read as fractions; an empty
/// `b` is the open upper bound.
fn midpoint(a: &str, b: &str) -> String {
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    if !b.is_empty() {
        let mut n = 0;
        while bb.get(n).is_some_and(|c| *c == ab.get(n).copied().unwrap_or(b'a')) {
            n += 1;
        }
        if n > 0 {
            return format!("{}{}", &b[..n], midpoint(&a[n.min(a.len())..], &b[n..]));
        }
    }
    let digit_a = ab.first().map_or(0, |c| digit_index(*c));
    let digit_b = bb.first().map_or(DIGITS.len(), |c| digit_index(*c));
    if digit_b - digit_a > 1 {
        return (DIGITS[(digit_a + digit_b).div_ceil(2)] as char).to_string();
    }
    if b.len() > 1 {
        return b[..1].to_owned();
    }
    format!(
        "{}{}",
        DIGITS[digit_a] as char,
        midpoint(if a.is_empty() { "" } else { &a[1..] }, "")
    )
}

/// `pinOrderKeyBetween`: a key strictly between two neighbors (`None` is the open end), or
/// `None` when the keys around it are corrupt or out of order.
pub fn order_key_between(before: Option<&str>, after: Option<&str>) -> Option<String> {
    let a = before.unwrap_or("");
    let b = after.unwrap_or("");
    if (!a.is_empty() && !valid_key(a)) || (!b.is_empty() && !valid_key(b)) {
        return None;
    }
    if !b.is_empty() && a >= b {
        return None;
    }
    let strip = |key: &'static str, s: &str| -> String { s.strip_prefix(key).unwrap_or(s).to_owned() };
    if b.starts_with(TIER) {
        let a = strip(TIER, a);
        return Some(format!("{TIER}{}", midpoint(&a, &strip(TIER, b))));
    }
    if a.starts_with(TIER) {
        return Some(format!("{TIER}{}", midpoint(&strip(TIER, a), "")));
    }
    Some(midpoint(a, b))
}

/// `generateSpreadPinOrderKeys`: `count` evenly spread keys of one width.
pub fn spread_order_keys(count: usize) -> Vec<String> {
    let mut width = 2;
    let mut space = 26f64.powi(2);
    while space <= ((count + 1) * 2) as f64 {
        width += 1;
        space *= 26.;
    }
    let step = space / (count + 1) as f64;
    (0..count)
        .map(|i| {
            let mut value = (step * (i + 1) as f64).round() as u64;
            if value.is_multiple_of(26) {
                value += 1;
            }
            let mut key = vec![b'a'; width];
            for slot in key.iter_mut().rev() {
                *slot = DIGITS[(value % 26) as usize];
                value /= 26;
            }
            String::from_utf8(key).unwrap_or_default()
        })
        .collect()
}

/// `planPinnedReorder`: the key writes that put `moved` where `ordered` has it. Keys held by
/// rows outside `ordered` stay reserved; only rows in `ordered` are written.
pub fn plan_reorder(
    ordered: &[String],
    keys: &HashMap<String, Option<String>>,
    moved: &str,
) -> Vec<(String, String)> {
    let visible: HashSet<&String> = ordered.iter().collect();
    let reserved: HashSet<&String> = keys
        .iter()
        .filter(|(id, _)| !visible.contains(id))
        .filter_map(|(_, key)| key.as_ref())
        .collect();
    let Some(index) = ordered.iter().position(|id| id == moved) else {
        return Vec::new();
    };
    let key_of = |id: &String| keys.get(id).cloned().flatten();
    let before = index.checked_sub(1).map(|i| &ordered[i]);
    let after = ordered.get(index + 1);
    let before_key = before.and_then(key_of);
    let after_key = after.and_then(key_of);
    if (before.is_none() || before_key.is_some()) && (after.is_none() || after_key.is_some()) {
        let mut key = order_key_between(before_key.as_deref(), after_key.as_deref());
        while let Some(candidate) = key.as_ref().filter(|k| reserved.contains(k)) {
            key = order_key_between(Some(candidate), after_key.as_deref());
        }
        if let Some(key) = key {
            return vec![(moved.to_owned(), key)];
        }
    }
    let spread: Vec<String> = spread_order_keys(ordered.len() + reserved.len())
        .into_iter()
        .filter(|key| !reserved.contains(key))
        .take(ordered.len())
        .collect();
    ordered
        .iter()
        .zip(spread)
        .filter(|(id, key)| key_of(id).as_deref() != Some(key.as_str()))
        .map(|(id, key)| (id.clone(), key))
        .collect()
}

/// `orderItemsByPreferredIds`: the preferred ids first, in their order, then the rest.
pub fn order_by_preferred<T>(items: Vec<T>, preferred: &[String], id: impl Fn(&T) -> &str) -> Vec<T> {
    if preferred.is_empty() {
        return items;
    }
    let mut slots: Vec<Option<T>> = items.into_iter().map(Some).collect();
    let mut ordered = Vec::with_capacity(slots.len());
    for want in preferred {
        if let Some(slot) = slots
            .iter_mut()
            .find(|slot| slot.as_ref().is_some_and(|item| id(item) == want))
        {
            ordered.extend(slot.take());
        }
    }
    ordered.extend(slots.into_iter().flatten());
    ordered
}

// ---- Selection --------------------------------------------------------------------------------

/// `useThreadSelectionStore`: the rows picked with mod-click and shift-click, in the order
/// they joined (a `Set`'s order, which bulk actions follow).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    pub keys: Vec<String>,
    pub anchor: Option<String>,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn contains(&self, key: &str) -> bool {
        self.keys.iter().any(|k| k == key)
    }

    fn insert(&mut self, key: &str) {
        if !self.contains(key) {
            self.keys.push(key.to_owned());
        }
    }

    /// `toggleThread`: the open thread looks selected, so a new selection starts from it.
    pub fn toggle(&mut self, key: &str, open: Option<&str>) {
        match open {
            Some(open) if self.keys.is_empty() && open != key => {
                self.insert(open);
                self.insert(key);
            }
            _ if self.contains(key) => self.keys.retain(|k| k != key),
            _ => self.insert(key),
        }
        if self.contains(key) {
            self.anchor = Some(key.to_owned());
        }
    }

    /// `rangeSelectTo`: every row from the anchor (or the open thread) to `key`.
    pub fn range_to(&mut self, key: &str, ordered: &[String], open: Option<&str>) {
        let anchor = if self.keys.is_empty() {
            open.map(str::to_owned)
        } else {
            self.anchor.clone()
        };
        let span = anchor.as_ref().and_then(|anchor| {
            let from = ordered.iter().position(|k| k == anchor)?;
            let to = ordered.iter().position(|k| k == key)?;
            Some((from.min(to), from.max(to)))
        });
        match (anchor, span) {
            (Some(anchor), Some((start, end))) => {
                for key in &ordered[start..=end] {
                    self.insert(key);
                }
                self.anchor = Some(anchor);
            }
            _ => {
                self.insert(key);
                self.anchor = Some(key.to_owned());
            }
        }
    }

    pub fn clear(&mut self) -> bool {
        let changed = !self.keys.is_empty() || self.anchor.is_some();
        self.keys.clear();
        self.anchor = None;
        changed
    }

    pub fn remove(&mut self, keys: &[String]) {
        self.keys.retain(|k| !keys.contains(k));
        if self.anchor.as_ref().is_some_and(|anchor| keys.contains(anchor)) {
            self.anchor = None;
        }
    }
}

// ---- The sortable list ------------------------------------------------------------------------

/// `SidebarListMarker`: the headers and drop slots between the sections.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Marker {
    PinnedHeader,
    PinnedDivider,
    ActivePlaceholder,
    WorkingHeader,
    SnoozedHeader,
    SettledHeader,
    SettledPlaceholder,
}

/// `SidebarListItem`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    Thread { key: String, section: Section },
    Marker(Marker),
}

impl Item {
    pub fn key(&self) -> Option<&str> {
        match self {
            Item::Thread { key, .. } => Some(key),
            Item::Marker(_) => None,
        }
    }

    fn is_shelf_header(&self) -> bool {
        matches!(
            self,
            Item::Marker(Marker::WorkingHeader | Marker::SnoozedHeader | Marker::SettledHeader)
        )
    }
}

fn section_at_slot(items: &[Item], index: usize) -> Section {
    let mut section = Section::Pinned;
    for item in items.iter().take(index) {
        match item {
            Item::Marker(Marker::PinnedDivider) => section = Section::Active,
            Item::Marker(Marker::WorkingHeader) => section = Section::Working,
            Item::Marker(Marker::SnoozedHeader) => section = Section::Snoozed,
            Item::Marker(Marker::SettledHeader) => section = Section::Settled,
            _ => {}
        }
    }
    section
}

/// Where a drop would land: a section (Pinned, Active or Settled) and the orders it leaves.
#[derive(Clone, Debug, PartialEq)]
pub struct DropTarget {
    pub section: Section,
    pub pinned_order: Vec<String>,
    pub active_order: Vec<String>,
}

pub fn index_of(items: &[Item], key: &str) -> Option<usize> {
    items.iter().position(|item| item.key() == Some(key))
}

/// `resolveSidebarDropTarget`: the dragged row moved to `over`'s slot. Working and Snoozed
/// accept no drops.
pub fn resolve_drop_target(items: &[Item], active_key: &str, over: usize) -> Option<DropTarget> {
    let active = index_of(items, active_key)?;
    if over >= items.len() {
        return None;
    }
    let mut moved = items.to_vec();
    let item = moved.remove(active);
    moved.insert(over.min(moved.len()), item);
    let section = section_at_slot(&moved, over);
    if matches!(section, Section::Working | Section::Snoozed) {
        return None;
    }
    let mut pinned_order = Vec::new();
    let mut active_order = Vec::new();
    let mut current = Section::Pinned;
    for item in &moved {
        match item {
            Item::Marker(Marker::PinnedDivider) => current = Section::Active,
            Item::Marker(Marker::WorkingHeader | Marker::SnoozedHeader | Marker::SettledHeader) => {
                break;
            }
            Item::Marker(_) => {}
            Item::Thread { key, .. } if current == Section::Pinned => pinned_order.push(key.clone()),
            Item::Thread { key, .. } => active_order.push(key.clone()),
        }
    }
    Some(DropTarget {
        section,
        pinned_order,
        active_order,
    })
}

/// `SidebarThreadDropPlan`.
#[derive(Clone, Debug, PartialEq)]
pub enum DropPlan {
    None,
    ReorderPinned {
        order: Vec<String>,
        assignments: Vec<(String, String)>,
    },
    Pin {
        order: Vec<String>,
        order_key: Option<String>,
        extra: Vec<(String, String)>,
    },
    MoveActive {
        order: Option<Vec<String>>,
        assignments: Vec<(String, String)>,
        unpin: bool,
        unsettle: bool,
        unsnooze: bool,
    },
    Settle,
}

pub struct DropInput<'a> {
    pub active_key: &'a str,
    pub active_section: Section,
    pub active_pinned: bool,
    pub active_settled: bool,
    pub supports_settlement: bool,
    pub target: &'a DropTarget,
    pub pinned_order: &'a [String],
    pub pinned_keys: &'a HashMap<String, Option<String>>,
    pub active_order: &'a [String],
    pub active_keys: &'a HashMap<String, Option<String>>,
    /// Rows whose server can take the writes (`resolveSidebarReorderableThreadKeys`).
    pub writable: &'a HashSet<String>,
    /// With the Working shelf, Active sorts by time, so a drop there only moves the section.
    pub active_time_ordered: bool,
}

/// `planSidebarThreadDrop`.
pub fn plan_drop(input: &DropInput) -> DropPlan {
    let target = input.target;
    if input.active_section == Section::Working {
        return DropPlan::None;
    }
    if !input.supports_settlement && (target.section == Section::Settled || input.active_settled) {
        return DropPlan::None;
    }
    let arrange = |order: &[String], keys: &HashMap<String, Option<String>>| {
        let writable = input.writable;
        if !writable.contains(input.active_key) {
            return None;
        }
        let kept: Vec<String> = order
            .iter()
            .filter(|key| writable.contains(*key) || keys.get(*key).is_some_and(Option::is_some))
            .cloned()
            .collect();
        let assignments = plan_reorder(&kept, keys, input.active_key);
        if assignments.iter().any(|(id, _)| !writable.contains(id)) {
            return None;
        }
        // Keyless Active rows sort before keyed ones and keyless Pinned rows after them, so a
        // write across a frozen keyless row could not keep its place.
        let assigned: HashSet<&String> = assignments.iter().map(|(id, _)| id).collect();
        let (mut frozen_before, mut assigned_before) = (false, false);
        for id in order {
            let frozen = !writable.contains(id) && keys.get(id).is_none_or(Option::is_none);
            let is_assigned = assigned.contains(id);
            if (target.section == Section::Active && frozen && assigned_before)
                || (target.section == Section::Pinned && is_assigned && frozen_before)
            {
                return None;
            }
            frozen_before |= frozen;
            assigned_before |= is_assigned;
        }
        Some(assignments)
    };
    let unchanged = |order: &[String], current: &[String]| order == current;
    match target.section {
        Section::Active => {
            if input.active_time_ordered {
                return if input.active_section == Section::Active {
                    DropPlan::None
                } else {
                    DropPlan::MoveActive {
                        order: None,
                        assignments: Vec::new(),
                        unpin: input.active_pinned,
                        unsettle: input.active_settled,
                        unsnooze: input.active_section == Section::Snoozed,
                    }
                };
            }
            let order = &target.active_order;
            if input.active_section == Section::Active && unchanged(order, input.active_order) {
                return DropPlan::None;
            }
            match arrange(order, input.active_keys) {
                None => DropPlan::None,
                Some(assignments) => DropPlan::MoveActive {
                    order: Some(order.clone()),
                    assignments,
                    unpin: input.active_pinned,
                    unsettle: input.active_settled,
                    unsnooze: input.active_section == Section::Snoozed,
                },
            }
        }
        Section::Settled if input.active_section == Section::Settled => DropPlan::None,
        Section::Settled => DropPlan::Settle,
        Section::Pinned => {
            let order = &target.pinned_order;
            if input.active_section == Section::Pinned && unchanged(order, input.pinned_order) {
                return DropPlan::None;
            }
            let Some(assignments) = arrange(order, input.pinned_keys) else {
                return DropPlan::None;
            };
            if input.active_section == Section::Pinned {
                return if assignments.is_empty() {
                    DropPlan::None
                } else {
                    DropPlan::ReorderPinned {
                        order: order.clone(),
                        assignments,
                    }
                };
            }
            let order_key = assignments
                .iter()
                .find(|(id, _)| id == input.active_key)
                .map(|(_, key)| key.clone());
            let extra = if input.active_pinned {
                assignments
            } else {
                assignments
                    .into_iter()
                    .filter(|(id, _)| id != input.active_key)
                    .collect()
            };
            DropPlan::Pin {
                order: order.clone(),
                order_key,
                extra,
            }
        }
        Section::Working | Section::Snoozed => DropPlan::None,
    }
}

/// `SidebarDropVerb`: what the dragged row says it will do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropVerb {
    Pin,
    Unpin,
    Settle,
    Unsettle,
    Wake,
}

impl DropVerb {
    /// `dropVerbBadge`.
    pub fn label(self) -> String {
        match self {
            DropVerb::Pin => t_jsx("Pin"),
            DropVerb::Unpin => t_jsx("Unpin"),
            DropVerb::Settle => t_jsx("Settle"),
            DropVerb::Unsettle => t_jsx("Un-settle"),
            DropVerb::Wake => t_jsx("Wake"),
        }
    }
}

/// `resolveSidebarDropVerb`.
pub fn drop_verb(from: Section, to: Option<Section>) -> Option<DropVerb> {
    let to = to?;
    if to == from || matches!(to, Section::Working | Section::Snoozed) {
        return None;
    }
    Some(match (to, from) {
        (Section::Pinned, _) => DropVerb::Pin,
        (Section::Settled, _) => DropVerb::Settle,
        (_, Section::Pinned) => DropVerb::Unpin,
        (_, Section::Settled) => DropVerb::Unsettle,
        _ => DropVerb::Wake,
    })
}

/// `resolveSidebarSweepKeys`: the rows between the sweep's origin and the row under the pointer.
pub fn sweep_keys(
    ordered: &[String],
    origin: &str,
    target: &str,
    can_apply: impl Fn(&str) -> bool,
) -> Vec<String> {
    let (Some(from), Some(to)) = (
        ordered.iter().position(|k| k == origin),
        ordered.iter().position(|k| k == target),
    ) else {
        return Vec::new();
    };
    ordered[from.min(to)..=from.max(to)]
        .iter()
        .filter(|key| can_apply(key))
        .cloned()
        .collect()
}

/// What `createSidebarSortingStrategy` lays out while a row is dragged: the sections in their
/// new order, the dragged row in its destination slot, and the drop slots of empty sections.
pub struct Projection<'a> {
    pub items: &'a [Item],
    pub active_key: &'a str,
    pub over: usize,
    /// The settled rows as they would sort with the dragged row settled (`resolveDraggedOrders`).
    pub settled_order: &'a [String],
    /// With the Working shelf, the Active rows as they would sort with the dragged row there.
    pub active_order: Option<&'a [String]>,
    pub settled_expanded: bool,
    pub settled_visible: usize,
    pub route_key: Option<&'a str>,
    pub snoozed_count: usize,
}

pub fn project(input: &Projection) -> Option<Vec<Item>> {
    let items = input.items;
    let active = index_of(items, input.active_key)?;
    let target = resolve_drop_target(items, input.active_key, input.over)?;
    let source_section = match &items[active] {
        Item::Thread { section, .. } => *section,
        Item::Marker(_) => return None,
    };
    let mut groups: HashMap<Section, Vec<Item>> = HashMap::new();
    for item in items {
        if let Item::Thread { key, section } = item
            && key != input.active_key
        {
            groups.entry(*section).or_default().push(item.clone());
        }
    }
    let order: Vec<String> = match target.section {
        Section::Pinned => target.pinned_order.clone(),
        Section::Settled => input.settled_order.to_vec(),
        _ => input
            .active_order
            .map(<[String]>::to_vec)
            .unwrap_or_else(|| target.active_order.clone()),
    };
    let rank = |key: &str| order.iter().position(|k| k == key).unwrap_or(usize::MAX);
    let active_rank = rank(input.active_key);
    let group = groups.entry(target.section).or_default();
    let at = group
        .iter()
        .position(|item| item.key().is_some_and(|key| rank(key) > active_rank))
        .unwrap_or(group.len());
    group.insert(
        at,
        Item::Thread {
            key: input.active_key.to_owned(),
            section: target.section,
        },
    );
    let mut settled_order: Vec<String> = if input.settled_order.is_empty() {
        groups
            .get(&Section::Settled)
            .into_iter()
            .flatten()
            .filter_map(|item| item.key().map(str::to_owned))
            .collect()
    } else {
        input.settled_order.to_vec()
    };
    settled_order.retain(|key| key != input.active_key || target.section == Section::Settled);
    let mut visible: Vec<String> = if input.settled_expanded {
        settled_order.iter().take(input.settled_visible).cloned().collect()
    } else {
        Vec::new()
    };
    if let Some(route) = input.route_key
        && settled_order.iter().any(|k| k == route)
        && !visible.iter().any(|k| k == route)
    {
        visible.push(route.to_owned());
    }
    groups.insert(
        Section::Settled,
        visible
            .into_iter()
            .map(|key| Item::Thread {
                key,
                section: Section::Settled,
            })
            .collect(),
    );
    let has = |marker: Marker| items.contains(&Item::Marker(marker));
    let mut out = vec![Item::Marker(Marker::PinnedHeader)];
    let mut take = |section: Section| groups.remove(&section).unwrap_or_default();
    out.extend(take(Section::Pinned));
    out.push(Item::Marker(Marker::PinnedDivider));
    let active_rows = take(Section::Active);
    if active_rows.is_empty() {
        out.push(Item::Marker(Marker::ActivePlaceholder));
    }
    out.extend(active_rows);
    if has(Marker::WorkingHeader) {
        out.push(Item::Marker(Marker::WorkingHeader));
        out.extend(take(Section::Working));
    }
    let snoozed = take(Section::Snoozed);
    if !snoozed.is_empty()
        || ((source_section != Section::Snoozed || input.snoozed_count > 1)
            && has(Marker::SnoozedHeader))
    {
        out.push(Item::Marker(Marker::SnoozedHeader));
        out.extend(snoozed);
    }
    out.push(Item::Marker(Marker::SettledHeader));
    let settled = take(Section::Settled);
    if settled.is_empty() {
        out.push(Item::Marker(Marker::SettledPlaceholder));
    }
    out.extend(settled);
    Some(out)
}

/// Whether `item` is one of the shelf headers the bottom-anchored shelves start at.
pub fn is_shelf_header(item: &Item) -> bool {
    item.is_shelf_header()
}

// ---- Optimistic drops -------------------------------------------------------------------------

/// `SidebarOptimisticDrop`: a dropped row held where it landed until the server agrees.
#[derive(Clone, Debug)]
pub struct HeldDrop {
    pub key: String,
    pub source: Section,
    pub section: Section,
    pub occurred_at: String,
    pub clears_snooze: bool,
    pub order: Option<Vec<String>>,
    pub keys_at_drop: HashMap<String, Option<String>>,
    pub assigned: HashMap<String, String>,
}

/// `applySidebarThreadDrop`: the thread as it reads once dropped into `section`.
pub fn apply_drop(thread: &ThreadShell, section: Section, now: &str, key: Option<&str>) -> ThreadShell {
    let mut next = thread.clone();
    let was_settled = thread.settled_override.as_deref() == Some("settled");
    next.snoozed_at = None;
    next.snoozed_until = None;
    if section == Section::Settled {
        next.pinned_at = None;
        next.pin_order_key = None;
        next.active_order_key = None;
        next.settled_override = Some("settled".into());
        next.settled_at = if was_settled {
            Some(thread.settled_at.clone().unwrap_or_else(|| now.to_owned()))
        } else {
            Some(now.to_owned())
        };
        next.unsettled_at = None;
        return next;
    }
    if was_settled {
        next.settled_override = Some("active".into());
        next.settled_at = None;
        next.unsettled_at = Some(now.to_owned());
    }
    if section == Section::Pinned {
        next.pinned_at = Some(thread.pinned_at.clone().unwrap_or_else(|| now.to_owned()));
        next.pin_order_key = key.map(str::to_owned).or_else(|| thread.pin_order_key.clone());
    } else {
        next.pinned_at = None;
        next.pin_order_key = None;
        if let Some(key) = key {
            next.active_order_key = Some(key.to_owned());
        }
    }
    next
}

/// `isOptimisticDropReleased`: the server placed the row (or something else moved it).
pub fn drop_released(
    held: &HeldDrop,
    thread: Option<&ThreadShell>,
    canonical_section: Section,
    destination: &[String],
    key_of: impl Fn(&str) -> Option<String>,
) -> bool {
    let Some(thread) = thread else { return true };
    if canonical_section != held.source && canonical_section != held.section {
        return true;
    }
    let Some(order) = &held.order else {
        // Settling unpins and wakes too; hold until the whole move has landed.
        return canonical_section == held.section
            && thread.pinned_at.is_none()
            && (!held.clears_snooze || thread.snoozed_until.is_none());
    };
    if canonical_section != held.section {
        return false;
    }
    if held.clears_snooze && thread.snoozed_until.is_some() {
        return false;
    }
    let held_keys: HashSet<&String> = order.iter().collect();
    let membership_changed =
        destination.len() != order.len() || destination.iter().any(|k| !held_keys.contains(k));
    let foreign = destination.iter().any(|key| {
        let current = key_of(key);
        current != held.keys_at_drop.get(key).cloned().flatten()
            && current.as_ref() != held.assigned.get(key)
    });
    let landed = held
        .assigned
        .iter()
        .all(|(key, order_key)| key_of(key).as_ref() == Some(order_key));
    membership_changed || foreign || landed
}

// ---- Project folders --------------------------------------------------------------------------

/// `resolveSidebarFolderDot`: the most urgent state among a folder's hidden threads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderDot {
    Attention,
    Failed,
    Unread,
    Working,
}

pub fn folder_dot<'a>(threads: impl IntoIterator<Item = &'a ThreadShell>) -> Option<FolderDot> {
    use crate::model::shell::ThreadStatus;
    let (mut attention, mut failed, mut unread, mut working) = (false, false, false, false);
    for thread in threads {
        match thread.status() {
            ThreadStatus::Input | ThreadStatus::Approval | ThreadStatus::Request | ThreadStatus::Limited => {
                attention = true
            }
            ThreadStatus::Failed => failed = true,
            ThreadStatus::Ready if thread.is_unread() => unread = true,
            ThreadStatus::Working | ThreadStatus::Preparing => working = true,
            _ => {}
        }
    }
    if attention {
        Some(FolderDot::Attention)
    } else if failed {
        Some(FolderDot::Failed)
    } else if unread {
        Some(FolderDot::Unread)
    } else if working {
        Some(FolderDot::Working)
    } else {
        None
    }
}

/// `snoozeWakeLabel`: when a snoozed thread wakes, as the shelf shows it.
pub fn snooze_wake_label(until: &str, now_ms: i64) -> String {
    let now = || t_ctx("now", "a snoozed thread wakes now");
    let Some(wake) = crate::model::timestamp_ms(Some(until)) else {
        return now();
    };
    if wake >= crate::model::timestamp_ms(Some("9999-12-31T23:59:59.000Z")).unwrap_or(i64::MAX) {
        return "∞".into();
    }
    if wake <= now_ms {
        return now();
    }
    let minutes = (wake.div_euclid(60_000) - now_ms.div_euclid(60_000)).max(1);
    if minutes < 60 {
        t_with("{minutes}m", &[("minutes", &minutes.to_string())])
    } else if minutes < 24 * 60 {
        t_with("{hours}h", &[("hours", &((minutes + 59) / 60).to_string())])
    } else {
        t_with("{days}d", &[("days", &((minutes + 24 * 60 - 1) / (24 * 60)).to_string())])
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn keys(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    fn thread(id: &str, section: Section) -> Item {
        Item::Thread {
            key: id.into(),
            section,
        }
    }

    #[test]
    fn order_keys_match_the_shared_generator() {
        assert_eq!(order_key_between(None, None).as_deref(), Some("n"));
        assert_eq!(order_key_between(Some("n"), None).as_deref(), Some("u"));
        assert_eq!(order_key_between(None, Some("n")).as_deref(), Some("h"));
        assert_eq!(order_key_between(Some("m"), Some("n")).as_deref(), Some("mn"));
        assert_eq!(order_key_between(Some("n"), Some("m")), None);
        assert_eq!(order_key_between(Some("ba"), None), None);
        // The leading tier stays ahead of plain keys.
        assert_eq!(order_key_between(None, Some("0n")).as_deref(), Some("0h"));
        assert_eq!(order_key_between(Some("0g"), Some("0n")).as_deref(), Some("0k"));
        assert_eq!(order_key_between(Some("0abc"), Some("n")).as_deref(), Some("0n"));
        assert_eq!(order_key_between(Some("0n"), None).as_deref(), Some("0u"));
        assert_eq!(spread_order_keys(3), ["gn", "nb", "tn"]);
        assert_eq!(spread_order_keys(40)[..3], ["aq", "bh", "bx"]);
    }

    #[test]
    fn reorder_writes_only_the_moved_row_between_keyed_neighbors() {
        let map: HashMap<String, Option<String>> = [
            ("a".to_owned(), Some("g".to_owned())),
            ("b".to_owned(), Some("n".to_owned())),
            ("c".to_owned(), Some("u".to_owned())),
        ]
        .into();
        assert_eq!(plan_reorder(&keys(&["a", "c", "b"]), &map, "c"), [("c".to_owned(), "k".to_owned())]);
        let keyless: HashMap<String, Option<String>> =
            [("a".to_owned(), None), ("b".to_owned(), None)].into();
        assert_eq!(
            plan_reorder(&keys(&["b", "a"]), &keyless, "b"),
            [("b".to_owned(), "ir".to_owned()), ("a".to_owned(), "rj".to_owned())]
        );
    }

    #[test]
    fn selection_starts_from_the_open_thread() {
        let mut selection = Selection::default();
        selection.toggle("b", Some("a"));
        assert!(selection.contains("a") && selection.contains("b"));
        assert_eq!(selection.anchor.as_deref(), Some("b"));
        selection.toggle("b", Some("a"));
        assert!(!selection.contains("b"));
        let ordered = keys(&["a", "b", "c", "d"]);
        let mut range = Selection::default();
        range.range_to("c", &ordered, Some("a"));
        assert_eq!(range.keys, ["a", "b", "c"]);
        range.range_to("d", &ordered, Some("a"));
        assert_eq!(range.keys.len(), 4);
        let mut fresh = Selection::default();
        fresh.range_to("c", &ordered, None);
        assert_eq!(fresh.keys, ["c"]);
    }

    fn list() -> Vec<Item> {
        vec![
            Item::Marker(Marker::PinnedHeader),
            thread("p1", Section::Pinned),
            Item::Marker(Marker::PinnedDivider),
            Item::Marker(Marker::ActivePlaceholder),
            thread("a1", Section::Active),
            thread("a2", Section::Active),
            Item::Marker(Marker::SettledHeader),
            Item::Marker(Marker::SettledPlaceholder),
            thread("s1", Section::Settled),
        ]
    }

    #[test]
    fn drop_targets_follow_the_slot() {
        let items = list();
        let above = resolve_drop_target(&items, "a2", 1).unwrap();
        assert_eq!(above.section, Section::Pinned);
        assert_eq!(above.pinned_order, ["a2", "p1"]);
        let within = resolve_drop_target(&items, "a1", 5).unwrap();
        assert_eq!(within.section, Section::Active);
        assert_eq!(within.active_order, ["a2", "a1"]);
        assert_eq!(resolve_drop_target(&items, "a1", 7).unwrap().section, Section::Settled);
        assert_eq!(drop_verb(Section::Active, Some(Section::Pinned)), Some(DropVerb::Pin));
        assert_eq!(drop_verb(Section::Pinned, Some(Section::Active)), Some(DropVerb::Unpin));
        assert_eq!(drop_verb(Section::Snoozed, Some(Section::Active)), Some(DropVerb::Wake));
        assert_eq!(drop_verb(Section::Active, Some(Section::Active)), None);
    }

    #[test]
    fn plans_follow_the_section() {
        let items = list();
        let writable: HashSet<String> = ["p1", "a1", "a2", "s1"].map(String::from).into();
        let pinned_keys: HashMap<String, Option<String>> =
            [("p1".to_owned(), Some("n".to_owned()))].into();
        let active_keys: HashMap<String, Option<String>> = [
            ("a1".to_owned(), Some("0g".to_owned())),
            ("a2".to_owned(), Some("0n".to_owned())),
        ]
        .into();
        let plan = |key: &str, section: Section, over: usize, time_ordered: bool| {
            let target = resolve_drop_target(&items, key, over).unwrap();
            plan_drop(&DropInput {
                active_key: key,
                active_section: section,
                active_pinned: section == Section::Pinned,
                active_settled: section == Section::Settled,
                supports_settlement: true,
                target: &target,
                pinned_order: &keys(&["p1"]),
                pinned_keys: &pinned_keys,
                active_order: &keys(&["a1", "a2"]),
                active_keys: &active_keys,
                writable: &writable,
                active_time_ordered: time_ordered,
            })
        };
        assert_eq!(
            plan("a2", Section::Active, 1, true),
            DropPlan::Pin {
                order: keys(&["a2", "p1"]),
                order_key: Some("h".into()),
                extra: Vec::new()
            }
        );
        assert_eq!(plan("a1", Section::Active, 7, true), DropPlan::Settle);
        assert_eq!(plan("a1", Section::Active, 5, true), DropPlan::None);
        assert!(matches!(
            plan("a1", Section::Active, 5, false),
            DropPlan::MoveActive { order: Some(_), ref assignments, unpin: false, .. } if assignments == &[("a1".to_owned(), "0u".to_owned())]
        ));
        assert!(matches!(
            plan("s1", Section::Settled, 4, true),
            DropPlan::MoveActive { order: None, unsettle: true, .. }
        ));
    }

    #[test]
    fn projection_opens_the_destination() {
        let items = list();
        let settled = keys(&["a1", "s1"]);
        let projected = project(&Projection {
            items: &items,
            active_key: "a1",
            over: 7,
            settled_order: &settled,
            active_order: None,
            settled_expanded: false,
            settled_visible: 10,
            route_key: None,
            snoozed_count: 0,
        })
        .unwrap();
        assert_eq!(
            projected,
            vec![
                Item::Marker(Marker::PinnedHeader),
                thread("p1", Section::Pinned),
                Item::Marker(Marker::PinnedDivider),
                thread("a2", Section::Active),
                Item::Marker(Marker::SettledHeader),
                Item::Marker(Marker::SettledPlaceholder),
            ]
        );
        let expanded = project(&Projection {
            settled_expanded: true,
            ..Projection {
                items: &items,
                active_key: "a1",
                over: 7,
                settled_order: &settled,
                active_order: None,
                settled_expanded: false,
                settled_visible: 10,
                route_key: None,
                snoozed_count: 0,
            }
        })
        .unwrap();
        assert_eq!(expanded.last(), Some(&thread("s1", Section::Settled)));
        assert!(expanded.contains(&thread("a1", Section::Settled)));
    }

    #[test]
    fn held_drops_release_once_keys_land() {
        let thread: ThreadShell = serde_json::from_value(json!({
            "id": "a1", "projectId": "p", "title": "t", "status": "idle",
            "activeOrderKey": "0u"
        }))
        .unwrap();
        let held = HeldDrop {
            key: "a1".into(),
            source: Section::Active,
            section: Section::Active,
            occurred_at: "2026-01-01T00:00:00Z".into(),
            clears_snooze: false,
            order: Some(keys(&["a2", "a1"])),
            keys_at_drop: [("a1".to_owned(), None), ("a2".to_owned(), None)].into(),
            assigned: [("a1".to_owned(), "0u".to_owned())].into(),
        };
        let key_of = |key: &str| (key == "a1").then(|| "0u".to_owned());
        assert!(drop_released(&held, Some(&thread), Section::Active, &keys(&["a2", "a1"]), key_of));
        assert!(!drop_released(&held, Some(&thread), Section::Active, &keys(&["a2", "a1"]), |_| None));
    }

    #[test]
    fn wake_labels_round_up() {
        let now = crate::model::timestamp_ms(Some("2026-01-01T00:00:00Z")).unwrap();
        assert_eq!(snooze_wake_label("2026-01-01T00:30:00Z", now), "30m");
        assert_eq!(snooze_wake_label("2026-01-01T02:10:00Z", now), "3h");
        assert_eq!(snooze_wake_label("2026-01-03T00:00:00Z", now), "2d");
        assert_eq!(snooze_wake_label("9999-12-31T23:59:59.000Z", now), "∞");
    }
}
