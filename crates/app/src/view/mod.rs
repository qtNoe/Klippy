//! What there is to see. A view turns the state into parts; a part is a list of drawing operations
//! and of the places in it that can be clicked. Nothing here knows about windows or the compositor,
//! so the same parts go on the screen (`stage`), into a picture (`render`) and to screen readers.
//! All lengths are DIPs.
pub mod form;
pub mod glyphs;
pub mod main;
pub mod notice;
pub mod side;

use crate::glyphs::Tile;
use crate::panel::Board;
use crate::strings::{Strings, DE, EN};
use klippy_core::{Filter, ItemId};
use klippy_platform::Look;
use smooth_compose::painter::Shared;
use smooth_compose::{Align, Backdrop, Bitmap, Face, Painter, Paragraph, TextStyle};
use smooth_motion::{Motion, Style};
use smooth_shapes::color::{readable, rgb, Color, Palette};
use smooth_shapes::{rect, Rect};
use std::borrow::Cow;
use std::ops::Range;
use std::rc::Rc;

pub const W: f32 = 400.0;
pub const H: f32 = 520.0;
/// The least height that still holds a preview and the empty states.
pub const H_MIN: f32 = 360.0;
/// What the glass grows by for the preview.
pub const SIDE: f32 = 388.0;
pub const PAD: f32 = 12.0;
pub const INNER: f32 = W - 2.0 * PAD;
pub const RADIUS: f32 = 22.0;
/// Fields, cards, the selection.
pub const R_CARD: f32 = 12.0;
pub const R_TILE: f32 = 10.0;
pub const R_BUTTON: f32 = 8.0;
pub const ROW: f32 = 52.0;
pub const TILE: f32 = 40.0;
pub const HEAD: f32 = 28.0;
/// The scroll bar: how wide it is and how far from what it belongs to.
pub const BAR_W: f32 = 3.0;
pub const BAR_GAP: f32 = 5.0;
/// Between the caret and the glass.
pub const GAP_CARET: f32 = 8.0;

pub const FILTERS: [Filter; 5] = [Filter::All, Filter::Text, Filter::Links, Filter::Images, Filter::Files];

/// Glyphs of Segoe Fluent Icons.
pub mod icon {
    pub const SEARCH: char = '\u{e721}';
    pub const CLEAR: char = '\u{e711}';
    pub const GEAR: char = '\u{e713}';
    pub const TEXT: char = '\u{e8d2}';
    pub const LINK: char = '\u{e71b}';
    pub const CODE: char = '\u{e943}';
    pub const PICTURE: char = '\u{e91b}';
    pub const FILE: char = '\u{e8a5}';
    pub const PIN: char = '\u{e718}';
    pub const UNPIN: char = '\u{e77a}';
    pub const DELETE: char = '\u{e74d}';
    pub const COPY: char = '\u{e8c8}';
    pub const EYE: char = '\u{e890}';
    pub const DONE: char = '\u{e73e}';
    pub const GLOBE: char = '\u{e774}';
    pub const FOLDER: char = '\u{e838}';
    pub const BACK: char = '\u{e72b}';
    pub const PAUSE: char = '\u{e769}';
    pub const WARNING: char = '\u{e7ba}';
    pub const SHIELD: char = '\u{ea18}';
    pub const CLIPBOARD: char = '\u{f0e3}';
    pub const ADD: char = '\u{e710}';
    pub const BACKSPACE: char = '\u{e750}';
    /// In the order of `Board::ALL`.
    pub const BOARDS: [char; 4] = ['\u{f0e3}', '\u{e76e}', '\u{ed59}', '\u{f6ba}'];
    pub const CLOCK: char = '\u{e823}';
    /// In the order of the groups of emoji.
    pub const GROUPS: [char; 8] = ['\u{e76e}', '\u{e716}', '\u{e706}', '\u{ed56}', '\u{ed57}', '\u{ed55}', '\u{ea80}', '\u{eb51}'];
}

pub struct Theme {
    pub p: Palette,
    pub s: &'static Strings,
    pub german: bool,
    pub motion: Motion,
    pub backdrop: Backdrop,
}

