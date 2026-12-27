//! Emoji, emoticons and symbols: the tabs, the grid, the row of picked ones and the choice of a skin tone.
use super::*;
use crate::glyphs::{Sheet, KAOMOJI, SIZE};
use crate::grid::{Cell, Section};
use crate::state::{Page, State};
use klippy_core::glyphs::{Set, TONES};

/// What the row of picked ones takes from the grid.
pub const STRIP: f32 = 46.0;
const STRIP_H: f32 = 40.0;
/// Shows the usual tone.
const HAND: &str = "✋";
/// A face in the choice of tones, and the air around all of them.
const FACE: f32 = 42.0;
const EDGE: f32 = 5.0;
/// How far the shadow of the choice reaches.
const SHADOW: f32 = 16.0;

/// Emoji with where their middles go.
type Faces = Vec<(Tile, f32, f32)>;

enum Label {
    Icon(char),
    Words(&'static str),
}

pub fn build(s: &State, sheet: &Sheet, scene: &mut Scene) {
    let mut missing = vec![];
    // What was asked for just now comes before what has been missing for a while.
    if let Some(t) = s.tones.as_ref().filter(|_| s.page == Page::Main) {
        tones(s, sheet, t, &mut scene.over, &mut missing);
    }
    tabs(s, sheet, &mut scene.main);
    grid(s, sheet, &mut scene.list, &mut missing);
    if !s.picked.is_empty() {
        strip(s, &mut scene.main);
    }
    if let (Set::Emoji, Some((hand, _))) = (sheet.table.set, sheet.table.find(HAND)) {
        if s.glyphs.tile(hand, s.set.skin).is_none() {
            missing.push((hand, s.set.skin));
        }
        s.order_tiles(missing);
    }
}

fn group(sheet: &Sheet, section: Section) -> Option<&klippy_core::glyphs::Group> {
    if let Section::Group(n) = section { sheet.table.groups.get(n as usize) } else { None }
}
fn section_name(s: &State, sheet: &Sheet, section: Section) -> &'static str {
    match (section, group(sheet, section)) {
        (_, Some(g)) => if s.theme.german { g.de } else { g.en },
        (Section::Found, _) => s.theme.s.found,
        _ => s.theme.s.lately,
    }
}

/// The sections as tabs. The thumb is the one of the filter, so it glides from one to the other.
fn tabs(s: &State, sheet: &Sheet, out: &mut Vec<Part>) {
    let p = s.theme.p;
    let Some(panel) = s.panel() else { return };
    let mut names = s.pen();
    let label = |section: Section| match (section, group(sheet, section)) {
        (Section::Group(n), Some(g)) if g.tab_en.is_empty() => Label::Icon(icon::GROUPS[n as usize % icon::GROUPS.len()]),
        (_, Some(g)) => Label::Words(if s.theme.german { g.tab_de } else { g.tab_en }),
        _ => Label::Icon(icon::CLOCK),
    };
    let labels: Vec<Label> = panel.tabs.iter().map(|t| label(*t)).collect();
    // Words get as much room as they need, and what is left is shared out.
    let widths: Vec<f32> = labels.iter().map(|l| if let Label::Words(w) = l { names.width(w, 12.5, 600).max(16.0) } else { 16.0 }).collect();
    let inner = main::FILTER.w - 6.0;
    let more = (inner - widths.iter().sum::<f32>()) / widths.len().max(1) as f32;
    let mut x = 3.0;
    let cells: Vec<Rect> = widths
        .iter()
        .map(|w| {
            let r = rect(x, 3.0, w + more, main::FILTER.h - 6.0);
            x += w + more;
            r
        })
        .collect();
    let on = (panel.tab < cells.len() && s.query.is_empty()).then_some(panel.tab);
    main::segments(s, on.map(|i| cells[i]), out);
    for (i, ((r, l), section)) in cells.iter().zip(&labels).zip(&panel.tabs).enumerate() {
        let on = on == Some(i);
        let c = if on { p.text } else { p.dim };
        match l {
            Label::Icon(g) => names.icon(*g, *r, 15.0, c),
            Label::Words(w) => names.text(*w, *r, centered(12.5, if on { 600 } else { 400 }, c)),
        }
        names.spot(*r, 9.0, Act::Tab(i as u8), Role::Tab, section_name(s, sheet, *section)).on = Some(on);
    }
    out.push(main::segment_names(s, names));
}

