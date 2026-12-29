//! Pixel tests of shadows painted around an element (`fast/outer_shadow.rs`)
//! run by each GPU renderer.
//!
//! The module that includes this file has `render_glass`, `rounded_clip_tests`,
//! `assert_same_pixels` and `pixel`, as for `fast/edge_fade_fixtures.rs`.

use super::rounded_clip_tests::{render_with, tiled_scene};
use super::{assert_same_pixels, pixel, render_glass as render_scene};
use gpui::{
    Bounds, BoxShadow, Corners, Div, ParentElement as _, Pixels, Styled as _, TestAppContext,
    Window, black, canvas, div, hsla, point, px, size, white,
};

const RADIUS: f32 = 10.;

/// The element, of 32 px, 16 px inside `bounds`.
fn element(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    Bounds::new(
        bounds.origin + point(px(16.), px(16.)),
        size(px(32.), px(32.)),
    )
}

/// One blurred, one past the element on two sides, and one smaller than it.
fn shadows() -> Vec<BoxShadow> {
    vec![
        BoxShadow::new(px(0.), px(4.), hsla(0., 0., 0., 0.4)).blur_radius(px(4.)),
        BoxShadow::new(px(6.), px(6.), hsla(0., 1., 0.5, 0.5)),
        BoxShadow::new(px(0.), px(9.), hsla(0.6, 1., 0.5, 0.5))
            .blur_radius(px(2.))
            .spread_radius(px(-4.)),
    ]
}

fn painted(paint: fn(Bounds<Pixels>, &mut Window)) -> Div {
    div().size(px(64.)).bg(white()).child(
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| paint(element(bounds), window),
        )
        .size(px(64.)),
    )
}

fn around() -> Div {
    painted(|element, window| {
        window.paint_outer_shadows(element, Corners::all(px(RADIUS)), &shadows());
    })
}

fn beneath() -> Div {
    painted(|element, window| {
        window.paint_drop_shadows(element, Corners::all(px(RADIUS)), &shadows());
    })
}

/// The element alone, black.
fn shape() -> Div {
    painted(|element, window| {
        window.paint_quad(gpui::fill(element, black()).corner_radii(Corners::all(px(RADIUS))));
    })
}

#[gpui::test]
fn outer_shadows_are_drawn_around_the_element_and_not_in_it(cx: &mut TestAppContext) {
    let mut drawn = true;
    let mut draw = |build: fn() -> Div| {
        render_with(cx, build, |scene, size| {
            let pixels = render_scene(scene, size.width.0 as usize);
            drawn &= pixels.is_some();
            pixels.unwrap_or_default()
        })
    };
    let (around, side) = draw(around);
    let (beneath, _) = draw(beneath);
    let (shape, _) = draw(shape);
    if !drawn {
        return;
    }
    let mut counts = [0; 3];
    for y in 0..side {
        for x in 0..side {
            let at = |pixels| pixel(pixels, side, x, y);
            match at(&shape)[0] {
                0 => {
                    counts[0] += 1;
                    assert_eq!(at(&around), [255; 4], "in the element, at ({x}, {y})");
                }
                255 => {
                    counts[1] += usize::from(at(&beneath) != [255; 4]);
                    assert_eq!(at(&around), at(&beneath), "around it, at ({x}, {y})");
                }
                // Its corners are smooth, and so is where the shadow ends.
                _ => {
                    counts[2] += 1;
                    let (some, all) = (at(&around), at(&beneath));
                    assert!(some.iter().zip(&all).all(|(some, all)| some >= all));
                }
            }
        }
    }
    assert!(counts.iter().all(|count| *count > 0), "{counts:?}");
}

/// A shadow is moved with its element into a scroll layer's tiles.
#[gpui::test]
fn outer_shadows_inside_scroll_tiles_match_direct_pixels(cx: &mut TestAppContext) {
    render_with(cx, around, |scene, size| {
        let side = size.width.0 as usize;
        let Some(direct) = render_scene(scene, side) else {
            return Vec::new();
        };
        let tiled = render_scene(&tiled_scene(scene, size), side).expect("drawn before");
        assert_same_pixels(&tiled, &direct, side);
        tiled
    });
}
