//! What Sharing & access, Maintenance, Labs and About keep between renders, the dialogs they
//! open, and the small parts they share: `xs` buttons, a server switch with its default,
//! `FoldedSettingsSection`, and `EnvironmentMachineIcon`.

use crate::i18n::{t, t_ctx};
use super::SettingsView;
use super::access::AccessState;
use super::kit::{self, Layer, Row};
use super::maintenance::CleanupState;
use crate::ui::dialog::{self, Variant};
use crate::ui::tracked::tracked;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

pub(super) enum PaneDialog {
    CreateLink {
        scopes: Vec<&'static str>,
        creating: bool,
    },
    UseInAnotherApp,
    BackgroundActivity,
    /// `dialogs.confirm`, such as Diagnostics' SIGKILL.
    Confirm(dialog::Confirm),
    /// Turning network access on or off.
    NetworkAccess(crate::exposure::Mode),
    /// "Set up Tailscale HTTPS?" for this MagicDNS endpoint.
    TailscaleSetup(Value),
    TailscaleDisable,
    /// `ProjectFaviconPickerDialog`.
    FaviconPicker,
    /// `UpdateTrackSwitchDialog` toward this track.
    UpdateTrack(String),
}

pub(super) struct Panes {
    pub access: AccessState,
    pub cleanup: CleanupState,
    pub diagnostics: super::diagnostics::DiagnosticsState,
    pub network: super::network::NetworkState,
    pub dialog: Option<PaneDialog>,
    pub dialog_focus: FocusHandle,
    pub pairing_label: Entity<InputState>,
    /// The age fields of the two retention rules, browser artifacts then logs.
    pub retention: [Entity<InputState>; 2],
    pub skipped_runs: Entity<InputState>,
    /// The advanced background activity intervals, in `INTERVAL_FIELDS` order.
    pub intervals: [Entity<InputState>; 4],
    _subscriptions: Vec<Subscription>,
}

impl Panes {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let pairing_label =
            cx.new(|cx| InputState::new(window, cx).placeholder("e.g. Living room iPad"));
        let aligned = |align: TextAlign, window: &mut Window, cx: &mut Context<SettingsView>| {
            cx.new(|cx| {
                let mut state = InputState::new(window, cx);
                state.set_text_align(align, cx);
                state
            })
        };
        // `NumberFieldInput` centers its value; the retention ages are `text-right`.
        let retention = [(); 2].map(|_| aligned(TextAlign::Right, window, cx));
        let skipped_runs = aligned(TextAlign::Center, window, cx);
        let intervals = [(); 4].map(|_| aligned(TextAlign::Center, window, cx));
        let stores = crate::state::Stores::get(cx);
        let mut subscriptions = vec![
            cx.observe(&stores.streams, |this, streams, cx| {
                let item = streams
                    .read(cx)
                    .items
                    .get(super::access::STREAM_KEY)
                    .cloned();
                if let Some(item) = item {
                    this.panes.access.fold(&item);
                }
            }),
            cx.subscribe_in(
                &pairing_label,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        this.create_pairing_link(window, cx);
                    }
                },
            ),
            cx.subscribe(&skipped_runs, |this, state, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    let value = state.read(cx).value().trim().to_owned();
                    this.commit_skipped_runs(&value, cx);
                }
            }),
        ];
        for (index, input) in retention.iter().enumerate() {
            subscriptions.push(
                cx.subscribe(
                    input,
                    move |this, state, event: &InputEvent, cx| match event {
                        InputEvent::Blur | InputEvent::PressEnter { .. } => {
                            let value = state.read(cx).value().trim().to_owned();
                            let enter = matches!(event, InputEvent::PressEnter { .. });
                            this.commit_retention(index, &value, enter, cx);
                        }
                        InputEvent::Change => this.edit_retention(index, cx),
                        InputEvent::Focus => {}
                    },
                ),
            );
        }
        for (index, input) in intervals.iter().enumerate() {
            subscriptions.push(
                cx.subscribe(input, move |this, state, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                        let value = state.read(cx).value().trim().to_owned();
                        this.commit_interval(index, &value, cx);
                    }
                }),
            );
        }
        let export = super::diagnostics::ExportState::new(window, cx);
        let network = super::network::NetworkState::new(window, cx);
        Self {
            network,
            access: AccessState::default(),
            cleanup: CleanupState::default(),
            diagnostics: super::diagnostics::DiagnosticsState::new(export),
            dialog: None,
            dialog_focus: cx.focus_handle(),
            pairing_label,
            retention,
            skipped_runs,
            intervals,
            _subscriptions: subscriptions,
        }
    }
}

