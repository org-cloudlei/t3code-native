//! What each tab shows (`chat/RightPanelSurfaceContent.tsx`). A new kind of surface is a variant
//! of `model::right_panel::Surface` (its id and title), an icon in `right_panel::surface_icon`,
//! and an arm in `Surfaces::body`; the host's tabs, picker and menu need nothing else.

use super::browser::{self, BrowserView};
use super::device::DeviceView;
use super::files::FilesView;
use super::linked_items::LinkedItemsView;
use super::side_chat::SideChatView;
use crate::model::right_panel::{Launcher, PanelState, Surface};
use crate::state::{Route, Stores};
use crate::ui::diff::DiffView;
use crate::ui::issue_detail::IssueDetailView;
use crate::ui::pull_request::{self, PullRequestDetailView};
use crate::ui::terminal::TerminalView;
use crate::ui::widgets::Typography;
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::*;
use std::collections::{BTreeMap, HashMap};

/// What a body needs from the route.
pub struct SurfaceContext {
    pub panel_key: String,
    pub thread_id: Option<String>,
    pub cwd: Option<String>,
    pub project_id: String,
    pub project_name: String,
    /// `getConfiguredPreviewUrls`: the project scripts' preview URLs.
    pub preview_urls: Vec<String>,
}

impl SurfaceContext {
    pub fn resolve(stores: &Stores, cx: &App) -> Self {
        let route = stores.nav.read(cx).view().clone();
        let shell = &stores.shell.read(cx).shell;
        let (thread, project) = match &route {
            Route::Thread(id) => {
                let thread = shell.thread(id);
                (thread, thread.and_then(|t| shell.project(&t.project_id)))
            }
            Route::Draft { project_id } => (
                None,
                project_id
                    .as_deref()
                    .and_then(|id| shell.project(id))
                    .or_else(|| shell.default_project()),
            ),
            Route::Settings | Route::Page(_) => (None, None),
        };
        // `activeWorkspaceRoot`: the thread's worktree when it has one.
        let cwd = thread
            .and_then(|t| t.worktree_path.clone())
            .or_else(|| project.map(|p| p.workspace_root.clone()))
            .filter(|cwd| !cwd.is_empty());
        let preview_urls = project
            .into_iter()
            .flat_map(|p| &p.scripts)
            .filter_map(|script| script.get("previewUrl")?.as_str().map(str::to_owned))
            .collect();
        Self {
            panel_key: route.panel_key(),
            thread_id: thread.map(|t| t.id.clone()),
            cwd,
            project_id: project.map(|p| p.id.clone()).unwrap_or_default(),
            project_name: project.map(|p| p.title.clone()).unwrap_or_default(),
            preview_urls,
        }
    }
}

/// The views behind open tabs, made on first show and dropped when their tab closes.
#[derive(Default)]
pub struct Surfaces {
    diff: Option<Entity<DiffView>>,
    files: HashMap<String, Entity<FilesView>>,
    terminals: HashMap<(String, String), Entity<TerminalView>>,
    side_chats: HashMap<(String, String), Entity<SideChatView>>,
    linked_items: HashMap<String, Entity<LinkedItemsView>>,
    browsers: HashMap<(String, String), Entity<BrowserView>>,
    devices: HashMap<(String, String), Entity<DeviceView>>,
    pull_requests: HashMap<(String, String), Entity<PullRequestDetailView>>,
    issues: HashMap<(String, String), Entity<IssueDetailView>>,
    /// The terminal metadata revision the tab titles last showed.
    pub terminal_revision: Option<u64>,
}

