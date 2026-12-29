//! `fast/glass.rs`: a panel of glass is drawn after what was painted before
//! it, around it too, and before what was painted after it; it is clipped,
//! faded and retained as the rest of its view. Glass in a scroll layer is
//! tested with the layers' own tests, in `fast/tests/layers.rs`.

use std::{cell::Cell, rc::Rc};

use crate::{
    AppContext as _, Bounds, ContentMask, Context, Corners, Entity, IntoElement,
    ParentElement as _, Pixels, Quad, Render, ScaledPixels, Scene, Styled as _, TestAppContext,
    Window, WindowHandle, canvas, div, fill, glass::Glass, point, px, size,
};

/// The test window's scale factor.
const SCALE: f32 = 2.;

fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
}

type Paint = Rc<dyn Fn(&mut Window)>;

struct Panel {
    paint: Paint,
    renders: Rc<Cell<usize>>,
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get() + 1);
        let paint = self.paint.clone();
        canvas(|_, _, _| {}, move |_, _, window, _| paint(window)).size_full()
    }
}

struct Around(Entity<Panel>);

impl Render for Around {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

fn open(
    cx: &mut TestAppContext,
    paint: impl Fn(&mut Window) + 'static,
) -> (WindowHandle<Around>, Rc<Cell<usize>>) {
    let renders = Rc::new(Cell::new(0));
    let window = cx.add_window({
        let renders = renders.clone();
        move |_, cx| {
            Around(cx.new(|_| Panel {
                paint: Rc::new(paint),
                renders,
            }))
        }
    });
    (window, renders)
}

fn draw<R>(
    cx: &mut TestAppContext,
    window: WindowHandle<Around>,
    read: impl FnOnce(&Scene) -> R,
) -> R {
    cx.update_window(window.into(), |_, window, cx| {
        window.draw(cx).clear(cx);
        read(&window.rendered_frame.scene)
    })
    .unwrap()
}

/// The glass of `scene`, each with its place in the drawing order.
fn glass(scene: &Scene) -> Vec<(u32, Glass)> {
    scene
        .polychrome_sprites
        .iter()
        .filter_map(|sprite| Some((sprite.order, Glass::of(sprite)?)))
        .collect()
}

#[crate::test]
fn glass_holds_the_panel_in_device_pixels(cx: &mut TestAppContext) {
    let (window, _) = open(cx, |window| {
        let mask = ContentMask {
            bounds: rect(0., 0., 50., 100.),
        };
        window.with_content_mask(Some(mask), |window| {
            window.paint_backdrop_blur(rect(20., 10., 60., 40.), Corners::all(px(8.)), px(12.));
        });
    });
    let painted = draw(cx, window, glass);
    let expected = Glass {
        bounds: rect(20., 10., 60., 40.).scale(SCALE),
        content_mask: rect(0., 0., 50., 100.).scale(SCALE),
        corner_radii: Corners::all(ScaledPixels(8. * SCALE)),
        blur_radius: ScaledPixels(12. * SCALE),
        opacity: 1.,
        saturation: 1.,
    };
    assert_eq!(painted.len(), 1);
    assert_eq!(painted[0].1, expected);
    assert_eq!(
        painted[0].1.visible(),
        rect(20., 10., 30., 40.).scale(SCALE)
    );
}

#[crate::test]
fn glass_is_as_vivid_as_it_is_painted(cx: &mut TestAppContext) {
    let (window, _) = open(cx, |window| {
        for saturation in [1.6, 0., -1.] {
            let bounds = rect(20., 10., 60., 40.);
            window.paint_saturated_backdrop_blur(bounds, Corners::default(), px(12.), saturation);
        }
    });
    let painted = draw(cx, window, glass);
    let saturation: Vec<f32> = painted.iter().map(|(_, glass)| glass.saturation).collect();
    assert_eq!(saturation, [1.6, 0., 0.]);
}

#[crate::test]
fn glass_no_one_sees_is_not_painted(cx: &mut TestAppContext) {
    let (window, _) = open(cx, |window| {
        let glass = |window: &mut Window| {
            window.paint_backdrop_blur(rect(20., 10., 60., 40.), Corners::default(), px(12.));
        };
        let away = ContentMask {
            bounds: rect(200., 0., 50., 100.),
        };
        window.with_content_mask(Some(away), glass);
        window.with_element_opacity(Some(0.), glass);
        window.with_element_opacity(Some(0.25), glass);
    });
    let painted = draw(cx, window, glass);
    assert_eq!(painted.len(), 1);
    assert_eq!(painted[0].1.opacity, 0.25);
}

/// What the blur mixes into the panel is drawn before it, also what lies
/// beside it, where nothing overlaps the panel itself; the panel's own fill
/// is drawn after it, and so is a panel over it.
#[crate::test]
fn glass_is_drawn_between_what_was_painted_before_and_after_it(cx: &mut TestAppContext) {
    let (window, _) = open(cx, |window| {
        // Three quads, each over the last, reaching 5 px from the panel.
        for inset in [0., 1., 2.] {
            window.paint_quad(fill(
                rect(100. + inset, 100., 45. - 2. * inset, 40.),
                crate::red(),
            ));
        }
        window.paint_backdrop_blur(rect(150., 100., 60., 60.), Corners::default(), px(10.));
        window.paint_quad(fill(
            rect(150., 100., 60., 60.),
            crate::white().opacity(0.5),
        ));
        window.paint_backdrop_blur(rect(170., 120., 60., 60.), Corners::default(), px(10.));
    });
    let (glass, quads) = draw(cx, window, |scene| (glass(scene), scene.quads.clone()));
    let [(first, _), (second, _)] = glass[..] else {
        panic!("two panels: {glass:?}");
    };
    let (fills, before): (Vec<&Quad>, Vec<&Quad>) = quads
        .iter()
        .partition(|quad| quad.bounds == rect(150., 100., 60., 60.).scale(SCALE));
    assert_eq!((before.len(), fills.len()), (3, 1));
    assert!(before.iter().all(|quad| quad.order < first), "{quads:?}");
    assert!(first < fills[0].order && fills[0].order < second);
}

/// The blur mixes in what lies past the panel's clip too.
#[crate::test]
fn glass_is_drawn_after_what_its_clip_leaves_out(cx: &mut TestAppContext) {
    // On its own, and in a layer.
    for layered in [false, true] {
        let (window, _) = open(cx, move |window| {
            for inset in [0., 1., 2.] {
                window.paint_quad(fill(
                    rect(100. + inset, 100., 45. - 2. * inset, 40.),
                    crate::red(),
                ));
            }
            let panel = rect(150., 100., 60., 60.);
            window.with_content_mask(Some(ContentMask { bounds: panel }), |window| {
                let glass = |window: &mut Window| {
                    window.paint_backdrop_blur(panel, Corners::default(), px(10.));
                };
                if layered {
                    window.paint_layer(panel, glass);
                } else {
                    glass(window);
                }
            });
        });
        // Drawn, then drawn again from last frame.
        for _ in 0..2 {
            let (glass, quads) = draw(cx, window, |scene| (glass(scene), scene.quads.clone()));
            assert_eq!((glass.len(), quads.len()), (1, 3), "layered: {layered}");
            assert!(
                quads.iter().all(|quad| quad.order < glass[0].0),
                "layered: {layered}, {glass:?} {quads:?}"
            );
            window.update(cx, |_, _, cx| cx.notify()).unwrap();
        }
    }
}

#[crate::test]
fn glass_drawn_from_last_frame_matches_glass_drawn_from_scratch(cx: &mut TestAppContext) {
    let (window, renders) = open(cx, |window| {
        window.paint_quad(fill(rect(0., 0., 300., 300.), crate::red()));
        window.paint_backdrop_blur(rect(20., 10., 60., 40.), Corners::all(px(8.)), px(12.));
        window.paint_quad(fill(rect(20., 10., 60., 40.), crate::white().opacity(0.5)));
    });
    let first = draw(cx, window, glass);
    assert_eq!((first.len(), renders.get()), (1, 1));
    // Only the view around it changes.
    window.update(cx, |_, _, cx| cx.notify()).unwrap();
    assert_eq!(draw(cx, window, glass), first);
    assert_eq!(renders.get(), 1, "drawn from last frame");
}

/// In a layer, whose primitives are drawn by kind, glass is still drawn over
/// all that was painted before it and beneath all that was painted after it:
/// quads and images, in its layer, in one within it and in the one around it.
#[crate::test]
fn glass_cuts_the_layers_it_is_painted_in(cx: &mut TestAppContext) {
    let panel = rect(20., 10., 60., 40.);
    for depth in 0..3 {
        // Painted whole, then changed behind the glass.
        let behind = Rc::new(Cell::new(crate::red()));
        let (window, renders) = open(cx, {
            let behind = behind.clone();
            move |window| {
                nest(window, depth, &|window| {
                    let content = |window: &mut Window, color| {
                        window.paint_layer(panel, |window| {
                            window.paint_quad(fill(panel, color));
                            image(window, panel);
                        });
                        window.paint_quad(fill(panel, color));
                        image(window, panel);
                    };
                    content(window, behind.get());
                    window.paint_backdrop_blur(panel, Corners::default(), px(12.));
                    content(window, crate::white());
                });
                // The layers are closed as they were opened.
                window.paint_quad(fill(panel, crate::blue()));
            }
        });
        let check = |scene: &Scene, color| {
            let glass = glass(scene);
            assert_eq!(glass.len(), 1, "depth {depth}");
            let glass = glass[0].0;
            let (under, over): (Vec<&Quad>, Vec<&Quad>) =
                scene.quads.iter().partition(|quad| quad.order < glass);
            let colors = |quads: &[&Quad]| {
                let mut quads = quads.to_vec();
                quads.sort_by_key(|quad| quad.order);
                quads.iter().map(|quad| quad.background).collect::<Vec<_>>()
            };
            assert_eq!(colors(&under), vec![color; 2], "depth {depth}");
            assert_eq!(
                colors(&over),
                [crate::white(), crate::white(), crate::blue()].map(Into::into),
                "depth {depth}"
            );
            let images = |under: bool| {
                let sprites = scene.polychrome_sprites.iter();
                sprites
                    .filter(|sprite| Glass::of(sprite).is_none())
                    .filter(|sprite| sprite.order != glass && (sprite.order < glass) == under)
                    .count()
            };
            assert_eq!((images(true), images(false)), (2, 2), "depth {depth}");
        };
        draw(cx, window, |scene| check(scene, crate::red().into()));
        // Drawn again from last frame.
        window.update(cx, |_, _, cx| cx.notify()).unwrap();
        draw(cx, window, |scene| check(scene, crate::red().into()));
        assert_eq!(renders.get(), 1, "drawn from last frame");
        // What changes behind the glass is behind it in the same frame.
        behind.set(crate::green());
        window
            .update(cx, |around, _, cx| around.0.update(cx, |_, cx| cx.notify()))
            .unwrap();
        draw(cx, window, |scene| check(scene, crate::green().into()));
    }
}

/// Glass alone with quads in a layer, which is replayed in one pass.
#[crate::test]
fn glass_cuts_a_flat_layer_drawn_from_last_frame(cx: &mut TestAppContext) {
    let panel = rect(20., 10., 60., 40.);
    let (window, renders) = open(cx, move |window| {
        window.paint_layer(panel, |window| {
            window.paint_quad(fill(panel, crate::red()));
            window.paint_backdrop_blur(panel, Corners::default(), px(12.));
            window.paint_quad(fill(panel, crate::white()));
        });
    });
    for _ in 0..2 {
        let (glass, quads) = draw(cx, window, |scene| (glass(scene), scene.quads.clone()));
        assert_eq!((glass.len(), quads.len()), (1, 2));
        let order = |color: crate::Hsla| {
            let quad = quads.iter().find(|quad| quad.background == color.into());
            quad.unwrap().order
        };
        assert!(order(crate::red()) < glass[0].0, "{glass:?} {quads:?}");
        assert!(glass[0].0 < order(crate::white()), "{glass:?} {quads:?}");
        window.update(cx, |_, _, cx| cx.notify()).unwrap();
    }
    assert_eq!(renders.get(), 1, "drawn from last frame");
}

/// Paints within `depth` layers, one in the other.
fn nest(window: &mut Window, depth: usize, paint: &dyn Fn(&mut Window)) {
    if depth == 0 {
        return paint(window);
    }
    window.paint_layer(rect(0., 0., 300., 300.), |window| {
        nest(window, depth - 1, paint)
    });
}

/// Paints an image, of the kind glass is painted as.
fn image(window: &mut Window, bounds: Bounds<Pixels>) {
    let frame = image::Frame::new(image::RgbaImage::new(1, 1));
    let image = std::sync::Arc::new(crate::RenderImage::new(vec![frame]));
    window
        .paint_image(bounds, bounds, Corners::default(), image, 0, false)
        .unwrap();
}
