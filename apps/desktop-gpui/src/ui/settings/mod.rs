//! Settings (`apps/web/src/routes/_chat.settings.tsx`, `components/settings`): a modal over the app
//! with the grouped section nav, a breadcrumb header, and one page of sections per nav entry.

mod about;
mod access;
mod agents;
mod appearance;
mod code;
mod devices;
mod diagnostics;
mod form;
pub(crate) mod icon_picker;
mod integrations;
mod issue_trackers;
mod keybindings;
pub(crate) mod kit;
mod labs;
mod licenses;
mod maintenance;
mod more;
mod network;
mod panes;
mod preferences;
mod snapshots;
mod projects;
pub(crate) mod providers;
mod qr;
mod row_layout;
pub(crate) mod scheduled;
pub mod theme_editor;
mod threads;
mod typography;
mod update_track;
pub(crate) mod voice;
mod writing;

use crate::i18n::{t, t_ctx};
use crate::ui::settings::kit::jsx;
use crate::prefs::Prefs;
use crate::state::{Route, Stores};
use crate::theme;
use crate::ui::widgets::{Typography, icon_button, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kit::{Choice, Layer, Row};
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    General,
    Appearance,
    Chat,
    Diffs,
    Keybindings,
    Voice,
    Snapshots,
    Providers,
    Threads,
    Browser,
    Devices,
    ScheduledTasks,
    Projects,
    SourceControl,
    Worktrees,
    Environments,
    Access,
    Secrets,
    Maintenance,
    Labs,
    About,
    Archive,
    /// Reached from Maintenance; the nav keeps Maintenance selected.
    Diagnostics,
    /// Reached from About.
    Licenses,
}

/// `ALL_SETTINGS_NAV_GROUPS` in `settings/settingsSearch.ts`; `None` headings are set apart by
/// space alone. Secrets shows only for servers with secret providers (`render_nav`).
const GROUPS: &[(Option<&str>, &[Pane])] = &[
    (
        None,
        &[
            Pane::General,
            Pane::Appearance,
            Pane::Chat,
            Pane::Diffs,
            Pane::Keybindings,
            Pane::Voice,
            Pane::Snapshots,
        ],
    ),
    (
        Some("Agents"),
        &[
            Pane::Providers,
            Pane::Threads,
            Pane::Browser,
            Pane::Devices,
            Pane::ScheduledTasks,
        ],
    ),
    (
        Some("Code"),
        &[Pane::Projects, Pane::SourceControl, Pane::Worktrees],
    ),
    (
        Some("Connections"),
        &[Pane::Environments, Pane::Access, Pane::Secrets],
    ),
    (
        None,
        &[Pane::Maintenance, Pane::Labs, Pane::About, Pane::Archive],
    ),
];

impl Pane {
    fn label(self) -> &'static str {
        match self {
            Pane::General => "General",
            Pane::Appearance => "Appearance",
            Pane::Chat => "Chat",
            Pane::Diffs => "Diffs & pull requests",
            Pane::Keybindings => "Keybindings",
            Pane::Voice => "Voice",
            Pane::Snapshots => "SnapShots",
            Pane::Providers => "Providers",
            Pane::Threads => "Threads",
            Pane::Browser => "Browser",
            Pane::Devices => "Devices",
            Pane::ScheduledTasks => "Scheduled tasks",
            Pane::Projects => "Projects",
            Pane::SourceControl => "Source control & issues",
            Pane::Worktrees => "Worktrees",
            Pane::Environments => "Environments",
            Pane::Access => "Sharing & access",
            Pane::Secrets => "Secrets",
            Pane::Maintenance => "Maintenance",
            Pane::Labs => "Labs",
            Pane::About => "About",
            Pane::Archive => "Archive",
            Pane::Diagnostics => "Diagnostics",
            Pane::Licenses => "Open source licenses",
        }
    }

    /// The sidebar's label (`SETTINGS_NAV_LABELS`), which may be shorter than the page title.
    fn nav_label(self) -> String {
        match self {
            Pane::SourceControl | Pane::Access => t_ctx(self.label(), "settings navigation item"),
            pane => t(pane.label()),
        }
    }

    fn icon(self) -> Icon {
        let icon = match self {
            Pane::General => Lucide::Settings2,
            Pane::Appearance => Lucide::Palette,
            Pane::Chat => Lucide::MessageSquareText,
            Pane::Diffs => Lucide::FileDiff,
            Pane::Keybindings => Lucide::Keyboard,
            Pane::Voice => Lucide::Mic,
            // `SnapShotIcon` is drawn in `SettingsSidebarNav.tsx`, not taken from lucide.
            Pane::Snapshots => return Icon::empty().path("app-icons/SnapShot.svg"),
            Pane::Providers => Lucide::Bot,
            Pane::Threads => Lucide::MessagesSquare,
            Pane::Browser => Lucide::Globe,
            Pane::Devices => Lucide::Smartphone,
            Pane::ScheduledTasks => Lucide::CalendarClock,
            Pane::Projects => Lucide::PanelsTopLeft,
            Pane::SourceControl => Lucide::GitBranch,
            Pane::Worktrees => Lucide::FolderTree,
            Pane::Environments => Lucide::Server,
            Pane::Access => Lucide::ShieldCheck,
            Pane::Secrets => Lucide::KeyRound,
            Pane::Maintenance => Lucide::Wrench,
            Pane::Labs => Lucide::FlaskConical,
            Pane::About => Lucide::Info,
            Pane::Archive => Lucide::Archive,
            Pane::Diagnostics => Lucide::Wrench,
            Pane::Licenses => Lucide::Info,
        };
        lucide(icon)
    }

    /// The nav entry a page sits under (`SETTINGS_NAV_PARENT_PATHS`).
    fn nav_parent(self) -> Pane {
        match self {
            Pane::Diagnostics => Pane::Maintenance,
            Pane::Licenses => Pane::About,
            pane => pane,
        }
    }

    /// Pages without the scope sentence (`SETTINGS_DEVICE_ONLY_PATHS`).
    fn device_only(self) -> bool {
        matches!(
            self,
            Pane::General
                | Pane::Appearance
                | Pane::Chat
                | Pane::Diffs
                | Pane::Snapshots
                | Pane::Environments
                | Pane::Access
                | Pane::About
        )
    }

    /// The server stream a page renders from, as (store key, RPC tag).
    fn stream(self) -> Option<(&'static str, &'static str)> {
        match self {
            Pane::ScheduledTasks => Some((scheduled::STREAM_KEY, scheduled::STREAM_TAG)),
            Pane::Devices => Some(("settings:devices", "subscribeDeviceState")),
            Pane::Access => Some((access::STREAM_KEY, access::STREAM_TAG)),
            Pane::Maintenance => Some((maintenance::STREAM_KEY, maintenance::STREAM_TAG)),
            Pane::Diagnostics => Some((diagnostics::TELEMETRY_KEY, diagnostics::TELEMETRY_TAG)),
            _ => None,
        }
    }
}

