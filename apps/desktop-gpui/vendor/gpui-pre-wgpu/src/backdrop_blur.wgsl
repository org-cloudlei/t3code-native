// Backdrop blur (CSS `backdrop-filter: blur() saturate()`), drawn in four steps:
// the target's pixels beneath the blur are copied into a texture, averaged down
// by `downsample`, blurred horizontally then vertically at that resolution, and
// composited back within the rounded bounds. Chromium mirrors the backdrop at
// the edges of the bounds rather than sampling beyond them, and so do these
// passes. Blurring at a lower resolution is indistinguishable from Chromium's
// result while the Gaussian stays at least three texels wide there.

struct BlurParams {
    bounds: vec4<f32>,
    corner_radii: vec4<f32>,
    content_mask: vec4<f32>,
    // Where the copied backdrop starts in the target, in device pixels.
    capture_origin: vec2<f32>,
    // The copied backdrop's size, in device pixels, and the size of the texture
    // it was copied into.
    capture_size: vec2<f32>,
    capture_texture_size: vec2<f32>,
    // The same for the downsampled backdrop the blur passes write, or for the
    // copied backdrop when there is no blur.
    blurred_size: vec2<f32>,
    blurred_texture_size: vec2<f32>,
    viewport_size: vec2<f32>,
    // Device pixels per texel of the downsampled backdrop.
    downsample: f32,
    // The Gaussian's standard deviation in downsampled texels.
    sigma: f32,
    saturation: f32,
    opacity: f32,
    premultiplied_alpha: u32,
    pad0: u32,
    pad1: u32,
    pad2: u32,
}

@group(0) @binding(0) var<uniform> params: BlurParams;
@group(1) @binding(0) var t_source: texture_2d<f32>;
@group(1) @binding(1) var s_source: sampler;

const MAX_TAPS: i32 = 64;

struct FullscreenVarying {
    @builtin(position) position: vec4<f32>,
}

