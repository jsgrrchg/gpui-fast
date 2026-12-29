//! How the renderers blur what is beneath a panel of glass (`fast::glass`):
//! what is the same in all of them, which draw nothing here.
//!
//! The part of the frame the blur reaches is shrunk, to a quarter of its size
//! a side for a wide blur, and blurred there with a gaussian in two passes,
//! across and then down. The panel then shows the result, enlarged. That takes
//! two small textures, which every panel of a frame uses in turn. All of it is
//! done anew each frame, so glass never shows what was there before. The
//! structures the shaders read are laid out alike in WGSL, Metal and HLSL.

use crate::{
    Bounds, PolychromeSprite, PrimitiveBatch, ScaledPixels, Scene,
    fast::glass::{Glass, is_glass_texture},
};

/// How many samples a pass takes on each side of a pixel at most.
const MAX_RADIUS: usize = 64;
const KERNEL_VECTORS: usize = (MAX_RADIUS + 1).div_ceil(4);
/// The widest deviation the kernel holds, in samples.
const MAX_SIGMA: f32 = (MAX_RADIUS / 3) as f32;
/// How many times smaller than the frame it can be blurred, a side.
const SHRINKS: [u32; 3] = [4, 2, 1];
/// The deviation, in samples, that has to be left for the frame to be shrunk.
/// With less, what is under the glass would be seen to flicker as it moves
/// from one of the smaller texture's pixels to the next.
const LEAST_SIGMA: f32 = 8.;
/// Textures are made this much larger than needed at most, a side, so that a
/// panel that changes size a little keeps its own.
const QUANTUM: u32 = 64;
/// How large a texture any device can make, a side.
const ANY_DEVICE: u32 = 2048;
/// How many frames textures that are not needed are kept for.
const KEEP_FRAMES: u32 = 30;

/// What a pass's shader reads.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GlassPass {
    /// Where the next sample lies, in texture coordinates.
    pub step: [f32; 2],
    /// How many samples the kernel takes on each side, a texel apart, so that
    /// they can be taken in pairs, the sampler weighing them. With none, the
    /// pass is the one that shrinks: the mean of four samples, a step away
    /// across and down.
    pub radius: u32,
    pub(crate) pad: u32,
    /// What the whole of its target stands for in the texture it reads: where
    /// it starts, and its size, in texture coordinates.
    pub source: [f32; 4],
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
    /// How vivid the blur is.
    pub saturation: f32,
}

impl GlassPass {
    /// A pass that takes each pixel of a texture of its target's size as it is.
    pub fn unblurred() -> Self {
        Self {
            step: [0.; 2],
            radius: 0,
            pad: 0,
            source: [0., 0., 1., 1.],
            weights: [[0.; 4]; KERNEL_VECTORS],
        }
    }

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

/// How a panel is blurred.
#[derive(Clone, Copy, Debug)]
pub struct GlassBlur {
    /// The size of the two textures it takes.
    pub textures: [u32; 2],
    /// The passes, and the pixels of its target each has to draw: left, top,
    /// right and bottom. The first shrinks the frame into the first texture,
    /// the second blurs that across into the second one, and the third blurs
    /// this one down into the first.
    pub passes: [(GlassPass, [u32; 4]); 3],
    /// Drawing the panel with what results.
    pub panel: GlassPanel,
}

/// A copy of a part of the frame, to blur in its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlassCopy {
    /// The size of the texture it takes.
    pub texture: [u32; 2],
    /// The part of the frame to copy: left, top, right and bottom.
    pub from: [u32; 4],
    /// Where in the texture it starts.
    pub to: [u32; 2],
}

