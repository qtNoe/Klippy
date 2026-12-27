//! The search, the filter, the list and the line below it.
use super::*;
use crate::panel::Board;
use crate::list::Section;
use crate::load::Want;
use crate::state::{Page, State};
use klippy_core::{text, Item, Kind};

const SEARCH: Rect = rect(PAD, PAD, INNER, 40.0);
/// The text in it.
pub const QUERY: Rect = rect(PAD + 38.0, PAD, INNER - 38.0 - 38.0, 40.0);
pub const FILTER: Rect = rect(PAD, 60.0, INNER, 36.0);
pub const LIST_TOP: f32 = 100.0;
pub const FOOT: f32 = 44.0;

/// The part of the main view the list is seen through.
pub fn list_area(h: f32) -> Rect {
    rect(PAD, LIST_TOP, INNER, h - LIST_TOP - FOOT)
}
/// The whole height with a list of this height.
pub fn height_for(list: f32) -> f32 {
    (LIST_TOP + list + 4.0 + FOOT).clamp(H_MIN, H)
}

pub fn field(s: &State) -> Field<'_> {
    let hint = s.board.set().map_or(s.theme.s.search, |b| s.theme.s.search_in[b as usize]);
    Field { edit: &s.query, hint, size: 14.0, shift: s.query_shift, focused: s.focus.is_none() }
}

pub fn build(s: &State, scene: &mut Scene) {
    search(s, scene);
    let area = s.list_area();
    let set = s.board.set();
    match set.map(|set| s.glyphs.have(set)) {
        None => filter(s, &mut scene.main),
        Some(Some(sheet)) => glyphs::build(s, sheet, scene),
        // The tabs come with the rest, in a moment.
        Some(None) => segments(s, None, &mut scene.main),
    }
    foot(s, &mut scene.main);
    scene.list_port = Port { r: area, total: s.scroll.total, soft: 18.0 };
    let nothing = match s.panel() {
        None => s.list.is_empty(),
        Some(p) => p.grid.is_empty() && !s.query.is_empty(),
    };
    if nothing {
        scene.main.push(empty(s, area));
    } else if set.is_none() {
        list(s, &mut scene.list);
    }
}

fn search(s: &State, scene: &mut Scene) {
    let (t, p) = (&s.theme, s.theme.p);
    let mut pen = s.pen();
    let r = rect(0.0, 0.0, SEARCH.w, SEARCH.h);
    pen.fill(r, R_CARD, p.track);
    pen.icon(icon::SEARCH, rect(6.0, 0.0, 32.0, r.h), 15.0, p.dim);
    pen.spot(r, R_CARD, Act::Field, Role::Field, field(s).hint);
    if !s.query.is_empty() {
        pen.icon_button(icon::CLEAR, rect(r.w - 34.0, 6.0, 28.0, 28.0), 10.0, Act::ClearSearch, t.s.clear_search);
    }
    scene.main.push(pen.part(Key::Search, (SEARCH.x, SEARCH.y), (SEARCH.w, SEARCH.h)));

    let mut pen = s.pen();
    let caret = field(s).paint(&mut pen, rect(0.0, 0.0, QUERY.w, QUERY.h));
    let mut part = pen.part(Key::Query, (QUERY.x, QUERY.y), (QUERY.w, QUERY.h));
    part.level = 2;
    scene.main.push(part);
    if s.page == Page::Main && s.focus.is_none() && s.query.selection().is_empty() {
        scene.caret = Some((Zone::Main, caret.offset(QUERY.x, QUERY.y)));
    }
}

/// The ground of a row of tabs, and the thumb under the chosen one.
pub fn segments(s: &State, chosen: Option<Rect>, out: &mut Vec<Part>) {
    let p = s.theme.p;
    let mut well = s.pen();
    well.fill(rect(0.0, 0.0, FILTER.w, FILTER.h), R_CARD, p.well);
    out.push(well.part(Key::FilterWell, (FILTER.x, FILTER.y), (FILTER.w, FILTER.h)));
    if let Some(c) = chosen {
        let mut thumb = s.pen();
        thumb.fill(rect(0.0, 0.0, c.w, c.h), 9.0, p.raised);
        let mut thumb = thumb.part(Key::FilterThumb, (FILTER.x + c.x, FILTER.y + c.y), (c.w, c.h));
        (thumb.slide, thumb.fade) = (Slide::Follow, true);
        out.push(thumb);
    }
}
/// What stands on it. Each area has its own, so one fades into the other.
pub fn segment_names(s: &State, pen: Pen) -> Part {
    let mut names = pen.part(Key::FilterNames(s.board), (FILTER.x, FILTER.y), (FILTER.w, FILTER.h));
    (names.level, names.fade) = (2, true);
    names
}

