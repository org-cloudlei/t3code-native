//! The thread details card: `chat/ThreadDetailsCard.tsx` and `chat/ThreadDetailsPanel.tsx`. It
//! floats over the chat canvas while the chat lane still fits beside it
//! (`threadDetailsCardLayout.ts`, `chatCanvasLayout.ts`), otherwise it opens as a popover under
//! the header, and it drops rows when it runs out of height (`resolveThreadDetailsCardDensity`).

pub mod actions;
pub mod automations;
pub mod blocks;
pub mod branch;
pub mod items;
pub mod lineage;
pub mod lineage_workflow;
pub mod linked;
pub mod machine;
pub mod overlay;
pub mod publish;
pub mod repositories;
pub mod scripts;
pub mod servers;
pub mod store;
pub mod strip;
pub mod tasks;
pub mod usage;
pub mod workspace;

use super::chat::{lane_gutter, top_bar};
use super::widgets::{Typography, lucide, tip};
use crate::i18n::{t, t_ctx, t_with};
use crate::model::diff::DiffPreview;
use crate::i18n::t_jsx;
use crate::model::vcs::EnvMode;
use crate::state::{Route, Stores};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, Icon, Selectable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;

/// Creates the shared stores and window layers the card's controls use.
pub fn init(cx: &mut App) {
    store::init(cx);
    workspace::init(cx);
    overlay::init(cx);
    strip::init(cx);
}

/// `--thread-details-panel-width`.
pub const CARD_WIDTH: f32 = 280.;
/// `THREAD_DETAILS_CARD_GAP`: the inline card's inset from the canvas edges.
pub const CARD_GAP: f32 = 12.;
/// `DETAILS_CARD_CLEARANCE`: the room the chat lane keeps from the inline card.
const CLEARANCE: f32 = 32.;
/// The chat lane's `min-w-[40rem]`.
const MIN_CHAT_WIDTH: f32 = 640.;
const ROW: f32 = 32.;
/// The card's `px-2` sections inside its 1px border.
const SECTION_INSET: f32 = 9.;

/// The chat canvas the card sits on: below the header, above the terminal drawer, beside the
/// sidebar and the right panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Canvas {
    pub width: f32,
    pub height: f32,
    /// The lane's inline padding (`ps-3 sm:ps-12`).
    pub padding: f32,
    pub window_height: f32,
    /// `detailsCardTopInset`: the find bar's reserved strip while find is open.
    pub top_inset: f32,
    /// `--chat-content-max-width`, which the Chat width setting picks.
    pub lane: f32,
}

impl Canvas {
    pub fn measure(stores: &Stores, window: &Window, cx: &App) -> Self {
        let layout = stores.layout.read(cx);
        let viewport = window.viewport_size();
        let mut width = f32::from(viewport.width);
        if layout.sidebar_open {
            width -= f32::from(layout.sidebar_width);
        }
        width -= super::right_panel::inline_width(stores, window, cx);
        let mut height = f32::from(viewport.height) - top_bar();
        // The terminal drawer sits below the canvas. The composer's share of its cap is left
        // out; it only matters once the drawer is dragged near the window's height.
        if let Route::Thread(thread_id) = stores.nav.read(cx).view()
            && let Some(drawer) = layout.terminals.get(thread_id).filter(|d| d.open)
        {
            let viewport = f32::from(viewport.height);
            let max = crate::model::terminal::max_drawer_height(viewport, top_bar(), 0.);
            height -= crate::model::terminal::clamp_drawer_height(drawer.height, max);
        }
        Self {
            width: width.max(0.),
            height: height.max(0.),
            padding: f32::from(lane_gutter(window)),
            window_height: f32::from(viewport.height),
            top_inset: super::thread_find::reserved_top(cx),
            lane: super::chat::lane_max(cx),
        }
    }
}

/// Where the inline card sits on the canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// `resolveThreadDetailsCardLayout` without a preview: inline only while a 640px chat lane fits
/// beside the card and the card gets at least 160px.
pub fn inline_placement(canvas: Canvas) -> Option<Placement> {
    let x = canvas.width - CARD_WIDTH - CARD_GAP;
    if x - CLEARANCE - canvas.padding < MIN_CHAT_WIDTH {
        return None;
    }
    let y = CARD_GAP + canvas.top_inset;
    let height = canvas.height - y - CARD_GAP;
    (height >= 160.).then_some(Placement {
        x,
        y,
        width: CARD_WIDTH,
        height,
    })
}

thread_local! {
    /// `measureDetailsCard`: the open card's whole height, by the view it shows on.
    static MEASURED: RefCell<Option<(String, f32)>> = const { RefCell::new(None) };
}

/// `resolveChatCanvasModel`'s `detailsCard`: the span and bottom edge of the open inline card,
/// which the floating player keeps clear of. Where the card sits before any player folds it.
pub fn player_obstacle(stores: &Stores, window: &Window, cx: &App) -> Option<(f32, f32, f32)> {
    let key = stores.nav.read(cx).view().panel_key();
    if !stores.layout.read(cx).details_open(&key, true) {
        return None;
    }
    let card = inline_placement(Canvas::measure(stores, window, cx))?;
    let full = MEASURED.with(|m| m.borrow().as_ref().filter(|(k, _)| *k == key).map(|(_, h)| *h))?;
    (full > 0.).then(|| (card.x, card.x + card.width, card.y + full.min(card.height)))
}

/// `resolveThreadDetailsCardLayout` with the floating player (`x`, `y`, `width`) over the card:
/// the card ends above the player, and gives way to the popover once that leaves under 160px.
pub fn fold(card: Placement, player: Option<(f32, f32, f32)>) -> Option<Placement> {
    let height = match player {
        Some((x, y, width)) if x + width > card.x - CARD_GAP && x < card.x + card.width + CARD_GAP => {
            card.height.min(y - card.y - CARD_GAP)
        }
        _ => card.height,
    };
    (height >= 160.).then_some(Placement { height, ..card })
}

/// Where the inline card sits now: [`inline_placement`] folded beside a floating player that
/// overlaps it, or `None` while the card opens as the popover.
pub fn placement(stores: &Stores, window: &Window, cx: &App) -> Option<Placement> {
    let card = inline_placement(Canvas::measure(stores, window, cx))?;
    let player = super::right_panel::browser::player_layout(stores, window, cx)
        .filter(|layout| layout.overlaps_details_card)
        .and_then(|layout| layout.frame)
        .map(|frame| (frame.x as f32, frame.y as f32, frame.width as f32));
    fold(card, player)
}

/// `resolveChatCanvasLayout`'s `insetEnd` with no preview: the chat lane stays centered on the
/// canvas while it clears the card by 32px, then moves left, then narrows.
pub fn chat_inset_end(canvas: Canvas, card: Option<Placement>) -> f32 {
    let Some(card) = card else { return 0. };
    let padding = canvas.padding;
    let centered = (canvas.width - padding * 2.).clamp(0., canvas.lane);
    let lane_right = card.x - CLEARANCE;
    let width = centered.min(lane_right - padding).max(0.);
    let left = ((canvas.width - width) / 2.)
        .min(lane_right - width)
        .max(padding);
    (canvas.width - left * 2. - width).max(0.)
}

/// `resolveChatCanvasLayout`'s `htmlPreview` with no mini player: an HTML preview allowed wider
/// than the chat lane (`maxHtmlPreviewWidth`) stays centered on it while that fits, and clear of
/// the inline card. Returns its width and its start past the lane's, or `None` while it is no
/// wider than the lane. `inset` and `chat_width` are the lane's end inset and width.
pub fn html_preview_lane(
    canvas: Canvas,
    card: Option<Placement>,
    inset: f32,
    chat_width: f32,
    max: f32,
) -> Option<(f32, f32)> {
    let padding = canvas.padding;
    let chat_left = (canvas.width - inset - chat_width) / 2.;
    let lane_end = card.map_or(canvas.width - padding, |card| card.x - CLEARANCE);
    let width = max.min(lane_end - padding);
    if width <= chat_width {
        return None;
    }
    let left = (chat_left + (chat_width - width) / 2.)
        .min(lane_end - width)
        .max(padding);
    Some((width, left - chat_left))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Density {
    Full,
    /// Drops the run context and the git quick action.
    Compact,
    /// Also drops "Open in".
    Essential,
}

/// `resolveThreadDetailsCardDensity`. The web measures each density once it renders; these rows
/// are a fixed height, so the heights are known up front.
pub fn resolve_density(height: f32, full: f32, compact: f32) -> Density {
    if full <= height {
        Density::Full
    } else if compact <= height {
        Density::Compact
    } else {
        Density::Essential
    }
}

/// What the card has to show, before density drops rows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Facts {
    pub project: bool,
    /// A folder that may have Git: not the No project scratch folder.
    pub offers_git: bool,
    /// Assumed until the status says otherwise, as the web does.
    pub is_repo: bool,
    /// A git action's progress or success shows, which keeps the row at every density.
    pub git_active: bool,
    /// The git row's height past one row, while a second line shows.
    pub git_extra: f32,
    /// `quietUntilWork`: a draft or a thread with no runs hides the git and Changes rows until
    /// there is something to commit, push or review.
    pub quiet: bool,
    /// The Lineage and Side chats sections' height, without a rule above them. Their lists grow
    /// and scroll, so like the web (`fittingHeight`) density does not count them.
    pub relationships: f32,
    /// The pull request and issue rows under Branch (`ThreadDetailsThreadPrRows`).
    pub linked: f32,
    /// A draft, which has no servers, automations or relationships to show.
    pub draft: bool,
    /// The saved choices (`threadDetailsItems`) and block order (`threadDetailsOrder`).
    pub visibility: items::Visibility,
    pub order: items::Order,
    /// The blocks beyond the workspace and version control rows.
    pub blocks: BlockFacts,
}

/// The heights of the blocks past the workspace and version control rows; each is empty while
/// it has nothing to show.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BlockFacts {
    /// Agent tasks at full density, and in a shorter card; `None` without a task list.
    pub tasks: Option<(blocks::Size, blocks::Size)>,
    pub usage: blocks::Size,
    /// `None` without a context window snapshot.
    pub context: Option<blocks::Size>,
    pub machine_load: blocks::Size,
    pub servers: blocks::Size,
    pub automations: blocks::Size,
    pub repositories: blocks::Size,
}

impl BlockFacts {
    #[cfg(test)]
    pub const NONE: Self = Self {
        tasks: None,
        usage: blocks::Size::ZERO,
        context: None,
        machine_load: blocks::Size::ZERO,
        servers: blocks::Size::ZERO,
        automations: blocks::Size::ZERO,
        repositories: blocks::Size::ZERO,
    };
}

/// The rows `ThreadDetailsPanel` renders, and every block in the saved order with what it
/// renders at one density.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rows {
    pub environment: bool,
    pub open_in: bool,
    pub scripts: bool,
    pub branch: bool,
    /// "Initialize Git" in a plain folder, else the quick action (full density only).
    pub git: bool,
    pub changes: bool,
    git_extra: f32,
    pub order: items::Order,
    pub sizes: blocks::Sizes,
    /// Whether an emptied card keeps "Choose what to show".
    refillable: bool,
}

