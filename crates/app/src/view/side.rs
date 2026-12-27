//! The preview: the whole thing, what can be said about it, and what can be done with it.
use super::main::swatch;
use super::*;
use crate::load::Want;
use crate::state::{Body, Side as Open, State};
use klippy_core::{text, Kind};
use std::path::Path;

/// The card; its left edge is where the list ends, wherever the preview is.
pub const CARD_W: f32 = SIDE - PAD;
const IN: f32 = 14.0;
/// Width of the content.
pub const DOC_W: f32 = CARD_W - 2.0 * IN;
const ACTIONS: f32 = 36.0;
/// Room below the content: a line of facts and the buttons.
const BELOW: f32 = IN + ACTIONS + 12.0 + 18.0 + 12.0;
const FILE: f32 = 44.0;

pub fn doc_area(h: f32) -> Rect {
    rect(IN, PAD + IN, DOC_W, h - 2.0 * PAD - IN - BELOW)
}

pub fn files_height(n: usize) -> f32 {
    n as f32 * FILE
}

/// How large a picture appears, never larger than it is.
fn fitted((w, h): (u32, u32), area: Rect, scale: f32) -> Rect {
    let (w, h) = (w.max(1) as f32 / scale, h.max(1) as f32 / scale);
    let k = (area.w / w).min(area.h / h).min(1.0);
    let r = area.center((w * k).max(2.0), (h * k).max(2.0));
    rect(r.x.round(), r.y.round(), r.w.round(), r.h.round())
}
pub fn picture_want(path: &Path, size: (u32, u32), h: f32, scale: f32) -> Want {
    let r = fitted(size, doc_area(h), scale);
    Want::Picture(path.to_owned(), (r.w * scale).ceil() as u32, (r.h * scale).ceil() as u32)
}

pub fn build(s: &State, open: &Open, scene: &mut Scene) {
    let p = s.theme.p;
    let mut card = s.pen();
    card.fill(rect(0.0, 0.0, CARD_W, s.h - 2.0 * PAD), R_CARD + 2.0, p.card);
    let mut card = card.part(Key::Card(0), (0.0, PAD), (CARD_W, s.h - 2.0 * PAD));
    card.level = 0;
    scene.side.push(card);

    let area = doc_area(s.h);
    match &open.body {
        Body::Text(doc) => {
            for (i, y, h, para) in doc.shown() {
                let mut pen = s.pen();
                pen.ops.push(Op::Para(para, 0.0, 0.0, p.text));
                scene.doc.push(pen.part(Key::Block(i), (0.0, y), (DOC_W, h)));
            }
        }
        Body::Picture { path, size } => picture(s, open.item.id, path, *size, area, &mut scene.side),
        Body::Color(c) => color(s, *c, area, &mut scene.side),
        Body::Link(url) => link(s, url, area, &mut scene.side),
        Body::Files(files) => {
            let (from, to) = open.scroll.span(s.at);
            for (i, f) in files.iter().enumerate().skip((from / FILE) as usize).take(((to - from) / FILE) as usize + 2) {
                file(s, i as u32, f, &mut scene.doc);
            }
        }
        Body::Unreadable => {
            let mut pen = s.pen();
            pen.text(s.theme.s.unreadable, rect(0.0, 0.0, area.w, area.h), centered(13.0, 400, p.dim));
            scene.side.push(pen.part(Key::Empty, (area.x, area.y), (area.w, area.h)));
        }
    }
    scene.doc_port = Port { r: area, total: open.scroll.total, soft: 18.0 };
    scene.side.push(below(s, open));
}

fn below(s: &State, open: &Open) -> Part {
    let (t, p) = (&s.theme, s.theme.p);
    let (w, h) = (DOC_W, 18.0 + 12.0 + ACTIONS);
    let mut pen = s.pen();
    let item = &open.item;
    let mut facts = vec![text::ago(item.at, s.now_ms, t.german)];
    match (&open.body, item.kind) {
        (Body::Text(doc), _) => {
            facts.push(t.s.count(item.count as usize, t.s.characters));
            if open.whole {
                facts.push(t.s.count(doc.lines(), t.s.lines));
            }
        }
        (Body::Files(f), _) => facts.push(t.s.count(f.len(), t.s.files)),
        (_, Kind::Image) => facts.push(format!("{} × {}", item.size.0, item.size.1)),
        _ => {}
    }
    let facts = facts.join(" · ");
    let fw = pen.width(&facts, 12.0, 400);
    pen.text(facts, rect(0.0, 0.0, w, 18.0), style(12.0, 400, p.dim));
    if let Some(from) = item.source.as_deref().map(|s| s.strip_suffix(".exe").unwrap_or(s)) {
        pen.text(from.to_string(), rect(fw + 16.0, 0.0, w - fw - 16.0, 18.0), TextStyle { align: Align::Right, ..style(12.0, 400, p.faint) });
    }

    let y = 30.0;
    let mut x = w;
    let mut small = |pen: &mut Pen, g, act, name| {
        x -= ACTIONS;
        pen.icon_button(g, rect(x, y, ACTIONS, ACTIONS), 15.0, act, name);
        x -= 2.0;
    };
    small(&mut pen, icon::DELETE, Act::Delete(item.id), t.s.delete);
    small(&mut pen, if item.pinned { icon::UNPIN } else { icon::PIN }, Act::Pin(item.id), if item.pinned { t.s.unpin } else { t.s.pin });
    match &open.body {
        Body::Link(_) => small(&mut pen, icon::GLOBE, Act::OpenLink, t.s.open_link),
        Body::Files(_) => small(&mut pen, icon::FOLDER, Act::Reveal(0), t.s.show_file),
        _ => {}
    }
    small(&mut pen, icon::COPY, Act::Copy, t.s.copy);
    pen.button(t.s.paste, rect(0.0, y, x - 6.0, ACTIONS), Act::Paste, true);
    // Reading order: the main button first, the others from left to right.
    pen.spots.reverse();
    pen.part(Key::Actions, (IN, s.h - PAD - IN - h), (w, h))
}