impl Theme {
    /// `system`: Windows speaks German.
    pub fn new(look: Look, set: &klippy_core::Settings, system: bool) -> Theme {
        use klippy_core::settings as c;
        let german = set.language.german(system);
        let dark = match set.theme {
            c::Theme::System => look.dark,
            c::Theme::Light => false,
            c::Theme::Dark => true,
        };
        // Enough tint for text to stay readable over a white page, or over a black one in light mode.
        let strength = if dark { 0.79 } else { 0.76 };
        Theme {
            p: Palette::new(dark, readable(rgb(look.accent)), strength),
            s: if german { &DE } else { &EN },
            german,
            motion: Motion { style: if set.motion == c::Motion::Calm { Style::Calm } else { Style::Springy }, reduced: set.motion == c::Motion::Off || !look.animations },
            backdrop: if set.glass == c::Glass::Solid || !look.transparency { Backdrop::Solid } else { Backdrop::Live },
        }
    }
    /// The outline of the selection and of the keyboard focus.
    pub fn ring(&self) -> Color {
        self.p.accent
    }
}

/// What a click or a key does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Act {
    Row(ItemId),
    Pin(ItemId),
    Delete(ItemId),
    /// Open the preview of this one, or close it.
    Preview(ItemId),
    Field,
    ClearSearch,
    Filter(Filter),
    ShowAll,
    Board(Board),
    /// The n-th section of a grid.
    Tab(u8),
    /// The n-th cell of a grid.
    Glyph(u32),
    /// Choose the usual tone of skin.
    Skin,
    Tone(u8),
    /// Take the last of those away that wait to be inserted.
    Unpick,
    InsertAll,
    Settings,
    Back,
    Resume,
    Paste,
    Copy,
    OpenLink,
    /// The n-th file of the list.
    Reveal(u32),
    /// The n-th way to write a colour.
    Value(u8),
    Position(u8),
    Language(u8),
    Theme(u8),
    Glass(u8),
    Motion(u8),
    Items(u32),
    Days(u32),
    Largest(u32),
    WinV,
    Pause,
    Autostart,
    ProgramField,
    Exclude,
    /// Exclude the n-th program things were copied from lately.
    Suggested(u8),
    Include(u32),
    Clear,
    ClearYes,
    ClearNo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Button,
    Tab,
    Row,
    Field,
    Switch,
    Choice,
}

/// A place that can be clicked.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub r: Rect,
    pub radius: f32,
    pub act: Act,
    pub role: Role,
    pub name: Cow<'static, str>,
    /// Chosen or switched on, where that means something.
    pub on: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Search,
    Query,
    FilterWell,
    FilterThumb,
    FilterNames(Board),
    Foot,
    BoardThumb,
    BoardNames,
    /// What the keys do, or what the chosen one is called.
    Hint,
    Line(u32),
    Strip,
    Picked,
    Tones,
    ToneFaces,
    Head(u8),
    Row(ItemId),
    Tile(ItemId),
    Select,
    Glow(Act),
    Empty,
    Card(u8),
    Front(u8),
    Thumb(u8),
    Actions,
    Swatch,
    Picture(u8),
    Block(u32),
    File(u32),
    FileIcon(u32),
    Ring,
}

#[derive(Clone)]
pub enum Op {
    Fill(Rect, f32, Color),
    Stroke(Rect, f32, f32, Color),
    Text { s: Cow<'static, str>, r: Rect, t: TextStyle, marks: Vec<Range<usize>>, mark: Color },
    Icon(char, Rect, f32, Color),
    /// Covers the place, or fits into it.
    Image { b: Rc<Bitmap>, r: Rect, radius: f32, cover: bool },
    /// As they are, with their middles here.
    Sprites(Rect, Vec<(Tile, f32, f32)>),
    Para(Rc<Paragraph>, f32, f32, Color),
}

impl PartialEq for Op {
    fn eq(&self, o: &Op) -> bool {
        match (self, o) {
            (Op::Fill(a, b, c), Op::Fill(x, y, z)) => (a, b, c) == (x, y, z),
            (Op::Stroke(a, b, c, d), Op::Stroke(w, x, y, z)) => (a, b, c, d) == (w, x, y, z),
            (Op::Text { s, r, t, marks, mark }, Op::Text { s: s2, r: r2, t: t2, marks: m2, mark: k2 }) => s == s2 && r == r2 && t == t2 && marks == m2 && mark == k2,
            (Op::Icon(a, b, c, d), Op::Icon(w, x, y, z)) => (a, b, c, d) == (w, x, y, z),
            (Op::Image { b, r, radius, cover }, Op::Image { b: b2, r: r2, radius: q2, cover: c2 }) => Rc::ptr_eq(b, b2) && r == r2 && radius == q2 && cover == c2,
            (Op::Sprites(r, a), Op::Sprites(s, b)) => r == s && a == b,
            (Op::Para(a, b, c, d), Op::Para(w, x, y, z)) => Rc::ptr_eq(a, w) && (b, c, d) == (x, y, z),
            _ => false,
        }
    }
}

impl Op {
    pub fn draw(&self, p: &Painter) {
        match self {
            Op::Fill(r, q, c) => p.fill(*r, *q, *c),
            Op::Stroke(r, q, w, c) => p.stroke(*r, *q, *w, *c),
            Op::Text { s, r, t, marks, mark } => p.marked(s, *r, *t, marks, *mark),
            Op::Icon(g, r, size, c) => p.icon(*g, *r, *size, *c),
            Op::Image { b, r, radius, cover: true } => p.image(b, *r, *radius, 1.0),
            Op::Image { b, r, .. } => p.image_fit(b, *r, 1.0),
            Op::Sprites(r, all) => p.sprites(*r, all.iter().map(|(t, x, y)| (t.bgra(), t.px, *x, *y))),
            Op::Para(b, x, y, c) => p.paragraph(b, *x, *y, *c),
        }
    }
}

/// How a part gets to a new place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Slide {
    /// Only together with everything else, e.g. when a row was removed.
    #[default]
    Rest,
    /// Always, as fast as the selection.
    Follow,
}

