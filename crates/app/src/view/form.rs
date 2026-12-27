//! The settings.
use super::*;
use crate::state::State;
use klippy_core::settings as c;

pub const TOP: f32 = 60.0;
const LINE: f32 = 46.0;
const SWITCH: f32 = 54.0;
/// All pickers are as wide as each other, so that they form a column.
const PICKER: f32 = 236.0;
const IN: f32 = 14.0;
const GAP: f32 = 4.0;

pub fn area(h: f32) -> Rect {
    rect(PAD, TOP, INNER, h - TOP - 8.0)
}
fn program_field() -> Rect {
    rect(IN, 0.0, INNER - 2.0 * IN, 34.0)
}
/// Where the text of the field for programs is, inside the field.
pub fn program_text(add: f32) -> Rect {
    let f = program_field();
    rect(12.0, 0.0, f.w - 12.0 - add - 10.0, f.h)
}
pub fn field(s: &State) -> Field<'_> {
    Field { edit: &s.program, hint: s.theme.s.program, size: 13.0, shift: s.program_shift, focused: s.focus == Some(Act::ProgramField) }
}
fn add_width(pen: &Pen) -> f32 {
    pen.width(pen.t.s.add, 12.0, 600) + 20.0
}
pub fn program_text_width(s: &State) -> f32 {
    program_text(add_width(&s.pen())).w
}

pub fn build(s: &State, scene: &mut Scene) {
    let (t, p) = (&s.theme, s.theme.p);
    let mut top = s.pen();
    top.icon_button(icon::BACK, rect(0.0, 0.0, 36.0, 36.0), 14.0, Act::Back, t.s.back);
    top.text(t.s.settings, rect(44.0, 0.0, 240.0, 36.0), style(15.0, 600, p.text));
    let version = concat!("Klippy ", env!("CARGO_PKG_VERSION"));
    top.text(version, rect(INNER - 130.0, 0.0, 124.0, 36.0), TextStyle { align: Align::Right, ..style(12.0, 400, p.faint) });
    scene.page.push(top.part(Key::Search, (PAD, PAD), (INNER, 36.0)));

    let mut b = Builder { s, y: 0.0, cards: 0, thumbs: 0, out: &mut scene.form, caret: None };
    let names = |of: &[&'static str], act: fn(u8) -> Act| of.iter().enumerate().map(|(i, n)| (Cow::Borrowed(*n), act(i as u8))).collect::<Vec<_>>();
    b.card(
        t.s.look,
        vec![
            Line::Pick(t.s.language, names(&t.s.languages, Act::Language), Some(s.set.language as usize)),
            Line::Pick(t.s.theme, names(&t.s.themes, Act::Theme), Some(s.set.theme as usize)),
            Line::Pick(t.s.glass, names(&t.s.glasses, Act::Glass), Some((s.set.glass == c::Glass::Solid) as usize)),
            Line::Pick(t.s.motion, names(&t.s.motions, Act::Motion), Some(s.set.motion as usize)),
            Line::Position,
        ],
    );
    let numbers = |of: [u32; 4], now: u32, act: fn(u32) -> Act| {
        // What was written into the file by hand has a place here too.
        let mut of = of.to_vec();
        if !of.contains(&now) {
            of.push(now);
            of.sort();
        }
        let chosen = of.iter().position(|n| *n == now);
        (of.into_iter().map(|n| (Cow::Owned(t.s.number(n as usize)), act(n))).collect::<Vec<_>>(), chosen)
    };
    let (items, items_on) = numbers([100, 500, 1000, 5000], s.set.limits.items as u32, Act::Items);
    let (days, days_on) = numbers([7, 30, 90, 365], s.set.limits.days, Act::Days);
    let (largest, largest_on) = numbers([8, 32, 64, 128], s.set.max_mb, Act::Largest);
    b.card(
        t.s.history,
        [
            Some(Line::Pick(t.s.items, items, items_on)),
            Some(Line::Pick(t.s.days, days, days_on)),
            Some(s.surplus()).filter(|n| *n > 0).map(Line::Surplus),
            Some(Line::Pick(t.s.largest, largest, largest_on)),
            Some(if s.ask_clear { Line::Ask } else { Line::Clear }),
        ]
        .into_iter()
        .flatten()
        .collect(),
    );
    b.card(
        t.s.system,
        vec![
            Line::Switch(t.s.win_v, if s.shortcut { t.s.win_v_hint } else if s.set.win_v { t.s.no_shortcut } else { t.s.win_v_taken }, Act::WinV, s.set.win_v),
            Line::Switch(t.s.autostart, t.s.autostart_hint, Act::Autostart, s.autostart),
            Line::Switch(t.s.pause, t.s.pause_hint, Act::Pause, s.set.paused),
        ],
    );
    b.card(t.s.excluded, vec![Line::Programs]);
    scene.caret = b.caret.map(|r| (Zone::Form, r));
    scene.form_port = Port { r: area(s.h), total: b.y + 4.0, soft: 14.0 };
}

enum Line {
    Pick(&'static str, Vec<(Cow<'static, str>, Act)>, Option<usize>),
    Switch(&'static str, &'static str, Act, bool),
    Position,
    /// So many entries are over the limits now.
    Surplus(usize),
    Clear,
    Ask,
    Programs,
}

