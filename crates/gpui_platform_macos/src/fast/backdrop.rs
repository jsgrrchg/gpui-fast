//! Glass over native views (`gpui`'s `fast/glass.rs`): a menu above a web view
//! blurs the page beneath it.
//!
//! A renderer blurs what it drew itself. A GPUI surface above native views
//! (`fast::composition`) is a layer of its own with nothing beneath its panels
//! of glass, and Metal cannot read the pixels of a sibling view. Core
//! Animation can: each panel gets a view just below its surface's, whose layer
//! shows, blurred, whatever the window holds under it, GPUI's or not. The
//! renderer still blurs what the surface itself paints under the panel.
//!
//! The effect is `CABackdropLayer` with a `gaussianBlur` filter, and a
//! `colorSaturate` one for the glass that is more vivid. None of them is
//! public, and `NSVisualEffectView` draws with them too. That view's own
//! materials within a window may show a kept image of the views beneath,
//! without a web view's content, which another process draws.

use std::{
    ptr::{self, NonNull},
    sync::atomic::{AtomicPtr, Ordering},
};

use gpui::{Pixels, Scene, glass::Glass};
use objc2::{
    class, msg_send,
    runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel},
    sel,
};
use objc2_foundation::{NSInteger, NSPoint, NSRect, NSSize};

/// An Objective-C object pointer.
type Id = *mut AnyObject;

/// `NSWindowBelow`.
const BELOW: NSInteger = -1;
/// How much smaller than the window, a side, the copy blurred is.
const SCALE: f64 = 0.25;

/// The `GPUIBackdropView` class, or null where Core Animation has no such
/// layer; glass over a native view is then not blurred.
static BACKDROP_VIEW_CLASS: AtomicPtr<AnyClass> = AtomicPtr::new(ptr::null_mut());

/// Registers the `GPUIBackdropView` class.
pub(super) unsafe fn build_view_class() {
    let class = if let Some(existing) = AnyClass::get(c"GPUIBackdropView") {
        ptr::from_ref(existing)
    } else if AnyClass::get(c"CABackdropLayer").is_some()
        && AnyClass::get(c"CAFilter").is_some()
        && let Some(mut decl) = ClassBuilder::new(c"GPUIBackdropView", class!(NSView))
    {
        unsafe {
            decl.add_method(
                sel!(makeBackingLayer),
                make_backing_layer as extern "C" fn(_, _) -> Id,
            );
            decl.add_method(sel!(hitTest:), hit_test as extern "C" fn(_, _, _) -> Id);
        }
        decl.register()
    } else {
        ptr::null()
    };
    BACKDROP_VIEW_CLASS.store(class.cast_mut(), Ordering::Release);
}

extern "C" fn make_backing_layer(_: &AnyObject, _: Sel) -> Id {
    let Some(class) = AnyClass::get(c"CABackdropLayer") else {
        return ptr::null_mut();
    };
    unsafe {
        let layer: Id = msg_send![class, layer];
        let _: () = msg_send![layer, setAllowsGroupBlending: Bool::YES];
        let _: () = msg_send![layer, setAllowsGroupOpacity: Bool::YES];
        let _: () = msg_send![layer, setIgnoresOffscreenGroups: Bool::YES];
        let _: () = msg_send![layer, setAllowsInPlaceFiltering: Bool::NO];
        let _: () = msg_send![layer, setScale: SCALE];
        layer
    }
}

/// The pointer goes to what is beneath: the surface above says what it takes.
extern "C" fn hit_test(_: &AnyObject, _: Sel, _: NSPoint) -> Id {
    ptr::null_mut()
}

/// The views blurring what is beneath the glass of one GPUI surface.
#[derive(Default)]
pub(super) struct Backdrops(Vec<Backdrop>);

struct Backdrop {
    /// Held by its superview.
    view: NonNull<AnyObject>,
    /// The radius of its filter, in points.
    radius: f64,
    /// How vivid its filters leave what it blurs.
    saturation: f64,
    /// The widest it has been. A panel whose blur grows as it opens fades the
    /// backdrop in with it: narrow blurs of a copy this small show its pixels.
    peak: f64,
}

/// What a panel's view is given.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Panel {
    /// In the points of the window's view, from its bottom left.
    pub(super) frame: NSRect,
    pub(super) blur_radius: f64,
    pub(super) corner_radius: f64,
    pub(super) opacity: f64,
    pub(super) saturation: f64,
}

/// The panel of `glass` in a window `height` high.
pub(super) fn panel(glass: &Glass, height: Pixels, scale_factor: f32) -> Panel {
    let points = |value: f32| f64::from(value / scale_factor);
    let visible = glass.visible();
    let size = NSSize::new(
        points(visible.size.width.0).max(0.),
        points(visible.size.height.0).max(0.),
    );
    let bottom = f64::from(height) - points(visible.origin.y.0) - size.height;
    Panel {
        frame: NSRect::new(NSPoint::new(points(visible.origin.x.0), bottom), size),
        blur_radius: points(glass.blur_radius.0),
        corner_radius: points(glass.corner_radii.top_left.0),
        opacity: f64::from(glass.opacity.clamp(0., 1.)),
        saturation: f64::from(glass.saturation),
    }
}

impl Backdrops {
    /// Gives each panel of glass in `scene`, drawn in `surface`, its view.
    pub(super) unsafe fn follow(
        &mut self,
        scene: &Scene,
        surface: Id,
        height: Pixels,
        scale_factor: f32,
    ) {
        let class = BACKDROP_VIEW_CLASS.load(Ordering::Acquire).cast_const();
        if class.is_null() {
            return;
        }
        let glass = gpui::glass::panels_in(scene);
        while self.0.len() > glass.len() {
            if let Some(backdrop) = self.0.pop() {
                unsafe { backdrop.remove() };
            }
        }
        for (index, glass) in glass.iter().enumerate() {
            let panel = panel(glass, height, scale_factor);
            if index == self.0.len() {
                let Some(backdrop) = (unsafe { Backdrop::new(class, surface, panel.frame) }) else {
                    return;
                };
                self.0.push(backdrop);
            }
            unsafe { self.0[index].show(&panel) };
        }
    }

