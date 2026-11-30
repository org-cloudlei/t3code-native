// Backdrop blurs, the same passes as gpui-pre-wgpu's backdrop_blur.wgsl: the
// backdrop beneath a blur is copied out of the target, averaged down, blurred
// horizontally then vertically while mirrored at its edges, and drawn back
// within the rounded bounds. Compiled on its own when the first blur is drawn,
// so a failure here only disables blurs.

#include <metal_stdlib>

using namespace metal;

// The argument table slots `BackdropBlurInputIndex` in backdrop_blur.rs names.
#define BACKDROP_BLUR_SOURCE 0
#define BACKDROP_BLUR_PARAMS 2

// Laid out like `BackdropBlurParams` in backdrop_blur.rs.
struct BackdropBlurParams {
  float4 bounds;
  float4 corner_radii;
  float4 content_mask;
  float2 capture_origin;
  float2 capture_size;
  float2 capture_texture_size;
  float2 blurred_size;
  float2 blurred_texture_size;
  float2 viewport_size;
  float downsample;
  float sigma;
  float saturation;
  float opacity;
  uint premultiplied_alpha;
  uint pad0;
  uint pad1;
  uint pad2;
};

constant int BACKDROP_BLUR_MAX_TAPS = 64;
constexpr sampler backdrop_sampler(mag_filter::linear, min_filter::linear,
                                   address::clamp_to_edge);

struct BackdropFullscreenOutput {
  float4 position [[position]];
};

// One triangle that covers the viewport, which each pass sets to its output.
vertex BackdropFullscreenOutput backdrop_fullscreen_vertex(uint vertex_id [[vertex_id]]) {
  float2 unit = float2(float((vertex_id << 1) & 2u), float(vertex_id & 2u));
  return BackdropFullscreenOutput{
      float4(unit * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0)};
}

// Samples `source` at `texel`, staying within the `size` texels of it that are valid.
float4 backdrop_sample(texture2d<float> source, float2 texel, float2 size,
                       float2 texture_size) {
  float2 clamped = clamp(texel, float2(0.5), size - float2(0.5));
  return source.sample(backdrop_sampler, clamped / texture_size, level(0.0));
}

fragment float4 backdrop_downsample_fragment(
    BackdropFullscreenOutput input [[stage_in]],
    constant BackdropBlurParams *params [[buffer(BACKDROP_BLUR_PARAMS)]],
    texture2d<float> source [[texture(BACKDROP_BLUR_SOURCE)]]) {
  float downsample = params->downsample;
  float2 block_origin = floor(input.position.xy) * downsample;
  float taps = max(downsample * 0.5, 1.0);
  float2 first_tap = downsample >= 2.0 ? float2(1.0) : float2(0.5);
  float4 sum = float4(0.0);
  for (float y = 0.0; y < taps; y += 1.0) {
    for (float x = 0.0; x < taps; x += 1.0) {
      float2 texel = block_origin + first_tap + float2(x, y) * 2.0;
      sum += backdrop_sample(source, texel, params->capture_size,
                             params->capture_texture_size);
    }
  }
  return sum / (taps * taps);
}

// Reflects a coordinate into [0, extent], as a mirrored edge mode does.
float backdrop_mirror(float coordinate, float extent) {
  float period = 2.0 * extent;
  float wrapped = fmod(fabs(coordinate), period);
  return wrapped > extent ? period - wrapped : wrapped;
}

float4 backdrop_sample_mirrored(texture2d<float> source,
                                constant BackdropBlurParams *params, float2 texel,
                                float2 extent) {
  float2 mirrored = float2(backdrop_mirror(texel.x, extent.x),
                           backdrop_mirror(texel.y, extent.y));
  return backdrop_sample(source, mirrored, params->blurred_size,
                         params->blurred_texture_size);
}

// One direction of a separable Gaussian. Pairs of taps share one bilinear
// sample placed between them by their weights.
float4 backdrop_gaussian_blur(texture2d<float> source,
                              constant BackdropBlurParams *params, float2 position,
                              float2 direction) {
  float2 extent = params->capture_size / params->downsample;
  float sigma = params->sigma;
  int radius = min(int(ceil(sigma * 3.0)), BACKDROP_BLUR_MAX_TAPS);
  float denominator = -0.5 / (sigma * sigma);
  float4 sum = backdrop_sample_mirrored(source, params, position, extent);
  float total = 1.0;
  for (int tap = 1; tap <= radius; tap += 2) {
    float first = float(tap);
    float first_weight = exp(first * first * denominator);
    float second_weight =
        tap < radius ? exp((first + 1.0) * (first + 1.0) * denominator) : 0.0;
    float weight = first_weight + second_weight;
    float2 offset =
        (first * first_weight + (first + 1.0) * second_weight) / weight * direction;
    sum += (backdrop_sample_mirrored(source, params, position + offset, extent) +
            backdrop_sample_mirrored(source, params, position - offset, extent)) *
           weight;
    total += 2.0 * weight;
  }
  return sum / total;
}

