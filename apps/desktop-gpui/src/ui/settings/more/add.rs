//! `AddEnvironmentDialog.tsx`: pair another environment with a host and pairing code (or a
//! pasted pairing link), or pair a saved one again over another address as a new route.

use crate::i18n::{t, t_with};
use crate::ui::settings::kit::jsx;
use crate::environment::EnvId;
use crate::environment::pairing::parse_pairing_url_fields;
use crate::environment::ssh::{self, DiscoveredHost};
use crate::state::{Stores, ToastKind};
use crate::ui::details::overlay;
use crate::ui::dialog;
use crate::ui::settings::kit;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Remote,
    Ssh,
}

pub struct AddEnvironmentDialog {
    stores: Stores,
    /// "Add a route to {environment}": the machine the new address must reach.
    route_target: Option<(EnvId, String)>,
    mode: Mode,
    host: Entity<InputState>,
    code: Entity<InputState>,
    ssh_host: Entity<InputState>,
    ssh_user: Entity<InputState>,
    ssh_port: Entity<InputState>,
    /// The hosts of `~/.ssh/config` and `known_hosts`, read each time SSH is picked.
    ssh_hosts: Option<Vec<DiscoveredHost>>,
    suggestions_open: bool,
    highlighted: Option<usize>,
    adding: bool,
    error: Option<String>,
    focus: FocusHandle,
    /// Bumped when the dialog closes, so a late answer is dropped.
    session: u64,
    _subscriptions: Vec<Subscription>,
}

/// Opens the dialog; `route_target` pairs that environment again instead of adding one.
pub(crate) fn open_add_environment(
    stores: &Stores,
    route_target: Option<(EnvId, String)>,
    window: &mut Window,
    cx: &mut App,
) {
    let dialog = cx.new(|cx| AddEnvironmentDialog::new(stores, route_target, window, cx));
    let focus = dialog.read(cx).host.read(cx).focus_handle(cx);
    overlay::open(dialog.into(), &focus, window, cx);
}

/// `openAddEnvironment(host)`: the dialog with its address filled in.
pub(crate) fn open_add_environment_at(stores: &Stores, host: Option<&str>, window: &mut Window, cx: &mut App) {
    let dialog = cx.new(|cx| AddEnvironmentDialog::new(stores, None, window, cx));
    let input = dialog.read(cx).host.clone();
    if let Some(host) = host {
        input.update(cx, |state, cx| state.set_value(host.to_owned(), window, cx));
    }
    let focus = input.read(cx).focus_handle(cx);
    overlay::open(dialog.into(), &focus, window, cx);
}

