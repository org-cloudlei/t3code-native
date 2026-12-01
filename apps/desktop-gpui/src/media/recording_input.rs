//! What a recording draws over the page (`recordingCompositor.ts`'s `RecordingDecorations`):
//! a ring where the mouse presses and a badge with the keys pressed, when Settings asks for
//! them. The page reports its input (`DesktopPreviewRecordingInput`) in CSS pixels; the frames
//! are device pixels, so everything scales by the frame's width over the page's.

use resvg::{tiny_skia, usvg};
use serde_json::Value;
use std::sync::{Arc, OnceLock};

/// How long a released press's ring fades, and a released key's badge holds.
const RING_FADE: f64 = 0.6;
const KEY_HOLD: f64 = 0.9;

#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Key { label: Option<String>, held: bool, width: f64 },
    Pointer { phase: Phase, x: f64, y: f64, width: f64, height: f64 },
    Clear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Move,
    Down,
    Up,
    Click,
}

impl Input {
    /// `DesktopPreviewRecordingInputSchema`.
    pub fn parse(value: &Value) -> Option<Self> {
        let number = |key: &str| value.get(key).and_then(Value::as_f64).filter(|n| n.is_finite());
        Some(match value.get("type")?.as_str()? {
            "clear" => Self::Clear,
            "key" => Self::Key {
                label: value.get("label").and_then(Value::as_str).map(str::to_owned),
                held: value.get("held")?.as_bool()?,
                width: number("width")?,
            },
            "pointer" => Self::Pointer {
                phase: match value.get("phase")?.as_str()? {
                    "move" => Phase::Move,
                    "down" => Phase::Down,
                    "up" => Phase::Up,
                    "click" => Phase::Click,
                    _ => return None,
                },
                x: number("x")?,
                y: number("y")?,
                width: number("width")?,
                height: number("height")?,
            },
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Options {
    pub show_key_presses: bool,
    pub show_mouse_presses: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Ring {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    held: bool,
    released_at: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
struct Key {
    label: String,
    width: f64,
    expires_at: Option<f64>,
}

/// `RecordingDecorations`, with times in seconds since the recording started.
pub struct Decorations {
    options: Options,
    /// `readPreviewAnnotationTheme().primary`, as RGB.
    primary: [u8; 3],
    frame_rate: f64,
    ring: Option<Ring>,
    key: Option<Key>,
}

impl Decorations {
    pub fn new(options: Options, primary: [u8; 3], frame_rate: u32) -> Self {
        Self {
            options,
            primary,
            frame_rate: frame_rate.max(1) as f64,
            ring: None,
            key: None,
        }
    }

    pub fn apply(&mut self, input: &Input, now: f64) {
        match input {
            Input::Clear => {
                self.ring = None;
                self.key = None;
            }
            Input::Key { label, held, width } if self.options.show_key_presses => {
                self.key = label.clone().map(|label| Key {
                    label,
                    width: *width,
                    expires_at: (!held).then_some(now + KEY_HOLD),
                });
            }
            Input::Pointer { phase, x, y, width, height } if self.options.show_mouse_presses => {
                let (x, y, width, height) = (*x, *y, *width, *height);
                if matches!(phase, Phase::Down | Phase::Click) {
                    self.ring = Some(Ring {
                        x,
                        y,
                        width,
                        height,
                        held: *phase == Phase::Down,
                        released_at: (*phase == Phase::Click).then_some(now),
                    });
                } else if let Some(ring) = self.ring.as_mut().filter(|ring| ring.held) {
                    *ring = Ring {
                        x,
                        y,
                        width,
                        height,
                        held: *phase != Phase::Up,
                        released_at: (*phase == Phase::Up).then_some(now),
                    };
                }
            }
            _ => {}
        }
    }

    /// `nextRedraw`: how long until the decorations look different, while they change.
    pub fn next_redraw(&self, now: f64) -> Option<f64> {
        if self.ring.as_ref().and_then(|r| r.released_at).is_some_and(|at| now < at + RING_FADE) {
            return Some(1. / self.frame_rate);
        }
        self.key
            .as_ref()
            .and_then(|k| k.expires_at)
            .filter(|at| now < *at)
            .map(|at| at - now)
    }

    /// Whether anything shows at `now`.
    pub fn visible(&self, now: f64) -> bool {
        self.ring_progress(now).is_some() || self.key_shown(now).is_some()
    }

    fn ring_progress(&self, now: f64) -> Option<(&Ring, f64)> {
        let ring = self.ring.as_ref()?;
        match ring.released_at {
            None if ring.held => Some((ring, 0.)),
            Some(at) if now < at + RING_FADE => Some((ring, ((now - at) / RING_FADE).min(1.))),
            _ => None,
        }
    }

    fn key_shown(&self, now: f64) -> Option<&Key> {
        self.key.as_ref().filter(|key| key.expires_at.is_none_or(|at| now < at))
    }

    /// Draws over tightly packed, opaque BGRA `pixels`.
    pub fn draw(&self, pixels: &mut [u8], width: u32, height: u32, now: f64) {
        let (w, h) = (width as f64, height as f64);
        let page_width = self.key.as_ref().map(|k| k.width).or(self.ring.as_ref().map(|r| r.width)).unwrap_or(1280.);
        let scale = w / page_width.max(1.);
        let [r, g, b] = self.primary;
        if let Some((ring, progress)) = self.ring_progress(now) {
            let opacity = 0.9 * (1. - progress);
            let cx = ring.x * w / ring.width.max(1.);
            let cy = ring.y * h / ring.height.max(1.);
            let rx = 20. * w / ring.width.max(1.) * (1. + progress * 0.5);
            let ry = 20. * h / ring.height.max(1.) * (1. + progress * 0.5);
            let line = 2. * scale;
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}"><ellipse cx="{cx}" cy="{cy}" rx="{rx}" ry="{ry}" fill="rgb({r},{g},{b})" fill-opacity="{}" stroke="rgb({r},{g},{b})" stroke-opacity="{opacity}" stroke-width="{line}"/></svg>"#,
                opacity * 0.15
            );
            let pad = line;
            let bounds = (cx - rx - pad, cy - ry - pad, 2. * (rx + pad), 2. * (ry + pad));
            paint(&svg, bounds, pixels, width, height);
        }
        if let Some(key) = self.key_shown(now) {
            let font = 26. * scale;
            let text = escape(&key.label);
            let text_width = text_width(&text, font).unwrap_or(font * key.label.chars().count() as f64 * 0.6);
            let badge_width = (w - 32. * scale).min(text_width + 36. * scale);
            let badge_height = 54. * scale;
            let left = (w - badge_width) / 2.;
            let top = h - 24. * scale - badge_height;
            let radius = 14. * scale;
            let room = badge_width - 24. * scale;
            // `fillText`'s `maxWidth` narrows text that would not fit.
            let squeeze = if text_width > room && text_width > 0. { room / text_width } else { 1. };
            let (mid_x, mid_y) = (w / 2., top + badge_height / 2.);
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}"><rect x="{left}" y="{top}" width="{badge_width}" height="{badge_height}" rx="{radius}" fill="rgb(32,32,34)" fill-opacity="0.86"/><text transform="translate({mid_x} {mid_y}) scale({squeeze} 1)" text-anchor="middle" dominant-baseline="central" font-family="Inter" font-weight="500" font-size="{font}" fill="white">{text}</text></svg>"#
            );
            paint(&svg, (left, top, badge_width, badge_height), pixels, width, height);
        }
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The app's Inter, then the system's faces for symbols Inter lacks; loaded once, on the
/// recording's thread.
fn options() -> &'static usvg::Options<'static> {
    static OPTIONS: OnceLock<usvg::Options<'static>> = OnceLock::new();
    OPTIONS.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        for font in crate::assets::FONTS {
            db.load_font_data(font.to_vec());
        }
        db.load_system_fonts();
        db.set_sans_serif_family("Inter");
        usvg::Options {
            font_family: "Inter".into(),
            fontdb: Arc::new(db),
            ..Default::default()
        }
    })
}

/// `measureText(label).width`, from the laid out text's extent.
fn text_width(text: &str, font: f64) -> Option<f64> {
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><text x="0" y="0" font-family="Inter" font-weight="500" font-size="{font}">{text}</text></svg>"#
    );
    let tree = usvg::Tree::from_str(&svg, options()).ok()?;
    Some(tree.root().abs_bounding_box().width() as f64)
}

/// Renders `svg`'s part within `bounds` and blends it over the frame there.
fn paint(svg: &str, bounds: (f64, f64, f64, f64), pixels: &mut [u8], width: u32, height: u32) {
    let left = bounds.0.floor().max(0.) as i64;
    let top = bounds.1.floor().max(0.) as i64;
    let right = (bounds.0 + bounds.2).ceil().min(width as f64) as i64;
    let bottom = (bounds.1 + bounds.3).ceil().min(height as f64) as i64;
    if right <= left || bottom <= top {
        return;
    }
    let Ok(tree) = usvg::Tree::from_str(svg, options()) else { return };
    let Some(mut layer) = tiny_skia::Pixmap::new((right - left) as u32, (bottom - top) as u32) else { return };
    resvg::render(&tree, tiny_skia::Transform::from_translate(-left as f32, -top as f32), &mut layer.as_mut());
    blend(layer.data(), layer.width(), (left as u32, top as u32), pixels, width);
}

/// Premultiplied RGBA `layer` over opaque BGRA `pixels` at `at`.
fn blend(layer: &[u8], layer_width: u32, at: (u32, u32), pixels: &mut [u8], width: u32) {
    let stride = width as usize * 4;
    for (row, line) in layer.chunks_exact(layer_width as usize * 4).enumerate() {
        let y = at.1 as usize + row;
        let start = y * stride + at.0 as usize * 4;
        let Some(target) = pixels.get_mut(start..start + line.len()) else { return };
        for (dst, src) in target.as_chunks_mut::<4>().0.iter_mut().zip(line.as_chunks::<4>().0) {
            let alpha = src[3] as u32;
            if alpha == 0 {
                continue;
            }
            let keep = 255 - alpha;
            let mix = |over: u8, under: u8| (over as u32 + (under as u32 * keep + 127) / 255).min(255) as u8;
            dst[0] = mix(src[2], dst[0]);
            dst[1] = mix(src[1], dst[1]);
            dst[2] = mix(src[0], dst[2]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn both() -> Decorations {
        Decorations::new(Options { show_key_presses: true, show_mouse_presses: true }, [37, 99, 235], 30)
    }

    #[test]
    fn inputs_parse_as_the_page_reports_them() {
        assert_eq!(Input::parse(&json!({"type": "clear"})), Some(Input::Clear));
        assert_eq!(
            Input::parse(&json!({"type": "key", "label": "⌘K", "held": true, "width": 800})),
            Some(Input::Key { label: Some("⌘K".into()), held: true, width: 800. })
        );
        assert_eq!(
            Input::parse(&json!({"type": "pointer", "phase": "down", "x": 1, "y": 2, "width": 800, "height": 600})),
            Some(Input::Pointer { phase: Phase::Down, x: 1., y: 2., width: 800., height: 600. })
        );
        assert_eq!(Input::parse(&json!({"type": "pointer", "phase": "drag", "x": 1, "y": 2, "width": 1, "height": 1})), None);
    }

    #[test]
    fn rings_follow_a_held_press_and_fade_after_release() {
        let mut decorations = both();
        let pointer = |phase, x| Input::Pointer { phase, x, y: 10., width: 800., height: 600. };
        decorations.apply(&pointer(Phase::Move, 5.), 0.);
        assert!(!decorations.visible(0.));
        decorations.apply(&pointer(Phase::Down, 10.), 0.);
        assert!(decorations.visible(5.));
        assert_eq!(decorations.next_redraw(5.), None);
        decorations.apply(&pointer(Phase::Move, 20.), 1.);
        decorations.apply(&pointer(Phase::Up, 30.), 2.);
        assert_eq!(decorations.ring.as_ref().map(|r| r.x), Some(30.));
        assert_eq!(decorations.next_redraw(2.1), Some(1. / 30.));
        assert!(decorations.visible(2.5));
        assert!(!decorations.visible(2.7));
        assert_eq!(decorations.next_redraw(2.7), None);
    }

    #[test]
    fn keys_hold_until_released_then_expire() {
        let mut decorations = both();
        decorations.apply(&Input::Key { label: Some("A".into()), held: true, width: 800. }, 0.);
        assert!(decorations.visible(10.));
        decorations.apply(&Input::Key { label: Some("A".into()), held: false, width: 800. }, 10.);
        assert!((decorations.next_redraw(10.5).unwrap() - 0.4).abs() < 1e-9);
        assert!(!decorations.visible(11.));
        decorations.apply(&Input::Key { label: None, held: true, width: 800. }, 12.);
        assert!(!decorations.visible(12.));
        let mut keys_off = Decorations::new(Options { show_key_presses: false, show_mouse_presses: true }, [0, 0, 0], 30);
        keys_off.apply(&Input::Key { label: Some("A".into()), held: true, width: 800. }, 0.);
        assert!(!keys_off.visible(0.));
    }

    #[test]
    fn a_held_ring_draws_in_the_primary_color() {
        let mut decorations = both();
        decorations.apply(&Input::Pointer { phase: Phase::Down, x: 40., y: 30., width: 80., height: 60. }, 0.);
        let (width, height) = (80, 60);
        let mut pixels = vec![255u8; width * height * 4];
        decorations.draw(&mut pixels, width as u32, height as u32, 0.);
        // On the ring's edge (20px out from the press), the stroke shows.
        let at = (30 * width + 60) * 4;
        assert!(pixels[at] > pixels[at + 2], "{:?}", &pixels[at..at + 4]);
        // Far from it, the page is untouched.
        assert_eq!(&pixels[0..4], &[255, 255, 255, 255]);
    }
}
