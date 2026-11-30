//! The right panel's per-thread tabs (`apps/web/src/rightPanelStore.ts`) and its width rules
//! (`hooks/usePreviewPanelInlineSize.ts`). A surface is data here; `ui::right_panel::surfaces`
//! gives each kind its body.

use serde::{Deserialize, Serialize};

/// `PREVIEW_PANEL_MIN_WIDTH`, `PREVIEW_PANEL_DEFAULT_WIDTH`, `SIBLING_COLUMN_MIN_WIDTH`.
pub const MIN_WIDTH: f32 = 360.;
pub const DEFAULT_WIDTH: f32 = 540.;
const SIBLING_MIN_WIDTH: f32 = 360.;
const MAX_WIDTH_FRACTION: f32 = 0.7;
/// `RIGHT_PANEL_INLINE_LAYOUT_MEDIA_QUERY`: at or below this window width the panel is a sheet.
pub const SHEET_BREAKPOINT: f32 = 980.;

/// `getPreviewPanelMaxWidth`: 70% of the window, leaving the chat column 360px of its row.
pub fn max_width(viewport: f32, row: f32) -> f32 {
    let fraction = (viewport * MAX_WIDTH_FRACTION).floor();
    let row_cap = row.floor() - SIBLING_MIN_WIDTH;
    MIN_WIDTH.max(fraction.min(row_cap))
}

/// The panel's width for a remembered width, inside the bounds of the window and row.
pub fn clamp_width(width: Option<f32>, viewport: f32, row: f32) -> f32 {
    let width = width.filter(|w| w.is_finite()).unwrap_or(DEFAULT_WIDTH);
    width.clamp(MIN_WIDTH, max_width(viewport, row))
}

/// The sheet's width: `w-[min(42vw,28rem)] min-w-80 max-w-[28rem]`, and
/// `max-[760px]:w-[min(88vw,24rem)] max-[760px]:min-w-0`.
pub fn sheet_width(viewport: f32) -> f32 {
    if viewport <= 760. {
        (viewport * 0.88).min(384.)
    } else {
        (viewport * 0.42).clamp(320., 448.)
    }
}

/// The rows of the "Open a surface" picker and the "Add panel surface" menu, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Launcher {
    Browser,
    Terminal,
    Files,
    Diff,
    PullRequest,
    LinkedItems,
    Device,
    SideChat,
}

impl Launcher {
    pub const ALL: [Launcher; 8] = [
        Launcher::Browser,
        Launcher::Terminal,
        Launcher::Files,
        Launcher::Diff,
        Launcher::PullRequest,
        Launcher::LinkedItems,
        Launcher::Device,
        Launcher::SideChat,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Launcher::Browser => "Browser",
            Launcher::Terminal => "Terminal",
            Launcher::Files => "Files",
            Launcher::Diff => "Diff",
            Launcher::PullRequest => "Pull request",
            Launcher::LinkedItems => "Linked items",
            Launcher::Device => "Device",
            Launcher::SideChat => "Side chat",
        }
    }

    /// The single key that opens it while the picker or the menu shows.
    pub fn key(self) -> &'static str {
        match self {
            Launcher::Browser => "B",
            Launcher::Terminal => "T",
            Launcher::Files => "F",
            Launcher::Diff => "D",
            Launcher::PullRequest => "P",
            Launcher::LinkedItems => "L",
            Launcher::Device => "M",
            Launcher::SideChat => "S",
        }
    }

    /// `SURFACE_UNAVAILABLE_HINTS`, the picker's tooltip on a disabled row.
    pub fn unavailable_hint(self) -> &'static str {
        match self {
            Launcher::Browser => "Only available in the desktop app.",
            Launcher::Terminal | Launcher::Files => "Available when a project is open.",
            Launcher::Diff => "Available for Git repositories.",
            Launcher::PullRequest => "No pull request on this branch yet.",
            Launcher::LinkedItems => "No linked items available.",
            Launcher::Device => "Available from a thread.",
            Launcher::SideChat => "Available after the first message.",
        }
    }

    /// `SURFACE_DISABLED_REASONS`, the menu's tooltip on a disabled row.
    pub fn disabled_reason(self) -> &'static str {
        match self {
            Launcher::Browser => "Browser previews are only available in the T3 Code desktop app.",
            Launcher::Terminal => "Terminal surfaces are only available from a project thread.",
            Launcher::Files => "Files are only available when a project is open.",
            Launcher::Diff => "Diff is only available for server threads in Git repositories.",
            Launcher::PullRequest => "This thread's branch has no pull request yet.",
            Launcher::LinkedItems => "This thread has no linked items.",
            Launcher::Device => "Devices are only available from a thread.",
            Launcher::SideChat => "Side chats start after the first message.",
        }
    }

    /// `surfaceShortcutActionForKey`: the launcher a plain key press names.
    pub fn for_key(key: &str) -> Option<Launcher> {
        Launcher::ALL
            .into_iter()
            .find(|launcher| launcher.key().eq_ignore_ascii_case(key))
    }
}