fn filter(s: &State, out: &mut Vec<Part>) {
    let (t, p) = (&s.theme, s.theme.p);
    let cells = rect(3.0, 3.0, FILTER.w - 6.0, FILTER.h - 6.0).columns(FILTERS.len(), 0.0);
    let chosen = FILTERS.iter().position(|f| *f == s.filter).unwrap_or(0);
    segments(s, Some(cells[chosen]), out);
    let mut names = s.pen();
    for (i, (r, f)) in cells.iter().zip(FILTERS).enumerate() {
        let on = i == chosen;
        names.text(t.s.filters[i], *r, centered(12.5, if on { 600 } else { 400 }, if on { p.text } else { p.dim }));
        names.spot(*r, 9.0, Act::Filter(f), Role::Tab, t.s.filters[i]).on = Some(on);
    }
    out.push(segment_names(s, names));
}

/// One of the four areas in the line at the bottom.
const AREA: f32 = 32.0;

/// The way to the other areas and to the settings, and between them what there is to say.
fn foot(s: &State, out: &mut Vec<Part>) {
    let (t, p) = (&s.theme, s.theme.p);
    let (w, h, y) = (INNER, 32.0, s.h - FOOT + 4.0);
    let before = out.len();
    let mut pen = s.pen();
    let well = rect(0.0, 0.0, 4.0 * AREA + 4.0, h);
    pen.fill(well, R_TILE, p.well);
    let gear = rect(w - 32.0, 0.0, 32.0, h);
    pen.icon_button(icon::GEAR, gear, 15.0, Act::Settings, t.s.settings);
    let mut end = gear.x - 8.0;
    if s.board == Board::Emoji {
        let r = glyphs::skin_button(s.h).offset(-PAD, -y);
        glyphs::skin(s, r, &mut pen);
        end = r.x - 8.0;
    }
    out.push(pen.part(Key::Foot, (PAD, y), (w, h)));

    let place = |i: usize| rect(2.0 + i as f32 * AREA, 2.0, AREA, h - 4.0);
    let c = place(s.board as usize);
    let mut thumb = s.pen();
    thumb.fill(rect(0.0, 0.0, c.w, c.h), R_BUTTON, p.raised);
    let mut thumb = thumb.part(Key::BoardThumb, (PAD + c.x, y + c.y), (c.w, c.h));
    thumb.slide = Slide::Follow;
    out.push(thumb);
    let mut pen = s.pen();
    for (i, b) in Board::ALL.into_iter().enumerate() {
        pen.icon(icon::BOARDS[i], place(i), 15.0, if b == s.board { p.text } else { p.dim });
        pen.spot(place(i), R_BUTTON, Act::Board(b), Role::Tab, t.s.boards[i]).on = Some(b == s.board);
    }
    let mut names = pen.part(Key::BoardNames, (PAD, y), (well.w, h));
    names.level = 2;
    out.push(names);

    let x = well.right() + 10.0;
    out.push(hint(s, rect(PAD + x, y, end - x, h)));
    out[before..].iter_mut().for_each(|p| p.low = true);
}

/// What the chosen emoji is called; for the clipboard that something is wrong or nothing is being recorded.
fn hint(s: &State, area: Rect) -> Part {
    let (t, p) = (&s.theme, s.theme.p);
    let (w, h) = (area.w, area.h);
    let mut pen = s.pen();
    let named = s.named_cell().and_then(|c| Some(s.glyphs.have(s.board.set()?)?.table.glyphs[c.i as usize].name(t.german)));
    if let Some(name) = named {
        pen.text(name, rect(0.0, 0.0, w, h), style(12.0, 400, p.dim));
    } else if let (Some(why), Board::Clips) = (&s.problem, s.board) {
        pen.icon(icon::WARNING, rect(0.0, 0.0, 18.0, h), 13.0, p.warn);
        pen.text(format!("{}: {why}", t.s.not_saved), rect(24.0, 0.0, w - 24.0, h), style(12.0, 400, p.dim));
    } else if s.set.paused && s.board == Board::Clips {
        pen.icon(icon::PAUSE, rect(0.0, 0.0, 18.0, h), 12.0, p.warn);
        let bw = pen.width(t.s.resume, 12.0, 600) + 20.0;
        let r = rect(w - bw, 3.0, bw, 26.0);
        pen.text(t.s.paused_short, rect(24.0, 0.0, r.x - 28.0, h), style(12.0, 400, p.dim));
        pen.fill(r, R_BUTTON, p.track);
        pen.text(t.s.resume, r, centered(12.0, 600, p.text));
        pen.spot(r, R_BUTTON, Act::Resume, Role::Button, t.s.resume);
    }
    pen.part(Key::Hint, (area.x, area.y), (w, h))
}

