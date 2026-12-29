//! Pixel tests of glass (`fast/glass.rs`) run by each GPU renderer.
//!
//! The module that includes this file has `render_glass`, which draws a scene
//! into a square texture of a side and returns its pixels as RGBA bytes, or
//! `None` without a GPU to draw with, `render_glass_div`, which draws an
//! element, and `pixel`.

use super::{pixel, render_glass, render_glass_div};
use gpui::{
    Bounds, ContentMask, Corners, Hsla, Quad, ScaledPixels, Scene, glass::Glass, point, px, rgba,
    size,
};

const SIDE: usize = 160;

/// How far from the blur the panel's grain takes a pixel, in levels.
const GRAIN: f32 = 1.5;

fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<ScaledPixels> {
    Bounds::new(
        point(ScaledPixels(x), ScaledPixels(y)),
        size(ScaledPixels(width), ScaledPixels(height)),
    )
}

fn everywhere() -> Bounds<ScaledPixels> {
    rect(0., 0., SIDE as f32, SIDE as f32)
}

fn quad(scene: &mut Scene, bounds: Bounds<ScaledPixels>, color: u32) {
    scene.insert_primitive(Quad {
        bounds,
        content_mask: ContentMask {
            bounds: everywhere(),
        },
        background: Hsla::from(rgba(color)).into(),
        ..Default::default()
    });
}

fn glass(bounds: Bounds<ScaledPixels>, blur_radius: f32) -> Glass {
    Glass {
        bounds,
        content_mask: everywhere(),
        corner_radii: Corners::default(),
        blur_radius: ScaledPixels(blur_radius),
        opacity: 1.,
        saturation: 1.,
    }
}

/// Opaque and translucent rectangles all over the frame, its edges too.
fn paint_ground(scene: &mut Scene) {
    quad(scene, everywhere(), 0x203040ff);
    for (i, color) in [0xff0000ff, 0x00ff00ff, 0x0000ffff, 0xffffff80, 0xffff00ff]
        .into_iter()
        .enumerate()
    {
        let at = i as f32 * 31.;
        quad(scene, rect(at, 0., 14., 90.), color);
        quad(scene, rect(20., at + 6., 120., 9.), color);
    }
}

fn drawn(paint: impl FnOnce(&mut Scene)) -> Option<Vec<u8>> {
    let mut scene = Scene::default();
    paint(&mut scene);
    scene.finish();
    render_glass(&scene, SIDE)
}

/// `pixels` blurred with a gaussian of deviation `sigma`, the frame's edges
/// going on beyond it.
fn blurred(pixels: &[u8], sigma: f32) -> Vec<f32> {
    let reach = (sigma * 3.).ceil() as i32;
    let weights: Vec<f32> = (-reach..=reach)
        .map(|k| (-((k * k) as f32) / (2. * sigma * sigma)).exp())
        .collect();
    let total: f32 = weights.iter().sum();
    let pass = |from: &[f32], across: bool| {
        let mut to = vec![0.; from.len()];
        for y in 0..SIDE as i32 {
            for x in 0..SIDE as i32 {
                for (k, weight) in (-reach..=reach).zip(&weights) {
                    let (x, y) = if across { (x + k, y) } else { (x, y + k) };
                    let clamp = |at: i32| at.clamp(0, SIDE as i32 - 1) as usize;
                    let from = &from[(clamp(y) * SIDE + clamp(x)) * 4..][..4];
                    let (x, y) = if across { (x - k, y) } else { (x, y - k) };
                    let to = &mut to[(y as usize * SIDE + x as usize) * 4..][..4];
                    for (to, from) in to.iter_mut().zip(from) {
                        *to += from * weight / total;
                    }
                }
            }
        }
        to
    };
    let pixels: Vec<f32> = pixels.iter().map(|byte| *byte as f32).collect();
    pass(&pass(&pixels, true), false)
}

/// Checks that `actual` is `beneath`, and where `inside` says so, blurred with
/// `sigma`, within `tolerance` levels besides the grain.
fn assert_glass(
    actual: &[u8],
    beneath: &[u8],
    sigma: f32,
    tolerance: f32,
    inside: impl Fn(usize, usize) -> bool,
) {
    let blurred = blurred(beneath, sigma);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let got = pixel(actual, SIDE, x, y);
            if !inside(x, y) {
                let expected = pixel(beneath, SIDE, x, y);
                assert_eq!(got, expected, "outside the panel, at ({x}, {y})");
                continue;
            }
            let expected = &blurred[(y * SIDE + x) * 4..][..4];
            assert!(
                got.iter()
                    .zip(expected)
                    .all(|(got, expected)| (*got as f32 - expected).abs() <= tolerance + GRAIN),
                "in the panel, at ({x}, {y}): {got:?}, not {expected:?}"
            );
        }
    }
}