impl Panes {
    /// The text fields these panes own, so "/" types into them instead of jumping to search.
    pub fn inputs(&self) -> Vec<Entity<InputState>> {
        let mut inputs = vec![self.pairing_label.clone(), self.skipped_runs.clone()];
        inputs.extend(self.retention.iter().cloned());
        inputs.extend(self.intervals.iter().cloned());
        inputs.extend(self.diagnostics.export.inputs.iter().cloned());
        inputs.push(self.network.port_input.clone());
        inputs
    }
}

impl SettingsView {
    /// Fetches what a newly opened pane shows beyond the settings and its stream.
    pub(super) fn load_pane(&mut self, cx: &mut Context<Self>) {
        match self.pane {
            super::Pane::Access => {
                self.load_session(cx);
                self.load_network(cx);
            }
            super::Pane::Diagnostics => self.load_diagnostics(cx),
            super::Pane::Licenses => self.load_licenses(cx),
            _ => {}
        }
    }

    pub(super) fn close_pane_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.panes.dialog = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// The open dialog over the whole settings modal.
    pub(super) fn render_pane_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if let Some(PaneDialog::Confirm(confirm)) = self.panes.dialog.as_ref() {
            let view = cx.entity().downgrade();
            return Some(
                dialog::confirm(
                    confirm,
                    &self.panes.dialog_focus,
                    move |window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.panes.diagnostics.signaling = None;
                            this.panes.diagnostics.signaling_tree.clear();
                            this.close_pane_dialog(window, cx);
                        });
                    },
                    cx,
                )
                .into_any_element(),
            );
        }
        let popup = match self.panes.dialog.as_ref()? {
            PaneDialog::CreateLink { scopes, creating } => {
                let (scopes, creating) = (scopes.clone(), *creating);
                self.render_create_link(&scopes, creating, window, cx)
            }
            PaneDialog::UseInAnotherApp => self.render_use_in_another_app(cx),
            PaneDialog::BackgroundActivity => self.render_background_dialog(window, cx),
            PaneDialog::NetworkAccess(mode) => {
                let mode = *mode;
                self.render_network_dialog(mode, cx)
            }
            PaneDialog::TailscaleSetup(endpoint) => {
                let endpoint = endpoint.clone();
                self.render_tailscale_setup_dialog(&endpoint, cx)
            }
            PaneDialog::TailscaleDisable => self.render_tailscale_disable_dialog(cx),
            PaneDialog::FaviconPicker => self.render_favicon_picker(cx),
            PaneDialog::UpdateTrack(channel) => {
                let channel = channel.clone();
                self.render_track_switch(&channel, cx)
            }
            PaneDialog::Confirm(_) => return None,
        };
        let close =
            cx.listener(|this, _: &ClickEvent, window, cx| this.close_pane_dialog(window, cx));
        Some(
            dialog::overlay("pane-dialog", cx)
                .track_focus(&self.panes.dialog_focus)
                .capture_action(cx.listener(
                    |this, _: &gpui_kit::component::input::Escape, window, cx| {
                        cx.stop_propagation();
                        this.close_pane_dialog(window, cx);
                    },
                ))
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_pane_dialog(window, cx);
                    }
                }))
                .on_click(close)
                .child(popup)
                .into_any_element(),
        )
    }

    /// A server switch whose built-in default is `default` (`DEFAULT_SERVER_SETTINGS`).
    pub(super) fn server_flag(
        &self,
        id: &'static str,
        title: &'static str,
        description: impl IntoElement,
        key: &'static str,
        default: bool,
        cx: &App,
    ) -> Row {
        let value = self
            .settings(cx)
            .get(key)
            .and_then(Value::as_bool)
            .unwrap_or(default);
        let (reset, toggle) = (self.stores.clone(), self.stores.clone());
        kit::row(id, t(title))
            .desc(description)
            .marker(self.default_marker(id, value != default, on_off(value), on_off(default), cx))
            .reset(value != default, move |_, _| {
                super::patch(&reset, json!({ key: default }))
            })
            .control(kit::switch(
                id,
                value,
                true,
                move |checked, _, _| super::patch(&toggle, json!({ key: checked })),
                cx,
            ))
    }

    /// `SettingInheritance` for a value set on this environment or left at its default.
    pub(super) fn default_marker(
        &self,
        id: &'static str,
        set: bool,
        value: impl Into<SharedString>,
        default: impl Into<SharedString>,
        cx: &App,
    ) -> AnyElement {
        kit::inheritance(
            id,
            if set {
                "Set on the environment"
            } else {
                "Built-in default"
            },
            self.environment_label(cx).into(),
            vec![
                Layer {
                    label: t("Environment").into(),
                    value: if set { value.into() } else { t("Inherits").into() },
                    effective: set,
                    set,
                },
                Layer {
                    label: t_ctx("Default", "built-in default value").into(),
                    value: default.into(),
                    effective: !set,
                    set: true,
                },
            ],
            cx,
        )
    }
}

