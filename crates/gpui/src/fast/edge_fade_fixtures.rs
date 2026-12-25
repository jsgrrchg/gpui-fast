//! Pixel tests of what fades at the edges (`fast/edge_fade.rs`) run by each GPU
//! renderer.
//!
//! The module that includes this file has `render_glass`, which draws a scene
//! into a square texture of a side and returns its pixels as RGBA bytes, or
//! `None` without a GPU to draw with; `rounded_clip_tests`, the fixtures of the
//! rounded clips; and `assert_same_pixels` and `pixel`.

use super::rounded_clip_tests::{render_with, tiled_scene};
use super::{assert_same_pixels, pixel, render_glass as render_scene};
use gpui::{
    AppContext as _, Bounds, Context, EdgeFade, Edges, Entity, IntoElement, ParentElement as _,
    PathBuilder, Pixels, Render, Styled as _, TestAppContext, Window, black, canvas, div, point,
    px, size, white,
};
use std::{cell::Cell, rc::Rc};

fn at(bounds: Bounds<Pixels>, x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
    Bounds::new(
        bounds.origin + point(px(x), px(y)),
        size(px(width), px(height)),
    )
}

/// Black over white, a kind of primitive in each column of 16 px.
fn paint_columns(bounds: Bounds<Pixels>, window: &mut Window) {
    window.paint_quad(gpui::fill(at(bounds, 0., 0., 16., 64.), black()));
    window.paint_quad(gpui::quad(
        at(bounds, 16., -20., 16., 104.),
        px(4.),
        black(),
        px(1.),
        black(),
        gpui::BorderStyle::Solid,
    ));
    let column = at(bounds, 32., 0., 16., 64.);
    let mut path = PathBuilder::fill();
    path.move_to(column.origin);
    path.line_to(column.top_right());
    path.line_to(column.bottom_right());
    path.line_to(column.bottom_left());
    path.line_to(column.origin);
    window.paint_path(path.build().expect("path"), black());
}

/// The columns inside a fade of `bands`, on white.
fn faded(bands: Edges<Pixels>) -> gpui::Div {
    div().size(px(64.)).bg(white()).child(
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                window.with_edge_fade(EdgeFade { bounds, bands }, |window| {
                    paint_columns(bounds, window)
                });
            },
        )
        .size(px(64.)),
    )
}

fn deep(top: f32, right: f32, bottom: f32, left: f32) -> Edges<Pixels> {
    Edges {
        top: px(top),
        right: px(right),
        bottom: px(bottom),
        left: px(left),
    }
}

fn rows() -> gpui::Div {
    faded(deep(16., 0., 8., 0.))
}

/// How dark a pixel `past` pixels inside an edge is with a band of `band`.
fn shade(past: f32, band: f32) -> f32 {
    (past / band).clamp(0., 1.).powi(2)
}

fn assert_shade(pixels: &[u8], side: usize, x: usize, y: usize, dark: f32) {
    let found = pixel(pixels, side, x, y);
    let expected = 255. * (1. - dark);
    for channel in &found[..3] {
        assert!(
            (f32::from(*channel) - expected).abs() <= 2.,
            "({x}, {y}) is {found:?}, not {expected}"
        );
    }
    assert_eq!(found[3], 255);
}

#[gpui::test]
fn edge_fade_fades_each_pixel_of_every_primitive(cx: &mut TestAppContext) {
    let mut drawn = false;
    let (pixels, side) = render_with(cx, rows, |scene, size| {
        let pixels = render_scene(scene, size.width.0 as usize);
        drawn = pixels.is_some();
        pixels.unwrap_or_default()
    });
    if !drawn {
        return;
    }
    let scale = side as f32 / 64.;
    for y in 0..side {
        let here = y as f32 + 0.5;
        let dark = shade(here, 16. * scale).min(shade(side as f32 - here, 8. * scale));
        for x in [8, 24, 40] {
            assert_shade(&pixels, side, x * side / 64, y, dark);
        }
    }
    assert_eq!(pixel(&pixels, side, side - 2, side / 2), [255; 4]);
}

