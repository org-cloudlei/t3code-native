//! What the card shows and in what order: `chat/threadDetailsItems.ts`. Choices live in the
//! `threadDetailsItems`, `threadDetailsOrder` and retired `threadDetailsUsageEnabled` client
//! settings, sparse as the web stores them, so ids are never renamed.

use crate::i18n::{t, t_ctx};
use crate::prefs::Prefs;
use serde_json::{Map, Value, json};

/// `THREAD_DETAILS_ITEMS`: the right-click menu's switches, in its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Environment,
    OpenIn,
    Scripts,
    Branch,
    GitActions,
    Changes,
    Servers,
    Automations,
    Lineage,
    SideChats,
    Tasks,
    Usage,
    Context,
    MachineLoad,
}

impl Item {
    pub const ALL: [Item; 14] = [
        Item::Environment,
        Item::OpenIn,
        Item::Scripts,
        Item::Branch,
        Item::GitActions,
        Item::Changes,
        Item::Servers,
        Item::Automations,
        Item::Lineage,
        Item::SideChats,
        Item::Tasks,
        Item::Usage,
        Item::Context,
        Item::MachineLoad,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Item::Environment => "environment",
            Item::OpenIn => "openIn",
            Item::Scripts => "scripts",
            Item::Branch => "branch",
            Item::GitActions => "gitActions",
            Item::Changes => "changes",
            Item::Servers => "servers",
            Item::Automations => "automations",
            Item::Lineage => "lineage",
            Item::SideChats => "sideChats",
            Item::Tasks => "tasks",
            Item::Usage => "usage",
            Item::Context => "context",
            Item::MachineLoad => "machineLoad",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Item::Environment => "Environment and worktree",
            Item::OpenIn => "Open in editor",
            Item::Scripts => "Project scripts",
            Item::Branch => "Branch and pull request",
            Item::GitActions => "Git actions",
            Item::Changes => "Changes",
            Item::Servers => "Servers",
            Item::Automations => "Automations",
            Item::Lineage => "Lineage",
            Item::SideChats => "Side chats",
            Item::Tasks => "Agent tasks",
            Item::Usage => "Usage limits",
            Item::Context => "Context window",
            Item::MachineLoad => "Machine load",
        }
    }

    /// [`Self::label`] in the UI language (`THREAD_DETAILS_ITEMS`' messages).
    pub fn title(self) -> String {
        match self {
            Item::Changes => t_ctx("Changes", "thread details item: version control changes"),
            Item::Servers => t_ctx("Servers", "thread details item: running dev servers"),
            Item::Lineage => t_ctx("Lineage", "thread details item: parent and child agents"),
            Item::MachineLoad => t_ctx("Machine load", "thread details item: CPU, memory and disk use"),
            item => t(item.label()),
        }
    }

    fn default_visible(self) -> bool {
        !matches!(
            self,
            Item::Tasks | Item::Usage | Item::Context | Item::MachineLoad
        )
    }
}

/// `resolveThreadDetailsVisibility`, indexed by [`Item`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Visibility([bool; 14]);

impl Default for Visibility {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl Visibility {
    /// Every item at its default: on, but for Agent tasks, Usage, Context and Machine load.
    pub const DEFAULT: Self = {
        let mut shown = [true; 14];
        shown[Item::Tasks as usize] = false;
        shown[Item::Usage as usize] = false;
        shown[Item::Context as usize] = false;
        shown[Item::MachineLoad as usize] = false;
        Self(shown)
    };

    pub fn shows(&self, item: Item) -> bool {
        self.0[item as usize]
    }