fn within(x: usize, y: usize, left: usize, top: usize, width: usize, height: usize) -> bool {
    (left..left + width).contains(&x) && (top..top + height).contains(&y)
}

#[test]
fn glass_shows_what_is_beneath_it_blurred() {
    let Some(beneath) = drawn(paint_ground) else {
        return;
    };
    // The widest ones are blurred in smaller textures. A panel at the frame's
    // corner has less around it.
    for (sigma, tolerance) in [
        (1., 2.),
        (4., 2.),
        (12., 2.),
        (20., 3.),
        (32., 3.),
        (48., 3.),
    ] {
        for (left, top) in [(30, 40), (0, 0), (90, 80)] {
            let actual = drawn(|scene| {
                paint_ground(scene);
                let panel = rect(left as f32, top as f32, 70., 80.);
                scene.insert_primitive(glass(panel, sigma).sprite());
            })
            .unwrap();
            assert_glass(&actual, &beneath, sigma, tolerance, |x, y| {
                within(x, y, left, top, 70, 80)
            });
        }
    }
}

/// Opaque rectangles are drawn before the rest of what is painted with them:
/// not those painted after glass, which are drawn over it.
#[test]
fn glass_does_not_show_what_is_painted_after_it() {
    let Some(beneath) = drawn(paint_ground) else {
        return;
    };
    let actual = drawn(|scene| {
        paint_ground(scene);
        scene.insert_primitive(glass(rect(30., 40., 70., 80.), 6.).sprite());
        // Over a corner of the panel, and beside it.
        quad(scene, rect(20., 30., 30., 30.), 0xff00ffff);
        quad(scene, rect(102., 40., 20., 80.), 0xff00ffff);
    })
    .unwrap();
    let over = |x, y| within(x, y, 20, 30, 30, 30) || within(x, y, 102, 40, 20, 80);
    let mut expected = beneath.clone();
    for y in 0..SIDE {
        for x in 0..SIDE {
            if over(x, y) {
                assert_eq!(pixel(&actual, SIDE, x, y), [255, 0, 255, 255]);
                expected[(y * SIDE + x) * 4..][..4]
                    .copy_from_slice(&actual[(y * SIDE + x) * 4..][..4]);
            }
        }
    }
    let blurred = blurred(&beneath, 6.);
    for y in 0..SIDE {
        for x in 0..SIDE {
            if over(x, y) {
                continue;
            }
            let got = pixel(&actual, SIDE, x, y);
            let at = (y * SIDE + x) * 4;
            for channel in 0..4 {
                let wanted = match within(x, y, 30, 40, 70, 80) {
                    true => blurred[at + channel],
                    false => beneath[at + channel] as f32,
                };
                assert!(
                    (got[channel] as f32 - wanted).abs() <= 2. + GRAIN,
                    "at ({x}, {y}): {got:?}, not {wanted} in channel {channel}"
                );
            }
        }
    }
}

#[test]
fn glass_is_cut_by_its_corners_and_its_mask() {
    let Some(beneath) = drawn(paint_ground) else {
        return;
    };
    let actual = drawn(|scene| {
        paint_ground(scene);
        let mut glass = glass(rect(30., 40., 80., 80.), 5.);
        glass.corner_radii = Corners {
            top_left: ScaledPixels(20.),
            top_right: ScaledPixels(0.),
            bottom_right: ScaledPixels(10.),
            bottom_left: ScaledPixels(40.),
        };
        glass.content_mask = rect(0., 0., 160., 100.);
        scene.insert_primitive(glass.sprite());
    })
    .unwrap();
    let in_corners = |x: usize, y: usize| {
        let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
        // Its center, and which way it is rounded.
        [
            (50., 60., 20., -1., -1.),
            (100., 110., 10., 1., 1.),
            (70., 80., 40., -1., 1.),
        ]
        .into_iter()
        .any(|(cx, cy, radius, right, down): (f32, f32, f32, f32, f32)| {
            (x - cx) * right > 0. && (y - cy) * down > 0. && (x - cx).hypot(y - cy) > radius
        })
    };
    assert_glass(&actual, &beneath, 5., 2., |x, y| {
        within(x, y, 30, 40, 80, 60) && !in_corners(x, y)
    });
}

