//! The card's blocks in their saved order: `chat/ThreadDetailsBlocks.tsx`, the right-click
//! "Show in thread details" menu (`ThreadDetailsItemsMenu.tsx`) and the empty card's "Choose
//! what to show" (`ThreadDetailsPanel.tsx`).
//!
//! The web measures each density's height once it renders. Every block here knows its height
//! up front, split like the web's `fittingHeight`: lists that scroll as they grow count toward
//! the card's height but not toward its density.

use crate::i18n::t_jsx;
use super::items::{Block, Group, Item, Order, Settings};
use super::{Density, ROW};
use crate::state::Stores;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::json;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// `ThreadDetailsSection`'s `pt-2 pb-2.5`.
pub const SECTION_PADDING: f32 = 8. + 10.;
/// A section heading's `min-h-8` and `mb-1`.
pub const HEADING: f32 = 32. + 4.;
/// The 1px rule between units.
const RULE: f32 = 1.;
/// The card's 1px border, top and bottom.
const BORDER: f32 = 2.;
/// The empty card's `p-2` around one row.
pub const EMPTY_CONTROL: f32 = 8. + ROW + 8.;

/// A block's height: what density counts, and the scrolling lists it leaves out.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub fitting: f32,
    pub lists: f32,
}

impl Size {
    pub const ZERO: Size = Size {
        fitting: 0.,
        lists: 0.,
    };

    pub fn fixed(height: f32) -> Self {
        Self {
            fitting: height,
            lists: 0.,
        }
    }

    pub fn rows(count: usize) -> Self {
        Self::fixed(ROW * count as f32)
    }

    pub fn list(height: f32) -> Self {
        Self {
            fitting: 0.,
            lists: height,
        }
    }

    pub fn total(self) -> f32 {
        self.fitting + self.lists
    }

    pub fn is_empty(self) -> bool {
        self.total() <= 0.
    }

    fn plus(self, other: Size) -> Size {
        Size {
            fitting: self.fitting + other.fitting,
            lists: self.lists + other.lists,
        }
    }
}

/// What each block renders at one density: `None` where `ThreadDetailsPanel` leaves its element
/// out, an empty size where the element renders nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sizes(pub [Option<Size>; 13]);

impl Sizes {
    pub fn get(&self, block: Block) -> Option<Size> {
        self.0[block as usize]
    }

    pub fn set(&mut self, block: Block, size: Option<Size>) {
        self.0[block as usize] = size;
    }

    /// Whether the block shows: its element is there and renders something.
    pub fn shows(&self, block: Block) -> bool {
        self.get(block).is_some_and(|s| !s.is_empty())
    }
}

/// One section of the card (`data-thread-details-unit`): a group's neighbors share one.
#[derive(Clone, Debug, PartialEq)]
pub struct Unit {
    pub group: Option<Group>,
    pub blocks: Vec<Block>,
    pub size: Size,
    /// A unit that shows follows another that shows and takes the rule above it; the version
    /// control rows only rule themselves off at full density.
    pub ruled: bool,
}

impl Unit {
    pub fn shows(&self) -> bool {
        !self.size.is_empty()
    }

    pub fn height(&self) -> Size {
        let rule = if self.ruled { RULE } else { 0. };
        Size {
            fitting: self.size.fitting + rule,
            lists: self.size.lists,
        }
    }
}

/// The units in order, with the elements that render nothing still splitting groups as the
/// web's runs do.
pub fn units(order: &Order, sizes: &Sizes, density: Density) -> Vec<Unit> {
    let mut units: Vec<Unit> = Vec::new();
    for block in order.0 {
        let Some(size) = sizes.get(block) else {
            continue;
        };
        match units.last_mut() {
            Some(unit) if block.group().is_some() && unit.group == block.group() => {
                unit.blocks.push(block);
                unit.size = unit.size.plus(size);
            }
            _ => units.push(Unit {
                group: block.group(),
                blocks: vec![block],
                size,
                ruled: false,
            }),
        }
    }
    let mut above = false;
    for unit in &mut units {
        if unit.group.is_some() && !unit.size.is_empty() {
            unit.size.fitting += SECTION_PADDING;
        }
        if unit.shows() {
            unit.ruled =
                above && (unit.group != Some(Group::VersionControl) || density == Density::Full);
            above = true;
        }
    }
    units
}

