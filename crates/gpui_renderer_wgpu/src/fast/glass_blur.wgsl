// One of the two passes of a gaussian blur, over the whole target: across,
// from what the frame holds into a smaller texture, and then down.

struct Blur {
    // Where the next sample lies, in texture coordinates.
    step: vec2<f32>,
    // How many samples the kernel takes on each side.
    radius: u32,
    // Whether consecutive samples are a texel apart, and so can be taken in
    // pairs, the sampler weighing them.
    paired: u32,
    // The kernel from its middle outwards: it is symmetric, and adds up to 1.
    weights: array<vec4<f32>, 33>,
};

@group(0) @binding(0) var<uniform> blur: Blur;
@group(1) @binding(0) var t_source: texture_2d<f32>;
@group(1) @binding(1) var s_source: sampler;

struct Varying {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_glass_blur(@builtin(vertex_index) vertex_id: u32) -> Varying {
    let unit = vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
    var out = Varying();
    out.position = vec4<f32>(unit * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    out.uv = unit;
    return out;
}

// Not every WebGL driver indexes a vector with a variable.
fn weight(index: u32) -> f32 {
    let four = blur.weights[index / 4u];
    let lane = index % 4u;
    if (lane == 0u) { return four.x; }
    if (lane == 1u) { return four.y; }
    if (lane == 2u) { return four.z; }
    return four.w;
}

fn sample(uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(t_source, s_source, uv, 0.0);
}

@fragment
fn fs_glass_blur(input: Varying) -> @location(0) vec4<f32> {
    var sum = sample(input.uv) * weight(0u);
    if (blur.paired != 0u) {
        for (var k = 1u; k <= blur.radius; k += 2u) {
            let far = weight(k + 1u);
            let both = weight(k) + far;
            let offset = (f32(k) + far / both) * blur.step;
            sum += (sample(input.uv + offset) + sample(input.uv - offset)) * both;
        }
        return sum;
    }
    for (var k = 1u; k <= blur.radius; k += 1u) {
        let offset = f32(k) * blur.step;
        sum += (sample(input.uv + offset) + sample(input.uv - offset)) * weight(k);
    }
    return sum;
}
