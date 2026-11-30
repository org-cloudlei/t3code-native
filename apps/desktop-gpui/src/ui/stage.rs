//! The sidebar's release-stage artwork (`SidebarStageBackdrop.tsx`): blueprint paper on dev
//! builds, a night sky on nightly servers. The SVG is built with the theme's `--stage-art-*`
//! pigments resolved to sRGB, and the `sidebar-stage-backdrop` fade is baked in, so it renders
//! as one image.

use crate::theme::color::{Color, Oklch};
use crate::theme::{ArtKey, StageArt};
use gpui_kit::*;
use std::fmt::Write;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Stage {
    Dev,
    Nightly,
}

/// `resolveServerBackedAppStageLabel` + `resolveSidebarStageBackdropVariant` for the default
/// `artwork` mode: a nightly server wins, else the client's own channel.
pub fn stage(server_version: Option<&str>) -> Option<Stage> {
    if server_version.is_some_and(is_nightly) {
        return Some(Stage::Nightly);
    }
    cfg!(debug_assertions).then_some(Stage::Dev)
}

/// `NIGHTLY_SERVER_VERSION_PATTERN`: `^[^-+]+-(?:nightly|preview)\.\d{8}\.\d+$`.
fn is_nightly(version: &str) -> bool {
    let Some((base, rest)) = version.split_once('-') else {
        return false;
    };
    if base.is_empty() || base.contains('+') {
        return false;
    }
    let Some(rest) = rest
        .strip_prefix("nightly.")
        .or_else(|| rest.strip_prefix("preview."))
    else {
        return false;
    };
    let Some((date, build)) = rest.split_once('.') else {
        return false;
    };
    date.len() == 8
        && date.bytes().all(|b| b.is_ascii_digit())
        && !build.is_empty()
        && build.bytes().all(|b| b.is_ascii_digit())
}

fn oklch(color: Oklch) -> String {
    Color::opaque(color).hex()
}

fn hex(color: Hsla) -> String {
    let rgba = color.to_rgb();
    format!(
        "#{:02x}{:02x}{:02x}",
        (rgba.r * 255.).round() as u8,
        (rgba.g * 255.).round() as u8,
        (rgba.b * 255.).round() as u8
    )
}