/// The card's height at a density: what density counts, and everything. With nothing to show,
/// the card keeps "Choose what to show" so it can be refilled.
pub fn card_height(units: &[Unit], refillable: bool) -> Size {
    let content = units
        .iter()
        .filter(|u| u.shows())
        .fold(Size::ZERO, |sum, u| sum.plus(u.height()));
    if content.is_empty() {
        return if refillable {
            Size::fixed(BORDER + EMPTY_CONTROL)
        } else {
            Size::ZERO
        };
    }
    Size {
        fitting: BORDER + content.fitting,
        lists: content.lists,
    }
}

/// `ThreadDetailsSection`: `px-2 pt-2 pb-2.5` around its children.
pub fn section(children: Vec<AnyElement>) -> Div {
    v_flex().px_2().pt_2().pb(px(10.)).children(children)
}

/// A section's heading row: its 11px title and the actions at its end.
pub fn heading(
    title: impl Into<SharedString>,
    actions: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    h_flex()
        .mb_1()
        .min_h(px(32.))
        .min_w_0()
        .px(px(10.))
        .gap_2()
        .justify_between()
        .child(
            div()
                .min_w_0()
                .truncate()
                .tw_2xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().muted_foreground)
                .child(title.into()),
        )
        .children(actions.map(|a| h_flex().flex_none().gap_1().child(a)))
        .into_any_element()
}

/// Where the blocks and the card's viewport were last laid out, for the drag's collisions.
#[derive(Clone, Default)]
pub struct Measured {
    pub blocks: Rc<RefCell<HashMap<Block, Bounds<Pixels>>>>,
    pub viewport: Rc<RefCell<Option<Bounds<Pixels>>>>,
}

/// A press on a block's grip, until it moves 4px (`activationConstraint`) and then until it
/// drops.
#[derive(Clone, Debug, PartialEq)]
pub struct Drag {
    pub block: Block,
    pub start: Point<Pixels>,
    pub dy: f32,
    pub active: bool,
    pub over: Option<Block>,
}

impl Drag {
    pub fn new(block: Block, start: Point<Pixels>) -> Self {
        Self {
            block,
            start,
            dy: 0.,
            active: false,
            over: None,
        }
    }

    /// Follows the pointer: the dragged block's box moves with it, kept inside the card
    /// (`restrictToVerticalAxis`, `restrictToFirstScrollableAncestor`), and the block whose
    /// center is nearest that box's (`closestCenter`) is where it lands.
    pub fn move_to(&mut self, pointer: Point<Pixels>, bounds: &Measured, shown: &[Block]) {
        let moved = pointer - self.start;
        if !self.active {
            let distance = (f32::from(moved.x).powi(2) + f32::from(moved.y).powi(2)).sqrt();
            if distance < 4. {
                return;
            }
            self.active = true;
        }
        let blocks = bounds.blocks.borrow();
        let Some(origin) = blocks.get(&self.block).copied() else {
            return;
        };
        let mut dy = f32::from(moved.y);
        if let Some(viewport) = *bounds.viewport.borrow() {
            let top = f32::from(viewport.top() - origin.top());
            let bottom = f32::from(viewport.bottom() - origin.bottom());
            dy = dy.min(bottom.max(top)).max(top);
        }
        self.dy = dy;
        let center = f32::from(origin.center().y) + dy;
        self.over = closest(center, shown, &blocks);
    }

    /// The order to save once it drops, or `None` to put it back.
    pub fn dropped(&self, order: &Order) -> Option<Vec<String>> {
        let over = self
            .over
            .filter(|over| self.active && *over != self.block)?;
        Some(order.move_block(self.block, over))
    }
}