impl AddEnvironmentDialog {
    fn new(
        stores: &Stores,
        route_target: Option<(EnvId, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let host = cx.new(|cx| InputState::new(window, cx).placeholder("backend.example.com"));
        let code = cx.new(|cx| InputState::new(window, cx).placeholder(t("PAIRCODE")));
        let ssh_host = cx.new(|cx| InputState::new(window, cx).placeholder(t("Search hosts or type devbox")));
        let ssh_user = cx.new(|cx| InputState::new(window, cx).placeholder("root"));
        let ssh_port = cx.new(|cx| InputState::new(window, cx).placeholder("22"));
        let mut subscriptions = vec![
            // `handleSavedBackendHostChange`: a pasted pairing link fills both fields.
            cx.subscribe_in(&host, window, |this, state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let value = state.read(cx).value().to_string();
                    if let Some((host, code)) = parse_pairing_url_fields(&value) {
                        state.update(cx, |state, cx| state.set_value(host, window, cx));
                        this.code
                            .update(cx, |state, cx| state.set_value(code, window, cx));
                    }
                }
                InputEvent::PressEnter { .. } => this.add(window, cx),
                _ => {}
            }),
            cx.subscribe_in(&code, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.add(window, cx);
                }
            }),
            cx.subscribe_in(&ssh_host, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.suggestions_open = true;
                    this.highlighted = None;
                    cx.notify();
                }
                InputEvent::Focus => {
                    this.suggestions_open = true;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    let picked = this
                        .highlighted
                        .filter(|_| this.suggestions_open)
                        .and_then(|index| this.suggestions(cx).get(index).cloned());
                    this.suggestions_open = false;
                    match picked {
                        Some(host) => this.pick_host(host, window, cx),
                        None => this.add(window, cx),
                    }
                }
                _ => {}
            }),
        ];
        for input in [&ssh_user, &ssh_port] {
            subscriptions.push(cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.add(window, cx);
                }
            }));
        }
        Self {
            stores: stores.clone(),
            route_target,
            mode: Mode::Remote,
            host,
            code,
            ssh_host,
            ssh_user,
            ssh_port,
            ssh_hosts: None,
            suggestions_open: false,
            highlighted: None,
            adding: false,
            error: None,
            focus: cx.focus_handle(),
            session: 0,
            _subscriptions: subscriptions,
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.session += 1;
        overlay::close(window, cx);
    }

    /// Picks SSH and reads the hosts the user's SSH knows (`desktopSshHostsStateAtom`).
    fn pick_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.adding || self.mode == mode {
            return;
        }
        self.mode = mode;
        self.error = None;
        if mode == Mode::Ssh {
            let home = dirs::home_dir();
            let found = self.stores.client.spawn(async move {
                home.map(|home| ssh::discover(&home)).unwrap_or_default()
            });
            cx.spawn(async move |this, cx| {
                let found = found.recv().await.unwrap_or_default();
                let _ = this.update(cx, |this, cx| {
                    this.ssh_hosts = Some(found);
                    cx.notify();
                });
            })
            .detach();
            let focus = self.ssh_host.read(cx).focus_handle(cx);
            focus.focus(window, cx);
        }
        cx.notify();
    }

    /// The discovered hosts not saved here yet, filtered by what is typed.
    fn suggestions(&self, cx: &App) -> Vec<DiscoveredHost> {
        let Some(hosts) = &self.ssh_hosts else { return Vec::new() };
        let saved: Vec<String> = self
            .stores
            .environments
            .read(cx)
            .catalog
            .environments
            .iter()
            .flat_map(|e| e.routes.iter())
            .filter_map(|r| match r {
                crate::environment::catalog::SavedRoute::Ssh { target, .. } => Some([target.alias.clone(), ssh::format_target(target)]),
                _ => None,
            })
            .flatten()
            .collect();
        let unsaved: Vec<DiscoveredHost> = hosts
            .iter()
            .filter(|h| {
                !saved.contains(&h.target.alias) && (h.from_config || !saved.contains(&ssh::format_target(&h.target)))
            })
            .cloned()
            .collect();
        let query = self.ssh_host.read(cx).value().to_string();
        ssh::filter_hosts(&unsaved, &query).into_iter().cloned().collect()
    }

    /// `handleSelectSshHostSuggestion`: resolves the alias with `ssh -G`, fills the fields, and
    /// connects.
    fn pick_host(&mut self, host: DiscoveredHost, window: &mut Window, cx: &mut Context<Self>) {
        self.suggestions_open = false;
        self.ssh_host.update(cx, |state, cx| state.set_value(host.target.alias.clone(), window, cx));
        let alias = host.target.alias.clone();
        let resolved = self.stores.client.spawn(async move { ssh::resolve(&alias).await });
        let session = self.session;
        cx.spawn_in(window, async move |this, cx| {
            let resolved = resolved.recv().await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.session != session {
                    return;
                }
                match resolved {
                    Ok(Ok(target)) => {
                        this.ssh_user.update(cx, |s, cx| s.set_value(target.username.clone().unwrap_or_default(), window, cx));
                        this.ssh_port.update(cx, |s, cx| {
                            s.set_value(target.port.map(|p| p.to_string()).unwrap_or_default(), window, cx)
                        });
                        this.connect_ssh(target, cx);
                    }
                    Ok(Err(failure)) => {
                        this.error = Some(ssh::format_error(&failure.detail));
                        cx.notify();
                    }
                    Err(_) => {}
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// `connectSavedBackendSshTarget`.
    fn connect_ssh(&mut self, target: crate::environment::catalog::SshTarget, cx: &mut Context<Self>) {
        if self.adding {
            return;
        }
        self.adding = true;
        self.error = None;
        cx.notify();
        let http = self.stores.client.http_client();
        let expected = self.route_target.as_ref().map(|(env, _)| env.as_str().to_owned());
        let alias = target.alias.clone();
        let reply = self
            .stores
            .client
            .spawn(async move { ssh::provision(&http, &target, expected.as_deref()).await });
        let session = self.session;
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err(t("Failed to connect SSH host.")));
            let _ = this.update(cx, |this, cx| {
                if this.session != session {
                    return;
                }
                this.adding = false;
                let result = match result {
                    Ok(saved) if this.route_target.is_none() => {
                        match this.stores.environments.read(cx).catalog.assert_known_address(&saved) {
                            Ok(()) => Ok(saved),
                            Err(message) => {
                                // Not registered, so the forward it opened is not kept.
                                for route in saved.routes {
                                    if let crate::environment::catalog::SavedRoute::Ssh { target, .. } = route {
                                        this.stores.client.spawn(async move { ssh::disconnect(&target).await });
                                    }
                                }
                                Err(message)
                            }
                        }
                    }
                    other => other,
                };
                match result {
                    Ok(saved) => {
                        this.stores.register_environment(saved, cx);
                        let (title, description) = match &this.route_target {
                            Some((_, target)) => (
                                t("Route added"),
                                t_with(
                                    "{environment} can now be reached over SSH {host}.",
                                    &[("environment", target), ("host", &alias)],
                                ),
                            ),
                            None => (
                                t("Environment connected"),
                                t_with("{host} is ready over an SSH-managed tunnel.", &[("host", &alias)]),
                            ),
                        };
                        this.stores.toast(ToastKind::Success, title, Some(description.into()), Some(5), cx);
                        this.session += 1;
                        if let Some(window) = cx.active_window() {
                            let _ = window.update(cx, |_, window, cx| overlay::close(window, cx));
                        }
                    }
                    Err(message) => this.error = Some(message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `handleAddSavedBackend`.
    fn add(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.adding {
            return;
        }
        if self.mode == Mode::Ssh {
            let parsed = ssh::parse_manual_target(
                &self.ssh_host.read(cx).value(),
                &self.ssh_user.read(cx).value(),
                &self.ssh_port.read(cx).value(),
            );
            match parsed {
                Ok(target) => self.connect_ssh(target, cx),
                Err(message) => {
                    self.error = Some(message);
                    cx.notify();
                }
            }
            return;
        }
        let host = self.host.read(cx).value().to_string();
        let code = self.code.read(cx).value().to_string();
        // `parseRemotePairingFields` refuses empty fields before anything is sent.
        if let Err(message) = crate::environment::pairing::resolve_pairing_target(&host, &code) {
            self.fail(message, cx);
            return;
        }
        self.adding = true;
        self.error = None;
        cx.notify();
        let http = self.stores.client.http_client();
        let connect = self.stores.client.connect_state();
        let expected = self.route_target.as_ref().map(|(env, _)| env.as_str().to_owned());
        let primary = self.stores.environments.read(cx).primary_id.clone();
        let reply = self.stores.client.spawn(async move {
            crate::client::pair(&http, &host, &code, expected.as_deref(), connect.key()).await
        });
        let session = self.session;
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err(t("Failed to add backend.")));
            let _ = this.update(cx, |this, cx| {
                if this.session != session {
                    return;
                }
                this.adding = false;
                let unknown = match &result {
                    Ok(saved) if this.route_target.is_none() => {
                        this.stores.environments.read(cx).catalog.assert_known_address(saved).err()
                    }
                    _ => None,
                };
                match result {
                    Ok(saved) if primary.as_deref() == Some(saved.environment_id.as_str()) => {
                        this.fail("That address reaches this device's own environment.".into(), cx);
                    }
                    Ok(_) if unknown.is_some() => this.fail(unknown.clone().unwrap_or_default(), cx),
                    Ok(saved) => {
                        let label = saved.label.clone();
                        this.stores.register_environment(saved, cx);
                        let (title, description) = match &this.route_target {
                            Some((_, target)) => (
                                t("Route added"),
                                t_with("{environment} now has another way to connect.", &[("environment", target)]),
                            ),
                            None => (
                                t("Backend added"),
                                t("The environment is saved and will reconnect on app startup."),
                            ),
                        };
                        let _ = label;
                        this.stores.toast(
                            ToastKind::Success,
                            title,
                            Some(description.into()),
                            Some(5),
                            cx,
                        );
                        this.session += 1;
                        if let Some(window) = cx.active_window() {
                            let _ = window.update(cx, |_, window, cx| overlay::close(window, cx));
                        }
                    }
                    Err(message) => this.fail(message, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        self.error = Some(message.clone());
        self.stores.toast(
            ToastKind::Error,
            t("Could not add backend"),
            Some(message.into()),
            Some(5),
            cx,
        );
        cx.notify();
    }

    /// `renderConnectionModeCard`.
    #[allow(clippy::too_many_arguments)]
    fn mode_card(
        &self,
        id: &'static str,
        title: &'static str,
        description: &'static str,
        icon: Lucide,
        selected: bool,
        enabled: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let hover = theme.muted.opacity(0.4);
        h_flex()
            .id(id)
            .flex_1()
            .min_w_0()
            .min_h(px(96.))
            .items_start()
            .gap_3()
            .rounded(px(8.))
            .border_1()
            .p_4()
            .map(|d| {
                if selected {
                    d.border_color(theme.primary.opacity(0.5))
                        .bg(theme.primary.opacity(0.05))
                } else {
                    d.border_color(theme.border.opacity(0.6))
                        .when(enabled, |d| d.hover(move |s| s.bg(hover)))
                }
            })
            .when(!enabled, |d| d.opacity(0.64))
            .child(
                div()
                    .mt_0p5()
                    .size(px(32.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .border_1()
                    .map(|d| {
                        if selected {
                            d.border_color(theme.primary.opacity(0.3))
                                .bg(theme.primary.opacity(0.1))
                                .text_color(theme.primary)
                        } else {
                            d.border_color(theme.border.opacity(0.7))
                                .bg(theme.background)
                                .text_color(theme.muted_foreground)
                        }
                    })
                    .child(lucide(icon).size(px(16.))),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .tw_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child(t(title)),
                    )
                    .child(
                        div()
                            .mt_1()
                            .tw(12., 19.5)
                            .text_color(theme.muted_foreground)
                            .child(t(description)),
                    ),
            )
    }
}

impl AddEnvironmentDialog {
    /// `renderSshFields`.
    fn render_ssh(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let adding = self.adding;
        let label = |text: String| {
            div()
                .mb(px(6.))
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(text)
        };
        let focused = self.ssh_host.read(cx).focus_handle(cx).is_focused(window);
        let suggestions = self.suggestions(cx);
        let loading = self.ssh_hosts.is_none();
        let has_content = loading || !self.ssh_hosts.as_ref().is_some_and(|h| h.is_empty());
        let mut host_field = div()
            .relative()
            .child(label(jsx("SSH host or alias")))
            .child(
                kit::input_field(&self.ssh_host, 718., false, cx)
                    .w_full()
                    // `openOnInputClick`.
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.suggestions_open = true;
                            cx.notify();
                        }),
                    ),
            );
        if self.suggestions_open && focused && has_content {
            let typed = self.ssh_host.read(cx).value().trim().to_owned();
            let list = if loading {
                vec![div().px_3().py_2().tw_xs().text_color(theme.muted_foreground).child(jsx("Loading hosts…")).into_any_element()]
            } else if suggestions.is_empty() {
                vec![div()
                    .px_3()
                    .py_2()
                    .tw_sm()
                    .text_color(theme.muted_foreground)
                    .child(crate::i18n::t_text("No hosts match \"{1}\".", &[&typed], None))
                    .into_any_element()]
            } else {
                suggestions
                    .iter()
                    .enumerate()
                    .map(|(index, host)| {
                        let address = ssh::format_target(&host.target);
                        let picked = host.clone();
                        let highlighted = self.highlighted == Some(index);
                        crate::ui::popup::item(SharedString::from(format!("ssh-host-{index}")), cx)
                            .h(px(32.))
                            .when(highlighted, |d| d.bg(theme.accent))
                            .child(div().flex_none().truncate().tw_sm().font_weight(FontWeight::MEDIUM).child(host.target.alias.clone()))
                            .child(if address != host.target.alias {
                                div().flex_1().min_w_0().truncate().tw_xs().text_color(theme.muted_foreground).child(address)
                            } else {
                                div().flex_1()
                            })
                            .children(
                                (index < 9)
                                    .then(|| crate::ui::keys::thread_jump_label(index, cx))
                                    .flatten()
                                    .map(|label| crate::ui::keys::menu_shortcut(label, cx)),
                            )
                            // Picks on press: releasing over a closed list would miss it.
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.pick_host(picked.clone(), window, cx)
                                }),
                            )
                            .into_any_element()
                    })
                    .collect()
            };
            host_field = host_field.child(
                deferred(
                    crate::ui::popup::surface(cx)
                        .id("ssh-host-suggestions")
                        .occlude()
                        .absolute()
                        .top_full()
                        .left_0()
                        .right_0()
                        .mt_1()
                        .max_h(px(288.))
                        .overflow_y_scroll()
                        .p_1()
                        .children(list),
                )
                .with_priority(100),
            );
        }
        let error = self.error.clone();
        let button_label = t(if adding {
            "Adding…"
        } else if self.route_target.is_some() {
            "Add route"
        } else {
            "Add environment"
        });
        v_flex()
            .gap_3()
            .child(host_field)
            .child(
                h_flex()
                    .items_start()
                    .gap_3()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(label(t("Username")))
                            .child(kit::input_field(&self.ssh_user, 594., false, cx).w_full()),
                    )
                    .child(
                        v_flex()
                            .w(px(112.))
                            .flex_none()
                            .child(label(jsx("Port")))
                            .child(kit::input_field(&self.ssh_port, 110., false, cx).w_full()),
                    ),
            )
            .children(error.map(|error| {
                div()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.danger.opacity(0.32))
                    .bg(theme.danger.opacity(0.04))
                    .px_3()
                    .py_2()
                    .tw_sm()
                    .text_color(crate::theme::extra(cx).error_foreground)
                    .child(error)
            }))
            .child(
                kit::outline_button("add-ssh-submit", Some(Lucide::Plus), button_label, !adding, cx)
                    .w_full()
                    .justify_center()
                    .when(!adding, |b| b.on_click(cx.listener(|this, _, window, cx| this.add(window, cx)))),
            )
            .into_any_element()
    }
}

impl Render for AddEnvironmentDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (title, description) = match &self.route_target {
            Some((_, label)) => (
                t_with("Add a route to {environment}", &[("environment", label)]),
                t("Pair this machine again over another address, such as its Tailscale name. It joins the existing routes instead of adding a second machine."),
            ),
            None => (
                t("Add Environment"),
                t("Pair another environment to this client."),
            ),
        };
        let field = |label: String, input: &Entity<InputState>, width: Option<f32>, cx: &App| {
            v_flex()
                .when_some(width, |d, w| d.w(px(w)).flex_none())
                .when(width.is_none(), |d| d.flex_1().min_w_0())
                .child(
                    div()
                        .mb(px(6.))
                        .tw_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(label),
                )
                .child(
                    kit::input_field(input, width.unwrap_or(400.) - 2., false, cx)
                        .w_full(),
                )
        };
        let adding = self.adding;
        let button_label = t(if adding {
            "Adding…"
        } else if self.route_target.is_some() {
            "Add route"
        } else {
            "Add environment"
        });
        let ssh_mode = self.mode == Mode::Ssh;
        let cards = h_flex()
            .gap_3()
            .child(
                self.mode_card(
                    "add-mode-remote",
                    "Remote link",
                    "Enter a backend host and pairing code.",
                    Lucide::ChevronsLeftRightEllipsis,
                    !ssh_mode,
                    !adding,
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| this.pick_mode(Mode::Remote, window, cx))),
            )
            .child(
                self.mode_card(
                    "add-mode-ssh",
                    "SSH",
                    "Use local SSH config, agent, and tunnels for the backend.",
                    Lucide::Terminal,
                    ssh_mode,
                    !adding,
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| this.pick_mode(Mode::Ssh, window, cx))),
            );
        let body = v_flex().gap_4().child(cards);
        let body = if ssh_mode {
            body.child(self.render_ssh(window, cx))
        } else {
            body
            .child(
                v_flex()
                    .gap_3()
                    .child(
                        h_flex()
                            .items_start()
                            .gap_3()
                            .child(field(jsx("Host"), &self.host, None, cx))
                            .child(field(t("Pairing code"), &self.code, Some(160.), cx)),
                    )
                    .child(
                        div()
                            .mt_1()
                            .tw(10., 14.)
                            .text_color(theme.muted_foreground)
                            .child(jsx("Paste a full pairing URL here to fill both fields automatically.")),
                    ),
            )
            .children(self.error.clone().map(|error| {
                div().tw_xs().text_color(theme.danger).child(error)
            }))
            .child(
                kit::outline_button(
                    "add-environment-submit",
                    Some(Lucide::Plus),
                    button_label,
                    !adding,
                    cx,
                )
                .w_full()
                .justify_center()
                .when(!adding, |b| {
                    b.on_click(cx.listener(|this, _, window, cx| this.add(window, cx)))
                }),
            )
        };
        dialog::overlay("add-environment-dialog", cx)
            .track_focus(&self.focus)
            .capture_action(cx.listener(
                |this, _: &gpui_kit::component::input::Escape, window, cx| {
                    cx.stop_propagation();
                    if this.mode == Mode::Ssh && this.suggestions_open {
                        this.suggestions_open = false;
                        cx.notify();
                        return;
                    }
                    this.close(window, cx);
                },
            ))
            // The thread jump chords pick the Nth host while the list shows.
            .capture_action(cx.listener(|this, jump: &crate::ui::keys::ThreadJump, window, cx| {
                if this.mode != Mode::Ssh
                    || !this.suggestions_open
                    || !this.ssh_host.read(cx).focus_handle(cx).is_focused(window)
                {
                    return;
                }
                if let Some(host) = this.suggestions(cx).get(jump.index).cloned() {
                    cx.stop_propagation();
                    this.suggestions_open = false;
                    this.pick_host(host, window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &gpui_kit::component::input::MoveDown, _, cx| {
                if this.mode == Mode::Ssh && this.suggestions_open {
                    let count = this.suggestions(cx).len();
                    if count > 0 {
                        cx.stop_propagation();
                        this.highlighted = Some(this.highlighted.map_or(0, |i| (i + 1) % count));
                        cx.notify();
                    }
                }
            }))
            .capture_action(cx.listener(|this, _: &gpui_kit::component::input::MoveUp, _, cx| {
                if this.mode == Mode::Ssh && this.suggestions_open {
                    let count = this.suggestions(cx).len();
                    if count > 0 {
                        cx.stop_propagation();
                        this.highlighted = Some(this.highlighted.map_or(count - 1, |i| (i + count - 1) % count));
                        cx.notify();
                    }
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close(window, cx);
                }
            }))
            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
            .child(
                dialog::popup("add-environment-popup", 768., cx)
                    .child(dialog::header(title, Some(description.into()), cx))
                    .child(div().px_6().pb_6().child(body))
                    .child(
                        dialog::close_button("add-environment-close", cx)
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    ),
            )
    }
}