/// The blur mixes in what is beside the panel past its clip, however many
/// things are painted there one over the other.
#[test]
fn glass_blurs_what_its_clip_leaves_out() {
    let ground = |scene: &mut Scene| {
        quad(scene, everywhere(), 0x203040ff);
        for (inset, color) in [(0., 0xff0000ff), (1., 0x00ff0080), (2., 0xffff00ff)] {
            quad(scene, rect(20. + inset, 40., 38. - 2. * inset, 80.), color);
        }
    };
    let Some(beneath) = drawn(ground) else {
        return;
    };
    let actual = drawn(|scene| {
        ground(scene);
        let mut glass = glass(rect(60., 40., 70., 80.), 6.);
        glass.content_mask = glass.bounds;
        scene.insert_primitive(glass.sprite());
    })
    .unwrap();
    assert_glass(&actual, &beneath, 6., 2., |x, y| {
        within(x, y, 60, 40, 70, 80)
    });
}

#[test]
fn glass_fades_in_over_what_is_beneath_it() {
    let Some(beneath) = drawn(paint_ground) else {
        return;
    };
    let actual = drawn(|scene| {
        paint_ground(scene);
        let mut glass = glass(rect(30., 40., 70., 80.), 6.);
        glass.opacity = 0.25;
        scene.insert_primitive(glass.sprite());
    })
    .unwrap();
    let blurred = blurred(&beneath, 6.);
    for (x, y) in [(31, 41), (62, 70), (99, 119), (45, 100)] {
        let at = (y * SIDE + x) * 4;
        for channel in 0..4 {
            let expected = beneath[at + channel] as f32 * 0.75 + blurred[at + channel] * 0.25;
            assert!((actual[at + channel] as f32 - expected).abs() <= 2.);
        }
    }
}

/// The grain is of a level or two, which a flat color shows best: it
/// leaves the mean as it was, and is the same in every frame.
#[test]
fn glass_has_a_grain_no_one_sees() {
    let paint = |scene: &mut Scene| {
        quad(scene, everywhere(), 0x406080ff);
        scene.insert_primitive(glass(rect(20., 20., 120., 120.), 20.).sprite());
    };
    let Some(pixels) = drawn(paint) else {
        return;
    };
    assert!(drawn(paint).unwrap() == pixels, "it does not move");
    let mut off = [0; 3];
    let mut grained = 0;
    for y in 20..140 {
        for x in 20..140 {
            let pixel = pixel(&pixels, SIDE, x, y);
            let by = [0x40, 0x60, 0x80].map(i32::from);
            let by: [i32; 3] = std::array::from_fn(|channel| pixel[channel] as i32 - by[channel]);
            assert!(by.iter().all(|by| by.abs() <= 2), "at ({x}, {y}): {by:?}");
            grained += usize::from(by != [0; 3]);
            for (off, by) in off.iter_mut().zip(by) {
                *off += by;
            }
        }
    }
    let area = 120 * 120;
    assert!((area / 3..area).contains(&grained), "{grained}");
    assert!(
        off.iter().all(|off| off.abs() < area as i32 / 10),
        "{off:?}"
    );
}

/// The colors a blur mixes are as far from gray as they are told to, and keep
/// how light they are.
#[test]
fn glass_is_as_vivid_as_it_says() {
    let color: [f32; 3] = [96., 128., 160.];
    let gray = color[0] * 0.2126 + color[1] * 0.7152 + color[2] * 0.0722;
    for saturation in [0., 0.5, 1., 1.5, 8.] {
        let Some(pixels) = drawn(|scene| {
            quad(scene, everywhere(), 0x6080a0ff);
            let mut glass = glass(rect(20., 20., 120., 120.), 8.);
            glass.saturation = saturation;
            scene.insert_primitive(glass.sprite());
        }) else {
            return;
        };
        let expected = color.map(|channel| (gray + (channel - gray) * saturation).clamp(0., 255.));
        for (x, y) in [(21, 21), (80, 80), (81, 80), (138, 100)] {
            let got = pixel(&pixels, SIDE, x, y);
            assert_eq!(got[3], 255);
            for (got, expected) in got.iter().zip(expected) {
                assert!(
                    (*got as f32 - expected).abs() <= 2.,
                    "{saturation}, at ({x}, {y}): {got}, not {expected}"
                );
            }
        }
        assert_eq!(pixel(&pixels, SIDE, 10, 80), [0x60, 0x80, 0xa0, 255]);
    }
}