fn closest(center: f32, shown: &[Block], blocks: &HashMap<Block, Bounds<Pixels>>) -> Option<Block> {
    shown
        .iter()
        .filter_map(|block| {
            let bounds = blocks.get(block)?;
            Some((*block, (f32::from(bounds.center().y) - center).abs()))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(block, _)| block)
}

/// Where a drop line marks the landing: under a target below the dragged block, over one above.
pub fn drop_line(drag: Option<&Drag>, block: Block, order: &Order) -> Option<bool> {
    let drag = drag.filter(|d| d.active && d.over == Some(block) && d.block != block)?;
    Some(order.index(drag.block) < order.index(block))
}

/// The grip in a block's left gutter (`BlockGrip`): hidden until the block is hovered, it starts
/// the drag.
pub fn grip(
    block: Block,
    in_group: bool,
    dragging: bool,
    on_press: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (muted, foreground) = (theme.muted_foreground.opacity(0.7), theme.foreground);
    let group = SharedString::from(format!("details-block-{}", block.id()));
    div()
        .id(SharedString::from(format!("details-grip-{}", block.id())))
        .absolute()
        .map(|d| {
            if in_group {
                d.left(px(-8.)).top_0()
            } else {
                d.left_0().top(px(8.))
            }
        })
        .w(px(10.))
        .h(px(ROW))
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .rounded(px(4.))
        .cursor_grab()
        .text_color(muted)
        .when(!dragging, |d| {
            d.opacity(0.).group_hover(group, |s| s.opacity(1.))
        })
        .hover(move |s| s.text_color(foreground))
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            cx.stop_propagation();
            on_press(event.position, window, cx);
        })
        .child(lucide(Lucide::GripVertical).size_3().flex_none())
        .into_any_element()
}

/// The block's wrapper (`group/block`): its grip, the drop line while a drag aims at it, and its
/// bounds recorded for the drag.
pub fn wrap(
    block: Block,
    content: AnyElement,
    grip: AnyElement,
    line: Option<bool>,
    dragged: bool,
    bounds: &Measured,
    cx: &App,
) -> AnyElement {
    let primary = cx.theme().primary;
    let record = bounds.blocks.clone();
    div()
        .relative()
        .group(SharedString::from(format!("details-block-{}", block.id())))
        .when(dragged, |d| d.opacity(0.4))
        .child(
            canvas(
                move |bounds, _, _| {
                    record.borrow_mut().insert(block, bounds);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .child(content)
        .child(grip)
        .when_some(line, |d, below| {
            d.child(
                div()
                    .absolute()
                    .left(px(8.))
                    .right(px(8.))
                    .h(px(2.))
                    .rounded_full()
                    .bg(primary)
                    .map(|l| {
                        if below {
                            l.bottom(px(-1.))
                        } else {
                            l.top(px(-1.))
                        }
                    }),
            )
        })
        .into_any_element()
}

/// The `DragOverlay`: the block's name on a small pill that follows the pointer.
pub fn overlay(drag: &Drag, bounds: &Measured, cx: &App) -> Option<AnyElement> {
    if !drag.active {
        return None;
    }
    let origin = bounds.blocks.borrow().get(&drag.block).copied()?;
    let theme = cx.theme();
    let pill = h_flex()
        .h(px(ROW))
        .px(px(10.))
        .gap(px(10.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border.opacity(0.65))
        .bg(theme.popover)
        .shadow_md()
        .tw(13., 19.5)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.foreground.opacity(0.8))
        .child(
            lucide(Lucide::GripVertical)
                .size_3()
                .text_color(theme.muted_foreground),
        )
        .child(drag.block.title());
    Some(
        deferred(
            anchored()
                .position(point(origin.left(), origin.top() + px(drag.dy)))
                .child(pill),
        )
        .with_priority(4)
        .into_any_element(),
    )
}

/// Window-wide pointer and Escape listeners while a grip is pressed.
pub fn listeners(
    on_move: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
    on_up: impl Fn(&mut Window, &mut App) + 'static,
    on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    active: bool,
) -> AnyElement {
    let on_move = Rc::new(on_move);
    let on_up = Rc::new(on_up);
    let on_cancel = Rc::new(on_cancel);
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            if active {
                window.set_window_cursor_style(CursorStyle::ClosedHand);
            }
            let moved = on_move.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble {
                    moved(event.position, window, cx);
                }
            });
            let up = on_up.clone();
            window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble {
                    up(window, cx);
                }
            });
            let cancel = on_cancel.clone();
            window.on_key_event(move |event: &KeyDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cancel(window, cx);
                }
            });
        },
    )
    .absolute()
    .size_0()
    .into_any_element()
}

