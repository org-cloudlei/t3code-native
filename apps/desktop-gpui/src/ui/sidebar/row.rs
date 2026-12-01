//! `SidebarThreadRow`: the card (Pinned, Active, Working), the slim shelf row (Snoozed, Settled)
//! and the boring sidebar's folder rows, one line or two.

use super::drag::{SweepDrag, ThreadDrag};
use super::logic::DropVerb;
use super::*;
use super::super::widgets::kbd;
use super::card_lines;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Variant {
    Card,
    Slim,
    /// A one-line row inside a project folder.
    Folder,
    /// A folder row with the card's meta line under its title.
    FolderMultiline,
}

impl Variant {
    pub fn of(section: Section, folder: Option<Variant>) -> Variant {
        folder.unwrap_or(if section.slim() {
            Variant::Slim
        } else {
            Variant::Card
        })
    }
}

/// What a row shows beyond its thread: selection, drags, sweeps and hints.
#[derive(Clone, Debug, Default)]
pub(super) struct RowLook {
    pub selected: bool,
    /// The row following the pointer in a drag, with what dropping it would do.
    pub floating: Option<Option<DropVerb>>,
    /// The drag is over Pinned (`dragOverPinned`).
    pub over_pinned: bool,
    /// A sweep from this row's action button covers it.
    pub sweep: Option<DropVerb>,
    pub jump: Option<SharedString>,
    pub file_over: bool,
    /// Search results act on their own thread only and are not selectable.
    pub in_search: bool,
    pub draggable: bool,
}

/// What the row's action button does (`variantAction`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Settle,
    Unsettle,
    Unsnooze,
}

impl Action {
    fn of(section: Section) -> Action {
        match section {
            Section::Snoozed => Action::Unsnooze,
            Section::Settled => Action::Unsettle,
            _ => Action::Settle,
        }
    }

    fn verb(self) -> DropVerb {
        match self {
            Action::Settle => DropVerb::Settle,
            Action::Unsettle => DropVerb::Unsettle,
            Action::Unsnooze => DropVerb::Wake,
        }
    }
}

/// `dropVerbBadge`: what the dragged or swept row will do.
pub(super) fn drop_badge(verb: DropVerb, cx: &App) -> Div {
    let primary = cx.theme().primary;
    let icon = match verb {
        DropVerb::Pin => Lucide::Pin,
        DropVerb::Unpin => Lucide::PinOff,
        DropVerb::Settle => Lucide::CircleCheck,
        DropVerb::Unsettle => Lucide::Undo2,
        DropVerb::Wake => Lucide::AlarmClockOff,
    };
    h_flex()
        .ml_auto()
        .h(px(20.))
        .flex_none()
        .gap_1()
        .rounded(px(4.))
        .border_1()
        .border_color(primary.opacity(0.4))
        .bg(primary.opacity(0.1))
        .px_1p5()
        .tw_2xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(primary)
        .child(lucide(icon).size(px(12.)))
        .child(verb.label())
}

/// `shadow-lg`.
fn shadow_lg() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: hsla(0., 0., 0., 0.1),
            offset: point(px(0.), px(10.)),
            blur_radius: px(15.),
            spread_radius: px(-3.),
            inset: false,
        },
        BoxShadow {
            color: hsla(0., 0., 0., 0.1),
            offset: point(px(0.), px(4.)),
            blur_radius: px(6.),
            spread_radius: px(-4.),
            inset: false,
        },
    ]
}