/// The fade over the art's lower half (`::after`) and the mask that dissolves it into the sidebar.
fn fade(fade: &str) -> String {
    let stops = [
        (0., 0.),
        (0.28, 0.),
        (0.40, 0.10),
        (0.52, 0.30),
        (0.64, 0.58),
        (0.75, 0.82),
        (0.85, 0.96),
        (0.93, 1.),
    ];
    let mut out = String::from(r#"<linearGradient id="fade" x1="0" y1="0" x2="0" y2="1">"#);
    for (offset, opacity) in stops {
        let _ = write!(
            out,
            r#"<stop offset="{offset}" stop-color="{fade}" stop-opacity="{opacity}"/>"#
        );
    }
    out.push_str(
        r#"</linearGradient><linearGradient id="mask-fill" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="white"/><stop offset="0.55" stop-color="white"/><stop offset="0.92" stop-color="white" stop-opacity="0"/></linearGradient><mask id="mask" maskUnits="userSpaceOnUse" x="0" y="0" width="100%" height="96"><rect width="100%" height="96" fill="url(#mask-fill)"/></mask>"#,
    );
    out
}

fn dev(art: &StageArt) -> (String, String) {
    let top = oklch(art.top);
    let mid = oklch(art.mid);
    let bottom = oklch(art.bottom);
    let highlight = oklch(art.highlight);
    let secondary = oklch(art.secondary);
    let tertiary = oklch(art.tertiary);
    let line = oklch(art.line);
    let celeste_highlight = oklch(art.celeste_highlight);
    let celeste_secondary = oklch(art.celeste_secondary);
    let violet_highlight = oklch(art.violet_highlight);
    let grid = oklch(art.grid_line);
    let defs = format!(
        r##"<linearGradient id="paper" x1="60" y1="0" x2="220" y2="96" gradientUnits="userSpaceOnUse" spreadMethod="reflect"><stop stop-color="{bottom}"/><stop offset="0.5" stop-color="{mid}"/><stop offset="1" stop-color="{top}"/></linearGradient>
<radialGradient id="glow" cx="0" cy="0" r="1" gradientTransform="translate(216 14) rotate(137) scale(120 84)" gradientUnits="userSpaceOnUse"><stop stop-color="{highlight}" stop-opacity="0.4"/><stop offset="0.52" stop-color="{secondary}" stop-opacity="0.16"/><stop offset="1" stop-color="{bottom}" stop-opacity="0"/></radialGradient>
<radialGradient id="celeste" cx="0" cy="0" r="1" gradientTransform="translate(474 44) rotate(166) scale(156 92)" gradientUnits="userSpaceOnUse"><stop stop-color="{celeste_highlight}" stop-opacity="0.34"/><stop offset="0.5" stop-color="{celeste_secondary}" stop-opacity="0.18"/><stop offset="1" stop-color="{bottom}" stop-opacity="0"/></radialGradient>
<radialGradient id="violet" cx="0" cy="0" r="1" gradientTransform="translate(704 18) rotate(145) scale(132 88)" gradientUnits="userSpaceOnUse"><stop stop-color="{violet_highlight}" stop-opacity="0.3"/><stop offset="0.52" stop-color="{tertiary}" stop-opacity="0.14"/><stop offset="1" stop-color="{bottom}" stop-opacity="0"/></radialGradient>
<pattern id="minor" width="8" height="8" patternUnits="userSpaceOnUse"><path d="M8 0H0V8" stroke="{grid}" stroke-opacity="0.14" stroke-width="0.5"/></pattern>
<pattern id="major" width="32" height="32" patternUnits="userSpaceOnUse"><path d="M32 0H0V32" stroke="{grid}" stroke-opacity="0.26" stroke-width="0.6"/></pattern>
<pattern id="ruler" width="32" height="6" patternUnits="userSpaceOnUse"><path d="M4 0V2.5M12 0V2.5M20 0V4M28 0V2.5" stroke="{line}" stroke-opacity="0.5" stroke-width="0.5"/></pattern>
<pattern id="glows" width="768" height="96" patternUnits="userSpaceOnUse"><rect width="768" height="96" fill="url(#glow)"/><rect width="768" height="96" fill="url(#celeste)"/><rect width="768" height="96" fill="url(#violet)"/></pattern>
<pattern id="notes" width="768" height="96" patternUnits="userSpaceOnUse"><g stroke="{line}" stroke-linecap="round" stroke-opacity="0.6" stroke-width="0.7"><path d="M180 64H264" stroke-dasharray="5 4"/><path d="M180 61V67M264 61V67"/><path d="M276 10V44" stroke-dasharray="4 4" stroke-opacity="0.5"/><path d="M273 10H279M273 44H279" stroke-opacity="0.5"/><path d="M348 30H428" stroke-dasharray="3.5 5" stroke-opacity="0.5"/><path d="M348 27V33M428 27V33" stroke-opacity="0.5"/><path d="M512 48V80" stroke-dasharray="5 3" stroke-opacity="0.45"/><path d="M509 48H515M509 80H515" stroke-opacity="0.45"/><path d="M590 70H724" stroke-dasharray="7 4" stroke-opacity="0.55"/><path d="M590 67V73M724 67V73" stroke-opacity="0.55"/></g><g stroke="{line}" stroke-linecap="round" stroke-opacity="0.55" stroke-width="0.6"><path d="M34 60L38 64M38 60L34 64"/><path d="M228 26H234M231 23V29"/><path d="M143 51H149M146 48V54"/><path d="M316 16L322 22M322 16L316 22"/><path d="M468 70H476M472 66V74"/><path d="M558 28L564 34M564 28L558 34"/><path d="M742 44H750M746 40V48"/></g><g stroke="{line}" stroke-opacity="0.35" stroke-width="0.6"><circle cx="196" cy="38" r="13" stroke-dasharray="3.5 4"/><path d="M196 33V43M191 38H201" stroke-opacity="0.6" stroke-width="0.4"/><circle cx="414" cy="64" r="10" stroke-dasharray="2.5 3.5"/><path d="M414 60V68M410 64H418" stroke-opacity="0.6" stroke-width="0.4"/><circle cx="648" cy="32" r="15" stroke-dasharray="4 5"/><path d="M648 26V38M642 32H654" stroke-opacity="0.6" stroke-width="0.4"/></g></pattern>"##
    );
    let body = r#"<rect width="100%" height="96" fill="url(#paper)"/><rect width="100%" height="96" fill="url(#glows)"/><rect width="100%" height="96" fill="url(#minor)"/><rect width="100%" height="96" fill="url(#major)"/><rect width="100%" height="6" fill="url(#ruler)"/><rect width="100%" height="96" fill="url(#notes)"/>"#;
    (defs, body.to_owned())
}

const STARS: [(f32, f32, f32, f32); 16] = [
    (14., 10., 0.6, 0.85),
    (38., 22., 0.4, 0.55),
    (58., 8., 0.5, 0.7),
    (84., 16., 0.4, 0.5),
    (104., 7., 0.6, 0.8),
    (126., 20., 0.4, 0.55),
    (148., 11., 0.5, 0.7),
    (170., 24., 0.4, 0.5),
    (192., 9., 0.6, 0.8),
    (214., 18., 0.4, 0.55),
    (236., 8., 0.5, 0.7),
    (258., 20., 0.45, 0.6),
    (278., 11., 0.55, 0.75),
    (26., 34., 0.4, 0.45),
    (118., 34., 0.4, 0.45),
    (202., 32., 0.4, 0.5),
];

fn nightly(art: &StageArt) -> (String, String) {
    let top = oklch(art.night_top);
    let mid = oklch(art.night_mid);
    let bottom = oklch(art.night_bottom);
    let highlight = oklch(art.night_highlight);
    let secondary = oklch(art.night_secondary);
    let tertiary = oklch(art.night_tertiary);
    let line = oklch(art.night_line);
    let glow_highlight = oklch(art.night_glow_highlight);
    let glow_secondary = oklch(art.night_glow_secondary);
    let sparkle = oklch(art.night_sparkle);
    let mut stars = String::new();
    for (cx, cy, r, opacity) in STARS {
        let _ = write!(
            stars,
            r#"<circle cx="{cx}" cy="{cy}" r="{r}" fill-opacity="{opacity}"/>"#
        );
    }
    let mut sparkles = String::new();
    for (x, y) in [(70., 28.), (160., 36.), (246., 26.)] {
        let _ = write!(
            sparkles,
            r#"<path d="M{} {y}H{}"/><path d="M{x} {}V{}"/>"#,
            x - 1.5,
            x + 1.5,
            y - 1.5,
            y + 1.5
        );
    }
    let defs = format!(
        r##"<linearGradient id="sky" x1="24" y1="0" x2="264" y2="96" gradientUnits="userSpaceOnUse" spreadMethod="reflect"><stop stop-color="{bottom}"/><stop offset="0.5" stop-color="{mid}"/><stop offset="1" stop-color="{top}"/></linearGradient>
<radialGradient id="glow" cx="0" cy="0" r="1" gradientTransform="translate(216 18) rotate(137) scale(120 84)" gradientUnits="userSpaceOnUse"><stop stop-color="{glow_highlight}" stop-opacity="0.4"/><stop offset="0.5" stop-color="{glow_secondary}" stop-opacity="0.16"/><stop offset="1" stop-color="{bottom}" stop-opacity="0"/></radialGradient>
<linearGradient id="cloud" x1="0" y1="60" x2="288" y2="96" gradientUnits="userSpaceOnUse"><stop stop-color="{highlight}" stop-opacity="0.5"/><stop offset="0.52" stop-color="{secondary}" stop-opacity="0.62"/><stop offset="1" stop-color="{tertiary}" stop-opacity="0.5"/></linearGradient>
<filter id="soft" x="-24" y="-24" width="336" height="144" filterUnits="userSpaceOnUse"><feGaussianBlur stdDeviation="4"/></filter>
<pattern id="stars" width="288" height="96" patternUnits="userSpaceOnUse"><g fill="{line}">{stars}</g><g stroke="{sparkle}" stroke-linecap="round" stroke-opacity="0.7" stroke-width="0.6">{sparkles}</g></pattern>
<pattern id="glows" width="640" height="96" patternUnits="userSpaceOnUse"><rect width="640" height="96" fill="url(#glow)"/></pattern>"##
    );
    let body = r#"<rect width="100%" height="96" fill="url(#sky)"/><rect width="100%" height="96" fill="url(#glows)"/><rect width="100%" height="96" fill="url(#stars)"/><g filter="url(#soft)"><path d="M-12 88C-12 74 0 63 14 63C18 50 30 41 44 41C58 41 70 49 74 62C79 57 86 54 94 54C110 54 123 66 124 82C132 83 138 88 141 96H-12V88Z" fill="url(#cloud)"/></g><g filter="url(#soft)"><path d="M150 96C151 84 161 75 173 75C176 64 186 57 198 57C210 57 220 64 223 75C231 75 238 80 241 87C250 87 257 91 260 96H150Z" fill="url(#cloud)" fill-opacity="0.8"/></g>"#;
    (defs, body.to_owned())
}

/// The art for a `width`-wide, 80px-tall backdrop (`h-20`). `xMinYMin slice` scales the
/// 96-unit-tall art to 80px, so `width` px spans `width * 1.2` units.
pub fn image(stage: Stage, art: &StageArt, width: f32, fade_color: Hsla) -> Arc<Image> {
    let (defs, body) = match stage {
        Stage::Dev => dev(art),
        Stage::Nightly => nightly(art),
    };
    let units = (width * 1.2).ceil();
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="80" viewBox="0 0 {units} 96" preserveAspectRatio="xMinYMin slice" fill="none"><defs>{defs}{}</defs><g mask="url(#mask)">{body}<rect width="100%" height="96" fill="url(#fade)"/></g></svg>"#,
        fade(&hex(fade_color))
    );
    Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
}