impl GlassBlur {
    /// How to blur what is beneath `glass` in a frame of `frame` pixels. `None`
    /// if the panel is off the frame.
    pub fn new(glass: &Glass, frame: [u32; 2], glass_use: &mut GlassUse) -> Option<Self> {
        let sigma = glass.blur_radius.0;
        let sigma = sigma.clamp(1., MAX_SIGMA * SHRINKS[0] as f32);
        let enough = |by: &u32| sigma >= LEAST_SIGMA * *by as f32;
        let shrink = SHRINKS.into_iter().find(enough).unwrap_or(1);
        let (radius, weights) = kernel(sigma / shrink as f32);
        let visible = edges(glass.visible());

        // The smaller textures' pixels stand for squares of the frame's that
        // are the same wherever the panel is, for it to show the same as it
        // moves. They go on past the frame's edges, whose pixels the sampler
        // repeats there.
        let mut start = [0; 2];
        let mut needed = [0; 2];
        let mut most = [0; 2];
        for axis in 0..2 {
            let first = visible[axis].max(0.);
            let last = visible[axis + 2].min(frame[axis] as f32);
            if first >= last {
                return None;
            }
            // The panel samples between pixels: one more on each side.
            let margin = radius as i32 + 1;
            start[axis] = (first / shrink as f32).floor() as i32 - margin;
            let end = (last / shrink as f32).ceil() as i32 + margin;
            needed[axis] = (end - start[axis]) as u32;
            // A device can make a texture as large as the frame. One that is
            // just as large needs nothing past its edges.
            let beyond = 2 * (MAX_RADIUS as u32 + 2);
            most[axis] = match frame[axis] + beyond <= ANY_DEVICE {
                true => ANY_DEVICE,
                false => frame[axis],
            };
            if needed[axis] > most[axis] {
                start[axis] = 0;
                needed[axis] = most[axis];
            }
        }
        let textures = glass_use.textures(needed, most);

        let source = [
            start[0] * shrink as i32,
            start[1] * shrink as i32,
            start[0] * shrink as i32 + (textures[0] * shrink) as i32,
            start[1] * shrink as i32 + (textures[1] * shrink) as i32,
        ]
        .map(|edge| edge as f32);
        let mut shrinking = GlassPass::unblurred();
        // Four pixels a side are four samples, each between four of them. The
        // sampler takes the mean of two a side by itself.
        let away = if shrink == 4 { 1. } else { 0. };
        shrinking.read(source, [away; 2], frame.map(|side| side as f32));
        let blur = |step| GlassPass {
            step,
            radius: radius as u32,
            weights,
            ..GlassPass::unblurred()
        };
        // What the panel samples, and what the pass before it samples for that.
        // An axis the frame's edges cut has no margin, but nothing is lost by
        // drawing all of it.
        let inner = |axis: usize| match start[axis] {
            0 if needed[axis] == most[axis] => (0, needed[axis]),
            _ => (radius as u32, needed[axis] - radius as u32),
        };
        let (left, right) = inner(0);
        let (top, bottom) = inner(1);
        let radii = glass.corner_radii;
        Some(Self {
            textures,
            passes: [
                (shrinking, [0, 0, needed[0], needed[1]]),
                (
                    blur([1. / textures[0] as f32, 0.]),
                    [left, 0, right, needed[1]],
                ),
                (
                    blur([0., 1. / textures[1] as f32]),
                    [left, top, right, bottom],
                ),
            ],
            panel: GlassPanel {
                bounds: edges(glass.bounds),
                visible,
                corner_radii: [
                    radii.top_left.0,
                    radii.top_right.0,
                    radii.bottom_right.0,
                    radii.bottom_left.0,
                ],
                source,
                viewport: frame.map(|side| side as f32),
                opacity: glass.opacity,
                saturation: glass.saturation,
            },
        })
    }