fn on_off(value: bool) -> String {
    t_ctx(if value { "On" } else { "Off" }, "setting value")
}

/// `Button size="xs"`: 24px tall, 7px across, 12px text, in one of the dialog variants.
pub(super) fn xs_button(
    id: impl Into<ElementId>,
    icon: Option<Lucide>,
    label: impl Into<SharedString>,
    variant: Variant,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let extra = crate::theme::extra(cx);
    let (text, icon_color) = match variant {
        Variant::Primary => (theme.primary_foreground, theme.primary_foreground),
        Variant::DestructiveOutline => (extra.error_foreground, extra.error_foreground),
        Variant::Destructive => (white(), white()),
        Variant::GhostMuted => (theme.muted_foreground, theme.muted_foreground),
        Variant::Outline | Variant::Ghost => (theme.foreground, theme.muted_foreground),
    };
    dialog::button_with(id, None, "", variant, enabled, cx)
        .h(px(24.))
        .px(px(7.))
        .gap(px(6.))
        .tw_xs()
        .text_color(text)
        .children(icon.map(|icon| {
            lucide(icon)
                .size(px(12.))
                .mx(px(-2.))
                .text_color(icon_color)
        }))
        .child(tracked(label.into(), 0.))
}

/// `Button size="sm" variant="outline"` whose label keeps Chromium's width: GPUI rounds each
/// text run up, which leaves a lone button a pixel wider than the web's.
pub(super) fn sm_outline(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    kit::outline_button(id, None, "", enabled, cx).child(tracked(label.into(), 0.))
}

/// `Button size="sm"` in a dialog variant: 28px tall, 9px across.
pub(super) fn sm_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    variant: Variant,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    dialog::button_with(id, None, "", variant, enabled, cx)
        .h(px(28.))
        .px(px(9.))
        .gap(px(6.))
        .child(tracked(label.into(), 0.))
}

