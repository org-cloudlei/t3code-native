//! A browser tab: `PreviewView.tsx` with `PreviewChromeRow` (navigation, the address bar and the
//! row's actions), `PreviewMoreMenu`, the page, `PreviewFindBar`, `ZoomIndicator`,
//! `PreviewUnreachable` and `PreviewEmptyState` (local servers and recent URLs).

use super::super::webview::{DRAWS_OVER_PAGE, PageCommand};
use crate::i18n::{t_jsx, t_jsx_ctx};
use super::super::l10n;
use super::super::{MenuState, dropdown, icon_xs};
use super::annotate::{Annotation, AnnotationEvent};
use super::device_toolbar::DeviceToolbar;
use super::{BrowserEvent, BrowserStore, TabKey};
use crate::model::browser::viewport::{self as viewport_model, Viewport};
use crate::i18n::{Rich, t, t_ctx, t_text, t_with};
use crate::model::browser::{self as model, NavStatus};
use crate::state::Stores;
use crate::ui::dialog::{self, Variant};
use crate::ui::{keys, popup};
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

/// `ZoomIndicator`'s `HIDE_AFTER_MS`.
const ZOOM_SHOWN: Duration = Duration::from_millis(1500);
/// Where the find bar sits over the page, and the strip a page in a child window leaves it.
const FIND_INSET: f32 = 12.;
const FIND_HEIGHT: f32 = 36.;

/// What the tab knows of its project: the history key and the scripts' preview URLs.
#[derive(Clone, Default)]
pub struct Project {
    pub id: String,
    pub configured_urls: Vec<String>,
}

pub struct BrowserView {
    stores: Stores,
    store: Entity<BrowserStore>,
    /// `None` for the `browser:new` placeholder of a draft.
    key: Option<TabKey>,
    project: Project,
    url_input: Entity<InputState>,
    url_focused: bool,
    find_input: Entity<InputState>,
    find_open: bool,
    menu: MenuState,
    appearance_open: bool,
    details_open: bool,
    /// `data-workspace-focus-default`: a new tab puts the keyboard in its address bar.
    focus_address: bool,
    focus: FocusHandle,
    /// The annotation overlay while the page is annotated (`pickActive`).
    annotation: Option<(Entity<Annotation>, [Subscription; 2])>,
    toolbar: Option<Entity<DeviceToolbar>>,
    /// The page's area, measured as it paints.
    body: Rc<Cell<Bounds<Pixels>>>,
    /// The screenshot capture in flight.
    screenshot: Option<u64>,
    _subscriptions: Vec<Subscription>,
}

