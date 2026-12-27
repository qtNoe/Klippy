//! Where the glass goes. Everything in physical pixels; `k` is the scale of the monitor.
use crate::view::{GAP_CARET, H, SIDE, W};
use klippy_core::settings::Position;
use klippy_platform::Area;
use smooth_shapes::{rect, Rect};

/// Room around the glass for its shadow and for the swing of its springs.
const AIR: f32 = 56.0;
/// Distance to the edges of the work area.
const EDGE: f32 = 12.0;
/// The glass starts a little left of the pointer, so that the titles stand below it.
const LEAD: f32 = 28.0;

/// How much of the place the glass takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Narrow,
    Wide,
    Tall,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// The window that shows the glass, on the screen.
    pub win: Area,
    /// The glass without and with the preview, in the window.
    pub narrow: Rect,
    pub wide: Rect,
    /// As high as it can get, for what has many rows.
    pub tall: Rect,
    /// The preview is on the left.
    pub left: bool,
    /// The lower edge of the glass is the one that stays.
    pub above: bool,
    /// Where it comes out of, in the window.
    pub from: (f32, f32),
}

impl Place {
    pub fn anchor(&self) -> (f32, f32) {
        (self.left as u8 as f32, self.above as u8 as f32)
    }
    pub fn glass(&self, size: Size) -> Rect {
        match size {
            Size::Narrow => self.narrow,
            Size::Wide => self.wide,
            Size::Tall => self.tall,
        }
    }
    pub fn on_screen(&self, r: Rect) -> Area {
        Area { x: self.win.x + r.x.round() as i32, y: self.win.y + r.y.round() as i32, w: r.w.round() as i32, h: r.h.round() as i32 }
    }
}

