//! Inline context chips (`ContextChip.tsx`): a reference drawn as an icon and a label in its
//! kind's accent. The accents are `CONTEXT_CHIP_ACCENTS` solved for contrast against the
//! theme's surfaces, as `contextChipVariables` in `apps/web/src/themePalette.ts` does.
//!
//! In the composer a chip is one of gpui-base's atomic inline tokens over the reference's
//! prompt text, so the text sent stays the prompt; the token's id says what to draw and its
//! label is the text shown, which keeps the textarea's measured widths current.

use crate::model::prompt::TokenKind;
use crate::theme;
use crate::ui::file_icon;
use crate::ui::widgets::{lucide, project_badge, provider_logo};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::input::InlineToken;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::cell::RefCell;

/// The chip kinds this client draws (`ContextChipAccentKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accent {
    Mention,
    Skill,
    Model,
    Thread,
    Environment,
    Citation,
    ReviewComment,
    PullRequest,
    PrOpen,
    PrDraft,
    PrMerged,
    PrClosed,
    DocPdf,
    DocWord,
    DocSpreadsheet,
    DocSlides,
    DocEpub,
}

const ACCENTS: [(Accent, f64, f64, f64); 17] = [
    (Accent::Mention, 0.62, 0.11, 215.),
    (Accent::Skill, 0.62, 0.16, 322.),
    (Accent::Model, 0.62, 0.13, 105.),
    (Accent::Thread, 0.62, 0.12, 190.),
    (Accent::Environment, 0.62, 0.11, 145.),
    (Accent::Citation, 0.62, 0.16, 259.),
    (Accent::ReviewComment, 0.62, 0.16, 292.),
    (Accent::PullRequest, 0.62, 0.16, 277.),
    (Accent::PrOpen, 0.62, 0.134, 163.),
    (Accent::PrDraft, 0.62, 0.02, 259.),
    (Accent::PrMerged, 0.62, 0.16, 292.),
    (Accent::PrClosed, 0.62, 0.16, 16.),
    (Accent::DocPdf, 0.62, 0.16, 24.),
    (Accent::DocWord, 0.62, 0.136, 248.),
    (Accent::DocSpreadsheet, 0.62, 0.134, 148.),
    (Accent::DocSlides, 0.62, 0.134, 56.),
    (Accent::DocEpub, 0.62, 0.16, 291.),
];

type Rgb = [f64; 3];

fn linear_to_srgb(channel: f64, round: bool) -> f64 {
    let c = if channel <= 0.0031308 {
        channel * 12.92
    } else {
        1.055 * channel.powf(1. / 2.4) - 0.055
    };
    let srgb = c.clamp(0., 1.) * 255.;
    if round { srgb.round() } else { srgb }
}