pub struct SettingsView {
    stores: Stores,
    pane: Pane,
    body_scroll: ScrollHandle,
    search: Entity<InputState>,
    query: String,
    /// The environment menu picked this machine: "on t3-server" instead of "across".
    on_environment: bool,
    folds: HashSet<&'static str>,
    stream: Option<(&'static str, &'static str)>,
    /// Whether Settings is on screen; reopening refetches the lists the page shows.
    open: bool,
    archived: Option<Result<Value, String>>,
    discovery: Option<Result<Value, String>>,
    discovering: bool,
    providers: providers::ProvidersState,
    keybindings: Entity<keybindings::KeybindingsPane>,
    add_project_dir: Entity<InputState>,
    worktrees_dir: Entity<InputState>,
    branch_prefix: Entity<InputState>,
    panes: panes::Panes,
    licenses: licenses::LicensesState,
    integrations: integrations::IntegrationsState,
    trackers: issue_trackers::TrackersState,
    projects: projects::ProjectPageState,
    track_switch: update_track::TrackSwitch,
    appearance: appearance::AppearancePane,
    tasks: scheduled::TasksState,
    devices: devices::DevicesState,
    /// Opening settings moves focus here so Escape and "/" reach the modal.
    pub focus: FocusHandle,
    /// The locale the long-lived inputs' placeholders are in; they are built once, in English.
    inputs_locale: &'static str,
    _subscriptions: Vec<Subscription>,
}