fn picture(s: &State, id: ItemId, path: &Path, size: (u32, u32), area: Rect, out: &mut Vec<Part>) {
    let p = s.theme.p;
    let r = fitted(size, area, s.scale);
    let frame = |level, key, b: Rc<Bitmap>| {
        let mut pen = s.pen();
        let a = rect(0.0, 0.0, r.w, r.h);
        let q = R_TILE.min(r.w / 4.0).min(r.h / 4.0);
        pen.ops.push(Op::Image { b, r: a, radius: q, cover: true });
        pen.stroke(a, q, 1.0, p.line);
        let mut part = pen.part(key, (r.x, r.y), (r.w, r.h));
        (part.level, part.fade) = (level, true);
        part
    };
    let want = picture_want(path, size, s.h, s.scale);
    let fresh = || s.history.pending(id);
    let full = s.images.get(&want, fresh);
    // The small one from the list stands in, blurred by its size, until the large one is there.
    let small = Want::covering(path.to_owned(), size, TILE * s.scale).and_then(|w| s.images.get(&w, fresh));
    if full.is_none() && s.images.broken(&want) {
        let mut pen = s.pen();
        pen.text(s.theme.s.unreadable, rect(0.0, 0.0, area.w, area.h), centered(13.0, 400, p.dim));
        out.push(pen.part(Key::Empty, (area.x, area.y), (area.w, area.h)));
        return;
    }
    if let Some(b) = small.filter(|_| full.is_none()) {
        out.push(frame(1, Key::Picture(0), b));
    }
    if let Some(b) = full {
        out.push(frame(2, Key::Picture(1), b));
    }
}

/// A colour in the ways it is written.
pub fn spellings([r, g, b, a]: [u8; 4]) -> [String; 3] {
    let c = rgb(u32::from_be_bytes([0, r, g, b]));
    let (h, s, l) = c.hsl();
    let (h, s, l) = (h.round() as u32 % 360, (s * 100.0).round(), (l * 100.0).round());
    if a == 255 {
        return [c.hex(), format!("rgb({r}, {g}, {b})"), format!("hsl({h}, {s}%, {l}%)")];
    }
    let q = (a as f32 / 255.0 * 100.0).round() / 100.0;
    [format!("{}{a:02x}", c.hex()), format!("rgba({r}, {g}, {b}, {q})"), format!("hsla({h}, {s}%, {l}%, {q})")]
}

fn color(s: &State, c: [u8; 4], area: Rect, out: &mut Vec<Part>) {
    let (t, p) = (&s.theme, s.theme.p);
    let mut pen = s.pen();
    const LINE: f32 = 44.0;
    let values = 3.0 * LINE + 2.0 * 6.0;
    let r = rect(0.0, 0.0, area.w, (area.h - values - 12.0).min(200.0));
    swatch(&mut pen, r, R_CARD, c);
    for (i, (name, v)) in ["HEX", "RGB", "HSL"].into_iter().zip(spellings(c)).enumerate() {
        let act = Act::Value(i as u8);
        let line = rect(0.0, r.bottom() + 12.0 + i as f32 * (LINE + 6.0), area.w, LINE);
        pen.fill(line, R_TILE, p.well);
        pen.text(name, rect(line.x + 14.0, line.y, 40.0, LINE), style(11.0, 600, p.faint));
        pen.text(v.clone(), rect(line.x + 58.0, line.y, line.w - 104.0, LINE), style(13.5, 400, p.text));
        let done = s.copied == Some(act);
        pen.icon(if done { icon::DONE } else { icon::COPY }, rect(line.right() - 40.0, line.y, 32.0, LINE), 14.0, if done { p.good } else { p.dim });
        pen.spot(line, R_TILE, act, Role::Button, format!("{name} {v}, {}", if done { t.s.copied } else { t.s.copy }));
    }
    out.push(pen.part(Key::Swatch, (area.x, area.y), (area.w, area.h)));
}

