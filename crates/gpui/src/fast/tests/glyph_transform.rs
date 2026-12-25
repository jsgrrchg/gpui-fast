//! `fast/glyph_transform.rs`: glyphs painted by `ShapedLine::paint_transformed`
//! or inside `Window::with_glyph_transformation` carry its transformation, are not
//! culled by where they sit on their line, and glyphs painted outside it are
//! upstream's. A glyph painted by `Window::paint_glyph_transformed` carries
//! its own transformation, and is there again when its view is drawn from last
//! frame.

use std::{cell::Cell, rc::Rc, sync::Arc};

use super::oracle::GlyphBoxTextSystem;
use crate::{
    App, AppContext as _, Bounds, ContentMask, Context, Entity, IntoElement, MonochromeSprite,
    NoopTextSystem, ParentElement as _, Pixels, Point, Radians, Render, ScaledPixels, Styled as _,
    TestAppContext, TextAlign, TextRenderingMode, TextRun, TransformationMatrix, Window,
    WindowHandle, canvas, div, point, px, size,
};

/// Paints "AB" at `origin`, clipped to the window's top-left 100 px square,
/// under each transformation of `transformations` nested in turn.
struct Label {
    origin: Point<Pixels>,
    transformations: Vec<TransformationMatrix>,
}

impl Render for Label {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let origin = self.origin;
        let transformations = self.transformations.clone();
        canvas(
            |_, _, _| {},
            move |_, _, window, cx| {
                let mask = ContentMask {
                    bounds: Bounds::new(point(px(0.), px(0.)), size(px(100.), px(100.))),
                };
                window.with_content_mask(Some(mask), |window| {
                    paint_nested(window, cx, origin, &transformations);
                });
            },
        )
        .size_full()
    }
}

fn paint_nested(
    window: &mut Window,
    cx: &mut App,
    origin: Point<Pixels>,
    transformations: &[TransformationMatrix],
) {
    match transformations.split_first() {
        Some((first, rest)) if !rest.is_empty() => window
            .with_glyph_transformation(*first, |window| paint_nested(window, cx, origin, rest)),
        last => {
            let text = "AB";
            let run = TextRun {
                len: text.len(),
                font: window.text_style().font(),
                color: crate::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window
                .text_system()
                .shape_line(text.into(), px(8.), &[run], None);
            match last {
                // The innermost transformation goes through the public method.
                Some((transformation, _)) => line.paint_transformed(
                    origin,
                    px(10.),
                    TextAlign::Left,
                    None,
                    *transformation,
                    window,
                    cx,
                ),
                None => line.paint(origin, px(10.), TextAlign::Left, None, window, cx),
            }
            .expect("paint");
        }
    }
}

/// The transformation of every glyph sprite drawn, and the transformation
/// glyphs carry once the frame is painted.
fn drawn(
    origin: Point<Pixels>,
    transformations: Vec<TransformationMatrix>,
) -> (Vec<TransformationMatrix>, TransformationMatrix) {
    let mut cx = TestAppContext::with_text_system(Arc::new(GlyphBoxTextSystem(NoopTextSystem)));
    let window = cx.add_window(move |_, _| Label {
        origin,
        transformations,
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.draw(cx).clear(cx);
        let scene = &window.rendered_frame.scene;
        assert!(scene.subpixel_sprites.is_empty());
        (
            scene
                .monochrome_sprites
                .iter()
                .map(|sprite| sprite.transformation)
                .collect(),
            crate::fast::glyph_transform::current(window),
        )
    })
    .unwrap()
}

/// The test window's scale factor: transformations map scaled pixels.
const SCALE: f32 = 2.;

/// A quarter turn about `pivot` (in logical pixels).
fn turn_about(pivot: f32, angle: f32) -> TransformationMatrix {
    let pivot = ScaledPixels(pivot * SCALE);
    TransformationMatrix::unit()
        .translate(point(pivot, pivot))
        .rotate(Radians(angle))
        .translate(point(-pivot, -pivot))
}

fn translation(x: f32, y: f32) -> TransformationMatrix {
    TransformationMatrix::unit().translate(point(ScaledPixels(x), ScaledPixels(y)))
}

#[test]
fn glyphs_outside_carry_the_unit() {
    let (sprites, after) = drawn(point(px(10.), px(10.)), vec![]);
    assert_eq!(sprites.len(), 2);
    assert!(sprites.iter().all(|t| *t == TransformationMatrix::unit()));
    assert!(after == TransformationMatrix::unit());
}

#[test]
fn glyphs_inside_carry_the_transformation_and_it_ends_with_the_call() {
    let turn = turn_about(20., -std::f32::consts::FRAC_PI_2);
    let (sprites, after) = drawn(point(px(20.), px(20.)), vec![turn]);
    assert_eq!(sprites.len(), 2);
    assert!(sprites.iter().all(|t| *t == turn));
    assert!(after == TransformationMatrix::unit());
}

#[test]
fn nested_transformations_compose_inner_first() {
    let outer = translation(5., 0.);
    let inner = turn_about(20., std::f32::consts::FRAC_PI_2);
    let (sprites, _) = drawn(point(px(20.), px(20.)), vec![outer, inner]);
    assert_eq!(sprites.len(), 2);
    assert!(sprites.iter().all(|t| *t == outer.compose(inner)));
}

#[test]
fn a_line_off_its_mask_that_the_transformation_brings_in_is_drawn() {
    // Untransformed, the line is right of the mask and none of it is drawn.
    let (untransformed, _) = drawn(point(px(150.), px(20.)), vec![]);
    assert!(untransformed.is_empty());
    let (moved_in, _) = drawn(
        point(px(150.), px(20.)),
        vec![translation(-120. * SCALE, 0.)],
    );
    assert_eq!(moved_in.len(), 2);
}

/// Paints the glyphs of "AB" one by one at `origin`, clipped as [`Label`]
/// does, each with the same transformation.
struct Glyphs {
    origin: Point<Pixels>,
    transformation: TransformationMatrix,
    renders: Rc<Cell<usize>>,
}

impl Render for Glyphs {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get() + 1);
        let (origin, transformation) = (self.origin, self.transformation);
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                // The test platform has none, and a frame asks it as it starts.
                window.can_use_subpixel_rendering = true;
                let mask = ContentMask {
                    bounds: Bounds::new(point(px(0.), px(0.)), size(px(100.), px(100.))),
                };
                let run = TextRun {
                    len: 2,
                    font: window.text_style().font(),
                    color: crate::black(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window
                    .text_system()
                    .shape_line("AB".into(), px(8.), &[run], None);
                window.with_content_mask(Some(mask), |window| {
                    for run in &line.runs {
                        for glyph in &run.glyphs {
                            window
                                .paint_glyph_transformed(
                                    origin + glyph.position,
                                    run.font_id,
                                    glyph.id,
                                    line.font_size,
                                    crate::black(),
                                    transformation,
                                )
                                .expect("paint");
                        }
                    }
                });
            },
        )
        .size_full()
    }
}