/// `Button size="icon-micro" variant="ghost-muted"` around a 14px icon, as `PolicyTooltip`.
pub(super) fn info_button(id: impl Into<ElementId>, tooltip: &'static str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (accent, foreground) = (theme.accent, theme.foreground);
    div()
        .id(id.into())
        .size(px(20.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .text_color(theme.muted_foreground)
        .hover(move |s| s.bg(accent).text_color(foreground))
        .tooltip(crate::ui::widgets::tip(t(tooltip)))
        .child(lucide(Lucide::Info).size(px(14.)))
        .into_any_element()
}

/// `EnvironmentMachineIcon` for a `resolveEnvironmentMachineKind` value.
pub(super) fn machine_icon(kind: &str) -> Icon {
    match kind {
        "cloud" => lucide(Lucide::Cloud),
        "desktop" => lucide(Lucide::Monitor),
        "laptop" => lucide(Lucide::Laptop),
        "linux" => Icon::empty().path("app-icons/Linux.svg"),
        "mac-mini" => Icon::empty().path("app-icons/MacMini.svg"),
        "mac-studio" => Icon::empty().path("app-icons/MacStudio.svg"),
        _ => lucide(Lucide::Server),
    }
}

/// `ENVIRONMENT_MACHINE_KINDS` with `ENVIRONMENT_MACHINE_KIND_LABELS`.
pub(super) const MACHINE_KINDS: &[(&str, &str)] = &[
    ("server", "Server"),
    ("cloud", "Cloud VM"),
    ("linux", "Linux/WSL"),
    ("desktop", "Desktop"),
    ("laptop", "Laptop"),
    ("mac-mini", "Mini PC"),
    ("mac-studio", "Workstation"),
];

/// `FoldedSettingsSection` with its header inside the card: a 44px trigger with a chevron,
/// the title and a summary, the controls at the end, and the rows below while open.
pub(super) struct Folded {
    pub id: &'static str,
    pub open: bool,
    pub title: &'static str,
    pub summary: Option<String>,
    pub control: Option<AnyElement>,
    pub collapsed: Option<AnyElement>,
    pub rows: Vec<AnyElement>,
}

pub(super) fn folded(
    folded: Folded,
    on_toggle: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let divider = theme.border.opacity(0.5);
    let header = h_flex()
        .flex_wrap()
        .gap_x_4()
        .px_4()
        .child(
            h_flex()
                .id(folded.id)
                .min_h(px(44.))
                .min_w_0()
                .flex_1()
                .flex_basis(px(160.))
                .py_2()
                .gap_2()
                .cursor_pointer()
                .on_click(move |_, window, cx| on_toggle(window, cx))
                .child(
                    lucide(if folded.open {
                        Lucide::ChevronDown
                    } else {
                        Lucide::ChevronRight
                    })
                    .size(px(16.))
                    .flex_none()
                    .text_color(theme.muted_foreground),
                )
                .child(
                    div()
                        .flex_none()
                        .tw_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(t(folded.title)),
                )
                .children(folded.summary.filter(|s| !s.is_empty()).map(|summary| {
                    div()
                        .min_w_0()
                        .truncate()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(summary)
                })),
        )
        .children(
            folded
                .control
                .map(|control| h_flex().ml_auto().max_w_full().py(px(6.)).child(control)),
        );
    let body = if folded.open {
        Some(v_flex().border_t_1().border_color(divider).children(
            folded.rows.into_iter().enumerate().map(|(index, row)| {
                div()
                    .when(index > 0, |d| d.border_t_1().border_color(divider))
                    .child(row)
            }),
        ))
    } else {
        None
    };
    let collapsed = (!folded.open)
        .then_some(folded.collapsed)
        .flatten()
        .map(|content| div().border_t_1().border_color(divider).child(content));
    v_flex()
        .rounded(px(12.))
        .border_1()
        .border_color(theme.border.opacity(0.6))
        .bg(theme
            .background
            .blend(crate::theme::extra(cx).card.opacity(0.4)))
        .shadow(kit::shadow_xs())
        .child(header)
        .children(collapsed)
        .children(body)
        .into_any_element()
}

/// The `ui/input` frame at full width (`size="default"`: 32px with its border).
pub(super) fn wide_input(state: &Entity<InputState>, cx: &App) -> Div {
    let theme = cx.theme();
    let frame = div()
        .w_full()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(dialog::control_fill(cx))
        .shadow(dialog::control_shadow());
    crate::ui::widgets::input_focus_ring(frame, &state.read(cx).focus_handle(cx), cx).child(
        gpui_kit::component::input::Input::new(state)
            .appearance(false)
            .h(px(30.))
            .px(px(11.))
            .py_0()
            .text_size(px(14.)),
    )
}

/// Text that wraps like CSS `text-wrap: pretty` (`SettingsRow` descriptions use `text-pretty`):
/// Chromium keeps a lone word off the last line by moving the word before it down too.
pub(super) fn pretty(text: impl Into<SharedString>) -> Pretty {
    Pretty { text: text.into() }
}

pub(super) struct Pretty {
    text: SharedString,
}

type PrettyLines = std::rc::Rc<std::cell::RefCell<Vec<WrappedLine>>>;

/// The text with a break before the last line's lone word's predecessor, when the last of its
/// wrapped lines holds a single word.
fn without_orphan(text: &str, line: &WrappedLine) -> Option<String> {
    let starts: Vec<usize> = line
        .wrap_boundaries
        .iter()
        .filter_map(|b| {
            line.unwrapped_layout
                .runs
                .get(b.run_ix)?
                .glyphs
                .get(b.glyph_ix)
                .map(|g| g.index)
        })
        .collect();
    let last = *starts.last()?;
    if text[last..].trim().contains(char::is_whitespace) {
        return None;
    }
    let previous = starts.len().checked_sub(2).map_or(0, |i| starts[i]);
    let before = text[..last].trim_end();
    let space = before[previous..].rfind(' ')? + previous;
    Some(format!("{}\n{}", &text[..space], &text[space + 1..]))
}

impl Element for Pretty {
    type RequestLayoutState = (PrettyLines, Pixels);
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        _cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let style = window.text_style();
        let rem = window.rem_size();
        let font_size = style.font_size.to_pixels(rem);
        let line_height = style.line_height_in_pixels(rem);
        let lines: PrettyLines = Default::default();
        let cell = lines.clone();
        let text = self.text.clone();
        let layout_id =
            window.request_measured_layout(Style::default(), move |known, available, window, _| {
                let width = known.width.or(match available.width {
                    AvailableSpace::Definite(width) => Some(width),
                    _ => None,
                });
                let shape = |text: SharedString, window: &mut Window| {
                    let run = style.to_run(text.len());
                    window
                        .text_system()
                        .shape_text(text, font_size, &[run], width, None)
                        .map(|lines| lines.into_vec())
                        .unwrap_or_default()
                };
                let mut shaped = shape(text.clone(), window);
                if width.is_some()
                    && let [line] = shaped.as_slice()
                    && let Some(fixed) = without_orphan(&text, line)
                {
                    shaped = shape(fixed.into(), window);
                }
                let rows: usize = shaped.iter().map(|l| l.wrap_boundaries.len() + 1).sum();
                let widest = shaped
                    .iter()
                    .map(|l| l.unwrapped_layout.width)
                    .fold(px(0.), |a, b| a.max(b));
                *cell.borrow_mut() = shaped;
                size(
                    width.map_or(widest, |w| w.min(widest.max(w))),
                    line_height * rows as f32,
                )
            });
        (layout_id, (lines, line_height))
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _layout: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (lines, line_height): &mut Self::RequestLayoutState,
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let mut origin = bounds.origin;
        for line in lines.borrow().iter() {
            let _ = line.paint(
                origin,
                *line_height,
                TextAlign::Left,
                Some(bounds),
                window,
                cx,
            );
            origin.y += *line_height * (line.wrap_boundaries.len() + 1) as f32;
        }
    }
}
