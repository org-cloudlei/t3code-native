//! The window frame Electron gives the app (`apps/desktop/src/window/DesktopWindow.ts`): a hidden
//! title bar with a 40px controls overlay on Linux and Windows, and inset traffic lights under a
//! 52px top bar on macOS. The web layout reads the overlay through `--workspace-topbar-height`
//! and `--workspace-controls-right` (`apps/web/src/index.css`, `.wco`).

use super::widgets::lucide;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;

/// `TITLEBAR_HEIGHT` / `MACOS_WORKSPACE_TOPBAR_HEIGHT`, in CSS pixels.
const TOP_BAR_PX: f32 = if cfg!(target_os = "macos") { 52. } else { 40. };

/// The window's zoom (Interface size), as `1.0`'s bits until it is set.
static ZOOM: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000);

/// Interface size zooms the window; sizes the web keeps in pixels divide it back out.
pub fn set_zoom(zoom: f32) {
    ZOOM.store(zoom.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

/// The viewport's width in CSS pixels, which media queries compare against: Interface size
/// zooms the window, but breakpoints stay where they are.
pub fn media_width(window: &Window) -> Pixels {
    window.viewport_size().width * window.zoom()
}

/// `--workspace-topbar-height`: pixels beside the native window controls, so Interface size
/// leaves it as it is (`index.css`, `.wco`).
pub fn top_bar() -> f32 {
    TOP_BAR_PX / f32::from_bits(ZOOM.load(std::sync::atomic::Ordering::Relaxed))
}

/// Width Chromium's Linux caption buttons take from the top-right of the overlay.
const CONTROLS_WIDTH: f32 = if cfg!(target_os = "macos") { 0. } else { 113. };

/// `--workspace-controls-right`: the overlay's controls plus 0.75rem.
pub const CONTROLS_RIGHT: f32 = CONTROLS_WIDTH + 12.;

/// The sidebar brand row starts after the traffic lights on macOS.
pub const BRAND_LEFT: f32 = if cfg!(target_os = "macos") { 78. } else { 13. };

pub fn window_options(cx: &App) -> WindowOptions {
    WindowOptions {
        // `DEFAULT_MAIN_WINDOW_SIZE` and `MIN_MAIN_WINDOW_SIZE`.
        window_bounds: Some(WindowBounds::centered(None, size(px(1100.), px(780.)), cx)),
        window_min_size: Some(size(px(400.), px(360.))),
        titlebar: Some(TitlebarOptions {
            title: Some("T3 Code".into()),
            appears_transparent: true,
            // `trafficLightPosition`: x 16, y = 52 / 2 - 7.
            traffic_light_position: Some(point(px(16.), px(19.))),
        }),
        window_decorations: Some(WindowDecorations::Client),
        // The WM_CLASS and Wayland app id the desktop entry's StartupWMClass names.
        app_id: Some(env!("T3_DESKTOP_NAME").into()),
        ..Default::default()
    }
}

/// Makes an element a title-bar drag area: drag moves the window, double-click maximizes.
pub fn drag_area<E: InteractiveElement + StatefulInteractiveElement>(element: E) -> E {
    element
        .window_control_area(WindowControlArea::Drag)
        .on_mouse_down(MouseButton::Left, |event, window, _| {
            if event.click_count == 2 {
                window.titlebar_double_click();
            } else if !cfg!(target_os = "macos") {
                window.start_window_move();
            }
        })
}

/// Chromium's Linux/Windows overlay caption buttons: three 24px circles, 37px apart.
pub fn window_controls(window: &Window, cx: &App) -> Option<AnyElement> {
    if cfg!(target_os = "macos") {
        return None;
    }
    let theme = cx.theme();
    let dark = theme.is_dark();
    // `TITLEBAR_LIGHT_SYMBOL_COLOR` / `TITLEBAR_DARK_SYMBOL_COLOR`.
    let symbol: Hsla = if dark { rgb(0xf8fafc).into() } else { rgb(0x1f2937).into() };
    let circle: Hsla = if dark {
        rgb(0x2e2f30).into()
    } else {
        rgb(0xe6e7e8).into()
    };
    let maximized = window.is_maximized();
    let button = |id: &'static str, icon: Lucide, area: WindowControlArea| {
        div()
            .id(id)
            .size(px(24.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(circle)
            .hover(|b| b.bg(circle.blend(symbol.opacity(0.12))))
            .window_control_area(area)
            .child(lucide(icon).size(px(14.)).text_color(symbol))
    };
    Some(
        div()
            .absolute()
            .top_0()
            .right_0()
            .w(px(CONTROLS_WIDTH))
            .h(px(top_bar()))
            .flex()
            .items_center()
            .justify_end()
            .gap(px(13.))
            .pr(px(10.))
            .child(
                button("window-minimize", Lucide::Minus, WindowControlArea::Min)
                    .on_click(|_, window, _| window.minimize_window()),
            )
            .child(
                button(
                    "window-maximize",
                    if maximized { Lucide::Copy } else { Lucide::Square },
                    WindowControlArea::Max,
                )
                .on_click(|_, window, _| window.zoom_window()),
            )
            .child(
                button("window-close", Lucide::X, WindowControlArea::Close)
                    .on_click(|_, window, _| window.remove_window()),
            )
            .into_any_element(),
    )
}