/// The device a device tab shows (`DeviceTabTarget`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceTarget {
    pub host_id: String,
    pub device_id: String,
    pub platform: String,
    pub name: String,
}

/// `encodeURIComponent` for the parts of a device tab's id.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

/// One tab. Its id is what the web's `RightPanelSurface.id` is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Surface {
    /// A preview session's tab, `browser:<tab>`; `browser:new` until a session opens.
    #[serde(rename_all = "camelCase")]
    Browser {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<String>,
    },
    /// `terminal:<first terminal>`: the terminals split inside the one tab.
    #[serde(rename_all = "camelCase")]
    Terminal {
        resource_id: String,
        terminal_ids: Vec<String>,
        active_terminal_id: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        vertical: bool,
    },
    Files,
    /// `file:<path>`; a link to a line asks the viewer to reveal it (`revealLine`), each request
    /// counted so the same line can be asked for again.
    #[serde(rename_all = "camelCase")]
    File {
        relative_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reveal_line: Option<u32>,
        #[serde(default, skip_serializing_if = "is_zero")]
        reveal_request: u32,
    },
    Diff,
    /// `pull-request:<project>:<host>:<repository>:<number>`: one pull request's detail. The
    /// reference lives in the id so several stay open as peer tabs; tabs saved before the detail
    /// was ported carry none and show the thread's own pull request.
    #[serde(rename_all = "camelCase")]
    PullRequest {
        #[serde(default)]
        project_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
        #[serde(default)]
        repository: String,
        #[serde(default)]
        number: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail_tab: Option<String>,
    },
    LinkedItems,
    /// `issue:<project>:<tracker>:<host>:<scope>:<key>`: one issue's detail.
    #[serde(rename_all = "camelCase")]
    Issue {
        project_id: String,
        tracker: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
        scope: String,
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    /// The device list, or one device once it opens (`device:<host>:<device>`).
    Device {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<DeviceTarget>,
    },
    /// `thread:<id>`: a side chat of the panel's thread. Placeholder tabs saved before side
    /// chats were ported carry no thread.
    #[serde(alias = "side-chat", rename_all = "camelCase")]
    Thread {
        #[serde(default)]
        thread_id: String,
    },
}

impl Surface {
    pub fn id(&self) -> String {
        match self {
            Surface::Browser { tab_id: None } => "browser:new".into(),
            Surface::Browser {
                tab_id: Some(tab_id),
            } => format!("browser:{tab_id}"),
            Surface::Terminal { resource_id, .. } => format!("terminal:{resource_id}"),
            Surface::Files => "files".into(),
            Surface::File { relative_path, .. } => format!("file:{relative_path}"),
            Surface::Diff => "diff".into(),
            Surface::PullRequest { number: 0, .. } => "pull-request".into(),
            Surface::PullRequest {
                project_id,
                host,
                repository,
                number,
                ..
            } => format!(
                "pull-request:{}:{}{}:{number}",
                encode(project_id),
                host.as_deref()
                    .map(|h| format!("{}:", encode(&h.to_lowercase())))
                    .unwrap_or_default(),
                encode(repository)
            ),
            Surface::LinkedItems => "pull-requests".into(),
            Surface::Issue {
                project_id,
                tracker,
                host,
                scope,
                key,
                ..
            } => format!(
                "issue:{}:{tracker}:{}{}:{}",
                encode(project_id),
                host.as_deref()
                    .map(|h| format!("{}:", encode(&h.to_lowercase())))
                    .unwrap_or_default(),
                encode(&scope.to_lowercase()),
                encode(key)
            ),
            Surface::Device { target: None } => "device".into(),
            Surface::Device {
                target: Some(target),
            } => format!("device:{}:{}", encode(&target.host_id), encode(&target.device_id)),
            Surface::Thread { thread_id } => format!("thread:{thread_id}"),
        }
    }