/// Something painted, with a place of its own.
#[derive(Clone)]
pub struct Part {
    pub key: Key,
    pub at: (f32, f32),
    pub size: (f32, f32),
    /// What is higher lies on top.
    pub level: u8,
    pub slide: Slide,
    /// Hangs on to the lower edge of the glass and moves with it.
    pub low: bool,
    /// Fades in and out by itself.
    pub fade: bool,
    pub ops: Vec<Op>,
    pub spots: Vec<Spot>,
}

/// Where parts live. `List`, `Doc` and `Form` are scrolled inside `Main`, `Side` and `Page`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Zone {
    Main,
    List,
    Page,
    Form,
    Side,
    Doc,
    /// On top of everything, in the coordinates of `Main`.
    Over,
}

/// A scrolled part of a zone.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Port {
    /// In the zone around it.
    pub r: Rect,
    pub total: f32,
    /// Height of the edges where the content fades out.
    pub soft: f32,
}

#[derive(Default)]
pub struct Scene {
    pub main: Vec<Part>,
    pub list: Vec<Part>,
    pub page: Vec<Part>,
    pub form: Vec<Part>,
    pub side: Vec<Part>,
    pub doc: Vec<Part>,
    pub over: Vec<Part>,
    pub list_port: Port,
    pub form_port: Port,
    pub doc_port: Port,
    /// The blinking line.
    pub caret: Option<(Zone, Rect)>,
}

impl Scene {
    pub fn parts(&self, z: Zone) -> &Vec<Part> {
        match z {
            Zone::Main => &self.main,
            Zone::List => &self.list,
            Zone::Page => &self.page,
            Zone::Form => &self.form,
            Zone::Side => &self.side,
            Zone::Doc => &self.doc,
            Zone::Over => &self.over,
        }
    }
    pub fn parts_mut(&mut self, z: Zone) -> &mut Vec<Part> {
        match z {
            Zone::Main => &mut self.main,
            Zone::List => &mut self.list,
            Zone::Page => &mut self.page,
            Zone::Form => &mut self.form,
            Zone::Side => &mut self.side,
            Zone::Doc => &mut self.doc,
            Zone::Over => &mut self.over,
        }
    }
    pub fn port(&self, z: Zone) -> Port {
        match z {
            Zone::List => self.list_port,
            Zone::Form => self.form_port,
            _ => self.doc_port,
        }
    }
    /// The topmost place at a point of a zone, and its area there.
    pub fn spot(&self, z: Zone, x: f32, y: f32) -> Option<(&Spot, Rect)> {
        let hit = |p: &'_ Part| p.spots.iter().rev().map(|s| s.r.offset(p.at.0, p.at.1)).position(|r| r.contains(x, y)).map(|i| p.spots.len() - 1 - i);
        self.parts(z).iter().rev().find_map(|p| hit(p).map(|i| (&p.spots[i], p.spots[i].r.offset(p.at.0, p.at.1))))
    }
    /// All places of a zone in reading order.
    pub fn spots(&self, z: Zone) -> impl Iterator<Item = (&Spot, Rect)> {
        self.parts(z).iter().flat_map(|p| p.spots.iter().map(|s| (s, s.r.offset(p.at.0, p.at.1))))
    }
}

/// Collects what a part consists of.
pub struct Pen<'a> {
    pub t: &'a Theme,
    pub fonts: &'a Shared,
    pub ops: Vec<Op>,
    pub spots: Vec<Spot>,
}

