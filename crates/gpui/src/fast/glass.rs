//! Glass: a panel that shows, blurred, what is painted beneath it.
//!
//! [`Window::paint_backdrop_blur`] paints one. It is this fork's (see
//! `FORK.md`), with the name it has in Zui.
//!
//! A panel is painted as a polychrome sprite of a texture no atlas allocates,
//! as scroll layer tiles and rounded clips are (`fast::layers::scene`,
//! `fast::rounded_clip_scene`), so it is batched in its place in the drawing
//! order, and clipped, retained, replayed and moved with everything else a
//! view paints. The renderers know the texture, and instead of drawing the
//! sprite take what the frame holds by then, blur it and put it back within
//! the panel:
//!
//! - The sprite covers the panel and [`reach`] pixels around it, which the
//!   blur mixes into the panel. A primitive takes its place in the drawing
//!   order from what its bounds overlap, so everything painted before the
//!   panel that shows through it is drawn before it, also what lies beside
//!   it, or past what the panel is clipped to ([`order_bounds`]). A panel
//!   painted over another one's surroundings, or over another one, blurs it
//!   as drawn.
//! - What it shows is as vivid as it is told to be, and has a grain no one
//!   sees: a wide blur is smooth, and 8 bits a channel would draw it in steps.
//! - Within a layer, whose primitives share one place in the drawing order,
//!   glass has its own: it cuts the layer in two, what was painted before it
//!   and what was painted after it (`fast::layer_primitives`).
//! - The renderers draw a scene's opaque rectangles before the rest of it,
//!   front to back. They do so between one panel and the next, not to blur
//!   what is painted later.
//! - A scroll layer's tiles are rasterized apart, without what surrounds
//!   them, and drawn at any offset: glass in its content, and what is painted
//!   over it, is drawn into the frame over the tiles, as a path is
//!   (`fast::layers::overlay`). Glass over a layer needs nothing: the layer's
//!   tiles are sprites drawn before it.

pub use crate::fast::glass_blur::{
    GlassBlur, GlassCopy, GlassPanel, GlassPass, GlassUse, panels_in, quads_before_glass,
};
use crate::{
    AtlasTextureId, AtlasTextureKind, AtlasTile, Bounds, Corners, DevicePixels, Pixels,
    PolychromeSprite, ScaledPixels, TileId, Window, point, scene::Primitive, size,
};

/// The texture that stands for glass, after those of the scroll layers and
/// the rounded clips.
const GLASS_TEXTURE: AtlasTextureId = AtlasTextureId {
    index: 0xF200_0000,
    kind: AtlasTextureKind::Polychrome,
};

/// Glass as the renderers draw it, in device pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass {
    /// The panel. What it shows is clipped to `content_mask` too.
    pub bounds: Bounds<ScaledPixels>,
    /// What the panel is clipped to.
    pub content_mask: Bounds<ScaledPixels>,
    /// The panel's rounded corners.
    pub corner_radii: Corners<ScaledPixels>,
    /// The standard deviation of the gaussian it blurs with.
    pub blur_radius: ScaledPixels,
    /// How much of what is beneath the blur replaces, from 0 to 1.
    pub opacity: f32,
    /// How vivid the blur is: 1 leaves its colors as they are, 0 none of them.
    pub saturation: f32,
}

impl Glass {
    /// The glass `sprite` stands for, or `None` if it is a sprite.
    pub fn of(sprite: &PolychromeSprite) -> Option<Self> {
        if !is_glass_texture(sprite.tile.texture_id) {
            return None;
        }
        let blur_radius = ScaledPixels(f32::from_bits(sprite.tile.tile_id.0));
        Some(Self {
            bounds: sprite.bounds.dilate(ScaledPixels(-reach(blur_radius).0)),
            content_mask: sprite.content_mask.bounds,
            corner_radii: sprite.corner_radii,
            blur_radius,
            opacity: sprite.opacity,
            saturation: f32::from_bits(sprite.tile.padding),
        })
    }

    /// The part of the panel that shows.
    pub fn visible(&self) -> Bounds<ScaledPixels> {
        self.bounds.intersect(&self.content_mask)
    }