/// `StageBackdropButtonArt`: the same art behind the 32px send button, cropped at the compact
/// offset and clipped to the circle here because GPUI clips only rectangles.
pub fn button_image(stage: Stage, art: &StageArt) -> Arc<Image> {
    let (defs, body) = match stage {
        Stage::Dev => dev(art),
        Stage::Nightly => nightly(art),
    };
    let x = match stage {
        Stage::Dev => 64,
        Stage::Nightly => 96,
    };
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32" viewBox="{x} 0 8192 96" preserveAspectRatio="xMinYMin slice" fill="none"><defs>{defs}<clipPath id="disc" clipPathUnits="userSpaceOnUse"><circle cx="{}" cy="48" r="48"/></clipPath></defs><g clip-path="url(#disc)">{body}</g></svg>"#,
        x + 48
    );
    Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
}

/// What a cached piece of stage art was built for.
pub type CacheKey = (Stage, ArtKey);

/// The stage art to draw now: the release stage, the theme's pigments, and the key a cached
/// image of them goes stale by. `None` when this build has no stage or the palette hides art.
pub fn current(server_version: Option<&str>, cx: &App) -> Option<(CacheKey, StageArt)> {
    // `environmentIdentificationMode`: the channel's artwork, a fixed one, or none. The
    // version pill is not drawn natively, so it shows nothing either.
    let mode = crate::state::Stores::get(cx)
        .prefs
        .read(cx)
        .prefs
        .client
        .get("environmentIdentificationMode")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let stage = match mode.as_deref() {
        Some("nightly-artwork") => Stage::Nightly,
        Some("dev-artwork") => Stage::Dev,
        Some("pill" | "none") => return None,
        _ => stage(server_version)?,
    };
    let applied = crate::theme::applied(cx);
    let art = applied.art?;
    Some(((stage, applied.art_key()), art))
}