impl SettingsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        theme_editor::init(cx);
        typography::init(window, cx);
        threads::init(window, cx);
        writing::init(window, cx);
        voice::init(window, cx);
        let stores = Stores::get(cx);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let focus = cx.focus_handle();
        let keybindings = cx.new(|cx| keybindings::KeybindingsPane::new(focus.clone(), window, cx));
        let add_project_dir = cx.new(|cx| InputState::new(window, cx).placeholder("~/"));
        let worktrees_dir = cx.new(|cx| InputState::new(window, cx).placeholder("Default"));
        let branch_prefix = cx.new(|cx| InputState::new(window, cx).placeholder("No prefix"));
        let mut subscriptions = vec![
            cx.observe(&stores.config, |_, _, cx| cx.notify()),
            cx.observe(&stores.prefs, |_, _, cx| cx.notify()),
            cx.observe(&stores.shell, |_, _, cx| cx.notify()),
            cx.observe(&stores.streams, |this, _, cx| {
                if this.stream.is_some() {
                    cx.notify();
                }
            }),
            cx.observe(&stores.nav, |this, nav, cx| {
                let open = nav.read(cx).route == Route::Settings;
                if open {
                    this.take_task_link(cx);
                }
                if open && !this.open {
                    match this.pane {
                        Pane::Archive => this.load_archived(cx),
                        Pane::SourceControl => {
                            this.discover(cx);
                            this.load_issue_trackers(cx);
                        }
                        _ => this.load_pane(cx),
                    }
                }
                this.open = open;
                this.sync_streams(cx);
            }),
            cx.subscribe(&search, |this, state, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    this.query = state.read(cx).value().trim().to_lowercase();
                    cx.notify();
                }
            }),
        ];
        for (input, key) in [
            (&add_project_dir, "addProjectBaseDirectory"),
            (&worktrees_dir, "worktreesDirectory"),
            (&branch_prefix, "branchNamePrefix"),
        ] {
            subscriptions.push(
                cx.subscribe(input, move |this, state, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                        let value = state.read(cx).value().trim().to_owned();
                        if this.server(key, cx).as_str() != Some(value.as_str()) {
                            patch(&this.stores, json!({ key: value }));
                        }
                    }
                }),
            );
        }
        let panes = panes::Panes::new(window, cx);
        let licenses = licenses::LicensesState::new(window, cx);
        let integrations = integrations::IntegrationsState::new(focus.clone());
        let projects = projects::ProjectPageState::new(window, cx);
        let providers = providers::ProvidersState::new(focus.clone(), window, cx);
        Self {
            panes,
            licenses,
            integrations,
            trackers: issue_trackers::TrackersState::default(),
            projects,
            track_switch: update_track::TrackSwitch::default(),
            appearance: appearance::AppearancePane::default(),
            tasks: scheduled::TasksState::default(),
            devices: devices::DevicesState::default(),
            body_scroll: ScrollHandle::new(),
            stores,
            pane: Pane::General,
            search,
            query: String::new(),
            on_environment: false,
            folds: HashSet::new(),
            stream: None,
            open: false,
            archived: None,
            discovery: None,
            discovering: false,
            providers,
            keybindings,
            add_project_dir,
            worktrees_dir,
            branch_prefix,
            focus,
            inputs_locale: "",
            _subscriptions: subscriptions,
        }
    }

    /// Puts the placeholders of the inputs Settings keeps in the active locale.
    fn localize_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = crate::i18n::locale();
        if self.inputs_locale == locale {
            return;
        }
        self.inputs_locale = locale;
        let keybindings = self.keybindings.read(cx).search.clone();
        let placeholders = [
            (&self.search, t("Search")),
            (&keybindings, t("Search keybindings")),
            (&self.worktrees_dir, t("Default")),
            (&self.branch_prefix, t("No prefix")),
            (&self.panes.pairing_label, t("e.g. Living room iPad")),
            (&self.licenses.search, t("Search licenses")),
            (&self.projects.favicon_query, t("Search image files…")),
        ];
        for (input, text) in placeholders {
            kit::placeholder(input, text, window, cx);
        }
        typography::localize(window, cx);
    }

    pub fn select(&mut self, pane: Pane, window: &mut Window, cx: &mut Context<Self>) {
        self.pane = pane;
        self.load(window, cx);
        self.sync_streams(cx);
        cx.notify();
    }

    /// Fetches what the open page lists and fills its text fields from the settings.
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.pane {
            Pane::Archive => self.load_archived(cx),
            Pane::SourceControl => {
                if self.discovery.is_none() {
                    self.discover(cx);
                }
                self.load_issue_trackers(cx);
                self.load_session(cx);
            }
            Pane::Threads => self.fill(
                &self.add_project_dir.clone(),
                "addProjectBaseDirectory",
                window,
                cx,
            ),
            Pane::Worktrees => {
                self.fill(
                    &self.worktrees_dir.clone(),
                    "worktreesDirectory",
                    window,
                    cx,
                );
                self.fill(&self.branch_prefix.clone(), "branchNamePrefix", window, cx);
            }
            _ => self.load_pane(cx),
        }
    }

    fn fill(
        &self,
        input: &Entity<InputState>,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = self.server(key, cx).as_str().unwrap_or_default().to_owned();
        input.update(cx, |state, cx| state.set_value(value, window, cx));
    }

    /// Keeps the open page's server stream subscribed while Settings shows it.
    fn sync_streams(&mut self, cx: &mut Context<Self>) {
        let open = self.stores.nav.read(cx).route == Route::Settings;
        let wanted = if open { self.pane.stream() } else { None };
        if wanted == self.stream {
            return;
        }
        if let Some((key, _)) = self.stream {
            self.stores.client.unsubscribe(key);
            self.stores
                .streams
                .update(cx, |store, _| store.items.remove(key));
        }
        if let Some((key, tag)) = wanted {
            self.stores.client.subscribe(key, tag, json!({}));
        }
        self.stream = wanted;
    }

    fn stream_value(&self, cx: &App) -> Option<Value> {
        let (key, _) = self.stream?;
        self.stores.streams.read(cx).items.get(key).cloned()
    }

    fn load_archived(&mut self, cx: &mut Context<Self>) {
        let reply = self
            .stores
            .client
            .call_with_reply("orchestration.getArchivedShellSnapshot", json!({}));
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.archived = Some(match result {
                    Ok(result) => result,
                    Err(error) => Err(error.to_string()),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn discover(&mut self, cx: &mut Context<Self>) {
        self.discovering = true;
        let reply = self
            .stores
            .client
            .call_with_reply("server.discoverSourceControl", json!({}));
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.discovering = false;
                this.discovery = Some(match result {
                    Ok(result) => result,
                    Err(error) => Err(error.to_string()),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_fold(&mut self, fold: &'static str, cx: &mut Context<Self>) {
        if !self.folds.remove(fold) {
            self.folds.insert(fold);
        }
        cx.notify();
    }

    fn fold(
        &self,
        fold: &'static str,
        rows: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        kit::advanced(
            SharedString::from(format!("advanced-{fold}")),
            self.folds.contains(fold),
            move |_, cx| {
                let _ = view.update(cx, |this, cx| this.toggle_fold(fold, cx));
            },
            rows,
            cx,
        )
    }

    fn settings<'a>(&self, cx: &'a App) -> &'a Value {
        &self.stores.config.read(cx).config.settings
    }

    /// A server setting, or its default while the snapshot has none.
    fn server(&self, key: &str, cx: &App) -> Value {
        self.settings(cx)
            .get(key)
            .cloned()
            .unwrap_or_else(|| server_default(key))
    }

    fn client(&self, key: &str, cx: &App) -> Value {
        client_value(&self.stores.prefs.read(cx).prefs, key)
    }

    fn environment_label(&self, cx: &App) -> String {
        self.stores.config.read(cx).config.environment_label()
    }

    fn client_toggle(
        &self,
        id: &'static str,
        title: &'static str,
        description: impl Into<SharedString>,
        key: &'static str,
        cx: &App,
    ) -> Row {
        let checked = self.client(key, cx) == json!(true);
        let (reset, toggle) = (self.stores.clone(), self.stores.clone());
        kit::row(id, t(title))
            .desc(description.into())
            .reset(self.client(key, cx) != client_default(key), move |_, cx| {
                set_client(&reset, key, client_default(key), cx)
            })
            .control(kit::switch(
                id,
                checked,
                true,
                move |checked, _, cx| set_client(&toggle, key, json!(checked), cx),
                cx,
            ))
    }

    fn client_choice(
        &self,
        id: &'static str,
        title: &'static str,
        description: impl Into<SharedString>,
        key: &'static str,
        choices: Vec<Choice>,
        cx: &App,
    ) -> Row {
        let current = self.client(key, cx);
        let (reset, pick) = (self.stores.clone(), self.stores.clone());
        kit::row(id, t(title))
            .desc(description.into())
            .reset(current != client_default(key), move |_, cx| {
                set_client(&reset, key, client_default(key), cx)
            })
            .select(kit::select(
                id,
                choices,
                value_key(&current),
                move |value, _, cx| set_client(&pick, key, choice_value(&value), cx),
            ))
    }

    fn server_toggle(
        &self,
        id: &'static str,
        title: &'static str,
        description: impl Into<SharedString>,
        key: &'static str,
        cx: &App,
    ) -> Row {
        let value = self.server(key, cx);
        let (reset, toggle) = (self.stores.clone(), self.stores.clone());
        kit::row(id, t(title))
            .desc(description.into())
            .marker(self.marker(id, key, &on_off, cx))
            .reset(value != server_default(key), move |_, _| {
                patch(&reset, json!({ key: server_default(key) }))
            })
            .control(kit::switch(
                id,
                value == json!(true),
                true,
                move |checked, _, _| patch(&toggle, json!({ key: checked })),
                cx,
            ))
    }

    fn server_choice(
        &self,
        id: &'static str,
        title: &'static str,
        description: impl Into<SharedString>,
        key: &'static str,
        choices: Vec<Choice>,
        cx: &App,
    ) -> Row {
        let value = self.server(key, cx);
        let labels = choices.clone();
        let format = move |value: &Value| {
            let key = value_key(value);
            labels
                .iter()
                .find(|c| c.value.as_ref() == key)
                .map(|c| c.label.to_string())
                .unwrap_or(key)
        };
        let (reset, pick) = (self.stores.clone(), self.stores.clone());
        kit::row(id, t(title))
            .desc(description.into())
            .marker(self.marker(id, key, &format, cx))
            .reset(value != server_default(key), move |_, _| {
                patch(&reset, json!({ key: server_default(key) }))
            })
            .select(kit::select(
                id,
                choices,
                value_key(&value),
                move |value, _, _| patch(&pick, json!({ key: choice_value(&value) })),
            ))
    }

    /// Where a server setting's value comes from: this environment, or the built-in default.
    fn marker(
        &self,
        id: &'static str,
        key: &str,
        format: &dyn Fn(&Value) -> String,
        cx: &App,
    ) -> AnyElement {
        let value = self.server(key, cx);
        let default = server_default(key);
        let set = value != default;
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
                    value: if set {
                        format(&value).into()
                    } else {
                        t("Inherits").into()
                    },
                    effective: set,
                    set,
                },
                Layer {
                    label: t_ctx("Default", "built-in default value").into(),
                    value: format(&default).into(),
                    effective: !set,
                    set: true,
                },
            ],
            cx,
        )
    }

    /// "Applying settings for [All projects] across [All environments]" (`SettingsScopeSentence`).
    fn scope_sentence(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let environment = self.environment_label(cx);
        let on_environment = self.on_environment || self.pane == Pane::Providers;
        let projects = self.project_scope_menu(cx);
        let view = cx.entity().downgrade();
        let scope_menu = |id: &'static str,
                          icon: Option<Lucide>,
                          label: SharedString,
                          items: Vec<(SharedString, bool, Option<bool>)>| {
            let view = view.clone();
            let trigger = kit::outline_button(id, None, "", true, cx)
                .pl(px(9.))
                .pr(px(7.))
                .gap_1()
                .children(icon.map(|icon| {
                    lucide(icon)
                        .size(px(14.))
                        .ml(px(-2.))
                        .mr_0p5()
                        .text_color(theme.muted_foreground)
                }))
                .child(label)
                .child(
                    lucide(Lucide::ChevronDown)
                        .size(px(14.))
                        .text_color(theme.muted_foreground),
                );
            let items = std::rc::Rc::new(items);
            Popover::new(SharedString::from(format!("{id}-menu")))
                .anchor(Anchor::TopLeft)
                .appearance(false)
                .trigger(crate::ui::popup::trigger(trigger))
                .content(move |_, _, cx| {
                    let popover = cx.entity();
                    let muted = cx.theme().muted_foreground;
                    crate::ui::popup::menu(cx).children(items.iter().enumerate().map(
                        |(index, (label, checked, pick))| {
                            let (view, popover, pick) = (view.clone(), popover.clone(), *pick);
                            match pick {
                                None => crate::ui::popup::label(label.clone(), cx)
                                    .max_w(px(240.))
                                    .text_color(muted)
                                    .into_any_element(),
                                Some(on) => crate::ui::popup::item(
                                    SharedString::from(format!("scope-{index}")),
                                    cx,
                                )
                                .child(div().size(px(16.)).flex_none().when(*checked, |d| {
                                    d.child(lucide(Lucide::Check).size(px(16.)))
                                }))
                                .child(label.clone())
                                .on_click(move |_, window, cx| {
                                    popover.update(cx, |state, cx| state.dismiss(window, cx));
                                    let _ = view.update(cx, |this, cx| {
                                        this.on_environment = on;
                                        cx.notify();
                                    });
                                })
                                .into_any_element(),
                            }
                        },
                    ))
                })
        };
        let environments = scope_menu(
            "scope-environment",
            on_environment.then_some(Lucide::Cloud),
            if on_environment {
                environment.clone().into()
            } else {
                t("All environments").into()
            },
            vec![
                (t("All environments").into(), !on_environment, Some(false)),
                (environment.into(), on_environment, Some(true)),
            ],
        );
        let key = if on_environment {
            "<span><span>Applying settings for</span>{3}</span><span><span>on</span>{6}</span>"
        } else {
            "<span><span>Applying settings for</span>{3}</span><span><span>across</span>{6}</span>"
        };
        // Each outer span is a word and its menu, kept together while the sentence wraps.
        let mut menus = [Some(projects), Some(environments.into_any_element())];
        let mut sentence = h_flex()
            .flex_wrap()
            .gap(px(6.))
            .px_4()
            .tw_sm()
            .text_color(theme.muted_foreground);
        for part in crate::i18n::t_parts(key) {
            let crate::i18n::Rich::Element { children, .. } = part else {
                continue;
            };
            let mut group = h_flex().min_w_0().flex_wrap().gap(px(6.));
            for child in children {
                group = match child {
                    crate::i18n::Rich::Value(3) => group.children(menus[0].take()),
                    crate::i18n::Rich::Value(6) => group.children(menus[1].take()),
                    crate::i18n::Rich::Element { children, .. } => group.children(children.into_iter().filter_map(|c| match c {
                        crate::i18n::Rich::Text(text) => Some(text),
                        _ => None,
                    })),
                    crate::i18n::Rich::Text(text) => group.child(text),
                    crate::i18n::Rich::Value(_) => group,
                };
            }
            sentence = sentence.child(group);
        }
        sentence.into_any_element()
    }

    fn render_nav(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let mut groups = v_flex().gap_4();
        let mut any = false;
        for (title, panes) in GROUPS {
            let visible: Vec<Pane> = panes
                .iter()
                .copied()
                .filter(|p| *p != Pane::Secrets || self.secrets_enabled(cx))
                .filter(|p| {
                    self.query.is_empty()
                        || p.label().to_lowercase().contains(&self.query)
                        || p.nav_label().to_lowercase().contains(&self.query)
                })
                .collect();
            if visible.is_empty() {
                continue;
            }
            any = true;
            let mut group = v_flex().gap_1();
            if let Some(title) = title {
                group = group.child(
                    div()
                        .px_2()
                        .tw_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(extra.nav_muted.opacity(0.8))
                        .child(t(title)),
                );
            }
            for pane in visible {
                let selected = pane == self.pane.nav_parent();
                let (hover_bg, foreground) = (extra.nav_row_hover, extra.nav_foreground);
                group = group.child(
                    h_flex()
                        .id(SharedString::from(format!("pane-{}", pane.label())))
                        .h(px(32.))
                        .px(px(10.))
                        .gap_2()
                        .rounded(px(8.))
                        .tw_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .text_color(if selected {
                            extra.nav_foreground
                        } else {
                            extra.nav_muted.opacity(0.8)
                        })
                        .when(selected, |d| d.bg(extra.nav_row_selected))
                        // `data-[active=true]` outranks `hover:`, so the open pane keeps its fill.
                        .when(!selected, |d| d.hover(move |d| d.bg(hover_bg).text_color(foreground)))
                        .child(
                            pane.icon()
                                .size(px(16.))
                                .flex_none()
                                .text_color(if selected {
                                    extra.nav_foreground
                                } else {
                                    extra.sidebar_icon
                                }),
                        )
                        .child(div().truncate().child(pane.nav_label()))
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.select(pane, window, cx)),
                        ),
                );
            }
            groups = groups.child(group);
        }
        if !any {
            groups = groups.child(
                div()
                    .px_2()
                    .py_6()
                    .text_center()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(jsx("No settings found")),
            );
        }
        groups
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.localize_inputs(window, cx);
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let sections = match self.pane {
            Pane::General => self.render_general(cx),
            Pane::Appearance => self.render_appearance(cx),
            Pane::Chat => self.render_chat(cx),
            Pane::Diffs => self.render_diffs(cx),
            Pane::Keybindings => self.render_keybindings(cx),
            Pane::Voice => self.render_voice(window, cx),
            Pane::Snapshots => self.render_snapshots(cx),
            Pane::Providers => self.render_providers(window, cx),
            Pane::Threads => self.render_threads(cx),
            Pane::Browser => self.render_browser(cx),
            Pane::Devices => self.render_devices(cx),
            Pane::ScheduledTasks => self.render_scheduled_tasks(window, cx),
            Pane::Projects => self.render_projects(window, cx),
            Pane::SourceControl => self.render_source_control(window, cx),
            Pane::Worktrees => self.render_worktrees(cx),
            Pane::Environments => self.render_environments(window, cx),
            Pane::Archive => self.render_archive(cx),
            Pane::Access => self.render_access(cx),
            Pane::Secrets => self.render_secrets(window, cx),
            Pane::Maintenance => self.render_maintenance(window, cx),
            Pane::Labs => self.render_labs(window, cx),
            Pane::About => self.render_about(cx),
            Pane::Diagnostics => self.render_diagnostics(window, cx),
            Pane::Licenses => Vec::new(),
        };
        let pane_dialog = self
            .render_pane_dialog(window, cx)
            .or_else(|| self.render_provider_dialogs(window, cx))
            .or_else(|| self.render_secrets_dialog(window, cx))
            .or_else(|| self.render_tasks_dialog())
            .or_else(|| self.render_device_editor())
            .or_else(|| {
                self.projects
                    .icon_picker
                    .as_ref()
                    .map(|(picker, _)| picker.clone().into_any_element())
            });
        let above = (self.pane == Pane::Projects && self.projects.selected.is_none())
            .then(|| self.render_import_strip(cx));
        let scope = (!self.pane.device_only()).then(|| self.scope_sentence(cx));
        let nav = self.render_nav(cx);
        let stores = self.stores.clone();
        let close = move |_: &ClickEvent, _: &mut Window, cx: &mut App| stores.go_back(cx);
        let restore = (self.pane == Pane::General).then(|| {
            // Device themes are a library, not a setting: restoring keeps them, as on the web.
            let prefs = Prefs {
                custom_themes: Vec::new(),
                ..self.stores.prefs.read(cx).prefs.clone()
            };
            let changed =
                serde_json::to_value(prefs).ok() != serde_json::to_value(Prefs::default()).ok();
            let stores = self.stores.clone();
            let accent = theme.accent;
            h_flex()
                .id("restore-defaults")
                .h(px(24.))
                .px(px(7.))
                .gap(px(6.))
                .rounded(px(8.))
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(
                    lucide(Lucide::RotateCcw)
                        .size(px(14.))
                        .mx(px(-2.))
                        .text_color(theme.muted_foreground),
                )
                .child(jsx("Restore device defaults"))
                .map(|d| {
                    if changed {
                        d.cursor_pointer()
                            .hover(move |s| s.bg(accent))
                            .on_click(move |_, _, cx| {
                                stores.prefs.update(cx, |prefs, cx| {
                                    prefs.update(
                                        |p| {
                                            *p = Prefs {
                                                custom_themes: std::mem::take(&mut p.custom_themes),
                                                ..Prefs::default()
                                            }
                                        },
                                        cx,
                                    )
                                });
                                theme::apply_preference(cx);
                            })
                    } else {
                        d.opacity(0.64)
                    }
                })
        });
        let mut licenses_body = (self.pane == Pane::Licenses).then(|| self.render_licenses(cx));
        let view = cx.entity().downgrade();
        let search = self.search.clone();
        let mut inputs = vec![
            self.search.clone(),
            self.keybindings.read(cx).search.clone(),
            self.add_project_dir.clone(),
            self.worktrees_dir.clone(),
            self.branch_prefix.clone(),
        ];
        inputs.extend(self.panes.inputs());
        inputs.push(self.licenses.search.clone());
        inputs.extend(self.integrations.drafts.inputs());
        inputs.push(self.projects.name.clone());
        inputs.push(self.projects.favicon_query.clone());
        inputs.extend(self.providers.inputs(cx));
        div()
            .size_full()
            .p(px(40.))
            .map(|d| super::popup::dialog_backdrop(d, cx))
            .track_focus(&self.focus)
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => {
                        let _ = view.update(cx, |this, cx| this.stores.go_back(cx));
                    }
                    "/" if !event.keystroke.modifiers.modified()
                        && !inputs.iter().any(|i| i.focus_handle(cx).is_focused(window)) =>
                    {
                        search.update(cx, |state, cx| state.focus(window, cx));
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            })
            .child(
                h_flex()
                    .size_full()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .shadow_xl()
                    .overflow_hidden()
                    .child(
                        // `SidebarContent` scrolls the search with the sections.
                        div()
                            .id("settings-nav")
                            .w(px(240.))
                            .h_full()
                            .flex_none()
                            .overflow_y_scroll()
                            .border_r_1()
                            .border_color(theme.border)
                            .bg(extra.nav_bg)
                            .child(
                            v_flex()
                            .p_2()
                            .gap_2()
                            .child(
                                h_flex()
                                    .h(px(32.))
                                    .px_2()
                                    .gap_2()
                                    .rounded(px(6.))
                                    .hover(|s| s.bg(extra.nav_row_hover))
                                    .child(
                                        lucide(Lucide::Search)
                                            .size(px(16.))
                                            .flex_none()
                                            .text_color(extra.nav_muted.opacity(0.8)),
                                    )
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            gpui_kit::component::input::Input::new(&self.search)
                                                .appearance(false)
                                                .h(px(21.))
                                                .px_0()
                                                .py_0()
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::MEDIUM),
                                        ),
                                    )
                                    .child(kit::kbd("/", cx)),
                            )
                            .child(nav)
                            .children(more::render_connect_sign_in(cx)),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .h_full()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .h(px(48.))
                                    .flex_none()
                                    .pl_5()
                                    .pr_2()
                                    .gap_3()
                                    .border_b_1()
                                    .border_color(theme.border)
                                    .tw_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(
                                        div().text_color(theme.muted_foreground).child(t("Settings")),
                                    )
                                    .child(
                                        div()
                                            .font_weight(FontWeight::NORMAL)
                                            .text_color(extra.icon_muted)
                                            .child("/"),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_color(theme.foreground)
                                            .child(t(self.pane.label())),
                                    )
                                    .child(
                                        h_flex().ml_auto().gap_1().children(restore).child(
                                            icon_button("settings-close", Lucide::X, 28., 16., cx)
                                                .tooltip(tip(t("Close")))
                                                .on_click(close),
                                        ),
                                    ),
                            )
                            .when(self.pane == Pane::Licenses, |d| {
                                d.child(
                                    div()
                                        .relative()
                                        .flex_1()
                                        .min_h_0()
                                        .child(licenses_body.take().unwrap_or_else(|| div().into_any_element()))
                                        .child(super::widgets::scrollbar(
                                            "settings-licenses-scrollbar",
                                            &self.licenses.list,
                                            cx,
                                        )),
                                )
                            })
                            .when(self.pane != Pane::Licenses, |d| d.child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_h_0()
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "settings-body-{:?}",
                                                self.pane
                                            )))
                                            .size_full()
                                            .overflow_y_scroll()
                                            .track_scroll(&self.body_scroll)
                                            .children(above)
                                            .child(div().px(px(6.)).child(
                                                kit::page()
                                                    .when(self.pane == Pane::Diagnostics, |page| {
                                                        // `width="expanded"` with `gap-10`.
                                                        page.max_w(px(1152.)).gap_10()
                                                    })
                                                    .when(
                                                        self.pane == Pane::Projects
                                                            && self.projects.selected.is_some(),
                                                        |page| page.gap_6(),
                                                    )
                                                    .children(scope)
                                                    .children(sections),
                                            )),
                                    )
                                    .child(super::widgets::scrollbar(
                                        "settings-body-scrollbar",
                                        &self.body_scroll,
                                        cx,
                                    )),
                            )),
                    ),
            )
            .children(pane_dialog)
    }
}