/// `at` is an empty area where the pointer is. `h` is the height the content asks for in DIPs.
pub fn place(spot: Position, at: Area, work: Area, k: f32, h: f32) -> Place {
    let px = |v: f32| (v * k).round();
    let edge = px(EDGE);
    let (wx, wy, ww, wh) = (work.x as f32, work.y as f32, work.w as f32, work.h as f32);
    let (left_most, top_most, right_most, bottom_most) = (wx + edge, wy + edge, wx + ww - edge, wy + wh - edge);
    let (w, h) = (px(W), px(h.min(H)).min(wh - 2.0 * edge));
    let gap = px(GAP_CARET);
    let (cx, top, bottom) = (at.x as f32, at.y as f32, (at.y + at.h) as f32);

    let (x, y, above) = match spot {
        Position::Cursor => {
            let x = (cx - px(LEAD)).min(right_most - w).max(left_most);
            let (below, over) = (bottom_most - bottom - gap, top - gap - top_most);
            // Below if it fits, above if it fits there, else where there is more room; then it covers the pointer.
            let above = below < h && over > below;
            let y = if above { top - gap - h } else { bottom + gap };
            (x, y.min(bottom_most - h).max(top_most), above)
        }
        Position::Middle => ((wx + (ww - w) / 2.0).round(), (wy + (wh - h) / 2.0).round(), false),
        Position::TopLeft => (left_most, top_most, false),
        Position::TopRight => (right_most - w, top_most, false),
        Position::BottomLeft => (left_most, bottom_most - h, true),
        Position::BottomRight => (right_most - w, bottom_most - h, true),
    };

    let side = px(SIDE);
    let (room_right, room_left) = (right_most - (x + w), x - left_most);
    let left = room_right < side && room_left > room_right;
    let total = (w + side).min(right_most - left_most);
    let wide_x = if left { x + w - total } else { x };
    let wide_x = wide_x.min(right_most - total).max(left_most);

    // It grows away from the edge that stays, as far as there is room.
    let most = px(H).min(if above { y + h - top_most } else { bottom_most - y }).max(h);
    let tall_y = if above { y + h - most } else { y };

    let air = px(AIR);
    let (x0, x1) = (x.min(wide_x) - air, (x + w).max(wide_x + total) + air);
    let y0 = tall_y - air;
    let within = |r: Rect| r.offset(-x0, -y0);
    let origin = match spot {
        Position::Cursor => cx.clamp(x, x + w),
        Position::Middle => x + w / 2.0,
        Position::TopLeft | Position::BottomLeft => x,
        Position::TopRight | Position::BottomRight => x + w,
    };
    let from = (origin - x0, if above { y + h } else { y } - y0);
    Place {
        win: Area { x: x0 as i32, y: y0 as i32, w: (x1 - x0) as i32, h: (most + 2.0 * air) as i32 },
        narrow: within(rect(x, y, w, h)),
        wide: within(rect(wide_x, y, total, h)),
        tall: within(rect(x, tall_y, w, most)),
        left,
        above,
        from,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Area = Area { x: 0, y: 0, w: 1920, h: 1032 };
    fn caret(x: i32, y: i32) -> Area {
        Area { x, y, w: 1, h: 20 }
    }
    fn inside(p: &Place, r: Rect, work: Area) -> bool {
        let a = p.on_screen(r);
        a.x >= work.x + 12 && a.y >= work.y + 12 && a.x + a.w <= work.x + work.w - 12 && a.y + a.h <= work.y + work.h - 12
    }

    #[test]
    fn below_the_caret_with_the_preview_on_the_right() {
        let p = place(Position::Cursor, caret(600, 200), WORK, 1.0, H);
        let a = p.on_screen(p.narrow);
        assert_eq!((a.x, a.y, a.w, a.h), (572, 220 + GAP_CARET as i32, 400, 520));
        assert!(!p.left && !p.above);
        assert_eq!(p.wide.x, p.narrow.x);
        assert_eq!(p.from, (p.narrow.x + 28.0, p.narrow.y));
    }
    #[test]
    fn above_when_there_is_no_room_below() {
        let p = place(Position::Cursor, caret(600, 900), WORK, 1.0, H);
        let a = p.on_screen(p.narrow);
        assert!(p.above);
        assert_eq!(a.y + a.h, 900 - GAP_CARET as i32);
        assert_eq!(p.from.1, p.narrow.bottom());
        assert_eq!(p.anchor(), (0.0, 1.0));
    }
    #[test]
    fn the_preview_goes_left_at_the_right_edge() {
        let p = place(Position::Cursor, caret(1900, 200), WORK, 1.0, H);
        assert!(p.left && inside(&p, p.narrow, WORK) && inside(&p, p.wide, WORK));
        assert_eq!(p.wide.right(), p.narrow.right());
        assert_eq!(p.wide.x, p.narrow.x - SIDE);
    }
    #[test]
    fn always_inside_the_work_area() {
        let places = [Area { x: -2560, y: -300, w: 2560, h: 1400 }, WORK, Area { x: 1920, y: 0, w: 1080, h: 1880 }, Area { x: 0, y: 0, w: 1366, h: 728 }, Area { x: 0, y: 0, w: 900, h: 480 }];
        for work in places {
            for k in [1.0, 1.25, 1.5, 2.0] {
                if work.h < 500 && k > 1.0 {
                    continue;
                }
                for (fx, fy) in [(0.0, 0.0), (0.5, 0.5), (0.99, 0.99), (0.3, 1.2), (-0.4, 0.6), (1.0, 0.0)] {
                    let at = caret(work.x + (work.w as f32 * fx) as i32, work.y + (work.h as f32 * fy) as i32);
                    let p = place(Position::Cursor, at, work, k, H);
                    if work.w as f32 >= W * k + 24.0 * k {
                        assert!(inside(&p, p.narrow, work), "{work:?} {k} {at:?} {p:?}");
                        assert!(inside(&p, p.wide, work), "{work:?} {k} {at:?} {p:?}");
                        assert!(inside(&p, p.tall, work), "{work:?} {k} {at:?} {p:?}");
                    }
                    assert!(p.wide.w >= p.narrow.w);
                }
            }
        }
    }
    #[test]
    fn the_window_has_room_for_the_shadow() {
        let p = place(Position::Cursor, caret(600, 200), WORK, 1.5, H);
        for r in [p.narrow, p.wide, p.tall] {
            assert!(r.x >= 60.0 && r.y >= 60.0 && r.right() + 60.0 <= p.win.w as f32 && r.bottom() + 60.0 <= p.win.h as f32);
        }
    }
    #[test]
    fn the_fixed_places_are_in_their_corners_wherever_the_pointer_is() {
        use Position::*;
        for (spot, x, y) in [(TopLeft, 12, 12), (TopRight, 1508, 12), (BottomLeft, 12, 500), (BottomRight, 1508, 500), (Middle, 760, 256)] {
            let p = place(spot, caret(900, 300), WORK, 1.0, H);
            let a = p.on_screen(p.narrow);
            assert_eq!((a.x, a.y), (x, y), "{spot:?}");
            assert!(inside(&p, p.wide, WORK) && inside(&p, p.tall, WORK), "{spot:?}");
        }
    }
    #[test]
    fn a_short_history_gets_a_short_glass() {
        let p = place(Position::Cursor, caret(600, 680), WORK, 1.0, 300.0);
        assert!(!p.above && p.narrow.h == 300.0);
        // Down to the edge of the work area, which is all there is.
        assert_eq!((p.tall.y, p.tall.h), (p.narrow.y, 1032.0 - 12.0 - 708.0));
        let p = place(Position::Cursor, caret(600, 100), WORK, 1.0, 360.0);
        assert_eq!((p.tall.y, p.tall.h), (p.narrow.y, H));
        // Above the caret the lower edge stays.
        let p = place(Position::Cursor, caret(600, 1000), WORK, 1.0, 360.0);
        assert_eq!((p.above, p.tall.bottom(), p.tall.h), (true, p.narrow.bottom(), H));
    }
}
