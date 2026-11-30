//! `--surface-grain` (`apps/web/src/index.css`): the faint fractal noise the sidebar is printed
//! on. The same SVG tile, rasterized once and drawn as a few static image quads, so it costs no
//! repaint of its own.

use gpui_kit::*;
use std::sync::{Arc, LazyLock};

const TILE: f32 = 256.;

static IMAGE: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        br#"<svg viewBox="0 0 256 256" width="256" height="256" xmlns="http://www.w3.org/2000/svg"><filter id="n"><feTurbulence type="fractalNoise" baseFrequency="0.9" numOctaves="4" stitchTiles="stitch"/></filter><rect width="100%" height="100%" filter="url(#n)" opacity="0.035"/></svg>"#
            .to_vec(),
    ))
});

/// Tiles the grain over an area up to `size`, clipped to its parent (which must be `relative`).
pub fn layer(size: Size<Pixels>) -> Div {
    let columns = (size.width / px(TILE)).ceil().max(1.) as usize;
    let rows = (size.height / px(TILE)).ceil().max(1.) as usize;
    div()
        .absolute()
        .inset_0()
        .overflow_hidden()
        .children((0..rows).flat_map(|row| {
            (0..columns).map(move |column| {
                img(IMAGE.clone())
                    .absolute()
                    .left(px(column as f32 * TILE))
                    .top(px(row as f32 * TILE))
                    .size(px(TILE))
            })
        }))
}