#[gpui::test]
fn edge_fade_reaches_the_sides_and_cuts_outside(cx: &mut TestAppContext) {
    fn sides() -> gpui::Div {
        div().size(px(64.)).bg(white()).child(
            canvas(
                |_, _, _| (),
                |bounds, (), window, _| {
                    let fade = EdgeFade {
                        bounds: at(bounds, 8., 8., 48., 48.),
                        bands: deep(0., 24., 0., 12.),
                    };
                    window.with_edge_fade(fade, |window| {
                        window.paint_quad(gpui::fill(bounds, black()));
                    });
                },
            )
            .size(px(64.)),
        )
    }
    let mut drawn = false;
    let (pixels, side) = render_with(cx, sides, |scene, size| {
        let pixels = render_scene(scene, size.width.0 as usize);
        drawn = pixels.is_some();
        pixels.unwrap_or_default()
    });
    if !drawn {
        return;
    }
    let scale = side as f32 / 64.;
    for x in 0..side {
        let here = x as f32 + 0.5;
        let dark =
            shade(here - 8. * scale, 12. * scale).min(shade(56. * scale - here, 24. * scale));
        assert_shade(&pixels, side, x, side / 2, dark);
        assert_shade(&pixels, side, x, 4 * side / 64, 0.);
    }
    // An edge with no band cuts, where it is.
    let top = 8 * side / 64;
    assert_shade(&pixels, side, side * 20 / 64, top - 1, 0.);
    assert_shade(&pixels, side, side * 20 / 64, top, 1.);
}

#[gpui::test]
fn edge_fade_inside_scroll_tiles_matches_direct_pixels(cx: &mut TestAppContext) {
    render_with(cx, rows, |scene, size| {
        let side = size.width.0 as usize;
        let Some(direct) = render_scene(scene, side) else {
            return Vec::new();
        };
        let tiled = render_scene(&tiled_scene(scene, size), side).expect("drawn before");
        assert_same_pixels(&tiled, &direct, side);
        tiled
    });
}

#[gpui::test]
fn edge_fade_of_no_depth_leaves_what_is_painted_alone(cx: &mut TestAppContext) {
    fn plain() -> gpui::Div {
        div().size(px(64.)).bg(white()).child(
            canvas(
                |_, _, _| (),
                |bounds, (), window, _| paint_columns(bounds, window),
            )
            .size(px(64.)),
        )
    }
    let mut draw = |build| {
        render_with(cx, build, |scene, size| {
            render_scene(scene, size.width.0 as usize).unwrap_or_default()
        })
    };
    let (faded, side) = draw(|| faded(deep(0., 0., 0., 0.)));
    let (plain, _) = draw(plain);
    if !plain.is_empty() {
        assert_same_pixels(&faded, &plain, side);
    }
}

/// A view painted from last frame inside a fade that moves: what it kept fades
/// where the fade is now, as the same frame painted anew does.
#[gpui::test]
fn edge_fade_over_a_retained_view_is_as_painted_anew(cx: &mut TestAppContext) {
    struct Child(Rc<Cell<usize>>);
    impl Render for Child {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.0.set(self.0.get() + 1);
            canvas(
                |_, _, _| (),
                |bounds, (), window, _| paint_columns(bounds, window),
            )
            .size(px(64.))
        }
    }
    struct Faded {
        band: f32,
        child: Entity<Child>,
    }
    impl Render for Faded {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size(px(64.)).bg(white()).child(FadeOver {
                band: self.band,
                child: self.child.clone().into_any_element(),
            })
        }
    }

    let open = |band: f32, cx: &mut TestAppContext| {
        let renders = Rc::new(Cell::new(0));
        let window = cx.update(|cx| {
            let child = cx.new(|_| Child(renders.clone()));
            cx.open_window(Default::default(), move |_, cx| {
                cx.new(|_| Faded { band, child })
            })
        });
        let window = cx.foreground_executor().block_test(window).unwrap();
        (window, renders)
    };
    let draw = |window: gpui::WindowHandle<Faded>, cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| {
            window.draw(cx).clear(cx);
            let side = (64. * window.scale_factor()) as usize;
            (render_scene(window.painted_scene(), side), side)
        })
        .unwrap()
    };
    let (kept, renders) = open(4., cx);
    draw(kept, cx);
    for band in [30., 0., 12.] {
        kept.update(cx, |view, _, cx| {
            view.band = band;
            cx.notify();
        })
        .unwrap();
        let (kept, side) = draw(kept, cx);
        let (fresh, _) = open(band, cx);
        let (fresh, _) = draw(fresh, cx);
        if let (Some(kept), Some(fresh)) = (kept, fresh) {
            assert_same_pixels(&kept, &fresh, side);
        }
    }
    assert_eq!(renders.get(), 1, "the child was painted from last frame");
}

/// A child painted inside a fade at the top.
struct FadeOver {
    band: f32,
    child: gpui::AnyElement,
}

impl gpui::Element for FadeOver {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut gpui::App,
    ) -> (gpui::LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut gpui::App,
    ) {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut gpui::App,
    ) {
        let bands = deep(self.band, 0., 0., 0.);
        window.with_edge_fade(EdgeFade { bounds, bands }, |window| {
            self.child.paint(window, cx)
        });
    }
}