impl SidebarView {
    /// The row's surface: the open thread, a selection, a hovered row, or the dragged one.
    fn row_surface(
        &self,
        thread: &ThreadShell,
        look: &RowLook,
        active: bool,
        group: &SharedString,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let selected = look.selected || look.sweep.is_some();
        let ring = theme.sidebar_border.opacity(0.7);
        let light = !theme.is_dark();
        let id = thread.id.clone();
        let menu_id = thread.id.clone();
        let hover_id = thread.id.clone();
        let mut row = div()
            .id(SharedString::from(format!("thread-{}", thread.id)))
            .group(group.clone())
            .relative()
            .rounded(px(6.))
            .cursor_pointer()
            // The border is always laid out, so selecting a row does not shift its content.
            .border_1()
            .border_color(transparent_black())
            .map(|row| {
                if active {
                    row.bg(extra.row_active).when(light, |row| row.border_color(ring))
                } else if selected {
                    row.bg(extra.row_selected).when(light, |row| row.border_color(ring))
                } else {
                    row.hover(|row| row.bg(extra.row_hover))
                }
            })
            .when(look.file_over, |row| {
                row.border_color(theme.primary.opacity(0.7))
                    .when(!active && !selected, |row| row.bg(extra.row_hover))
            });
        if look.floating.is_some() {
            // `bg-sidebar` under a `sidebar-row-active` gradient: opaque, so the shadow stays out.
            return row.bg(theme.sidebar.blend(extra.row_active)).shadow(shadow_lg());
        }
        let in_search = look.in_search;
        row = row
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, _| {
                    this.press = Some(super::drag::Press {
                        key: id.clone(),
                        position: event.position,
                        modifiers: event.modifiers,
                    });
                }),
            )
            .on_click({
                let id = thread.id.clone();
                cx.listener(move |this, event: &ClickEvent, window, cx| {
                    this.click_row(&id, event, in_search, window, cx)
                })
            })
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.hover_row(&hover_id, *hovered, cx)
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if this.drag.is_none() {
                        this.show_thread_menu(&menu_id, event.position, in_search, window, cx);
                    }
                }),
            );
        if look.draggable {
            let threads = if !in_search && self.selection.contains(&thread.id) {
                self.selection.keys.clone()
            } else {
                vec![thread.id.clone()]
            };
            let view = cx.entity().downgrade();
            row = row.on_drag(
                ThreadDrag {
                    key: thread.id.clone(),
                    threads,
                },
                move |drag, offset, window, cx| {
                    let _ = view.update(cx, |this, cx| this.begin_drag(drag, window, cx));
                    cx.new(|_| super::drag::DragGhost {
                        sidebar: view.clone(),
                        offset,
                    })
                },
            );
        }
        // The list's rows take the keyboard; search results leave it in the search box.
        if in_search {
            return row;
        }
        self.tree.focusable(row, &thread.id, 6., Self::ring_color(cx))
    }

    /// The Settle, Un-settle or Wake button; pressing it and dragging sweeps it over rows.
    fn action_button(
        &self,
        thread: &ThreadShell,
        action: Action,
        card: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let foreground = theme.foreground;
        let id = thread.id.clone();
        let (icon, size, tooltip) = match action {
            Action::Settle => (Lucide::Check, if card { 14. } else { 12. }, t_jsx("Settle thread")),
            Action::Unsettle => (Lucide::Undo2, 14., t_jsx("Un-settle thread")),
            Action::Unsnooze => (Lucide::AlarmClockOff, 12., t("Wake thread now")),
        };
        let view = cx.entity().downgrade();
        let sweep = SweepDrag {
            key: thread.id.clone(),
            verb: action.verb(),
        };
        let button = h_flex()
            .id(SharedString::from(format!("action-{}", thread.id)))
            .gap_1()
            .rounded(px(if card { 4. } else { 6. }))
            .cursor_pointer()
            .tw_xs()
            .text_color(if card {
                extra.sidebar_secondary_label
            } else {
                theme.muted_foreground
            })
            .hover(move |b| b.text_color(foreground))
            .child(lucide(icon).size(px(size)))
            .when(card, |b| b.h(px(20.)).px_1p5().child(t_jsx("Settle")))
            .when(!card, |b| match action {
                Action::Settle => b.px_2().mr(px(-8.)),
                _ => b.px_1p5().mr(px(-4.)),
            })
            .when(action != Action::Unsnooze, |b| b.tooltip(tip(tooltip)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if this.sweep.take().is_some_and(|s| s.started) {
                    return;
                }
                match action {
                    Action::Settle => this.settle_and_advance(&id, cx),
                    Action::Unsettle => this.stores.dispatch(commands::unsettle(&id)),
                    Action::Unsnooze => this.stores.dispatch(commands::unsnooze(&id)),
                }
            }));
        button.on_drag(sweep, move |sweep, _, window, cx| {
            let _ = view.update(cx, |this, cx| this.begin_sweep(sweep, window, cx));
            cx.new(|_| super::drag::Empty)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_row(
        &self,
        thread: &ThreadShell,
        section: Section,
        variant: Variant,
        look: &RowLook,
        now: chrono::DateTime<chrono::Utc>,
        ctx: &RowContext,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if variant != Variant::Card {
            return self.render_line_row(thread, section, variant, look, now, ctx, cx);
        }
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let active = *self.stores.nav.read(cx).view() == Route::Thread(thread.id.clone());
        let group: SharedString = format!("row-{}", thread.id).into();
        let status = thread.row_status();
        let time = thread
            .activity_at()
            .map(|at| relative_time(at, now))
            .unwrap_or_default();
        let floating = look.floating.is_some();
        let settled = thread.settled_override.as_deref() == Some("settled");
        // `pinIndicator` / `pinButton`: a pinned row shows its pin (unpin on hover); an unpinned
        // row reveals a pin button while hovered. Both sit between the badge and the project.
        let pinned = thread.pinned_at.is_some();
        let floating_verb = look.floating.flatten();
        let show_pin = pinned && (!floating || (look.over_pinned && floating_verb.is_none()));
        let (pin_id, pin_title) = (thread.id.clone(), thread.title.clone());
        let pin_group: SharedString = format!("pin-{}", thread.id).into();
        let pin_color = theme.muted_foreground.opacity(0.65);
        let pin_hover = theme.foreground;
        let loaded = !self.stores.config.read(cx).config.raw.is_null();
        // Unpinned rows offer a pin only where the server can pin.
        let pin_slot = (!floating && (pinned || loaded)).then(|| {
            h_flex()
                .id(SharedString::from(format!("pin-{}", thread.id)))
                .group(pin_group.clone())
                .flex_none()
                .rounded(px(2.))
                .cursor_pointer()
                .text_color(pin_color)
                .hover(move |b| b.text_color(pin_hover))
                // `sr-only` until the row is hovered. Not `display: none`: GPUI skips prepainting
                // a hidden element's children but re-reads hover at paint, and a row that slides
                // under the pointer would then paint the icon unprepainted. Zero width and a
                // margin that cancels the row's gap keep the layout of a hidden slot instead.
                .when(!pinned, |b| {
                    b.w_0().mr(px(-6.)).invisible().group_hover(group.clone(), |b| {
                        b.w_auto().mr_0().visible()
                    })
                })
                .tooltip(tip(if pinned { t_jsx("Unpin thread") } else { t_jsx("Pin thread") }))
                .when(pinned, |b| {
                    b.child(
                        div()
                            .group_hover(pin_group.clone(), |i| i.invisible())
                            .child(lucide(Lucide::Pin).size(px(12.))),
                    )
                    .child(
                        div()
                            .absolute()
                            .invisible()
                            .group_hover(pin_group.clone(), |i| i.visible())
                            .child(lucide(Lucide::PinOff).size(px(12.))),
                    )
                    .relative()
                })
                .when(!pinned, |b| b.child(lucide(Lucide::Pin).size(px(12.))))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if pinned {
                        this.unpin(&pin_id, &pin_title, cx);
                    } else {
                        this.stores.dispatch(commands::pin(&pin_id));
                    }
                }))
                .into_any_element()
        });
        let pin_slot = pin_slot.or_else(|| {
            show_pin.then(|| {
                div()
                    .flex_none()
                    .text_color(pin_color)
                    .child(lucide(Lucide::Pin).size(px(12.)))
                    .into_any_element()
            })
        });
        // The card's lines follow `sidebarRowLayout` (`SidebarRowLayoutRow`).
        let layout = &ctx.layout;
        let time_text = || {
            div()
                .tw_xs()
                .text_color(extra.sidebar_secondary_label)
                .child(time.clone())
        };
        // The status takes the time's place, wherever the layout puts the time; a time that
        // ends the top line, or a hidden one, leaves it in the slot the hover controls cover.
        let slot_label: Option<AnyElement> = if card_lines::status_in_slot(layout) {
            match status {
                Some(status) => Some(Self::render_status(status, 16., cx).into_any_element()),
                None => card_lines::time_in_slot(layout).then(|| time_text().into_any_element()),
            }
        } else {
            None
        };
        let trailing: Option<AnyElement> = if floating {
            floating_verb.map(|verb| drop_badge(verb, cx).into_any_element())
        } else if look.sweep.is_some() {
            None
        } else if let Some(label) = &look.jump {
            Some(
                div()
                    .flex_none()
                    .h(px(20.))
                    .min_w(px(32.))
                    .flex()
                    .justify_end()
                    .child(kbd(label.clone(), cx))
                    .into_any_element(),
            )
        } else {
            // `showSnoozeButton` and `settlementSupported`.
            let snooze_button = (loaded && thread.can_snooze(now.timestamp_millis()))
                .then(|| snooze_trigger(&thread.id, self.stores.clone(), cx));
            let controls = (loaded && !settled).then(|| self.action_button(thread, Action::Settle, true, cx));
            // Settle's `-mr-1` gives the row back 4px, so the project name keeps them.
            let settle_margin = px(if controls.is_some() { -4. } else { 0. });
            Some(
                div()
                    .flex_none()
                    .when(card_lines::status_in_slot(layout), |d| d.min_w(px(32.)))
                    .flex()
                    .justify_end()
                    // On hover the controls take the slot's place in the row (the web makes them
                    // `static`), so a longer label like "Erledigen" truncates the project name.
                    .child(
                        div()
                            .id(SharedString::from(format!("row-slot-{}", thread.id)))
                            .group_hover(group.clone(), |d| d.invisible().absolute().right_0())
                            .children(slot_label),
                    )
                    .child(
                        h_flex()
                            .id(SharedString::from(format!("row-controls-{}", thread.id)))
                            .absolute()
                            .top(px(-2.))
                            .right(settle_margin)
                            .invisible()
                            .group_hover(group.clone(), move |d| d.visible().relative().right(px(0.)).mr(settle_margin))
                            .children(snooze_button)
                            .children(controls),
                    )
                    .relative()
                    .into_any_element(),
            )
        };
        let sweep_badge = look.sweep.map(|verb| drop_badge(verb, cx));
        let recedes = thread.recedes(active || look.selected);
        let hover_project = ctx
            .projects
            .get(&thread.project_id)
            .cloned()
            .unwrap_or_default();
        let title_color = if recedes {
            theme.foreground.opacity(0.75)
        } else {
            theme.foreground
        };
        let row = self
            .row_surface(thread, look, active, &group, cx)
            .when(
                !floating && self.hover_card.as_deref() == Some(&thread.id),
                |row| row.child(self.render_hover_card(thread, &hover_project, cx)),
            );
        let renaming = self
            .renaming
            .as_ref()
            .filter(|(rid, _)| *rid == thread.id)
            .map(|(_, input)| input.clone());
        let wraps = card_lines::title_wraps(layout);
        let stretches = card_lines::title_stretches(layout);
        let project_name = ctx
            .projects
            .get(&thread.project_id)
            .cloned()
            .unwrap_or_default();
        let driver = thread
            .provider_instance_id
            .as_deref()
            .and_then(|id| ctx.drivers.get(id))
            .cloned()
            .unwrap_or_default();
        let secondary = extra.sidebar_secondary_label;
        let icon_muted = extra.icon_muted;
        let mut nodes = std::collections::HashMap::new();
        for token in layout.lines[..3].iter().flatten() {
            use crate::model::row_layout::{Form, Item};
            let node: Option<AnyElement> = match token.item {
                Item::ProjectIcon => Some(project_badge(&project_name, 16., cx).into_any_element()),
                Item::ProjectName => (!project_name.is_empty()).then(|| {
                    div()
                        .truncate()
                        .tw_xs()
                        .text_color(secondary)
                        .child(project_name.clone())
                        .into_any_element()
                }),
                Item::Environment => Some(match token.form {
                    Some(Form::Compact) => div()
                        .id(SharedString::from(format!("row-env-{}", thread.id)))
                        .flex()
                        .tooltip(tip(ctx.environment_of(thread)))
                        .child(lucide(ctx.machine_of(thread)).size(px(14.)).text_color(secondary))
                        .into_any_element(),
                    _ => h_flex()
                        .gap_1p5()
                        .tw_xs()
                        .text_color(secondary)
                        .child(lucide(ctx.machine_of(thread)).size(px(14.)).flex_none().text_color(secondary))
                        .child(div().min_w_0().truncate().child(ctx.environment_of(thread)))
                        .into_any_element(),
                }),
                Item::Branch => thread.branch.clone().map(|branch| match token.form {
                    Some(Form::Compact) => div()
                        .id(SharedString::from(format!("row-branch-{}", thread.id)))
                        .flex()
                        .tooltip(tip(branch))
                        .child(lucide(Lucide::GitBranch).size(px(12.)).text_color(icon_muted))
                        .into_any_element(),
                    _ => h_flex()
                        .gap_1p5()
                        .tw_xs()
                        .text_color(secondary)
                        .child(lucide(Lucide::GitBranch).size(px(12.)).flex_none().text_color(icon_muted))
                        .child(div().min_w_0().truncate().child(branch))
                        .into_any_element(),
                }),
                Item::Subagents => {
                    let running = thread
                        .pending_background_tasks
                        .iter()
                        .filter(|task| task.kind == "subagent")
                        .count();
                    (running > 0).then(|| {
                        let label = t_with(
                            "{count, plural, one {# subagent running} other {# subagents running}}",
                            &[("count", &running.to_string())],
                        );

                        div()
                            .id(SharedString::from(format!("row-subagents-{}", thread.id)))
                            .flex()
                            .items_center()
                            .gap_1()
                            .tw_xs()
                            .text_color(secondary)
                            .tooltip(tip(label))
                            .child(lucide(Lucide::Bot).size(px(14.)).text_color(icon_muted))
                            .child(running.to_string())
                            .into_any_element()
                    })
                }
                Item::Agents => (!driver.is_empty())
                    .then(|| div().opacity(0.7).child(provider_logo(&driver, 14., cx)).into_any_element()),
                Item::Spacer => Some(div().into_any_element()),
                Item::Time => Some(
                    div()
                        .min_w_0()
                        .truncate()
                        .tw_xs()
                        .text_color(secondary)
                        .child(match status {
                            Some(status) => Self::render_status(status, 14., cx).into_any_element(),
                            None => time.clone().into_any_element(),
                        })
                        .into_any_element(),
                ),
                Item::Title => Some(match renaming.clone() {
                    Some(input) => Input::new(&input).h(px(22.)).into_any_element(),
                    None => div()
                        .id("row-title")
                        .min_w_0()
                        .tw_sm()
                        .font_weight(if recedes {
                            FontWeight::NORMAL
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(title_color)
                        .group_hover(group.clone(), |d| d.text_color(theme.foreground))
                        .map(|d| if wraps { d.line_clamp(2) } else { d.truncate() })
                        .child(thread.display_title().to_owned())
                        .into_any_element(),
                }),
                // Running terminals, pull request and issue badges are not drawn on native
                // cards yet, so those items have nothing to show.
                Item::Terminals | Item::PullRequest | Item::Issues => None,
            };
            if let Some(node) = node {
                nodes.insert(
                    token.key.clone(),
                    card_lines::flexed(token, stretches, div().child(node)).into_any_element(),
                );
            }
        }
        let after_leading: Vec<AnyElement> = pin_slot
            .into_iter()
            .chain(ctx.culprits.contains(&thread.id).then(|| {
                div()
                    .flex_none()
                    .text_color(extra.warning_foreground)
                    .child(lucide(Lucide::TriangleAlert).size(px(12.)))
                    .into_any_element()
            }))
            .collect();
        let slot = h_flex()
            .ml_auto()
            .h(px(20.))
            .flex_none()
            .children(trailing)
            .children(sweep_badge)
            .into_any_element();
        // 10px and 8px from the card edge, counting the 1px border.
        row.px(px(9.))
            .py(px(7.))
            .flex()
            .flex_col()
            .children(card_lines::lines(
                layout,
                card_lines::Parts {
                    nodes,
                    after_leading,
                    slot: Some(slot),
                    secondary_label: secondary,
                },
            ))
            .into_any_element()
    }

    /// The slim shelf row and the folder rows (`variant !== "card"`).
    #[allow(clippy::too_many_arguments)]
    fn render_line_row(
        &self,
        thread: &ThreadShell,
        section: Section,
        variant: Variant,
        look: &RowLook,
        now: chrono::DateTime<chrono::Utc>,
        ctx: &RowContext,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::model::shell::ThreadStatus;
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let active = *self.stores.nav.read(cx).view() == Route::Thread(thread.id.clone());
        let group: SharedString = format!("row-{}", thread.id).into();
        let in_folder = matches!(variant, Variant::Folder | Variant::FolderMultiline);
        let multiline = variant == Variant::FolderMultiline;
        let action = Action::of(section);
        let floating = look.floating.is_some();
        let status = thread.row_status();
        let woke = thread.is_woke();
        let recedes = thread.recedes(active || look.selected);
        let project_name = ctx
            .projects
            .get(&thread.project_id)
            .cloned()
            .unwrap_or_default();
        let renaming = self
            .renaming
            .as_ref()
            .filter(|(rid, _)| *rid == thread.id)
            .map(|(_, input)| input.clone());
        let title_color = if !in_folder {
            if recedes {
                extra.sidebar_secondary_label
            } else if active
                || woke
                || matches!(thread.status(), ThreadStatus::Input | ThreadStatus::Request)
            {
                theme.foreground
            } else if thread.is_unread() {
                theme.muted_foreground
            } else {
                extra.sidebar_secondary_label.opacity(0.7)
            }
        } else if recedes {
            theme.foreground.opacity(0.75)
        } else if thread.status() == ThreadStatus::Failed && !thread.is_unread() && !woke {
            theme.foreground.opacity(0.95)
        } else {
            theme.foreground
        };
        let title: AnyElement = match renaming {
            Some(input) => Input::new(&input).h(px(22.)).into_any_element(),
            None => div()
                .id("row-title")
                .flex_1()
                .min_w(px(48.))
                .truncate()
                .tw_sm()
                .font_weight(if recedes {
                    FontWeight::NORMAL
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(title_color)
                .group_hover(group.clone(), |d| d.text_color(theme.foreground))
                .child(thread.display_title().to_owned())
                .into_any_element(),
        };
        let show_pin = thread.pinned_at.is_some()
            && (!floating || (look.over_pinned && look.floating.flatten().is_none()));
        let pin = show_pin.then(|| {
            div()
                .flex_none()
                .text_color(theme.muted_foreground.opacity(0.65))
                .child(lucide(Lucide::Pin).size(px(12.)))
        });
        let culprit = ctx.culprits.contains(&thread.id).then(|| {
            div()
                .flex_none()
                .text_color(extra.warning_foreground)
                .child(lucide(Lucide::TriangleAlert).size(px(12.)))
        });
        let config_loaded = !self.stores.config.read(cx).config.raw.is_null();
        let slot: Option<AnyElement> = if floating {
            look.floating
                .flatten()
                .map(|verb| drop_badge(verb, cx).into_any_element())
        } else if look.sweep.is_some() {
            None
        } else if let Some(label) = &look.jump {
            Some(
                h_flex()
                    .ml_auto()
                    .h(px(24.))
                    .min_w(px(32.))
                    .flex_none()
                    .justify_end()
                    .child(kbd(label.clone(), cx))
                    .into_any_element(),
            )
        } else {
            let time_text = |at: Option<&str>| {
                div()
                    .tw_xs()
                    .child(at.map(|at| relative_time(at, now)).unwrap_or_default())
                    .into_any_element()
            };
            let label: AnyElement = if action == Action::Unsnooze
                && let Some(until) = thread.snoozed_until.as_deref()
            {
                h_flex()
                    .gap_1()
                    .tw_xs()
                    .text_color(extra.info_foreground)
                    .child(lucide(Lucide::AlarmClock).size(px(12.)))
                    .child(super::logic::snooze_wake_label(until, now.timestamp_millis()))
                    .into_any_element()
            } else if (in_folder && status == Some(RowStatus::Woke)) || (!in_folder && woke) {
                let id = thread.id.clone();
                h_flex()
                    .id(SharedString::from(format!("woke-{}", thread.id)))
                    .gap_1()
                    .rounded(px(2.))
                    .cursor_pointer()
                    .tw_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(extra.warning_foreground)
                    .hover(|d| d.underline())
                    .tooltip(tip(t_jsx("Dismiss Woke notification")))
                    .child(lucide(Lucide::AlarmClock).size(px(12.)))
                    .child(t_ctx("Woke", "thread status: woke from snooze"))

                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.acknowledge_woke(&id, cx);
                    }))
                    .into_any_element()
            } else if in_folder && let Some(status) = status {
                Self::render_status(status, 12., cx).into_any_element()
            } else if action == Action::Unsettle {
                time_text(thread.settled_at.as_deref().or(thread.activity_at()))
            } else {
                time_text(thread.activity_at())
            };
            let supported = config_loaded;
            let button = supported.then(|| {
                self.action_button(thread, action, false, cx)
                    .h_full()
                    .map(|b| {
                        let b = b
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right_0()
                            .invisible();
                        // Beside a Woke label the button joins the line on hover.
                        if woke {
                            b.group_hover(group.clone(), |b| b.visible().relative())
                        } else {
                            b.group_hover(group.clone(), |b| b.visible())
                        }
                    })
            });
            Some(
                h_flex()
                    .relative()
                    .ml_auto()
                    .h(px(24.))
                    .min_w(px(32.))
                    .flex_none()
                    .justify_end()
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .text_color(extra.sidebar_secondary_label)
                            .when(!woke, |d| d.group_hover(group.clone(), |d| d.invisible()))
                            .child(label),
                    )
                    .children(button)
                    .into_any_element(),
            )
        };
        let sweep_badge = look.sweep.map(|verb| drop_badge(verb, cx));
        let favicon = (!in_folder).then(|| {
            let dim = !active || action == Action::Unsettle;
            div()
                .flex_none()
                .when(dim, |d| d.opacity(0.4).group_hover(group.clone(), |d| d.opacity(1.)))
                .child(project_badge(&project_name, 16., cx))
        });
        let line = h_flex()
            .min_w_0()
            .gap(px(10.))
            .when(multiline, |l| l.h(px(24.)))
            .when(!multiline, |l| l.flex_1().h_full())
            .children(favicon)
            .child(title)
            .children(pin)
            .children(culprit)
            .children(slot)
            .children(sweep_badge);
        let hover_project = project_name.clone();
        let row = self
            .row_surface(thread, look, active, &group, cx)
            .when(
                !floating && self.hover_card.as_deref() == Some(&thread.id),
                |row| row.child(self.render_hover_card(thread, &hover_project, cx)),
            );
        let row = if multiline {
            let driver = thread
                .provider_instance_id
                .as_deref()
                .and_then(|id| ctx.drivers.get(id))
                .cloned()
                .unwrap_or_default();
            row.flex()
                .flex_col()
                .justify_center()
                .px(px(9.))
                .py(px(5.))
                .pl(px(35.))
                .child(line)
                .child(
                    h_flex()
                        .mt_0p5()
                        .min_h(px(16.))
                        .min_w_0()
                        .gap_1p5()
                        .overflow_hidden()
                        .tw_xs()
                        .text_color(extra.sidebar_secondary_label)
                        .child(
                            lucide(ctx.machine_of(thread))
                                .size(px(14.))
                                .text_color(extra.sidebar_secondary_label),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(ctx.environment_of(thread)))
                        .when(!driver.is_empty(), |line| {
                            line.child(div().opacity(0.7).child(provider_logo(&driver, 14., cx)))
                        }),
                )
        } else {
            // 10px from the card edge, counting the 1px border; folder rows line their titles
            // up with the folder's name.
            row.h(px(36.))
                .flex()
                .items_center()
                .px(px(9.))
                .when(in_folder, |r| r.pl(px(35.)))
                .child(line)
        };
        let _ = theme;
        row.into_any_element()
    }
}