/// The scope-free `ClientSettingsSchema` defaults (`packages/contracts/src/settings.ts`) for the
/// keys Settings shows that `Prefs` does not model.
pub fn client_default(key: &str) -> Value {
    match key {
        "notificationMode" => json!("off"),
        "inAppNotificationsEnabled" => json!(false),
        "boringSidebarEnabled" | "boringSidebarMultilineRows" => json!(false),
        "sidebarProjectGroupingMode" => json!("repository"),
        "sidebarProjectSortOrder" => json!("updated_at"),
        "confirmTerminalClose" => json!(true),
        "language" => json!("en"),
        "timestampFormat" => json!("locale"),
        "composerRichTextEnabled" => json!(true),
        "sendShortcut" => json!("enter"),
        "showSkillsInSlashMenu" => json!(true),
        "sideThreadOpenTarget" => json!("panel"),
        "toolCallVisibility" => json!("showAll"),
        "screenReaderAnnouncements" => json!("status"),
        "screenReaderWindowTitle" => json!(false),
        "diffLayout" => json!("stacked"),
        "diffIgnoreWhitespace" => json!(true),
        "diffFilesCollapsed" => json!(true),
        "diffColorScheme" => json!("red-green"),
        "proactivePanelsEnabled" => json!(false),
        "pullRequestLinksOpenInApp" => json!(true),
        "voiceShortcutMode" => json!("auto"),
        "speechSilenceFiltering" => json!(true),
        "speechRemoveFillerWords" => json!(true),
        "voiceMicrophone" | "speechCorrectionWord" => json!(""),
        "speechLanguage" => json!("auto"),
        "voiceMicrophones" | "speechCustomWords" => json!([]),
        "speechTranslateToEnglish" => json!(false),
        "speechStreaming" => json!(true),
        "speechPostProcessingPrompt" => json!({"mode": "default", "customInstructions": ""}),
        "snapShotEnabled" => json!(false),
        "snapShotIncludeAccessibility" | "snapShotPlaySound" | "snapShotFlash" | "snapShotAnimations" => {
            json!(true)
        }
        "snapShotShortcut" => json!({"kind": "both-shift-keys"}),
        "snapShotSound" => json!("soft-pop"),
        "browserLinkTarget" => json!("system"),
        "browserAutoShowFloatingPreview" => json!(true),
        "browserSearchEngine" => json!("duckduckgo"),
        "browserDefaultZoomFactor" => json!(1.0),
        "browserDefaultAppearance" => json!("system"),
        "browserRecordingFrameRate" => json!(30),
        "browserRecordingShowKeyPresses" => json!(false),
        "browserRecordingShowMousePresses" => json!(false),
        "chatWidth" => json!("comfortable"),
        "htmlPreviewWidth" => json!("chat"),
        "appearanceContrast" => json!(100),
        "glassOpacity" => json!(80),
        "panelAnimationDurationMs" => json!(0),
        "environmentIdentificationMode" => json!("artwork"),
        "persistComposerContextStrip" => json!(false),
        "fontFamilySans" | "fontFamilyCode" | "fontFamilyComposer" | "fontFamilyTerminal" => {
            json!("")
        }
        "fontSizeInterface" => json!(16),
        "fontSizePrompt" => json!(14),
        "fontSizeCode" => json!(13),
        "fontSizeTerminal" => json!(12),
        "fontSmoothing" => json!(true),
        "sidebarRowLayout" => json!({}),
        "effortDisplay" => json!("label"),
        "mathRenderingEnabled" => json!(false),
        "wordWrap" => json!(true),
        _ => Value::Null,
    }
}