    /// Puts the views back below `surface`, which was moved.
    pub(super) unsafe fn place_below(&self, surface: Id) {
        for backdrop in &self.0 {
            unsafe { place_below(backdrop.view.as_ptr(), surface) };
        }
    }

    /// Takes the views out of the window, with the surface.
    pub(super) unsafe fn remove(&mut self) {
        for backdrop in self.0.drain(..) {
            unsafe { backdrop.remove() };
        }
    }
}

unsafe fn place_below(view: Id, surface: Id) {
    unsafe {
        let parent: Id = msg_send![surface, superview];
        if !parent.is_null() {
            let _: () = msg_send![
                parent,
                addSubview: view,
                positioned: BELOW,
                relativeTo: surface
            ];
        }
    }
}

impl Backdrop {
    unsafe fn new(class: *const AnyClass, surface: Id, frame: NSRect) -> Option<Self> {
        unsafe {
            let view: Id = msg_send![class, alloc];
            let view: Id = msg_send![view, initWithFrame: frame];
            let view = NonNull::new(view)?;
            let _: () = msg_send![view.as_ptr(), setWantsLayer: Bool::YES];
            let layer: Id = msg_send![view.as_ptr(), layer];
            let _: () = msg_send![layer, setMasksToBounds: Bool::YES];
            place_below(view.as_ptr(), surface);
            let _: Id = msg_send![view.as_ptr(), autorelease];
            Some(Self {
                view,
                radius: 0.,
                saturation: 1.,
                peak: 0.,
            })
        }
    }

    unsafe fn show(&mut self, panel: &Panel) {
        let view = self.view.as_ptr();
        self.peak = self.peak.max(panel.blur_radius);
        let grown = (panel.blur_radius / self.peak.max(1.)).clamp(0., 1.);
        unsafe {
            let _: () = msg_send![view, setFrame: panel.frame];
            let layer: Id = msg_send![view, layer];
            if (self.radius, self.saturation) != (panel.blur_radius, panel.saturation) {
                self.radius = panel.blur_radius;
                self.saturation = panel.saturation;
                // The layer keeps a copy of its filters: changing the radius
                // of the one it was given would show nothing.
                let _: () =
                    msg_send![layer, setFilters: filters(panel.blur_radius, panel.saturation)];
            }
            let _: () = msg_send![layer, setCornerRadius: panel.corner_radius];
            let _: () = msg_send![view, setAlphaValue: grown * panel.opacity];
        }
    }

    unsafe fn remove(self) {
        unsafe {
            let _: () = msg_send![self.view.as_ptr(), removeFromSuperview];
        }
    }
}

/// An array with the filters, or null without a blur. What is as vivid as it is
/// has no filter for it.
unsafe fn filters(radius: f64, saturation: f64) -> Id {
    let Some(class) = AnyClass::get(c"CAFilter") else {
        return ptr::null_mut();
    };
    unsafe {
        let string = |text: &std::ffi::CStr| -> Id {
            msg_send![class!(NSString), stringWithUTF8String: text.as_ptr()]
        };
        let filter: Id = msg_send![class, filterWithType: string(c"gaussianBlur")];
        if filter.is_null() {
            return ptr::null_mut();
        }
        let radius: Id = msg_send![class!(NSNumber), numberWithDouble: radius];
        let normalized: Id = msg_send![class!(NSNumber), numberWithBool: Bool::YES];
        let _: () = msg_send![filter, setValue: radius, forKey: string(c"inputRadius")];
        let _: () = msg_send![filter, setValue: normalized, forKey: string(c"inputNormalizeEdges")];
        let filters: Id = msg_send![class!(NSMutableArray), arrayWithObject: filter];
        if saturation != 1. {
            let filter: Id = msg_send![class, filterWithType: string(c"colorSaturate")];
            if !filter.is_null() {
                let amount: Id = msg_send![class!(NSNumber), numberWithDouble: saturation];
                let _: () = msg_send![filter, setValue: amount, forKey: string(c"inputAmount")];
                let _: () = msg_send![filters, addObject: filter];
            }
        }
        filters
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Bounds, Corners, ScaledPixels, glass::Glass, point, px, size};
    use objc2_foundation::{NSPoint, NSSize};

    use super::panel;

    fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<ScaledPixels> {
        Bounds::new(
            point(ScaledPixels(x), ScaledPixels(y)),
            size(ScaledPixels(width), ScaledPixels(height)),
        )
    }

    #[test]
    fn a_panel_is_placed_from_the_bottom_of_the_window_where_it_shows() {
        let glass = Glass {
            bounds: bounds(100., 60., 400., 200.),
            content_mask: bounds(0., 0., 300., 1000.),
            corner_radii: Corners::all(ScaledPixels(24.)),
            blur_radius: ScaledPixels(40.),
            opacity: 0.5,
            saturation: 1.5,
        };
        let panel = panel(&glass, px(500.), 2.);
        assert_eq!(panel.frame.origin, NSPoint::new(50., 370.));
        assert_eq!(panel.frame.size, NSSize::new(100., 100.));
        assert_eq!((panel.blur_radius, panel.corner_radius), (20., 12.));
        assert_eq!((panel.opacity, panel.saturation), (0.5, 1.5));
    }
}
