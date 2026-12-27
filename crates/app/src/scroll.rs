//! Where a scrolled view is and where it is heading. Lengths are DIPs, 0 is the top.
use smooth_motion::{Animated, Motion, Spring};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

static MOVES: AtomicU32 = AtomicU32::new(1);

#[derive(Clone, Copy, Debug)]
pub struct Scroll {
    at: Animated,
    pub view: f32,
    pub total: f32,
    /// No movement has the number of another, whichever view it is in, so whoever shows them notices a new one.
    moves: u32,
}

/// One notch of a wheel.
const NOTCH: f32 = 104.0;
/// A way longer than this many views is not travelled but jumped, except for the last bit: everything passed
/// has to be painted.
const FAR: f32 = 1.4;
const LAST: f32 = 0.5;

impl Scroll {
    pub fn new(view: f32) -> Self {
        Self { at: Animated::new(0.0), view, total: 0.0, moves: 0 }
    }
    pub fn max(&self) -> f32 {
        (self.total - self.view).max(0.0)
    }
    pub fn now(&self, t: Instant) -> f32 {
        self.at.value(t)
    }
    pub fn motion(&self) -> (Animated, u32) {
        (self.at, self.moves)
    }
    pub fn target(&self) -> f32 {
        self.at.target()
    }
    pub fn settled(&self, t: Instant) -> bool {
        self.at.settled(t)
    }
    /// Everything that will be seen from now until it rests.
    pub fn span(&self, t: Instant) -> (f32, f32) {
        let (a, b) = (self.now(t), self.target());
        (a.min(b), a.max(b) + self.view)
    }
    pub fn to(&mut self, y: f32, on: Option<Spring>, t: Instant) {
        let y = y.clamp(0.0, self.max());
        let way = y - self.now(t);
        if on.is_some() && way.abs() > self.view * FAR {
            self.at.set(y - self.view * LAST * way.signum());
        }
        self.at.go(t, y, on);
        self.moves = MOVES.fetch_add(1, Ordering::Relaxed);
    }
    /// `delta` as Windows reports it: 120 is a notch, a touchpad sends less, up is positive.
    pub fn wheel(&mut self, delta: i32, m: &Motion, t: Instant) {
        let fine = delta % 120 != 0;
        self.to(self.target() - delta as f32 / 120.0 * NOTCH, if fine { m.track() } else { m.scroll() }, t);
    }
    /// Bring `y..y+h` into view with `air` around it, by the shortest way.
    pub fn reveal(&mut self, y: f32, h: f32, air: f32, on: Option<Spring>, t: Instant) {
        let (top, bottom) = (y - air, y + h + air - self.view);
        let now = self.target();
        if now > top {
            self.to(top, on, t);
        } else if now < bottom {
            self.to(bottom, on, t);
        }
    }
    /// The content or the view has another height now. Stays where it is if that still exists.
    pub fn resize(&mut self, view: f32, total: f32, t: Instant) {
        (self.view, self.total) = (view, total);
        if self.target() > self.max() {
            self.to(self.max(), None, t);
        }
    }
    /// Place and length of the thumb in a bar of length `bar`; nothing if all is in view.
    pub fn thumb(&self, y: f32, bar: f32) -> Option<(f32, f32)> {
        if self.max() < 1.0 {
            return None;
        }
        let len = (bar * self.view / self.total).max(28.0);
        Some(((bar - len) * (y / self.max()).clamp(0.0, 1.0), len))
    }
    /// Where to scroll to when the thumb's top is dragged to `top`.
    pub fn at_thumb(&self, top: f32, bar: f32) -> f32 {
        let len = (bar * self.view / self.total).max(28.0);
        top / (bar - len).max(1.0) * self.max()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn list() -> (Scroll, Motion, Instant) {
        let mut s = Scroll::new(400.0);
        let t = Instant::now();
        s.resize(400.0, 52_000.0, t);
        (s, Motion::default(), t)
    }

    #[test]
    fn notches_add_up_and_stop_at_the_ends() {
        let (mut s, m, t) = list();
        s.wheel(-120, &m, t);
        s.wheel(-120, &m, t);
        assert_eq!(s.target(), 208.0);
        assert!(!s.settled(t) && s.settled(t + Duration::from_secs(2)));
        for _ in 0..10 {
            s.wheel(120, &m, t);
        }
        assert_eq!(s.target(), 0.0);
        s.wheel(-30, &m, t);
        assert_eq!(s.target(), 26.0);
    }
    #[test]
    fn a_long_way_is_mostly_jumped() {
        let (mut s, m, t) = list();
        s.to(1e9, m.scroll(), t);
        assert_eq!(s.target(), 51_600.0);
        let (a, b) = s.span(t);
        assert!(b - a < 400.0 * 1.6, "{a}..{b}");
        s.to(0.0, None, t);
        assert_eq!(s.span(t), (0.0, 400.0));
    }
    #[test]
    fn reveals_by_the_shortest_way() {
        let (mut s, _, t) = list();
        s.reveal(100.0, 52.0, 10.0, None, t);
        assert_eq!(s.target(), 0.0, "in view already");
        s.reveal(390.0, 52.0, 10.0, None, t);
        assert_eq!(s.target(), 52.0);
        s.reveal(20.0, 52.0, 10.0, None, t);
        assert_eq!(s.target(), 10.0);
        s.reveal(0.0, 52.0, 10.0, None, t);
        assert_eq!(s.target(), 0.0);
    }
    #[test]
    fn shrinking_content_pulls_it_back() {
        let (mut s, _, t) = list();
        s.to(5_000.0, None, t);
        s.resize(400.0, 900.0, t);
        assert_eq!(s.target(), 500.0);
        s.resize(400.0, 100.0, t);
        assert_eq!((s.target(), s.thumb(0.0, 380.0)), (0.0, None));
    }
    #[test]
    fn the_thumb_goes_both_ways() {
        let (s, _, _) = list();
        let (top, len) = s.thumb(25_800.0, 380.0).unwrap();
        assert_eq!((top, len), (176.0, 28.0));
        assert!((s.at_thumb(top, 380.0) - 25_800.0).abs() < 0.1);
    }
}
