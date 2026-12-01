//! The window: sidebar, resize rail and the routed main area
//! (`apps/web/src/components/AppSidebarLayout.tsx`).

pub mod banner_lane;
pub mod avatar;
pub mod chat;
pub mod citation;
pub mod chrome;
pub mod composer;
pub mod details;
pub mod dialog;
pub mod diff;
pub mod file_icon;
pub mod grain;
pub mod issue_detail;
pub mod keys;
pub mod markdown;
pub mod media;
pub mod minimap;
pub mod motion;
pub mod model_picker;
pub mod pages;
pub mod palette;
pub mod popup;
pub mod pull_request;
pub mod right_panel;
pub mod settings;
pub mod sidebar;
pub mod snooze_dialog;
pub mod ssh_prompt;
pub mod stage;
pub mod terminal;
pub mod text;
pub mod theme_swatch;
pub mod thread_find;
pub mod thread_menu;
pub mod timeline;
mod worktree_approval;
pub mod toast;
pub mod tracked;
pub mod widgets;

use crate::commands;
use crate::state::{Connection, Page, Route, Stores, Toast};
use crate::theme;
use chat::ChatView;
use composer::ComposerView;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use widgets::Typography;
use settings::{Pane, SettingsView};
use sidebar::{SIDEBAR_MIN, SIDEBAR_WIDTH, SidebarEvent, SidebarView};
use snooze_dialog::{SnoozeDialog, SnoozeDialogEvent};
use thread_menu::ThreadMenu;
use widgets::lucide;

const MAIN_MIN: f32 = 640.;

actions!(
    t3,
    [
        NewThread,
        ToggleSidebar,
        GoBack,
        GoForward,
        SettleThread,
        PinThread,
        PreviousThread,
        NextThread,
        FocusSearch,
        TogglePalette,
        OpenSettings,
        NewThreadInProject,
        NewThreadWithoutProject,
        CopyThreadReference,
        ToggleRightPanel,
        ToggleRightPanelMaximized,
        NewPanelSurface,
        ClosePanelSurface,
        ToggleDiff,
        OpenUsage
    ]
);

/// The fixed bindings: Electron's menu accelerator for Settings and the pickers' list keys.
/// The web's commands are bound from the server's keybindings by [`keys::init`].
pub fn bind_keys(cx: &mut App) {
    let settings = if cfg!(target_os = "macos") { "cmd-," } else { "ctrl-," };
    cx.bind_keys([KeyBinding::new(settings, OpenSettings, None)]);
    model_picker::bind_keys(cx);
    terminal::bind_keys(cx);
}

/// Opens a native folder picker and adds the folder as a project (`projects.mutate`).
pub fn add_project(window: &mut Window, cx: &mut App) {
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some(crate::i18n::t("Add project").into()),
    });
    let stores = Stores::get(cx);
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let input = commands::create_project(&path.to_string_lossy());
            let project_id = input["projectId"].as_str().unwrap_or_default().to_owned();
            let reply = stores.client.call_with_reply("projects.mutate", input);
            let result = reply.recv().await;
            let _ = cx.update(|_, cx| match result {
                Ok(Ok(project)) => {
                    let id = project
                        .get("id")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned)
                        .unwrap_or(project_id);
                    stores.navigate(
                        Route::Draft {
                            project_id: Some(id),
                        },
                        cx,
                    );
                }
                Ok(Err(error)) => {
                    let toast = Toast::error(crate::i18n::t("Failed to add project")).error_description(error);
                    stores.show_toast(toast, cx);
                }
                Err(_) => {
                    let toast = Toast::error(crate::i18n::t("Failed to add project")).error_description("");
                    stores.show_toast(toast, cx);
                }
            });
        })
        .detach();
}

/// `startScratchThread`: a draft in the server's scratch project (`projects.ensureScratch`).
pub fn start_without_project(stores: &Stores, cx: &mut App) {
    let reply = stores.client.call_with_reply("projects.ensureScratch", serde_json::json!({}));
    let stores = stores.clone();
    cx.spawn(async move |cx| {
        let result = reply.recv().await;
        cx.update(|cx| match result {
            Ok(Ok(value)) => {
                if let Some(id) = value.get("projectId").and_then(serde_json::Value::as_str) {
                    stores.navigate(
                        Route::Draft {
                            project_id: Some(id.to_owned()),
                        },
                        cx,
                    );
                }
            }
            Ok(Err(error)) => {
                let toast =
                    Toast::error(crate::i18n::t("Could not start without a project")).error_description(error);
                stores.show_toast(toast, cx);
            }
            Err(_) => {}
        });
    })
    .detach();
}