fn oklch_to_linear(l: f64, c: f64, h: f64) -> Rgb {
    let hr = h.to_radians();
    let (a, b) = (c * hr.cos(), c * hr.sin());
    let l_ = (l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m_ = (l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s_ = (l - 0.0894841775 * a - 1.291485548 * b).powi(3);
    [
        4.0767416621 * l_ - 3.3077115913 * m_ + 0.2309699292 * s_,
        -1.2684380046 * l_ + 2.6097574011 * m_ - 0.3413193965 * s_,
        -0.0041960863 * l_ - 0.7034186147 * m_ + 1.707614701 * s_,
    ]
}

/// `mapThemeOklchToSrgbGamut`: chroma bisected down until the color fits sRGB.
fn gamut_chroma(l: f64, c: f64, h: f64) -> f64 {
    let fits = |c| {
        oklch_to_linear(l, c, h)
            .iter()
            .all(|channel| (-0.0001..=1.0001).contains(channel))
    };
    if fits(c) {
        return c;
    }
    let resolution: f64 = 0.000001;
    let steps = ((c.max(resolution).log2() - resolution.log2()).ceil() as usize).max(1);
    let (mut low, mut high) = (0., c);
    for _ in 0..steps {
        let mid = (low + high) / 2.;
        if fits(mid) {
            low = mid;
        } else {
            high = mid;
        }
    }
    low
}

fn oklch_to_rgb(l: f64, c: f64, h: f64) -> Rgb {
    let linear = oklch_to_linear(l, gamut_chroma(l, c, h), h);
    linear.map(|channel| linear_to_srgb(channel, true))
}

fn luminance(rgb: Rgb) -> f64 {
    let linearize = |channel: f64| {
        let n = channel / 255.;
        if n <= 0.03928 {
            n / 12.92
        } else {
            ((n + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linearize(rgb[0]) + 0.7152 * linearize(rgb[1]) + 0.0722 * linearize(rgb[2])
}

fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `solveOklchLightness`: the lightness nearest the accent's that reads on every surface.
fn solve(base: (f64, f64, f64), against: &[Rgb], min_contrast: f64, lighter: bool) -> Rgb {
    let (l, c, h) = base;
    let contrast_of = |l: f64| {
        against
            .iter()
            .map(|s| contrast(oklch_to_rgb(l, c, h), *s))
            .fold(f64::MAX, f64::min)
    };
    if contrast_of(l) >= min_contrast {
        return oklch_to_rgb(l, c, h);
    }
    let (mut low, mut high) = if lighter { (l, 1.) } else { (0., l) };
    for _ in 0..18 {
        let mid = (low + high) / 2.;
        let reads = contrast_of(mid) >= min_contrast;
        if reads == lighter {
            high = mid;
        } else {
            low = mid;
        }
    }
    oklch_to_rgb(if lighter { high } else { low }, c, h)
}

fn to_rgb(color: Hsla, over: Rgb) -> Rgb {
    let rgba = Rgba::from(color);
    let a = rgba.a as f64;
    [rgba.r, rgba.g, rgba.b]
        .map(|channel| channel as f64 * 255.)
        .iter()
        .zip(over)
        .map(|(channel, base)| base + (channel - base) * a)
        .collect::<Vec<_>>()
        .try_into()
        .unwrap_or(over)
}

/// `contextChipVariables` over the canvas, the raised surface and, when it is as dark as the
/// canvas, the message surface.
pub fn solve_accents(canvas: Hsla, surface: Hsla, message: Hsla) -> Vec<(Accent, Hsla)> {
    let canvas = to_rgb(canvas, [255.; 3]);
    let dark = |rgb: Rgb| luminance(rgb) < 0.179;
    let mut surfaces = vec![canvas, to_rgb(surface, canvas)];
    let message = to_rgb(message, canvas);
    if dark(message) == dark(canvas) {
        surfaces.push(message);
    }
    let on_surfaces = |rgb: Rgb| {
        surfaces
            .iter()
            .map(|s| contrast(rgb, *s))
            .fold(f64::MAX, f64::min)
    };
    let black = on_surfaces([0.; 3]);
    let white = on_surfaces([255.; 3]);
    let lighter = black < white;
    let min_contrast = 5f64.min(black.max(white));
    ACCENTS
        .iter()
        .map(|&(kind, l, c, h)| {
            let [r, g, b] = solve((l, c, h), &surfaces, min_contrast, lighter);
            (
                kind,
                Hsla::from(Rgba {
                    r: (r / 255.) as f32,
                    g: (g / 255.) as f32,
                    b: (b / 255.) as f32,
                    a: 1.,
                }),
            )
        })
        .collect()
}

/// The accents solved for one theme, keyed by its surfaces.
type Solved = Option<([u32; 3], Vec<(Accent, Hsla)>)>;

thread_local! {
    static SOLVED: RefCell<Solved> = const { RefCell::new(None) };
}

fn key(color: Hsla) -> u32 {
    let rgba = Rgba::from(color);
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u32;
    byte(rgba.r) << 24 | byte(rgba.g) << 16 | byte(rgba.b) << 8 | byte(rgba.a)
}

/// The accent a chip of `kind` takes in the current theme.
pub fn accent(kind: Accent, cx: &App) -> Hsla {
    let theme = cx.theme();
    let message = theme::extra(cx).message_surface;
    let surfaces = [theme.background, theme.popover, message];
    let key = surfaces.map(key);
    SOLVED.with(|solved| {
        let mut solved = solved.borrow_mut();
        if solved.as_ref().is_none_or(|(k, _)| *k != key) {
            *solved = Some((key, solve_accents(surfaces[0], surfaces[1], surfaces[2])));
        }
        let (_, accents) = solved.as_ref().expect("solved above");
        accents
            .iter()
            .find(|(k, _)| *k == kind)
            .map_or(theme.foreground, |(_, color)| *color)
    })
}

/// `documentChipKindForFileName`, else a mention.
pub fn file_accent(path: &str) -> Accent {
    match file_icon::resolve(path).0 {
        "t3-pdf" => Accent::DocPdf,
        "t3-word" => Accent::DocWord,
        "t3-spreadsheet" => Accent::DocSpreadsheet,
        "t3-slides" => Accent::DocSlides,
        "t3-epub" => Accent::DocEpub,
        _ => Accent::Mention,
    }
}

/// The label color: PDF red reads as invalid, so only its icon carries it.
pub fn ink(accent_kind: Accent, cx: &App) -> Hsla {
    if accent_kind == Accent::DocPdf {
        cx.theme().foreground
    } else {
        accent(accent_kind, cx)
    }
}

/// What a chip shows besides its label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChipIcon {
    File(String),
    Skill,
    /// A thread, by its project's title when it has one.
    Thread(Option<String>),
    /// A model, by its provider's driver.
    Model(String),
    /// A quoted passage of a response (`AssistantCitationChip`).
    Citation,
    /// A pull request (`PullRequestChip`), by its display state: `open`, `draft`, `merged`,
    /// `closed`, or `unknown` for a summary that carries no metadata.
    PullRequest(String),
    /// A review comment (`ReviewCommentContextChip`).
    ReviewComment,
    /// A machine (`EnvironmentContextChip`), by its kind.
    Machine(String),
    /// A web link's favicon (`MarkdownLinkFavicon`), by the link's host. Not a chip: the link's
    /// text follows in its own color.
    Favicon(String),
    /// A reference this client does not draw: its label in the default ink.
    Unresolved,
}

impl ChipIcon {
    pub fn accent(&self) -> Option<Accent> {
        match self {
            ChipIcon::File(path) => Some(file_accent(path)),
            ChipIcon::Skill => Some(Accent::Skill),
            ChipIcon::Thread(_) => Some(Accent::Thread),
            ChipIcon::Model(_) => Some(Accent::Model),
            ChipIcon::Citation => Some(Accent::Citation),
            ChipIcon::PullRequest(state) => Some(match state.as_str() {
                "open" => Accent::PrOpen,
                "draft" => Accent::PrDraft,
                "merged" => Accent::PrMerged,
                "closed" => Accent::PrClosed,
                _ => Accent::PullRequest,
            }),
            ChipIcon::ReviewComment => Some(Accent::ReviewComment),
            ChipIcon::Machine(_) => Some(Accent::Environment),
            ChipIcon::Unresolved | ChipIcon::Favicon(_) => None,
        }
    }

    /// The icon at `size` (`[&_svg]:size-[1em]`), colored for `ink`.
    pub fn element(&self, size: f32, cx: &App) -> AnyElement {
        match self {
            ChipIcon::File(path) => file_icon::file_icon_sized(path, false, size, cx),
            ChipIcon::Skill => svg()
                .path("app-icons/SkillChip.svg")
                .size(px(size))
                .flex_none()
                .text_color(accent(Accent::Skill, cx))
                .into_any_element(),
            ChipIcon::Thread(Some(project)) => project_badge(project, size, cx).into_any_element(),
            ChipIcon::Thread(None) => lucide(Lucide::MessagesSquare)
                .size(px(size))
                .flex_none()
                .text_color(accent(Accent::Thread, cx))
                .into_any_element(),
            ChipIcon::Model(driver) => provider_logo(driver, size, cx),
            ChipIcon::Citation => lucide(Lucide::Quote)
                .size(px(size))
                .flex_none()
                .text_color(accent(Accent::Citation, cx))
                .into_any_element(),
            ChipIcon::PullRequest(state) => {
                let icon = match state.as_str() {
                    "draft" => Lucide::GitPullRequestDraft,
                    "merged" => Lucide::GitMerge,
                    "closed" => Lucide::GitPullRequestClosed,
                    _ => Lucide::GitPullRequestArrow,
                };
                let color = self.accent().map_or(cx.theme().foreground, |a| accent(a, cx));
                lucide(icon)
                    .size(px(size))
                    .flex_none()
                    .text_color(color)
                    .into_any_element()
            }
            ChipIcon::ReviewComment => lucide(Lucide::MessageCircle)
                .size(px(size))
                .flex_none()
                .text_color(accent(Accent::ReviewComment, cx))
                .into_any_element(),
            ChipIcon::Machine(kind) => lucide(crate::environment::machine_icon(kind))
                .size(px(size))
                .flex_none()
                .text_color(accent(Accent::Environment, cx))
                .into_any_element(),
            ChipIcon::Favicon(_) => lucide(Lucide::Globe)
                .size(px(size))
                .flex_none()
                .into_any_element(),
            ChipIcon::Unresolved => div().into_any_element(),
        }
    }
}

const SEP: char = '\u{1f}';

/// The composer token for a reference: its id names what to draw, its label what reads.
pub fn token(kind: &TokenKind, source: &str, icon: &ChipIcon, label: &str) -> InlineToken {
    let what = match kind {
        TokenKind::Mention { path } => format!("file{SEP}{path}"),
        TokenKind::Skill { name } => format!("skill{SEP}{name}"),
        TokenKind::Model { instance, model } => {
            let driver = match icon {
                ChipIcon::Model(driver) => driver.as_str(),
                _ => "",
            };
            format!("model{SEP}{driver}{SEP}{instance}/{model}")
        }
        TokenKind::Context {
            kind, context_id, ..
        } => {
            // What else the icon needs: a thread's project, a pull request's state, a
            // machine's kind.
            let project = match icon {
                ChipIcon::Thread(Some(project)) => project.as_str(),
                ChipIcon::PullRequest(state) => state.as_str(),
                ChipIcon::Machine(kind) => kind.as_str(),
                _ => "",
            };
            let drawn = if matches!(icon, ChipIcon::Unresolved) {
                "?"
            } else {
                kind.as_str()
            };
            format!("ctx{SEP}{drawn}{SEP}{project}{SEP}{context_id}")
        }
        TokenKind::Citation { href } => format!("cite{SEP}{href}"),
    };
    InlineToken::new(what, source.to_owned()).with_label(label.to_owned())
}

/// The icon a composer token's id names.
pub fn token_icon(id: &str) -> ChipIcon {
    let mut parts = id.split(SEP);
    match (parts.next(), parts.next(), parts.next()) {
        (Some("file"), Some(path), _) => ChipIcon::File(path.to_owned()),
        (Some("skill"), ..) => ChipIcon::Skill,
        (Some("model"), Some(driver), _) => ChipIcon::Model(driver.to_owned()),
        (Some("ctx"), Some("thread"), Some(project)) => {
            ChipIcon::Thread((!project.is_empty()).then(|| project.to_owned()))
        }
        (Some("ctx"), Some("review-comment"), Some("")) => ChipIcon::ReviewComment,
        (Some("ctx"), Some("review-comment"), Some(state)) => ChipIcon::PullRequest(state.to_owned()),
        (Some("ctx"), Some("environment"), Some(kind)) => ChipIcon::Machine(kind.to_owned()),
        (Some("cite"), ..) => ChipIcon::Citation,
        _ => ChipIcon::Unresolved,
    }
}

/// The skill a composer skill token names.
pub fn token_skill(id: &str) -> Option<&str> {
    id.strip_prefix("skill")?.strip_prefix(SEP)
}

/// The provider instance and model a composer model token names.
pub fn token_model(id: &str) -> Option<(&str, &str)> {
    let mut parts = id.strip_prefix("model")?.strip_prefix(SEP)?.splitn(2, SEP);
    let _driver = parts.next()?;
    parts.next()?.split_once('/')
}

/// The citation a composer citation token carries, as its link.
pub fn token_citation(id: &str) -> Option<&str> {
    id.strip_prefix("cite")?.strip_prefix(SEP)
}

/// The thread a composer thread token points at, as its record's context id.
pub fn token_context_id(id: &str) -> Option<&str> {
    let mut parts = id.split(SEP);
    (parts.next() == Some("ctx"))
        .then(|| parts.nth(2))
        .flatten()
}

/// A composer chip: `ContextChip` at the editor's 14px, `leading-[normal]`, with the native
/// selection's tint while the selection covers it (`data-composer-chip-selected`).
pub fn render(icon: &ChipIcon, label: SharedString, selected: bool, cx: &App) -> Div {
    let size = 14.;
    let color = icon
        .accent()
        .map_or(cx.theme().foreground, |accent| ink(accent, cx));
    let selection = cx.theme().selection;
    h_flex_chip()
        .relative()
        // `gap-[0.2em]`, floored: GPUI snaps the label to a whole pixel, which Chromium leaves
        // at 16.8px past the icon's edge.
        .gap(px((size * 0.2f32).floor()))
        .line_height(relative(1.21))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .when(!matches!(icon, ChipIcon::Unresolved), |chip| {
            chip.child(icon.element(size, cx))
        })
        .child(
            div()
                .min_w_0()
                .truncate()
                // `ContextChipLabel className="max-w-[16em]"`.
                .when(matches!(icon, ChipIcon::Citation), |d| d.max_w(px(size * 16.)))
                .child(label),
        )
        // `ContextChipAction`: the pencil that opens the citation's comment editor.
        .when(matches!(icon, ChipIcon::Citation), |chip| {
            chip.child(
                div()
                    .ml(px(size * 0.17))
                    .size(px(size))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(2.))
                    .child(lucide(Lucide::Pencil).size(px(size * 0.85)).text_color(color)),
            )
        })
        .when(selected, |chip| {
            chip.child(div().absolute().inset_0().rounded(px(2.)).bg(selection))
        })
}

fn h_flex_chip() -> Div {
    div().flex().flex_row().items_center().max_w_full()
}

#[cfg(test)]
mod tests {
    use super::{Accent, ChipIcon, TokenKind, solve_accents, token, token_context_id, token_icon, token_model, token_skill};
    use gpui_kit::{Hsla, Rgba, rgb};

    fn hex(color: Hsla) -> String {
        let rgba = Rgba::from(color);
        let byte = |v: f32| (v * 255.).round() as u8;
        format!(
            "#{:02x}{:02x}{:02x}",
            byte(rgba.r),
            byte(rgba.g),
            byte(rgba.b)
        )
    }

    fn solved(canvas: u32, surface: u32, message: u32) -> Vec<(Accent, String)> {
        solve_accents(rgb(canvas).into(), rgb(surface).into(), rgb(message).into())
            .into_iter()
            .map(|(k, c)| (k, hex(c)))
            .collect()
    }

    #[test]
    fn accents_match_the_web_themes() {
        // `contextChipVariables(getStandardPaintedThemeColors(...))` in Node.
        let light = solved(0xfcfcfc, 0xffffff, 0xebebed);
        let find = |all: &[(Accent, String)], kind| {
            all.iter().find(|(k, _)| *k == kind).unwrap().1.clone()
        };
        assert_eq!(find(&light, Accent::Mention), "#006d80");
        assert_eq!(find(&light, Accent::Skill), "#92439f");
        assert_eq!(find(&light, Accent::Model), "#6c6500");
        assert_eq!(find(&light, Accent::Thread), "#006f6b");
        let dark = solved(0x000000, 0x111111, 0x1e1e1e);
        assert_eq!(find(&dark, Accent::Mention), "#0d9ab4");
        assert_eq!(find(&dark, Accent::Skill), "#bf6ecc");
        assert_eq!(find(&dark, Accent::Thread), "#009e97");
        assert_eq!(find(&dark, Accent::Environment), "#5c9b5e");
    }

    #[test]
    fn token_ids_round_trip_their_icon() {
        let kind = TokenKind::Mention {
            path: "src/math.ts".into(),
        };
        let icon = ChipIcon::File("src/math.ts".into());
        let file = token(&kind, "[math.ts](src/math.ts)", &icon, "math.ts");
        assert_eq!(token_icon(file.id()), icon);
        assert_eq!(file.label().as_ref(), "math.ts");
        let thread = TokenKind::Context {
            kind: "thread".into(),
            context_id: "thread_1".into(),
            label: "T".into(),
        };
        let icon = ChipIcon::Thread(Some("replay-project".into()));
        let chip = token(&thread, "[T](t3-context://v1/thread/thread_1)", &icon, "T");
        assert_eq!(token_icon(chip.id()), icon);
        assert_eq!(token_context_id(chip.id()), Some("thread_1"));
        let skill = token(&TokenKind::Skill { name: "review".into() }, "$review", &ChipIcon::Skill, "Review");
        assert_eq!(token_skill(skill.id()), Some("review"));
        let model = TokenKind::Model {
            instance: "codex".into(),
            model: "openai/gpt-5".into(),
        };
        let chip = token(&model, "model:codex/openai/gpt-5", &ChipIcon::Model("codex".into()), "GPT-5");
        assert_eq!(token_model(chip.id()), Some(("codex", "openai/gpt-5")));
        assert_eq!(token_skill(chip.id()), None);
        for (kind, icon) in [
            ("review-comment", ChipIcon::PullRequest("merged".into())),
            ("review-comment", ChipIcon::ReviewComment),
            ("environment", ChipIcon::Machine("cloud".into())),
        ] {
            let context = TokenKind::Context {
                kind: kind.into(),
                context_id: "ctx_1".into(),
                label: "#7".into(),
            };
            let chip = token(&context, "[#7](t3-context://v1/x/ctx_1)", &icon, "#7");
            assert_eq!(token_icon(chip.id()), icon);
            assert_eq!(token_context_id(chip.id()), Some("ctx_1"));
        }
    }
}