pub fn client_value(prefs: &Prefs, key: &str) -> Value {
    prefs
        .client
        .get(key)
        .cloned()
        .unwrap_or_else(|| client_default(key))
}

/// `DEFAULT_SERVER_SETTINGS` for the keys Settings shows.
fn server_default(key: &str) -> Value {
    match key {
        "enableAgentBrowserAccess" | "newWorktreesStartFromOrigin" | "sidebarAutoSettleOnMerge" => {
            json!(true)
        }
        "enableDeviceSupport"
        | "enableAgentDeviceAccess"
        | "defaultAutoPull"
        | "removeAgentCreditsOnMerge"
        | "ghqCloneLayout"
        | "autoResumeLimitedThreads"
        | "snoozeLimitedThreads"
        | "sidebarAutoSettleKeepPullRequests"
        | "reviewGuidesEnabled" => json!(false),
        "worktreesDirectory"
        | "branchNameInstructions"
        | "addProjectBaseDirectory"
        | "threadTitleInstructions" => json!(""),
        "branchNamingMode" => json!("static"),
        "branchNamePrefix" => json!("t3"),
        "defaultRuntimeMode" => json!("full-access"),
        "responseStreamingMode" => json!("paragraph"),
        "sidebarAutoSettleAfterDays" => json!(7),
        "offeredSourceControlProviders" => json!({}),
        "textGenerationModelSelection" => json!({
            "instanceId": "codex",
            "model": "gpt-6-luna",
            "options": [{"id": "reasoningEffort", "value": "low"}],
        }),
        _ => Value::Null,
    }
}