/// Both a panel within another and one beside it, which it reaches.
#[test]
fn glass_over_glass_blurs_it() {
    let first = |scene: &mut Scene| {
        paint_ground(scene);
        scene.insert_primitive(glass(rect(20., 30., 100., 100.), 8.).sprite());
        quad(scene, rect(20., 30., 100., 100.), 0xffffff80);
        quad(scene, rect(30., 60., 40., 10.), 0xff0000ff);
    };
    let Some(beneath) = drawn(first) else {
        return;
    };
    for (left, top) in [(40, 50), (124, 40)] {
        let actual = drawn(|scene| {
            first(scene);
            let panel = rect(left as f32, top as f32, 30., 60.);
            scene.insert_primitive(glass(panel, 8.).sprite());
        })
        .unwrap();
        assert_glass(&actual, &beneath, 8., 2., |x, y| {
            within(x, y, left, top, 30, 60)
        });
    }
}

/// The panels of a frame are blurred in the same textures, one after the
/// other, each a part of them of its own size; and what changes beneath them
/// shows in the frame it changes in.
#[test]
fn glass_shares_its_textures_with_the_glass_before_it() {
    let panels = [
        (rect(4., 4., 150., 40.), 40.),
        (rect(100., 60., 20., 90.), 4.),
        (rect(10., 60., 60., 90.), 20.),
        (rect(130., 60., 30., 100.), 33.),
    ];
    for color in [0xff0000ff, 0x00ffffff] {
        let ground = |scene: &mut Scene| {
            paint_ground(scene);
            quad(scene, rect(0., 44., 160., 30.), color);
        };
        let Some(beneath) = drawn(ground) else {
            return;
        };
        // Alone, and after others that are painted over since.
        for (index, (panel, sigma)) in panels.into_iter().enumerate() {
            let alone = drawn(|scene| {
                ground(scene);
                scene.insert_primitive(glass(panel, sigma).sprite());
            })
            .unwrap();
            let left = panel.left().0 as usize;
            let top = panel.top().0 as usize;
            let (width, height) = (panel.size.width.0 as usize, panel.size.height.0 as usize);
            assert_glass(&alone, &beneath, sigma, 3., |x, y| {
                within(x, y, left, top, width, height)
            });
            let after_others = drawn(|scene| {
                ground(scene);
                for (other, sigma) in panels.into_iter().skip(index + 1) {
                    scene.insert_primitive(glass(other, sigma).sprite());
                }
                quad(scene, everywhere(), 0x203040ff);
                ground(scene);
                scene.insert_primitive(glass(panel, sigma).sprite());
            })
            .unwrap();
            assert!(alone == after_others, "panel {index}");
        }
    }
}

/// A rounded clip's content is drawn in the place of the clip: glass in it
/// blurs what is outside it too, and is cut by it. The opaque rectangles
/// painted after the clip stay out of it.
#[gpui::test]
fn glass_in_a_rounded_clip_is_cut_by_it(cx: &mut gpui::TestAppContext) {
    use gpui::{ParentElement as _, Styled as _};
    let (pixels, side) = render_glass_div(cx, || {
        gpui::div()
            .relative()
            .size(px(64.))
            .bg(gpui::white())
            .child(
                gpui::div()
                    .absolute()
                    .size(px(64.))
                    .left(px(32.))
                    .bg(gpui::black()),
            )
            .child(
                gpui::div()
                    .absolute()
                    .size(px(64.))
                    .rounded(px(24.))
                    .overflow_hidden()
                    .child(
                        gpui::canvas(
                            |_, _, _| {},
                            |bounds, _, window, _| {
                                window.paint_backdrop_blur(bounds, Corners::default(), px(4.))
                            },
                        )
                        .size_full(),
                    ),
            )
            .child(
                gpui::div()
                    .absolute()
                    .top(px(40.))
                    .left(px(20.))
                    .size(px(10.))
                    .bg(gpui::red()),
            )
    });
    let sample = |x, y| pixel(&pixels, side, x * side / 64, y * side / 64);
    for (x, color) in [(0, 255), (63, 0)] {
        for y in [0, 63] {
            assert_eq!(
                sample(x, y),
                [color, color, color, 255],
                "cut at ({x}, {y})"
            );
        }
        let plain = sample(x, 32);
        assert!(
            plain[..3].iter().all(|got| got.abs_diff(color) <= 2),
            "a plain part: {plain:?}"
        );
    }
    let edge = sample(32, 4)[0];
    assert!(
        (100..=155).contains(&edge),
        "blurred where they meet: {edge}"
    );
    assert!(sample(29, 4)[0] > edge && sample(35, 4)[0] < edge);
    assert_eq!(sample(25, 45), [255, 0, 0, 255], "drawn over it");
    let beside = sample(18, 45);
    assert_eq!(beside[0], beside[1], "and not blurred into it: {beside:?}");
}