impl Rows {
    pub fn resolve(facts: Facts, density: Density) -> Self {
        use items::{Block, Item};
        let shows = |item| facts.visibility.shows(item);
        let full = density == Density::Full;
        let repo = facts.offers_git && facts.is_repo;
        let quiet = repo && facts.quiet;
        let git_block =
            facts.offers_git && (shows(Item::GitActions) || (shows(Item::Changes) && facts.is_repo));
        let git = git_block
            && shows(Item::GitActions)
            && (!facts.is_repo || ((full || facts.git_active) && !quiet));
        let changes = git_block && shows(Item::Changes) && repo && !quiet;
        let git_extra = if git && facts.is_repo { facts.git_extra } else { 0. };
        let mut rows = Self {
            environment: facts.project && full && shows(Item::Environment),
            open_in: facts.project && density != Density::Essential && shows(Item::OpenIn),
            scripts: facts.project && shows(Item::Scripts),
            branch: repo && shows(Item::Branch),
            git,
            changes,
            git_extra,
            order: facts.order,
            sizes: blocks::Sizes::default(),
            refillable: facts.project,
        };
        let row = |shown: bool| shown.then(|| blocks::Size::rows(1));
        let sizes = &mut rows.sizes;
        sizes.set(Block::Environment, row(rows.environment));
        sizes.set(Block::OpenIn, row(rows.open_in));
        sizes.set(Block::Scripts, row(rows.scripts));
        // `show.branch || show.pullRequests`: the PR rows keep the block without a branch row.
        let linked = if shows(Item::Branch) { facts.linked } else { 0. };
        let branch = if rows.branch { ROW } else { 0. } + linked;
        sizes.set(Block::Branch, (branch > 0.).then(|| blocks::Size::fixed(branch)));
        let git_rows = if git { ROW + git_extra } else { 0. } + if changes { ROW } else { 0. };
        sizes.set(Block::Git, git_block.then(|| blocks::Size::fixed(git_rows)));
        sizes.set(
            Block::Repositories,
            (facts.offers_git && density != Density::Essential && shows(Item::GitActions))
                .then_some(facts.blocks.repositories),
        );
        let thread = full && !facts.draft;
        sizes.set(
            Block::Servers,
            (thread && shows(Item::Servers)).then_some(facts.blocks.servers),
        );
        sizes.set(
            Block::Automations,
            (thread && shows(Item::Automations)).then_some(facts.blocks.automations),
        );
        sizes.set(
            Block::Relationships,
            (thread && (shows(Item::Lineage) || shows(Item::SideChats)))
                .then(|| blocks::Size::list(facts.relationships)),
        );
        sizes.set(
            Block::Tasks,
            facts
                .blocks
                .tasks
                .filter(|_| shows(Item::Tasks))
                .map(|(at_full, shorter)| if full { at_full } else { shorter }),
        );
        sizes.set(Block::Usage, shows(Item::Usage).then_some(facts.blocks.usage));
        sizes.set(
            Block::Context,
            facts.blocks.context.filter(|_| shows(Item::Context)),
        );
        sizes.set(
            Block::MachineLoad,
            shows(Item::MachineLoad).then_some(facts.blocks.machine_load),
        );
        rows
    }

    /// The card's sections in order (`ThreadDetailsBlocks`' runs).
    pub fn units(&self, density: Density) -> Vec<blocks::Unit> {
        blocks::units(&self.order, &self.sizes, density)
    }

    /// The height density counts: the card without its scrolling lists. Nothing to show draws
    /// no card.
    pub fn height(&self, density: Density) -> f32 {
        blocks::card_height(&self.units(density), self.refillable).fitting
    }

    /// The card's whole height, lists included.
    pub fn content_height(&self, density: Density) -> f32 {
        blocks::card_height(&self.units(density), self.refillable).total()
    }
}

/// The card's size and rows where it shows now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub inline: bool,
    pub density: Density,
    pub rows: Rows,
    pub width: f32,
    pub height: f32,
    pub scrolls: bool,
}

/// The card's width where it shows: the inline card's, else the popover's.
pub fn card_width(canvas: Canvas) -> f32 {
    inline_placement(canvas)
        .map_or(CARD_WIDTH.min(canvas.width - 24.), |p| p.width)
        .max(0.)
}

impl Frame {
    /// The card's frame on `canvas`, inline at `placement` or else as the popover.
    pub fn resolve(facts: Facts, canvas: Canvas, placement: Option<Placement>) -> Self {
        // The popover is `min(--thread-details-panel-width + 1rem, anchor - 0.5rem)` around a
        // 0.5rem inset, and caps the card at `min(100dvh - 6.5rem, available - 1rem)`.
        let (width, available, max) = match placement {
            Some(placement) => (placement.width, placement.height, placement.height),
            None => (
                CARD_WIDTH.min(canvas.width - 24.),
                canvas.height - 52.,
                (canvas.window_height - 104.).min(canvas.window_height - top_bar() - 16.),
            ),
        };
        let full = Rows::resolve(facts, Density::Full);
        let compact = Rows::resolve(facts, Density::Compact);
        let density = resolve_density(
            available.max(0.),
            full.height(Density::Full),
            compact.height(Density::Compact),
        );
        let rows = Rows::resolve(facts, density);
        let content = rows.content_height(density);
        let max = max.max(0.);
        Self {
            inline: placement.is_some(),
            density,
            rows,
            width: width.max(0.),
            height: content.min(max),
            scrolls: content > max,
        }
    }
}

pub use crate::model::vcs::VcsStatus;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Totals {
    pub insertions: u64,
    pub deletions: u64,
    /// `None` for uncommitted changes against HEAD.
    pub base_ref: Option<String>,
}

/// `resolveChangesTotals`: the branch-range preview's files, else the status's branch totals
/// when they count anything, else the working tree's.
pub fn changes_totals(status: Option<&VcsStatus>, preview: Option<&DiffPreview>) -> Option<Totals> {
    if let Some(preview) = preview {
        let (insertions, deletions) = preview.totals();
        return Some(Totals {
            insertions,
            deletions,
            base_ref: preview.base_ref.clone(),
        });
    }
    let status = status?;
    let (tree_insertions, tree_deletions) = status.working_tree;
    let tree = Totals {
        insertions: tree_insertions,
        deletions: tree_deletions,
        base_ref: None,
    };
    let branch = status
        .branch_changes
        .clone()
        .map(|(base_ref, insertions, deletions)| Totals {
            insertions,
            deletions,
            base_ref,
        });
    let counts = |t: &Totals| t.insertions > 0 || t.deletions > 0;
    Some(match branch {
        Some(branch) if counts(&branch) => branch,
        _ if counts(&tree) => tree,
        branch => branch.unwrap_or(tree),
    })
}

/// `formatDiffCount`: grouped thousands.
pub fn format_count(count: u64) -> String {
    let digits = count.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `EDITORS` from `packages/contracts/src/editor.ts`, in the order the picker lists them.
const EDITORS: [(&str, &str); 21] = [
    ("cursor", "Cursor"),
    ("trae", "Trae"),
    ("kiro", "Kiro"),
    ("vscode", "VS Code"),
    ("vscode-insiders", "VS Code Insiders"),
    ("vscodium", "VSCodium"),
    ("zed", "Zed"),
    ("antigravity", "Antigravity"),
    ("idea", "IntelliJ IDEA"),
    ("aqua", "Aqua"),
    ("clion", "CLion"),
    ("datagrip", "DataGrip"),
    ("dataspell", "DataSpell"),
    ("goland", "GoLand"),
    ("phpstorm", "PhpStorm"),
    ("pycharm", "PyCharm"),
    ("rider", "Rider"),
    ("rubymine", "RubyMine"),
    ("rustrover", "RustRover"),
    ("webstorm", "WebStorm"),
    ("file-manager", "File Manager"),
];

/// `editorLabelForPlatform`.
pub(crate) fn editor_label(id: &str) -> &'static str {
    if id == "file-manager" {
        return if cfg!(target_os = "macos") {
            "Finder"
        } else if cfg!(target_os = "windows") {
            "File Explorer"
        } else {
            "Files"
        };
    }
    EDITORS
        .iter()
        .find(|(editor, _)| *editor == id)
        .map_or("Editor", |(_, label)| label)
}

/// [`editor_label`] in the UI language: the file managers and the fallback are translated.
pub(crate) fn editor_name(id: &str) -> String {
    match editor_label(id) {
        "File Explorer" => t_ctx("File Explorer", "the Windows file manager app"),
        "Files" => t_ctx("Files", "the Linux file manager app"),
        "Editor" => t_ctx("Editor", "noun, a code editor app"),
        name => name.to_owned(),
    }
}

/// The installed editors the picker offers, in its order.
pub fn editor_options(available: &[String]) -> Vec<&'static str> {
    EDITORS
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| available.iter().any(|a| a == id))
        .collect()
}

/// The folder the open thread or draft works in (`projectScriptCwd`): a draft that picked a
/// ref checked out in another worktree works there.
pub fn work_cwd(stores: &Stores, cx: &App) -> Option<String> {
    let shell = &stores.shell.read(cx).shell;
    match stores.nav.read(cx).view() {
        Route::Thread(id) => {
            let thread = shell.thread(id)?;
            thread.worktree_path.clone().or_else(|| {
                shell
                    .project(&thread.project_id)
                    .map(|p| p.workspace_root.clone())
            })
        }
        Route::Draft { .. } => {
            let project_id = workspace::draft_project(stores, cx)?;
            workspace::draft(&project_id, cx)
                .worktree_path
                .or_else(|| shell.project(&project_id).map(|p| p.workspace_root.clone()))
        }
        Route::Settings | Route::Page(_) => None,
    }
    .filter(|cwd| !cwd.is_empty())
}

/// `editor.openFavorite`: what the card's "Open in" button opens; `false` when it is disabled.
pub fn open_favorite_editor(stores: &Stores, cx: &App) -> bool {
    let available: Vec<String> = stores
        .config
        .read(cx)
        .config
        .raw
        .get("availableEditors")
        .and_then(Value::as_array)
        .map(|e| e.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default();
    let last = stores.prefs.read(cx).prefs.last_editor.clone();
    let (Some(editor), Some(cwd)) = (preferred_editor(last.as_deref(), &available), work_cwd(stores, cx))
    else {
        return false;
    };
    stores
        .client
        .call("shell.openInEditor", json!({"cwd": cwd, "editor": editor}));
    true
}

/// `usePreferredEditor`: the last one picked while it is installed, else the first installed.
pub fn preferred_editor(last: Option<&str>, available: &[String]) -> Option<&'static str> {
    let options = editor_options(available);
    last.and_then(|last| options.iter().copied().find(|id| *id == last))
        .or_else(|| options.first().copied())
}

/// `editorIconOptions`: brand marks in their own colors, `FolderClosed` for the Linux file
/// manager. Editors whose mark this client lacks fall back to the generic "Open in" glyph.
pub(crate) fn editor_icon(id: &str, size: f32, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let tinted = |path: &'static str, color: Hsla| {
        svg()
            .path(path)
            .size(px(size))
            .flex_none()
            .text_color(color)
            .into_any_element()
    };
    match id {
        "cursor" => tinted(
            "app-icons/CursorIcon.svg",
            if theme.is_dark() {
                rgb(0xedecec).into()
            } else {
                rgb(0x26251e).into()
            },
        ),
        "zed" => tinted("app-icons/Zed.svg", theme.foreground),
        "vscode" | "kiro" | "antigravity" => img(match id {
            "vscode" => "app-icons/VisualStudioCode.svg",
            "kiro" => "app-icons/KiroIcon.svg",
            _ => "app-icons/AntigravityIcon.svg",
        })
        .size(px(size))
        .flex_none()
        .into_any_element(),
        "file-manager" => icon(Lucide::FolderClosed, size, cx).into_any_element(),
        _ => icon(Lucide::SquareArrowOutUpRight, size, cx).into_any_element(),
    }
}

