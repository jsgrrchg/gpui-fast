//! Build-time injection keeps the upstream Metal shader source unchanged.
//! Path tiles apply clip coverage directly to their straight-alpha output.
//! Glass's shaders are added too, and what leaves an element out of a shadow
//! painted around it (gpui's `fast/outer_shadow.rs`).

/// Before what upstream does for an inset shadow, that of one around its element.
const SHADOW_AROUND: &str = "  if (shadow.pad != 0u) {
    Corners_ScaledPixels inside = shadow.corner_radii;
    Bounds_ScaledPixels element = shadow.shape_bounds;
    element.origin.x += inside.top_left;
    element.origin.y += inside.top_right;
    element.size.width -= inside.top_left + inside.bottom_right;
    element.size.height -= inside.top_right + inside.bottom_left;
    alpha *= saturate(0.5 + quad_sdf(input.position.xy, element,
                                     shadow.shape_corner_radii));
  } else if (shadow.inset != 0u) {";

pub fn source(source: &str) -> String {
    let inset = "  if (shadow.inset != 0u) {";
    assert!(source.contains(inset), "upstream shadow_fragment inset");
    let mut source = source.replacen(inset, SHADOW_AROUND, 1);
    for name in [
        "quad_fragment",
        "shadow_fragment",
        "underline_fragment",
        "monochrome_sprite_fragment",
        "polychrome_sprite_fragment",
        "path_tile_fragment",
        "surface_fragment",
        "native_view_fragment",
    ] {
        let start = source
            .find(&format!("fragment float4 {name}("))
            .expect("upstream fragment entry point");
        let body_start = start + source[start..].find('{').unwrap();
        let signature_end = source[..body_start].rfind(')').unwrap();
        let mut depth = 1;
        let mut body_end = body_start + 1;
        for (offset, ch) in source[body_start + 1..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                body_end = body_start + 1 + offset;
                break;
            }
        }
        let body = &source[body_start + 1..body_end];
        let body = mask_returns(body);
        source.replace_range(body_start + 1..body_end, &body);
        source.insert_str(signature_end, ", constant FastRoundedClip *fast_clip_shapes [[buffer(28)]], constant uint &fast_clip_enabled [[buffer(29)]]");
    }
    let helper = r#"
struct FastRoundedClip {
  float4 bounds;
  float4 horizontal;
  float4 vertical;
};
// An edge fade (gpui's fast/edge_fade.rs): how deep it is inside the top, right, bottom
// and left edges, easing in.
float fast_edge_fade(float2 local, float2 extent, float4 bands) {
  float ramp = 1;
  if (bands.x > 0) ramp = min(ramp, clamp(local.y / bands.x, 0.0f, 1.0f));
  if (bands.y > 0) ramp = min(ramp, clamp((extent.x - local.x) / bands.y, 0.0f, 1.0f));
  if (bands.z > 0) ramp = min(ramp, clamp((extent.y - local.y) / bands.z, 0.0f, 1.0f));
  if (bands.w > 0) ramp = min(ramp, clamp(local.x / bands.w, 0.0f, 1.0f));
  return ramp * ramp;
}
float fast_rounded_clip_coverage(float2 position, constant FastRoundedClip &shape) {
  float2 extent = shape.bounds.zw - shape.bounds.xy;
  if (extent.x <= 0 || extent.y <= 0) return 0;
  float2 local = position - shape.bounds.xy;
  float distance = max(max(-local.x, -local.y), max(local.x - extent.x, local.y - extent.y));
  if (shape.horizontal.x < 0) return clamp(0.5f - distance, 0.0f, 1.0f) * fast_edge_fade(local, extent, shape.vertical);
  for (uint corner = 0; corner < 4; ++corner) {
    float2 radius = float2(shape.horizontal[corner], shape.vertical[corner]);
    if (radius.x <= 0 || radius.y <= 0) continue;
    bool right = corner == 1 || corner == 2;
    bool bottom = corner >= 2;
    float2 inward = float2(right ? extent.x - local.x : local.x, bottom ? extent.y - local.y : local.y);
    if (inward.x < radius.x && inward.y < radius.y) {
      float2 q = (inward - radius) / radius;
      float length_q = length(q);
      float gradient = length(q / radius) / max(length_q, 0.000001f);
      distance = max(distance, (length_q - 1) / max(gradient, 0.000001f));
    }
  }
  return clamp(0.5f - distance, 0.0f, 1.0f);
}
float4 fast_rounded_clip_color(float4 color, float2 position, constant FastRoundedClip *shapes, uint count, bool premultiplied) {
  float coverage = 1;
  for (uint index = 0; index < count; ++index) {
    coverage = min(coverage, fast_rounded_clip_coverage(position, shapes[index]));
  }
  if (premultiplied) color.rgb *= coverage;
  color.a *= coverage;
  return color;
}
"#;
    let offset = source.find("using namespace metal;").unwrap() + "using namespace metal;".len();
    source.insert_str(offset, helper);
    source.push_str(include_str!("glass.metal"));
    source
}

#[cfg(not(feature = "runtime_shaders"))]
pub fn stage(input: impl AsRef<std::path::Path>, output: impl AsRef<std::path::Path>) {
    std::fs::write(output, source(&std::fs::read_to_string(input).unwrap())).unwrap();
}

fn mask_returns(body: &str) -> String {
    let mut result = String::new();
    let mut remaining = body;
    while let Some(start) = remaining.find("return ") {
        let end = start
            + remaining[start..]
                .find(';')
                .expect("fragment return semicolon");
        result.push_str(&remaining[..start]);
        result.push_str(&format!("return fast_rounded_clip_color({}, input.position.xy, fast_clip_shapes, fast_clip_enabled, false);", &remaining[start + 7..end]));
        remaining = &remaining[end + 1..];
    }
    result.push_str(remaining);
    result
}
