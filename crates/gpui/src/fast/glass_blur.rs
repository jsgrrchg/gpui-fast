//! How the renderers blur what is beneath a panel of glass (`fast::glass`):
//! what is the same in all of them, which draw nothing here.
//!
//! The part of the frame the blur reaches is copied out, and blurred with a
//! gaussian in two passes, across and then down, in a texture half as
//! large a side for a wide blur. The panel then shows the blurred copy. The
//! structures the shaders read are laid out alike in WGSL, Metal and HLSL.

use crate::{
    Bounds, PolychromeSprite, PrimitiveBatch, ScaledPixels, Scene,
    fast::glass::{Glass, is_glass_texture, reach},
};

/// How many samples a pass takes on each side of a pixel at most.
const MAX_RADIUS: usize = 128;
const KERNEL_VECTORS: usize = (MAX_RADIUS + 1).div_ceil(4);
/// The widest deviation the kernel holds, in samples.
const MAX_SIGMA: f32 = (MAX_RADIUS / 3) as f32;
/// The deviation, in pixels, from which the blurred texture is half as large
/// as the frame, a side. The sampler then takes the mean of the pixels that
/// fall in one of its own. Were it smaller, it would leave some out, and lines
/// of text would flicker through the glass they move under.
const HALVED_FROM: f32 = 16.;
/// Textures are made this much larger than needed at most, a side, so that a
/// panel that changes size a little keeps its own.
const QUANTUM: u32 = 256;
/// Frames without glass after which the textures are let go.
const KEEP_FRAMES: u32 = 30;

/// What a pass's shader reads.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GlassPass {
    /// Where the next sample lies, in texture coordinates.
    pub step: [f32; 2],
    /// How many samples the kernel takes on each side.
    pub radius: u32,
    /// Whether consecutive samples are a texel apart, and so can be taken in
    /// pairs, the sampler weighing them.
    pub paired: u32,
    /// The kernel from its middle outwards.
    pub weights: [[f32; 4]; KERNEL_VECTORS],
}

/// What the panel's shader reads. Rectangles are left, top, right and bottom.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GlassPanel {
    /// The panel, in the frame's pixels.
    pub bounds: [f32; 4],
    /// The part of the panel that shows.
    pub visible: [f32; 4],
    /// Top left, top right, bottom right and bottom left.
    pub corner_radii: [f32; 4],
    /// The part of the frame that the blurred texture holds.
    pub source: [f32; 4],
    /// The frame's size.
    pub viewport: [f32; 2],
    /// How much of what is beneath the blur replaces.
    pub opacity: f32,
    pub(crate) pad: f32,
}

impl GlassPass {
    /// The bytes the shader reads.
    pub fn as_bytes(&self) -> &[u8] {
        // SAFETY: a `repr(C)` structure of `f32` and `u32` without padding.
        unsafe { std::slice::from_raw_parts((self as *const Self).cast(), size_of::<Self>()) }
    }
}

impl GlassPanel {
    /// The bytes the shader reads.
    pub fn as_bytes(&self) -> &[u8] {
        // SAFETY: a `repr(C)` structure of `f32` without padding.
        unsafe { std::slice::from_raw_parts((self as *const Self).cast(), size_of::<Self>()) }
    }
}

/// The sizes of the textures a panel is blurred in, which are kept for the
/// next one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlassTextures {
    /// The part of the frame, copied.
    pub copy: [u32; 2],
    /// Blurred across, and across and down.
    pub blurred: [u32; 2],
    downsample: u32,
}

/// How a panel is blurred.
#[derive(Clone, Copy, Debug)]
pub struct GlassBlur {
    /// The textures it takes: those kept, if they do.
    pub textures: GlassTextures,
    /// Where in the frame the copy starts. It fills its texture.
    pub origin: [u32; 2],
    /// From the copy to the smaller texture.
    pub across: GlassPass,
    /// The pixels of its target the pass has to draw: left, top, right and bottom.
    pub across_region: [u32; 4],
    /// From there to another of its size.
    pub down: GlassPass,
    /// The pixels of its target the pass has to draw.
    pub down_region: [u32; 4],
    /// Drawing the panel with what results.
    pub panel: GlassPanel,
}