struct Around(Entity<Glyphs>);

impl Render for Around {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

/// A window drawing [`Glyphs`] in a view of their own, where other text is
/// rendered with subpixel antialiasing, and the count of the view's renders.
fn open_glyphs(
    cx: &mut TestAppContext,
    origin: Point<Pixels>,
    transformation: TransformationMatrix,
) -> (WindowHandle<Around>, Rc<Cell<usize>>) {
    let renders = Rc::new(Cell::new(0));
    cx.update(|cx| cx.set_text_rendering_mode(TextRenderingMode::Subpixel));
    let window = cx.add_window({
        let renders = renders.clone();
        move |_, cx| {
            Around(cx.new(|_| Glyphs {
                origin,
                transformation,
                renders,
            }))
        }
    });
    (window, renders)
}

fn glyph_sprites(cx: &mut TestAppContext, window: WindowHandle<Around>) -> Vec<MonochromeSprite> {
    cx.update_window(window.into(), |_, window, cx| {
        window.draw(cx).clear(cx);
        let scene = &window.rendered_frame.scene;
        assert!(scene.subpixel_sprites.is_empty());
        assert!(
            crate::fast::glyph_transform::current(window) == TransformationMatrix::unit(),
            "the transformation ends with the glyph"
        );
        scene.monochrome_sprites.clone()
    })
    .unwrap()
}

fn glyph_box_context() -> TestAppContext {
    TestAppContext::with_text_system(Arc::new(GlyphBoxTextSystem(NoopTextSystem)))
}

#[test]
fn a_glyph_carries_its_own_transformation() {
    let turn = turn_about(20., std::f32::consts::FRAC_PI_4);
    let mut cx = glyph_box_context();
    let (window, _) = open_glyphs(&mut cx, point(px(20.), px(20.)), turn);
    let sprites = glyph_sprites(&mut cx, window);
    assert_eq!(sprites.len(), 2);
    assert!(sprites.iter().all(|sprite| sprite.transformation == turn));
}

/// Under the unit it is still not a subpixel sprite: [`glyph_sprites`] checks.
#[test]
fn a_glyph_at_rest_is_rendered_as_it_is_in_motion() {
    let mut cx = glyph_box_context();
    let unit = TransformationMatrix::unit();
    let (window, _) = open_glyphs(&mut cx, point(px(20.), px(20.)), unit);
    assert_eq!(glyph_sprites(&mut cx, window).len(), 2);
}

#[test]
fn a_glyph_off_its_mask_is_drawn_when_it_is_brought_in() {
    let mut cx = glyph_box_context();
    let away = point(px(150.), px(20.));
    let (window, _) = open_glyphs(&mut cx, away, TransformationMatrix::unit());
    assert!(glyph_sprites(&mut cx, window).is_empty());
    let (window, _) = open_glyphs(&mut cx, away, translation(-120. * SCALE, 0.));
    assert_eq!(glyph_sprites(&mut cx, window).len(), 2);
}

#[test]
fn glyphs_drawn_from_last_frame_match_glyphs_drawn_from_scratch() {
    let turn = turn_about(20., -std::f32::consts::FRAC_PI_2);
    let mut cx = glyph_box_context();
    let (window, renders) = open_glyphs(&mut cx, point(px(20.), px(20.)), turn);
    let first = glyph_sprites(&mut cx, window);
    assert_eq!((first.len(), renders.get()), (2, 1));

    window.update(&mut cx, |_, _, cx| cx.notify()).unwrap();
    let reused = glyph_sprites(&mut cx, window);
    assert_eq!(renders.get(), 1, "their view was drawn from last frame");

    cx.update_window(window.into(), |_, window, _| {
        window.set_view_retention(false)
    })
    .unwrap();
    let scratch = glyph_sprites(&mut cx, window);
    assert!(renders.get() > 1, "their view was drawn from scratch");
    assert_eq!(format!("{reused:?}"), format!("{scratch:?}"));
    assert_eq!(format!("{first:?}"), format!("{scratch:?}"));

    // A change of the transformation reaches the next frame.
    let other = turn_about(20., 0.3);
    window
        .update(&mut cx, |around, window, cx| {
            window.set_view_retention(true);
            around.0.update(cx, |glyphs, cx| {
                glyphs.transformation = other;
                cx.notify();
            });
        })
        .unwrap();
    let sprites = glyph_sprites(&mut cx, window);
    assert_eq!(sprites.len(), 2);
    assert!(sprites.iter().all(|sprite| sprite.transformation == other));
}

/// Paints the glyphs of "AB" one by one, each blurred by `blur` and turned.
struct Blurred {
    blur: f32,
    turn: TransformationMatrix,
}

impl Render for Blurred {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (blur, turn) = (px(self.blur), self.turn);
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let run = TextRun {
                    len: 2,
                    font: window.text_style().font(),
                    color: crate::black(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window
                    .text_system()
                    .shape_line("AB".into(), px(8.), &[run], None);
                for run in &line.runs {
                    for glyph in &run.glyphs {
                        window
                            .paint_glyph_blurred(
                                point(px(20.), px(20.)) + glyph.position,
                                run.font_id,
                                glyph.id,
                                line.font_size,
                                crate::black(),
                                turn,
                                blur,
                            )
                            .expect("paint");
                    }
                }
            },
        )
        .size_full()
    }
}

