/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Paint-side smooth scrolling animations.
//!
//! Smooth scrolls are advanced on the paint thread, independently of the script
//! thread, so that page main-thread work cannot stall the animation. A timer
//! keeps them advancing even when the embedder is not rendering.
//! Initial support is limited to the root viewport scroll id.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use embedder_traits::EventLoopWaker;
use servo_base::id::PipelineId;
use webrender_api::ExternalScrollId;
use webrender_api::units::LayoutVector2D;

use crate::refresh_driver::TimerRefreshDriver;

/// Frame interval for active smooth scrolls.
const FRAME_INTERVAL: Duration = Duration::from_millis(8);

/// Maximum time a smooth scroll waits for its scroll node before being dropped.
const PENDING_TIMEOUT: Duration = Duration::from_secs(5);

/// Drives smooth scrolling animations.
///
/// The paint refresh driver only advances while the embedder is rendering, so
/// this uses the same timer + event-loop wake approach as `WebContentAnimator`
/// to keep smooth scrolls moving in headless or idle embeds.
///
/// Note: This does not control scroll offsets caused by layout or user input
/// (wheel, touch panning, fling, keyboard); it only advances smooth scrolls
/// started through `StartSmoothScroll`.
pub(crate) struct SmoothScrollAnimator {
    event_loop_waker: Box<dyn EventLoopWaker>,
    timer_refresh_driver: Rc<TimerRefreshDriver>,
    timer_scheduled: Cell<bool>,
    need_update: Arc<AtomicBool>,
}

impl SmoothScrollAnimator {
    pub(crate) fn new(
        event_loop_waker: Box<dyn EventLoopWaker>,
        timer_refresh_driver: Rc<TimerRefreshDriver>,
    ) -> Self {
        Self {
            event_loop_waker,
            timer_refresh_driver,
            timer_scheduled: Cell::new(false),
            need_update: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Schedules the next smooth-scroll tick if animations exist and none is pending.
    pub(crate) fn schedule_timer_if_necessary(&self, has_animations: bool) {
        if !has_animations || self.timer_scheduled.get() {
            return;
        }

        let event_loop_waker = self.event_loop_waker.clone_box();
        let need_update = self.need_update.clone();
        self.timer_refresh_driver.queue_timer(
            FRAME_INTERVAL,
            Box::new(move || {
                need_update.store(true, Ordering::Relaxed);
                event_loop_waker.wake();
            }),
        );
        self.timer_scheduled.set(true);
    }

    /// Returns `true` once when an update is due, and clears the scheduled state.
    pub(crate) fn take_need_update(&self) -> bool {
        if !self.need_update.swap(false, Ordering::Relaxed) {
            return false;
        }
        self.timer_scheduled.set(false);
        true
    }
}

/// How a smooth scroll maps time to distance.
#[derive(Clone, Copy)]
pub(crate) struct SmoothScrollProfile {
    ease_fn: fn(f64) -> f64,
    duration_fn: fn(LayoutVector2D) -> Duration,
}

impl SmoothScrollProfile {
    pub(crate) fn ease(&self, progress: f64) -> f64 {
        (self.ease_fn)(progress)
    }

    pub(crate) fn duration_for_delta(&self, delta: LayoutVector2D) -> Duration {
        (self.duration_fn)(delta)
    }
}

/// Chromium's desktop programmatic-scroll profile: distance-based duration and a
/// cubic-bezier curve that front-loads the movement.
pub(crate) const PROGRAMMATIC_SCROLL_PROFILE: SmoothScrollProfile = SmoothScrollProfile {
    ease_fn: ease,
    duration_fn: duration_for_delta,
};

/// An active smooth scroll.
///
/// The start position, start time, and duration are armed on the first tick
/// where the scroll node exists. Animations requested before the first display
/// list therefore do not age while they are pending.
pub(crate) struct SmoothScrollAnimation {
    pub(crate) target: LayoutVector2D,
    pub(crate) start: LayoutVector2D,
    pub(crate) start_time: Option<Instant>,
    /// When this animation was requested. Used to expire animations whose scroll
    /// node never appears.
    requested_at: Instant,
    pub(crate) duration: Duration,
    pub(crate) profile: SmoothScrollProfile,
}

impl SmoothScrollAnimation {
    pub(crate) fn new(
        target: LayoutVector2D,
        requested_at: Instant,
        profile: SmoothScrollProfile,
    ) -> Self {
        Self {
            target,
            start: LayoutVector2D::zero(),
            start_time: None,
            requested_at,
            duration: Duration::ZERO,
            profile,
        }
    }

    /// Whether this animation has waited too long for its scroll node to appear.
    pub(crate) fn is_pending_expired(&self, now: Instant) -> bool {
        self.start_time.is_none() &&
            now.saturating_duration_since(self.requested_at) >= PENDING_TIMEOUT
    }
}

/// The result of advancing smooth scroll animations by one frame.
pub(crate) struct SmoothScrollFrame {
    /// Scroll offsets that must be sent to WebRender.
    pub(crate) offsets: Vec<(ExternalScrollId, LayoutVector2D)>,
    /// Pipelines and scroll ids whose new offsets must be sent back to script.
    pub(crate) notifications: Vec<(PipelineId, ExternalScrollId)>,
}

/// Chromium's programmatic smooth-scroll duration:
/// `min(sqrt(max(|dx|, |dy|)) / 60, 1.5)` seconds.
fn duration_for_delta(delta: LayoutVector2D) -> Duration {
    let max_delta = delta.x.abs().max(delta.y.abs()) as f64;
    Duration::from_secs_f64((max_delta.sqrt() / 60.0).min(1.5))
}

/// Chromium's desktop programmatic-scroll curve: `cubic-bezier(0.4, 0, 0, 1)`.
fn ease(progress: f64) -> f64 {
    cubic_bezier(0.4, 0.0, 0.0, 1.0, progress.clamp(0.0, 1.0))
}

/// Solves a cubic-bezier timing function from `(0, 0)` to `(1, 1)` for a given
/// x (time progress) and returns the corresponding y (output progress).
fn cubic_bezier(x1: f64, y1: f64, x2: f64, y2: f64, x: f64) -> f64 {
    let cx = 3.0 * x1;
    let bx = 3.0 * (x2 - x1) - cx;
    let ax = 1.0 - cx - bx;
    let cy = 3.0 * y1;
    let by = 3.0 * (y2 - y1) - cy;
    let ay = 1.0 - cy - by;

    let sample_x = |t: f64| ((ax * t + bx) * t + cx) * t;
    let sample_dx = |t: f64| (3.0 * ax * t + 2.0 * bx) * t + cx;
    let sample_y = |t: f64| ((ay * t + by) * t + cy) * t;

    // Newton-Raphson first; fall back to bisection when the derivative is tiny.
    let mut t = x;
    for _ in 0..8 {
        let error = sample_x(t) - x;
        if error.abs() < 1e-6 {
            return sample_y(t);
        }
        let derivative = sample_dx(t);
        if derivative.abs() < 1e-6 {
            break;
        }
        t -= error / derivative;
    }

    let (mut low, mut high) = (0.0, 1.0);
    let mut t = x.clamp(0.0, 1.0);
    for _ in 0..30 {
        let sample = sample_x(t);
        if (sample - x).abs() < 1e-6 {
            break;
        }
        if sample < x {
            low = t;
        } else {
            high = t;
        }
        t = (low + high) / 2.0;
    }
    sample_y(t)
}
