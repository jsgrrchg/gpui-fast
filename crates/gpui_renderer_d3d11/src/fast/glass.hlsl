
// Glass (`fast/glass.rs`). `rounded_clip_shader_build.rs` appends this file to
// the other shaders.

Texture2D<float4> t_glass: register(t0);
SamplerState s_glass: register(s0);

// `gpui::GlassPass`.
cbuffer GlassPass: register(b3) {
    float2 glass_step;
    uint glass_radius;
    uint glass_pass_pad;
    float4 glass_pass_source;
    float4 glass_weights[17];
};

// `gpui::GlassPanel`.
cbuffer GlassPanel: register(b4) {
    float4 glass_bounds;
    float4 glass_visible;
    float4 glass_corner_radii;
    float4 glass_source;
    float2 glass_viewport;
    float glass_opacity;
    // How vivid the blur is.
    float glass_saturation;
};

struct GlassBlurVarying {
    float4 position: SV_Position;
    float2 uv: TEXCOORD0;
};

// One of the three passes that blur what is beneath the panel, over the whole
// target: the one that shrinks the frame, and those of a gaussian.
GlassBlurVarying glass_blur_vertex(uint vertex_id: SV_VertexID) {
    float2 unit = float2(float(vertex_id & 1u), 0.5 * float(vertex_id & 2u));
    GlassBlurVarying output;
    output.position = float4(unit * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    output.uv = unit;
    return output;
}

float glass_weight(uint index) {
    return glass_weights[index / 4u][index % 4u];
}

float4 glass_blur_fragment(GlassBlurVarying input): SV_Target {
    float2 uv = glass_pass_source.xy + input.uv * glass_pass_source.zw;
    if (glass_radius == 0u) {
        float2 other = float2(glass_step.x, -glass_step.y);
        return (t_glass.SampleLevel(s_glass, uv + glass_step, 0)
                + t_glass.SampleLevel(s_glass, uv - glass_step, 0)
                + t_glass.SampleLevel(s_glass, uv + other, 0)
                + t_glass.SampleLevel(s_glass, uv - other, 0)) * 0.25;
    }
    float4 sum = t_glass.SampleLevel(s_glass, uv, 0) * glass_weight(0u);
    [loop] for (uint k = 1u; k <= glass_radius; k += 2u) {
        float second = glass_weight(k + 1u);
        float both = glass_weight(k) + second;
        float2 offset = (float(k) + second / both) * glass_step;
        sum += (t_glass.SampleLevel(s_glass, uv + offset, 0)
                + t_glass.SampleLevel(s_glass, uv - offset, 0)) * both;
    }
    return sum;
}

float4 glass_vertex(uint vertex_id: SV_VertexID): SV_Position {
    float2 unit = float2(float(vertex_id & 1u), 0.5 * float(vertex_id & 2u));
    float2 position = lerp(glass_visible.xy, glass_visible.zw, unit) / glass_viewport;
    return float4(position * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
}

bool glass_outside_corners(float2 position) {
    float2 half_size = (glass_bounds.zw - glass_bounds.xy) / 2.0;
    float2 from_center = position - glass_bounds.xy - half_size;
    bool right = from_center.x >= 0.0;
    float top_radius = right ? glass_corner_radii.y : glass_corner_radii.x;
    float bottom_radius = right ? glass_corner_radii.z : glass_corner_radii.w;
    float radius = from_center.y >= 0.0 ? bottom_radius : top_radius;
    float2 into_corner = abs(from_center) - half_size + radius;
    return into_corner.x > 0.0 && into_corner.y > 0.0 && length(into_corner) > radius;
}

// The blurred frame as the panel shows it: as vivid as it says, and with a grain no
// one sees, always the same in a pixel, which breaks the steps of a smooth blur.
// Colors are premultiplied.
float4 finish_glass(float4 color, float2 position) {
    float3 gray = dot(color.rgb, float3(0.2126, 0.7152, 0.0722)).xxx;
    float grain = frac(52.9829189 * frac(dot(position, float2(0.06711056, 0.00583715)))) - 0.5;
    float3 vivid = lerp(gray, color.rgb, glass_saturation) + grain * 3.0 / 255.0;
    return float4(clamp(vivid, 0.0, color.a), color.a);
}

// Puts the blurred frame back within the panel, in place of what is there: the
// pipeline blends it by the panel's opacity, and what lies outside the panel's
// corners or a rounded clip around it is left as it is.
float4 glass_fragment(float4 position: SV_Position): SV_Target {
    if (glass_outside_corners(position.xy) || fast_clip_coverage(position.xy) < 0.5) {
        discard;
    }
    float2 uv = (position.xy - glass_source.xy) / (glass_source.zw - glass_source.xy);
    return finish_glass(t_glass.SampleLevel(s_glass, uv, 0), position.xy);
}
