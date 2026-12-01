//! PNG sizing for captures: read from the header, decoded only to scale down.

pub const PNG_HEADER: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

/// The PNG's size from its header, without decoding pixels (`readImageDimensions`).
pub fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < 24 || png[..8] != PNG_HEADER || &png[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(png[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(png[20..24].try_into().ok()?);
    (width > 0 && height > 0).then_some((width, height))
}

/// Scales a PNG down to fit `max` ("quality: best"), decoding it only when it is larger.
pub fn fit_png(png: Vec<u8>, max: (u32, u32)) -> Result<Vec<u8>, String> {
    let Some((width, height)) = png_size(&png) else {
        return Err("Invalid or oversized window screenshot.".into());
    };
    let scale = (max.0 as f64 / width as f64)
        .min(max.1 as f64 / height as f64)
        .min(1.);
    if scale >= 1. {
        return Ok(png);
    }
    let image = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
        .map_err(|_| "The window screenshot is empty.".to_owned())?;
    let resized = image.resize_exact(
        ((width as f64 * scale).round() as u32).max(1),
        ((height as f64 * scale).round() as u32).max(1),
        image::imageops::FilterType::Lanczos3,
    );
    encode(&resized)
}

pub fn encode(image: &image::DynamicImage) -> Result<Vec<u8>, String> {
    let mut out = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|_| "The window screenshot is empty.".to_owned())?;
    Ok(out.into_inner())
}