    pub fn terminal(terminal_id: &str) -> Self {
        Surface::Terminal {
            resource_id: terminal_id.to_owned(),
            terminal_ids: vec![terminal_id.to_owned()],
            active_terminal_id: terminal_id.to_owned(),
            vertical: false,
        }
    }

    /// A singleton a launcher opens; terminals get their own id instead.
    fn singleton(launcher: Launcher) -> Option<Self> {
        Some(match launcher {
            Launcher::Browser => Surface::Browser { tab_id: None },
            Launcher::Terminal => return None,
            Launcher::Files => Surface::Files,
            Launcher::Diff => Surface::Diff,
            Launcher::PullRequest => return None,
            Launcher::LinkedItems => Surface::LinkedItems,
            Launcher::Device => Surface::Device { target: None },
            Launcher::SideChat => return None,
        })
    }

    /// `surfaceTitle`, with terminal labels from the metadata feed. A browser tab's page title
    /// comes from its session, which the caller asks instead.
    pub fn title(&self, terminal_label: impl Fn(&str) -> String) -> String {
        match self {
            Surface::Browser { .. } => "Browser".into(),
            Surface::Terminal {
                active_terminal_id, ..
            } => terminal_label(active_terminal_id),
            Surface::Files => "Files".into(),
            Surface::File { relative_path, .. } => relative_path
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(relative_path)
                .to_owned(),
            Surface::Diff => "Diff".into(),
            Surface::PullRequest { number: 0, .. } => "Pull request".into(),
            Surface::PullRequest { number, .. } => format!("#{number}"),
            Surface::LinkedItems => "Linked items".into(),
            Surface::Issue { key, .. } => {
                if !key.is_empty() && key.chars().all(|c| c.is_ascii_digit()) {
                    format!("#{key}")
                } else {
                    key.clone()
                }
            }
            Surface::Device { target } => target
                .as_ref()
                .map_or_else(|| "Device".into(), |target| target.name.clone()),
            Surface::Thread { .. } => "Side chat".into(),
        }
    }
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

/// `ThreadRightPanelState`, plus the width the web keeps under `t3code:preview-panel-width:<thread>`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PanelState {
    pub is_open: bool,
    pub active_surface_id: Option<String>,
    pub surfaces: Vec<Surface>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub maximized: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<f32>,
}

impl PanelState {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn active(&self) -> Option<&Surface> {
        let id = self.active_surface_id.as_deref()?;
        self.surfaces.iter().find(|surface| surface.id() == id)
    }

    fn index(&self, id: &str) -> Option<usize> {
        self.surfaces.iter().position(|surface| surface.id() == id)
    }

    /// `upsertSurface`: opens the panel on the surface, adding it if it is new.
    pub fn upsert(&mut self, surface: Surface) {
        let id = surface.id();
        if self.index(&id).is_none() {
            self.surfaces.push(surface);
        }
        self.is_open = true;
        self.active_surface_id = Some(id);
    }

    /// `open(kind)`: a launcher's singleton surface.
    pub fn open(&mut self, launcher: Launcher) {
        if let Some(surface) = Surface::singleton(launcher) {
            self.upsert(surface);
        }
    }

    /// `toggle(kind)`: closes the panel when it already shows that surface.
    pub fn toggle(&mut self, launcher: Launcher) {
        let showing = self
            .active()
            .and_then(|s| Surface::singleton(launcher).map(|t| *s == t));
        if self.is_open && showing == Some(true) {
            self.is_open = false;
        } else {
            self.open(launcher);
        }
    }

    /// `openFile`: a file tab replaces the standalone explorer, which the viewer carries.
    pub fn open_file(&mut self, relative_path: &str) {
        self.open_file_at(relative_path, None);
    }