/// `EnvironmentMachineIcon` for `resolveEnvironmentMachineKind`.
fn machine_icon(kind: &str, cx: &App) -> AnyElement {
    let glyph = match kind {
        "cloud" => Lucide::Cloud,
        "desktop" => Lucide::Monitor,
        "laptop" => Lucide::Laptop,
        "linux" | "mac-mini" | "mac-studio" => {
            return svg()
                .path(match kind {
                    "linux" => "app-icons/Linux.svg",
                    "mac-mini" => "app-icons/MacMini.svg",
                    _ => "app-icons/MacStudio.svg",
                })
                .size(px(18.))
                .flex_none()
                .text_color(cx.theme().muted_foreground)
                .into_any_element();
        }
        _ => Lucide::Server,
    };
    icon(glyph, 18., cx).into_any_element()
}

/// `THREAD_DETAILS_PANEL_ICON_CLASS`.
fn icon(glyph: Lucide, size: f32, cx: &App) -> Icon {
    lucide(glyph)
        .size(px(size))
        .flex_none()
        .text_color(cx.theme().muted_foreground)
}

/// The rows' hover and open fill (`hover:!bg-black/[0.035] dark:hover:!bg-white/[0.08]`).
fn fill(cx: &App) -> Hsla {
    if cx.theme().is_dark() {
        white().opacity(0.08)
    } else {
        black().opacity(0.035)
    }
}

/// `THREAD_DETAILS_PANEL_ROW_CLASS`: 13px medium text on a 32px row whose 1px transparent border
/// and `px-2.5` put icons 11px in, with `gap-2.5` before the label.
fn row(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    h_flex()
        .id(id.into())
        .h(px(ROW))
        .w_full()
        .min_w_0()
        .flex_none()
        .px(px(11.))
        .gap(px(10.))
        .rounded(px(8.))
        .tw(13., 19.5)
        .font_weight(FontWeight::MEDIUM)
        .text_color(cx.theme().foreground.opacity(0.8))
}

fn label(text: impl Into<SharedString>) -> Div {
    div().flex_1().min_w_0().truncate().child(text.into())
}

/// `disabled:opacity-64`; without listeners it takes no hover or press.
fn disabled(element: Stateful<Div>) -> Stateful<Div> {
    element.opacity(0.64)
}

/// The trigger half of a split row; it holds the fill while its menu is open.
#[derive(IntoElement)]
struct Chevron {
    element: Stateful<Div>,
    open: bool,
    tooltip: SharedString,
}

impl Chevron {
    fn new(element: Stateful<Div>, tooltip: impl Into<SharedString>) -> Self {
        Self {
            element,
            open: false,
            tooltip: tooltip.into(),
        }
    }
}

impl Selectable for Chevron {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for Chevron {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let fill = fill(cx);
        self.element
            .when(self.open, |e| e.bg(fill))
            .when(!self.open, |e| e.tooltip(tip(self.tooltip)))
    }
}

/// `THREAD_DETAILS_PANEL_SPLIT_SECONDARY_CLASS`: the 32px chevron end of a split or select row.
fn chevron(id: &'static str, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(ROW))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_r(px(8.))
        .child(icon(Lucide::ChevronDown, 16., cx))
}

/// `THREAD_DETAILS_PANEL_SPLIT_GROUP_CLASS`: a primary action and a chevron sharing one row, with
/// a hairline between them while the pair is hovered or its menu is open.
fn split(
    group: &'static str,
    primary: Stateful<Div>,
    end: impl IntoElement,
    open: bool,
    interactive: bool,
    cx: &App,
) -> Stateful<Div> {
    let fill = fill(cx);
    let rule = cx.theme().border.opacity(0.65);
    h_flex()
        .id(group)
        .group(group)
        .w_full()
        .h(px(ROW))
        .flex_none()
        .rounded(px(8.))
        .when(interactive, |g| g.hover(move |s| s.bg(fill)))
        .when(open, |g| g.bg(fill))
        .child(primary.flex_1().w_auto().rounded_r(px(0.)))
        .child(
            div()
                .w(px(1.))
                .h(px(16.))
                .flex_none()
                .when(open, |d| d.bg(rule))
                .when(interactive, |d| d.group_hover(group, move |s| s.bg(rule))),
        )
        .child(end)
}

/// `ComposerControl size="xs"`: the composer strip's 24px chips, pressed while their popup is
/// open.
pub fn chip(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let color = if theme.is_dark() {
        theme.muted_foreground
    } else {
        theme.foreground.opacity(0.7)
    };
    let hover = theme.foreground;
    let accent = theme.accent;
    h_flex()
        .id(id.into())
        .flex_none()
        .min_w_0()
        .h_6()
        .px(px(8.))
        .gap_1p5()
        .rounded(px(8.))
        .tw_xs()
        .text_color(color)
        .cursor_pointer()
        .hover(move |s| s.bg(accent).text_color(hover))
}

/// A strip chip as a popup trigger.
#[derive(IntoElement)]
pub struct Chip {
    element: Stateful<Div>,
    open: bool,
    tooltip: Option<SharedString>,
}

impl Chip {
    pub fn new(element: Stateful<Div>) -> Self {
        Self {
            element,
            open: false,
            tooltip: None,
        }
    }

    pub fn tooltip(mut self, label: impl Into<SharedString>) -> Self {
        self.tooltip = Some(label.into());
        self
    }
}

impl Selectable for Chip {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for Chip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        chip_state(self.element, self.open, self.tooltip, cx)
    }
}

/// A chip pressed while its popup is open, with its tooltip only while closed.
fn chip_state(
    element: Stateful<Div>,
    open: bool,
    tooltip: Option<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (accent, foreground) = (theme.accent, theme.foreground);
    element
        .when(open, |e| e.bg(accent).text_color(foreground))
        .when_some(tooltip.filter(|_| !open), |e, label| e.tooltip(tip(label)))
}

