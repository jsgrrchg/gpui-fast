//! Drop shadows that show around an element and not beneath it.
//!
//! [`Window::paint_drop_shadows`] paints the whole of a shadow, for the element
//! to cover. Glass (`fast::glass`) covers nothing: painted before it, a shadow is
//! blurred into the panel, and after it, it lies on the panel. Either way it
//! makes the glass darker.
//!
//! A shadow painted around its element is a [`Shadow`] with `pad` at
//! [`AROUND`], which upstream leaves at 0. A drop shadow has no use for its
//! `corner_radii`: here they say how far inside each edge of the shadow's shape
//! the element is, in the order left, top, right and bottom, so that they stay
//! right as the shadow moves with a scroll layer. The element's own radii are
//! the shape's. Each renderer adds what leaves the element out to upstream's
//! shadow shader.

use crate::{Bounds, BoxShadow, Corners, Pixels, ScaledPixels, Shadow, Window};

/// What `Shadow::pad` holds in a shadow painted around its element.
const AROUND: u32 = 1;

impl Window {
    /// Paints the drop shadows of `shadows` around an element of `bounds` with
    /// rounded corners, and nothing within it: an element one sees through is
    /// not darkened by its own shadow. For glass, paint them after
    /// [`Window::paint_backdrop_blur`], which would blur them into the panel.
    /// Inset shadows are skipped.
    ///
    /// This method should only be called as part of the paint phase of element drawing.
    pub fn paint_outer_shadows(
        &mut self,
        bounds: Bounds<Pixels>,
        corner_radii: Corners<Pixels>,
        shadows: &[BoxShadow],
    ) {
        self.invalidator.debug_assert_paint();
        let scale_factor = self.scale_factor();
        let content_mask = self.snapped_content_mask();
        let opacity = self.element_opacity();
        let element = self.snap_bounds(bounds);
        for shadow in shadows.iter().filter(|shadow| !shadow.inset) {
            let shape_bounds =
                self.cover_bounds((bounds + shadow.offset).dilate(shadow.spread_radius));
            if shape_bounds.is_empty() {
                continue;
            }
            let blur_radius = shadow.blur_radius.scale(scale_factor);
            self.next_frame.scene.insert_primitive(Shadow {
                order: 0,
                blur_radius,
                // Leave room for the tail of the blur.
                bounds: shape_bounds.dilate(blur_radius * 3.),
                content_mask,
                corner_radii: insets(&shape_bounds, &element),
                color: shadow.color.opacity(opacity),
                shape_bounds,
                shape_corner_radii: corner_radii.scale(scale_factor),
                inset: false.into(),
                pad: AROUND,
            });
        }
    }
}

/// How far inside the left, top, right and bottom edges of `shape` those of
/// `element` are.
fn insets(shape: &Bounds<ScaledPixels>, element: &Bounds<ScaledPixels>) -> Corners<ScaledPixels> {
    Corners {
        top_left: element.left() - shape.left(),
        top_right: element.top() - shape.top(),
        bottom_right: shape.right() - element.right(),
        bottom_left: shape.bottom() - element.bottom(),
    }
}