fragment float4 backdrop_blur_horizontal_fragment(
    BackdropFullscreenOutput input [[stage_in]],
    constant BackdropBlurParams *params [[buffer(BACKDROP_BLUR_PARAMS)]],
    texture2d<float> source [[texture(BACKDROP_BLUR_SOURCE)]]) {
  return backdrop_gaussian_blur(source, params, input.position.xy, float2(1.0, 0.0));
}

fragment float4 backdrop_blur_vertical_fragment(
    BackdropFullscreenOutput input [[stage_in]],
    constant BackdropBlurParams *params [[buffer(BACKDROP_BLUR_PARAMS)]],
    texture2d<float> source [[texture(BACKDROP_BLUR_SOURCE)]]) {
  return backdrop_gaussian_blur(source, params, input.position.xy, float2(0.0, 1.0));
}

struct BackdropCompositeOutput {
  float4 position [[position]];
};

vertex BackdropCompositeOutput backdrop_composite_vertex(
    uint vertex_id [[vertex_id]],
    constant BackdropBlurParams *params [[buffer(BACKDROP_BLUR_PARAMS)]]) {
  float2 unit = float2(float(vertex_id & 1u), 0.5 * float(vertex_id & 2u));
  float2 origin = max(params->bounds.xy, params->content_mask.xy);
  float2 corner = min(params->bounds.xy + params->bounds.zw,
                      params->content_mask.xy + params->content_mask.zw);
  float2 position = origin + unit * max(corner - origin, float2(0.0));
  return BackdropCompositeOutput{float4(
      position / params->viewport_size * float2(2.0, -2.0) + float2(-1.0, 1.0),
      0.0, 1.0)};
}

// The signed distance from the rounded bounds, negative inside.
float backdrop_rounded_rect_distance(float2 point,
                                     constant BackdropBlurParams *params) {
  float2 half_size = params->bounds.zw * 0.5;
  float2 center_to_point = point - (params->bounds.xy + half_size);
  // Radii in the order top left, top right, bottom right, bottom left.
  float radius;
  if (center_to_point.x < 0.0) {
    radius = center_to_point.y < 0.0 ? params->corner_radii.x : params->corner_radii.w;
  } else {
    radius = center_to_point.y < 0.0 ? params->corner_radii.y : params->corner_radii.z;
  }
  float2 corner_to_point = fabs(center_to_point) - half_size + float2(radius);
  return length(max(corner_to_point, float2(0.0))) +
         min(max(corner_to_point.x, corner_to_point.y), 0.0) - radius;
}

// The CSS `saturate()` color matrix, from the Filter Effects specification.
float3 backdrop_saturate(float3 color, float amount) {
  float3 r = float3(0.213 + 0.787 * amount, 0.715 - 0.715 * amount, 0.072 - 0.072 * amount);
  float3 g = float3(0.213 - 0.213 * amount, 0.715 + 0.285 * amount, 0.072 - 0.072 * amount);
  float3 b = float3(0.213 - 0.213 * amount, 0.715 - 0.715 * amount, 0.072 + 0.928 * amount);
  return float3(dot(r, color), dot(g, color), dot(b, color));
}

fragment float4 backdrop_composite_fragment(
    BackdropCompositeOutput input [[stage_in]],
    constant BackdropBlurParams *params [[buffer(BACKDROP_BLUR_PARAMS)]],
    texture2d<float> source [[texture(BACKDROP_BLUR_SOURCE)]]) {
  float2 texel = (input.position.xy - params->capture_origin) / params->downsample;
  float4 color = backdrop_sample(source, texel, params->blurred_size,
                                 params->blurred_texture_size);
  if (params->saturation != 1.0) {
    float3 saturated = backdrop_saturate(color.rgb, params->saturation);
    // Premultiplied channels can't exceed their alpha.
    float limit = params->premultiplied_alpha != 0 ? color.a : 1.0;
    color = float4(clamp(saturated, float3(0.0), float3(limit)), color.a);
  }
  float coverage =
      saturate(0.5 - backdrop_rounded_rect_distance(input.position.xy, params)) *
      params->opacity;
  if (params->premultiplied_alpha != 0) {
    return color * coverage;
  }
  return float4(color.rgb, coverage);
}

// Copies a frame drawn offscreen, for targets that can't be copied from, to the target.
fragment float4 backdrop_present_fragment(
    BackdropFullscreenOutput input [[stage_in]],
    texture2d<float> source [[texture(BACKDROP_BLUR_SOURCE)]]) {
  return source.read(uint2(input.position.xy));
}