/// `ThreadDetailsControl part="select"`: a row whose label and chevron halves each take a hover
/// fill over the row's own, with a hairline between them while in use.
fn select_row(
    id: &'static str,
    glyph: AnyElement,
    text: impl Into<SharedString>,
    open: bool,
    cx: &App,
) -> Stateful<Div> {
    let fill = fill(cx);
    let rule = cx.theme().border.opacity(0.65);
    let group = SharedString::from(format!("{id}-group"));
    h_flex()
        .id(id)
        .group(group.clone())
        .w_full()
        .h(px(ROW))
        .flex_none()
        .rounded(px(8.))
        .tw(13., 19.5)
        .font_weight(FontWeight::MEDIUM)
        .text_color(cx.theme().foreground.opacity(0.8))
        .cursor_pointer()
        .hover(move |s| s.bg(fill))
        .when(open, |r| r.bg(fill))
        .child(
            h_flex()
                .id(SharedString::from(format!("{id}-label")))
                .h_full()
                .flex_1()
                .min_w_0()
                .px(px(11.))
                .gap(px(10.))
                .rounded_l(px(8.))
                .hover(move |s| s.bg(fill))
                .child(glyph)
                .child(label(text)),
        )
        .child(
            div()
                .id(SharedString::from(format!("{id}-icon")))
                .relative()
                .h_full()
                .w(px(ROW))
                .mr(px(-1.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_r(px(8.))
                .hover(move |s| s.bg(fill))
                .child(
                    div()
                        .absolute()
                        .left(px(-1.))
                        .top(px(8.))
                        .w(px(1.))
                        .h(px(16.))
                        .when(open, |d| d.bg(rule))
                        .group_hover(group, move |s| s.bg(rule)),
                )
                .child(icon(Lucide::ChevronDown, 16., cx)),
        )
}

/// Draws a row given whether its popup is open.
type RowFn = Box<dyn FnOnce(bool, &App) -> Stateful<Div>>;

/// A select row as a popup trigger, holding its fill while open.
#[derive(IntoElement)]
pub struct SelectRow {
    build: RowFn,
    open: bool,
}

impl SelectRow {
    pub fn new(build: impl FnOnce(bool, &App) -> Stateful<Div> + 'static) -> Self {
        Self {
            build: Box::new(build),
            open: false,
        }
    }
}

impl Selectable for SelectRow {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for SelectRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        (self.build)(self.open, cx)
    }
}

/// `MenuItem`: its icon 2px into the padding at 80% and muted, `disabled` at 64%.
fn menu_item(
    id: impl Into<ElementId>,
    glyph: Lucide,
    text: impl Into<SharedString>,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let accent = theme.accent;
    let accent_foreground = theme.accent_foreground;
    div()
        .id(id.into())
        .flex()
        .items_center()
        .min_h(px(28.))
        .px_2()
        .py_1()
        .gap_2()
        .rounded(px(4.))
        .tw_sm()
        .text_color(theme.foreground)
        .map(|d| {
            if enabled {
                d.cursor_pointer()
                    .hover(move |s| s.bg(accent).text_color(accent_foreground))
            } else {
                d.opacity(0.64)
            }
        })
        .child(
            lucide(glyph)
                .size_4()
                .mx(px(-2.))
                .flex_none()
                .opacity(0.8)
                .text_color(theme.muted_foreground),
        )
        .child(div().min_w_0().truncate().child(text.into()))
}

/// `Checkbox`: a 16px box, filled primary with a check while checked, a bar when mixed.
fn checkbox_state(checked: Option<bool>, cx: &App) -> Div {
    let theme = cx.theme();
    let on = checked != Some(false);
    div()
        .size_4()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .border_1()
        .border_color(if on {
            theme.primary
        } else {
            theme.foreground.opacity(0.55)
        })
        .bg(if on { theme.primary } else { theme.background })
        .map(|d| match checked {
            Some(true) => d.child(
                lucide(Lucide::Check)
                    .size_3()
                    .text_color(theme.primary_foreground),
            ),
            None => d.child(div().w(px(8.)).h(px(2.)).bg(theme.primary_foreground)),
            Some(false) => d,
        })
}

fn checkbox(checked: bool, cx: &App) -> Div {
    checkbox_state(Some(checked), cx)
}

/// The `ui/input` frame around a field.
fn field_frame(cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(super::dialog::control_fill(cx))
        .shadow(super::dialog::control_shadow())
        .tw_sm()
        .text_color(theme.foreground)
}

/// `Button size="sm"`: 28px tall, 9px across.
fn small(button: Stateful<Div>) -> Stateful<Div> {
    button.h(px(28.)).px(px(9.)).gap_1p5()
}

/// `Switch size="sm"`: a 26 by 16px track with a 12px thumb.
fn switch(checked: bool, enabled: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let thumb = if !checked && theme.is_dark() {
        theme.muted_foreground
    } else {
        theme.background
    };
    div()
        .flex_none()
        .w(px(26.))
        .h(px(16.))
        .p(px(2.))
        .flex()
        .items_center()
        .rounded_full()
        .bg(if checked { theme.primary } else { theme.input })
        .when(checked, |d| d.justify_end())
        .when(!enabled, |d| d.opacity(0.64))
        .child(div().size(px(12.)).rounded_full().bg(thumb).shadow_sm())
}

/// `Spinner`: a turning `LoaderCircle`. It exists only while something runs, so it never spins
/// at rest.
fn spinner(size: f32, cx: &App) -> AnyElement {
    lucide(Lucide::LoaderCircle)
        .size(px(size))
        .flex_none()
        .text_color(cx.theme().muted_foreground)
        .with_animation(
            "spinner",
            Animation::new(std::time::Duration::from_secs(1)).repeat(),
            |icon, delta| icon.transform(Transformation::rotate(percentage(delta))),
        )
        .into_any_element()
}

/// The card's contents, read from the stores once per render.
struct Card {
    /// The project's id and name, when there is a project.
    project: Option<(String, String)>,
    cwd: Option<String>,
    worktree: Option<String>,
    offers_git: bool,
    scratch: bool,
    status: Option<VcsStatus>,
    environment: String,
    machine: String,
    editors: Vec<&'static str>,
    preferred: Option<&'static str>,
    totals: Option<Totals>,
    /// The draft's project, for a draft.
    draft: Option<String>,
    thread: Option<(String, Option<String>)>,
    /// A thread with no runs yet, which keeps its git rows quiet like a draft.
    unstarted: bool,
    /// The thread's lineage and side chats, and their sections' height.
    lineage: Option<(String, lineage::Relationships)>,
    relationships: f32,
    linked: f32,
    settings: items::Settings,
    /// The newer blocks' contents, and the width their rows lay out in.
    row_width: f32,
    tasks: Option<tasks::TaskList>,
    tasks_list: f32,
    usage: Vec<usage::UsageRow>,
    context: Option<usage::ContextWindow>,
    machine_load: Vec<usage::UsageRow>,
    servers: Vec<servers::Server>,
    servers_visible: usize,
    automations: Vec<Value>,
    /// The other repositories the thread changed, and how many fold away.
    repositories: (Vec<repositories::Section>, usize),
    repositories_size: blocks::Size,
}

impl Card {
    fn facts(&self, cx: &App) -> Facts {
        let mut facts = self.base_facts(cx);
        facts.relationships = self.relationships;
        facts.linked = self.linked;
        facts.draft = self.draft.is_some();
        facts.visibility = self.settings.visibility();
        facts.order = self.settings.order();
        facts.blocks = BlockFacts {
            tasks: self
                .tasks
                .as_ref()
                .map(|_| (tasks::size(self.tasks_list, false), tasks::size(0., true))),
            usage: usage::size(self.usage.len()),
            context: self.context.map(|_| usage::size(1)),
            machine_load: usage::size(self.machine_load.len()),
            servers: servers::size(self.servers.len(), self.servers_visible),
            automations: automations::size(self.automations.len()),
            repositories: self.repositories_size,
        };
        facts
    }

    fn base_facts(&self, cx: &App) -> Facts {
        let is_repo = self.status.as_ref().is_none_or(|s| s.is_repo);
        let (active, extra) = match &self.cwd {
            Some(cwd) => {
                let git = store::entity(cx);
                let active = git.as_ref().is_some_and(|g| {
                    let g = g.read(cx);
                    g.action(cwd).is_some() || g.success(cwd).is_some()
                });
                (active, actions::row_height(cwd, cx) - ROW)
            }
            None => (false, 0.),
        };
        let no_changes = self
            .totals
            .as_ref()
            .is_none_or(|t| t.insertions == 0 && t.deletions == 0);
        let quiet = (self.draft.is_some() || self.unstarted)
            && !active
            && crate::model::vcs::quick_action(self.status.as_ref(), false).disabled
            && no_changes;
        Facts {
            project: self.project.is_some(),
            offers_git: self.offers_git,
            is_repo,
            git_active: active,
            git_extra: extra,
            quiet,
            ..Facts::default()
        }
    }

    fn git_target(&self) -> Option<actions::GitTarget> {
        let (project_id, name) = self.project.clone()?;
        Some(actions::GitTarget {
            cwd: self.cwd.clone()?,
            name,
            thread: self.thread.clone(),
            draft_project: self.draft.clone(),
            project_id: Some(project_id),
        })
    }
}

/// Which of the card's popups is open, so its row keeps the open fill.
#[derive(Clone, Copy, Default)]
struct Menus {
    open_in: bool,
    scripts: bool,
    git: bool,
    run_context: bool,
}

pub struct DetailsView {
    stores: Stores,
    cwd: Option<String>,
    menus: Menus,
    lineage: lineage::State,
    /// What the lineage reads from the open thread's detail, so a streamed token does not
    /// re-render the card.
    lineage_key: Option<(bool, Option<String>, usize, usize)>,
    /// The same for the task list and the context window.
    blocks_key: (Option<tasks::TaskList>, Option<usage::ContextWindow>),
    scroll: ScrollHandle,
    tick: Option<Task<()>>,
    /// Where the blocks were laid out, and the grip press being dragged.
    measured: blocks::Measured,
    drag: Option<blocks::Drag>,
    /// The "Show in thread details" menu's place while it is open.
    items_menu: Option<Point<Pixels>>,
    menu_focus: FocusHandle,
    control: Rc<RefCell<Option<Bounds<Pixels>>>>,
    tasks_expanded: bool,
    machine: machine::State,
    /// Asks for machine load every 5 seconds while the block shows.
    machine_poll: Option<Task<()>>,
    servers: servers::State,
    repositories: repositories::State,
    automation_busy: Option<String>,
    /// The streams the Servers and Automations blocks hold while they can show.
    streams: (bool, bool),
    _subscriptions: Vec<Subscription>,
}

impl DetailsView {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        init(cx);
        let stores = Stores::get(cx);
        let mut subscriptions = vec![
            cx.observe(&stores.nav, |this, _, cx| this.sync(cx)),
            cx.observe(&stores.shell, |this, _, cx| this.sync(cx)),
            cx.observe(&stores.streams, |this, _, cx| this.sync_diff(cx)),
            cx.observe(&stores.layout, |this, _, cx| this.sync_diff(cx)),
            cx.observe(&stores.diff, |_, _, cx| cx.notify()),
            cx.observe(&stores.config, |_, _, cx| cx.notify()),
            cx.observe(&stores.prefs, |this, _, cx| {
                this.sync_streams(cx);
                cx.notify()
            }),
            cx.observe(&stores.thread, |this, store, cx| {
                let detail = &store.read(cx).detail;
                let key = Some((
                    detail.can_detach(),
                    detail.latest_merge_back_run().map(|r| r.id.clone()),
                    detail.entities.subagents.len(),
                    detail.entities.context_transfers.len(),
                ));
                // Agent tasks and the context window, only while they can show.
                let visibility =
                    items::Settings::read(&this.stores.prefs.read(cx).prefs).visibility();
                let blocks_key = (
                    visibility
                        .shows(items::Item::Tasks)
                        .then(|| tasks::latest(detail))
                        .flatten(),
                    visibility
                        .shows(items::Item::Context)
                        .then(|| usage::context_window(detail))
                        .flatten(),
                );
                if this.lineage_key != key || this.blocks_key != blocks_key {
                    this.lineage_key = key;
                    this.blocks_key = blocks_key;
                    cx.notify();
                }
            }),
        ];
        if let Some(git) = store::entity(cx) {
            subscriptions.push(cx.observe(&git, |this, _, cx| this.sync_tick(cx)));
        }
        if let Some(drafts) = workspace::store(cx) {
            subscriptions.push(cx.observe(&drafts, |this, _, cx| this.sync(cx)));
        }
        let mut this = Self {
            stores,
            cwd: None,
            menus: Menus::default(),
            lineage: lineage::State::default(),
            lineage_key: None,
            blocks_key: (None, None),
            scroll: ScrollHandle::new(),
            tick: None,
            measured: blocks::Measured::default(),
            drag: None,
            items_menu: None,
            menu_focus: cx.focus_handle(),
            control: Rc::default(),
            tasks_expanded: false,
            machine: machine::State::default(),
            machine_poll: None,
            servers: servers::State::default(),
            repositories: repositories::State::default(),
            automation_busy: None,
            streams: (false, false),
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    /// The card's size where it shows now, for the inline slot's cached layout.
    pub fn card_size(&self, window: &Window, cx: &App) -> Size<Pixels> {
        let (_, frame) = self.frame(window, cx);
        size(px(frame.width), px(frame.height))
    }

    /// The card's contents and its frame where it shows now.
    fn frame(&self, window: &Window, cx: &App) -> (Card, Frame) {
        let canvas = Canvas::measure(&self.stores, window, cx);
        let card = self.card(card_width(canvas) - SECTION_INSET * 2., window, cx);
        let facts = card.facts(cx);
        let frame = Frame::resolve(facts, canvas, placement(&self.stores, window, cx));
        let full = Rows::resolve(facts, Density::Full).content_height(Density::Full);
        let key = self.stores.nav.read(cx).view().panel_key();
        MEASURED.with(|m| *m.borrow_mut() = Some((key, full)));
        (card, frame)
    }

    /// Whether the card shows now, inline or as the popover.
    fn shown(&self, window: &Window, cx: &App) -> bool {
        let view = self.stores.nav.read(cx).view();
        if !matches!(view, Route::Thread(_) | Route::Draft { .. }) {
            return false;
        }
        let inline = placement(&self.stores, window, cx).is_some();
        self.stores
            .layout
            .read(cx)
            .details_open(&view.panel_key(), inline)
    }

    /// Keeps the Servers and Automations streams while their blocks can show on an open card.
    /// Density does not end them: the blocks' contents decide the card's density.
    fn sync_streams(&mut self, cx: &mut Context<Self>) {
        let view = self.stores.nav.read(cx).view().clone();
        let key = view.panel_key();
        let layout = self.stores.layout.read(cx);
        let open = layout.details_open(&key, true) || layout.details_open(&key, false);
        let visibility = items::Settings::read(&self.stores.prefs.read(cx).prefs).visibility();
        if !open {
            self.items_menu = None;
            self.drag = None;
        }
        let thread = open && matches!(view, Route::Thread(_));
        let wanted = (
            thread && visibility.shows(items::Item::Servers),
            thread && visibility.shows(items::Item::Automations),
        );
        if wanted.0 != self.streams.0 {
            if wanted.0 {
                self.stores
                    .client
                    .subscribe(servers::STREAM, "subscribeDiscoveredLocalServers", json!({}));
            } else {
                self.stores.client.unsubscribe(servers::STREAM);
            }
        }
        if wanted.1 != self.streams.1 {
            if wanted.1 {
                self.stores.client.subscribe(
                    automations::STREAM,
                    "scheduledTasks.subscribe",
                    json!({}),
                );
            } else {
                self.stores.client.unsubscribe(automations::STREAM);
            }
        }
        self.streams = wanted;
    }

    /// `liveHostResources`: asks now and every 5 seconds while the block shows on the card,
    /// and stops once either goes.
    fn sync_machine_poll(&mut self, wanted: bool, window: &mut Window, cx: &mut Context<Self>) {
        // The web's query is disposed with the block, so a later one starts without a sample.
        if !wanted {
            self.machine_poll = None;
            self.machine.sample = None;
            return;
        }
        if self.machine_poll.is_some() {
            return;
        }
        let client = self.stores.client.clone();
        self.machine_poll = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                let reply = client.call_with_reply("server.getHostResources", json!({}));
                let timeout = cx.background_executor().timer(machine::REFRESH);
                let sample = match futures_util::future::select(
                    Box::pin(reply.recv()),
                    Box::pin(timeout),
                )
                .await
                {
                    futures_util::future::Either::Left((Ok(Ok(value)), _)) => {
                        machine::Sample::parse(&value)
                    }
                    _ => None,
                };
                if this
                    .update(cx, |this, cx| {
                        this.machine.sample = sample;
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                cx.background_executor().timer(machine::REFRESH).await;
                let wanted = this
                    .update_in(cx, |this, window, cx| {
                        this.shown(window, cx)
                            && items::Settings::read(&this.stores.prefs.read(cx).prefs)
                                .visibility()
                                .shows(items::Item::MachineLoad)
                    })
                    .unwrap_or(false);
                if !wanted {
                    let _ = this.update(cx, |this, _| {
                        this.machine.sample = None;
                        this.machine_poll = None;
                    });
                    return;
                }
            }
        }));
    }

    /// The folder the open thread or draft works in (`projectScriptCwd`): a draft that picked a
    /// ref checked out in another worktree works there.
    fn resolve_cwd(&self, cx: &App) -> Option<String> {
        work_cwd(&self.stores, cx)
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let cwd = self.resolve_cwd(cx);
        if cwd != self.cwd {
            match &cwd {
                Some(cwd) => self.stores.client.subscribe(
                    "vcs-status",
                    "subscribeVcsStatus",
                    json!({"cwd": cwd, "includeRemote": true}),
                ),
                None => self.stores.client.unsubscribe("vcs-status"),
            }
            self.stores.streams.update(cx, |store, _| {
                store.items.remove("vcs-status");
            });
            self.cwd = cwd;
            self.menus = Menus::default();
        }
        let connected = self.stores.shell.read(cx).connection == crate::state::Connection::Connected;
        self.machine.connection(connected);
        self.sync_streams(cx);
        self.prime(cx);
        cx.notify();
    }

    /// Loads the checkout's refs once, and gives a new worktree draft its default base.
    fn prime(&self, cx: &mut Context<Self>) {
        let status = actions::status_of(&self.stores, cx);
        if let Some(target) = branch::Target::resolve(&self.stores, status.as_ref(), cx)
            && status.as_ref().is_some_and(|s| s.is_repo)
        {
            let stores = self.stores.clone();
            cx.defer(move |cx| branch::prime(&stores, &target, cx));
        }
    }

    /// The elapsed seconds tick once a second while an action runs, and stop with it.
    fn sync_tick(&mut self, cx: &mut Context<Self>) {
        let running = self.cwd.as_deref().is_some_and(|cwd| {
            store::entity(cx).is_some_and(|g| g.read(cx).action(cwd).is_some())
        });
        if running && self.tick.is_none() {
            self.tick = self
                .cwd
                .clone()
                .and_then(|cwd| actions::tick_while_running(&cwd, cx));
        } else if !running {
            self.tick = None;
        }
        cx.notify();
    }

    fn sync_diff(&mut self, cx: &mut Context<Self>) {
        let status = self.status(cx).and_then(|s| s.get("local").cloned());
        let key = self.stores.nav.read(cx).view().panel_key();
        let full = self.stores.layout.read(cx).diff_visible(&key);
        let cwd = self.cwd.clone();
        self.stores
            .diff
            .update(cx, |diff, cx| diff.sync(cwd, status, full, cx));
        self.sync_streams(cx);
        self.prime(cx);
        cx.notify();
    }

    fn status(&self, cx: &App) -> Option<Value> {
        self.stores
            .streams
            .read(cx)
            .items
            .get("vcs-status")
            .cloned()
    }

    fn card(&self, row_width: f32, window: &Window, cx: &App) -> Card {
        let shell_store = self.stores.shell.read(cx);
        let shell = &shell_store.shell;
        let config = &self.stores.view_config(cx).read(cx).config;
        let (project, thread, draft) = match self.stores.nav.read(cx).view() {
            Route::Thread(id) => {
                let thread = shell.thread(id);
                (thread.and_then(|t| shell.project(&t.project_id)), thread, None)
            }
            Route::Draft { .. } => {
                let project_id = workspace::draft_project(&self.stores, cx);
                (
                    project_id.as_deref().and_then(|id| shell.project(id)),
                    None,
                    project_id,
                )
            }
            Route::Settings | Route::Page(_) => (None, None, None),
        };
        let scratch = project.is_some_and(|p| {
            config
                .raw
                .get("scratchWorkspaceRoot")
                .and_then(Value::as_str)
                .is_some_and(|root| super::chat::same_path(&p.workspace_root, root))
        });
        let available: Vec<String> = config
            .raw
            .get("availableEditors")
            .and_then(Value::as_array)
            .map(|e| {
                e.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let last_editor = self.stores.prefs.read(cx).prefs.last_editor.clone();
        let status = self.status(cx).map(|item| VcsStatus::parse(&item));
        let preview = self.stores.diff.read(cx).preview.as_ref();
        let totals = changes_totals(status.as_ref(), preview);
        let worktree = match &draft {
            Some(project_id) => workspace::draft(project_id, cx).worktree_path,
            None => thread.and_then(|t| t.worktree_path.clone()),
        };
        let linked = match self.stores.nav.read(cx).view() {
            Route::Thread(id) => {
                linked::Linked::resolve(&self.stores, id, cx).map_or(0., |l| l.height(cx))
            }
            _ => 0.,
        };
        let relationships = lineage::for_route(&self.stores, cx);
        let relationships_height = relationships
            .as_ref()
            .map_or(0., |(_, r)| lineage::height(r, &self.lineage, false));
        let prefs = &self.stores.prefs.read(cx).prefs;
        let settings = items::Settings::read(prefs);
        let visibility = settings.visibility();
        let thread_store = self.stores.thread.read(cx);
        let detail = thread
            .filter(|t| thread_store.thread_id.as_deref() == Some(t.id.as_str()))
            .map(|_| thread_store.detail.as_ref());
        let task_list = detail.and_then(tasks::latest);
        let tasks_list = task_list.as_ref().map_or(0., |list| {
            tasks::list_height(list, self.tasks_expanded, row_width, window, cx)
        });
        let usage_rows = if visibility.shows(items::Item::Usage) {
            // The thread's model, else the project's or the server's default.
            let selection = detail
                .and_then(|d| d.model_selection().cloned())
                .or_else(|| thread.and_then(|t| t.model_selection.clone()))
                .or_else(|| project.and_then(|p| p.default_model_selection.clone()))
                .filter(|v| !v.is_null())
                .or_else(|| config.default_model_selection());
            let instance = selection
                .as_ref()
                .and_then(|s| s.get("instanceId"))
                .and_then(Value::as_str)
                .or_else(|| thread.and_then(|t| t.provider_instance_id.as_deref()));
            let format = crate::i18n::intl::TimestampFormat::of(prefs);
            usage::limit_rows(instance, config, chrono::Utc::now().timestamp_millis(), format)
        } else {
            Vec::new()
        };
        let context = detail
            .filter(|_| visibility.shows(items::Item::Context))
            .and_then(usage::context_window);
        let connected = shell_store.connection == crate::state::Connection::Connected;
        let machine_rows = self
            .machine
            .shown(connected)
            .filter(|_| visibility.shows(items::Item::MachineLoad))
            .map(|sample| machine::rows(sample, config.host_pressure.as_ref()))
            .unwrap_or_default();
        let streams = &self.stores.streams.read(cx).items;
        let thread_servers = thread.map_or_else(Vec::new, |t| {
            servers::for_thread(streams.get(servers::STREAM), &t.id)
        });
        let thread_automations = thread.map_or_else(Vec::new, |t| {
            automations::for_thread(streams.get(automations::STREAM), &t.id)
                .into_iter()
                .cloned()
                .collect()
        });
        let thread_repositories = detail
            .filter(|_| visibility.shows(items::Item::GitActions))
            .map_or_else(
                || (Vec::new(), 0),
                |detail| {
                    repositories::sections(
                        repositories::changed(detail),
                        self.cwd.as_deref(),
                        self.repositories.show_all,
                    )
                },
            );
        let repositories_size = repositories::size(
            &thread_repositories.0,
            thread_repositories.1,
            self.repositories.show_all,
            self.repositories.expanded.as_deref(),
            cx,
        );
        Card {
            repositories: thread_repositories,
            repositories_size,
            settings,
            row_width,
            tasks: task_list,
            tasks_list,
            usage: usage_rows,
            context,
            machine_load: machine_rows,
            servers: thread_servers,
            servers_visible: self.servers.visible(),
            automations: thread_automations,
            lineage: relationships,
            relationships: relationships_height,
            linked,
            project: project.map(|p| (p.id.clone(), p.title.clone())),
            cwd: self.cwd.clone(),
            worktree,
            offers_git: self.cwd.is_some() && project.is_some() && !scratch,
            scratch,
            status,
            environment: config.environment_label(),
            machine: config
                .settings
                .get("environmentIcon")
                .and_then(Value::as_str)
                .or_else(|| {
                    config
                        .raw
                        .pointer("/environment/platform/machine")
                        .and_then(Value::as_str)
                })
                .unwrap_or("server")
                .to_owned(),
            editors: editor_options(&available),
            preferred: preferred_editor(last_editor.as_deref(), &available),
            totals,
            unstarted: thread.is_some_and(|t| t.latest_run_id.is_none()),
            thread: thread.map(|t| (t.id.clone(), t.branch.clone())),
            draft,
        }
    }

    fn set_menu(&mut self, f: impl FnOnce(&mut Menus), cx: &mut Context<Self>) {
        f(&mut self.menus);
        cx.notify();
    }

    /// `RunContextSelector` in panel mode: the machine and where the thread runs. A started
    /// thread's is locked; a draft whose folder offers worktrees picks its workspace here.
    fn run_context(&self, card: &Card, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let mode = match &card.draft {
            Some(project_id) => workspace::env_mode(&self.stores, project_id, cx),
            None if card.worktree.is_some() => EnvMode::Worktree,
            None => EnvMode::Local,
        };
        let offers = workspace::offers_workspace_modes(card.scratch, card.status.as_ref());
        let mode = if offers { mode } else { EnvMode::Local };
        let new_worktree = mode == EnvMode::Worktree && card.worktree.is_none();
        let path = if new_worktree {
            None
        } else {
            card.worktree.clone().or_else(|| {
                (card.draft.is_some() || card.thread.is_some())
                    .then(|| card.cwd.clone())
                    .flatten()
            })
        };
        let workspace_label = match &card.draft {
            Some(_) => workspace::mode_label(mode, card.worktree.as_deref()),
            None => workspace::locked_label(card.worktree.as_deref(), mode),
        };
        let workspace_icon = if offers {
            workspace::mode_icon(mode, card.worktree.as_deref())
        } else {
            Lucide::Folder
        };
        let workspace_tip = path.clone().unwrap_or_else(|| workspace_label.clone());
        let machine = div()
            .id("details-machine")
            .flex_none()
            .mx(px(-1.))
            .tooltip(tip(card.environment.clone()))
            .child(machine_icon(&card.machine, cx));
        let trailing = div()
            .id("details-workspace")
            .flex_none()
            .tooltip(tip(workspace_tip))
            .child(icon(workspace_icon, 16., cx));
        let copy = path.clone();
        let context_menu = move |menu: gpui_kit::component::menu::PopupMenu, _: &mut Window, _: &mut Context<gpui_kit::component::menu::PopupMenu>| {
            let Some(copy) = copy.clone() else { return menu };
            menu.item(
                PopupMenuItem::new(t("Copy full path"))
                    .icon(lucide(Lucide::Copy))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                    }),
            )
        };
        if let (Some(project_id), true) = (&card.draft, offers) {
            let environment = card.environment.clone();
            let machine_kind = card.machine.clone();
            let view = cx.entity().downgrade();
            let menu_width = width - SECTION_INSET * 2.;
            return workspace::run_context_menu(
                &self.stores,
                project_id,
                move |open, cx| {
                    let fill = fill(cx);
                    let rule = cx.theme().border.opacity(0.65);
                    h_flex()
                        .id("details-run-context")
                        .group("details-run-context")
                        .w_full()
                        .h(px(ROW))
                        .rounded(px(8.))
                        .tw(13., 19.5)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(cx.theme().foreground.opacity(0.8))
                        .cursor_pointer()
                        .hover(move |s| s.bg(fill))
                        .when(open, |r| r.bg(fill))
                        .child(
                            h_flex()
                                .id("details-run-context-label")
                                .h_full()
                                .flex_1()
                                .min_w_0()
                                .px(px(11.))
                                .gap(px(10.))
                                .rounded_l(px(8.))
                                .hover(move |s| s.bg(fill))
                                .child(
                                    div()
                                        .flex_none()
                                        .mx(px(-1.))
                                        .child(machine_icon(&machine_kind, cx)),
                                )
                                .child(label(environment))
                                .child(icon(workspace_icon, 16., cx)),
                        )
                        .child(
                            div()
                                .id("details-run-context-icon")
                                .relative()
                                .h_full()
                                .w(px(ROW))
                                .mr(px(-1.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_r(px(8.))
                                .hover(move |s| s.bg(fill))
                                .child(
                                    div()
                                        .absolute()
                                        .left(px(-1.))
                                        .top(px(8.))
                                        .w(px(1.))
                                        .h(px(16.))
                                        .when(open, |d| d.bg(rule))
                                        .group_hover("details-run-context", move |s| s.bg(rule)),
                                )
                                .child(icon(Lucide::ChevronDown, 16., cx)),
                        )
                },
                menu_width,
                move |open, _, cx| {
                    let _ = view.update(cx, |this, cx| this.set_menu(|m| m.run_context = open, cx));
                },
                cx,
            );
        }
        row("details-run-context", cx)
            .when(theme.is_dark(), |r| r.text_color(theme.muted_foreground))
            .child(machine)
            .child(label(card.environment.clone()))
            .child(trailing)
            .context_menu(context_menu)
            .into_any_element()
    }

    /// `OpenInPicker` in panel mode: open in the preferred editor, or pick another from the
    /// chevron. Picking only changes the preference, as in the web panel.
    fn open_in(&self, card: &Card, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let fill = fill(cx);
        let preferred = card.preferred;
        let title = preferred.map_or_else(
            || t("Open in editor"),
            |id| t_with("Open in {editor}", &[("editor", &editor_name(id))]),
        );
        let primary = row("details-open-in", cx)
            .child(match preferred {
                Some(id) => editor_icon(id, 16., cx),
                None => icon(Lucide::SquareArrowOutUpRight, 16., cx).into_any_element(),
            })
            .child(label(title.clone()));
        let primary = match (preferred, card.cwd.clone()) {
            (Some(editor), Some(cwd)) => {
                let client = self.stores.client.clone();
                primary
                    .cursor_pointer()
                    .hover(move |s| s.bg(fill))
                    .tooltip(tip(title))
                    .on_click(move |_, _, _| {
                        client.call("shell.openInEditor", json!({"cwd": cwd, "editor": editor}))
                    })
            }
            _ => disabled(primary),
        };
        let view = cx.entity().downgrade();
        let editors = card.editors.clone();
        let stores = self.stores.clone();
        let menu_width = width - SECTION_INSET * 2.;
        // `openFavoriteEditorShortcutLabel` beside the preferred editor.
        let favorite = preferred.zip(super::keys::label("editor.openFavorite", cx));
        let menu = Popover::new("details-open-in-menu")
            .appearance(false)
            .anchor(Anchor::TopRight)
            .trigger(Chevron {
                element: chevron("details-choose-editor", cx)
                    .cursor_pointer()
                    .hover(move |s| s.bg(fill)),
                open: false,
                tooltip: t("Choose editor").into(),
            })
            .on_open_change(move |open, _, cx| {
                let open = *open;
                let _ = view.update(cx, |this, cx| {
                    this.menus.open_in = open;
                    cx.notify();
                });
            })
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let mut menu = super::popup::menu(cx).w(px(menu_width));
                if editors.is_empty() {
                    return menu.child(disabled_item(t_jsx("No installed editors found"), cx));
                }
                for editor in &editors {
                    let (stores, popover, editor) = (stores.clone(), popover.clone(), *editor);
                    menu = menu.child(
                        super::popup::item(SharedString::from(format!("editor-{editor}")), cx)
                            .child(editor_icon(editor, 16., cx))
                            .child(label(editor_name(editor)))
                            .when_some(
                                favorite.clone().filter(|(id, _)| *id == editor),
                                |item, (_, shortcut)| item.child(super::keys::menu_shortcut(shortcut, cx)),
                            )
                            .on_click(move |_, window, cx| {
                                stores.prefs.update(cx, |prefs, cx| {
                                    prefs.update(|p| p.last_editor = Some(editor.into()), cx)
                                });
                                popover.update(cx, |state, cx| state.dismiss(window, cx));
                            }),
                    );
                }
                menu
            });
        split(
            "details-open-in-group",
            primary,
            menu,
            self.menus.open_in,
            true,
            cx,
        )
        .into_any_element()
    }

    /// `ProjectScriptsControl` in panel mode.
    fn scripts(&self, width: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let view = cx.entity().downgrade();
        scripts::render_row(
            &self.stores,
            width - SECTION_INSET * 2.,
            self.menus.scripts,
            move |open, _, cx| {
                let _ = view.update(cx, |this, cx| this.set_menu(|m| m.scripts = open, cx));
            },
            cx,
        )
    }

    /// `BranchToolbarBranchSelector` in panel mode: the checkout's branch, and the ref picker
    /// under it.
    fn branch(&self, card: &Card, width: f32, cx: &App) -> AnyElement {
        let Some(target) = branch::Target::resolve(&self.stores, card.status.as_ref(), cx) else {
            return div().into_any_element();
        };
        let text = target.label(cx);
        let copy = target.value.clone();
        branch::BranchPicker::new(
            "details-branch-picker",
            target,
            Some(width - SECTION_INSET * 2.),
            move |open, disabled, cx| {
                let glyph = icon(Lucide::GitBranch, 16., cx).into_any_element();
                select_row("details-branch", glyph, text, open, cx)
                    .when(disabled, |r| r.opacity(0.64))
                    .context_menu(move |menu, _, _| {
                    let Some(copy) = copy.clone() else { return menu };
                    menu.item(
                        PopupMenuItem::new(t("Copy branch name"))
                            .icon(lucide(Lucide::Copy))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                            }),
                    )
                })
                    .into_any_element()
            },
        )
        .into_any_element()
    }

    /// `GitActionsControl`'s action row: "Initialize Git" in a plain folder, else the quick action
    /// and its options.
    fn git(&self, card: &Card, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let fill = fill(cx);
        if !card.status.as_ref().is_none_or(|s| s.is_repo) {
            let initializing = card
                .cwd
                .as_deref()
                .is_some_and(|cwd| store::entity(cx).is_some_and(|g| g.read(cx).initializing(cwd)));
            let text = if initializing {
                t_jsx("Initializing...")
            } else {
                t_jsx("Initialize Git")
            };
            let content = row("details-init-git", cx)
                .child(lucide(Lucide::GitBranchPlus).size(px(14.)).flex_none())
                .child(label(text).ml(px(2.)));
            let Some(cwd) = card.cwd.clone().filter(|_| !initializing) else {
                return disabled(content).into_any_element();
            };
            let stores = self.stores.clone();
            return content
                .cursor_pointer()
                .hover(move |s| s.bg(fill))
                .on_click(move |_, _, cx| actions::init_git(&stores, &cwd, cx))
                .into_any_element();
        }
        let Some(target) = card.git_target() else {
            return div().into_any_element();
        };
        let view = cx.entity().downgrade();
        actions::render_row(
            &self.stores,
            &target,
            card.status.as_ref(),
            width - SECTION_INSET * 2.,
            self.menus.git,
            move |open, _, cx| {
                let _ = view.update(cx, |this, cx| this.set_menu(|m| m.git = open, cx));
            },
            cx,
        )
    }

    /// `GitActionsControl`'s Changes row: what the diff panel would show, and it opens it.
    fn changes(&self, card: &Card, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let extra = crate::theme::extra(cx);
        let fill = fill(cx);
        let totals = card.totals.clone();
        let base = totals.as_ref().map(|totals| match &totals.base_ref {
            Some(base) => t_with("vs {ref}", &[("ref", base)]),
            None => t("Uncommitted"),
        });
        let (insertions, deletions) = totals.map_or((0, 0), |t| (t.insertions, t.deletions));
        let count = |prefix: &str, value: u64, color: Hsla| {
            div()
                .text_color(if value > 0 {
                    color
                } else {
                    theme.muted_foreground
                })
                .child(format!("{prefix}{}", format_count(value)))
        };
        let stores = self.stores.clone();
        row("details-changes", cx)
            .cursor_pointer()
            .hover(move |s| s.bg(fill))
            .on_click(move |_, _, cx| super::right_panel::open_diff(&stores, cx))
            .child(icon(Lucide::FileDiff, 16., cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(6.))
                    .child(div().flex_none().child(t_jsx("Changes")))
                    .when_some(base, |r, base| {
                        r.child(
                            div()
                                .id("details-changes-base")
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::NORMAL)
                                .text_color(theme.muted_foreground)
                                .tooltip(tip(base.clone()))
                                .child(base),
                        )
                    })
                    .child(
                        h_flex()
                            .ml_auto()
                            .pl_2()
                            .flex_none()
                            .gap_2()
                            .font_family(theme.mono_font_family.clone())
                            .child(count("+", insertions, extra.success_foreground))
                            .child(count("-", deletions, extra.error_foreground)),
                    ),
            )
            .into_any_element()
    }
}