/// `ThreadDetailsItemsMenuItems`: a switch per item, which leaves the menu open, and "Reset to
/// default".
pub fn menu(
    stores: &Stores,
    focus: &FocusHandle,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let settings = Settings::read(&stores.prefs.read(cx).prefs);
    let visibility = settings.visibility();
    let resettable = !(visibility.is_default() && settings.order().is_default());
    let on_close = Rc::new(on_close);
    let mut menu = crate::ui::popup::menu(cx)
        .track_focus(focus)
        .on_key_down({
            let on_close = on_close.clone();
            move |event, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    on_close(window, cx);
                }
            }
        })
        .child(crate::ui::popup::label(t_jsx("Show in thread details"), cx));
    for item in Item::ALL {
        let checked = visibility.shows(item);
        let stores = stores.clone();
        menu = menu.child(
            crate::ui::popup::item(
                SharedString::from(format!("details-item-{}", item.id())),
                cx,
            )
            .pr_4()
            .child(
                div()
                    .w(px(16.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(checked, |d| d.child(lucide(Lucide::Check).size(px(16.)))),
            )
            .child(div().flex_1().child(item.title()))
            .on_click(move |_, _, cx| {
                stores.prefs.update(cx, |prefs, cx| {
                    prefs.update(
                        |p| {
                            let items = Settings::read(p).set_item(item, !checked);
                            p.client.insert("threadDetailsItems".into(), json!(items));
                        },
                        cx,
                    )
                });
            }),
        );
    }
    let reset = div()
        .id("details-items-reset")
        .flex()
        .items_center()
        .min_h(px(28.))
        .px_2()
        .py_1()
        .rounded(px(4.))
        .tw_sm()
        .text_color(theme.foreground);
    let (accent, accent_foreground) = (theme.accent, theme.accent_foreground);
    let reset = if resettable {
        let stores = stores.clone();
        reset
            .cursor_pointer()
            .hover(move |s| s.bg(accent).text_color(accent_foreground))
            .on_click(move |_, window, cx| {
                stores
                    .prefs
                    .update(cx, |prefs, cx| prefs.update(super::items::reset, cx));
                on_close(window, cx);
            })
    } else {
        reset.opacity(0.64)
    };
    menu.child(crate::ui::popup::separator(cx))
        .child(reset.child(t_jsx("Reset to default")))
}

/// The items menu as a layer over the card at `position` (`side="bottom" align="start"`, 4px
/// below), flipping to the other side or edge where the window runs out like the web's
/// `collisionAvoidance`, and dismissed by a press outside it.
pub fn menu_layer(
    position: Point<Pixels>,
    menu: Div,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    deferred(
        anchored().position(position + point(px(0.), px(4.))).child(
            div()
                .id("details-items-menu")
                .occlude()
                .on_mouse_down_out(move |_, window, cx| on_dismiss(window, cx))
                .child(menu),
        ),
    )
    .with_priority(3)
    .into_any_element()
}

/// The empty card's `ThreadDetailsControl`: it opens the items menu under itself, so it keeps
/// its bounds.
pub fn empty_control(
    open: bool,
    bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
    on_click: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let fill = super::fill(cx);
    let record = bounds.clone();
    div()
        .p_2()
        .child(
            super::row("details-choose-items", cx)
                .relative()
                .cursor_pointer()
                .hover(move |s| s.bg(fill))
                .when(open, |r| r.bg(fill))
                .on_click(move |_, window, cx| {
                    if let Some(at) = *bounds.borrow() {
                        on_click(at.bottom_left(), window, cx);
                    }
                })
                .child(
                    canvas(
                        move |at, _, _| *record.borrow_mut() = Some(at),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .child(super::icon(Lucide::SlidersHorizontal, 16., cx))
                .child(super::label(t_jsx("Choose what to show")).ml(px(2.))),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::super::Density;
    use super::super::items::{Block, Order};
    use super::{Drag, Measured, Size, Sizes, card_height, units};
    use gpui_kit::{Bounds, point, px, size};

    fn reference() -> Sizes {
        let mut sizes = Sizes::default();
        for block in [
            Block::Environment,
            Block::OpenIn,
            Block::Scripts,
            Block::Branch,
        ] {
            sizes.set(block, Some(Size::rows(1)));
        }
        sizes.set(Block::Git, Some(Size::rows(2)));
        for block in [
            Block::Repositories,
            Block::Servers,
            Block::Automations,
            Block::Relationships,
        ] {
            sizes.set(block, Some(Size::ZERO));
        }
        sizes
    }

    #[test]
    fn the_reference_card_and_card_all_heights() {
        let sizes = reference();
        let full = units(&Order::default(), &sizes, Density::Full);
        assert_eq!(card_height(&full, true).total(), 231.);
        // `card-all`: Tasks collapsed to "All done" and the three machine load rows.
        let mut all = sizes;
        all.set(
            Block::Tasks,
            Some(Size {
                fitting: 54.,
                lists: 24.,
            }),
        );
        all.set(Block::MachineLoad, Some(Size::fixed(18. + 72.)));
        all.set(Block::Usage, Some(Size::ZERO));
        let full = units(&Order::default(), &all, Density::Full);
        let height = card_height(&full, true);
        assert_eq!(height.total(), 401.);
        assert_eq!(height.fitting, 401. - 24.);
    }

    #[test]
    fn groups_merge_only_beside_each_other_and_empty_blocks_still_split_them() {
        let sizes = reference();
        let moved = Order::resolve(
            &["environment", "servers", "openIn"]
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>(),
        );
        let laid = units(&moved, &sizes, Density::Full);
        assert_eq!(laid[0].blocks, [Block::Environment]);
        assert_eq!(laid[1].blocks, [Block::Servers]);
        assert!(!laid[1].shows());
        // Servers renders nothing, and still keeps the workspace apart.
        let rest = laid
            .iter()
            .find(|u| u.blocks.contains(&Block::OpenIn))
            .unwrap();
        assert_eq!(rest.blocks, [Block::OpenIn, Block::Scripts]);
        assert!(rest.ruled);
        assert_eq!(card_height(&laid, true).total(), 231. + 18. + 1.);
    }

    #[test]
    fn version_control_rules_itself_off_only_at_full_density() {
        let sizes = reference();
        let compact = units(&Order::default(), &sizes, Density::Compact);
        assert!(!compact[1].ruled);
        let mut tasks = sizes;
        tasks.set(Block::Tasks, Some(Size::fixed(42.)));
        let compact = units(&Order::default(), &tasks, Density::Compact);
        assert!(
            compact
                .iter()
                .find(|u| u.blocks == [Block::Tasks])
                .unwrap()
                .ruled
        );
    }

    #[test]
    fn an_emptied_card_keeps_its_refill_control() {
        let empty = units(&Order::default(), &Sizes::default(), Density::Full);
        assert_eq!(card_height(&empty, true).total(), 50.);
        assert_eq!(card_height(&empty, false).total(), 0.);
    }

    #[test]
    fn a_drag_lands_on_the_block_with_the_nearest_center() {
        let bounds = Measured::default();
        let rect = |y: f32, h: f32| Bounds::new(point(px(0.), px(y)), size(px(280.), px(h)));
        {
            let mut blocks = bounds.blocks.borrow_mut();
            blocks.insert(Block::Environment, rect(0., 32.));
            blocks.insert(Block::OpenIn, rect(32., 32.));
            blocks.insert(Block::Tasks, rect(64., 80.));
        }
        *bounds.viewport.borrow_mut() = Some(rect(0., 144.));
        let shown = [Block::Environment, Block::OpenIn, Block::Tasks];
        let mut drag = Drag::new(Block::Environment, point(px(5.), px(10.)));
        drag.move_to(point(px(5.), px(12.)), &bounds, &shown);
        assert!(!drag.active);
        drag.move_to(point(px(5.), px(45.)), &bounds, &shown);
        assert!(drag.active);
        assert_eq!(drag.over, Some(Block::OpenIn));
        // The box stops at the card's bottom edge: 144 - 32.
        drag.move_to(point(px(5.), px(400.)), &bounds, &shown);
        assert_eq!(drag.dy, 112.);
        assert_eq!(drag.over, Some(Block::Tasks));
        let saved = drag.dropped(&Order::default()).unwrap();
        assert_eq!(saved[0], "openIn");
        assert_eq!(
            super::drop_line(Some(&drag), Block::Tasks, &Order::default()),
            Some(true)
        );
    }
}