// One triangle that covers the viewport, which each pass sets to its output.
@vertex
fn vs_backdrop_fullscreen(@builtin(vertex_index) vertex_id: u32) -> FullscreenVarying {
    let unit = vec2<f32>(f32((vertex_id << 1u) & 2u), f32(vertex_id & 2u));
    var out = FullscreenVarying();
    out.position = vec4<f32>(unit * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    return out;
}

// Samples the source at `texel`, in texels from its origin, staying within the
// `size` texels of it that are valid.
fn sample_source(texel: vec2<f32>, size: vec2<f32>, texture_size: vec2<f32>) -> vec4<f32> {
    let clamped = clamp(texel, vec2<f32>(0.5), size - vec2<f32>(0.5));
    return textureSampleLevel(t_source, s_source, clamped / texture_size, 0.0);
}

fn sample_blurred(texel: vec2<f32>) -> vec4<f32> {
    return sample_source(texel, params.blurred_size, params.blurred_texture_size);
}

// Averages each `downsample`-sized block of the copied backdrop with bilinear taps
// between four of its pixels.
@fragment
fn fs_backdrop_downsample(input: FullscreenVarying) -> @location(0) vec4<f32> {
    let downsample = params.downsample;
    let block_origin = floor(input.position.xy) * downsample;
    let taps = max(downsample * 0.5, 1.0);
    let first_tap = select(vec2<f32>(0.5), vec2<f32>(1.0), downsample >= 2.0);
    var sum = vec4<f32>(0.0);
    for (var y = 0.0; y < taps; y += 1.0) {
        for (var x = 0.0; x < taps; x += 1.0) {
            let texel = block_origin + first_tap + vec2<f32>(x, y) * 2.0;
            sum += sample_source(texel, params.capture_size, params.capture_texture_size);
        }
    }
    return sum / (taps * taps);
}

// Reflects a coordinate into [0, length], as a mirrored edge mode does.
fn mirror(coordinate: f32, length: f32) -> f32 {
    let period = 2.0 * length;
    let wrapped = abs(coordinate) % period;
    return select(wrapped, period - wrapped, wrapped > length);
}

fn sample_mirrored(texel: vec2<f32>, length: vec2<f32>) -> vec4<f32> {
    return sample_blurred(vec2<f32>(mirror(texel.x, length.x), mirror(texel.y, length.y)));
}

// One direction of a separable Gaussian. Pairs of taps share one bilinear sample
// placed between them by their weights.
fn gaussian_blur(position: vec2<f32>, direction: vec2<f32>) -> vec4<f32> {
    let length = params.capture_size / params.downsample;
    let sigma = params.sigma;
    let radius = min(i32(ceil(sigma * 3.0)), MAX_TAPS);
    let denominator = -0.5 / (sigma * sigma);
    var sum = sample_mirrored(position, length);
    var total = 1.0;
    for (var tap = 1; tap <= radius; tap += 2) {
        let first = f32(tap);
        let first_weight = exp(first * first * denominator);
        let second_weight = select(0.0, exp((first + 1.0) * (first + 1.0) * denominator), tap < radius);
        let weight = first_weight + second_weight;
        let offset = (first * first_weight + (first + 1.0) * second_weight) / weight * direction;
        sum += (sample_mirrored(position + offset, length) + sample_mirrored(position - offset, length)) * weight;
        total += 2.0 * weight;
    }
    return sum / total;
}

@fragment
fn fs_backdrop_blur_horizontal(input: FullscreenVarying) -> @location(0) vec4<f32> {
    return gaussian_blur(input.position.xy, vec2<f32>(1.0, 0.0));
}

@fragment
fn fs_backdrop_blur_vertical(input: FullscreenVarying) -> @location(0) vec4<f32> {
    return gaussian_blur(input.position.xy, vec2<f32>(0.0, 1.0));
}

struct CompositeVarying {
    @builtin(position) position: vec4<f32>,
}

@vertex
fn vs_backdrop_composite(@builtin(vertex_index) vertex_id: u32) -> CompositeVarying {
    let unit = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
    let origin = max(params.bounds.xy, params.content_mask.xy);
    let corner = min(params.bounds.xy + params.bounds.zw, params.content_mask.xy + params.content_mask.zw);
    let position = origin + unit * max(corner - origin, vec2<f32>(0.0));
    var out = CompositeVarying();
    out.position = vec4<f32>(position / params.viewport_size * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    return out;
}

// The signed distance from the rounded bounds, negative inside.
fn rounded_rect_distance(point: vec2<f32>) -> f32 {
    let half_size = params.bounds.zw * 0.5;
    let center_to_point = point - (params.bounds.xy + half_size);
    // Radii in the order top left, top right, bottom right, bottom left.
    var radius: f32;
    if (center_to_point.x < 0.0) {
        radius = select(params.corner_radii.w, params.corner_radii.x, center_to_point.y < 0.0);
    } else {
        radius = select(params.corner_radii.z, params.corner_radii.y, center_to_point.y < 0.0);
    }
    let corner_to_point = abs(center_to_point) - half_size + vec2<f32>(radius);
    return length(max(corner_to_point, vec2<f32>(0.0)))
        + min(max(corner_to_point.x, corner_to_point.y), 0.0) - radius;
}

// The CSS `saturate()` color matrix, from the Filter Effects specification.
fn saturate_color(color: vec3<f32>, amount: f32) -> vec3<f32> {
    let r = vec3<f32>(0.213 + 0.787 * amount, 0.715 - 0.715 * amount, 0.072 - 0.072 * amount);
    let g = vec3<f32>(0.213 - 0.213 * amount, 0.715 + 0.285 * amount, 0.072 - 0.072 * amount);
    let b = vec3<f32>(0.213 - 0.213 * amount, 0.715 - 0.715 * amount, 0.072 + 0.928 * amount);
    return vec3<f32>(dot(r, color), dot(g, color), dot(b, color));
}

@fragment
fn fs_backdrop_composite(input: CompositeVarying) -> @location(0) vec4<f32> {
    let texel = (input.position.xy - params.capture_origin) / params.downsample;
    var color = sample_blurred(texel);
    if (params.saturation != 1.0) {
        let saturated = saturate_color(color.rgb, params.saturation);
        // Premultiplied channels can't exceed their alpha.
        color = vec4<f32>(clamp(saturated, vec3<f32>(0.0), vec3<f32>(select(1.0, color.a, params.premultiplied_alpha != 0u))), color.a);
    }
    let coverage = saturate(0.5 - rounded_rect_distance(input.position.xy)) * params.opacity;
    if (params.premultiplied_alpha != 0u) {
        return color * coverage;
    }
    return vec4<f32>(color.rgb, coverage);
}

// Copies a frame drawn offscreen, for targets that can't be copied from, to the target.
@fragment
fn fs_backdrop_present(input: FullscreenVarying) -> @location(0) vec4<f32> {
    return textureLoad(t_source, vec2<i32>(input.position.xy), 0);
}
