//! Small shared pieces: icons, ghost buttons, the project monogram and provider logos.

use crate::theme;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::scroll::{
    Scrollbar, ScrollbarHandle, ScrollbarMode, ScrollbarThumbStyle,
};
use gpui_kit::component::{ActiveTheme, Icon};
use gpui_kit::*;

pub fn lucide(icon: Lucide) -> Icon {
    Icon::empty().path(icon.path())
}

/// A square ghost button (`ui/button.tsx` `ghost` + `icon` sizes).
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: Lucide,
    size: f32,
    icon_size: f32,
    cx: &App,
) -> Stateful<Div> {
    let extra = theme::extra(cx);
    div()
        .id(id.into())
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .text_color(extra.icon_muted)
        .hover(|b| b.bg(extra.row_hover))
        .child(
            lucide(icon)
                .size(px(icon_size))
                .text_color(extra.icon_muted),
        )
}

/// An input holds its placeholder as state, so render passes it in the active language.
pub fn sync_placeholder(
    input: &Entity<gpui_kit::component::input::InputState>,
    placeholder: String,
    window: &mut Window,
    cx: &mut App,
) {
    if input.read(cx).presentation().placeholder().as_ref() != placeholder {
        input.update(cx, |state, cx| state.set_placeholder(placeholder, window, cx));
    }
}

/// A tooltip for any stateful element.
/// The clock of a native `<input type="time">`, which Chromium writes in the document language's
/// own hour cycle whatever the host locale or `timestampFormat` say.
pub fn time_input_cycle() -> gpui_kit::base::HourCycle {
    if crate::i18n::intl::twelve_hour_clock(crate::i18n::locale()) {
        gpui_kit::base::HourCycle::H12
    } else {
        gpui_kit::base::HourCycle::H23
    }
}

pub fn tip(label: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let label: SharedString = label.into();
    move |window, cx| gpui_kit::component::tooltip::Tooltip::new(label.clone()).build(window, cx)
}

/// `packages/shared/src/projectMonogram.ts`.
pub fn monogram(name: &str) -> String {
    let words: Vec<Vec<char>> = name
        .trim()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.chars().collect())
        .collect();
    let Some(first_word) = words.first() else {
        return "PR".into();
    };
    let first = first_word[0];
    let second = first_word[1..]
        .iter()
        .copied()
        .find(|c| c.is_numeric())
        .or_else(|| {
            if words.len() > 1 {
                words.last().and_then(|w| w.first().copied())
            } else {
                first_word.last().copied()
            }
        })
        .unwrap_or(first);
    first.to_uppercase().chain(second.to_uppercase()).collect()
}

/// Tailwind `-600` (light) and `-400` (dark) for `PROJECT_ICON_COLORS`, in order.
const PROJECT_COLORS: [(u32, u32); 18] = [
    (0x4a5565, 0x99a1af),
    (0xe7000b, 0xff6467),
    (0xf54900, 0xff8904),
    (0xe17100, 0xffb900),
    (0xd08700, 0xfdc700),
    (0x5ea500, 0x9ae600),
    (0x00a63e, 0x05df72),
    (0x009966, 0x00d492),
    (0x009689, 0x00d5be),
    (0x0092b8, 0x00d3f2),
    (0x0084d1, 0x00bcff),
    (0x155dfc, 0x51a2ff),
    (0x4f39f6, 0x7c86ff),
    (0x7f22fe, 0xa684ff),
    (0x9810fa, 0xc27aff),
    (0xc800de, 0xed6aff),
    (0xe60076, 0xfb64b6),
    (0xec003f, 0xff637e),
];

/// `projectColor` in `apps/web/src/projectIdentity.ts`.
pub fn project_color(name: &str, dark: bool) -> Hsla {
    let seed = name.trim().to_lowercase();
    let seed = if seed.is_empty() {
        "project".to_owned()
    } else {
        seed
    };
    let mut index: u64 = 0;
    for c in seed.chars() {
        index = (index * 31 + c as u64) % PROJECT_COLORS.len() as u64;
    }
    let (light, dark_color) = PROJECT_COLORS[index as usize];
    rgb(if dark { dark_color } else { light }).into()
}

/// A 16px rounded tile with the project's monogram (`ProjectMonogram.tsx`).
pub fn project_badge(name: &str, size: f32, cx: &App) -> Div {
    let color = project_color(name, cx.theme().is_dark());
    div()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(size * 0.25))
        .bg(color.opacity(0.14))
        .text_color(color)
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(px(size * 0.52))
        .line_height(px(size))
        .font_weight(FontWeight::BOLD)
        .child(monogram(name))
}