/// Interface size (`html { font-size }`): the window zooms, as every rem size on the web grows
/// with the root font. The sidebar and the top bar keep their sizes in CSS pixels, which the
/// root font leaves alone, so their logical sizes shrink back by the same factor.
fn apply_zoom(stores: &Stores, window: &mut Window, cx: &mut App) {
    let zoom = theme::fonts::Fonts::read(&stores.prefs.read(cx).prefs).zoom();
    let before = window.zoom();
    if zoom == before {
        return;
    }
    stores.layout.update(cx, |layout, _| {
        layout.sidebar_width *= before / zoom;
    });
    chrome::set_zoom(zoom);
    window.set_zoom(zoom, cx);
}

pub struct Workspace {
    stores: Stores,
    sidebar: Entity<SidebarView>,
    chat: Entity<ChatView>,
    composer: Entity<ComposerView>,
    settings: Entity<SettingsView>,
    right_panel: Entity<right_panel::RightPanelView>,
    pull_requests: Entity<pages::pull_requests::PullRequestsView>,
    issues: Entity<pages::issues::IssuesView>,
    usage: Entity<pages::usage::UsageView>,
    workflows: Entity<pages::workflows::WorkflowsView>,
    /// The Welcome page, which also holds the first-run gate.
    welcome: Entity<pages::welcome::WelcomeView>,
    /// The route last rendered, so arriving on a page or leaving a modal moves the focus.
    shown_route: Route,
    palette: Entity<palette::PaletteView>,
    toasts: Entity<toast::ToastStack>,
    /// `startThreadNotifications`, for as long as the window is open.
    _notifications: Entity<crate::notifications::ThreadNotifications>,
    palette_open: bool,
    confirm: Option<dialog::Confirm>,
    confirm_focus: FocusHandle,
    /// Holds the window's focus when nothing else does, so the app's shortcuts still dispatch
    /// (the web listens on the document).
    focus: FocusHandle,
    snooze: Option<(Entity<SnoozeDialog>, Subscription)>,
    resizing: bool,
    panel_was_open: bool,
    /// Panel animations for the sidebar and the inline right panel, with the panel's last
    /// width so a closing one keeps it.
    sidebar_motion: motion::Presence,
    panel_motion: motion::Presence,
    panel_width: f32,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        ssh_prompt::init(window, cx);
        let sidebar = cx.new(|cx| SidebarView::new(window, cx));
        let composer = cx.new(|cx| ComposerView::new(window, cx));
        crate::snapshot::app::attach_window(window, composer.downgrade(), cx);
        let chat = cx.new(|cx| ChatView::new(composer.clone(), window, cx));
        let settings = cx.new(|cx| SettingsView::new(window, cx));
        let right_panel = cx.new(|cx| right_panel::RightPanelView::new(window, cx));
        let palette = cx.new(|cx| palette::PaletteView::new(window, cx));
        let pull_requests = cx.new(|cx| pages::pull_requests::PullRequestsView::new(window, cx));
        let issues = cx.new(|cx| pages::issues::IssuesView::new(window, cx));
        let usage = cx.new(|cx| pages::usage::UsageView::new(window, cx));
        let workflows = cx.new(|cx| pages::workflows::WorkflowsView::new(window, cx));
        let welcome = cx.new(|cx| pages::welcome::WelcomeView::new(window, cx));
        let toasts = cx.new(|cx| toast::ToastStack::new(window, cx));
        let notifications = cx.new(|cx| crate::notifications::ThreadNotifications::new(window, cx));
        let subscriptions = vec![
            cx.observe(&stores.nav, |_, _, cx| cx.notify()),
            cx.observe_in(&stores.layout, window, |this, _, window, cx| {
                // Closing the panel from inside it hands the keyboard back to the composer
                // (`returnFocus`), rather than to an element that is gone.
                let open = right_panel::panel_key(&this.stores, cx)
                    .is_some_and(|key| this.stores.layout.read(cx).right_open(&key));
                if this.panel_was_open && !open {
                    let focus = this.right_panel.read(cx).focus.clone();
                    if focus.contains_focused(window, cx) {
                        let input = this.composer.read(cx).input();
                        input.update(cx, |state, cx| state.focus(window, cx));
                    }
                }
                this.panel_was_open = open;
                cx.notify()
            }),
            cx.subscribe_in(
                &palette,
                window,
                |this, _, _: &palette::PaletteEvent, window, cx| {
                    this.palette_open = false;
                    let input = this.composer.read(cx).input();
                    input.update(cx, |state, cx| state.focus(window, cx));
                    cx.notify();
                },
            ),
            cx.subscribe_in(
                &sidebar,
                window,
                |this, _, event: &SidebarEvent, window, cx| match event {
                    SidebarEvent::CustomSnooze(pick) => {
                        this.open_custom_snooze(pick.clone(), window, cx)
                    }
                    SidebarEvent::DropFiles { thread_id, paths } => {
                        this.stores.navigate(Route::Thread(thread_id.clone()), cx);
                        let composer = this.composer.clone();
                        let paths = paths.clone();
                        window.defer(cx, move |window, cx| {
                            composer.update(cx, |composer, cx| composer.attach_paths(paths, window, cx))
                        });
                    }
                    SidebarEvent::FocusComposer => {
                        let input = this.composer.read(cx).input();
                        window.defer(cx, move |window, cx| input.update(cx, |state, cx| state.focus(window, cx)));
                    }
                    SidebarEvent::Confirm(confirm) => {
                        this.confirm = Some(confirm.clone());
                        this.confirm_focus.focus(window, cx);
                        cx.notify();
                    }
                    SidebarEvent::ProjectSettings(project_id) => {
                        this.open_settings(Pane::Projects, window, cx);
                        let project_id = project_id.clone();
                        this.settings.update(cx, |settings, cx| {
                            settings.open_project_page(project_id, window, cx)
                        });
                    }
                },
            ),
            cx.subscribe_in(
                &workflows,
                window,
                |this, _, event: &pages::workflows::WorkflowsEvent, window, cx| match event {
                    pages::workflows::WorkflowsEvent::OpenSettings(pane) => {
                        this.open_settings(*pane, window, cx)
                    }
                },
            ),
            cx.subscribe_in(
                &welcome,
                window,
                |this, _, event: &pages::welcome::WelcomeEvent, window, cx| match event {
                    pages::welcome::WelcomeEvent::OpenSettings(pane) => {
                        this.open_settings(*pane, window, cx)
                    }
                    pages::welcome::WelcomeEvent::GateChanged => cx.notify(),
                },
            ),
            cx.observe(&stores.shell, |this, _, cx| {
                // The first view after connecting: a draft in the most recent project.
                this.title_changed(cx);
            }),
            cx.observe_window_appearance(window, |_, _, cx| theme::apply_preference(cx)),
            cx.observe_window_activation(window, |this, window, cx| {
                // Like a browser, a window coming back keeps what had focus (a terminal).
                if window.is_window_active() && window.focused(cx).is_none() {
                    let input = this.composer.read(cx).input();
                    input.update(cx, |state, cx| state.focus(window, cx));
                }
            }),
        ];
        let mut subscriptions = subscriptions;
        apply_zoom(&stores, window, cx);
        subscriptions.push(cx.observe_in(&stores.prefs, window, |this, _, window, cx| {
            apply_zoom(&this.stores, window, cx)
        }));
        let input = composer.read(cx).input();
        input.update(cx, |state, cx| state.focus(window, cx));
        Self {
            stores,
            sidebar,
            chat,
            composer,
            settings,
            right_panel,
            pull_requests,
            issues,
            usage,
            workflows,
            welcome,
            shown_route: Route::Draft { project_id: None },
            palette,
            toasts,
            _notifications: notifications,
            palette_open: false,
            confirm: None,
            confirm_focus: cx.focus_handle(),
            focus: cx.focus_handle(),
            snooze: None,
            resizing: false,
            panel_was_open: false,
            sidebar_motion: motion::Presence::default(),
            panel_motion: motion::Presence::default(),
            panel_width: 0.,
            _subscriptions: subscriptions,
        }
    }

    fn title_changed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    /// Where the keyboard goes as the route changes: a page's own focus (the pull requests
    /// search), the Usage modal, or back to the composer when a modal closes over a thread.
    fn route_changed(&mut self, route: &Route, window: &mut Window, cx: &mut Context<Self>) {
        let was_modal = self.shown_route.is_modal();
        let arrived = !route.is_modal() && (was_modal || *route != self.shown_route);
        match route {
            Route::Page(Page::Usage) => {
                let focus = self.usage.read(cx).focus.clone();
                window.defer(cx, move |window, cx| focus.focus(window, cx));
            }
            Route::Settings => {
                // The closed modal isn't rendered, so it can't notice reopening itself.
                let focus = self.settings.read(cx).focus.clone();
                window.defer(cx, move |window, cx| focus.focus(window, cx));
            }
            _ if !arrived => {}
            Route::Page(Page::PullRequests) => {
                let view = self.pull_requests.clone();
                window.defer(cx, move |window, cx| {
                    view.update(cx, |page, cx| page.focus_search(window, cx))
                });
            }
            Route::Page(Page::Issues) => {
                let focus = self.issues.read(cx).focus.clone();
                window.defer(cx, move |window, cx| focus.focus(window, cx));
            }
            Route::Page(Page::Workflows(_)) if was_modal || !matches!(self.shown_route, Route::Page(Page::Workflows(_))) => {
                let focus = self.workflows.read(cx).focus.clone();
                window.defer(cx, move |window, cx| focus.focus(window, cx));
            }
            Route::Page(Page::Welcome { .. }) => {
                let focus = self.welcome.read(cx).focus.clone();
                window.defer(cx, move |window, cx| focus.focus(window, cx));
            }
            _ if was_modal => {
                // Closing a modal leaves focus on its unmounted panel; hand it back.
                let input = self.composer.read(cx).input();
                window.defer(cx, move |window, cx| input.update(cx, |state, cx| state.focus(window, cx)));
            }
            _ => {}
        }
    }

    /// `requestCustomSnooze`: a new request replaces one still open.
    fn open_custom_snooze(
        &mut self,
        pick: snooze_dialog::SnoozePick,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialog = cx.new(|cx| SnoozeDialog::new(pick, window, cx));
        let subscription = cx.subscribe_in(
            &dialog,
            window,
            |this, _, event: &SnoozeDialogEvent, window, cx| {
                this.close_dialogs(window, cx);
                if let SnoozeDialogEvent::EditOptions = event {
                    this.open_settings(Pane::Threads, window, cx);
                }
            },
        );
        dialog.update(cx, |dialog, cx| dialog.focus(window, cx));
        self.snooze = Some((dialog, subscription));
        cx.notify();
    }

    /// Closing a dialog hands the keyboard back to the composer.
    fn close_dialogs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.snooze = None;
        self.confirm = None;
        let input = self.composer.read(cx).input();
        input.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    pub(crate) fn open_settings(&mut self, pane: Pane, window: &mut Window, cx: &mut Context<Self>) {
        self.settings
            .update(cx, |settings, cx| settings.select(pane, window, cx));
        self.stores.navigate(Route::Settings, cx);
    }

    fn current_thread(&self, cx: &App) -> Option<String> {
        match &self.stores.nav.read(cx).route {
            Route::Thread(id) => Some(id.clone()),
            _ => None,
        }
    }

    /// The sidebar's visible order, for Previous/Next thread.
    /// `thread.previous` / `thread.next`: the sidebar's rows as shown, without wrapping.
    fn step_thread(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(id) = self.sidebar.read(cx).adjacent_thread(delta, cx) {
            self.stores.navigate(Route::Thread(id), cx);
        }
    }

    /// `UnreachableEnvironmentState`: the routed thread is on an environment this app is not
    /// connected to.
    fn render_unreachable(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_6()
            .p_12()
            .child(
                v_flex()
                    .max_w(px(384.))
                    .items_center()
                    .child(
                        div()
                            .tw_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(crate::i18n::t_jsx("Thread unavailable")),
                    )
                    .child(
                        div()
                            .mt_1()
                            .tw_sm()
                            .text_color(theme.muted_foreground)
                            .child(crate::i18n::t_jsx("This thread is on an environment this app is not connected to.")),
                    ),
            )
            .child(
                dialog::button(
                    "open-environments",
                    None,
                    crate::i18n::t_jsx("Open Environments"),

                    dialog::Variant::Primary,
                    cx,
                )
                .h(px(28.))
                .px(px(9.))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_settings(Pane::Environments, window, cx)
                })),
            )
            .into_any_element()
    }

    fn render_connection(&self, cx: &App) -> Option<AnyElement> {
        let theme = cx.theme();
        // The desktop supervisor's own statuses stay English; the web's two are catalog messages.
        let text = match &self.stores.shell.read(cx).connection {
            Connection::Connected => return None,
            Connection::Starting(status) | Connection::Lost(status) => match status.as_str() {
                "Connecting…" => crate::i18n::t("Connecting…"),
                "Reconnecting…" => crate::i18n::t("Reconnecting…"),
                _ => status.clone(),
            },
        };

        Some(
            v_flex()
                .flex_1()
                .size_full()
                .items_center()
                .justify_center()
                .gap_2()
                .tw_sm()
                .text_color(theme.muted_foreground)
                .child(
                    lucide(Lucide::LoaderCircle)
                        .size(px(18.))
                        .text_color(theme.muted_foreground),
                )
                .child(text)
                .into_any_element(),
        )
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::debug::render("workspace");
        crate::startup_mark("workspace render");
        crate::stats::bump(&crate::stats::RENDERS);
        let theme = cx.theme().clone();
        // The sidebar's widths are CSS pixels (`threadSidebarWidth.ts`), unscaled by the zoom.
        let css = 1. / window.zoom();
        let sidebar_min = px(SIDEBAR_MIN * css);
        let max_width = (window.viewport_size().width - px(MAIN_MIN * css)).max(sidebar_min);
        let (sidebar_open, sidebar_width) = {
            let layout = self.stores.layout.read(cx);
            (layout.sidebar_open, layout.sidebar_width.clamp(sidebar_min, max_width))
        };
        let route = self.stores.nav.read(cx).route.clone();
        let shown = self.stores.nav.read(cx).view().clone();
        let welcome_shown = matches!(shown, Route::Page(Page::Welcome { .. }));
        // `FirstRunGate` holds the app back while it decides; the Welcome route is outside it.
        let gate = if welcome_shown {
            pages::welcome::Screen::App
        } else {
            self.welcome.read(cx).screen()
        };
        let sidebar_open = sidebar_open && !welcome_shown && gate == pages::welcome::Screen::App;
        let main: AnyElement = match self.render_connection(cx) {
            Some(connecting) if self.stores.shell.read(cx).shell.projects.is_empty() => connecting,
            _ if gate == pages::welcome::Screen::Blank => div().size_full().into_any_element(),
            _ if gate == pages::welcome::Screen::Recovery => {
                pages::welcome::recovery(&self.welcome, cx)
            }
            // Cached: a view re-renders only when it notifies, not on every window frame.
            _ => match shown {
                Route::Page(Page::Welcome { .. }) => self
                    .welcome
                    .clone()
                    .cached(StyleRefinement::default().size_full())
                    .into_any_element(),
                Route::Page(Page::PullRequests) => self
                    .pull_requests
                    .clone()
                    .cached(StyleRefinement::default().size_full())
                    .into_any_element(),
                Route::Page(Page::Issues) => self
                    .issues
                    .clone()
                    .cached(StyleRefinement::default().size_full())
                    .into_any_element(),
                Route::Page(Page::Workflows(_)) => self
                    .workflows
                    .clone()
                    .cached(StyleRefinement::default().size_full())
                    .into_any_element(),
                Route::Thread(id) if self.stores.thread_unreachable(&id, cx) => {
                    self.render_unreachable(cx)
                }
                _ => self
                    .chat
                    .clone()
                    .cached(StyleRefinement::default().size_full())
                    .into_any_element(),
            },
        };
        let settings_open = route == Route::Settings;
        let usage_open = route == Route::Page(Page::Usage);
        let panel = right_panel::placement(&self.stores, window, cx);
        let sidebar_run =
            self.sidebar_motion
                .update(sidebar_open, None, |this: &mut Self| &mut this.sidebar_motion, cx);
        let sidebar_present = self.sidebar_motion.present();
        // `PreviewPanelShell`'s `collapsible` panel: only the inline placement slides.
        if let Some(right_panel::Placement::Inline(width)) = panel {
            self.panel_width = width;
        }
        let panel_scope = right_panel::panel_key(&self.stores, cx).map(SharedString::from);
        let panel_run = self.panel_motion.update(
            matches!(panel, Some(right_panel::Placement::Inline(_))),
            panel_scope,
            |this: &mut Self| &mut this.panel_motion,
            cx,
        );
        let panel_width = self.panel_width;
        if route != self.shown_route {
            self.route_changed(&route, window, cx);
            self.shown_route = route.clone();
        }
        if window.focused(cx).is_none() {
            let focus = self.focus.clone();
            window.defer(cx, move |window, cx| {
                if window.focused(cx).is_none() {
                    focus.focus(window, cx);
                }
            });
        }
        h_flex()
            .key_context(self.key_context(cx))
            .track_focus(&self.focus)
            // Holding the jump modifier shows the sidebar's `mod+N` hints.
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, window, cx| {
                this.sidebar
                    .update(cx, |sidebar, cx| sidebar.modifiers_changed(event.modifiers, window, cx))
            }))
            .size_full()
            .relative()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            // Tailwind preflight: 16px text, 1.5 leading unless a size class says otherwise.
            .text_size(px(16.))
            .line_height(relative(1.5))
            .on_action(cx.listener(|this, _: &NewThread, _, cx| {
                this.stores.navigate(Route::Draft { project_id: None }, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                this.stores.layout.update(cx, |layout, cx| {
                            layout.sidebar_open = !layout.sidebar_open;
                            cx.notify();
                        });
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &GoBack, _, cx| this.stores.go_back(cx)))
            .on_action(cx.listener(|this, _: &GoForward, _, cx| this.stores.go_forward(cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
                this.stores.navigate(Route::Settings, cx)
            }))
            // `usage.open`: opens the Usage modal, and closes it from inside.
            .on_action(cx.listener(|this, _: &OpenUsage, _, cx| {
                if this.stores.nav.read(cx).route == Route::Page(Page::Usage) {
                    this.stores.go_back(cx);
                } else {
                    this.stores.navigate(Route::Page(Page::Usage), cx);
                }
            }))
            .on_action(cx.listener(|this, action: &ThreadMenu, window, cx| {
                this.sidebar
                    .update(cx, |sidebar, cx| sidebar.run_menu(action, window, cx));
            }))
            .on_action(cx.listener(|this, _: &ToggleRightPanel, _, cx| {
                right_panel::toggle(&this.stores, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleRightPanelMaximized, _, cx| {
                right_panel::toggle_maximized(&this.stores, cx)
            }))
            .on_action(cx.listener(|this, _: &NewPanelSurface, window, cx| {
                this.right_panel
                    .update(cx, |panel, cx| panel.open_menu(window, cx))
            }))
            .on_action(cx.listener(|this, _: &ClosePanelSurface, window, cx| {
                if !right_panel::close_active(&this.stores, window, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleDiff, _, cx| {
                right_panel::toggle_diff(&this.stores, cx)
            }))
            // `composer.stash` outside the composer stashes the main composer's draft.
            .on_action(cx.listener(|_, _: &composer::stash::StashPrompt, window, cx| {
                if let Some(composer) = ComposerView::main(cx) {
                    composer.update(cx, |composer, cx| composer.stash_key(window, cx));
                }
            }))
            .on_action(cx.listener(|_, _: &keys::ChatFind, _, cx| {
                if !thread_find::open_shown(cx) {
                    cx.propagate();
                }
            }))
            .map(|root| self.command_handlers(root, cx))
            .map(|root| composer::voice::shortcut_handlers(root, cx))
            .on_action(cx.listener(|this, _: &PreviousThread, _, cx| this.step_thread(-1, cx)))
            .on_action(cx.listener(|this, _: &NextThread, _, cx| this.step_thread(1, cx)))
            .on_action(cx.listener(|this, _: &TogglePalette, window, cx| {
                if this.palette_open {
                    this.palette.update(cx, |palette, cx| palette.dismiss(cx));
                } else {
                    this.palette_open = true;
                    this.palette
                        .update(cx, |palette, cx| palette.reset(window, cx));
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &NewThreadInProject, _, cx| {
                let project_id = match this.stores.nav.read(cx).view() {
                    Route::Thread(id) => this
                        .stores
                        .shell
                        .read(cx)
                        .shell
                        .thread(id)
                        .map(|t| t.project_id.clone()),
                    Route::Draft { project_id } => project_id.clone(),
                    Route::Settings | Route::Page(_) => None,
                };
                this.stores.navigate(Route::Draft { project_id }, cx);
            }))
            .on_action(cx.listener(|this, _: &NewThreadWithoutProject, _, cx| {
                start_without_project(&this.stores, cx)
            }))
            .on_action(cx.listener(|this, _: &CopyThreadReference, _, cx| {
                let Some(id) = this.current_thread(cx) else {
                    return;
                };
                let environment_id = this
                    .stores
                    .config
                    .read(cx)
                    .config
                    .raw
                    .pointer("/environment/environmentId")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let Some(thread) = this.stores.shell.read(cx).shell.thread(&id) else {
                    return;
                };
                if let crate::model::palette::Action::Copy { text, notice } =
                    crate::model::palette::copy_reference(thread, &environment_id)
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    if let Some(notice) = notice {
                        this.stores.notify(notice, None, cx);
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.stores.layout.update(cx, |layout, cx| {
                    layout.sidebar_open = true;
                    cx.notify();
                });
                this.sidebar
                    .update(cx, |sidebar, cx| sidebar.focus_search(window, cx));
            }))
            // `thread.settle`: un-settles a settled thread, else settles it and moves on.
            .on_action(cx.listener(|this, _: &SettleThread, _, cx| {
                if let Some(id) = this.current_thread(cx) {
                    let settled = this.stores.shell.read(cx).shell.thread(&id).is_some_and(|t| {
                        t.settled_override.as_deref() == Some("settled")
                    });
                    if settled {
                        this.stores.dispatch(commands::unsettle(&id));
                    } else {
                        this.sidebar
                            .update(cx, |sidebar, cx| sidebar.settle_and_advance(&id, cx));
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &PinThread, _, cx| {
                if let Some(id) = this.current_thread(cx) {
                    let pinned = this
                        .stores
                        .shell
                        .read(cx)
                        .shell
                        .thread(&id)
                        .is_some_and(|t| t.pinned_at.is_some());
                    if pinned {
                        sidebar::unpin_undoable(&this.stores, &id, cx);
                    } else {
                        this.stores.dispatch(commands::pin(&id));
                    }
                }
            }))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if this.resizing {
                    let width = event.position.x.clamp(sidebar_min, max_width);
                    this.stores.layout.update(cx, |layout, cx| {
                        layout.sidebar_width = width;
                        cx.notify();
                    });
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.resizing {
                        this.resizing = false;
                        cx.notify();
                    }
                }),
            )
            .when(sidebar_present, |root| {
                let sidebar = self.sidebar.clone().cached(StyleRefinement::default().size_full());
                let edge = theme::extra(cx).sidebar_edge;
                if sidebar_run.is_none() {
                    return root.child(
                        div()
                            .w(sidebar_width)
                            .h_full()
                            .flex_none()
                            .border_r_1()
                            .border_color(edge)
                            .child(sidebar),
                    );
                }
                // `sidebar-gap` and `sidebar-container`: the gap's width eases while the
                // full-width sidebar slides in from the left edge.
                let slot = div()
                    .relative()
                    .w(sidebar_width)
                    .h_full()
                    .flex_none()
                    .overflow_hidden()
                    .border_r_1()
                    .border_color(edge)
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right_0()
                            .w(sidebar_width - px(1.))
                            .child(sidebar),
                    );
                root.child(motion::animate(slot, "sidebar-motion", sidebar_run, move |slot, open| {
                    slot.w(sidebar_width * open)
                }))
            })
            .when(sidebar_open, |root| {
                root.child(
                    div()
                        .id("sidebar-rail")
                        .w(px(6.))
                        .h_full()
                        .ml(px(-3.))
                        .mr(px(-3.))
                        .cursor_col_resize()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                if event.click_count == 2 {
                                    this.stores.layout.update(cx, |layout, _| {
                                        layout.sidebar_width = px(SIDEBAR_WIDTH * css);
                                    });
                                } else {
                                    this.resizing = true;
                                }
                                cx.notify();
                            }),
                        ),
                )
            })
            .child(
                div()
                    .h_full()
                    .min_w_0()
                    .flex()
                    .map(|d| {
                        // `data-chat-column-maximized-away`: the maximized panel takes the row.
                        if panel == Some(right_panel::Placement::Maximized) {
                            d.w_0().flex_none().overflow_hidden()
                        } else {
                            d.flex_1()
                        }
                    })
                    .child(main),
            )
            .map(|root| match panel {
                Some(right_panel::Placement::Inline(_)) | None if panel_run.is_some() => {
                    // The content stays pinned to the right edge, so closing uncovers the chat.
                    let slot = div()
                        .h_full()
                        .flex_none()
                        .overflow_hidden()
                        .flex()
                        .justify_end()
                        .w(px(panel_width))
                        .child(self.right_panel.clone().cached(
                            StyleRefinement::default().w(px(panel_width)).h_full().flex_none(),
                        ));
                    root.child(motion::animate(slot, "panel-motion", panel_run, move |slot, open| {
                        slot.w(px(panel_width * open))
                    }))
                    .when(panel.is_some(), |root| {
                        root.child(right_panel::titlebar_controls(&self.stores, cx))
                    })
                }
                Some(right_panel::Placement::Inline(width)) => root
                    .child(self.right_panel.clone().cached(
                        StyleRefinement::default().w(px(width)).h_full().flex_none(),
                    ))
                    .child(right_panel::titlebar_controls(&self.stores, cx)),
                Some(right_panel::Placement::Maximized) => root
                    .child(
                        self.right_panel
                            .clone()
                            .cached(StyleRefinement::default().flex_1().h_full().min_w_0()),
                    )
                    .child(right_panel::titlebar_controls(&self.stores, cx)),
                Some(right_panel::Placement::Sheet(width)) => {
                    let stores = self.stores.clone();
                    let top = if cfg!(target_os = "macos") { 0. } else { chrome::top_bar() };
                    root.child(
                        div()
                            .id("right-panel-sheet-backdrop")
                            .absolute()
                            .inset_0()
                            .occlude()
                            .map(|d| popup::dialog_backdrop(d, cx))
                            .on_click(move |_, _, cx| right_panel::toggle(&stores, cx)),
                    )
                    .child(
                        div()
                            .id("right-panel-sheet")
                            .absolute()
                            .top(px(top))
                            .bottom_0()
                            .right_0()
                            .w(px(width))
                            .shadow_lg()
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(self.right_panel.clone().cached(
                                StyleRefinement::default().w(px(width)).h_full(),
                            )),
                    )
                }
                None => root,
            })
            .children(chrome::window_controls(window, cx))
            .when(settings_open, |root| {
                root.child(
                    div()
                        .id("settings-overlay")
                        .absolute()
                        .inset_0()
                        // A modal layer: what is under it gets no hover or clicks.
                        .occlude()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(self.settings.clone()),
                )
            })
            .when(usage_open, |root| {
                root.child(
                    div()
                        .id("usage-modal")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .child(self.usage.clone()),
                )
            })
            .when(self.palette_open, |root| {
                let (top, bottom) = palette::insets(window.viewport_size());
                root.child(
                    div()
                        .id("palette-backdrop")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .map(|d| popup::dialog_backdrop(d, cx))
                        .flex()
                        .flex_col()
                        .items_center()
                        .px_4()
                        .pt(top)
                        .pb(bottom)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.palette.update(cx, |palette, cx| palette.dismiss(cx));
                        }))
                        .child(
                            div()
                                .id("palette-card")
                                .on_click(|_, _, cx| cx.stop_propagation())
                                .child(self.palette.clone()),
                        ),
                )
            })
            .when_some(self.snooze.as_ref(), |root, (dialog, _)| root.child(dialog.clone()))
            .when_some(self.confirm.as_ref(), |root, confirm| {
                let view = cx.entity().downgrade();
                root.child(dialog::confirm(
                    confirm,
                    &self.confirm_focus,
                    move |window, cx| {
                        let _ = view.update(cx, |this, cx| this.close_dialogs(window, cx));
                    },
                    cx,
                ))
            })
            .children(details::overlay::views(cx))
            .children(ssh_prompt::views(cx))
            .children(settings::theme_editor::views(cx))
            .children(composer::voice::views(cx))
            .children(right_panel::search::views(window, cx))
            .child(self.toasts.clone())
    }
}