    /// `openFile(…, revealLine)`: the tab, asked to bring `line` into view when there is one.
    pub fn open_file_at(&mut self, relative_path: &str, line: Option<u32>) {
        if relative_path == "." {
            self.open(Launcher::Files);
            return;
        }
        let path = relative_path.trim_end_matches('/');
        let path = if path.is_empty() { relative_path } else { path };
        let id = format!("file:{path}");
        self.surfaces.retain(|s| *s != Surface::Files);
        match self.surfaces.iter_mut().find(|s| s.id() == id) {
            Some(Surface::File {
                reveal_line,
                reveal_request,
                ..
            }) => {
                if line.is_some() {
                    *reveal_line = line;
                    *reveal_request += 1;
                }
            }
            Some(_) => {}
            None => self.surfaces.push(Surface::File {
                relative_path: path.to_owned(),
                reveal_line: line,
                reveal_request: u32::from(line.is_some()),
            }),
        }
        self.is_open = true;
        self.active_surface_id = Some(id);
    }

    /// `moveSurfaces`: the dragged tabs land before the target, or after it when they came from
    /// its left.
    pub fn move_surfaces(&mut self, ids: &[String], target: &str) {
        if ids.iter().any(|id| id == target) {
            return;
        }
        let first = self.surfaces.iter().position(|s| ids.contains(&s.id()));
        let target_index = self.index(target);
        let (Some(first), Some(target_index)) = (first, target_index) else {
            return;
        };
        let (moving, mut rest): (Vec<Surface>, Vec<Surface>) = std::mem::take(&mut self.surfaces)
            .into_iter()
            .partition(|s| ids.contains(&s.id()));
        let insert = rest
            .iter()
            .position(|s| s.id() == target)
            .map_or(rest.len(), |i| i + usize::from(first < target_index));
        rest.splice(insert..insert, moving);
        self.surfaces = rest;
    }

    /// `openBrowser`: a session's tab, which takes the place of the `browser:new` placeholder.
    pub fn open_browser(&mut self, tab_id: &str) {
        let placeholder = Surface::Browser { tab_id: None };
        self.surfaces.retain(|s| *s != placeholder);
        self.upsert(Surface::Browser {
            tab_id: Some(tab_id.to_owned()),
        });
    }

    /// `openDevice`: the device's tab, which takes the place of the device list.
    pub fn open_device(&mut self, target: DeviceTarget) {
        let surface = Surface::Device {
            target: Some(target),
        };
        let id = surface.id();
        let list = Surface::Device { target: None };
        if self.index(&id).is_some() {
            self.surfaces.retain(|s| *s != list);
        } else if let Some(slot) = self.surfaces.iter_mut().find(|s| **s == list) {
            *slot = surface.clone();
        }
        self.upsert(surface);
    }

    /// `openPullRequest`: the pull request's tab, a later link replacing its remembered URL.
    pub fn open_pull_request(
        &mut self,
        reference: &crate::model::change_request::Reference,
        url: Option<&str>,
    ) {
        let surface = Surface::PullRequest {
            project_id: reference.project_id.clone(),
            host: reference.host.as_ref().map(|h| h.to_lowercase()),
            repository: reference.repository.clone(),
            number: reference.number,
            url: url.map(str::to_owned),
            detail_tab: None,
        };
        let id = surface.id();
        match self.surfaces.iter_mut().find(|s| s.id() == id) {
            Some(Surface::PullRequest { url: kept, .. }) if url.is_some() => {
                *kept = url.map(str::to_owned);
            }
            Some(_) => {}
            None => self.surfaces.push(surface),
        }
        self.is_open = true;
        self.active_surface_id = Some(id);
    }

    /// `openIssue`.
    pub fn open_issue(&mut self, reference: &crate::model::issue_detail::Reference, url: Option<&str>) {
        self.upsert(Surface::Issue {
            project_id: reference.project_id.clone(),
            tracker: reference.tracker.clone(),
            host: reference.host.as_ref().map(|h| h.to_lowercase()),
            scope: reference.scope.clone(),
            key: reference.key.clone(),
            url: url.map(str::to_owned),
        });
    }

    /// `setPullRequestDetailTab`: the tab a pull request's panel comes back to.
    pub fn set_detail_tab(&mut self, surface_id: &str, tab: &str) {
        if let Some(Surface::PullRequest { detail_tab, .. }) =
            self.surfaces.iter_mut().find(|s| s.id() == surface_id)
        {
            *detail_tab = (tab != "summary").then(|| tab.to_owned());
        }
    }

