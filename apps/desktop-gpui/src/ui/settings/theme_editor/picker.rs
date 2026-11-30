//! `ui/color-picker.tsx` (`ColorSaturationValuePlane`, `ColorHueSlider`) and the color math
//! `ThemeColorPicker.tsx` uses (`lib/color.ts`).

use gpui_kit::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsv {
    pub h: f32,
    pub s: f32,
    pub v: f32,
}

/// `hexToHsv`.
pub fn hex_to_hsv(hex: &str) -> Hsv {
    let numeric = u32::from_str_radix(hex.trim_start_matches('#').get(..6).unwrap_or("0"), 16)
        .unwrap_or(0);
    let r = ((numeric >> 16) & 255) as f32 / 255.;
    let g = ((numeric >> 8) & 255) as f32 / 255.;
    let b = (numeric & 255) as f32 / 255.;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let mut hue = 0.;
    if delta != 0. {
        hue = if max == r {
            ((g - b) / delta) % 6.
        } else if max == g {
            (b - r) / delta + 2.
        } else {
            (r - g) / delta + 4.
        };
        hue *= 60.;
        if hue < 0. {
            hue += 360.;
        }
    }
    Hsv {
        h: hue,
        s: if max == 0. { 0. } else { delta / max },
        v: max,
    }
}

/// `hsvToHex`.
pub fn hsv_to_hex(hsv: Hsv) -> String {
    let hue = hsv.h.rem_euclid(360.);
    let chroma = hsv.v * hsv.s;
    let x = chroma * (1. - ((hue / 60.) % 2. - 1.).abs());
    let m = hsv.v - chroma;
    let (r, g, b) = match hue {
        h if h < 60. => (chroma, x, 0.),
        h if h < 120. => (x, chroma, 0.),
        h if h < 180. => (0., chroma, x),
        h if h < 240. => (0., x, chroma),
        h if h < 300. => (x, 0., chroma),
        _ => (chroma, 0., x),
    };
    let byte = |c: f32| ((c + m) * 255.).round().clamp(0., 255.) as u8;
    format!("#{:02x}{:02x}{:02x}", byte(r), byte(g), byte(b))
}

/// `hsl(h 100% 50%)`, the plane's base and the hue thumb.
pub fn pure_hue(h: f32) -> Hsla {
    hsla(h.rem_euclid(360.) / 360., 1., 0.5, 1.)
}

/// `themeRgbToHex`: "r, g, b" (commas or spaces, optionally `rgb()`) as hex.
pub fn rgb_text_to_hex(value: &str) -> Option<String> {
    let trimmed = value.trim();
    let inner = trimmed
        .strip_prefix("rgb(")
        .or_else(|| trimmed.strip_prefix("RGB("))
        .map(|rest| rest.trim_end_matches(')'))
        .unwrap_or(trimmed);
    let channels: Vec<&str> = inner
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .collect();
    if channels.len() != 3 {
        return None;
    }
    let mut out = String::from("#");
    for channel in channels {
        let value: u32 = channel.parse().ok()?;
        if value > 255 {
            return None;
        }
        out.push_str(&format!("{value:02x}"));
    }
    Some(out)
}

/// `themeRgbValue`: "r, g, b".
pub fn rgb_text(hex: &str) -> String {
    let numeric = u32::from_str_radix(hex.trim_start_matches('#').get(..6).unwrap_or("0"), 16)
        .unwrap_or(0);
    format!(
        "{}, {}, {}",
        (numeric >> 16) & 255,
        (numeric >> 8) & 255,
        numeric & 255
    )
}

pub fn is_hex6(value: &str) -> bool {
    value.len() == 7
        && value.starts_with('#')
        && value[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// `isShortHexColor`.
pub fn is_short_hex(value: &str) -> bool {
    let value = value.trim();
    (value.len() == 4 || value.len() == 5)
        && value.starts_with('#')
        && value[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// The plane's two gradient layers over its hue: white from the left, black from the bottom.
pub fn plane_layers() -> [Div; 2] {
    [
        div().absolute().inset_0().bg(linear_gradient(
            90.,
            linear_color_stop(white(), 0.),
            linear_color_stop(white().opacity(0.), 1.),
        )),
        div().absolute().inset_0().bg(linear_gradient(
            0.,
            linear_color_stop(black(), 0.),
            linear_color_stop(black().opacity(0.), 1.),
        )),
    ]
}

/// `linear-gradient(to right, #f00, #ff0, #0f0, #0ff, #00f, #f0f, #f00)` as six two-stop runs.
pub fn hue_track() -> Div {
    let stops = [0., 60., 120., 180., 240., 300., 360.];
    div()
        .flex()
        .w_full()
        .h(px(10.))
        .rounded_full()
        .overflow_hidden()
        .children(stops.windows(2).map(|pair| {
            div().flex_1().h_full().bg(linear_gradient(
                90.,
                linear_color_stop(pure_hue(pair[0]), 0.),
                linear_color_stop(pure_hue(pair[1]), 1.),
            ))
        }))
}

/// The SV plane's value for a pointer inside `bounds`.
pub fn plane_at(bounds: Bounds<Pixels>, position: Point<Pixels>, hue: f32) -> Hsv {
    let width = f32::from(bounds.size.width).max(1.);
    let height = f32::from(bounds.size.height).max(1.);
    let x = (f32::from(position.x - bounds.origin.x) / width).clamp(0., 1.);
    let y = (f32::from(position.y - bounds.origin.y) / height).clamp(0., 1.);
    Hsv {
        h: hue,
        s: x,
        v: 1. - y,
    }
}

/// The hue for a pointer over the slider.
pub fn hue_at(bounds: Bounds<Pixels>, position: Point<Pixels>) -> f32 {
    let width = f32::from(bounds.size.width).max(1.);
    (f32::from(position.x - bounds.origin.x) / width).clamp(0., 1.) * 360.
}

#[cfg(test)]
mod tests {
    use super::{Hsv, hex_to_hsv, hsv_to_hex, is_short_hex, rgb_text, rgb_text_to_hex};

    #[test]
    fn hsv_round_trips_hex() {
        for hex in ["#1b4ed8", "#ffffff", "#000000", "#ff8000", "#12ab34"] {
            assert_eq!(hsv_to_hex(hex_to_hsv(hex)), hex);
        }
        assert_eq!(
            hsv_to_hex(Hsv {
                h: 120.,
                s: 1.,
                v: 1.
            }),
            "#00ff00"
        );
    }

    #[test]
    fn rgb_text_parses_like_the_picker() {
        assert_eq!(rgb_text_to_hex("27, 78, 216").as_deref(), Some("#1b4ed8"));
        assert_eq!(rgb_text_to_hex("rgb(27 78 216)").as_deref(), Some("#1b4ed8"));
        assert_eq!(rgb_text_to_hex("27, 78"), None);
        assert_eq!(rgb_text_to_hex("300, 0, 0"), None);
        assert_eq!(rgb_text("#1b4ed8"), "27, 78, 216");
        assert!(is_short_hex("#fff") && !is_short_hex("#ffffff"));
    }
}
