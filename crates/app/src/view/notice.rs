//! A few words on a small piece of glass of its own, for when the window is closed already.
use super::*;

pub const NOTICE_W: f32 = 380.0;
pub const NOTICE_H: f32 = 60.0;
pub const NOTICE_R: f32 = 20.0;

pub fn build(t: &Theme, fonts: &Shared, glyph: char, title: &'static str, hint: &'static str) -> Part {
    let mut pen = Pen::new(t, fonts);
    let tile = rect(10.0, 10.0, 40.0, 40.0);
    pen.fill(tile, R_TILE + 1.0, t.p.track);
    pen.icon(glyph, tile, 17.0, t.p.warn);
    pen.text(title, rect(62.0, 10.0, NOTICE_W - 76.0, 20.0), style(13.5, 600, t.p.text));
    pen.text(hint, rect(62.0, 30.0, NOTICE_W - 76.0, 18.0), style(12.0, 400, t.p.dim));
    pen.part(Key::Front(0), (0.0, 0.0), (NOTICE_W, NOTICE_H))
}
