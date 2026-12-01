//! A browser tab's emulated viewport (`PreviewViewportSetting`), the device toolbar's presets
//! (`shared/previewViewport.ts`) and how the panel lays the page out in it
//! (`browser/browserViewportLayout.ts`, `browserDefaults.ts`).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const MIN_DIMENSION: f64 = 240.;
pub const MAX_DIMENSION: f64 = 3840.;
pub const MAX_AREA: f64 = 3840. * 2160.;
/// `BROWSER_DEVICE_TOOLBAR_HEIGHT`.
pub const TOOLBAR_HEIGHT: f64 = 38.;
/// `BROWSER_VIEWPORT_RESIZE_RAIL_SIZE`.
pub const RAIL: f64 = 10.;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "_tag", rename_all = "camelCase")]
pub enum Viewport {
    #[default]
    Fill,
    Freeform {
        width: f64,
        height: f64,
    },
    Preset {
        width: f64,
        height: f64,
        #[serde(rename = "presetId")]
        preset_id: String,
    },
}

impl Viewport {
    pub fn size(&self) -> Option<Size> {
        match self {
            Viewport::Fill => None,
            Viewport::Freeform { width, height } | Viewport::Preset { width, height, .. } => {
                Some(Size {
                    width: *width,
                    height: *height,
                })
            }
        }
    }