impl BrowserView {
    pub fn new(
        key: Option<TabKey>,
        project: Project,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stores = Stores::get(cx);
        let store = super::store(cx);
        let url_input = cx.new(|cx| InputState::new(window, cx).placeholder(t("Search or enter URL")));
        let find_input = cx.new(|cx| InputState::new(window, cx).placeholder(t("Find in page")));
        let focus = cx.focus_handle();
        let subscriptions = vec![
            // `previewFocus` follows the page's focus into the key context.
            cx.on_focus(&focus, window, |_, _, cx| cx.notify()),
            cx.on_blur(&focus, window, |_, _, cx| cx.notify()),
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe_in(&store, window, |this, _, event, window, cx| {
                this.store_event(event, window, cx)
            }),
            cx.subscribe_in(&url_input, window, |this, input, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::Focus => {
                        // The field shows the whole URL, selected, as an address bar does.
                        this.url_focused = true;
                        let url = this.status(cx).url().unwrap_or_default().to_owned();
                        input.update(cx, |input, cx| {
                            input.set_value(url, window, cx);
                            input.select_all(window, cx);
                        });
                        cx.notify();
                    }
                    InputEvent::Blur => {
                        this.url_focused = false;
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    InputEvent::Change => {}
                }
            }),
            cx.subscribe_in(&find_input, window, |this, input, event: &InputEvent, _, cx| {
                match event {
                    InputEvent::Change => {
                        let query = input.read(cx).value().to_string();
                        this.find(query, true, true, cx);
                    }
                    InputEvent::PressEnter { shift, .. } => this.step_find(!shift, cx),
                    _ => {}
                }
            }),
        ];
        if let Some((thread_id, _)) = &key {
            let thread_id = thread_id.clone();
            store.update(cx, |store, cx| store.watch_thread(&thread_id, cx));
        }
        Self {
            stores,
            store,
            key,
            project,
            url_input,
            url_focused: false,
            find_input,
            find_open: false,
            menu: MenuState::default(),
            appearance_open: false,
            details_open: false,
            focus_address: true,
            focus,
            annotation: None,
            toolbar: None,
            body: Rc::new(Cell::new(Bounds::default())),
            screenshot: None,
            _subscriptions: subscriptions,
        }
    }

    fn body_size(&self) -> viewport_model::Size {
        let size = self.body.get().size;
        viewport_model::size(f64::from(f32::from(size.width)), f64::from(f32::from(size.height)))
    }

    /// `handlePickElement`: starts an annotation, or cancels the one in progress.
    fn toggle_annotation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((annotation, _)) = self.annotation.take() {
            annotation.update(cx, |annotation, cx| annotation.cancel(cx));
            cx.notify();
            return;
        }
        let Some(key) = self.key.clone() else { return };
        if self.page(cx).is_none() {
            return;
        }
        self.blur_page(cx);
        let store = self.store.clone();
        let can_send = crate::ui::composer::ComposerView::main(cx).is_some();
        let annotation = cx.new(|cx| Annotation::new(store, key, can_send, window, cx));
        let subscription = cx.subscribe_in(&annotation, window, |this, _, event, window, cx| match event {
            AnnotationEvent::Done => {
                this.annotation = None;
                if let Some(page) = this.page(cx) {
                    page.focus(window, cx);
                }
                cx.notify();
            }
        });
        let frame_in = cx.observe(&annotation, |_, _, cx| cx.notify());
        self.annotation = Some((annotation, [subscription, frame_in]));
        cx.notify();
    }

    /// `handleCapture`: Shift records; while a recording runs, the button stops it.
    fn capture(&mut self, record: bool, cx: &mut Context<Self>) {
        let Some(key) = self.key.clone() else { return };
        if record || crate::media::recording::recording(&key, cx) {
            crate::media::recording::toggle(&self.stores, &key, cx);
            return;
        }
        self.screenshot = self.store.update(cx, |store, _| store.capture(&key));
    }

    /// `handlePictureInPicture`: the page floats over the chat, and the panel closes.
    fn float(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.key.clone() else { return };
        let source = Some(self.body_size()).filter(|s| s.width > 0. && s.height > 0.);
        super::super::update(&self.stores, &key.0, cx, |panel| panel.is_open = false);
        self.store.update(cx, |store, cx| store.float(&key, source, cx));
    }

    fn toggle_separate(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.key.clone() else { return };
        self.store.update(cx, |store, cx| super::separate::toggle(store, &key, cx));
    }

    /// `handleToggleDeviceToolbar`.
    fn toggle_device_toolbar(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.key.clone() else { return };
        let current = self.store.read(cx).viewport(&key);
        let next = if matches!(current, Viewport::Fill) {
            let default = self
                .stores
                .prefs
                .read(cx)
                .prefs
                .client
                .get("browserDefaultViewport")
                .and_then(|v| serde_json::from_value::<Viewport>(v.clone()).ok())
                .unwrap_or_default();
            let zoom = self.store.read(cx).page(&key).map_or(1., |p| p.zoom);
            let panel = Some(self.body_size()).filter(|s| s.width > 0.);
            viewport_model::toggle_viewport(&default, panel, zoom)
        } else {
            Viewport::Fill
        };
        self.store
            .update(cx, |store, cx| store.resize_viewport(&key, next, cx))
            .detach();
    }

    fn status(&self, cx: &App) -> NavStatus {
        let store = self.store.read(cx);
        let Some(key) = &self.key else {
            return NavStatus::Idle;
        };
        let snapshot = store.snapshot(key);
        match store.page(key) {
            Some(page) => page.nav_status(snapshot),
            None => snapshot.map(|s| s.nav_status.clone()).unwrap_or_default(),
        }
    }

    fn store_event(&mut self, event: &BrowserEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            BrowserEvent::Exposed => cx.notify(),
            BrowserEvent::Captured(key, id, png) if Some(key) == self.key.as_ref() && Some(*id) == self.screenshot => {
                self.screenshot = None;
                match png.as_ref() {
                    Ok(png) => {
                        let url = self.status(cx).url().unwrap_or_default().to_owned();
                        super::capture::save_screenshot(&self.stores, key.0.clone(), url, png.clone(), cx);
                    }
                    Err(error) => {
                        self.stores.show_toast(
                            crate::model::toast::Toast::error(t("Unable to capture screenshot"))
                                .error_description(error.clone()),
                            cx,
                        );
                    }
                }
            }
            // A page in a child window took the keyboard; the app's own focus steps aside. A
            // native view (macOS) already holds GPUI's focus.
            BrowserEvent::PageFocused(key) if Some(key) == self.key.as_ref() && !DRAWS_OVER_PAGE => {
                window.focus(&self.focus, cx);
            }
            BrowserEvent::Shortcut(key, keystroke) if Some(key) == self.key.as_ref() => {
                let keystroke = keystroke.clone();
                if !self.preview_key(&keystroke, window, cx) {
                    self.blur_page(cx);
                    let os = if cfg!(target_os = "macos") {
                        OperatingSystem::Mac
                    } else if cfg!(target_os = "windows") {
                        OperatingSystem::Windows
                    } else {
                        OperatingSystem::Linux
                    };
                    if let Ok(keystroke) = Keystroke::parse_with_os(&keystroke, os) {
                        window.focus(&self.focus, cx);
                        window.dispatch_keystroke(keystroke, cx);
                    }
                }
            }
            _ => {}
        }
    }

    fn page(&self, cx: &App) -> Option<super::Page> {
        let key = self.key.as_ref()?;
        self.store.read(cx).page(key)?.page.clone()
    }

    fn blur_page(&self, cx: &App) {
        if let Some(page) = self.page(cx) {
            page.send(PageCommand::Blur);
        }
    }

    /// A chord the focused page forwards, resolved with `previewFocus` as the web's preview
    /// shortcuts are: refresh, the address bar, zoom and find.
    fn preview_key(&mut self, keystroke: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let os = if cfg!(target_os = "macos") {
            OperatingSystem::Mac
        } else if cfg!(target_os = "windows") {
            OperatingSystem::Windows
        } else {
            OperatingSystem::Linux
        };
        let Ok(keystroke) = Keystroke::parse_with_os(keystroke, os) else {
            return false;
        };
        let context = keys::context_of(&window.context_stack())
            .set("previewFocus", true)
            .set("previewOpen", true)
            .set("editableFocus", false);
        match keys::resolve(&keystroke, &context, cx).as_deref() {
            Some("preview.refresh") => self.command(PageCommand::Reload, cx),
            Some("preview.focusUrl") => {
                self.blur_page(cx);
                window.focus(&self.url_input.focus_handle(cx), cx);
            }
            Some("preview.zoomIn") => self.zoom(1, cx),
            Some("preview.zoomOut") => self.zoom(-1, cx),
            Some("preview.resetZoom") => self.zoom(0, cx),
            Some("preview.find") => self.open_find(window, cx),
            _ => return false,
        }
        true
    }

    fn command(&mut self, command: PageCommand, cx: &mut Context<Self>) {
        let Some(key) = self.key.clone() else { return };
        self.store.update(cx, |store, cx| store.command(&key, command, cx));
    }

    fn zoom(&mut self, direction: i32, cx: &mut Context<Self>) {
        let Some(key) = self.key.clone() else { return };
        let current = self.store.read(cx).page(&key).map_or(1.0, |p| p.zoom);
        let next = model::step_zoom(current, direction);
        self.command(PageCommand::Zoom(next), cx);
        // `ZoomIndicator` hides itself 1.5s after the last change.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ZOOM_SHOWN).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// `handleSubmitUrl`: an address, or a search, from the address bar.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.url_input.read(cx).value().trim().to_owned();
        if input.is_empty() {
            return;
        }
        let template = self.store.read(cx).search_template(cx);
        match model::resolve_address_bar_input(&input, &template) {
            Ok(url) => {
                window.focus(&self.focus, cx);
                self.open_url(url.clone(), url, window, cx);
            }
            Err(_) => invalid_address(&self.stores, cx),
        }
    }

    /// `handleOpenServerUrl`: a local server or recent URL from the empty state.
    fn open_listed(&mut self, raw: String, window: &mut Window, cx: &mut Context<Self>) {
        match model::normalize_url(&raw) {
            Ok(url) => self.open_url(url, raw, window, cx),
            Err(_) => invalid_address(&self.stores, cx),
        }
    }

    fn open_url(&mut self, url: String, visit: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.key.clone() else {
            // `navigateToResolvedUrl` without a tab: a new session at the address.
            if let Some(thread_id) = super::route_thread(&self.stores, cx) {
                self.store
                    .update(cx, |store, cx| store.open_tab(&thread_id, Some(url), None, cx));
            } else {
                self.stores
                    .notify_error("Unable to open browser: send a message first.", cx);
            }
            return;
        };
        let project = self.project.id.clone();
        self.store.update(cx, |store, cx| {
            store.navigate(&key, url, window, cx);
            store.record_visit(&key, &project, &visit, cx);
        });
    }

    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let available = !matches!(self.status(cx), NavStatus::Idle | NavStatus::LoadFailed { .. })
            && self.page(cx).is_some();
        if !available {
            self.stores
                .notify(t("Find on page isn't available for this page"), None, cx);
            return;
        }
        self.find_open = true;
        self.blur_page(cx);
        let input = self.find_input.clone();
        input.update(cx, |input, cx| input.select_all(window, cx));
        window.focus(&input.focus_handle(cx), cx);
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_open = false;
        self.command(PageCommand::StopFind, cx);
        // Otherwise focus falls to nothing and the next find shortcut misses the page.
        if let Some(page) = self.page(cx) {
            page.focus(window, cx);
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn find(&mut self, query: String, forward: bool, new_session: bool, cx: &mut Context<Self>) {
        if query.is_empty() {
            self.command(PageCommand::StopFind, cx);
            return;
        }
        self.command(
            PageCommand::Find {
                query: query.chars().take(200).collect(),
                forward,
                new_session,
            },
            cx,
        );
    }

    fn step_find(&mut self, forward: bool, cx: &mut Context<Self>) {
        let query = self.find_input.read(cx).value().to_string();
        if !query.is_empty() {
            self.find(query, forward, false, cx);
        }
    }

    fn set_covered(&self, covered: bool, cx: &mut App) {
        super::set_covered("preview-menu", covered, cx);
    }

    fn render_chrome(&mut self, status: &NavStatus, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let store = self.store.read(cx);
        let page = self.key.as_ref().and_then(|key| store.page(key));
        let snapshot = self.key.as_ref().and_then(|key| store.snapshot(key));
        let (back, forward, loading) = page.map_or_else(
            || {
                (
                    snapshot.is_some_and(|s| s.can_go_back),
                    snapshot.is_some_and(|s| s.can_go_forward),
                    matches!(status, NavStatus::Loading { .. }),
                )
            },
            |page| (page.back, page.forward, page.loading),
        );
        let has_page = page.is_some_and(|p| p.page.is_some());
        let zoom = page.map_or(1.0, |p| p.zoom);
        let scheme = page.map_or("system", |p| p.color_scheme);
        let page_profile = page
            .map(|p| p.profile_id.clone())
            .or_else(|| snapshot.and_then(|s| s.profile_id.clone()));
        let (profiles, default_profile) = store.profiles(cx);
        let idle = matches!(status, NavStatus::Idle);
        let unreachable = matches!(status, NavStatus::LoadFailed { .. });
        let tab = self.key.is_some();
        let url = status.url().unwrap_or_default().to_owned();
        let url_focused = self.url_focused || self.url_input.focus_handle(cx).is_focused(window);
        if !url_focused && self.url_input.read(cx).value().as_ref() != url {
            let input = self.url_input.clone();
            let shown = url.clone();
            input.update(cx, |input, cx| input.set_value(shown, window, cx));
        }

        let button = |id: &'static str,
                      icon: Lucide,
                      label: String,
                      enabled: bool,
                      cx: &mut Context<Self>| {
            let element = icon_xs(id, icon, false, false, cx)
                .debug_selector(|| id.into())
                .tooltip(tip(label));
            if enabled {
                element
            } else {
                element.opacity(0.64).cursor_default()
            }
        };
        let nav = h_flex()
            .gap(px(2.))
            .child(
                button("preview-back", Lucide::ArrowLeft, t_jsx_ctx("Back", "browser navigation"), back, cx).when(back, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| this.command(PageCommand::Back, cx)))
                }),
            )
            .child(
                button("preview-forward", Lucide::ArrowRight, t_jsx_ctx("Forward", "browser navigation"), forward, cx)
                    .when(forward, |b| {
                        b.on_click(
                            cx.listener(|this, _, _, cx| this.command(PageCommand::Forward, cx)),
                        )
                    }),
            )
            .child(
                button(
                    "preview-refresh",
                    Lucide::RefreshCw,
                    if loading { t_ctx("Stop", "stop loading the page") } else { t("Refresh") },
                    !idle,
                    cx,
                )
                .when(!idle, |b| {
                    b.on_click(cx.listener(move |this, _, _, cx| {
                        this.command(
                            if loading {
                                PageCommand::Stop
                            } else {
                                PageCommand::Reload
                            },
                            cx,
                        )
                    }))
                }),
            );

        // `leadingActions`: the tab's profile, when it isn't the default.
        let profile_id = page_profile.unwrap_or_else(|| default_profile.clone());
        let profile_name = profiles
            .iter()
            .find(|p| p.id == profile_id)
            .map_or_else(|| t("Removed profile"), |p| p.name.clone());
        let badge = (profile_id != default_profile).then(|| {
            div()
                .id("preview-profile")
                .max_w(px(112.))
                .flex_none()
                .h(px(20.))
                .px(px(6.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .border_1()
                .border_color(theme.border)
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .tooltip(tip(profile_name.clone()))
                .child(div().truncate().child(profile_name.clone()))
        });

        // `InputGroup variant="ghost"`: borderless until hovered or focused.
        let open_external = (tab && !url_focused).then(|| {
            div()
                .flex_none()
                .pr(px(9.))
                .child(
                    div()
                        .invisible()
                        .group_hover("preview-address", |s| s.visible())
                        .child(
                            icon_xs("preview-open-external", Lucide::ExternalLink, false, false, cx)
                                .tooltip(tip(t_jsx("Open in system browser")))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let url = this.status(cx).url().map(str::to_owned);
                                    if let Some(url) = url {
                                        cx.open_url(&url);
                                    }
                                })),
                        ),
                )
        });
        let ring = theme.ring;
        let hover = theme.muted.opacity(0.4);
        let address = h_flex()
            .id("preview-address")
            .group("preview-address")
            .flex_1()
            .min_w_0()
            .h(px(28.))
            .rounded(px(8.))
            .border_1()
            .map(|d| {
                if url_focused {
                    d.border_color(ring)
                        .bg(theme.background)
                        .shadow(vec![BoxShadow {
                            color: ring.opacity(0.24),
                            offset: point(px(0.), px(0.)),
                            blur_radius: px(0.),
                            spread_radius: px(3.),
                            inset: true,
                        }])
                } else {
                    d.border_color(transparent_black()).hover(move |s| s.bg(hover))
                }
            })
            .tw_sm()
            .child(
                Input::new(&self.url_input)
                    .appearance(false)
                    .px(px(8.))
                    .h(px(26.))
                    .flex_1()
                    .min_w_0(),
            )
            .children(open_external)
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                // Escape restores the page's URL and leaves the field.
                this.url_focused = false;
                window.focus(&this.focus, cx);
                cx.notify();
            }));

        let more_open = self.menu.open;
        let more = div()
            .relative()
            .flex_none()
            .child(
                icon_xs("preview-more", Lucide::EllipsisVertical, false, more_open, cx)
                    .debug_selector(|| "Preview menu".into())
                    .when(!more_open, |d| d.tooltip(tip(t_jsx_ctx("More", "more actions menu"))))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.menu.toggle();
                        this.appearance_open = false;
                        let open = this.menu.open;
                        this.set_covered(open, cx);
                        cx.notify();
                    })),
            )
            .children(more_open.then(|| self.render_menu(has_page, zoom, scheme, &profile_name, cx)));

        let row = h_flex()
            .h(px(28.))
            .flex_none()
            .mb(px(12.))
            .px_2()
            .gap_1()
            .child(nav)
            .children(badge)
            .child(address)
            .child({
                let picking = self.annotation.is_some();
                let primary = theme.primary;
                icon_xs("preview-annotate", Lucide::MousePointerClick, false, picking, cx)
                    .debug_selector(|| "preview-annotate".into())
                    .when(picking, |d| d.bg(theme.secondary).text_color(primary))
                    .tooltip(tip(t(if unreachable {
                        "Page didn't load. Pick is unavailable until the page renders"
                    } else if picking {
                        "Cancel annotation (Esc)"
                    } else {
                        "Annotate elements, regions, and drawings"
                    })))
                    .map(|b| {
                        if tab && !unreachable && has_page {
                            b.on_click(cx.listener(|this, _, window, cx| this.toggle_annotation(window, cx)))
                        } else {
                            b.opacity(0.64).cursor_default()
                        }
                    })
            })
            .child({
                let recording = self.key.as_ref().is_some_and(|key| crate::media::recording::active(key, window, cx));
                let label = t(if recording { "Stop recording" } else { "Screenshot · Shift-click to record" });
                crate::media::recording::capture_button(
                    button("preview-capture", Lucide::Camera, label, has_page && !unreachable, cx),
                    recording,
                    cx,
                )
                .when(has_page && !unreachable, |b| {
                    b.on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                        this.capture(event.modifiers().shift, cx)
                    }))
                })
            })
            .child(
                button(
                    "preview-float",
                    Lucide::PictureInPicture2,
                    t("Float preview over chat"),
                    has_page && !unreachable,
                    cx,
                )
                .when(has_page && !unreachable, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| this.float(cx)))
                }),
            )
            .child(more);
        // The loading bar along the row's bottom edge (`preview-loading-progress`), at the
        // width reduced motion holds it.
        let progress = loading.then(|| {
            div()
                .absolute()
                .left_0()
                .bottom(px(10.))
                .h(px(2.))
                .w(relative(0.9))
                .rounded_r_full()
                .bg(theme.primary)
        });
        div().relative().child(row).children(progress).into_any_element()
    }

    /// The emulated viewport, while the device toolbar shows; the toolbar's drag wins.
    fn device_viewport(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Viewport> {
        let key = self.key.clone()?;
        let setting = self.store.read(cx).viewport(&key);
        if matches!(setting, Viewport::Fill) {
            self.toolbar = None;
            return None;
        }
        let store = self.store.clone();
        let toolbar = self
            .toolbar
            .get_or_insert_with(|| cx.new(|cx| DeviceToolbar::new(store, key, window, cx)))
            .clone();
        Some(toolbar.read(cx).effective(cx))
    }

    /// The page in its box: filling the area, or laid out under the device toolbar at its
    /// viewport (`HostedBrowserWebview`), with the annotation overlay in its place while one runs.
    fn render_page(
        &mut self,
        page: &super::Page,
        viewport: Option<Viewport>,
        annotation: Option<Entity<Annotation>>,
        covered: bool,
        cx: &mut Context<Self>,
    ) -> (AnyElement, bool) {
        let theme = cx.theme().clone();
        let Some(key) = self.key.clone() else {
            return (div().into_any_element(), false);
        };
        let zoom = self.store.read(cx).page(&key).map_or(1., |p| p.zoom);
        let container = self.body_size();
        let Some(viewport) = viewport.filter(|_| container.width > 0. && container.height > 0.) else {
            self.store.update(cx, |store, _| store.apply_zoom(&key, zoom));
            if let Some(annotation) = annotation {
                let body = div()
                    .absolute()
                    .inset_0()
                    .child(page.parked_element())
                    .child(annotation)
                    .into_any_element();
                return (body, !covered);
            }
            // Under a menu that the page's child window would cover.
            if covered {
                return (div().into_any_element(), false);
            }
            // A page in a child window can't sit under the find bar, so it starts below.
            let inset = if self.find_open && !DRAWS_OVER_PAGE {
                FIND_INSET * 2. + FIND_HEIGHT
            } else {
                0.
            };
            let body = div()
                .absolute()
                .inset_0()
                .pt(px(inset))
                .child(page.element())
                .into_any_element();
            return (body, true);
        };
        let layout = viewport_model::device_layout(container, &viewport, zoom);
        self.store
            .update(cx, |store, _| store.apply_zoom(&key, viewport_model::page_zoom(zoom, &layout)));
        let toolbar = self.toolbar.clone();
        let rails = toolbar
            .as_ref()
            .map(|toolbar| toolbar.update(cx, |toolbar, cx| {
                toolbar.set_width(container.width as f32);
                toolbar.render_rails(&layout, container, zoom, cx)
            }))
            .unwrap_or_default();
        let (x, y, width, height) = (layout.x as f32, layout.y as f32, layout.width as f32, layout.height as f32);
        let boxed = || div().absolute().left(px(x)).top(px(y)).w(px(width)).h(px(height));
        let shown = !covered;
        let content = match annotation {
            Some(annotation) => boxed()
                .child(page.parked_element())
                .child(annotation)
                .into_any_element(),
            None if covered => div().into_any_element(),
            None => boxed().child(page.element()).into_any_element(),
        };
        let body = div()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .bg(theme.muted.opacity(0.35))
            .child(
                div()
                    .absolute()
                    .left(px(x - 1.))
                    .top(px(y - 1.))
                    .w(px(width + 2.))
                    .h(px(height + 2.))
                    .border_1()
                    .border_color(theme.border.opacity(0.7))
                    .shadow_sm(),
            )
            .child(content)
            .children(toolbar)
            .children(rails)
            .into_any_element();
        (body, shown)
    }

    /// `PreviewMoreMenu`.
    fn render_menu(
        &self,
        enabled: bool,
        zoom: f64,
        scheme: &'static str,
        profile: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let (separate, device_toolbar) = match &self.key {
            Some(key) => {
                let store = self.store.read(cx);
                (store.separate_open(key), !matches!(store.viewport(key), Viewport::Fill))
            }
            None => (false, false),
        };
        let item = |id: &'static str, label: String, enabled: bool, cx: &mut Context<Self>| {
            popup::item(id, cx)
                .child(div().flex_1().child(label))
                .when(!enabled, |d| d.opacity(0.64).cursor_default())
        };
        let shortcut = keys::label_in(
            "preview.find",
            keys::context().set("previewFocus", true).set("previewOpen", true),
            cx,
        )
        .unwrap_or_default();
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.menu.dismiss();
            this.appearance_open = false;
            this.set_covered(false, cx);
            cx.notify();
        };
        let zoom_button = |id: &'static str, icon: Lucide, label: &'static str, outline: bool, direction: i32, cx: &mut Context<Self>| {
            let base = icon_xs(id, icon, false, false, cx).tooltip(tip(t(label)));
            let base = if outline {
                base.border_1()
                    .border_color(theme.input)
                    .bg(dialog::control_fill(cx))
            } else {
                base
            };
            base.when(enabled, |b| {
                b.on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.zoom(direction, cx)
                }))
            })
            .when(!enabled, |b| b.opacity(0.64).cursor_default())
        };
        let appearance = self.appearance_open.then(|| {
            let radio = |value: &'static str, label: String, cx: &mut Context<Self>| {
                popup::item(SharedString::from(format!("appearance-{value}")), cx)
                    .child(
                        div()
                            .size(px(16.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(scheme == value, |d| {
                                d.child(div().size(px(6.)).rounded_full().bg(theme.foreground))
                            }),
                    )
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let dark = match value {
                            "dark" => Some(true),
                            "light" => Some(false),
                            _ => None,
                        };
                        this.command(PageCommand::ColorScheme(dark), cx);
                        close(this, cx);
                    }))
            };
            div()
                .absolute()
                .top(px(0.))
                .right(relative(1.))
                .mr_1()
                .child(
                    popup::menu(cx)
                        .id("preview-appearance-menu")
                        .child(radio("system", t_ctx("System", "color scheme"), cx))
                        .child(radio("light", t_ctx("Light", "color scheme"), cx))
                        .child(radio("dark", t_ctx("Dark", "color scheme"), cx)),
                )
        });
        let view = cx.entity().downgrade();
        let menu = popup::menu(cx)
            .id("preview-more-menu")
            .relative()
            .child(
                item("preview-find", t_jsx("Find on page"), enabled, cx)
                    .child(
                        div()
                            .tw_xs()
                            .text_color(crate::theme::extra(cx).secondary_label)
                            .child(shortcut),
                    )
                    .when(enabled, |d| {
                        d.on_click(cx.listener(move |this, _, window, cx| {
                            close(this, cx);
                            this.open_find(window, cx)
                        }))
                    }),
            )
            .child(item("preview-hard-reload", t_jsx("Hard reload"), enabled, cx).when(enabled, |d| {
                d.on_click(cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    this.command(PageCommand::HardReload, cx)
                }))
            }))
            .child(item("preview-devtools", t_jsx("Open DevTools"), enabled, cx).when(enabled, |d| {
                d.on_click(cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    this.command(PageCommand::DevTools, cx)
                }))
            }))
            .child(
                item(
                    "preview-window",
                    t(if separate { "Close separate preview window" } else { "Open separate preview window" }),
                    enabled,
                    cx,
                )
                .when(enabled, |d| {
                    d.on_click(cx.listener(move |this, _, _, cx| {
                        close(this, cx);
                        this.toggle_separate(cx)
                    }))
                }),
            )
            .child(
                item(
                    "preview-device-toolbar",
                    t(if device_toolbar { "Hide device toolbar" } else { "Show device toolbar" }),
                    enabled,
                    cx,
                )
                .when(enabled, |d| {
                    d.on_click(cx.listener(move |this, _, _, cx| {
                        close(this, cx);
                        this.toggle_device_toolbar(cx)
                    }))
                }),
            )
            .child(
                item("preview-appearance", t_jsx("Appearance"), enabled, cx)
                    .child(
                        lucide(Lucide::ChevronRight)
                            .size(px(16.))
                            .text_color(theme.muted_foreground.opacity(0.8)),
                    )
                    .when(enabled, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| {
                            this.appearance_open = !this.appearance_open;
                            cx.notify();
                        }))
                    }),
            )
            .child(popup::separator(cx))
            .child(
                h_flex()
                    .min_h(px(28.))
                    .px_2()
                    .py_1()
                    .justify_between()
                    .tw_sm()
                    .when(!enabled, |d| d.opacity(0.64))
                    .child(t_jsx("Zoom"))
                    .child(
                        h_flex()
                            .gap_1()
                            .child(zoom_button("preview-zoom-out", Lucide::Minus, "Zoom out", true, -1, cx))
                            .child(
                                div()
                                    .min_w(px(48.))
                                    .text_center()
                                    .tw_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(model::zoom_label(zoom)),
                            )
                            .child(zoom_button("preview-zoom-in", Lucide::Plus, "Zoom in", true, 1, cx))
                            .child(zoom_button("preview-zoom-reset", Lucide::RotateCcw, "Reset zoom", false, 0, cx)),
                    ),
            )
            .child(popup::separator(cx))
            .child(popup::label(t_text("Profile: {1}", &[profile], None), cx).max_w(px(256.)).truncate())
            .child(item("preview-clear-cookies", t_jsx("Clear cookies"), true, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    close(this, cx);
                    this.command(PageCommand::ClearData, cx)
                },
            )))
            .child(item("preview-clear-cache", t_jsx("Clear cache"), true, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    close(this, cx);
                    this.command(PageCommand::ClearData, cx)
                },
            )))
            .children(appearance);
        dropdown("preview-more-dropdown", 30., true, menu, move |_, cx| {
            let _ = view.update(cx, |this, cx| close(this, cx));
        })
    }

    /// `PreviewEmptyState`.
    fn render_empty(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let configured = self.project.configured_urls.clone();
        self.store.update(cx, |store, cx| store.want_servers(&configured, cx));
        let store = self.store.read(cx);
        let servers = store.servers(&configured, cx);
        let recents = store.history.recent(&self.project.id);
        if servers.is_empty() && recents.is_empty() {
            return v_flex()
                .flex_1()
                .size_full()
                .items_center()
                .justify_center()
                .p(px(48.))
                .text_center()
                .child(
                    div()
                        .mb_6()
                        .size(px(36.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.popover)
                        .shadow(dialog::control_shadow())
                        .child(lucide(Lucide::Globe).size(px(18.)).text_color(theme.muted_foreground)),
                )
                .child(div().tw_xl().font_weight(FontWeight::SEMIBOLD).child(t_jsx("No preview yet")))
                .child(
                    div()
                        .mt_1()
                        .max_w(px(384.))
                        .tw_sm()
                        .text_color(theme.muted_foreground)
                        .child(t_jsx("Type a URL above, or run a dev script. Local servers this thread starts will show up here automatically.")),
                )
                .into_any_element();
        }
        let header = |icon: AnyElement, title: String| {
            h_flex()
                .gap_2()
                .tw_sm()
                .text_color(theme.muted_foreground)
                .child(icon)
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
        };
        let list = |rows: Vec<AnyElement>| {
            let border = theme.border.opacity(0.6);
            let mut children = Vec::new();
            for (index, row) in rows.into_iter().enumerate() {
                if index > 0 {
                    children.push(div().h_px().bg(border).into_any_element());
                }
                children.push(row);
            }
            v_flex()
                .overflow_hidden()
                .rounded(px(12.))
                .border_1()
                .border_color(theme.border.opacity(0.7))
                .bg(theme.background)
                .children(children)
        };
        let row_hover = theme.accent.opacity(0.4);
        let mut sections = Vec::new();
        if !recents.is_empty() {
            let rows = recents
                .into_iter()
                .enumerate()
                .map(|(index, entry)| {
                    let label = model::recent_label(&entry.url);
                    let subtitle = format!(
                        "{}{}",
                        if entry.title.is_some() { format!("{label} · ") } else { String::new() },
                        l10n::relative_label(
                            &chrono::DateTime::from_timestamp_millis(entry.last_visited_at)
                                .map(|at| at.to_rfc3339())
                                .unwrap_or_default(),
                            chrono::Utc::now(),
                        )
                    );
                    let open = entry.url.clone();
                    let remove = entry.url.clone();
                    let group: SharedString = format!("recent-{index}").into();
                    div()
                        .id(SharedString::from(format!("recent-url-{index}")))
                        .group(group.clone())
                        .relative()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .py_3()
                        .pr(px(40.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(row_hover))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_listed(open.clone(), window, cx)
                        }))
                        .child(mockup(cx))
                        .child(
                            v_flex()
                                .min_w_0()
                                .flex_1()
                                .child(div().truncate().tw_sm().font_weight(FontWeight::MEDIUM).child(entry.title.clone().unwrap_or(label)))
                                .child(div().truncate().tw_xs().text_color(theme.muted_foreground).child(subtitle)),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("recent-remove-{index}")))
                                .absolute()
                                .right(px(12.))
                                .p_1()
                                .rounded(px(4.))
                                .invisible()
                                .group_hover(group, |s| s.visible())
                                .text_color(theme.muted_foreground)
                                .tooltip(tip(t_with("Remove {url} from history", &[("url", &model::recent_label(&remove))])))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    let project = this.project.id.clone();
                                    let url = remove.clone();
                                    this.store.update(cx, |store, cx| store.remove_recent(&project, &url, cx));
                                }))
                                .child(lucide(Lucide::X).size(px(14.))),
                        )
                        .into_any_element()
                })
                .collect();
            sections.push(
                v_flex()
                    .gap_3()
                    .child(header(gpui_kit::component::Icon::empty()
                            .path("icons/history.svg")
                            .size(px(16.))
                            .flex_none()
                            .into_any_element(), t_jsx("Recently used")))
                    .child(list(rows))
                    .into_any_element(),
            );
        }
        if !servers.is_empty() {
            let rows = servers
                .into_iter()
                .enumerate()
                .map(|(index, server)| {
                    let url = server.url.clone();
                    div()
                        .id(SharedString::from(format!("local-server-{index}")))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .py_3()
                        .cursor_pointer()
                        .hover(move |s| s.bg(row_hover))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_listed(url.clone(), window, cx)
                        }))
                        .child(mockup(cx))
                        .child(
                            v_flex()
                                .min_w_0()
                                .flex_1()
                                .child(div().truncate().tw_sm().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(server.title.clone()))
                                .child(div().truncate().tw_xs().text_color(theme.muted_foreground).child(format!("{}:{}", server.host, server.port))),
                        )
                        .into_any_element()
                })
                .collect();
            sections.push(
                v_flex()
                    .gap_3()
                    .child(header(lucide(Lucide::RadioTower).size(px(16.)).flex_none().into_any_element(), t_jsx("Local servers")))
                    .child(list(rows))
                    .child(
                        div()
                            .px_1()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(t_jsx("Select a live local server to open it in this browser tab.")),
                    )
                    .into_any_element(),
            );
        }
        // `scrollbar-gutter-both px-5 py-8`: 6px gutters either side of the 20px padding.
        div()
            .id("preview-empty")
            .size_full()
            .overflow_y_scroll()
            .px(px(26.))
            .py_8()
            .child(
                v_flex()
                    .mx_auto()
                    .w_full()
                    .max_w(px(576.))
                    .gap_6()
                    .children(sections),
            )
            .into_any_element()
    }

    /// `PreviewUnreachable`.
    fn render_unreachable(&self, url: &str, code: i64, description: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let host = url::Url::parse(url)
            .ok()
            .and_then(|u| model::host_with_port(&u))
            .unwrap_or_else(|| url.to_owned());
        let friendly = model::describe_error(description);
        let label = if description.is_empty() {
            format!("ERR_{}", if code == 0 { "FAILED".into() } else { code.abs().to_string() })
        } else {
            description.to_owned()
        };
        let details = self.details_open.then(|| {
            v_flex()
                .mt_6()
                .p_4()
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.muted.opacity(0.4))
                .tw_sm()
                .child(div().mb_2().font_weight(FontWeight::MEDIUM).child(t_jsx("Try:")))
                .children(
                    [
                        "Checking your connection",
                        "Confirming the dev server is running",
                        "Checking the proxy and the firewall",
                    ]
                    .map(|line| {
                        h_flex()
                            .gap_2()
                            .pl_2()
                            .text_color(theme.muted_foreground)
                            .child("•")
                            .child(t_jsx(line))
                    }),
                )
        });
        div()
            .id("preview-unreachable")
            .absolute()
            .inset_0()
            .bg(theme.background)
            .overflow_y_scroll()
            .child(
                v_flex()
                    .mx_auto()
                    .w_full()
                    .max_w(px(576.))
                    .min_h_full()
                    .px_8()
                    .py(px(64.))
                    .child(
                        svg()
                            .path("app-icons/PreviewError.svg")
                            .mb_6()
                            .size(px(48.))
                            .text_color(theme.muted_foreground.opacity(0.7)),
                    )
                    .child(
                        div()
                            .mb_3()
                            .tw(24., 30.)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t_jsx("This site can’t be reached")),
                    )
                    .child(
                        div()
                            .tw(14., 22.75)
                            .text_color(theme.muted_foreground)
                            .child(
                                h_flex().flex_wrap().children(
                                    crate::i18n::t_parts("<span>{2}</span>: {3}.").into_iter().map(|part| match part {
                                        Rich::Element { .. } => div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.foreground)
                                            .child(host.clone()),
                                        Rich::Value(_) => div().child(friendly.clone()),
                                        Rich::Text(text) => div().whitespace_nowrap().child(text),
                                    }),
                                ),
                            ),
                    )
                    .children(details)
                    .child(
                        div()
                            .mt_8()
                            .tw_xs()
                            .text_color(theme.muted_foreground.opacity(0.7))
                            .child(label.to_uppercase()),
                    )
                    .child(
                        h_flex()
                            .mt_auto()
                            .pt_8()
                            .gap_2()
                            .child(
                                sm(dialog::button("preview-details", None, t(if self.details_open { "Hide details" } else { "Details" }), Variant::Outline, cx))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.details_open = !this.details_open;
                                        cx.notify();
                                    })),
                            )
                            .child(div().flex_1())
                            .child(
                                sm(dialog::button("preview-reload", None, t_jsx("Reload"), Variant::Primary, cx))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.details_open = false;
                                        this.command(PageCommand::Reload, cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// `PreviewFindBar`.
    fn render_find(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let key = self.key.clone();
        let result = key
            .as_ref()
            .and_then(|key| self.store.read(cx).page(key)?.find);
        let has_query = !self.find_input.read(cx).value().is_empty();
        let no_results = has_query && result.is_some_and(|(_, matches)| matches == 0);
        let label = match (has_query, result) {
            (true, Some((active, matches))) => {
                format!("{}/{matches}", if matches == 0 { 0 } else { active })
            }
            _ => String::new(),
        };
        let navigable = result.is_some_and(|(_, matches)| matches > 0);
        let step = |id: &'static str, icon: Lucide, label: &'static str, forward: bool, cx: &mut Context<Self>| {
            icon_xs(id, icon, false, false, cx)
                .rounded_full()
                .tooltip(tip(t(label)))
                .when(!navigable, |b| b.opacity(0.64).cursor_default())
                .when(navigable, |b| {
                    b.on_click(cx.listener(move |this, _, _, cx| this.step_find(forward, cx)))
                })
        };
        h_flex()
            .id("preview-find")
            .absolute()
            .top(px(FIND_INSET))
            .right(px(FIND_INSET))
            .w(px(352.))
            .max_w(relative(1.))
            .h(px(FIND_HEIGHT))
            .pl(px(15.))
            .pr_1()
            .gap(px(2.))
            .rounded(px(16.))
            .bg(popup::glass(cx))
            .border_1()
            .border_color(popup::glass_border(cx))
            .shadow(vec![BoxShadow {
                color: hsla(0., 0., 0., if theme.is_dark() { 0.8 } else { 0.55 }),
                offset: point(px(0.), px(16.)),
                blur_radius: px(40.),
                spread_radius: px(-18.),
                inset: false,
            }])
            .tw_sm()
            .child(Input::new(&self.find_input).appearance(false).h(px(26.)).flex_1().min_w_0())
            .child(
                div()
                    .min_w(px(40.))
                    .text_center()
                    .tw_xs()
                    .text_color(if no_results { theme.danger } else { theme.muted_foreground })
                    .child(label),
            )
            .child(step("find-previous", Lucide::ChevronUp, "Previous match", false, cx))
            .child(step("find-next", Lucide::ChevronDown, "Next match", true, cx))
            .child(
                icon_xs("find-close", Lucide::X, false, false, cx)
                    .rounded_full()
                    .tooltip(tip(t("Close find")))
                    .on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx))),
            )
            .capture_action(cx.listener(|this, _: &Escape, window, cx| this.close_find(window, cx)))
            .into_any_element()
    }
}