fn grid(s: &State, sheet: &Sheet, out: &mut Vec<Part>, missing: &mut Vec<(u32, u8)>) {
    let (t, p) = (&s.theme, s.theme.p);
    let Some(panel) = s.panel() else { return };
    let g = &panel.grid;
    let (from, to) = s.scroll.span(s.at);
    for h in g.heads.iter().filter(|h| h.y + HEAD > from && h.y < to) {
        let mut pen = s.pen();
        pen.text(section_name(s, sheet, h.section), rect(6.0, 5.0, INNER - 12.0, HEAD - 6.0), style(11.5, 600, p.faint));
        let key = match h.section {
            Section::Recent => 250,
            Section::Found => 251,
            Section::Group(n) => n,
        };
        out.push(pen.part(Key::Head(key), (0.0, h.y), (INNER, HEAD)));
    }
    for n in g.rows(from, to) {
        let row = &g.rows[n];
        let mut pen = s.pen();
        let mut faces = vec![];
        for (i, c) in row.cells.clone().map(|i| (i, &g.cells[i])) {
            let r = c.r.offset(0.0, -row.y);
            cell(s, sheet, c, r, &mut pen, &mut faces, missing);
            pen.spot(r, R_CARD, Act::Glyph(i as u32), Role::Row, sheet.table.glyphs[c.i as usize].name(t.german)).on = Some(i == panel.chosen);
        }
        pen.sprites(rect(0.0, 0.0, INNER, row.h), faces);
        out.push(pen.part(Key::Line(n as u32), (0.0, row.y), (INNER, row.h)));
    }
    if let Some(c) = g.cells.get(panel.chosen) {
        // Tiles have an edge of their own; an emoji has none and gets a little less.
        let r = if sheet.table.set == Set::Emoji { c.r.inset(1.0, 1.0) } else { c.r };
        out.push(outline(t, Key::Select, r, if sheet.table.set == Set::Emoji { R_CARD } else { R_TILE }));
    }
}

fn cell(s: &State, sheet: &Sheet, c: &Cell, r: Rect, pen: &mut Pen, faces: &mut Faces, missing: &mut Vec<(u32, u8)>) {
    let p = s.theme.p;
    let glyph = &sheet.table.glyphs[c.i as usize];
    match sheet.table.set {
        Set::Emoji => face(s, (c.i, c.tone), r, pen, faces, missing),
        Set::Kaomoji => {
            pen.fill(r, R_TILE, p.card);
            pen.text(sheet.table.text(c.i, 0), r, centered(KAOMOJI, 400, p.text));
        }
        Set::Symbols => {
            pen.fill(r, R_TILE, p.card);
            if glyph.label.is_empty() {
                pen.text(sheet.table.text(c.i, 0), r, centered(21.0, 400, p.text));
            } else {
                pen.text(glyph.label, r, centered(9.5, 600, p.dim));
            }
        }
    }
}
/// An emoji, or a place for it while it is being painted.
fn face(s: &State, which: (u32, u8), r: Rect, pen: &mut Pen, faces: &mut Faces, missing: &mut Vec<(u32, u8)>) {
    match s.glyphs.tile(which.0, which.1) {
        Some(b) => faces.push((b, r.cx(), r.cy())),
        None => {
            missing.push(which);
            // Only when it takes a while; what was painted earlier comes before anybody sees this.
            if s.glyphs.read {
                pen.fill(r.center(SIZE - 2.0, SIZE - 2.0), SIZE / 2.0, pen.t.p.card);
            }
        }
    }
}

/// What has been picked, with a way to take one away and to insert them all.
fn strip(s: &State, out: &mut Vec<Part>) {
    let (t, p) = (&s.theme, s.theme.p);
    let y = s.h - main::FOOT - STRIP_H - 2.0;
    let mut pen = s.pen();
    let r = rect(0.0, 0.0, INNER, STRIP_H);
    pen.fill(r, R_CARD, p.track);
    let bw = pen.width(t.s.paste, 13.0, 600) + 24.0;
    let insert = rect(INNER - bw - 5.0, 5.0, bw, STRIP_H - 10.0);
    pen.button(t.s.paste, insert, Act::InsertAll, true);
    let undo = rect(insert.x - 34.0, 5.0, 30.0, 30.0);
    pen.icon_button(icon::BACKSPACE, undo, 14.0, Act::Unpick, t.s.unpick);
    let mut part = pen.part(Key::Strip, (PAD, y), (INNER, STRIP_H));
    part.fade = true;
    out.push(part);

    let room = undo.x - 10.0 - 4.0;
    let mut pen = s.pen();
    let style = |set| centered(if set == Set::Kaomoji { 13.0 } else { 17.0 }, 400, p.text);
    let widths: Vec<f32> = s.picked.iter().map(|i| if i.tile.is_some() { 34.0 } else { pen.width(&i.text, style(i.set).size, 400) + 10.0 }).collect();
    // The last one is always to be seen.
    let mut x = (room - widths.iter().sum::<f32>()).min(0.0);
    let mut faces = vec![];
    for (i, w) in s.picked.iter().zip(widths) {
        if x + w > 0.0 {
            match i.tile.map(|(i, tone)| s.glyphs.tile(i, tone)) {
                Some(Some(b)) => faces.push((b, x + w / 2.0, STRIP_H / 2.0)),
                Some(None) => {}
                None => pen.text(i.text.clone(), rect(x, 0.0, w, STRIP_H), style(i.set)),
            }
        }
        x += w;
    }
    pen.sprites(rect(0.0, 0.0, room, STRIP_H), faces);
    let mut part = pen.part(Key::Picked, (PAD + 10.0, y), (room, STRIP_H));
    part.level = 2;
    part.fade = true;
    out.push(part);
}