fn empty(s: &State, area: Rect) -> Part {
    let (t, p) = (&s.theme, s.theme.p);
    let mut pen = s.pen();
    let searching = !s.query.is_empty();
    let filtered = s.filter != Filter::All;
    let (glyph, title, hint, button) = match () {
        _ if s.board != Board::Clips => (icon::SEARCH, t.s.nothing_found, t.s.other_word, None),
        _ if searching => (icon::SEARCH, t.s.nothing_found, t.s.nothing_found_hint, filtered.then_some((t.s.show_all, Act::ShowAll))),
        _ if filtered => (icon::CLIPBOARD, t.s.nothing_here, t.s.nothing_here_hint, Some((t.s.show_all, Act::ShowAll))),
        _ if s.set.paused => (icon::PAUSE, t.s.paused, t.s.paused_hint, Some((t.s.resume, Act::Resume))),
        _ => (icon::CLIPBOARD, t.s.empty, t.s.empty_hint, None),
    };
    let (w, h) = (area.w, area.h);
    let tall = 56.0 + 14.0 + 22.0 + 4.0 + 36.0 + if button.is_some() { 14.0 + 34.0 } else { 0.0 };
    let y = ((h - tall) / 2.0 - 4.0).max(0.0).round();
    let tile = rect(((w - 56.0) / 2.0).round(), y, 56.0, 56.0);
    pen.fill(tile, 16.0, p.track);
    pen.icon(glyph, tile, 22.0, p.dim);
    pen.text(title, rect(0.0, y + 70.0, w, 22.0), centered(15.0, 600, p.text));
    pen.text(hint, rect(44.0, y + 96.0, w - 88.0, 40.0), TextStyle { wrap: true, ..centered(12.5, 400, p.dim) });
    if let Some((label, act)) = button {
        let bw = pen.width(label, 13.0, 600) + 32.0;
        pen.button(label, rect(((w - bw) / 2.0).round(), y + 146.0, bw, 34.0), act, false);
    }
    pen.part(Key::Empty, (area.x, area.y), (w, h))
}

fn list(s: &State, out: &mut Vec<Part>) {
    let (t, p) = (&s.theme, s.theme.p);
    let (from, to) = s.scroll.span(s.at);
    for (section, y, n) in s.list.heads().filter(|(_, y, _)| *y + HEAD > from && *y < to) {
        let mut pen = s.pen();
        let name = match section {
            Section::Pinned => t.s.pinned,
            Section::Recent => t.s.recent,
            Section::Found => t.s.found,
        };
        pen.text(name, rect(6.0, 5.0, 200.0, HEAD - 6.0), style(11.5, 600, p.faint));
        pen.text(t.s.number(n), rect(INNER - 106.0, 5.0, 96.0, HEAD - 6.0), TextStyle { align: Align::Right, ..style(11.5, 400, p.faint) });
        out.push(pen.part(Key::Head(section as u8), (0.0, y), (INNER, HEAD)));
    }
    for i in s.list.rows(from, to) {
        row(s, i, out);
    }
    if let Some(i) = s.chosen {
        out.push(outline(t, Key::Select, rect(0.0, s.list.y(i), INNER, ROW), R_CARD + 2.0));
    }
}

/// The buttons that appear on a row under the pointer.
pub fn row_buttons() -> [Rect; 3] {
    let r = rect(INNER - 8.0 - 32.0, (ROW - 32.0) / 2.0, 32.0, 32.0);
    [r.offset(-64.0, 0.0), r.offset(-32.0, 0.0), r]
}

/// The picture that belongs on a row's tile. The other kinds have a symbol.
fn tile_want(item: &Item, scale: f32) -> Option<Want> {
    let px = TILE * scale;
    match item.kind {
        Kind::Image => Want::covering(item.path.clone()?, item.size, px),
        Kind::Files => Some(Want::Icon(item.path.clone()?, px as u32)),
        _ => None,
    }
}

fn host_first(link: &str) -> String {
    let (host, rest) = text::link_parts(link);
    host + rest.trim_end_matches('/')
}