pub fn style(size: f32, weight: u16, color: Color) -> TextStyle {
    TextStyle { face: Face::Text, size, weight, align: Align::Left, color, wrap: false }
}
pub fn centered(size: f32, weight: u16, color: Color) -> TextStyle {
    TextStyle { align: Align::Center, ..style(size, weight, color) }
}

impl<'a> Pen<'a> {
    fn sprites(&mut self, r: Rect, all: Vec<(Tile, f32, f32)>) {
        if !all.is_empty() {
            self.ops.push(Op::Sprites(r, all));
        }
    }
    pub fn new(t: &'a Theme, fonts: &'a Shared) -> Self {
        Pen { t, fonts, ops: vec![], spots: vec![] }
    }
    pub fn part(self, key: Key, at: (f32, f32), size: (f32, f32)) -> Part {
        Part { key, at, size, level: 1, slide: Slide::Rest, low: false, fade: false, ops: self.ops, spots: self.spots }
    }
    pub fn fill(&mut self, r: Rect, radius: f32, c: Color) {
        self.ops.push(Op::Fill(r, radius, c));
    }
    pub fn stroke(&mut self, r: Rect, radius: f32, w: f32, c: Color) {
        self.ops.push(Op::Stroke(r, radius, w, c));
    }
    pub fn text(&mut self, s: impl Into<Cow<'static, str>>, r: Rect, t: TextStyle) {
        self.ops.push(Op::Text { s: s.into(), r, t, marks: vec![], mark: t.color });
    }
    pub fn icon(&mut self, g: char, r: Rect, size: f32, c: Color) {
        self.ops.push(Op::Icon(g, r, size, c));
    }
    pub fn width(&self, s: &str, size: f32, weight: u16) -> f32 {
        self.fonts.measure(s, size, weight, Face::Text).0.ceil()
    }
    pub fn spot(&mut self, r: Rect, radius: f32, act: Act, role: Role, name: impl Into<Cow<'static, str>>) -> &mut Spot {
        self.spots.push(Spot { r, radius, act, role, name: name.into(), on: None });
        self.spots.last_mut().unwrap()
    }
    pub fn icon_button(&mut self, g: char, r: Rect, size: f32, act: Act, name: &'static str) {
        self.icon(g, r, size, self.t.p.dim);
        self.spot(r, R_BUTTON, act, Role::Button, name);
    }
    /// A key as it is on the keyboard. Returns where it ends.
    pub fn key_cap(&mut self, s: &'static str, x: f32, cy: f32) -> f32 {
        let p = self.t.p;
        let w = (self.width(s, 11.0, 600) + 12.0).max(20.0);
        let r = rect(x, cy - 10.0, w, 20.0);
        self.fill(r, 6.0, p.track);
        self.text(s, r, centered(11.0, 600, p.dim));
        r.right()
    }
    /// A button with words. The main one of a view is filled with the accent.
    pub fn button(&mut self, s: &'static str, r: Rect, act: Act, main: bool) {
        let p = self.t.p;
        let (back, front) = if main { (p.accent, p.on_accent) } else { (p.track, p.text) };
        self.fill(r, R_TILE, back);
        self.text(s, r, centered(13.0, 600, front));
        self.spot(r, R_TILE, act, Role::Button, s);
    }
}

/// How dark the shadow of the glass is.
pub fn shadow(t: &Theme) -> f32 {
    if t.p.dark { 0.95 } else { 0.42 }
}
pub fn bar_color(t: &Theme) -> Color {
    t.p.text.alpha(if t.p.dark { 0.26 } else { 0.30 })
}
/// The light under the pointer.
pub fn glow(t: &Theme, act: Act, r: Rect, radius: f32) -> Part {
    let mut pen = Part { key: Key::Glow(act), at: (r.x, r.y), size: (r.w, r.h), level: 0, slide: Slide::Rest, low: false, fade: true, ops: vec![], spots: vec![] };
    pen.ops.push(Op::Fill(rect(0.0, 0.0, r.w, r.h), radius, t.p.glow));
    pen
}
/// The outline that shows what the keyboard is about to act on.
pub fn outline(t: &Theme, key: Key, r: Rect, radius: f32) -> Part {
    let ops = vec![Op::Stroke(rect(0.0, 0.0, r.w, r.h), radius, 2.0, t.ring())];
    Part { key, at: (r.x, r.y), size: (r.w, r.h), level: 3, slide: Slide::Follow, low: false, fade: true, ops, spots: vec![] }
}

