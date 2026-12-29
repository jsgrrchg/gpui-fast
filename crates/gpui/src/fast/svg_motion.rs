//! Per-sprite clocks for finite SVG motion. Keep the start in the value copied
//! into the scene so a replay, remount or new window cannot restart the clock.

use crate::{App, TimedTransformation, Transformation, Window};
use gpui_scheduler::Instant;
use std::time::Duration;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Motion {
    start: Instant,
    pose: fn(f32) -> Transformation,
}

impl PartialEq for Motion {
    fn eq(&self, other: &Self) -> bool {
        self.start == other.start && std::ptr::fn_addr_eq(self.pose, other.pose)
    }
}

impl TimedTransformation {
    /// Play a complete pose curve once, from progress 0 to 1. Keep the same
    /// monotonic start across renders. The curve replaces interpolation and
    /// easing. Only the frame rate limit applies. Reduced motion shows the
    /// starting pose. Zero duration immediately shows the final pose.
    pub fn once(start: Instant, duration: Duration, pose: fn(f32) -> Transformation) -> Self {
        if duration.is_zero() {
            return pose(1.).into();
        }
        let mut timed = Self::new(duration).from(pose(0.));
        timed.fast_motion = Some(Motion { start, pose });
        timed
    }
}

pub(crate) fn is_animated(timed: &TimedTransformation, repeating: bool) -> bool {
    repeating || timed.fast_motion.is_some()
}

pub(crate) struct Tick {
    now: Instant,
    synced: Duration,
    interval: Option<Duration>,
}

pub(crate) fn advance(window: &mut Window, cx: &App) {
    let now = cx.background_executor().now();
    let mut tick = Tick {
        now,
        synced: now - cx.synced_animation_epoch,
        interval: None,
    };
    window.rendered_frame.scene.advance_animations(&mut tick);
    window.scene_animation_interval.set(tick.interval);
}

pub(crate) fn sample(tick: &mut Tick, timed: &TimedTransformation) -> Transformation {
    let pose = if let Some(motion) = timed.fast_motion {
        let elapsed = tick.now.saturating_duration_since(motion.start);
        // The present in progress still paints this endpoint. Only animations
        // that need another present participate in choosing its interval.
        if elapsed >= timed.period {
            return (motion.pose)(1.);
        }
        (motion.pose)(elapsed.as_secs_f32() / timed.period.as_secs_f32())
    } else {
        timed.at(tick.synced)
    };
    let interval = timed.min_frame_interval().unwrap_or_default();
    tick.interval = Some(tick.interval.map_or(interval, |old| old.min(interval)));
    pose
}

#[cfg(test)]
mod tests {
    use super::{Duration, Instant, TimedTransformation, Transformation};
    use crate::{
        Context, IntoElement, ParentElement, Render, Styled, TestAppContext, VisualTestContext,
        Window, div, point, px, red, svg,
    };
    use std::{cell::Cell, rc::Rc};

    const LENGTH: Duration = Duration::from_millis(900);
    fn hop(t: f32) -> Transformation {
        let (h, u) = if t < 0.61 {
            (5., t / 0.61)
        } else {
            (2., (t - 0.61) / (1. - 0.61))
        };
        Transformation::translate(point(px(0.), px(-4. * h * u * (1. - u))))
    }

    struct Icons {
        start: Instant,
        renders: Rc<Cell<usize>>,
    }

    impl Render for Icons {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.renders.set(self.renders.get() + 1);
            let icon = |motion| {
                const DATA: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="8" height="16"/></svg>"#;
                svg()
                    .data(DATA)
                    .size(px(16.))
                    .text_color(red())
                    .with_timed_transformation(motion)
            };
            div()
                .child(icon(
                    TimedTransformation::once(self.start, LENGTH, hop).with_max_fps(90.),
                ))
                .child(icon(
                    TimedTransformation::once(
                        self.start + Duration::from_millis(100),
                        LENGTH,
                        |t| Transformation::translate(point(px(t * 10.), px(0.))),
                    )
                    .with_max_fps(20.),
                ))
        }
    }

    fn frame(cx: &mut VisualTestContext, micros: u64, fps: Option<f64>, x: f32, y: f32) {
        cx.executor().advance_clock(Duration::from_micros(micros));
        cx.update(|window, cx| {
            assert_eq!(window.simulate_next_frame(cx), 0);
            window.advance_scene_animations(cx);
            assert_eq!(
                window.scene_animation_interval.get(),
                fps.map(|f| Duration::from_secs_f64(1. / f))
            );
            let scale = window.scale_factor();
            let sprites = &window.rendered_frame.scene.monochrome_sprites;
            assert_eq!(sprites.len(), 2);
            let offset = sprites.iter().fold([0., 0.], |[x, y], sprite| {
                let [dx, dy] = sprite.transformation.translation;
                [x + dx / scale, y + dy / scale]
            });
            assert!(
                (offset[0] - x).abs() < 1e-4 && (offset[1] - y).abs() < 1e-4,
                "{offset:?}"
            );
        });
    }

    #[crate::test]
    fn staggered_motion_survives_redraw_and_stops(cx: &mut TestAppContext) {
        let renders = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view(|_, cx| Icons {
            start: cx.background_executor().now(),
            renders: renders.clone(),
        });
        cx.run_until_parked();
        let before = renders.get();
        frame(cx, 0, Some(90.), 0., 0.);
        frame(cx, 274500, Some(90.), 174.5 / 90., -5.);
        frame(cx, 274500, Some(90.), 449. / 90., 0.);
        assert_eq!(renders.get(), before);
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        assert!(renders.get() > before);
        let before = renders.get();
        frame(cx, 175500, Some(90.), 624.5 / 90., -2.);
        frame(cx, 175500, Some(20.), 800. / 90., 0.);
        frame(cx, 100000, None, 10., 0.);
        frame(cx, 900000, None, 10., 0.);
        assert_eq!(renders.get(), before);
    }

    #[crate::test]
    fn reduced_motion_needs_no_frames(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (_, cx) = cx.add_window_view(|_, cx| Icons {
            start: cx.background_executor().now(),
            renders: Rc::default(),
        });
        cx.run_until_parked();
        frame(cx, 274500, None, 0., 0.);
    }
}