    /// The sprite that stands for it.
    pub fn sprite(self) -> PolychromeSprite {
        PolychromeSprite {
            order: 0,
            pad: 0,
            grayscale: false.into(),
            opacity: self.opacity,
            bounds: self.bounds.dilate(reach(self.blur_radius)),
            content_mask: crate::ContentMask {
                bounds: self.content_mask,
            },
            corner_radii: self.corner_radii,
            tile: AtlasTile {
                texture_id: GLASS_TEXTURE,
                tile_id: TileId(self.blur_radius.0.to_bits()),
                padding: self.saturation.to_bits(),
                bounds: Bounds {
                    origin: point(DevicePixels(0), DevicePixels(0)),
                    size: size(DevicePixels(0), DevicePixels(0)),
                },
            },
        }
    }
}

/// Whether the sprites of `texture` are glass.
pub fn is_glass_texture(texture: AtlasTextureId) -> bool {
    texture == GLASS_TEXTURE
}

/// Whether `primitive` is glass.
#[inline]
pub(crate) fn is_glass(primitive: &Primitive) -> bool {
    matches!(primitive, Primitive::PolychromeSprite(sprite) if is_glass_texture(sprite.tile.texture_id))
}

/// What `primitive` takes its place in the drawing order by: what it draws,
/// and for glass what it reads too, which its content mask does not clip.
#[inline]
pub(crate) fn order_bounds(primitive: &Primitive) -> Bounds<ScaledPixels> {
    let clipped = primitive.clipped_bounds();
    match primitive {
        Primitive::PolychromeSprite(sprite) if is_glass(primitive) && !clipped.is_empty() => {
            sprite.bounds
        }
        _ => clipped,
    }
}

/// How far around a pixel a gaussian of `blur_radius` reaches.
pub(crate) fn reach(blur_radius: ScaledPixels) -> ScaledPixels {
    ScaledPixels((blur_radius.0 * 3.).ceil() + 2.)
}

impl Window {
    /// Paints glass: what is painted by then within `bounds`, with rounded
    /// corners, blurred with a gaussian of standard deviation `blur_radius`.
    /// What is painted after it is painted over it, usually a translucent
    /// fill and a border first. It fades with the element's opacity.
    ///
    /// So it is within [`Window::paint_layer`] too, whose primitives are
    /// otherwise drawn by kind and not in the order they are painted.
    ///
    /// This method should only be called as part of the paint phase of element drawing.
    pub fn paint_backdrop_blur(
        &mut self,
        bounds: Bounds<Pixels>,
        corner_radii: Corners<Pixels>,
        blur_radius: Pixels,
    ) {
        self.paint_saturated_backdrop_blur(bounds, corner_radii, blur_radius, 1.);
    }

    /// Paints glass as [`Window::paint_backdrop_blur`] does, its colors
    /// `saturation` times as vivid: a blur mixes them into duller ones, and a
    /// translucent fill over it dulls them more. 1 leaves them as they are and
    /// 0 takes them away, as `saturate()` in CSS.
    ///
    /// This method should only be called as part of the paint phase of element drawing.
    pub fn paint_saturated_backdrop_blur(
        &mut self,
        bounds: Bounds<Pixels>,
        corner_radii: Corners<Pixels>,
        blur_radius: Pixels,
        saturation: f32,
    ) {
        self.invalidator.debug_assert_paint();
        let scale_factor = self.scale_factor();
        let glass = Glass {
            bounds: self.snap_bounds(bounds),
            content_mask: self.snapped_content_mask().bounds,
            corner_radii: corner_radii.scale(scale_factor),
            // Less than a pixel is no blur, and none is no gaussian.
            blur_radius: ScaledPixels(blur_radius.scale(scale_factor).0.max(1.)),
            opacity: self.element_opacity.clamp(0., 1.),
            saturation: saturation.max(0.),
        };
        if glass.opacity > 0. && !glass.visible().is_empty() {
            self.next_frame.scene.insert_primitive(glass.sprite());
        }
    }
}
