// Puts the blurred frame back within a panel of glass, in place of what is
// there: the pipeline blends it by the panel's opacity, and what lies outside
// the panel's corners or a rounded clip around it is left as it is.
// `rounded_clip::CLIP_WGSL` is appended.

struct Panel {
    // Left, top, right and bottom, in the frame's pixels.
    bounds: vec4<f32>,
    // The part of the panel that shows.
    visible: vec4<f32>,
    // Top left, top right, bottom right and bottom left.
    corner_radii: vec4<f32>,
    // The part of the frame that the blurred texture holds.
    source: vec4<f32>,
    viewport: vec2<f32>,
    // How much of what is there it replaces: the blend constant.
    opacity: f32,
    // How vivid the blur is.
    saturation: f32,
};

@group(0) @binding(0) var<uniform> panel: Panel;
@group(1) @binding(0) var t_blurred: texture_2d<f32>;
@group(1) @binding(1) var s_blurred: sampler;

@vertex
fn vs_glass(@builtin(vertex_index) vertex_id: u32) -> @builtin(position) vec4<f32> {
    let unit = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
    let position = mix(panel.visible.xy, panel.visible.zw, unit) / panel.viewport;
    return vec4<f32>(position * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

fn outside_corners(position: vec2<f32>) -> bool {
    let half_size = (panel.bounds.zw - panel.bounds.xy) / 2.0;
    let from_center = position - panel.bounds.xy - half_size;
    let right = from_center.x >= 0.0;
    let bottom = from_center.y >= 0.0;
    let top_radius = select(panel.corner_radii.x, panel.corner_radii.y, right);
    let bottom_radius = select(panel.corner_radii.w, panel.corner_radii.z, right);
    let radius = select(top_radius, bottom_radius, bottom);
    let into_corner = abs(from_center) - half_size + radius;
    return into_corner.x > 0.0 && into_corner.y > 0.0 && length(into_corner) > radius;
}

// The blurred frame as the panel shows it: as vivid as it says, and with a grain no
// one sees, always the same in a pixel, which breaks the steps of a smooth blur.
// Colors are premultiplied.
fn finish_glass(color: vec4<f32>, position: vec2<f32>) -> vec4<f32> {
    let gray = vec3<f32>(dot(color.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)));
    let grain = fract(52.9829189 * fract(dot(position, vec2<f32>(0.06711056, 0.00583715)))) - 0.5;
    let vivid = mix(gray, color.rgb, panel.saturation) + grain * 3.0 / 255.0;
    return vec4<f32>(clamp(vivid, vec3<f32>(0.0), vec3<f32>(color.a)), color.a);
}

@fragment
fn fs_glass(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    if (outside_corners(position.xy) || fast_clip_coverage(position.xy) < 0.5) {
        discard;
    }
    let uv = (position.xy - panel.source.xy) / (panel.source.zw - panel.source.xy);
    return finish_glass(textureSampleLevel(t_blurred, s_blurred, uv, 0.0), position.xy);
}