struct Builder<'a> {
    s: &'a State,
    y: f32,
    cards: u8,
    thumbs: u8,
    out: &'a mut Vec<Part>,
    caret: Option<Rect>,
}

impl Builder<'_> {
    fn line_height(&self, l: &Line) -> f32 {
        match l {
            Line::Pick(..) => LINE,
            Line::Switch(..) => SWITCH,
            Line::Position => 100.0,
            Line::Surplus(_) => 34.0,
            Line::Clear => LINE,
            Line::Ask => 98.0,
            Line::Programs => {
                let more = if self.s.suggested().is_empty() { 0.0 } else { 38.0 };
                38.0 + self.s.set.excluded.len() as f32 * 34.0 + 34.0 + more + IN
            }
        }
    }
    fn thumb(&mut self, r: Rect, radius: f32, c: Color) {
        let mut pen = self.s.pen();
        pen.fill(rect(0.0, 0.0, r.w, r.h), radius, c);
        let mut part = pen.part(Key::Thumb(self.thumbs), (r.x, r.y), (r.w, r.h));
        part.slide = Slide::Follow;
        self.out.push(part);
        self.thumbs += 1;
    }
    /// A heading and a card with lines below it. The ground, what slides on it and the words are parts of their own.
    fn card(&mut self, name: &'static str, lines: Vec<Line>) {
        let (s, t, p) = (self.s, &self.s.theme, self.s.theme.p);
        let head = HEAD - 2.0;
        let h: f32 = lines.iter().map(|l| self.line_height(l)).sum::<f32>() + 2.0 * GAP;
        let (mut back, mut front) = (s.pen(), s.pen());
        front.text(name, rect(6.0, 3.0, INNER - 12.0, head - 5.0), style(11.5, 600, p.faint));
        back.fill(rect(0.0, 0.0, INNER, h), R_CARD, p.card);
        let mut y = GAP;
        for (i, line) in lines.into_iter().enumerate() {
            let lh = self.line_height(&line);
            if i > 0 && !matches!(line, Line::Surplus(_)) {
                back.fill(rect(IN, y, INNER - 2.0 * IN, 1.0), 0.0, p.line);
            }
            let r = rect(0.0, y, INNER, lh);
            let on_page = |r: Rect| r.offset(0.0, self.y + head);
            match line {
                Line::Pick(label, options, chosen) => {
                    front.text(label, rect(IN, r.y + head, 116.0, lh), style(13.0, 400, p.text));
                    let well = rect(INNER - 10.0 - PICKER, r.y + 7.0, PICKER, lh - 14.0);
                    back.fill(well, 10.0, p.well);
                    let cells = well.inset(2.0, 2.0).columns(options.len(), 0.0);
                    if let Some(c) = chosen {
                        self.thumb(on_page(cells[c]), 8.0, p.raised);
                    }
                    for (i, ((name, act), cell)) in options.into_iter().zip(cells).enumerate() {
                        let on = chosen == Some(i);
                        let cell = cell.offset(0.0, head);
                        front.spot(cell, 8.0, act, Role::Choice, format!("{label}: {name}")).on = Some(on);
                        front.text(name, cell, centered(12.0, if on { 600 } else { 400 }, if on { p.text } else { p.dim }));
                    }
                }
                Line::Switch(title, hint, act, on) => {
                    front.text(title, rect(IN, r.y + head + 8.0, 280.0, 19.0), style(13.0, 400, p.text));
                    let trouble = act == Act::WinV && !s.shortcut;
                    front.text(hint, rect(IN, r.y + head + 27.0, 280.0, 17.0), style(11.5, 400, if trouble { p.warn } else { p.faint }));
                    let track = rect(INNER - IN - 40.0, r.y + (lh - 22.0) / 2.0, 40.0, 22.0);
                    back.fill(track, 11.0, if on { p.accent } else { p.track });
                    if !on {
                        back.stroke(track, 11.0, 1.0, p.faint.alpha(p.faint.a * 0.7));
                    }
                    let knob = rect(track.x + if on { 21.0 } else { 3.0 }, track.y + 3.0, 16.0, 16.0);
                    self.thumb(on_page(knob), 8.0, if on { p.on_accent } else { p.dim });
                    front.spot(rect(4.0, r.y + head + 2.0, INNER - 8.0, lh - 4.0), 10.0, act, Role::Switch, title).on = Some(on);
                }
                Line::Position => {
                    front.text(t.s.position, rect(IN, r.y + head + 4.0, INNER - 2.0 * IN, 24.0), style(13.0, 400, p.text));
                    // Two rows of three, as they lie on the screen.
                    let well = rect(IN, r.y + 30.0, INNER - 2.0 * IN, 62.0);
                    back.fill(well, 10.0, p.well);
                    let inner = well.inset(2.0, 2.0);
                    for (i, name) in t.s.positions.into_iter().enumerate() {
                        let row = rect(inner.x, inner.y + (i / 3) as f32 * inner.h / 2.0, inner.w, inner.h / 2.0);
                        let cell = row.columns(3, 0.0)[i % 3];
                        let on = i == s.set.position as usize;
                        if on {
                            self.thumb(cell.offset(0.0, self.y + head), 8.0, p.raised);
                        }
                        let cell = cell.offset(0.0, head);
                        front.spot(cell, 8.0, Act::Position(i as u8), Role::Choice, format!("{}: {name}", t.s.position)).on = Some(on);
                        front.text(name, cell, centered(12.0, if on { 600 } else { 400 }, if on { p.text } else { p.dim }));
                    }
                }
                Line::Surplus(n) => {
                    let words = format!("{} {} {}", t.s.too_many.0, t.s.number(n), t.s.too_many.1);
                    front.icon(icon::WARNING, rect(IN - 2.0, r.y + head - 4.0, 18.0, 30.0), 13.0, p.warn);
                    front.text(words, rect(IN + 22.0, r.y + head - 4.0, INNER - 2.0 * IN - 22.0, 30.0), style(12.0, 400, p.dim));
                }
                Line::Clear => {
                    let w = front.width(t.s.clear, 13.0, 400);
                    front.text(t.s.clear, rect(IN, r.y + head, 280.0, lh), style(13.0, 400, p.bad));
                    front.spot(rect(4.0, r.y + head + 5.0, w + 2.0 * (IN - 4.0), lh - 10.0), R_BUTTON, Act::Clear, Role::Button, t.s.clear);
                }
                Line::Ask => {
                    let y = r.y + head;
                    front.text(t.s.clear_ask, rect(IN, y + 9.0, INNER - 2.0 * IN, 19.0), style(13.0, 600, p.text));
                    front.text(t.s.clear_hint, rect(IN, y + 28.0, INNER - 2.0 * IN, 17.0), style(11.5, 400, p.faint));
                    let half = (INNER - 2.0 * IN - 8.0) / 2.0;
                    front.button(t.s.cancel, rect(IN, y + 54.0, half, 34.0), Act::ClearNo, false);
                    let yes = rect(IN + half + 8.0, y + 54.0, half, 34.0);
                    front.fill(yes, R_TILE, p.bad);
                    front.text(t.s.clear_yes, yes, centered(13.0, 600, if p.dark { rgb(0x16161a) } else { Color::WHITE }));
                    front.spot(yes, R_TILE, Act::ClearYes, Role::Button, t.s.clear_yes);
                }
                Line::Programs => self.programs(&mut back, &mut front, y, head),
            }
            y += lh;
        }
        let mut back = back.part(Key::Card(self.cards), (0.0, self.y + head), (INNER, h));
        back.level = 0;
        // Below the thumbs that are there already.
        self.out.push(back);
        let mut front = front.part(Key::Front(self.cards), (0.0, self.y), (INNER, h + head));
        front.level = 2;
        self.out.push(front);
        self.cards += 1;
        self.y += head + h + 10.0;
    }

    fn programs(&mut self, back: &mut Pen, front: &mut Pen, mut y: f32, head: f32) {
        let (s, t, p) = (self.s, &self.s.theme, self.s.theme.p);
        front.text(t.s.excluded_hint, rect(IN, y + head + 6.0, INNER - 2.0 * IN, 24.0), style(12.0, 400, p.dim));
        y += 38.0;
        for (i, name) in s.set.excluded.iter().enumerate() {
            front.text(name.clone(), rect(IN, y + head, INNER - 80.0, 30.0), style(13.0, 400, p.text));
            front.icon_button(icon::CLEAR, rect(INNER - IN - 28.0, y + head + 1.0, 28.0, 28.0), 10.0, Act::Include(i as u32), t.s.remove);
            y += 34.0;
        }
        let r = program_field().offset(0.0, y);
        let on = s.focus == Some(Act::ProgramField);
        back.fill(r, R_TILE, if on { p.track } else { p.well });
        let add = add_width(front);
        front.spot(r.offset(0.0, head), R_TILE, Act::ProgramField, Role::Field, t.s.program);
        let button = rect(r.right() - add - 4.0, r.y + 4.0 + head, add, r.h - 8.0);
        let ready = !s.program.text().trim().is_empty();
        front.text(t.s.add, button, centered(12.0, 600, if ready { p.link } else { p.faint }));
        front.spot(button, R_BUTTON - 1.0, Act::Exclude, Role::Button, t.s.add);

        let inner = program_text(add);
        let mut pen = s.pen();
        let caret = field(s).paint(&mut pen, rect(0.0, 0.0, inner.w, inner.h));
        let at = (r.x + inner.x, self.y + head + r.y);
        let mut part = pen.part(Key::Query, at, (inner.w, inner.h));
        part.level = 2;
        self.out.push(part);
        if on && s.program.selection().is_empty() {
            self.caret = Some(caret.offset(at.0, at.1));
        }
        y += 34.0 + 8.0;
        // Where things were copied from lately: nobody knows these names by heart.
        let mut x = IN;
        for (i, name) in s.suggested().iter().enumerate() {
            let w = front.width(name, 12.0, 400) + 34.0;
            if x + w > INNER - IN {
                break;
            }
            let r = rect(x, y + head, w, 28.0);
            front.stroke(r, 14.0, 1.0, p.line.alpha(p.line.a * 1.6));
            front.icon(icon::ADD, rect(r.x + 8.0, r.y, 12.0, r.h), 9.0, p.dim);
            front.text(name.to_string(), rect(r.x + 24.0, r.y, w - 30.0, r.h), style(12.0, 400, p.dim));
            front.spot(r, 14.0, Act::Suggested(i as u8), Role::Button, format!("{name}: {}", t.s.add));
            x += w + 6.0;
        }
    }
}
