//! What is painted in a region fades out at its edges: what a scroller holds
//! goes away where it meets the edge instead of being cut there, over any
//! background, a translucent one too, as nothing is painted over it.
//!
//! A fade is one more shape in the stack of clips every colour pipeline
//! evaluates per pixel (see `fast/rounded_clip.rs`), so it covers whatever is
//! painted inside, images, paths and scroll layers included, and follows the
//! retained views and the layers as a rounded clip does. It travels as a clip
//! with [`FADE`] for its horizontal radii and the depth of its edges for the
//! vertical ones, which leaves the renderers' transport as it is.
//!
//! It is this fork's (see `FORK.md`), and comes from Zui.

use crate::{
    Bounds, Corners, Edges, Pixels, ScaledPixels, Size, Window,
    fast::rounded_clip::{ClipOperation, Shape, record},
    size,
};

/// The horizontal radius that tells the renderers a clip is a fade: a rounded
/// clip's are never negative.
const FADE: ScaledPixels = ScaledPixels(-1.);

/// Where what is painted fades out. See [`Window::with_edge_fade`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EdgeFade {
    /// The region whose edges it fades at. Nothing shows outside it.
    pub bounds: Bounds<Pixels>,
    /// How far inside each edge the fade reaches: an edge with none cuts.
    pub bands: Edges<Pixels>,
}

impl EdgeFade {
    fn shape(&self, window: &Window) -> Option<Shape> {
        let band = |band: Pixels| band.max(Pixels::ZERO).scale(window.scale_factor());
        let Edges {
            top,
            right,
            bottom,
            left,
        } = self.bands.map(|depth| band(*depth));
        let at = |band: ScaledPixels| -> Size<ScaledPixels> { size(FADE, band) };
        [top, right, bottom, left]
            .iter()
            .any(|band| band.0 > 0.)
            .then(|| Shape {
                bounds: window.snap_bounds(self.bounds),
                radii: Corners {
                    top_left: at(top),
                    top_right: at(right),
                    bottom_right: at(bottom),
                    bottom_left: at(left),
                },
            })
    }
}

impl Window {
    /// Paints what `f` paints fading out inside the edges of `fade`: from
    /// nothing at the edge to all of it at the end of its band, easing in.
    /// With no band it paints as if there were no fade, uncut.
    ///
    /// Each pixel fades by where it is, so a letter or an image across the band
    /// fades through it. What `f` defers paints outside the fade.
    ///
    /// This method should only be called as part of the paint phase of element drawing.
    pub fn with_edge_fade<R>(&mut self, fade: EdgeFade, f: impl FnOnce(&mut Self) -> R) -> R {
        self.invalidator.debug_assert_paint();
        let Some(shape) = fade.shape(self) else {
            return f(self);
        };
        record(&mut self.next_frame.scene, ClipOperation::Begin(shape));
        let result = f(self);
        record(&mut self.next_frame.scene, ClipOperation::End);
        result
    }
}
