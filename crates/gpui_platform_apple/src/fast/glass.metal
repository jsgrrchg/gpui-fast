
// Glass (`fast/glass.rs`). `rounded_clip_shader.rs` appends this file to the
// other shaders.

// `gpui::GlassPass`.
struct GlassPass {
  float2 step;
  uint radius;
  uint pad;
  float4 source;
  float4 weights[17];
};

// `gpui::GlassPanel`.
struct GlassPanel {
  float4 bounds;
  float4 visible;
  float4 corner_radii;
  float4 source;
  float2 viewport;
  float opacity;
  float pad;
};

struct GlassBlurVarying {
  float4 position [[position]];
  float2 uv;
};

constexpr sampler glass_sampler(coord::normalized, address::clamp_to_edge,
                                filter::linear);

// One of the three passes that blur what is beneath the panel, over the whole
// target: the one that shrinks the frame, and those of a gaussian.
vertex GlassBlurVarying glass_blur_vertex(uint vertex_id [[vertex_id]]) {
  float2 unit = float2(float(vertex_id & 1u), 0.5 * float(vertex_id & 2u));
  GlassBlurVarying out;
  out.position =
      float4(unit * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
  out.uv = unit;
  return out;
}

fragment float4 glass_blur_fragment(GlassBlurVarying input [[stage_in]],
                                    constant GlassPass &pass [[buffer(0)]],
                                    texture2d<float> source [[texture(0)]]) {
  float2 uv = pass.source.xy + input.uv * pass.source.zw;
  if (pass.radius == 0u) {
    float2 other = float2(pass.step.x, -pass.step.y);
    return (source.sample(glass_sampler, uv + pass.step) +
            source.sample(glass_sampler, uv - pass.step) +
            source.sample(glass_sampler, uv + other) +
            source.sample(glass_sampler, uv - other)) *
           0.25;
  }
  float4 sum = source.sample(glass_sampler, uv) * pass.weights[0][0];
  for (uint k = 1u; k <= pass.radius; k += 2u) {
    float far = pass.weights[(k + 1u) / 4u][(k + 1u) % 4u];
    float both = pass.weights[k / 4u][k % 4u] + far;
    float2 offset = (float(k) + far / both) * pass.step;
    sum += (source.sample(glass_sampler, uv + offset) +
            source.sample(glass_sampler, uv - offset)) *
           both;
  }
  return sum;
}

struct GlassVarying {
  float4 position [[position]];
};

vertex GlassVarying glass_vertex(uint vertex_id [[vertex_id]],
                                 constant GlassPanel &panel [[buffer(0)]]) {
  float2 unit = float2(float(vertex_id & 1u), 0.5 * float(vertex_id & 2u));
  float2 position =
      mix(panel.visible.xy, panel.visible.zw, unit) / panel.viewport;
  GlassVarying out;
  out.position =
      float4(position * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
  return out;
}

bool glass_outside_corners(float2 position, constant GlassPanel &panel) {
  float2 half_size = (panel.bounds.zw - panel.bounds.xy) / 2.0;
  float2 from_center = position - panel.bounds.xy - half_size;
  bool right = from_center.x >= 0.0;
  float radius =
      from_center.y >= 0.0
          ? (right ? panel.corner_radii.z : panel.corner_radii.w)
          : (right ? panel.corner_radii.y : panel.corner_radii.x);
  float2 into_corner = abs(from_center) - half_size + radius;
  return into_corner.x > 0.0 && into_corner.y > 0.0 &&
         length(into_corner) > radius;
}

// Puts the blurred frame back within the panel, in place of what is there: the
// pipeline blends it by the panel's opacity, and what lies outside the panel's
// corners or a rounded clip around it is left as it is.
fragment float4 glass_fragment(
    GlassVarying input [[stage_in]], constant GlassPanel &panel [[buffer(0)]],
    texture2d<float> blurred [[texture(0)]],
    constant FastRoundedClip *clips [[buffer(28)]],
    constant uint &clip_count [[buffer(29)]]) {
  float2 position = input.position.xy;
  bool outside = glass_outside_corners(position, panel);
  for (uint index = 0; index < clip_count; ++index) {
    outside =
        outside || fast_rounded_clip_coverage(position, clips[index]) < 0.5;
  }
  if (outside) {
    discard_fragment();
  }
  float2 uv =
      (position - panel.source.xy) / (panel.source.zw - panel.source.xy);
  return blurred.sample(glass_sampler, uv);
}