/// A `MenuItem` that is `disabled`.
fn disabled_item(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .min_h(px(28.))
        .px_2()
        .py_1()
        .rounded(px(4.))
        .tw_sm()
        .text_color(cx.theme().foreground)
        .opacity(0.64)
        .child(text.into())
}

impl DetailsView {
    /// What a block renders, as `ThreadDetailsPanel`'s `blocks` record holds it.
    fn render_block(
        &self,
        block: items::Block,
        card: &Card,
        frame: &Frame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        use items::Block;
        let rows = frame.rows;
        let compact = frame.density != Density::Full;
        let view = cx.entity().downgrade();
        match block {
            Block::Environment => vec![self.run_context(card, frame.width, cx)],
            Block::OpenIn => vec![self.open_in(card, frame.width, cx)],
            Block::Scripts => self.scripts(frame.width, cx).into_iter().collect(),
            Block::Branch => {
                let mut out = Vec::new();
                if rows.branch {
                    out.push(self.branch(card, frame.width, cx));
                }
                if let Route::Thread(id) = self.stores.nav.read(cx).view().clone()
                    && let Some(linked) = linked::Linked::resolve(&self.stores, &id, cx)
                {
                    out.extend(linked.render(&self.stores, window, cx));
                }
                out
            }
            Block::Git => {
                let mut out = Vec::new();
                if rows.git {
                    out.push(self.git(card, frame.width, cx));
                }
                if rows.changes {
                    out.push(self.changes(card, cx));
                }
                out
            }
            Block::Repositories => repositories::render(
                &self.stores,
                &card.repositories.0,
                card.repositories.1,
                &self.repositories,
                card.thread.clone(),
                frame.width - SECTION_INSET * 2.,
                move |cx: &mut App, f: &dyn Fn(&mut repositories::State)| {
                    let _ = view.update(cx, |this, cx| {
                        f(&mut this.repositories);
                        cx.notify();
                    });
                },
                cx,
            ),
            Block::Servers => {
                let Some(thread) = card.thread.as_ref().map(|(id, _)| id.clone()) else {
                    return Vec::new();
                };
                let can_stop = self
                    .stores
                    .config
                    .read(cx)
                    .config
                    .capability("localServerStop");
                vec![servers::render(
                    &self.stores,
                    &thread,
                    &card.servers,
                    &self.servers,
                    can_stop,
                    move |cx: &mut App, f: &dyn Fn(&mut servers::State)| {
                        let _ = view.update(cx, |this, cx| {
                            f(&mut this.servers);
                            cx.notify();
                        });
                    },
                    cx,
                )]
            }
            Block::Automations => {
                let tasks: Vec<&Value> = card.automations.iter().collect();
                vec![automations::render(
                    &self.stores,
                    &tasks,
                    self.automation_busy.as_deref(),
                    move |cx: &mut App, busy: Option<String>| {
                        let _ = view.update(cx, |this, cx| {
                            this.automation_busy = busy;
                            cx.notify();
                        });
                    },
                    cx,
                )]
            }
            Block::Relationships => card
                .lineage
                .as_ref()
                .map(|(current, relationships)| {
                    lineage::Sections {
                        stores: &self.stores,
                        current,
                        relationships,
                        state: &self.lineage,
                    }
                    .render(
                        false,
                        move |cx: &mut App, f: &dyn Fn(&mut lineage::State)| {
                            let _ = view.update(cx, |this, cx| {
                                f(&mut this.lineage);
                                cx.notify();
                            });
                        },
                        cx,
                    )
                })
                .unwrap_or_default(),
            Block::Tasks => card
                .tasks
                .as_ref()
                .map(|list| {
                    tasks::render(
                        list,
                        compact,
                        self.tasks_expanded,
                        card.tasks_list,
                        move |cx: &mut App| {
                            let _ = view.update(cx, |this, cx| {
                                this.tasks_expanded = !this.tasks_expanded;
                                cx.notify();
                            });
                        },
                        cx,
                    )
                })
                .into_iter()
                .collect(),
            Block::Usage => vec![usage::render(
                "details-usage",
                card.usage.clone(),
                card.row_width,
                &self.stores,
                window,
                cx,
            )],
            Block::Context => card
                .context
                .map(|context| {
                    usage::render(
                        "details-context",
                        vec![usage::context_row(&context)],
                        card.row_width,
                        &self.stores,
                        window,
                        cx,
                    )
                })
                .into_iter()
                .collect(),
            Block::MachineLoad => vec![usage::render(
                "details-machine-load",
                card.machine_load.clone(),
                card.row_width,
                &self.stores,
                window,
                cx,
            )],
        }
    }