fn row(s: &State, i: usize, out: &mut Vec<Part>) {
    let (t, p) = (&s.theme, s.theme.p);
    let Some(item) = s.item(i) else { return };
    let y = s.list.y(i);
    let mut pen = s.pen();
    let tile = rect(6.0, 6.0, TILE, TILE);
    let picture = tile_want(item, s.scale).and_then(|w| s.images.get(&w, || s.history.pending(item.id)));

    let glyph = match item.kind {
        Kind::Text => icon::TEXT,
        Kind::Code => icon::CODE,
        Kind::Link => icon::LINK,
        Kind::Image => icon::PICTURE,
        Kind::Files | Kind::Color => icon::FILE,
    };
    match klippy_core::parse_color(&item.preview).filter(|_| item.kind == Kind::Color) {
        Some([r, g, b, a]) => swatch(&mut pen, tile, R_TILE, [r, g, b, a]),
        // The icon of a file stands for itself.
        None if picture.is_some() && item.kind == Kind::Files => {}
        None => {
            pen.fill(tile, R_TILE, p.track);
            if picture.is_none() {
                pen.icon(glyph, tile, 17.0, p.dim);
            }
        }
    }

    let hovered = s.hot.as_ref().is_some_and(|h| matches!(h.act, Act::Row(id) | Act::Pin(id) | Act::Delete(id) | Act::Preview(id) if id == item.id));
    let number = (s.numbers && i < 9).then(|| ["1", "2", "3", "4", "5", "6", "7", "8", "9"][i]);
    let [pin, bin, eye] = row_buttons();
    let mut end;
    // Everybody knows what a link starts with; its host is what tells them apart.
    let name = if item.kind == Kind::Link { host_first(&item.preview) } else { text::title(item) };
    let sub = text::subtitle(item, s.now_ms, t.german);
    pen.spot(rect(0.0, 0.0, INNER, ROW), R_CARD + 2.0, Act::Row(item.id), Role::Row, format!("{name}, {sub}")).on = Some(s.chosen == Some(i));
    if let Some(n) = number {
        pen.key_cap(n, INNER - 14.0 - 20.0, ROW / 2.0);
        end = INNER - 42.0;
    } else {
        // The eye is always there; the rest comes with the pointer.
        pen.icon_button(icon::EYE, eye, 14.0, Act::Preview(item.id), t.s.preview);
        end = eye.x - 6.0;
        if hovered {
            pen.icon_button(if item.pinned { icon::UNPIN } else { icon::PIN }, pin, 14.0, Act::Pin(item.id), if item.pinned { t.s.unpin } else { t.s.pin });
            pen.icon_button(icon::DELETE, bin, 14.0, Act::Delete(item.id), t.s.delete);
            end = pin.x - 6.0;
        } else if item.pinned {
            pen.icon(icon::PIN, bin, 13.0, p.link);
            end = bin.x - 2.0;
        }
    }

    let x = tile.right() + 12.0;
    let code = item.kind == Kind::Code;
    let mut face = style(if code { 12.5 } else { 13.5 }, if code { 400 } else { 600 }, p.text);
    if code {
        face.face = Face::Mono;
    }
    let marks = if s.query.is_empty() { vec![] } else { klippy_core::matches(&name, s.query.text()) };
    pen.ops.push(Op::Text { s: name.into(), r: rect(x, 7.0, end - x, 20.0), t: face, marks, mark: p.accent.alpha(if p.dark { 0.32 } else { 0.24 }) });
    pen.text(sub, rect(x, 27.0, end - x, 17.0), style(12.0, 400, p.dim));
    out.push(pen.part(Key::Row(item.id), (0.0, y), (INNER, ROW)));

    if let Some(b) = picture {
        let mut pen = s.pen();
        let r = rect(0.0, 0.0, TILE, TILE);
        if item.kind == Kind::Files {
            let side = 32.0;
            pen.ops.push(Op::Image { b, r: r.center(side, side), radius: 0.0, cover: false });
        } else {
            pen.ops.push(Op::Image { b, r, radius: R_TILE, cover: true });
            pen.stroke(r, R_TILE, 1.0, p.line);
        }
        let mut part = pen.part(Key::Tile(item.id), (tile.x, y + tile.y), (TILE, TILE));
        part.level = 2;
        out.push(part);
    }
}

/// A colour with a fine edge, over a chequered ground if it lets something through.
pub fn swatch(pen: &mut Pen, r: Rect, radius: f32, [cr, cg, cb, ca]: [u8; 4]) {
    let c = Color { r: cr as f32 / 255.0, g: cg as f32 / 255.0, b: cb as f32 / 255.0, a: ca as f32 / 255.0 };
    if ca < 255 {
        pen.fill(r, radius, rgb(0xf2f2f2));
        let (rows, columns) = ((r.h / 10.0).round().max(2.0) as usize, (r.w / 10.0).round().max(2.0) as usize);
        let (w, h) = (r.w / columns as f32, r.h / rows as f32);
        for (i, j) in (0..rows).flat_map(|i| (0..columns).map(move |j| (i, j))).filter(|(i, j)| (i + j) % 2 == 0) {
            // The corners are left out: the squares have none that are round.
            if !((i == 0 || i == rows - 1) && (j == 0 || j == columns - 1)) {
                pen.fill(rect(r.x + j as f32 * w, r.y + i as f32 * h, w, h), 0.0, rgb(0xc4c4c8));
            }
        }
    }
    pen.fill(r, radius, c);
    pen.stroke(r, radius, 1.0, if pen.t.p.dark { Color::WHITE.alpha(0.16) } else { Color::BLACK.alpha(0.12) });
}