    /// For a renderer that cannot sample the frame: has the first pass read a
    /// copy of the part of it that it takes, in a texture of `kept` pixels if
    /// that serves.
    pub fn copy_first(&mut self, kept: Option<[u32; 2]>) -> GlassCopy {
        let frame = self.panel.viewport.map(|side| side as u32);
        let (shrinking, [_, _, width, height]) = &mut self.passes[0];
        let [left, top, right, bottom] = self.panel.source;
        let shrink = (right - left) / self.textures[0] as f32;
        debug_assert_eq!(shrink, (bottom - top) / self.textures[1] as f32);
        let mut copy = GlassCopy {
            texture: [0; 2],
            from: [0; 4],
            to: [0; 2],
        };
        let mut start = [0.; 2];
        for (axis, (from, len)) in [(left, *width), (top, *height)].into_iter().enumerate() {
            let first = from.max(0.) as u32;
            let last = ((from + len as f32 * shrink) as u32).min(frame[axis]);
            let needed = last - first;
            let kept = kept.map_or(0, |kept| kept[axis]);
            copy.texture[axis] = match (needed..=frame[axis]).contains(&kept) {
                true => kept,
                false => needed.next_multiple_of(QUANTUM * 4).min(frame[axis]),
            };
            // Beyond an edge of the texture lies an edge of the frame, or
            // nothing the pass reads.
            let origin = first.min(frame[axis] - copy.texture[axis]);
            copy.from[axis] = first;
            copy.from[axis + 2] = last;
            copy.to[axis] = first - origin;
            start[axis] = origin as f32;
        }
        let source = [
            left - start[0],
            top - start[1],
            right - start[0],
            bottom - start[1],
        ];
        let away = if shrink == 4. { 1. } else { 0. };
        shrinking.read(source, [away; 2], copy.texture.map(|side| side as f32));
        copy
    }
}

impl GlassPass {
    /// Has its target stand for `source` of a texture of `size`, and its
    /// samples be `step` apart: all in the texture's pixels.
    fn read(&mut self, source: [f32; 4], step: [f32; 2], size: [f32; 2]) {
        let [left, top, right, bottom] = source;
        self.source = [
            left / size[0],
            top / size[1],
            (right - left) / size[0],
            (bottom - top) / size[1],
        ];
        self.step = [step[0] / size[0], step[1] / size[1]];
    }
}

/// How large the textures that glass is blurred in are to be, from one frame to
/// the next: enough for every panel drawn of late, for them to share.
#[derive(Clone, Copy, Debug, Default)]
pub struct GlassUse {
    kept: [u32; 2],
    /// The largest needed since `frames` ago.
    needed: [u32; 2],
    frames: u32,
}

impl GlassUse {
    /// The size of textures that hold `needed` pixels, and `most` at most.
    fn textures(&mut self, needed: [u32; 2], most: [u32; 2]) -> [u32; 2] {
        let serve = (0..2).all(|axis| (needed[axis]..=most[axis]).contains(&self.kept[axis]));
        for axis in 0..2 {
            let needed = needed[axis].next_multiple_of(QUANTUM);
            self.needed[axis] = self.needed[axis].max(needed);
            if !serve {
                self.kept[axis] = self.kept[axis].max(needed).min(most[axis]);
            }
        }
        self.kept
    }