    /// A block's grip: pressing it holds a drag that starts once the pointer moves 4px.
    fn grip(&self, block: items::Block, in_group: bool, cx: &mut Context<Self>) -> AnyElement {
        let dragging = self
            .drag
            .as_ref()
            .is_some_and(|d| d.active && d.block == block);
        let view = cx.entity().downgrade();
        blocks::grip(
            block,
            in_group,
            dragging,
            move |position, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.drag = Some(blocks::Drag::new(block, position));
                    cx.notify();
                });
            },
            cx,
        )
    }

    /// The listeners and the dragged pill while a grip is held.
    fn drag_layer(&self, shown: Vec<items::Block>, order: items::Order, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(drag) = &self.drag else {
            return Vec::new();
        };
        let moved = cx.entity().downgrade();
        let dropped = moved.clone();
        let cancelled = moved.clone();
        let mut out = vec![blocks::listeners(
            move |position, _, cx| {
                let _ = moved.update(cx, |this, cx| {
                    let measured = this.measured.clone();
                    if let Some(drag) = &mut this.drag {
                        let before = drag.clone();
                        drag.move_to(position, &measured, &shown);
                        if *drag != before {
                            cx.notify();
                        }
                    }
                });
            },
            move |_, cx| {
                let _ = dropped.update(cx, |this, cx| {
                    if let Some(saved) = this.drag.take().and_then(|d| d.dropped(&order)) {
                        this.stores.prefs.update(cx, |prefs, cx| {
                            prefs.update(
                                |p| {
                                    p.client.insert("threadDetailsOrder".into(), json!(saved));
                                },
                                cx,
                            )
                        });
                    }
                    cx.notify();
                });
            },
            move |_, cx| {
                let _ = cancelled.update(cx, |this, cx| {
                    this.drag = None;
                    cx.notify();
                });
            },
            drag.active,
        )];
        out.extend(blocks::overlay(drag, &self.measured, cx));
        out
    }

    fn open_items_menu(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.items_menu = Some(at);
        self.menu_focus.focus(window, cx);
        cx.notify();
    }

    fn items_menu_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self.items_menu?;
        let close = cx.entity().downgrade();
        let dismiss = close.clone();
        let menu = blocks::menu(
            &self.stores,
            &self.menu_focus,
            move |_, cx| {
                let _ = close.update(cx, |this, cx| {
                    this.items_menu = None;
                    cx.notify();
                });
            },
            cx,
        );
        Some(blocks::menu_layer(at, menu, move |_, cx| {
            let _ = dismiss.update(cx, |this, cx| {
                this.items_menu = None;
                cx.notify();
            });
        }))
    }
}