/// A line of editable text and what is around it.
pub struct Field<'a> {
    pub edit: &'a crate::edit::Edit,
    pub hint: &'static str,
    pub size: f32,
    /// How far the text is pushed to the left because it is too long.
    pub shift: f32,
    pub focused: bool,
}

impl Field<'_> {
    /// Text with what is being composed put in, and the byte offset of the caret.
    fn shown(&self) -> (String, usize) {
        let (mut s, at) = (self.edit.text().to_string(), self.edit.caret());
        s.insert_str(at, &self.edit.composing);
        (s, at + self.edit.composing.len())
    }
    /// The shift that keeps the caret in a field of width `w`.
    pub fn follow(&self, fonts: &Shared, w: f32) -> f32 {
        let (s, at) = self.shown();
        let x = |to: usize| fonts.measure(&s[..to], self.size, 400, Face::Text).0;
        let (caret, end) = (x(at), x(s.len()));
        // A little of what comes before and after can be seen, too.
        let around = 24.0;
        let shift = self.shift.min(caret - around).max(caret - w + around);
        shift.min((end - w + 2.0).max(0.0)).max(0.0).round()
    }
    /// Paint into `r` and say where the caret is.
    pub fn paint(&self, pen: &mut Pen, r: Rect) -> Rect {
        let p = pen.t.p;
        let (s, at) = self.shown();
        let x = |to: usize| (r.x + pen.fonts.measure(&s[..to], self.size, 400, Face::Text).0 - self.shift).round();
        let line = rect(0.0, r.cy() - 10.0, 0.0, 20.0);
        let caret = rect(x(at) + 1.0, line.y + 1.0, 1.0, 18.0);
        let sel = self.edit.selection();
        if s.is_empty() {
            pen.text(self.hint, rect(r.x + 3.0, r.y, r.w - 3.0, r.h), style(self.size, 400, p.faint));
            return caret;
        }
        if !sel.is_empty() && self.focused && self.edit.composing.is_empty() {
            let (a, b) = (x(sel.start).max(r.x), x(sel.end).min(r.right()));
            pen.fill(rect(a, line.y, b - a, line.h), 4.0, p.accent.alpha(0.38));
        }
        if !self.edit.composing.is_empty() {
            let a = x(at - self.edit.composing.len());
            pen.fill(rect(a, line.bottom() - 1.0, x(at) - a, 1.0), 0.0, p.dim);
        }
        // Wide enough for the text to never end with dots: what is too long is cut by the edge of the part.
        pen.text(s, rect(r.x - self.shift, r.y, 20_000.0, r.h), style(self.size, 400, p.text));
        caret
    }
    /// The byte offset nearest to `x`, which counts from the left edge of the field.
    pub fn hit(&self, fonts: &Shared, x: f32) -> usize {
        fonts.gap_at(self.edit.text(), self.size, 400, x + self.shift)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use klippy_core::{settings, Settings};

    /// What is behind text, for any window behind the glass.
    fn behind(c: Color, on: Color) -> Color {
        on.mix(c.alpha(1.0), c.a)
    }

    #[test]
    fn text_is_readable_over_anything() {
        for (theme, name) in [(settings::Theme::Dark, "dark"), (settings::Theme::Light, "light")] {
            for accent in [0x0078d4, 0x8b7cf8, 0xffb900, 0x107c10, 0xe81123, 0x4a5459, 0x000000, 0xffffff] {
                let look = Look { dark: true, transparency: true, animations: true, accent };
                let t = Theme::new(look, &Settings { theme, ..Default::default() }, true);
                let p = t.p;
                for back in [0x000000, 0xffffff, 0x808080, 0x2060d0, 0xf08040] {
                    for tint in [p.tint.0, p.tint.1] {
                        let glass = behind(tint, rgb(back));
                        for (well, on) in [("glass", glass), ("card", behind(p.card, glass)), ("well", behind(p.well, glass))] {
                            for (kind, c) in [("text", p.text), ("dim", p.dim), ("faint", p.faint), ("link", p.link)] {
                                let k = behind(c, on).contrast(on);
                                assert!(k >= 4.5, "{name} {kind} on {well} over {back:06x}: {k:.2}");
                            }
                        }
                        let k = p.accent.contrast(glass);
                        assert!(k >= 3.0, "{name} accent {accent:06x} over {back:06x}: {k:.2}");
                    }
                }
                assert!(p.on_accent.contrast(p.accent) >= 4.5, "{name} {accent:06x}");
            }
        }
    }
}