impl Surfaces {
    pub fn body<T: 'static>(
        &mut self,
        context: &SurfaceContext,
        surface: &Surface,
        window: &mut Window,
        cx: &mut Context<T>,
    ) -> AnyElement {
        let full = || StyleRefinement::default().size_full();
        match surface {
            Surface::Diff => self
                .diff
                .get_or_insert_with(|| cx.new(|cx| DiffView::new(window, cx)))
                .clone()
                .cached(full())
                .into_any_element(),
            Surface::Files | Surface::File { .. } => {
                let Some(cwd) = context.cwd.clone() else {
                    return div().into_any_element();
                };
                let name = context.project_name.clone();
                self.files
                    .entry(cwd.clone())
                    .or_insert_with(|| {
                        let view = cx.new(|cx| FilesView::new(cwd, name, window, cx));
                        // The tab strip draws each file's unsaved-edit dot.
                        cx.subscribe(&view, |_, _, _: &super::files::PendingChanged, cx| {
                            cx.notify()
                        })
                        .detach();
                        view
                    })
                    .clone()
                    .cached(full())
                    .into_any_element()
            }
            Surface::Terminal { .. } => {
                let Some(thread_id) = context.thread_id.clone() else {
                    return div().into_any_element();
                };
                let id = surface.id();
                self.terminals
                    .entry((thread_id.clone(), id.clone()))
                    .or_insert_with(|| {
                        cx.new(|cx| TerminalView::new_panel(thread_id, id, window, cx))
                    })
                    .clone()
                    .cached(full())
                    .into_any_element()
            }
            Surface::Browser { tab_id } => {
                let key = tab_id
                    .clone()
                    .zip(context.thread_id.clone())
                    .map(|(tab, thread)| (thread, tab));
                let project = browser::Project {
                    id: context.project_id.clone(),
                    configured_urls: context.preview_urls.clone(),
                };
                self.browsers
                    .entry((context.panel_key.clone(), surface.id()))
                    .or_insert_with(|| cx.new(|cx| BrowserView::new(key, project, window, cx)))
                    .clone()
                    .into_any_element()
            }
            Surface::PullRequest {
                project_id,
                host,
                repository,
                number,
                detail_tab,
                ..
            } => {
                // A tab saved before the detail was ported names no pull request; it shows the
                // thread's own.
                let reference = if *number == 0 {
                    let shell = &Stores::get(cx).shell.read(cx).shell;
                    let target = context
                        .thread_id
                        .as_deref()
                        .and_then(|id| shell.thread(id))
                        .and_then(crate::model::change_request::thread_target);
                    match target {
                        Some(target) => target.reference,
                        None => return placeholder(Launcher::PullRequest, cx),
                    }
                } else {
                    crate::model::change_request::Reference {
                        project_id: project_id.clone(),
                        host: host.clone(),
                        repository: repository.clone(),
                        number: *number,
                    }
                };
                let placement = pull_request::Placement {
                    panel_key: context.panel_key.clone(),
                    surface_id: surface.id(),
                    thread_id: context.thread_id.clone(),
                };
                let tab = pull_request::Tab::parse(detail_tab.as_deref());
                let view = self
                    .pull_requests
                    .entry((context.panel_key.clone(), surface.id()))
                    .or_insert_with(|| {
                        cx.new(|cx| PullRequestDetailView::new(reference, placement, tab, window, cx))
                    })
                    .clone();
                view.update(cx, |view, cx| view.shown(cx));
                view.cached(full()).into_any_element()
            }
            Surface::Issue {
                project_id,
                tracker,
                host,
                scope,
                key,
                ..
            } => {
                let reference = crate::model::issue_detail::Reference {
                    project_id: project_id.clone(),
                    tracker: tracker.clone(),
                    host: host.clone(),
                    scope: scope.clone(),
                    key: key.clone(),
                };
                let (panel_key, thread_id) = (context.panel_key.clone(), context.thread_id.clone());
                self.issues
                    .entry((context.panel_key.clone(), surface.id()))
                    .or_insert_with(|| {
                        cx.new(|cx| IssueDetailView::new(reference, panel_key, thread_id, window, cx))
                    })
                    .clone()
                    .cached(full())
                    .into_any_element()
            }
            Surface::LinkedItems => {
                let Some(thread_id) = context.thread_id.clone() else {
                    return div().into_any_element();
                };
                self.linked_items
                    .entry(thread_id.clone())
                    .or_insert_with(|| cx.new(|cx| LinkedItemsView::new(thread_id, cx)))
                    .clone()
                    .cached(full())
                    .into_any_element()
            }
            Surface::Device { target } => {
                let (thread_id, panel_key, target) = (
                    context.thread_id.clone(),
                    context.panel_key.clone(),
                    target.clone(),
                );
                self.devices
                    .entry((context.panel_key.clone(), surface.id()))
                    .or_insert_with(|| cx.new(|cx| DeviceView::new(thread_id, panel_key, target, cx)))
                    .clone()
                    .into_any_element()
            }
            Surface::Thread { thread_id } => {
                let Some(parent) = context.thread_id.clone() else {
                    return div().into_any_element();
                };
                if thread_id.is_empty() {
                    return super::side_chat::deleted(cx);
                }
                let thread_id = thread_id.clone();
                self.side_chats
                    .entry((parent.clone(), thread_id.clone()))
                    .or_insert_with(|| cx.new(|cx| SideChatView::new(parent, thread_id, window, cx)))
                    .clone()
                    .cached(full())
                    .into_any_element()
            }
        }
    }

    /// The workspace file has edits not written yet (`pendingSurfaceIds`).
    pub fn file_pending(&self, cwd: &str, path: &str, cx: &App) -> bool {
        self.files
            .get(cwd)
            .is_some_and(|view| view.read(cx).is_pending(path))
    }

    /// Drops the views of tabs no panel holds; a terminal tab detaches its sessions first.
    pub fn retain<T: 'static>(
        &mut self,
        panels: &BTreeMap<String, PanelState>,
        cx: &mut Context<T>,
    ) {
        let open = |thread: &str, id: &str| {
            panels
                .get(thread)
                .is_some_and(|panel| panel.surfaces.iter().any(|s| s.id() == id))
        };
        let closed: Vec<(String, String)> = self
            .terminals
            .keys()
            .filter(|(thread, id)| !open(thread, id))
            .cloned()
            .collect();
        for key in closed {
            if let Some(view) = self.terminals.remove(&key) {
                view.update(cx, |view, cx| view.release_sessions(cx));
            }
        }
        self.linked_items
            .retain(|thread, _| open(thread, &Surface::LinkedItems.id()));
        // A side chat's stream ends with its tab.
        let closed: Vec<(String, String)> = self
            .side_chats
            .keys()
            .filter(|(thread, id)| !open(thread, &format!("thread:{id}")))
            .cloned()
            .collect();
        for key in closed {
            if let Some(view) = self.side_chats.remove(&key) {
                view.update(cx, |view, cx| view.release(cx));
            }
        }
        self.browsers.retain(|(thread, id), _| open(thread, id));
        self.pull_requests.retain(|(thread, id), _| open(thread, id));
        self.issues.retain(|(thread, id), _| open(thread, id));
        self.devices.retain(|(thread, id), _| open(thread, id));
        // A tab that went with its thread's panel state keeps no page.
        let tabs: std::collections::HashSet<browser::TabKey> = panels
            .iter()
            .flat_map(|(thread, panel)| {
                panel.surfaces.iter().filter_map(move |surface| match surface {
                    Surface::Browser { tab_id: Some(tab) } => Some((thread.clone(), tab.clone())),
                    _ => None,
                })
            })
            .collect();
        if cx.try_global::<browser::Global_>().is_some() {
            let store = browser::store(cx);
            store.update(cx, |store, _| store.retain(&tabs));
        }
    }
}

/// A tab whose surface the native client does not show yet.
fn placeholder<T: 'static>(launcher: Launcher, cx: &mut Context<T>) -> AnyElement {
    let theme = cx.theme();
    v_flex()
        .flex_1()
        .min_h_0()
        .items_center()
        .justify_center()
        .gap_2()
        .px_6()
        .pb(px(crate::ui::chrome::top_bar()))
        .tw_sm()
        .text_color(theme.muted_foreground)
        .child(
            super::launcher_icon(launcher)
                .size(px(20.))
                .text_color(theme.muted_foreground),
        )
        .child(format!(
            "{} isn’t available in this app yet.",
            launcher.label()
        ))
        .into_any_element()
}