#[cfg(test)]
mod tests {
    use super::{Stage, button_image, image, is_nightly};
    use crate::theme::palette::{self, Appearance};
    use gpui_kit::SvgRenderer;

    /// Pixels of the dev blueprint in `ref/thread-<theme>-<mode>.png` (Electron, 1100x780): the
    /// sidebar art clear of the header controls, and the (disabled) send button's disc.
    #[test]
    fn themed_artwork_paints_like_electron() {
        let cases = [
            (
                None,
                false,
                [0x71c0fe, 0x85c4fb, 0x637cdf, 0xf0f5f9, 0xf9f8f9],
                [0x6d91ea, 0x7eaffa, 0x739df1],
            ),
            (
                None,
                true,
                [0x5692d9, 0x285290, 0x0f1a4e, 0x05090d, 0x040304],
                [0x12245a, 0x1a3a75, 0x152c65],
            ),
            (
                Some("t3-chat"),
                false,
                [0xf08cbf, 0xe894c3, 0xa15f89, 0xf0daef, 0xf1e0f3],
                [0xb8729a, 0xdd85b2, 0xc778a3],
            ),
            (
                Some("t3-chat"),
                true,
                [0xb65d8d, 0x75325a, 0x33132a, 0x1e131d, 0x19121a],
                [0x3f1935, 0x5a2347, 0x491c3c],
            ),
            (
                Some("grove"),
                false,
                [0x78c79b, 0x82c3a0, 0x5e8472, 0xdae9e1, 0xe2ebe6],
                [0x699580, 0x76b194, 0x6da087],
            ),
            (
                Some("grove"),
                true,
                [0x5ba079, 0x376f50, 0x1b3a2b, 0x243c2f, 0x24382e],
                [0x214132, 0x2b5641, 0x254938],
            ),
            (
                Some("ocean"),
                false,
                [0x7fc5e1, 0x89c3de, 0x5e85a6, 0xdce7ef, 0xe4eaf1],
                [0x6b95b5, 0x79aed1, 0x6f9ec1],
            ),
            (
                Some("ocean"),
                true,
                [0x5a98b8, 0x366785, 0x1b3249, 0x203342, 0x212f3e],
                [0x203b52, 0x2a506b, 0x24435c],
            ),
        ];
        let renderer = SvgRenderer::new(std::sync::Arc::new(()));
        let render = |image: &gpui_kit::Image| {
            image
                .to_image_data(renderer.clone())
                .expect("the art renders")
        };
        let pixel = |render: &gpui_kit::RenderImage, x: usize, y: usize, under: [f64; 3]| {
            let bytes = render.as_bytes(0).unwrap();
            let width = render.size(0).width.0 as usize;
            // GPUI rasterizes SVGs at twice their size, as straight BGRA.
            let at = ((2 * y) * width + 2 * x) * 4;
            let alpha = bytes[at + 3] as f64 / 255.;
            [2, 1, 0].map(|i| bytes[at + i] as f64 * alpha + under[2 - i] * (1. - alpha))
        };
        let close = |got: [f64; 3], want: u32, tolerance: f64| {
            let want = [(want >> 16) & 0xff, (want >> 8) & 0xff, want & 0xff].map(|v| v as f64);
            (0..3).all(|i| (got[i] - want[i]).abs() <= tolerance)
        };
        for (id, dark, sidebar, button) in cases {
            let definition = id.map(|id| palette::find(&[], id).unwrap());
            let appearance = Appearance::of(dark);
            let art = palette::stage_art(definition, appearance).unwrap();
            let tokens = palette::tokens(definition, appearance);
            let fade = tokens.app_sidebar.stage_fade;
            let under = |css: crate::theme::color::Css| [css.r, css.g, css.b].map(|v| v * 255.);
            let backdrop = render(&image(Stage::Dev, &art, 1024., fade.hsla()));
            let points = [(200, 20), (230, 40), (20, 42), (150, 62), (120, 74)];
            for ((x, y), want) in points.into_iter().zip(sidebar) {
                let got = pixel(&backdrop, x, y, under(tokens.app_sidebar.bg));
                // The sidebar's grain adds a few levels of noise over the art.
                assert!(
                    close(got, want, 10.),
                    "{id:?} dark={dark} sidebar ({x},{y}): {got:?} vs {want:06x}"
                );
            }
            // The empty composer's send button is disabled: the disc at 64% over the composer.
            let composer = under(
                tokens
                    .composer_glass
                    .with_alpha(0.8)
                    .over(tokens.background),
            );
            let disc = render(&button_image(Stage::Dev, &art));
            for ((x, y), want) in [(7, 7), (23, 23), (7, 23)].into_iter().zip(button) {
                let art = pixel(&disc, x, y, composer);
                let got = [0, 1, 2].map(|i| art[i] * 0.64 + composer[i] * 0.36);
                assert!(
                    close(got, want, 10.),
                    "{id:?} dark={dark} button ({x},{y}): {got:?} vs {want:06x}"
                );
            }
        }
    }

    #[test]
    fn nightly_versions_follow_the_web_pattern() {
        assert!(is_nightly("0.1.13-nightly.20261130.4"));
        assert!(is_nightly("1.0.0-preview.20260101.12"));
        assert!(!is_nightly("0.1.13"));
        assert!(!is_nightly("0.1.13-nightly.2026113.4"));
        assert!(!is_nightly("0.1.13-beta.20261130.4"));
        assert!(!is_nightly("0.1.13+x-nightly.20261130.4"));
    }
}