/// `Button size="sm"`: 28px tall, 9px across.
fn sm(button: Stateful<Div>) -> Stateful<Div> {
    button.h(px(28.)).px(px(9.)).gap(px(6.))
}

/// `BrowserMockup`: the stand-in icon of a page with no favicon.
fn mockup(cx: &App) -> AnyElement {
    let theme = cx.theme();
    let extra = crate::theme::extra(cx);
    let dot = |color: Hsla| div().size(px(3.)).rounded_full().bg(color.opacity(0.8));
    v_flex()
        .size(px(28.))
        .flex_none()
        .gap(px(2.))
        .overflow_hidden()
        .rounded(px(4.))
        .border_1()
        .border_color(theme.border.opacity(0.6))
        .bg(theme.popover)
        .shadow(dialog::control_shadow())
        .p_1()
        .child(
            h_flex()
                .gap(px(2.))
                .child(dot(theme.danger))
                .child(dot(extra.warning))
                .child(dot(theme.success)),
        )
        .child(
            v_flex()
                .mt(px(1.))
                .gap(px(2.))
                .child(div().h(px(2.)).w_full().rounded_full().bg(theme.muted_foreground.opacity(0.3)))
                .child(div().h(px(2.)).w(relative(0.6)).rounded_full().bg(theme.muted_foreground.opacity(0.2))),
        )
        .into_any_element()
}