    /// `openThread`: a side chat of the panel's thread as a tab.
    pub fn open_thread(&mut self, thread_id: &str) {
        self.upsert(Surface::Thread {
            thread_id: thread_id.to_owned(),
        });
    }

    pub fn open_terminal(&mut self, terminal_id: &str) {
        self.upsert(Surface::terminal(terminal_id));
    }

    /// The terminal tab's ids after a split or a close inside it; the tab goes once none remain.
    pub fn set_terminals(
        &mut self,
        surface_id: &str,
        terminal_ids: Vec<String>,
        active: String,
        vertical: bool,
    ) {
        if terminal_ids.is_empty() {
            self.close(&[surface_id.to_owned()]);
            return;
        }
        if let Some(Surface::Terminal {
            terminal_ids: ids,
            active_terminal_id,
            vertical: split,
            ..
        }) = self.surfaces.iter_mut().find(|s| s.id() == surface_id)
        {
            *ids = terminal_ids;
            *active_terminal_id = active;
            *split = vertical;
        }
    }

    /// Every terminal the panel's tabs hold, which the drawer leaves to them.
    pub fn terminal_ids(&self) -> impl Iterator<Item = &String> {
        self.surfaces.iter().flat_map(|surface| match surface {
            Surface::Terminal { terminal_ids, .. } => terminal_ids.as_slice(),
            _ => &[],
        })
    }

    /// `activated`: only a surface the panel has.
    pub fn activate(&mut self, id: &str) {
        if self.index(id).is_some() {
            self.is_open = true;
            self.active_surface_id = Some(id.to_owned());
        }
    }

    /// `closeSurfaces`: the active tab hands off to the tab that takes its place (the last one
    /// when it was last), and the panel closes with its last tab.
    pub fn close(&mut self, ids: &[String]) {
        let remaining: Vec<Surface> = self
            .surfaces
            .iter()
            .filter(|s| !ids.contains(&s.id()))
            .cloned()
            .collect();
        if remaining.len() == self.surfaces.len() {
            return;
        }
        if let Some(active) = self.active_surface_id.clone()
            && ids.contains(&active)
        {
            let index = self.index(&active).unwrap_or(0);
            let before = self.surfaces[..index]
                .iter()
                .filter(|s| !ids.contains(&s.id()))
                .count();
            self.active_surface_id = remaining
                .get(before.min(remaining.len().saturating_sub(1)))
                .map(Surface::id);
        }
        self.is_open = self.is_open && !remaining.is_empty();
        self.surfaces = remaining;
    }
}

/// One closed tab (`ClosedViewEntry`): its panel's key and surface, and for a browser tab the
/// page it showed and its profile (`PreviewSessionSnapshot`), which a new session reopens.
#[derive(Clone, Debug, PartialEq)]
pub struct ClosedTab {
    pub key: String,
    pub surface: Surface,
    pub url: Option<String>,
    pub profile: Option<String>,
}

/// `useClosedViewStore`: the tabs closed most recently, newest first. Terminal tabs are not
/// kept: their sessions end with the tab.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClosedTabs {
    entries: Vec<ClosedTab>,
}

/// The entries the web keeps.
const CLOSED_TABS_LIMIT: usize = 20;

impl ClosedTabs {
    /// `remember`: newest first, replacing an older entry for the same tab.
    pub fn remember(&mut self, tab: ClosedTab) {
        if matches!(tab.surface, Surface::Terminal { .. }) {
            return;
        }
        let id = tab.surface.id();
        self.entries
            .retain(|entry| !(entry.key == tab.key && entry.surface.id() == id));
        self.entries.insert(0, tab);
        self.entries.truncate(CLOSED_TABS_LIMIT);
    }