impl GlassBlur {
    /// How to blur what is beneath `glass` in a frame of `frame` pixels, with
    /// the textures `kept` if they serve. `None` if the panel is off the frame.
    pub fn new(glass: &Glass, frame: [u32; 2], kept: Option<GlassTextures>) -> Option<Self> {
        let widest = MAX_SIGMA * 2.;
        let sigma = glass.blur_radius.0.clamp(1., widest);
        let visible = edges(glass.visible());
        let needed = padded(visible, frame, reach(ScaledPixels(sigma)).0)?;
        let downsample = if sigma >= HALVED_FROM { 2 } else { 1 };

        let needed_size = [needed[2] - needed[0], needed[3] - needed[1]];
        let serves = |kept: &GlassTextures| {
            kept.downsample == downsample
                && (0..2).all(|axis| (needed_size[axis]..=frame[axis]).contains(&kept.copy[axis]))
        };
        let textures = kept.filter(serves).unwrap_or_else(|| {
            let copy =
                [0, 1].map(|axis| needed_size[axis].next_multiple_of(QUANTUM).min(frame[axis]));
            GlassTextures {
                copy,
                blurred: copy.map(|side: u32| side.div_ceil(downsample)),
                downsample,
            }
        });

        // The copy fills its texture, so that beyond an edge of the texture
        // lies an edge of the frame, or nothing the blur reaches.
        let origin = [0, 1].map(|axis| needed[axis].min(frame[axis] - textures.copy[axis]));
        let source = [
            origin[0],
            origin[1],
            origin[0] + textures.copy[0],
            origin[1] + textures.copy[1],
        ];
        let sigma = sigma / downsample as f32;
        let (radius, weights) = kernel(sigma);
        let (across_region, down_region) = regions(visible, source, textures.blurred, radius);
        let radii = glass.corner_radii;
        Some(Self {
            textures,
            origin,
            across: GlassPass {
                step: [downsample as f32 / textures.copy[0] as f32, 0.],
                radius: radius as u32,
                paired: (downsample == 1) as u32,
                weights,
            },
            across_region,
            down: GlassPass {
                step: [0., 1. / textures.blurred[1] as f32],
                radius: radius as u32,
                paired: 1,
                weights,
            },
            down_region,
            panel: GlassPanel {
                bounds: edges(glass.bounds),
                visible,
                corner_radii: [
                    radii.top_left.0,
                    radii.top_right.0,
                    radii.bottom_right.0,
                    radii.bottom_left.0,
                ],
                source: source.map(|edge| edge as f32),
                viewport: frame.map(|side| side as f32),
                opacity: glass.opacity,
                pad: 0.,
            },
        })
    }
}

/// Counts the frames without glass, for a renderer to let go of its textures.
#[derive(Clone, Copy, Debug, Default)]
pub struct GlassUse {
    drawn: bool,
    idle_frames: u32,
}

impl GlassUse {
    /// Notes that the frame being drawn has glass.
    pub fn note(&mut self) {
        self.drawn = true;
    }

    /// Starts a frame, and says whether to let go of the textures.
    pub fn begin_frame(&mut self) -> bool {
        self.idle_frames = match std::mem::take(&mut self.drawn) {
            true => 0,
            false => self.idle_frames.saturating_add(1),
        };
        self.idle_frames == KEEP_FRAMES
    }
}

/// How many of the quads of `scene` are painted before each panel of glass it
/// paints, and before each one in a rounded clip within it. A renderer draws
/// the opaque ones before the rest of the scene, but not over glass that is
/// painted before them.
pub fn quads_before_glass(scene: &Scene) -> Vec<u32> {
    let mut stops = Vec::new();
    if panels(scene) == 0 {
        return stops;
    }
    let mut quads = 0;
    for batch in scene.batches() {
        match batch {
            PrimitiveBatch::Quads(range) => quads += range.len() as u32,
            PrimitiveBatch::PolychromeSprites { range, .. } => {
                let panels: usize = scene.polychrome_sprites[range]
                    .iter()
                    .map(|sprite| panels_of(scene, sprite))
                    .sum();
                stops.extend(std::iter::repeat_n(quads, panels));
            }
            _ => {}
        }
    }
    stops
}

/// The panels of glass drawing `scene` draws, in no order: also those in a
/// rounded clip within it.
pub fn panels_in(scene: &Scene) -> Vec<Glass> {
    let sprites = scene.polychrome_sprites.iter();
    sprites
        .flat_map(|sprite| match Glass::of(sprite) {
            Some(glass) => vec![glass],
            None => crate::fast::rounded_clip_scene::content(scene, sprite.tile.texture_id)
                .map_or_else(Vec::new, panels_in),
        })
        .collect()
}