/// The button for the usual tone, in main coordinates.
pub fn skin_button(h: f32) -> Rect {
    rect(PAD + INNER - 66.0, h - main::FOOT + 4.0, 32.0, 32.0)
}
/// A hand in the usual tone.
pub fn skin(s: &State, r: Rect, pen: &mut Pen) {
    let hand = s.glyphs.have(Set::Emoji).and_then(|sheet| sheet.table.find(HAND));
    if let Some(b) = hand.and_then(|(i, _)| s.glyphs.image(i, s.set.skin)) {
        pen.ops.push(Op::Image { b, r: r.center(23.0, 23.0), radius: 0.0, cover: false });
    }
    pen.spot(r, R_BUTTON, Act::Skin, Role::Button, format!("{}: {}", s.theme.s.skin, s.theme.s.skins[s.set.skin as usize % 6]));
}

/// Where the choice of tones goes: above what it belongs to, or below it at the top of the grid.
fn tones_area(s: &State, from: Rect) -> Rect {
    let (w, h) = (TONES as f32 * FACE + 2.0 * EDGE, FACE + 2.0 * EDGE);
    let above = from.y - h - 4.0;
    let y = if above >= main::LIST_TOP - 40.0 { above } else { from.bottom() + 4.0 };
    rect((from.cx() - w / 2.0).clamp(PAD - 4.0, W - PAD + 4.0 - w), y.min(s.h - PAD - h), w, h)
}

fn tones(s: &State, sheet: &Sheet, t: &crate::panel::Tones, out: &mut Vec<Part>, missing: &mut Vec<(u32, u8)>) {
    let p = s.theme.p;
    let Some(of) = t.of.or_else(|| sheet.table.find(HAND).map(|h| h.0)) else { return };
    let area = tones_area(s, t.from);
    let mut pen = s.pen();
    let r = rect(SHADOW, SHADOW, area.w, area.h);
    for i in (1..=7).rev() {
        let d = i as f32 * 2.0;
        pen.fill(r.inset(-d, -d).offset(0.0, 2.0), 16.0 + d, Color::BLACK.alpha(if p.dark { 0.055 } else { 0.022 }));
    }
    pen.fill(r, 16.0, p.solid);
    // The darkest tone has to stand out from it.
    pen.fill(r, 16.0, if p.dark { Color::WHITE.alpha(0.26) } else { p.raised });
    pen.stroke(r, 16.0, 1.0, p.line);
    let mut back = pen.part(Key::Tones, (area.x - SHADOW, area.y - SHADOW), (area.w + 2.0 * SHADOW, area.h + 2.0 * SHADOW));
    (back.level, back.fade) = (0, true);
    out.push(back);

    let mut pen = s.pen();
    let place = |i: u8| rect(EDGE + i as f32 * FACE, EDGE, FACE, FACE);
    let mut faces = vec![];
    for tone in 0..TONES {
        face(s, (of, tone), place(tone), &mut pen, &mut faces, missing);
        pen.spot(place(tone), 11.0, Act::Tone(tone), Role::Choice, format!("{}: {}", s.theme.s.skin, s.theme.s.skins[tone as usize])).on = Some(tone == t.chosen);
    }
    pen.sprites(rect(0.0, 0.0, area.w, area.h), faces);
    let mut front = pen.part(Key::ToneFaces, (area.x, area.y), (area.w, area.h));
    (front.level, front.fade) = (2, true);
    out.push(front);
    out.push(outline(&s.theme, Key::Select, place(t.chosen).offset(area.x, area.y).inset(1.0, 1.0), 11.0));
}