    /// `planNextReopen`: the newest tab whose owner still exists and whose panel does not show
    /// it already. Entries passed over on the way are dropped, as the web drops them.
    pub fn take_next(
        &mut self,
        owner_exists: impl Fn(&str) -> bool,
        panel: impl Fn(&str) -> Option<PanelState>,
    ) -> Option<ClosedTab> {
        while !self.entries.is_empty() {
            let tab = self.entries.remove(0);
            if !owner_exists(&tab.key) {
                continue;
            }
            let open = panel(&tab.key).is_some_and(|panel| {
                panel.is_open && panel.surfaces.iter().any(|s| s.id() == tab.surface.id())
            });
            if !open {
                return Some(tab);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(state: &PanelState) -> Vec<String> {
        state.surfaces.iter().map(Surface::id).collect()
    }

    #[test]
    fn width_follows_the_web_bounds() {
        // 1100px window with the 256px sidebar: the chat column keeps 360px.
        assert_eq!(clamp_width(None, 1100., 844.), 484.);
        assert_eq!(clamp_width(Some(400.), 1100., 844.), 400.);
        assert_eq!(clamp_width(Some(100.), 1100., 844.), MIN_WIDTH);
        // Never below the minimum, even when the row is too narrow for both.
        assert_eq!(max_width(600., 500.), MIN_WIDTH);
        assert_eq!(clamp_width(None, 1600., 1600.), 540.);
        assert_eq!(sheet_width(900.), 378.);
        assert_eq!(sheet_width(700.), 384.);
    }

    #[test]
    fn launcher_keys_match_case_insensitively() {
        assert_eq!(Launcher::for_key("m"), Some(Launcher::Device));
        assert_eq!(Launcher::for_key("S"), Some(Launcher::SideChat));
        assert_eq!(Launcher::for_key("x"), None);
    }

    #[test]
    fn closing_hands_off_to_the_next_tab_and_the_last_tab_closes_the_panel() {
        let mut state = PanelState::default();
        state.open(Launcher::Files);
        state.open(Launcher::Diff);
        state.open_terminal("term-2");
        assert_eq!(ids(&state), ["files", "diff", "terminal:term-2"]);
        state.activate("diff");
        state.close(&["diff".into()]);
        assert_eq!(state.active_surface_id.as_deref(), Some("terminal:term-2"));
        state.close(&["terminal:term-2".into()]);
        assert_eq!(state.active_surface_id.as_deref(), Some("files"));
        state.open_terminal("term-2");
        state.close(&["files".into()]);
        assert_eq!(state.active_surface_id.as_deref(), Some("terminal:term-2"));
        assert!(state.is_open);
        state.close(&["terminal:term-2".into()]);
        assert!(!state.is_open);
        assert_eq!(state.active_surface_id, None);
    }

    #[test]
    fn a_file_tab_replaces_the_explorer() {
        let mut state = PanelState::default();
        state.open(Launcher::Browser);
        state.open(Launcher::Files);
        state.open_file("src/math.ts/");
        assert_eq!(ids(&state), ["browser:new", "file:src/math.ts"]);
        assert_eq!(state.active().unwrap().title(|_| String::new()), "math.ts");
        state.open_browser("tab_1");
        assert_eq!(ids(&state), ["file:src/math.ts", "browser:tab_1"]);
    }

    #[test]
    fn toggle_closes_only_the_surface_it_shows() {
        let mut state = PanelState::default();
        state.toggle(Launcher::Diff);
        assert!(state.is_open);
        state.toggle(Launcher::Diff);
        assert!(!state.is_open);
        state.toggle(Launcher::Files);
        assert!(state.is_open);
        assert_eq!(ids(&state), ["diff", "files"]);
    }

    #[test]
    fn terminal_tabs_split_and_go_when_empty() {
        let mut state = PanelState::default();
        state.open_terminal("term-2");
        state.set_terminals(
            "terminal:term-2",
            vec!["term-2".into(), "term-3".into()],
            "term-3".into(),
            true,
        );
        assert_eq!(state.terminal_ids().count(), 2);
        assert_eq!(
            state.active().unwrap().title(|id| id.to_uppercase()),
            "TERM-3"
        );
        state.set_terminals("terminal:term-2", Vec::new(), String::new(), false);
        assert!(state.surfaces.is_empty());
        assert!(!state.is_open);
    }

    #[test]
    fn a_device_tab_takes_the_list_tab_place() {
        let mut state = PanelState::default();
        state.open(Launcher::Device);
        state.open(Launcher::Files);
        let target = DeviceTarget {
            host_id: "local".into(),
            device_id: "A/B".into(),
            platform: "ios".into(),
            name: "iPhone 16".into(),
        };
        state.open_device(target.clone());
        assert_eq!(ids(&state), ["device:local:A%2FB", "files"]);
        assert_eq!(state.active().unwrap().title(|_| String::new()), "iPhone 16");
        state.open(Launcher::Device);
        state.open_device(target);
        assert_eq!(ids(&state), ["device:local:A%2FB", "files"]);
    }

    #[test]
    fn older_prefs_still_load() {
        let state: PanelState = serde_json::from_str(
            r#"{"isOpen":true,"activeSurfaceId":"device","surfaces":[{"kind":"browser"},{"kind":"device"}]}"#,
        )
        .unwrap();
        assert_eq!(ids(&state), ["browser:new", "device"]);
    }

    #[test]
    fn side_chats_are_thread_tabs() {
        let mut state = PanelState::default();
        state.open(Launcher::SideChat);
        assert!(state.surfaces.is_empty(), "the launcher starts a side chat instead");
        state.open_thread("t2");
        assert_eq!(ids(&state), ["thread:t2"]);
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(json["surfaces"][0], serde_json::json!({"kind": "thread", "threadId": "t2"}));
        let old: PanelState =
            serde_json::from_str(r#"{"isOpen":true,"surfaces":[{"kind":"side-chat"}]}"#).unwrap();
        assert_eq!(old.surfaces, [Surface::Thread { thread_id: String::new() }]);
    }

    #[test]
    fn dragged_tabs_land_beside_their_target() {
        let mut state = PanelState::default();
        state.open(Launcher::Files);
        state.open(Launcher::Diff);
        state.open_terminal("term-2");
        state.open(Launcher::LinkedItems);
        state.move_surfaces(&["files".into()], "terminal:term-2");
        assert_eq!(ids(&state), ["diff", "terminal:term-2", "files", "pull-requests"]);
        state.move_surfaces(&["pull-requests".into()], "diff");
        assert_eq!(ids(&state), ["pull-requests", "diff", "terminal:term-2", "files"]);
        state.move_surfaces(&["diff".into()], "diff");
        assert_eq!(ids(&state), ["pull-requests", "diff", "terminal:term-2", "files"]);
    }

    #[test]
    fn file_links_ask_the_tab_to_reveal_their_line() {
        let mut state = PanelState::default();
        state.open_file_at("src/a.ts", Some(12));
        state.open_file_at("src/a.ts", Some(12));
        assert_eq!(
            state.surfaces,
            [Surface::File {
                relative_path: "src/a.ts".into(),
                reveal_line: Some(12),
                reveal_request: 2,
            }]
        );
        // A plain open keeps the last request.
        state.open_file("src/a.ts");
        assert!(matches!(state.surfaces[0], Surface::File { reveal_request: 2, .. }));
        let old: PanelState = serde_json::from_str(
            r#"{"isOpen":true,"surfaces":[{"kind":"file","relativePath":"a.ts"}]}"#,
        )
        .unwrap();
        assert_eq!(old.surfaces[0].id(), "file:a.ts");
    }

    #[test]
    fn reopening_skips_tabs_that_are_open_or_whose_thread_is_gone() {
        let tab = |key: &str, surface: Surface| ClosedTab {
            key: key.into(),
            surface,
            url: None,
            profile: None,
        };
        let mut closed = ClosedTabs::default();
        closed.remember(tab("t1", Surface::Diff));
        closed.remember(tab("gone", Surface::Files));
        closed.remember(tab("t1", Surface::terminal("term-1")));
        closed.remember(tab("t1", Surface::LinkedItems));
        closed.remember(tab("t1", Surface::Diff));
        let mut showing = PanelState::default();
        showing.open(Launcher::LinkedItems);
        let next = closed.take_next(
            |key| key != "gone",
            |_| Some(showing.clone()),
        );
        assert_eq!(next, Some(tab("t1", Surface::Diff)));
        // Linked items were open, and the gone thread's tab is dropped on the way.
        assert_eq!(closed.take_next(|key| key != "gone", |_| Some(showing.clone())), None);
        assert_eq!(closed, ClosedTabs::default());
    }

    #[test]
    fn state_round_trips_through_prefs_json() {
        let mut state = PanelState::default();
        state.open_terminal("term-2");
        state.open_file("README.md");
        state.open_browser("tab_2");
        state.width = Some(420.);
        let json = serde_json::to_string(&state).unwrap();
        let back: PanelState = serde_json::from_str(&json).unwrap();
        assert_eq!(back, state);
    }
}