    pub fn freeform(size: Size) -> Self {
        Viewport::Freeform {
            width: size.width,
            height: size.height,
        }
    }

    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| json!({"_tag": "fill"}))
    }

    /// `browserViewportSettingKey`.
    pub fn key(&self) -> String {
        match self {
            Viewport::Fill => "fill".into(),
            Viewport::Freeform { width, height } => format!("freeform:{width}:{height}:"),
            Viewport::Preset {
                width,
                height,
                preset_id,
            } => format!("preset:{width}:{height}:{preset_id}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

pub fn size(width: f64, height: f64) -> Size {
    Size { width, height }
}

pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub detail: &'static str,
    pub width: f64,
    pub height: f64,
}

const fn preset(id: &'static str, label: &'static str, detail: &'static str, width: f64, height: f64) -> Preset {
    Preset {
        id,
        label,
        detail,
        width,
        height,
    }
}

/// `PREVIEW_VIEWPORT_PRESETS`, in Chrome DevTools' default-device order.
pub const PRESETS: &[Preset] = &[
    preset("iphone-se", "iPhone SE", "375 × 667", 375., 667.),
    preset("iphone-xr", "iPhone XR", "414 × 896", 414., 896.),
    preset("iphone-12-pro", "iPhone 12 Pro", "390 × 844", 390., 844.),
    preset("iphone-14-pro-max", "iPhone 14 Pro Max", "430 × 932", 430., 932.),
    preset("pixel-7", "Pixel 7", "412 × 915", 412., 915.),
    preset("samsung-galaxy-s8-plus", "Samsung Galaxy S8+", "360 × 740", 360., 740.),
    preset("samsung-galaxy-s20-ultra", "Samsung Galaxy S20 Ultra", "412 × 915", 412., 915.),
    preset("ipad-mini", "iPad Mini", "768 × 1024", 768., 1024.),
    preset("ipad-air", "iPad Air", "820 × 1180", 820., 1180.),
    preset("ipad-pro", "iPad Pro", "1024 × 1366", 1024., 1366.),
    preset("surface-pro-7", "Surface Pro 7", "912 × 1368", 912., 1368.),
    preset("surface-duo", "Surface Duo", "540 × 720", 540., 720.),
    preset("galaxy-z-fold-5", "Galaxy Z Fold 5", "344 × 882", 344., 882.),
    preset("asus-zenbook-fold", "Asus Zenbook Fold", "853 × 1280", 853., 1280.),
    preset("samsung-galaxy-a51-71", "Samsung Galaxy A51/71", "412 × 914", 412., 914.),
    preset("nest-hub", "Nest Hub", "1024 × 600", 1024., 600.),
    preset("nest-hub-max", "Nest Hub Max", "1280 × 800", 1280., 800.),
];

/// `resolvePreviewViewport({mode: "preset", preset})`.
pub fn preset_viewport(id: &str) -> Option<Viewport> {
    let preset = PRESETS.iter().find(|p| p.id == id)?;
    Some(Viewport::Preset {
        width: preset.width,
        height: preset.height,
        preset_id: preset.id.into(),
    })
}

/// The toolbar's select: a known preset, else "Responsive".
pub fn selected_preset(viewport: &Viewport) -> Option<&'static Preset> {
    match viewport {
        Viewport::Preset { preset_id, .. } => PRESETS.iter().find(|p| p.id == preset_id),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    North,
    NorthEast,
    East,
    SouthEast,
    South,
    SouthWest,
    West,
    NorthWest,
}

impl Direction {
    pub fn east(self) -> bool {
        matches!(self, Direction::East | Direction::NorthEast | Direction::SouthEast)
    }
    pub fn west(self) -> bool {
        matches!(self, Direction::West | Direction::NorthWest | Direction::SouthWest)
    }
    pub fn north(self) -> bool {
        matches!(self, Direction::North | Direction::NorthEast | Direction::NorthWest)
    }
    pub fn south(self) -> bool {
        matches!(self, Direction::South | Direction::SouthEast | Direction::SouthWest)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub canvas_width: f64,
    pub canvas_height: f64,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
    pub fills_panel: bool,
}

fn normalize_zoom(zoom: f64) -> f64 {
    if zoom.is_finite() && zoom > 0. { zoom } else { 1. }
}

/// `resolveBrowserViewportLayout`: the page centered in the container, scaled down to fit.
pub fn layout(container: Size, viewport: &Viewport, zoom: f64) -> Layout {
    let width = container.width.round().max(1.);
    let height = container.height.round().max(1.);
    let Some(setting) = viewport.size() else {
        return Layout {
            canvas_width: width,
            canvas_height: height,
            x: 0.,
            y: 0.,
            width,
            height,
            scale: 1.,
            fills_panel: true,
        };
    };
    let zoom = normalize_zoom(zoom);
    let rendered = size(setting.width * zoom, setting.height * zoom);
    let scale = 1f64.min(width / rendered.width).min(height / rendered.height);
    let viewport_width = rendered.width * scale;
    let viewport_height = rendered.height * scale;
    Layout {
        canvas_width: width,
        canvas_height: height,
        x: ((width - viewport_width) / 2.).round().max(0.),
        y: ((height - viewport_height) / 2.).round().max(0.),
        width: viewport_width,
        height: viewport_height,
        scale,
        fills_panel: false,
    }
}

/// `resolveBrowserDeviceViewportArea`: the container less the toolbar and the resize rails.
pub fn device_area(container: Size) -> Size {
    size(
        (container.width - RAIL * 2.).max(1.),
        (container.height - TOOLBAR_HEIGHT - RAIL).max(1.),
    )
}

/// `resolveBrowserDeviceViewportLayout`: the layout under the device toolbar, between its rails.
pub fn device_layout(container: Size, viewport: &Viewport, zoom: f64) -> Layout {
    let inner = layout(device_area(container), viewport, zoom);
    Layout {
        canvas_width: container.width.round().max(1.),
        canvas_height: container.height.round().max(1.),
        x: inner.x + RAIL,
        y: inner.y + TOOLBAR_HEIGHT,
        ..inner
    }
}

fn clamp_dimension(value: f64) -> f64 {
    value.clamp(MIN_DIMENSION, MAX_DIMENSION)
}

fn resize_at_aspect_ratio(desired: f64, ratio: f64, width_axis: bool) -> Size {
    if width_axis {
        let minimum = MIN_DIMENSION.max(MIN_DIMENSION * ratio).ceil();
        let maximum = MAX_DIMENSION
            .min(MAX_DIMENSION * ratio)
            .min((MAX_AREA * ratio).sqrt())
            .floor();
        let mut width = desired.round().max(minimum).min(maximum);
        let mut height = (width / ratio).round();
        while width * height > MAX_AREA && width > minimum {
            width -= 1.;
            height = (width / ratio).round();
        }
        return size(width, height);
    }
    let minimum = MIN_DIMENSION.max(MIN_DIMENSION / ratio).ceil();
    let maximum = MAX_DIMENSION
        .min(MAX_DIMENSION / ratio)
        .min((MAX_AREA / ratio).sqrt())
        .floor();
    let mut height = desired.round().max(minimum).min(maximum);
    let mut width = (height * ratio).round();
    while width * height > MAX_AREA && height > minimum {
        height -= 1.;
        width = (height * ratio).round();
    }
    size(width, height)
}

/// `resizeFreeformViewport`: a pointer or arrow-key delta in panel pixels, as CSS pixels.
pub fn resize_freeform(
    start: Size,
    delta: (f64, f64),
    zoom: f64,
    direction: Direction,
    aspect_ratio: Option<f64>,
) -> Size {
    let zoom = normalize_zoom(zoom);
    let horizontal = if direction.east() {
        delta.0
    } else if direction.west() {
        -delta.0
    } else {
        0.
    };
    let vertical = if direction.south() {
        delta.1
    } else if direction.north() {
        -delta.1
    } else {
        0.
    };
    let desired_width = start.width + horizontal / zoom;
    let desired_height = start.height + vertical / zoom;
    if let Some(ratio) = aspect_ratio.filter(|r| r.is_finite() && *r > 0.) {
        let controls_width =
            horizontal != 0. || matches!(direction, Direction::East | Direction::West);
        let controls_height =
            vertical != 0. || matches!(direction, Direction::North | Direction::South);
        let width_axis = if controls_width && !controls_height {
            true
        } else if controls_height && !controls_width {
            false
        } else {
            (desired_width - start.width).abs() / start.width
                >= (desired_height - start.height).abs() / start.height
        };
        return resize_at_aspect_ratio(
            if width_axis { desired_width } else { desired_height },
            ratio,
            width_axis,
        );
    }
    let mut width = clamp_dimension(desired_width.round());
    let mut height = clamp_dimension(desired_height.round());
    if width * height <= MAX_AREA {
        return size(width, height);
    }
    if horizontal.abs() >= vertical.abs() {
        width = MIN_DIMENSION.max((MAX_AREA / height).floor());
    } else {
        height = MIN_DIMENSION.max((MAX_AREA / width).floor());
    }
    size(width, height)
}

fn resize_from_end_rail(start: f64, delta: f64, available: f64) -> f64 {
    let start_edge = if start < available {
        (available + start) / 2.
    } else {
        start
    };
    let target = start_edge + delta;
    if target <= available {
        target * 2. - available
    } else {
        target
    }
}

fn resize_from_start_rail(start: f64, delta: f64, available: f64) -> f64 {
    if start > available {
        let distance_to_fit = start - available;
        return if delta <= distance_to_fit {
            start - delta
        } else {
            available - (delta - distance_to_fit) * 2.
        };
    }
    let target = (available - start) / 2. + delta;
    if target >= 0. {
        available - target * 2.
    } else {
        available - target
    }
}

/// `resizeBrowserViewportFromRail`: the grabbed rail stays under the pointer while the page
/// re-centers.
pub fn resize_from_rail(
    start: Size,
    delta: (f64, f64),
    available: Size,
    zoom: f64,
    direction: Direction,
    aspect_ratio: Option<f64>,
) -> Size {
    let zoom = normalize_zoom(zoom);
    let start_width = start.width * zoom;
    let start_height = start.height * zoom;
    let desired_width = if direction.east() {
        resize_from_end_rail(start_width, delta.0, available.width)
    } else if direction.west() {
        resize_from_start_rail(start_width, delta.0, available.width)
    } else {
        start_width
    };
    let desired_height = if direction.south() {
        resize_from_end_rail(start_height, delta.1, available.height)
    } else if direction.north() {
        resize_from_start_rail(start_height, delta.1, available.height)
    } else {
        start_height
    };
    let width_delta = desired_width - start_width;
    let height_delta = desired_height - start_height;
    resize_freeform(
        start,
        (
            if direction.west() { -width_delta } else { width_delta },
            if direction.north() { -height_delta } else { height_delta },
        ),
        zoom,
        direction,
        aspect_ratio,
    )
}

/// `resolveResponsiveBrowserViewportSize`: the panel's space in CSS pixels.
pub fn responsive_size(container: Size, zoom: f64) -> Size {
    let area = device_area(container);
    let zoom = normalize_zoom(zoom);
    resize_freeform(
        size(area.width / zoom, area.height / zoom),
        (0., 0.),
        1.,
        Direction::SouthEast,
        None,
    )
}

/// `browserResponsiveViewportForToggle`: the default viewport, or one that fits the panel.
pub fn toggle_viewport(default: &Viewport, panel: Option<Size>, zoom: f64) -> Viewport {
    if !matches!(default, Viewport::Fill) {
        return default.clone();
    }
    Viewport::freeform(panel.map_or(size(1024., 768.), |panel| responsive_size(panel, zoom)))
}

/// The toolbar's typed size: whole numbers in range whose area fits.
pub fn custom_size_valid(width: &str, height: &str, locked: Option<(Size, &str)>) -> Option<Size> {
    let width: f64 = width.trim().parse().ok()?;
    let height: f64 = height.trim().parse().ok()?;
    let whole = |v: f64| v.fract() == 0. && (MIN_DIMENSION..=MAX_DIMENSION).contains(&v);
    if !whole(width) || !whole(height) {
        return None;
    }
    let typed = size(width, height);
    let fitted = match locked {
        Some((ratio_source, axis)) => resize_freeform(
            typed,
            (0., 0.),
            1.,
            if axis == "height" { Direction::South } else { Direction::East },
            Some(ratio_source.width / ratio_source.height),
        ),
        None => typed,
    };
    (fitted.width * fitted.height <= MAX_AREA).then_some(fitted)
}

/// A page laid out at `css` pixels scaled into `box_width` takes this platform zoom, the way a
/// CSS `scale()` shows a guest in Electron.
pub fn page_zoom(zoom: f64, layout: &Layout) -> f64 {
    normalize_zoom(zoom) * if layout.fills_panel { 1. } else { layout.scale }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewport_settings_parse_as_the_wire_writes_them() {
        let preset: Viewport = serde_json::from_value(
            json!({"_tag": "preset", "width": 375, "height": 667, "presetId": "iphone-se"}),
        )
        .unwrap();
        assert_eq!(preset, preset_viewport("iphone-se").unwrap());
        assert_eq!(
            preset.to_json(),
            json!({"_tag": "preset", "width": 375.0, "height": 667.0, "presetId": "iphone-se"})
        );
        let fill: Viewport = serde_json::from_value(json!({"_tag": "fill"})).unwrap();
        assert_eq!(fill, Viewport::Fill);
        assert_eq!(fill.key(), "fill");
        assert_eq!(selected_preset(&preset).map(|p| p.label), Some("iPhone SE"));
        assert!(selected_preset(&Viewport::freeform(size(400., 300.))).is_none());
    }

    #[test]
    fn keeps_the_grabbed_rail_under_the_pointer_across_centered_layout_boundaries() {
        let available = size(1120., 818.);
        assert_eq!(
            resize_from_rail(size(1120., 818.), (-100., -50.), available, 1., Direction::SouthEast, None),
            size(920., 718.)
        );
        assert_eq!(
            resize_from_rail(size(800., 600.), (300., 0.), size(1200., 800.), 1., Direction::East, None),
            size(1300., 600.)
        );
        assert_eq!(
            resize_from_rail(size(560., 409.), (-100., 0.), available, 2., Direction::East, None),
            size(460., 409.)
        );
    }

    #[test]
    fn a_larger_viewport_scales_down_to_fit_and_centers() {
        let layout = layout(size(1400., 1000.), &Viewport::freeform(size(1440., 1700.)), 1.);
        assert!(layout.height <= 1000.);
        assert!((layout.scale - 1000. / 1700.).abs() < 1e-9);
        assert_eq!(layout.y, 0.);
        assert!(!layout.fills_panel);
        let fill = super::layout(size(800.4, 600.), &Viewport::Fill, 2.);
        assert!(fill.fills_panel);
        assert_eq!((fill.width, fill.height, fill.scale), (800., 600., 1.));
    }

    #[test]
    fn the_device_layout_leaves_room_for_the_toolbar_and_rails() {
        let layout = device_layout(size(500., 600.), &Viewport::freeform(size(375., 667.)), 1.);
        assert_eq!(layout.y, TOOLBAR_HEIGHT);
        assert!(layout.x >= RAIL);
        assert!((layout.height - (600. - TOOLBAR_HEIGHT - RAIL)).abs() < 1e-9);
        assert!((page_zoom(1., &layout) - layout.scale).abs() < 1e-9);
    }

    #[test]
    fn freeform_resizes_clamp_and_keep_a_locked_aspect_ratio() {
        assert_eq!(
            resize_freeform(size(400., 300.), (-1000., 0.), 1., Direction::East, None),
            size(MIN_DIMENSION, 300.)
        );
        assert_eq!(
            resize_freeform(size(400., 300.), (40., 0.), 2., Direction::East, None),
            size(420., 300.)
        );
        let locked = resize_freeform(size(400., 200.), (100., 0.), 1., Direction::East, Some(2.));
        assert_eq!(locked, size(500., 250.));
        let area = resize_freeform(size(3840., 2000.), (0., 400.), 1., Direction::South, None);
        assert!(area.width * area.height <= MAX_AREA);
    }

    #[test]
    fn the_toggle_fits_the_panel_unless_a_default_viewport_is_set() {
        assert_eq!(
            toggle_viewport(&Viewport::Fill, None, 1.),
            Viewport::freeform(size(1024., 768.))
        );
        assert_eq!(
            toggle_viewport(&Viewport::Fill, Some(size(700., 900.)), 1.),
            Viewport::freeform(size(680., 852.))
        );
        let preset = preset_viewport("pixel-7").unwrap();
        assert_eq!(toggle_viewport(&preset, Some(size(700., 900.)), 1.), preset);
    }

    #[test]
    fn typed_sizes_must_be_whole_and_in_range() {
        assert_eq!(custom_size_valid("400", "300", None), Some(size(400., 300.)));
        assert_eq!(custom_size_valid("100", "300", None), None);
        assert_eq!(custom_size_valid("400.5", "300", None), None);
        assert_eq!(custom_size_valid("abc", "300", None), None);
        assert_eq!(
            custom_size_valid("600", "300", Some((size(400., 200.), "width"))),
            Some(size(600., 300.))
        );
    }
}