/// The provider logo for a driver, or its initials.
pub fn provider_logo(driver: &str, size: f32, cx: &App) -> AnyElement {
    let dark = cx.theme().is_dark();
    let (path, color): (&str, Hsla) = match driver {
        "codex" | "openai" => (
            "app-icons/OpenAI.svg",
            if dark {
                rgb(0xffffff).into()
            } else {
                rgb(0x000000).into()
            },
        ),
        "claudeAgent" | "claude" => ("app-icons/ClaudeAI.svg", rgb(0xd97757).into()),
        "cursor" => ("app-icons/CursorIcon.svg", cx.theme().foreground),
        "kiro" => ("app-icons/KiroIcon.svg", cx.theme().foreground),
        "antigravity" => ("app-icons/AntigravityIcon.svg", rgb(0x5b87bf).into()),
        "acpRegistry" => ("app-icons/ACPRegistryIcon.svg", cx.theme().foreground),
        "anthropic" => ("app-icons/AnthropicIcon.svg", cx.theme().foreground),
        "openrouter" => ("app-icons/OpenRouterIcon.svg", cx.theme().foreground),
        "ollama" => ("app-icons/OllamaIcon.svg", cx.theme().foreground),
        _ => {
            return div()
                .size(px(size))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(cx.theme().muted)
                .text_size(px(size * 0.5))
                .font_weight(FontWeight::BOLD)
                .text_color(cx.theme().muted_foreground)
                .child(
                    driver
                        .chars()
                        .next()
                        .unwrap_or('?')
                        .to_uppercase()
                        .to_string(),
                )
                .into_any_element();
        }
    };
    svg()
        .path(path)
        .size(px(size))
        .flex_none()
        .text_color(color)
        .into_any_element()
}

/// A rounded pill like the composer controls (`chat/ComposerControl.tsx`).
pub fn control(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let accent = cx.theme().accent;
    control_base(id, cx).hover(move |b| b.bg(accent))
}

/// `control` without its hover, for a caller that styles hover itself (GPUI allows one).
pub fn control_base(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    div()
        .id(id.into())
        .h(px(28.))
        .px_2()
        .flex()
        .items_center()
        .gap_1p5()
        .rounded(px(8.))
        .tw_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.foreground.opacity(0.8))
        .cursor_pointer()
}

/// Tailwind's font sizes with their paired line heights. GPUI's `text_sm()` and friends set
/// only the size, which leaves GPUI's 1.618 default leading and moves text off the web's lines.
pub trait Typography: Styled + Sized {
    fn tw(mut self, size: f32, leading: f32) -> Self {
        let style = self.text_style();
        style.font_size = Some(px(size).into());
        style.line_height = Some(px(leading).into());
        self
    }
    /// `text-2xs`.
    fn tw_2xs(self) -> Self {
        self.tw(11., 16.)
    }
    fn tw_xs(self) -> Self {
        self.tw(12., 16.)
    }
    fn tw_sm(self) -> Self {
        self.tw(14., 20.)
    }
    fn tw_base(self) -> Self {
        self.tw(16., 24.)
    }
    fn tw_lg(self) -> Self {
        self.tw(18., 28.)
    }
    fn tw_xl(self) -> Self {
        self.tw(20., 28.)
    }
    fn tw_2xl(self) -> Self {
        self.tw(24., 32.)
    }
    fn tw_3xl(self) -> Self {
        self.tw(30., 36.)
    }
}

impl<T: Styled> Typography for T {}

/// Chromium's styled scrollbar (`::-webkit-scrollbar` in `apps/web/src/index.css`): a 6px thumb
/// with 3px corners, shown whenever the area overflows. Overlay it on the scroll area's parent.
pub fn scrollbar<H: ScrollbarHandle + Clone>(
    id: impl Into<ElementId>,
    handle: &H,
    cx: &App,
) -> Div {
    let (thumb, hover): (Hsla, Hsla) = if cx.theme().is_dark() {
        (white().opacity(0.36), white().opacity(0.45))
    } else {
        (rgb(0xd9d9d9).into(), rgb(0xbfbfbf).into())
    };
    let thumb_style = move |style: ScrollbarThumbStyle, bg: Hsla| {
        style.bg(bg).width(px(6.)).inset(px(0.)).radius(px(3.))
    };
    div().absolute().inset_0().child(
        Scrollbar::vertical(handle)
            .id(id)
            .mode(ScrollbarMode::Always)
            .viewport_from_layout()
            .styles(move |styles| {
                styles
                    .track(|track| track.bg(transparent_black()).width(px(6.)))
                    .thumb(move |style| thumb_style(style, thumb))
                    .thumb_hover(move |style| thumb_style(style, hover))
                    .thumb_active(move |style| thumb_style(style, hover))
            }),
    )
}

/// `ui/kbd.tsx`.
/// `ui/input`'s focus state: `border-ring` and a 3px inset `ring-ring/24` (`shadow-none`
/// otherwise). Frames that hold an editor pass its focus handle so GPUI styles them on focus.
pub fn input_focus_ring<E: InteractiveElement + Styled>(
    frame: E,
    focus: &FocusHandle,
    cx: &App,
) -> E {
    let ring = cx.theme().ring;
    frame.track_focus(focus).focus(move |s| {
        s.border_color(ring).shadow(vec![BoxShadow {
            color: ring.opacity(0.24),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            // GPUI insets from the border box; CSS from inside the 1px border.
            spread_radius: px(4.),
            inset: true,
        }])
    })
}

pub fn kbd(text: impl Into<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .h(px(20.))
        .min_w(px(20.))
        .px_1()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .bg(theme.foreground.opacity(0.07))
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.muted_foreground)
        .child(text.into())
}
