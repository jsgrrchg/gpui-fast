//! `fast/outer_shadow.rs`: a shadow painted around its element says where the
//! element is in it. What it draws is tested by each renderer, with
//! `fast/outer_shadow_fixtures.rs`.

use crate::{
    AppContext as _, Bounds, BoxShadow, Context, Corners, IntoElement, Render, ScaledPixels,
    Shadow, Styled as _, TestAppContext, Window, canvas, hsla, point, px, size,
};

/// The test window's scale factor.
const SCALE: f32 = 2.;

struct Shadowed;

impl Render for Shadowed {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        canvas(
            |_, _, _| {},
            |_, _, window, _| {
                let bounds = Bounds::new(point(px(20.), px(10.)), size(px(60.), px(40.)));
                let shadow = || BoxShadow::new(px(2.), px(8.), hsla(0., 0., 0., 0.5));
                let shadows = [
                    shadow().blur_radius(px(5.)).spread_radius(px(-3.)),
                    BoxShadow {
                        inset: true,
                        ..shadow()
                    },
                ];
                let corners = Corners::all(px(6.));
                window.with_element_opacity(Some(0.5), |window| {
                    window.paint_outer_shadows(bounds, corners, &shadows);
                });
                window.paint_drop_shadows(bounds, corners, &shadows);
            },
        )
        .size_full()
    }
}

#[crate::test]
fn an_outer_shadow_says_where_its_element_is(cx: &mut TestAppContext) {
    let window = cx.add_window(|_, _| Shadowed);
    let shadows: Vec<Shadow> = cx
        .update_window(window.into(), |_, window, cx| {
            window.draw(cx).clear(cx);
            window.rendered_frame.scene.shadows.clone()
        })
        .unwrap();
    let [around, drop] = &shadows[..] else {
        panic!("inset shadows are not painted: {shadows:?}");
    };
    // The same shadow as upstream's, but for what leaves the element out.
    assert_eq!(around.bounds, drop.bounds);
    assert_eq!(around.shape_bounds, drop.shape_bounds);
    assert_eq!(around.shape_corner_radii, drop.shape_corner_radii);
    assert_eq!(around.blur_radius, drop.blur_radius);
    assert_eq!(around.color.a, drop.color.a * 0.5);
    assert_eq!((around.pad, drop.pad), (1, 0));
    assert!(!around.inset.as_bool());
    let inset = |edge: f32| ScaledPixels(edge * SCALE);
    assert_eq!(
        around.corner_radii,
        Corners {
            // The shadow starts 5 px right of the element and 11 px below it,
            // and ends 1 px left of its edge and 5 px past its bottom.
            top_left: inset(-5.),
            top_right: inset(-11.),
            bottom_right: inset(-1.),
            bottom_left: inset(5.),
        }
    );
    assert_eq!(drop.corner_radii, Corners::default());
}