    /// `isDefaultThreadDetailsVisibility`: against the plain defaults, so a kept Labs choice
    /// still counts as a change to reset.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// The settings these read, as stored.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub items: Map<String, Value>,
    pub order: Vec<String>,
    pub usage_enabled: bool,
}

impl Settings {
    pub fn read(prefs: &Prefs) -> Self {
        let client = &prefs.client;
        Self {
            items: client
                .get("threadDetailsItems")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
            order: client
                .get("threadDetailsOrder")
                .and_then(Value::as_array)
                .map(|ids| {
                    ids.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            usage_enabled: client
                .get("threadDetailsUsageEnabled")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }

    /// People who turned on the retired Labs toggle keep Usage and Context until they change
    /// them here.
    fn default_visible(&self, item: Item) -> bool {
        match item {
            Item::Usage | Item::Context => self.usage_enabled,
            _ => item.default_visible(),
        }
    }

    pub fn visibility(&self) -> Visibility {
        Visibility(Item::ALL.map(|item| {
            self.items
                .get(item.id())
                .and_then(Value::as_bool)
                .unwrap_or_else(|| self.default_visible(item))
        }))
    }

    /// `setThreadDetailsItem`: stores only choices that differ from the default, so a later
    /// default change reaches everyone else.
    pub fn set_item(&self, item: Item, visible: bool) -> Map<String, Value> {
        let mut items = self.items.clone();
        items.remove(item.id());
        if visible != self.default_visible(item) {
            items.insert(item.id().into(), json!(visible));
        }
        items
    }

    pub fn order(&self) -> Order {
        Order::resolve(&self.order)
    }
}

/// `RESET_THREAD_DETAILS_ITEMS`: also clears the retired Labs flag, so Usage and Context
/// return to off.
pub fn reset(prefs: &mut Prefs) {
    prefs.client.insert("threadDetailsItems".into(), json!({}));
    prefs.client.insert("threadDetailsOrder".into(), json!([]));
    prefs
        .client
        .insert("threadDetailsUsageEnabled".into(), json!(false));
}

/// The two halves of the card a block can share a section with (`THREAD_DETAILS_BLOCKS`'
/// `group`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Workspace,
    VersionControl,
}

/// `THREAD_DETAILS_BLOCKS`: the card's movable blocks, in their default order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Block {
    Environment,
    OpenIn,
    Scripts,
    Branch,
    Git,
    Repositories,
    Servers,
    Automations,
    Relationships,
    Tasks,
    Usage,
    Context,
    MachineLoad,
}

impl Block {
    pub const ALL: [Block; 13] = [
        Block::Environment,
        Block::OpenIn,
        Block::Scripts,
        Block::Branch,
        Block::Git,
        Block::Repositories,
        Block::Servers,
        Block::Automations,
        Block::Relationships,
        Block::Tasks,
        Block::Usage,
        Block::Context,
        Block::MachineLoad,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Block::Environment => "environment",
            Block::OpenIn => "openIn",
            Block::Scripts => "scripts",
            Block::Branch => "branch",
            Block::Git => "git",
            Block::Repositories => "repositories",
            Block::Servers => "servers",
            Block::Automations => "automations",
            Block::Relationships => "relationships",
            Block::Tasks => "tasks",
            Block::Usage => "usage",
            Block::Context => "context",
            Block::MachineLoad => "machineLoad",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Block::Environment => "Environment and worktree",
            Block::OpenIn => "Open in editor",
            Block::Scripts => "Project scripts",
            Block::Branch => "Branch and pull request",
            Block::Git => "Git actions",
            Block::Repositories => "Repositories",
            Block::Servers => "Servers",
            Block::Automations => "Automations",
            Block::Relationships => "Lineage and side chats",
            Block::Tasks => "Agent tasks",
            Block::Usage => "Usage limits",
            Block::Context => "Context window",
            Block::MachineLoad => "Machine load",
        }
    }

    /// [`Self::label`] in the UI language (`THREAD_DETAILS_BLOCKS`' messages).
    pub fn title(self) -> String {
        match self {
            Block::Servers => t_ctx("Servers", "thread details item: running dev servers"),
            Block::MachineLoad => t_ctx("Machine load", "thread details item: CPU, memory and disk use"),
            block => t(block.label()),
        }
    }

    pub fn group(self) -> Option<Group> {
        match self {
            Block::Environment | Block::OpenIn | Block::Scripts => Some(Group::Workspace),
            Block::Branch | Block::Git | Block::Repositories => Some(Group::VersionControl),
            _ => None,
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|block| block.id() == id)
    }
}

/// The blocks top first (`resolveThreadDetailsOrder`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Order(pub [Block; 13]);

impl Default for Order {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl Order {
    pub const DEFAULT: Self = Self(Block::ALL);

    /// Saved order first; a block it never mentions, such as one added later, keeps its default
    /// neighbor.
    pub fn resolve(saved: &[String]) -> Self {
        let mut order: Vec<Block> = Vec::with_capacity(Block::ALL.len());
        for block in saved.iter().filter_map(|id| Block::from_id(id)) {
            if !order.contains(&block) {
                order.push(block);
            }
        }
        for (index, block) in Block::ALL.into_iter().enumerate() {
            if order.contains(&block) {
                continue;
            }
            let at = match index.checked_sub(1).map(|i| Block::ALL[i]) {
                None => 0,
                Some(previous) => order
                    .iter()
                    .position(|b| *b == previous)
                    .map_or(0, |i| i + 1),
            };
            order.insert(at, block);
        }
        let mut blocks = Block::ALL;
        blocks.copy_from_slice(&order);
        Self(blocks)
    }