#[test]
fn a_glyph_blurred_spreads_about_where_it_is_and_shares_its_tiles() {
    let turn = turn_about(20., 0.3);
    let mut cx = glyph_box_context();
    let window = cx.add_window(|_, _| Blurred { blur: 0., turn });
    let mut drawn = |blur: f32| {
        window
            .update(&mut cx, |view, _, cx| {
                view.blur = blur;
                cx.notify();
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.draw(cx).clear(cx);
            window.rendered_frame.scene.monochrome_sprites.clone()
        })
        .unwrap()
    };
    let sharp = drawn(0.);
    assert_eq!(sharp.len(), 2);
    let blurred = drawn(0.5);
    assert_eq!(blurred.len(), 2);
    // A deviation of one device pixel, at this scale: three pixels more a side.
    let spread = ScaledPixels(3.);
    for (sharp, blurred) in sharp.iter().zip(&blurred) {
        assert_eq!(blurred.bounds, sharp.bounds.dilate(spread));
        assert!(blurred.transformation == turn);
        assert_ne!(blurred.tile.tile_id, sharp.tile.tile_id);
    }
    // Too close to be told apart, it is the same tile; further, another.
    assert_eq!(drawn(0.52)[0].tile, blurred[0].tile);
    assert_ne!(drawn(0.8)[0].tile, blurred[0].tile);
    assert_eq!(drawn(0.5)[0].tile, blurred[0].tile);
}