    /// Starts a frame, and says whether to let go of the textures: there has
    /// been no glass for a while. When there has been much less of it than they
    /// hold, the next ones are smaller.
    pub fn begin_frame(&mut self) -> bool {
        self.frames += 1;
        if self.frames < KEEP_FRAMES {
            return false;
        }
        self.frames = 0;
        let needed = std::mem::take(&mut self.needed);
        let area = |size: [u32; 2]| size[0] as u64 * size[1] as u64;
        let let_go = area(needed) == 0 && area(self.kept) > 0;
        if area(needed) * 2 <= area(self.kept) {
            self.kept = needed;
        }
        let_go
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

#[cfg(test)]
mod tests {
    use super::{
        GlassBlur, GlassPass, GlassUse, KEEP_FRAMES, MAX_RADIUS, MAX_SIGMA, kernel,
        quads_before_glass,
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

    fn glass(bounds: [f32; 4], blur_radius: f32) -> Glass {
        let [left, top, right, bottom] = bounds.map(ScaledPixels);
        let bounds = Bounds::from_corners(point(left, top), point(right, bottom));
        Glass {
            bounds,
            content_mask: Bounds::new(
                point(ScaledPixels(-5000.), ScaledPixels(-5000.)),
                size(ScaledPixels(20000.), ScaledPixels(20000.)),
            ),
            corner_radii: Corners::default(),
            blur_radius: ScaledPixels(blur_radius),
            opacity: 1.,
            saturation: 1.,
        }
    }

    #[test]
    fn a_panel_off_the_frame_is_not_blurred() {
        let blurs = |bounds| {
            GlassBlur::new(&glass(bounds, 5.), [100, 80], &mut GlassUse::default()).is_some()
        };
        assert!(blurs([10., 10., 30., 30.]));
        assert!(blurs([-20., 60.5, 30., 90.]));
        assert!(!blurs([100., 10., 130., 30.]));
        assert!(!blurs([10., -30., 30., 0.]));
        assert!(!blurs([10., 10., 10., 30.]));
    }

    /// Each pass draws every pixel the next one samples that is not past an
    /// edge of the texture, where that is an edge of the frame too, and the
    /// smaller texture's pixels are in the same places wherever the panel is.
    #[test]
    fn the_passes_draw_every_pixel_sampled() {
        let frames = [[300, 200], [1921, 1083], [2048, 1990], [5120, 2881]];
        for frame in frames {
            let [width, height] = frame.map(|side| side as f32);
            for bounds in [
                [40., 20., 60., 40.],
                [100.5, 90.25, 180., 190.],
                [-30., 0., width, height + 10.],
                [width - 21., height - 7., width, height],
            ] {
                for (sigma, shrink) in [(1., 1.), (15.9, 1.), (16., 2.), (32., 4.), (500., 4.)] {
                    let mut glass_use = GlassUse::default();
                    // The textures are larger than this panel needs.
                    let larger = glass([0., 0., 280., 190.], 12.);
                    GlassBlur::new(&larger, frame, &mut glass_use).unwrap();
                    let mut blur =
                        GlassBlur::new(&glass(bounds, sigma), frame, &mut glass_use).unwrap();
                    let [(_, first), (across, second), (_, third)] = blur.passes;
                    let [left, top, right, bottom] = blur.panel.source;
                    assert_eq!((right - left) / shrink, blur.textures[0] as f32);
                    assert_eq!((bottom - top) / shrink, blur.textures[1] as f32);
                    assert_eq!((left % shrink, top % shrink), (0., 0.));

                    // The part of `from`'s target sampled by a texel of a
                    // region and `reach` texels around it is drawn.
                    let drawn = |region: [u32; 4], axis: usize, first: f32, last: f32| {
                        let edge = blur.textures[axis] as f32;
                        let ends_with_frame = blur.panel.source[axis] == 0.
                            && blur.textures[axis] as f32 * shrink >= frame[axis] as f32
                            && region[axis + 2] == blur.textures[axis];
                        let (first, last) = match ends_with_frame {
                            true => (first.max(0.), last.min(edge)),
                            false => (first, last),
                        };
                        assert!(region[axis] as f32 <= first, "{frame:?} {bounds:?} {sigma}");
                        assert!(
                            region[axis + 2] as f32 >= last,
                            "{frame:?} {bounds:?} {sigma}"
                        );
                        assert!(region[axis + 2] <= blur.textures[axis]);
                    };
                    let radius = across.radius as f32;
                    for axis in 0..2 {
                        let start = blur.panel.source[axis];
                        let texel = |at: f32| (at.clamp(0., frame[axis] as f32) - start) / shrink;
                        let first_sampled = (texel(bounds[axis]) - 0.5).floor();
                        let last_sampled = (texel(bounds[axis + 2]) + 0.5).ceil();
                        drawn(third, axis, first_sampled, last_sampled);
                    }
                    let [x0, y0, x1, y1] = third.map(|edge| edge as f32);
                    drawn(second, 0, x0, x1);
                    drawn(second, 1, y0 - radius, y1 + radius);
                    let [x0, y0, x1, y1] = second.map(|edge| edge as f32);
                    drawn(first, 0, x0 - radius, x1 + radius);
                    drawn(first, 1, y0, y1);

                    // A copy holds all that the first pass reads of the frame.
                    let sampled = blur.passes[0].0;
                    let copy = blur.copy_first(None);
                    let from_copy = blur.passes[0].0;
                    for axis in 0..2 {
                        let size = copy.texture[axis] as f32;
                        assert!(copy.texture[axis] <= frame[axis]);
                        let origin = copy.from[axis] as f32 - copy.to[axis] as f32;
                        // The same pixels, counted from where the copy starts.
                        let pixels = |pass: &GlassPass, side: f32| {
                            (pass.source[axis] * side, pass.source[axis + 2] * side)
                        };
                        let (start, len) = pixels(&sampled, frame[axis] as f32);
                        let (copy_start, copy_len) = pixels(&from_copy, size);
                        assert!((copy_start + origin - start).abs() < 0.01);
                        assert!((copy_len - len).abs() < 0.01);
                        let end = start + first[axis + 2] as f32 * shrink;
                        assert!(copy.from[axis] as f32 <= start.max(0.) + 0.01);
                        assert!(copy.from[axis + 2] as f32 >= end.min(frame[axis] as f32) - 0.01);
                        // Past an edge the pass reads over lies the frame's.
                        assert!(start > -0.01 || origin == 0.);
                        assert!(
                            end < frame[axis] as f32 + 0.01 || origin + size == frame[axis] as f32
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn panels_share_textures_that_grow_to_hold_each() {
        let frame = [3840, 2160];
        let mut glass_use = GlassUse::default();
        let mut blur = |bounds, sigma| {
            GlassBlur::new(&glass(bounds, sigma), frame, &mut glass_use)
                .unwrap()
                .textures
        };
        let composer = ([900., 1700., 3000., 2100.], 48.);
        let sidebar = ([0., 0., 640., 2160.], 48.);
        let pill = ([900., 1600., 1100., 1660.], 8.);
        for (bounds, sigma) in [composer, sidebar, pill] {
            blur(bounds, sigma);
        }
        let all = blur(composer.0, composer.1);
        // Two of them hold much less than the frame, and serve every panel
        // from then on.
        assert!((all[0] * all[1] * 2) as f32 <= 0.1 * (frame[0] * frame[1]) as f32);
        for (bounds, sigma) in [composer, sidebar, pill] {
            assert_eq!(blur(bounds, sigma), all);
        }
    }

    #[test]
    fn textures_are_let_go_once_nothing_uses_them() {
        let mut glass_use = GlassUse::default();
        let frame = [3840, 2160];
        let draw = |glass_use: &mut GlassUse, bounds| {
            let let_go = glass_use.begin_frame();
            let blur = GlassBlur::new(&glass(bounds, 8.), frame, glass_use).unwrap();
            (let_go, blur.textures)
        };
        let (_, large) = draw(&mut glass_use, [0., 0., 3000., 2000.]);
        // A smaller panel alone gets smaller ones after a while, once.
        let small: Vec<_> = (0..KEEP_FRAMES * 4)
            .map(|_| draw(&mut glass_use, [0., 0., 300., 200.]))
            .collect();
        assert!(small.iter().all(|(let_go, _)| !let_go));
        assert_eq!(small[0].1, large);
        assert!(small[small.len() - 1].1[0] < 500);
        let mut sizes: Vec<_> = small.iter().map(|(_, size)| size).collect();
        sizes.dedup();
        assert_eq!(sizes.len(), 2);

        let let_go = (0..100).filter(|_| glass_use.begin_frame()).count();
        assert_eq!(let_go, 1);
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
}