    pub fn index(&self, block: Block) -> usize {
        self.0.iter().position(|b| *b == block).unwrap_or(0)
    }

    pub fn is_default(&self) -> bool {
        self.0 == Block::ALL
    }

    /// `moveThreadDetailsBlock`: `block` takes `target`'s place; an order equal to the default
    /// saves as `[]`.
    pub fn move_block(&self, block: Block, target: Block) -> Vec<String> {
        let mut order = self.0.to_vec();
        let from = self.index(block);
        let to = self.index(target);
        let moved = order.remove(from);
        order.insert(to, moved);
        if order == Block::ALL {
            Vec::new()
        } else {
            order.iter().map(|b| b.id().to_owned()).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Block, Item, Order, Settings};
    use serde_json::{Value, json};

    fn settings(items: Value, usage_enabled: bool) -> Settings {
        Settings {
            items: items.as_object().cloned().unwrap_or_default(),
            order: Vec::new(),
            usage_enabled,
        }
    }

    #[test]
    fn visibility_reads_sparse_choices_over_defaults() {
        let visible = settings(json!({}), false).visibility();
        assert!(visible.shows(Item::Environment) && visible.shows(Item::SideChats));
        assert!(!visible.shows(Item::Tasks) && !visible.shows(Item::MachineLoad));
        assert!(visible.is_default());
        let chosen = settings(
            json!({"tasks": true, "branch": false, "unknown": true}),
            false,
        );
        let visible = chosen.visibility();
        assert!(visible.shows(Item::Tasks) && !visible.shows(Item::Branch));
        assert!(!visible.is_default());
    }

    #[test]
    fn the_retired_labs_toggle_defaults_usage_and_context_on() {
        let labs = settings(json!({}), true);
        let visible = labs.visibility();
        assert!(visible.shows(Item::Usage) && visible.shows(Item::Context));
        assert!(!visible.shows(Item::MachineLoad));
        // Under the Labs default, turning Usage on stores nothing; off is the choice to keep.
        assert!(labs.set_item(Item::Usage, true).is_empty());
        assert_eq!(
            labs.set_item(Item::Usage, false).get("usage"),
            Some(&json!(false))
        );
    }

    #[test]
    fn setting_an_item_stores_only_what_differs_from_its_default() {
        let current = settings(json!({"tasks": true, "servers": false}), false);
        let items = current.set_item(Item::Servers, true);
        assert_eq!(Value::Object(items), json!({"tasks": true}));
        let items = current.set_item(Item::MachineLoad, true);
        assert_eq!(
            Value::Object(items),
            json!({"tasks": true, "servers": false, "machineLoad": true})
        );
    }

    #[test]
    fn order_keeps_saved_blocks_and_slots_in_the_missing_ones() {
        assert_eq!(Order::resolve(&[]).0, Block::ALL);
        let saved: Vec<String> = ["tasks", "environment", "tasks", "gone"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let order = Order::resolve(&saved);
        // Blocks a saved order leaves out follow their default neighbor: Usage after Tasks.
        assert_eq!(
            &order.0[..6],
            [
                Block::Tasks,
                Block::Usage,
                Block::Context,
                Block::MachineLoad,
                Block::Environment,
                Block::OpenIn,
            ]
        );
        assert_eq!(order.0[12], Block::Relationships);
        let mut sorted = order.0.to_vec();
        sorted.sort_by_key(|b| Block::ALL.iter().position(|x| x == b));
        assert_eq!(sorted, Block::ALL);
    }

    #[test]
    fn moving_a_block_takes_its_targets_place_and_the_default_saves_empty() {
        let order = Order::default();
        let moved = order.move_block(Block::MachineLoad, Block::Environment);
        assert_eq!(moved[0], "machineLoad");
        assert_eq!(moved[1], "environment");
        let order = Order::resolve(&moved);
        assert!(
            order
                .move_block(Block::MachineLoad, Block::Context)
                .is_empty()
        );
        let down = Order::default().move_block(Block::Environment, Block::Scripts);
        assert_eq!(&down[..3], ["openIn", "scripts", "environment"]);
    }
}