fn link(s: &State, url: &str, area: Rect, out: &mut Vec<Part>) {
    let (t, p) = (&s.theme, s.theme.p);
    let mut pen = s.pen();
    let (host, _) = text::link_parts(url);
    let address: String = if url.chars().count() > 300 { url.chars().take(300).chain(['…']).collect() } else { url.into() };
    let lines = pen.fonts.paragraph(&address, 12.5, 400, Face::Text, area.w - 24.0).map_or(17.0, |p| p.height).min(7.0 * 17.0);
    let tall = 72.0 + 18.0 + 28.0 + 12.0 + lines;
    let y = ((area.h - tall) / 2.0).max(0.0).round();
    let tile = rect(((area.w - 72.0) / 2.0).round(), y, 72.0, 72.0);
    pen.fill(tile, 18.0, p.track);
    pen.icon(icon::LINK, tile, 26.0, p.dim);
    pen.text(host, rect(0.0, y + 90.0, area.w, 28.0), centered(18.0, 600, p.text));
    let r = rect(12.0, y + 130.0, area.w - 24.0, lines + 2.0);
    pen.text(address, r, TextStyle { wrap: true, ..centered(12.5, 400, p.link) });
    pen.spot(rect(4.0, y + 124.0, area.w - 8.0, lines + 14.0), R_BUTTON, Act::OpenLink, Role::Button, t.s.open_link);
    out.push(pen.part(Key::Swatch, (area.x, area.y), (area.w, area.h)));
}

fn file(s: &State, i: u32, f: &Path, out: &mut Vec<Part>) {
    let (t, p) = (&s.theme, s.theme.p);
    let mut pen = s.pen();
    let name = f.file_name().map_or_else(|| f.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned());
    let folder = f.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let place = rect(4.0, 6.0, 32.0, 32.0);
    let picture = s.images.get(&Want::Icon(f.to_owned(), (32.0 * s.scale) as u32), || None);
    if picture.is_none() {
        pen.icon(icon::FILE, place, 17.0, p.dim);
    }
    let w = DOC_W - 48.0 - 8.0;
    pen.text(name.clone(), rect(48.0, 4.0, w, 19.0), style(13.0, 600, p.text));
    pen.text(shorten(&folder, |s| pen.width(s, 11.5, 400) <= w), rect(48.0, 23.0, w, 16.0), style(11.5, 400, p.faint));
    pen.spot(rect(0.0, 0.0, DOC_W, FILE), R_TILE, Act::Reveal(i), Role::Button, format!("{name}, {}", t.s.show_file));
    out.push(pen.part(Key::File(i), (0.0, i as f32 * FILE), (DOC_W, FILE)));
    if let Some(b) = picture {
        let mut pen = s.pen();
        pen.ops.push(Op::Image { b, r: rect(0.0, 0.0, 32.0, 32.0), radius: 0.0, cover: false });
        let mut part = pen.part(Key::FileIcon(i), (place.x, i as f32 * FILE + place.y), (32.0, 32.0));
        part.level = 2;
        out.push(part);
    }
}

/// A path that is too long loses its middle: where it starts and where it ends says the most.
fn shorten(path: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(path) {
        return path.into();
    }
    let parts: Vec<&str> = path.split('\\').collect();
    for keep in (1..parts.len().saturating_sub(1)).rev() {
        let s = format!("{}\\…\\{}", parts[0], parts[parts.len() - keep..].join("\\"));
        if fits(&s) {
            return s;
        }
    }
    path.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn colours_are_spelled_three_ways() {
        assert_eq!(spellings([0x2f, 0x7c, 0xf6, 255]), ["#2f7cf6", "rgb(47, 124, 246)", "hsl(217, 92%, 57%)"]);
        assert_eq!(spellings([255, 0, 0, 128]), ["#ff000080", "rgba(255, 0, 0, 0.5)", "hsla(0, 100%, 50%, 0.5)"]);
    }
    #[test]
    fn long_paths_lose_their_middle() {
        let fits = |n: usize| move |s: &str| s.chars().count() <= n;
        let p = r"C:\Users\ada\Documents\work\reports\2026";
        assert_eq!(shorten(p, fits(99)), p);
        assert_eq!(shorten(p, fits(25)), r"C:\…\work\reports\2026");
        assert_eq!(shorten(p, fits(3)), p, "then it ends with dots");
    }
    #[test]
    fn pictures_fit_and_are_not_blown_up() {
        let a = rect(14.0, 26.0, 348.0, 390.0);
        assert_eq!(fitted((3840, 2400), a, 1.5).w, 348.0);
        assert_eq!(fitted((150, 60), a, 1.5), rect(138.0, 201.0, 100.0, 40.0));
        assert!(fitted((10, 9000), a, 1.0).h <= 390.0);
    }
}