impl Render for DetailsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::debug::render("details");
        let thread = match self.stores.nav.read(cx).view() {
            Route::Thread(id) => Some(id.clone()),
            _ => None,
        };
        self.lineage.follow(thread.as_deref());
        self.servers.follow(thread.as_deref());
        self.repositories.follow(thread.as_deref());
        let (card, frame) = self.frame(window, cx);
        // The canvas size decides the mode, so no write site sees the card turn inline; a popover
        // flag left set would reopen the popover unasked once the canvas narrows again.
        let key = self.stores.nav.read(cx).view().panel_key();
        if frame.inline && self.stores.layout.read(cx).details_open(&key, false) {
            let layout = self.stores.layout.clone();
            cx.defer(move |cx| {
                layout.update(cx, |layout, cx| {
                    layout.set_details_open(&key, false, false);
                    cx.notify();
                })
            });
        }
        let rows = frame.rows;
        let repositories_held = if rows.sizes.get(items::Block::Repositories).is_some() {
            card.repositories
                .0
                .iter()
                .map(|r| {
                    let open = self.repositories.expanded.as_deref() == Some(r.key.as_str());
                    (r.cwd.clone(), open)
                })
                .collect()
        } else {
            Vec::new()
        };
        self.repositories.hold(&self.stores, repositories_held);
        self.sync_machine_poll(
            rows.sizes.get(items::Block::MachineLoad).is_some(),
            window,
            cx,
        );
        if frame.height == 0. {
            return div().into_any_element();
        }
        let units = rows.units(frame.density);
        let shown: Vec<items::Block> = units
            .iter()
            .filter(|u| u.shows())
            .flat_map(|u| u.blocks.iter().copied())
            .filter(|b| rows.sizes.shows(*b))
            .collect();
        let rule = cx.theme().border.opacity(0.65);
        let mut content = v_flex();
        for unit in units.iter().filter(|u| u.shows()) {
            let in_group = unit.group.is_some();
            let mut wrapped = Vec::new();
            for block in unit.blocks.iter().copied().filter(|b| rows.sizes.shows(*b)) {
                let elements = self.render_block(block, &card, &frame, window, cx);
                if elements.is_empty() {
                    continue;
                }
                let line = blocks::drop_line(self.drag.as_ref(), block, &rows.order);
                let dragged = self
                    .drag
                    .as_ref()
                    .is_some_and(|d| d.active && d.block == block);
                let grip = self.grip(block, in_group, cx);
                wrapped.push(blocks::wrap(
                    block,
                    v_flex().children(elements).into_any_element(),
                    grip,
                    line,
                    dragged,
                    &self.measured,
                    cx,
                ));
            }
            let body = if in_group {
                blocks::section(wrapped)
            } else {
                v_flex().children(wrapped)
            };
            content = content.child(body.when(unit.ruled, |d| d.border_t_1().border_color(rule)));
        }
        if shown.is_empty() {
            let view = cx.entity().downgrade();
            content = content.child(blocks::empty_control(
                self.items_menu.is_some(),
                self.control.clone(),
                move |at, window, cx| {
                    let _ = view.update(cx, |this, cx| this.open_items_menu(at, window, cx));
                },
                cx,
            ));
        }
        let layers: Vec<AnyElement> = self
            .drag_layer(shown, rows.order, cx)
            .into_iter()
            .chain(self.items_menu_layer(cx))
            .collect();
        let viewport = self.measured.viewport.clone();
        // `dropdown-glass rounded-2xl`, flattened onto the page: GPUI has no backdrop blur.
        div()
            .id("details-card")
            .relative()
            .occlude()
            .w(px(frame.width))
            .h(px(frame.height))
            .flex_none()
            .rounded(px(16.))
            .border_1()
            .border_color(super::popup::glass_border(cx))
            .map(|d| super::popup::glass_backdrop(d, cx))
            .text_color(cx.theme().popover_foreground)
            .overflow_hidden()
            // The card's own menu; rows with their own context menus keep them.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.open_items_menu(event.position, window, cx)
                }),
            )
            .child(
                canvas(
                    move |bounds, _, _| *viewport.borrow_mut() = Some(bounds),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .map(|c| {
                if frame.scrolls {
                    c.child(
                        div()
                            .id("details-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(content),
                    )
                    .child(super::widgets::scrollbar(
                        "details-scrollbar",
                        &self.scroll,
                        cx,
                    ))
                } else {
                    c.child(content)
                }
            })
            .children(layers)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Canvas, Density, DiffPreview, Facts, Frame, Placement, Rows, VcsStatus, top_bar,
        changes_totals, chat_inset_end, editor_options, format_count, html_preview_lane, inline_placement,
        preferred_editor, resolve_density,
    };
    use super::scripts::primary_script;
    use crate::model::vcs::{git_menu_has_content, quick_action as quick};
    fn quick_action(status: Option<&VcsStatus>) -> crate::model::vcs::QuickAction {
        quick(status, false)
    }
    use serde_json::{Value, json};

    fn canvas(width: f32, height: f32) -> Canvas {
        Canvas {
            width,
            height,
            padding: 48.,
            window_height: height + top_bar(),
            top_inset: 0.,
            lane: super::super::chat::LANE,
        }
    }

    #[test]
    fn html_previews_widen_around_the_chat_lane() {
        // A 1300px canvas: the 736px lane sits at 282; a 1152px preview centers on it.
        let wide = canvas(1300., 700.);
        assert_eq!(html_preview_lane(wide, None, 0., 736., 736.), None);
        assert_eq!(html_preview_lane(wide, None, 0., 736., 1152.), Some((1152., -208.)));
        // Full fills the canvas between its gutters.
        assert_eq!(html_preview_lane(wide, None, 0., 736., 1e6), Some((1204., -234.)));
        // Beside the inline card it stops 32px short of it.
        let card = inline_placement(wide).unwrap();
        let inset = chat_inset_end(wide, Some(card));
        let lane = 1300. - inset - 96.;
        let (width, offset) = html_preview_lane(wide, Some(card), inset, lane.min(736.), 1e6).unwrap();
        assert_eq!(width, card.x - 32. - 48.);
        let chat_left = (1300. - inset - lane.min(736.)) / 2.;
        assert_eq!(chat_left + offset, 48.);
    }

    const REPO: Facts = Facts {
        project: true,
        offers_git: true,
        is_repo: true,
        git_active: false,
        git_extra: 0.,
        quiet: false,
        relationships: 0.,
        linked: 0.,
        draft: false,
        visibility: super::items::Visibility::DEFAULT,
        order: super::items::Order::DEFAULT,
        blocks: super::BlockFacts::NONE,
    };

    #[test]
    fn side_chats_grow_the_card_without_costing_density() {
        // The reference card with one side chat: 231px, the rule and the 86px section.
        let with = Facts {
            relationships: 86.,
            ..REPO
        };
        let frame = Frame::resolve(with, canvas(844., 740.), inline_placement(canvas(844., 740.)));
        assert_eq!(frame.density, Density::Full);
        assert_eq!(frame.height, 318.);
        // Density counts the rows and the rule above the lists: the popover has 52px less than
        // the canvas. The popover caps the card, which then scrolls the list rather than drop
        // rows.
        let short = Frame::resolve(with, canvas(844., 232. + 52.), inline_placement(canvas(844., 232. + 52.)));
        assert_eq!(short.density, Density::Full);
        assert!(short.scrolls);
    }

    #[test]
    fn the_card_floats_inline_only_beside_a_640px_lane() {
        assert_eq!(inline_placement(canvas(844., 740.)), None);
        assert_eq!(inline_placement(canvas(1011., 740.)), None);
        assert_eq!(
            inline_placement(canvas(1012., 740.)),
            Some(Placement {
                x: 720.,
                y: 12.,
                width: 280.,
                height: 716.,
            })
        );
        assert_eq!(inline_placement(canvas(1400., 183.)), None);
        assert!(inline_placement(canvas(1400., 184.)).is_some());
    }

    #[test]
    fn the_chat_lane_stays_centered_until_it_would_crowd_the_card() {
        let wide = canvas(1800., 800.);
        let card = inline_placement(wide);
        assert_eq!(chat_inset_end(wide, card), 0.);
        // Centered would end at 832, past the card's 32px clearance at 876 - 32: it moves left.
        let mid = canvas(1200., 800.);
        assert_eq!(chat_inset_end(mid, inline_placement(mid)), 184.);
        // At the threshold the lane narrows to 640 at the gutter.
        let narrow = canvas(1012., 800.);
        assert_eq!(chat_inset_end(narrow, inline_placement(narrow)), 1012. - 96. - 640.);
        assert_eq!(chat_inset_end(mid, None), 0.);
    }

    #[test]
    fn heights_match_the_web_card() {
        // The reference card: three rows per section, a rule between them: 231px.
        let rows = Rows::resolve(REPO, Density::Full);
        assert_eq!(rows.height(Density::Full), 231.);
        let compact = Rows::resolve(REPO, Density::Compact);
        assert!(!compact.environment && !compact.git && compact.open_in);
        assert_eq!(compact.height(Density::Compact), 2. + 82. + 82.);
        let essential = Rows::resolve(REPO, Density::Essential);
        assert!(!essential.open_in && essential.scripts && essential.changes);
        assert_eq!(essential.height(Density::Essential), 2. + 50. + 82.);
        let nothing = Rows::resolve(Facts::default(), Density::Full);
        assert_eq!(nothing.height(Density::Full), 0.);
    }

    #[test]
    fn a_player_under_the_card_folds_it_into_the_popover() {
        use crate::model::browser::mini_player::{self as player, Interaction, Point, Span};
        use crate::model::browser::viewport::size;
        let card = inline_placement(canvas(1100., 300.)).unwrap();
        let measured = |full: f32| player::Canvas {
            details_card: Some((
                Span { left: f64::from(card.x), right: f64::from(card.x + card.width) },
                f64::from(card.y + full.min(card.height)),
            )),
            ..player::Canvas::new(size(1100., 300.), 180.)
        };
        let float = player::Placement {
            position: Some(Point { x: 760., y: 150. }),
            width: Some(320.),
            last: Interaction::Drag,
        };
        let layout = player::chat_canvas_layout(&measured(400.), Some((&float, size(1600., 1000.))));
        assert!(layout.overlaps_details_card);
        let frame = layout.frame.unwrap();
        assert_eq!(super::fold(card, Some((frame.x as f32, frame.y as f32, frame.width as f32))), None);
        // Room enough above the player: the card only shortens.
        let short = super::fold(card, Some((800., 250., 300.))).unwrap();
        assert_eq!(short.height, 250. - card.y - 12.);
        // Clear of the card's column it keeps its height.
        assert_eq!(super::fold(card, Some((100., 150., 320.))), Some(card));
    }

    #[test]
    fn density_drops_rows_as_height_runs_out() {
        assert_eq!(resolve_density(231., 231., 166.), Density::Full);
        assert_eq!(resolve_density(230., 231., 166.), Density::Compact);
        assert_eq!(resolve_density(165., 231., 166.), Density::Essential);
        let popover = |height: f32| Frame::resolve(REPO, canvas(844., height), inline_placement(canvas(844., height)));
        assert_eq!(popover(740.).density, Density::Full);
        assert_eq!(popover(740.).height, 231.);
        assert_eq!(popover(250.).density, Density::Compact);
        let tiny = popover(150.);
        assert_eq!(tiny.density, Density::Essential);
        assert!(tiny.scrolls);
        assert_eq!(tiny.height, 150. + top_bar() - 104.);
    }

    #[test]
    fn running_actions_keep_the_git_row_and_grow_it_for_a_second_line() {
        let active = Facts {
            git_active: true,
            git_extra: 16.,
            ..REPO
        };
        let compact = Rows::resolve(active, Density::Compact);
        assert!(compact.git);
        assert_eq!(compact.height(Density::Compact), 2. + 82. + 114. + 16.);
        // A draft with nothing to commit hides its git and Changes rows.
        let quiet = Rows::resolve(Facts { quiet: true, ..REPO }, Density::Full);
        assert!(quiet.branch && !quiet.git && !quiet.changes);
    }

    #[test]
    fn a_plain_folder_offers_to_initialize_git_at_every_density() {
        let plain = Facts {
            is_repo: false,
            ..REPO
        };
        for density in [Density::Full, Density::Compact, Density::Essential] {
            let rows = Rows::resolve(plain, density);
            assert!(rows.git && !rows.branch && !rows.changes);
        }
        let scratch = Facts {
            offers_git: false,
            ..REPO
        };
        let rows = Rows::resolve(scratch, Density::Full);
        assert!(!rows.git && !rows.branch && !rows.changes && rows.scripts);
    }

    fn status(value: Value) -> VcsStatus {
        VcsStatus::parse(&value)
    }

    #[test]
    fn status_merges_local_and_remote() {
        let parsed = status(json!({
            "_tag": "snapshot",
            "local": {"isRepo": true, "hasPrimaryRemote": true, "isDefaultRef": false,
                "refName": "feature", "hasWorkingTreeChanges": false,
                "workingTree": {"files": [], "insertions": 0, "deletions": 0},
                "branchChanges": {"baseRef": "main", "insertions": 12, "deletions": 3}},
            "remote": {"hasUpstream": true, "aheadCount": 2, "behindCount": 0,
                "pr": {"state": "open"}}
        }));
        assert_eq!(parsed.ref_name.as_deref(), Some("feature"));
        assert_eq!(parsed.branch_changes, Some((Some("main".into()), 12, 3)));
        assert!(parsed.open_pr && parsed.has_upstream);
        assert_eq!(parsed.ahead, 2);
        let early = status(json!({"_tag": "remoteUpdated", "remote": null}));
        assert!(early.is_repo && early.ref_name.is_none());
    }

    #[test]
    fn changes_prefer_branch_totals_that_count_anything() {
        let mut s = status(json!({"local": {"workingTree": {"insertions": 4, "deletions": 0},
            "branchChanges": {"baseRef": "main", "insertions": 0, "deletions": 0}}}));
        let totals = changes_totals(Some(&s), None).unwrap();
        assert_eq!((totals.insertions, totals.deletions, totals.base_ref), (4, 0, None));
        s.branch_changes = Some((Some("main".into()), 7, 1));
        let totals = changes_totals(Some(&s), None).unwrap();
        assert_eq!(totals.base_ref.as_deref(), Some("main"));
        s.working_tree = (0, 0);
        s.branch_changes = Some((Some("main".into()), 0, 0));
        assert_eq!(
            changes_totals(Some(&s), None).unwrap().base_ref.as_deref(),
            Some("main")
        );
        let preview = DiffPreview {
            base_ref: None,
            files: vec![crate::model::diff::FileStat {
                path: "a".into(),
                additions: 2,
                deletions: 5,
                change: Default::default(),
            }],
            ..DiffPreview::default()
        };
        let totals = changes_totals(Some(&s), Some(&preview)).unwrap();
        assert_eq!((totals.insertions, totals.deletions, totals.base_ref), (2, 5, None));
        assert_eq!(changes_totals(None, None), None);
    }

    #[test]
    fn counts_group_thousands() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1000), "1,000");
        assert_eq!(format_count(1234567), "1,234,567");
    }

    #[test]
    fn quick_action_follows_the_branch_state() {
        // The reference: uncommitted work, no remote.
        let local = status(json!({"local": {"refName": "master", "hasWorkingTreeChanges": true}}));
        let action = quick_action(Some(&local));
        assert_eq!((action.label.as_str(), action.disabled), ("Commit", false));
        assert!(git_menu_has_content(Some(&local)));

        let github = |remote: Value, changes: bool| {
            status(json!({
                "local": {"refName": "feature", "hasWorkingTreeChanges": changes,
                    "hasPrimaryRemote": true,
                    "sourceControlProvider": {"kind": "github"}},
                "remote": remote,
            }))
        };
        let dirty = github(json!({"hasUpstream": true}), true);
        assert_eq!(quick_action(Some(&dirty)).label, "Commit, push & PR");
        let ahead = github(json!({"hasUpstream": true, "aheadCount": 1}), false);
        assert_eq!(quick_action(Some(&ahead)).label, "Push & create PR");
        let behind = github(json!({"hasUpstream": true, "behindCount": 1}), false);
        assert_eq!(quick_action(Some(&behind)).label, "Pull");
        assert!(git_menu_has_content(Some(&behind)));
        let diverged = github(
            json!({"hasUpstream": true, "aheadCount": 1, "behindCount": 1}),
            false,
        );
        assert!(quick_action(Some(&diverged)).disabled);
        let clean = github(json!({"hasUpstream": true}), false);
        let action = quick_action(Some(&clean));
        assert!(action.disabled);
        assert_eq!(action.hint.as_deref(), Some("Branch is up to date. No action needed."));
        assert!(!git_menu_has_content(Some(&clean)));

        let unknown = status(json!({"local": {"refName": "x", "hasWorkingTreeChanges": true,
            "hasPrimaryRemote": true}, "remote": {"hasUpstream": true}}));
        assert_eq!(
            quick_action(Some(&unknown)).label,
            "Commit, push & change request"
        );
        assert!(quick_action(None).disabled);
        assert!(!git_menu_has_content(None));
    }

    #[test]
    fn the_preferred_editor_is_the_last_one_picked_while_installed() {
        let available = vec!["zed".to_owned(), "vscode".to_owned(), "unknown".to_owned()];
        assert_eq!(editor_options(&available), vec!["vscode", "zed"]);
        assert_eq!(preferred_editor(None, &available), Some("vscode"));
        assert_eq!(preferred_editor(Some("zed"), &available), Some("zed"));
        assert_eq!(preferred_editor(Some("cursor"), &available), Some("vscode"));
        assert_eq!(preferred_editor(Some("zed"), &[]), None);
    }

    #[test]
    fn the_primary_script_skips_setup_and_settle_scripts() {
        let scripts = vec![
            json!({"name": "setup", "runOnWorktreeCreate": true}),
            json!({"name": "dev"}),
        ];
        assert_eq!(primary_script(&scripts).unwrap()["name"], "dev");
        let setup_only = vec![
            json!({"name": "cleanup", "runOnSettle": true}),
            json!({"name": "setup", "runOnWorktreeCreate": true}),
        ];
        assert_eq!(primary_script(&setup_only).unwrap()["name"], "setup");
        assert!(primary_script(&[json!({"name": "c", "runOnSettle": true})]).is_none());
    }
}