/// How many panels of glass drawing `scene` draws.
fn panels(scene: &Scene) -> usize {
    let sprites = scene.polychrome_sprites.iter();
    sprites.map(|sprite| panels_of(scene, sprite)).sum()
}

fn panels_of(scene: &Scene, sprite: &PolychromeSprite) -> usize {
    let texture = sprite.tile.texture_id;
    if is_glass_texture(texture) {
        return 1;
    }
    crate::fast::rounded_clip_scene::content(scene, texture).map_or(0, panels)
}

/// Left, top, right and bottom.
fn edges(bounds: Bounds<ScaledPixels>) -> [f32; 4] {
    [
        bounds.left().0,
        bounds.top().0,
        bounds.right().0,
        bounds.bottom().0,
    ]
}

/// The pixels of a frame of `size` within `padding` of `visible`, if any.
fn padded(visible: [f32; 4], size: [u32; 2], padding: f32) -> Option<[u32; 4]> {
    let mut out = [0; 4];
    for axis in 0..2 {
        let (start, end) = (visible[axis], visible[axis + 2]);
        if start >= end || end <= 0. || start >= size[axis] as f32 {
            return None;
        }
        out[axis] = (start - padding).floor().max(0.) as u32;
        out[axis + 2] = ((end + padding).ceil() as u32).min(size[axis]);
    }
    Some(out)
}

/// A gaussian of deviation `sigma`, in samples: how many it takes on each side,
/// and its weights from the middle outwards, normalized.
fn kernel(sigma: f32) -> (usize, [[f32; 4]; KERNEL_VECTORS]) {
    let radius = ((sigma * 3.).ceil() as usize).min(MAX_RADIUS);
    let weight = |k: usize| (-((k * k) as f32) / (2. * sigma * sigma)).exp();
    let total = weight(0) + 2. * (1..=radius).map(weight).sum::<f32>();
    let mut weights = [[0.; 4]; KERNEL_VECTORS];
    for k in 0..=radius {
        weights[k / 4][k % 4] = weight(k) / total;
    }
    (radius, weights)
}

/// The pixels each pass has to draw, across and down, of textures of `size`
/// that hold `source` of the frame, for the panel to show `visible`: those it
/// samples, and for the first pass those the second one samples.
fn regions(
    visible: [f32; 4],
    source: [u32; 4],
    size: [u32; 2],
    radius: usize,
) -> ([u32; 4], [u32; 4]) {
    let mut down = [0; 4];
    for axis in 0..2 {
        let start = source[axis] as f32;
        let scale = size[axis] as f32 / (source[axis + 2] as f32 - start);
        // A pixel more on each side, as the panel samples between pixels.
        down[axis] = (((visible[axis] - start) * scale).floor() - 1.).max(0.) as u32;
        down[axis + 2] =
            ((((visible[axis + 2] - start) * scale).ceil() + 1.) as u32).min(size[axis]);
    }
    let radius = radius as u32 + 1;
    let across = [
        down[0],
        down[1].saturating_sub(radius),
        down[2],
        (down[3] + radius).min(size[1]),
    ];
    (across, down)
}

#[cfg(test)]
mod tests {
    use super::{
        GlassBlur, GlassUse, MAX_RADIUS, MAX_SIGMA, kernel, padded, quads_before_glass, regions,
    };
    use crate::{Bounds, Corners, ScaledPixels, Scene, fast::glass::Glass, point, size};

    #[test]
    fn a_kernel_adds_up_to_one_and_fits() {
        for sigma in [0.5, 1., 3.2, 8., 20., MAX_SIGMA] {
            let (radius, weights) = kernel(sigma);
            assert!(radius <= MAX_RADIUS && radius as f32 >= sigma * 3. - 1.);
            let weights: Vec<f32> = weights.into_iter().flatten().collect();
            let total = weights[0] + 2. * weights[1..].iter().sum::<f32>();
            assert!((total - 1.).abs() < 1e-4, "{sigma}: {total}");
            assert!(weights.windows(2).all(|pair| pair[0] >= pair[1]));
            assert!(weights[radius + 1..].iter().all(|weight| *weight == 0.));
        }
    }

