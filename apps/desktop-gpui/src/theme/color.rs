//! The color math behind the web's palettes: `themePalette.ts` (its OKLCH conversion, gamut
//! search, contrast solves and mixes), and CSS `color-mix()` and `oklch()` as Chromium computes
//! and paints them.

use gpui_kit::{Hsla, Rgba};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklch {
    pub l: f64,
    pub c: f64,
    pub h: f64,
}

/// A parsed CSS color (`ParsedThemeColor`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub oklch: Oklch,
    pub alpha: f64,
}

/// `ThemeRgbColor`: 0–255 channels, unrounded while the solver works.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgb {
    pub r: f64,
    pub g: f64,
    pub b: f64,
}

/// A CSS color as `color-mix()` sees it: gamma-encoded sRGB channels (0–1, unclamped, as
/// Chromium keeps them through a mix) and alpha.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Css {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

pub const WHITE: Rgb = Rgb {
    r: 255.,
    g: 255.,
    b: 255.,
};
pub const BLACK: Rgb = Rgb {
    r: 0.,
    g: 0.,
    b: 0.,
};

fn srgb_to_linear(c: f64) -> f64 {
    let (sign, a) = (c.signum(), c.abs());
    if a <= 0.04045 {
        c / 12.92
    } else {
        sign * ((a + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f64) -> f64 {
    let (sign, a) = (c.signum(), c.abs());
    if a <= 0.0031308 {
        12.92 * c
    } else {
        sign * (1.055 * a.powf(1. / 2.4) - 0.055)
    }
}

fn oklab_to_linear([l, a, b]: [f64; 3]) -> [f64; 3] {
    let l_ = (l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m_ = (l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s_ = (l - 0.0894841775 * a - 1.291485548 * b).powi(3);
    [
        4.0767416621 * l_ - 3.3077115913 * m_ + 0.2309699292 * s_,
        -1.2684380046 * l_ + 2.6097574011 * m_ - 0.3413193965 * s_,
        -0.0041960863 * l_ - 0.7034186147 * m_ + 1.707614701 * s_,
    ]
}

fn linear_to_oklab([r, g, b]: [f64; 3]) -> [f64; 3] {
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    [
        0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
    ]
}

impl Oklch {
    pub const fn new(l: f64, c: f64, h: f64) -> Self {
        Self { l, c, h }
    }

    fn lab(self) -> [f64; 3] {
        let h = self.h.to_radians();
        [self.l, self.c * h.cos(), self.c * h.sin()]
    }

    fn from_lab([l, a, b]: [f64; 3]) -> Self {
        Self {
            l,
            c: a.hypot(b),
            h: b.atan2(a).to_degrees(),
        }
    }

    /// `oklchToRgbUnclamped`: linear sRGB.
    fn linear(self) -> [f64; 3] {
        oklab_to_linear(self.lab())
    }

    /// `formatOklchThemeColor` read back: the precision a stored theme color keeps.
    pub fn canonical(self) -> Self {
        let round = |v: f64, digits: i32| {
            let scale = 10f64.powi(digits);
            let rounded = (v * scale).round() / scale;
            if rounded == 0. { 0. } else { rounded }
        };
        let h = if self.c < 0.0000005 {
            0.
        } else {
            self.h.rem_euclid(360.)
        };
        Self {
            l: round(self.l, 6),
            c: round(self.c, 6),
            h: round(h, 3),
        }
    }
}

impl Color {
    pub const fn opaque(oklch: Oklch) -> Self {
        Self { oklch, alpha: 1. }
    }

    pub fn canonical(self) -> Self {
        Self {
            oklch: self.oklch.canonical(),
            alpha: (self.alpha * 10_000.).round() / 10_000.,
        }
    }

    /// The color for `color-mix()`, unmapped.
    pub fn css(self) -> Css {
        let [r, g, b] = self.oklch.linear().map(linear_to_srgb);
        Css {
            r,
            g,
            b,
            a: self.alpha,
        }
    }

    /// The color Chromium paints for this `oklch()` value: converted, then clipped to sRGB per
    /// channel (measured: Tailwind's out-of-gamut amber-400 paints #ffb900 in Electron, where
    /// CSS Color 4 chroma reduction would give #ffba00).
    pub fn painted(self) -> Css {
        let css = self.css();
        Css {
            r: css.r.clamp(0., 1.),
            g: css.g.clamp(0., 1.),
            b: css.b.clamp(0., 1.),
            a: css.a,
        }
    }

    /// The SVG hex for the painted color (opaque).
    pub fn hex(self) -> String {
        self.painted().hex()
    }
}

/// An `oklch()` as Chromium paints it, as SVG hex.
#[cfg(test)]
pub fn oklch_hex(l: f64, c: f64, h: f64) -> String {
    Color::opaque(Oklch::new(l, c, h)).hex()
}

impl Css {
    pub const TRANSPARENT: Css = Css {
        r: 0.,
        g: 0.,
        b: 0.,
        a: 0.,
    };

    pub fn from_hex(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xff) as f64 / 255.,
            g: ((hex >> 8) & 0xff) as f64 / 255.,
            b: (hex & 0xff) as f64 / 255.,
            a: 1.,
        }
    }

    pub fn white(alpha: f64) -> Self {
        Self {
            a: alpha,
            ..Self::from_hex(0xffffff)
        }
    }

    pub fn black(alpha: f64) -> Self {
        Self {
            a: alpha,
            ..Self::from_hex(0)
        }
    }

    pub fn with_alpha(self, a: f64) -> Self {
        Self { a, ..self }
    }

    /// The 8-bit channels Chromium paints (clamped).
    fn bytes(self) -> [u8; 3] {
        [self.r, self.g, self.b].map(|v| (v.clamp(0., 1.) * 255.).round() as u8)
    }

    pub fn hsla(self) -> Hsla {
        let [r, g, b] = self.bytes();
        Rgba {
            r: r as f32 / 255.,
            g: g as f32 / 255.,
            b: b as f32 / 255.,
            a: self.a.clamp(0., 1.) as f32,
        }
        .into()
    }

    pub fn hex(self) -> String {
        let [r, g, b] = self.bytes();
        format!("#{r:02x}{g:02x}{b:02x}")
    }

    /// Source-over onto an opaque `base`, as a translucent fill paints: both are 8-bit by then.
    pub fn over(self, base: Css) -> Css {
        let a = self.a;
        let q = |v: f64| (v.clamp(0., 1.) * 255.).round() / 255.;
        Css {
            r: q(self.r) * a + q(base.r) * (1. - a),
            g: q(self.g) * a + q(base.g) * (1. - a),
            b: q(self.b) * a + q(base.b) * (1. - a),
            a: 1.,
        }
    }

    fn oklab(self) -> [f64; 3] {
        linear_to_oklab([self.r, self.g, self.b].map(srgb_to_linear))
    }

    fn from_oklab(lab: [f64; 3], a: f64) -> Self {
        let [r, g, b] = oklab_to_linear(lab).map(linear_to_srgb);
        Self { r, g, b, a }
    }
}

/// `color-mix(in srgb, a p, b)`, premultiplied as CSS interpolates.
pub fn mix_srgb(a: Css, p: f64, b: Css) -> Css {
    let alpha = a.a * p + b.a * (1. - p);
    if alpha <= 0. {
        return Css::TRANSPARENT;
    }
    let channel = |x: f64, y: f64| (x * a.a * p + y * b.a * (1. - p)) / alpha;
    Css {
        r: channel(a.r, b.r),
        g: channel(a.g, b.g),
        b: channel(a.b, b.b),
        a: alpha,
    }
}

/// `color-mix(in oklab, a p, b)`.
pub fn mix_oklab(a: Css, p: f64, b: Css) -> Css {
    let alpha = a.a * p + b.a * (1. - p);
    if alpha <= 0. {
        return Css::TRANSPARENT;
    }
    let (la, lb) = (a.oklab(), b.oklab());
    let lab = [0, 1, 2].map(|i| (la[i] * a.a * p + lb[i] * b.a * (1. - p)) / alpha);
    Css::from_oklab(lab, alpha)
}

/// `color-mix(in oklch, a p, b)` for opaque colors: the shorter hue arc.
pub fn mix_oklch(a: Oklch, p: f64, b: Oklch) -> Oklch {
    let mut delta = b.h - a.h;
    if delta > 180. {
        delta -= 360.;
    } else if delta < -180. {
        delta += 360.;
    }
    Oklch {
        l: a.l * p + b.l * (1. - p),
        c: a.c * p + b.c * (1. - p),
        h: (a.h + delta * (1. - p)).rem_euclid(360.),
    }
}

// --- `themePalette.ts` ---

pub fn rgb_to_oklch(color: Rgb) -> Oklch {
    let linear = [color.r, color.g, color.b].map(|c| srgb_to_linear(c / 255.));
    Oklch::from_lab(linear_to_oklab(linear))
}

/// `mapThemeOklchToSrgbGamut`: the generator's chroma search (tolerant to 1e-4 per channel).
pub fn map_gamut(color: Oklch) -> Oklch {
    let in_gamut = |c: f64| {
        Oklch { c, ..color }
            .linear()
            .iter()
            .all(|v| (-0.0001..=1.0001).contains(v))
    };
    if in_gamut(color.c) {
        return color;
    }
    let (mut low, mut high) = (0., color.c);
    let resolution = 0.000001f64;
    let steps = ((color.c.max(resolution).log2() - resolution.log2()).ceil() as i64).max(1);
    for _ in 0..steps {
        let mid = (low + high) / 2.;
        if in_gamut(mid) {
            low = mid;
        } else {
            high = mid;
        }
    }
    Oklch { c: low, ..color }
}

/// `themeOklchToRgb`.
pub fn oklch_to_rgb(color: Oklch, round: bool) -> Rgb {
    let [r, g, b] = map_gamut(color).linear().map(|c| {
        let v = linear_to_srgb(c).clamp(0., 1.) * 255.;
        if round { v.round() } else { v }
    });
    Rgb { r, g, b }
}

/// `themeOklchToThemeColor`.
pub fn oklch_color(color: Oklch) -> Color {
    Color::opaque(map_gamut(color).canonical())
}

/// `themeRgbToThemeColor`.
pub fn rgb_color(color: Rgb) -> Color {
    Color::opaque(rgb_to_oklch(color).canonical())
}

pub fn mix_rgb(base: Rgb, overlay: Rgb, amount: f64) -> Rgb {
    Rgb {
        r: base.r + (overlay.r - base.r) * amount,
        g: base.g + (overlay.g - base.g) * amount,
        b: base.b + (overlay.b - base.b) * amount,
    }
}

/// `themeRelativeLuminance` (WCAG 2's 0.03928 threshold).
pub fn luminance(color: Rgb) -> f64 {
    let linearize = |c: f64| {
        let n = c / 255.;
        if n <= 0.03928 {
            n / 12.92
        } else {
            ((n + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linearize(color.r) + 0.7152 * linearize(color.g) + 0.0722 * linearize(color.b)
}

/// At luminance 0.179, black and white text have equal contrast.
pub fn is_dark(color: Rgb) -> bool {
    luminance(color) < 0.179
}

pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// `solveOklchLightness`: moves only the lightness until `base` reaches `min` on every surface.
pub fn solve_lightness(base: Oklch, against: &[Rgb], min: f64, lighter: bool) -> Oklch {
    let contrast_of = |color: Oklch| {
        let rgb = oklch_to_rgb(color, true);
        against
            .iter()
            .map(|surface| contrast(rgb, *surface))
            .fold(f64::INFINITY, f64::min)
    };
    if contrast_of(base) >= min {
        return base;
    }
    let (mut low, mut high) = if lighter { (base.l, 1.) } else { (0., base.l) };
    for _ in 0..18 {
        let mid = (low + high) / 2.;
        let reaches = contrast_of(Oklch { l: mid, ..base }) >= min;
        if reaches == lighter {
            high = mid;
        } else {
            low = mid;
        }
    }
    Oklch {
        l: if lighter { high } else { low },
        ..base
    }
}

const LIGHT_FOREGROUND: Rgb = Rgb {
    r: 255.,
    g: 250.,
    b: 255.,
};
const DARK_FOREGROUND: Rgb = Rgb {
    r: 36.,
    g: 21.,
    b: 35.,
};

/// `readableThemeForeground`.
pub fn readable_foreground(background: Rgb) -> Rgb {
    let light = contrast(background, LIGHT_FOREGROUND);
    let dark = contrast(background, DARK_FOREGROUND);
    if light.max(dark) >= 4.5 {
        return if light >= dark {
            LIGHT_FOREGROUND
        } else {
            DARK_FOREGROUND
        };
    }
    if contrast(background, WHITE) >= contrast(background, BLACK) {
        WHITE
    } else {
        BLACK
    }
}

/// `readableThemeText`: `foreground` softened toward `background` while it stays readable.
pub fn readable_text(background: Rgb, foreground: Rgb, amount: f64, min: f64) -> Rgb {
    let softened = mix_rgb(foreground, background, amount);
    if contrast(softened, background) >= min {
        return softened;
    }
    let mut readable = foreground;
    let (mut lower, mut upper) = (0., amount);
    for _ in 0..12 {
        let candidate_amount = (lower + upper) / 2.;
        let candidate = mix_rgb(foreground, background, candidate_amount);
        if contrast(candidate, background) >= min {
            readable = candidate;
            lower = candidate_amount;
        } else {
            upper = candidate_amount;
        }
    }
    readable
}

/// `standardMutedThemeText`.
pub fn standard_muted_text(background: Rgb, foreground: Rgb) -> Rgb {
    let target = if is_dark(background) { 5.082 } else { 4.705 };
    readable_text(background, foreground, 1., target)
}

// --- Parsing (`parse` from culori for the forms theme files use) ---

fn number(token: &str) -> Option<f64> {
    token.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

/// A component that may be a percentage of `percent_of`, or `none` (zero).
fn component(token: &str, percent_of: f64) -> Option<f64> {
    let token = token.trim();
    if token.eq_ignore_ascii_case("none") {
        return Some(0.);
    }
    match token.strip_suffix('%') {
        Some(p) => number(p).map(|v| v / 100. * percent_of),
        None => number(token),
    }
}

fn hue(token: &str) -> Option<f64> {
    let token = token.trim().to_ascii_lowercase();
    if token == "none" {
        return Some(0.);
    }
    for (unit, scale) in [
        ("deg", 1.),
        ("grad", 0.9),
        ("rad", 180. / std::f64::consts::PI),
        ("turn", 360.),
    ] {
        if let Some(v) = token.strip_suffix(unit) {
            return number(v).map(|v| v * scale);
        }
    }
    number(&token)
}

/// `name(a b c / alpha)` or the legacy comma form, split into components and alpha.
fn function_args(body: &str) -> Option<(Vec<&str>, Option<&str>)> {
    let (main, alpha) = match body.split_once('/') {
        Some((main, alpha)) => (main, Some(alpha.trim())),
        None => (body, None),
    };
    let mut parts: Vec<&str> = if main.contains(',') {
        main.split(',').map(str::trim).collect()
    } else {
        main.split_whitespace().collect()
    };
    let mut alpha = alpha;
    if parts.len() == 4 && alpha.is_none() {
        alpha = parts.pop();
    }
    (parts.len() == 3).then_some((parts, alpha))
}

fn parse_alpha(token: Option<&str>) -> Option<f64> {
    match token {
        None => Some(1.),
        Some(t) => component(t, 1.),
    }
}

fn hex_color(hex: &str) -> Option<Css> {
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let digits: Vec<u32> = hex.chars().map(|c| c.to_digit(16).unwrap()).collect();
    let (rgb, alpha) = match digits.len() {
        3 | 4 => (
            [digits[0] * 17, digits[1] * 17, digits[2] * 17],
            digits.get(3).map(|a| a * 17),
        ),
        6 | 8 => (
            [
                digits[0] * 16 + digits[1],
                digits[2] * 16 + digits[3],
                digits[4] * 16 + digits[5],
            ],
            (digits.len() == 8).then(|| digits[6] * 16 + digits[7]),
        ),
        _ => return None,
    };
    Some(Css {
        r: rgb[0] as f64 / 255.,
        g: rgb[1] as f64 / 255.,
        b: rgb[2] as f64 / 255.,
        a: alpha.map_or(1., |a| a as f64 / 255.),
    })
}

fn hsl_to_srgb(h: f64, s: f64, l: f64) -> [f64; 3] {
    let h = h.rem_euclid(360.);
    let f = |n: f64| {
        let k = (n + h / 30.) % 12.;
        let a = s * l.min(1. - l);
        l - a * (k - 3.).min(9. - k).clamp(-1., 1.)
    };
    [f(0.), f(8.), f(4.)]
}

/// `parseThemeColor`: hex, `rgb()`, `hsl()`, `oklch()`, `oklab()`, `white`, `black` and
/// `transparent`, read as OKLCH with lightness clamped to 0–1 and alpha to 0–1.
pub fn parse(value: &str) -> Option<Color> {
    let input = value.trim().to_ascii_lowercase();
    let srgb = |css: Css| {
        let lab = css.oklab();
        Color {
            oklch: Oklch::from_lab(lab),
            alpha: css.a,
        }
    };
    let color = if let Some(hex) = input.strip_prefix('#') {
        srgb(hex_color(hex)?)
    } else if input == "white" {
        srgb(Css::white(1.))
    } else if input == "black" {
        srgb(Css::black(1.))
    } else if input == "transparent" {
        srgb(Css::TRANSPARENT)
    } else {
        let (name, rest) = input.split_once('(')?;
        let body = rest.strip_suffix(')')?;
        let (parts, alpha) = function_args(body)?;
        let alpha = parse_alpha(alpha)?;
        match name.trim() {
            "oklch" => Color {
                oklch: Oklch {
                    l: component(parts[0], 1.)?,
                    c: component(parts[1], 0.4)?,
                    h: hue(parts[2])?,
                },
                alpha,
            },
            "oklab" => {
                let lab = [
                    component(parts[0], 1.)?,
                    component(parts[1], 0.4)?,
                    component(parts[2], 0.4)?,
                ];
                Color {
                    oklch: Oklch::from_lab(lab),
                    alpha,
                }
            }
            "rgb" | "rgba" => {
                let [r, g, b] = [parts[0], parts[1], parts[2]].map(|p| component(p, 255.));
                srgb(Css {
                    r: r? / 255.,
                    g: g? / 255.,
                    b: b? / 255.,
                    a: alpha,
                })
            }
            "hsl" | "hsla" => {
                let h = hue(parts[0])?;
                let s = component(parts[1], 100.)? / 100.;
                let l = component(parts[2], 100.)? / 100.;
                let [r, g, b] = hsl_to_srgb(h, s, l);
                srgb(Css { r, g, b, a: alpha })
            }
            _ => return None,
        }
    };
    let Oklch { l, c, h } = color.oklch;
    if ![l, c, h, color.alpha].iter().all(|v| v.is_finite()) {
        return None;
    }
    Some(Color {
        oklch: Oklch {
            l: l.clamp(0., 1.),
            c: c.max(0.),
            h,
        },
        alpha: color.alpha.clamp(0., 1.),
    })
}

/// A stored theme color: parsed and kept at the precision `toCanonicalThemeColor` writes.
pub fn canonical(value: &str) -> Option<Color> {
    parse(value).map(Color::canonical)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oklch_paints_like_css() {
        // `oklch(0.616111 0.195824 259.735)`, the blueprint's middle stop.
        assert_eq!(oklch_hex(0.616111, 0.195824, 259.735), "#347ff8");
        // Out-of-gamut colors clip, as Electron paints `amber-500` and `amber-400`.
        assert_eq!(oklch_hex(0.769, 0.188, 70.08), "#fe9a00");
        assert_eq!(oklch_hex(0.828, 0.189, 84.429), "#ffb900");
    }

    #[test]
    fn parses_the_forms_theme_files_use() {
        let hex = parse("#1b4ed8").unwrap();
        assert_eq!(hex.hex(), "#1b4ed8");
        assert_eq!(parse("#fff").unwrap().hex(), "#ffffff");
        assert_eq!(parse("rgb(27 78 216)").unwrap().hex(), "#1b4ed8");
        assert_eq!(parse("rgba(27, 78, 216, 0.5)").unwrap().alpha, 0.5);
        assert_eq!(parse("hsl(0 100% 50%)").unwrap().hex(), "#ff0000");
        let oklch = parse("oklch(0.62 0.2 280 / 50%)").unwrap();
        assert_eq!(
            (oklch.oklch.l, oklch.oklch.c, oklch.alpha),
            (0.62, 0.2, 0.5)
        );
        assert!(parse("var(--x)").is_none());
        assert!(parse("#12").is_none());
    }

    #[test]
    fn canonical_rounds_like_the_stored_format() {
        let color = canonical("#fcfcfc").unwrap().oklch;
        assert_eq!((color.l, color.c, color.h), (0.991069, 0., 0.));
    }

    #[test]
    fn mixes_follow_css() {
        // `color-mix(in srgb, red-500 90%, white)`, the dark `--error`.
        let red = Color::opaque(Oklch::new(0.637, 0.237, 25.331)).css();
        assert_eq!(mix_srgb(red, 0.9, Css::white(1.)).hex(), "#fb414a");
        // A color mixed with transparent keeps its channels and takes the weight as alpha.
        let faded = mix_srgb(Css::from_hex(0x18181b), 0.1, Css::TRANSPARENT);
        assert_eq!(
            (faded.hex(), (faded.a * 100.).round()),
            ("#18181b".into(), 10.)
        );
    }

    #[test]
    fn contrast_solves_move_lightness_only() {
        let base = Oklch::new(0.6, 0.1, 250.);
        let solved = solve_lightness(base, &[WHITE], 4.6, false);
        assert!(contrast(oklch_to_rgb(solved, true), WHITE) >= 4.6);
        assert_eq!((solved.c, solved.h), (base.c, base.h));
        assert!(solved.l < base.l);
    }
}