impl Focusable for BrowserView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for BrowserView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::widgets::sync_placeholder(&self.url_input, t("Search or enter URL"), window, cx);
        crate::ui::widgets::sync_placeholder(&self.find_input, t("Find in page"), window, cx);
        let theme = cx.theme().clone();
        if let Some(key) = self.key.clone() {
            self.store.update(cx, |store, cx| store.ensure_page(&key, window, cx));
        }
        let status = self.status(cx);
        if std::mem::take(&mut self.focus_address) && status == NavStatus::Idle {
            window.focus(&self.url_input.focus_handle(cx), cx);
        }
        let chrome = self.render_chrome(&status, window, cx);
        let store = self.store.read(cx);
        let snapshot = self.key.as_ref().and_then(|key| store.snapshot(key)).cloned();
        let page_state = self.key.as_ref().and_then(|key| store.page(key));
        let page = page_state.and_then(|p| p.page.clone());
        let zoom = page_state.map_or(1.0, |p| p.zoom);
        let zoom_shown = page_state
            .and_then(|p| p.zoomed_at)
            .is_some_and(|at| at.elapsed() < ZOOM_SHOWN);
        let error = store.page_error().map(str::to_owned);
        let covered = store.covered;
        let server_tab = snapshot.as_ref().is_some_and(|s| s.server_runtime());
        let mut page_shown = false;
        let body: AnyElement = match &status {
            _ if server_tab => message("This tab runs in the environment's browser, which this app can't show yet.", cx),
            NavStatus::Idle => self.render_empty(cx),
            NavStatus::LoadFailed { url, code, description, .. } => {
                let (url, code, description) = (url.clone(), *code, description.clone());
                self.render_unreachable(&url, code, &description, cx)
            }
            _ => match (&page, error) {
                (Some(page), _) => {
                    let viewport = self.device_viewport(window, cx);
                    let annotation = self
                        .annotation
                        .as_ref()
                        .map(|(a, _)| a.clone())
                        .filter(|a| a.read(cx).has_frame());
                    let (body, shown) = self.render_page(page, viewport, annotation, covered, cx);
                    page_shown = shown;
                    body
                }
                (None, Some(error)) => message(&error, cx),
                (None, None) => div().into_any_element(),
            },
        };
        let shown = page_shown.then(|| self.key.clone()).flatten();
        self.store.update(cx, |store, _| store.show_only(shown));
        if page_shown
            && let Some(key) = &self.key
        {
            // Shown in the panel, the page isn't the floating one any more.
            let floating = self.store.read(cx).floating_tab(&key.0).as_ref() == Some(key);
            if floating && self.stores.layout.read(cx).right_open(&key.0) {
                let thread = key.0.clone();
                self.store.update(cx, |store, cx| store.unfloat(&thread, cx));
            }
        }
        let body_bounds = self.body.clone();
        let measure = canvas(move |bounds, _, _| body_bounds.set(bounds), |_, _, _, _| {})
            .absolute()
            .inset_0();
        let zoom_pill = (zoom_shown && page_shown && DRAWS_OVER_PAGE).then(|| {
            div()
                .absolute()
                .top_3()
                .right_3()
                .rounded_full()
                .border_1()
                .border_color(theme.border.opacity(0.7))
                .bg(theme.popover.opacity(0.95))
                .px(px(10.))
                .py_1()
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .shadow_md()
                .child(model::zoom_label(zoom))
        });
        let find = (self.find_open && page_shown).then(|| self.render_find(cx));
        v_flex()
            .id("preview-view")
            .track_focus(&self.focus)
            // `previewFocus`: the page itself, not its address bar, has the keyboard.
            .key_context(if self.focus.is_focused(window) {
                "PreviewView previewFocus"
            } else {
                "PreviewView"
            })
            .on_action(cx.listener(|this, _: &keys::PreviewRefresh, _, cx| {
                this.command(PageCommand::Reload, cx)
            }))
            .on_action(cx.listener(|this, _: &keys::PreviewFocusUrl, window, cx| {
                this.blur_page(cx);
                window.focus(&this.url_input.focus_handle(cx), cx);
            }))
            .on_action(cx.listener(|this, _: &keys::PreviewZoomIn, _, cx| this.zoom(1, cx)))
            .on_action(cx.listener(|this, _: &keys::PreviewZoomOut, _, cx| this.zoom(-1, cx)))
            .on_action(cx.listener(|this, _: &keys::PreviewResetZoom, _, cx| this.zoom(0, cx)))
            .on_action(cx.listener(|this, _: &keys::PreviewFind, window, cx| this.open_find(window, cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let keystroke = &event.keystroke;
                let modifier = if cfg!(target_os = "macos") {
                    keystroke.modifiers.platform
                } else {
                    keystroke.modifiers.control
                };
                if !modifier || keystroke.modifiers.alt {
                    return;
                }
                let chord = format!(
                    "{}-{}",
                    if cfg!(target_os = "macos") { "cmd" } else { "ctrl" },
                    keystroke.key
                );
                if this.preview_key(&chord, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .flex_1()
            .min_h_0()
            .bg(theme.background)
            .child(chrome)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(measure)
                    .child(body)
                    .children(zoom_pill)
                    .children(find),
            )
    }
}

/// `handleSubmitUrl`'s toast for an address the browser cannot open.
fn invalid_address(stores: &Stores, cx: &mut App) {
    stores.show_toast(
        crate::model::toast::Toast::error(t("Could not open this address")).description(t("Enter an http or https URL.")),
        cx,
    );
}

fn message(text: &str, cx: &App) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p_8()
        .child(
            div()
                .max_w(px(384.))
                .text_center()
                .tw_sm()
                .text_color(cx.theme().muted_foreground)
                .child(text.to_owned()),
        )
        .into_any_element()
}