fn set_client(stores: &Stores, key: &'static str, value: Value, cx: &mut App) {
    stores.prefs.update(cx, |store, cx| {
        store.update(
            |prefs| {
                if value == client_default(key) {
                    prefs.client.remove(key);
                } else {
                    prefs.client.insert(key.into(), value);
                }
            },
            cx,
        )
    });
}

fn patch(stores: &Stores, patch: Value) {
    stores
        .client
        .call("server.updateSettings", json!({ "patch": patch }));
}

/// A setting value as a select key: strings as themselves, anything else as JSON.
fn value_key(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn choice_value(key: &str) -> Value {
    serde_json::from_str(key).unwrap_or_else(|_| Value::String(key.to_owned()))
}

fn on_off(value: &Value) -> String {
    let label = if value == &json!(true) { "On" } else { "Off" };
    t_ctx(label, "setting value")
}

#[cfg(test)]
mod tests {
    use super::{Prefs, choice_value, client_value, value_key};
    use serde_json::{Value, json};

    #[test]
    fn select_keys_round_trip_through_json() {
        assert_eq!(
            choice_value(&value_key(&json!("stacked"))),
            json!("stacked")
        );
        assert_eq!(choice_value(&value_key(&json!(30))), json!(30));
        assert_eq!(choice_value(&value_key(&Value::Null)), Value::Null);
        assert_eq!(choice_value("true"), json!(true));
    }

    #[test]
    fn client_values_fall_back_to_web_defaults() {
        let mut prefs = Prefs::default();
        assert_eq!(client_value(&prefs, "diffLayout"), json!("stacked"));
        prefs.client.insert("diffLayout".into(), json!("split"));
        assert_eq!(client_value(&prefs, "diffLayout"), json!("split"));
    }
}