    #[test]
    fn a_panel_off_the_frame_is_not_blurred() {
        let size = [100, 80];
        assert_eq!(padded([10., 10., 30., 30.], size, 5.), Some([5, 5, 35, 35]));
        assert_eq!(
            padded([-20., 60.5, 30., 90.], size, 5.),
            Some([0, 55, 35, 80])
        );
        assert_eq!(padded([100., 10., 130., 30.], size, 5.), None);
        assert_eq!(padded([10., -30., 30., 0.], size, 5.), None);
        assert_eq!(padded([10., 10., 10., 30.], size, 5.), None);
    }

    /// The panel samples between pixels of the second pass, and the second
    /// pass `radius` pixels of the first up and down.
    #[test]
    fn the_passes_draw_every_pixel_sampled() {
        let source = [40, 20, 296, 276];
        for downsample in 1..=2 {
            let size = [256_u32.div_ceil(downsample); 2];
            for visible in [[40., 20., 60., 40.], [100.5, 90.25, 180., 276.]] {
                let (across, down) = regions(visible, source, size, 9);
                for axis in 0..2 {
                    let texel = |at: f32| (at - source[axis] as f32) / downsample as f32;
                    let first = (texel(visible[axis]) - 0.5).floor().max(0.) as u32;
                    let last = texel(visible[axis + 2]).ceil() as u32;
                    assert!(down[axis] <= first);
                    assert!(down[axis + 2] >= last.min(size[axis]));
                }
                assert_eq!((across[0], across[2]), (down[0], down[2]));
                assert!(across[1] <= down[1].saturating_sub(9));
                assert!(across[3] >= (down[3] + 9).min(size[1]));
            }
        }
    }

    fn glass(bounds: [f32; 4], blur_radius: f32) -> Glass {
        let [left, top, right, bottom] = bounds.map(ScaledPixels);
        let bounds = Bounds::from_corners(point(left, top), point(right, bottom));
        Glass {
            bounds,
            content_mask: Bounds::new(
                point(ScaledPixels(0.), ScaledPixels(0.)),
                size(ScaledPixels(2000.), ScaledPixels(2000.)),
            ),
            corner_radii: Corners::default(),
            blur_radius: ScaledPixels(blur_radius),
            opacity: 1.,
        }
    }

    #[test]
    fn a_panel_that_changes_a_little_keeps_its_textures() {
        let frame = [1920, 1080];
        let blur = GlassBlur::new(&glass([300., 200., 500., 300.], 20.), frame, None).unwrap();
        let kept = blur.textures;
        assert_eq!(kept.blurred, kept.copy.map(|side| side.div_ceil(2)));
        let next = |bounds, sigma| GlassBlur::new(&glass(bounds, sigma), frame, Some(kept));
        for bounds in [[310., 220., 520., 310.], [1700., 1000., 1920., 1080.]] {
            let blur = next(bounds, 20.).unwrap();
            assert_eq!(blur.textures, kept);
            // The copy stays within the frame.
            for axis in 0..2 {
                assert!(blur.origin[axis] + kept.copy[axis] <= frame[axis]);
            }
        }
        for (bounds, sigma) in [
            ([300., 200., 900., 300.], 20.),
            ([300., 200., 500., 300.], 4.),
        ] {
            assert_ne!(next(bounds, sigma).unwrap().textures, kept);
        }
    }

    #[test]
    fn quads_are_counted_up_to_each_panel() {
        let mut scene = Scene::default();
        let quad = |scene: &mut Scene, x: f32| {
            let corner = |x, y| point(ScaledPixels(x), ScaledPixels(y));
            let bounds = Bounds::from_corners(corner(x, 0.), corner(x + 10., 10.));
            scene.insert_primitive(crate::Quad {
                bounds,
                content_mask: crate::ContentMask { bounds },
                ..Default::default()
            });
        };
        quad(&mut scene, 0.);
        quad(&mut scene, 50.);
        assert!(quads_before_glass(&scene).is_empty());
        scene.insert_primitive(glass([0., 0., 80., 10.], 1.).sprite());
        quad(&mut scene, 0.);
        scene.insert_primitive(glass([0., 0., 80., 10.], 1.).sprite());
        scene.finish();
        assert_eq!(quads_before_glass(&scene), [2, 3]);
    }

    #[test]
    fn textures_are_let_go_once_nothing_uses_them() {
        let mut state = GlassUse::default();
        state.note();
        let let_go = (0..100).filter(|_| state.begin_frame()).count();
        assert_eq!(let_go, 1);
        for _ in 0..100 {
            state.note();
            assert!(!state.begin_frame());
        }
    }
}
