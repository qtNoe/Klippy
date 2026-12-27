//! `--render`: the views as pictures, without a window. The parts are painted by the same code as on
//! the screen; what the compositor adds there (glass, shadow, soft edges) is worked out here.
use crate::demo;
use crate::glyphs::Glyphs;
use crate::load::Images;
use crate::panel::Board;
use crate::pic;
use crate::state::{Mods, State};
use crate::strings::{DE, EN};
use crate::view::{self, icon, notice, Act, Part, Port, Scene, Theme, Zone};
use klippy_core::{settings, Filter, History, Kind, Settings};
use klippy_platform::Look;
use smooth_compose::glass::{shadow_at, SHADOW};
use smooth_compose::{Backdrop, Gfx};
use smooth_shapes::color::{rgb, Color};
use smooth_shapes::{rect, Rect};
use std::path::Path;
use std::rc::Rc;

/// Space around the glass, in DIPs.
const AIR: f32 = 48.0;

struct Canvas {
    w: usize,
    h: usize,
    k: f32,
    px: Vec<Color>,
}

/// Soft lights on a dark or a light ground, like a wallpaper.
fn wallpaper(dark: bool, u: f32, v: f32) -> Color {
    let (ground, lights) = if dark {
        (rgb(0x121126), [(0.05, 0.80, 0.55, 0x2563eb), (0.42, 0.05, 0.42, 0x6d35c9), (0.95, 0.15, 0.55, 0xd9497c), (1.0, 0.95, 0.40, 0xf08a4b), (0.55, 0.75, 0.30, 0x151a3a)])
    } else {
        (rgb(0xe9e4ee), [(0.05, 0.10, 0.50, 0xfcc3a4), (0.55, 0.35, 0.45, 0xdcc4f6), (0.95, 0.10, 0.50, 0xb9cdfd), (0.95, 0.95, 0.45, 0xffb0c4), (0.40, 0.95, 0.40, 0xbfe2ee)])
    };
    lights.iter().fold(ground, |c, (x, y, r, hex)| {
        let d = (u - x).hypot((v - y) * 0.8) / r;
        c.mix(rgb(*hex), (1.0 - d).clamp(0.0, 1.0).powf(0.8))
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Ground {
    Wallpaper,
    /// A white page with text: the hardest thing to lie on.
    Page,
}

impl Canvas {
    fn new(gfx: &Gfx, w: f32, h: f32, k: f32, dark: bool, ground: Ground) -> Canvas {
        let (pw, ph) = ((w * k) as usize, (h * k) as usize);
        let mut px: Vec<Color> = (0..pw * ph).map(|i| wallpaper(dark, (i % pw) as f32 / pw as f32, (i / pw) as f32 / ph as f32)).collect();
        // Something with edges, so that it can be seen how much the glass blurs.
        let over = gfx.offscreen(pw as u32, ph as u32, k, |p| {
            let ink = rgb(0x202024);
            if ground == Ground::Page {
                p.fill(p.area(), 0.0, Color::WHITE);
            }
            let (x, n) = if ground == Ground::Page { (30.0, 40) } else { (w * 0.62, 7) };
            if ground == Ground::Wallpaper {
                p.fill(rect(w * 0.55, h * 0.30, w * 0.5, h * 0.36), 10.0, if dark { rgb(0x20202a) } else { Color::WHITE });
                p.circle(w * 0.16, h * 0.86, 46.0, rgb(0xffd166));
            }
            for i in 0..n {
                let y = if ground == Ground::Page { 20.0 } else { h * 0.34 } + i as f32 * 22.0;
                let t = view::style(14.0, 400, if ground == Ground::Page || !dark { ink } else { rgb(0xd0d0da) });
                p.text("The harbour office opens at eight. Bring the blue folder and the letter from the notary, and do not forget the keys to the small room.", rect(x, y, w - x - 20.0, 20.0), t);
            }
        });
        for (c, o) in px.iter_mut().zip(over.unwrap_or_default().as_chunks::<4>().0) {
            *c = blend(*c, o, 1.0);
        }
        Canvas { w: pw, h: ph, k, px }
    }

    /// What Windows shows behind glass: the ground, blurred and with stronger colours.
    fn blurred(&self, saturation: f32) -> Vec<Color> {
        let r = (22.0 * self.k) as usize;
        let mut px = self.px.clone();
        for _ in 0..3 {
            for (count, len, step, line) in [(self.h, self.w, 1, self.w), (self.w, self.h, self.w, 1)] {
                for i in 0..count {
                    let at = |j: usize| i * line + j * step;
                    let row: Vec<Color> = (0..len).map(|j| px[at(j)]).collect();
                    let pick = |j: isize| row[j.clamp(0, len as isize - 1) as usize];
                    let mut sum = [0f32; 3];
                    let add = |sum: &mut [f32; 3], c: Color, k: f32| {
                        sum[0] += c.r * k;
                        sum[1] += c.g * k;
                        sum[2] += c.b * k;
                    };
                    for j in -(r as isize)..=r as isize {
                        add(&mut sum, pick(j), 1.0);
                    }
                    let n = (2 * r + 1) as f32;
                    for j in 0..len {
                        px[at(j)] = Color { r: sum[0] / n, g: sum[1] / n, b: sum[2] / n, a: 1.0 };
                        add(&mut sum, pick(j as isize + r as isize + 1), 1.0);
                        add(&mut sum, pick(j as isize - r as isize), -1.0);
                    }
                }
            }
        }
        for c in &mut px {
            let l = 0.213 * c.r + 0.715 * c.g + 0.072 * c.b;
            let s = |v: f32| (l + (v - l) * saturation).clamp(0.0, 1.0);
            *c = Color { r: s(c.r), g: s(c.g), b: s(c.b), a: 1.0 };
        }
        px
    }

    /// Shadow, backdrop, tint and rim, as `compose/glass.rs` builds them.
    fn glass(&mut self, r: Rect, radius: f32, t: &Theme) {
        let k = self.k;
        let (r, radius) = (r.scale(k), radius * k);
        let back = if t.backdrop == Backdrop::Live { self.blurred(if t.p.dark { 1.55 } else { 1.35 }) } else { vec![t.p.solid; self.px.len()] };
        let distance = |x: f32, y: f32, r: Rect, q: f32| {
            let (dx, dy) = ((x - r.cx()).abs() - r.w / 2.0 + q, (y - r.cy()).abs() - r.h / 2.0 + q);
            dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - q
        };
        let (reach, down) = (SHADOW.0 * k, SHADOW.1 * k);
        for (i, c) in self.px.iter_mut().enumerate() {
            let (x, y) = ((i % self.w) as f32 + 0.5, (i / self.w) as f32 + 0.5);
            let dark = shadow_at(distance(x, y, r.offset(0.0, down), radius) / reach) * view::shadow(t);
            *c = c.mix(Color::BLACK, dark.clamp(0.0, 1.0));
            let d = distance(x, y, r, radius);
            let inside = (0.5 - d).clamp(0.0, 1.0);
            if inside > 0.0 {
                let v = ((y - r.y) / r.h).clamp(0.0, 1.0);
                let tint = t.p.tint.0.mix(t.p.tint.1, v);
                let mut g = back[i].mix(tint.alpha(1.0), tint.a);
                let rim = (1.0 - (d + 0.5).abs()).clamp(0.0, 1.0) * t.p.rim.a * (1.0 - 0.7 * v);
                g = g.mix(t.p.rim.alpha(1.0), rim);
                *c = c.mix(g, inside);
            }
        }
    }

    /// Paint parts the way layers do it: each cut off at its edges, the higher ones on top.
    fn parts(&mut self, gfx: &Gfx, parts: &[Part], origin: (f32, f32), port: Option<(Port, f32)>) {
        let (w, h) = (self.w as u32, self.h as u32);
        let mut order: Vec<&Part> = parts.iter().collect();
        order.sort_by_key(|p| p.level);
        let snap = |v: f32| (v * self.k).round() / self.k;
        let shift = port.map_or(0.0, |(_, y)| y);
        let px = gfx.offscreen(w, h, self.k, |p| {
            for part in order {
                let r = rect(snap(origin.0 + part.at.0), snap(origin.1 + part.at.1 - shift), part.size.0, part.size.1);
                p.clip(r);
                p.inner(r, |p| part.ops.iter().for_each(|o| o.draw(p)));
                p.unclip();
            }
        });
        let Ok(px) = px else { return };
        let k = self.k;
        for (i, (c, o)) in self.px.iter_mut().zip(px.as_chunks::<4>().0).enumerate() {
            let y = ((i / self.w) as f32 + 0.5) / k - origin.1;
            let a = port.map_or(1.0, |(p, scroll)| {
                let (above, below) = (scroll.clamp(0.0, p.soft), (p.total - p.r.h - scroll).clamp(0.0, p.soft));
                let fade = |d: f32, soft: f32| if soft > 0.0 { (d / soft).clamp(0.0, 1.0) } else { (d >= 0.0) as u8 as f32 };
                fade(y, above) * fade(p.r.h - y, below)
            });
            *c = blend(*c, o, a);
        }
    }

    fn save(&self, file: &Path) {
        let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let px: Vec<u8> = self.px.iter().flat_map(|c| [q(c.b), q(c.g), q(c.r), 255]).collect();
        match pic::encode(&px, self.w as u32, self.h as u32).map(|png| std::fs::write(file, png)) {
            Ok(Ok(())) => println!("{}", file.display()),
            other => eprintln!("{}: {other:?}", file.display()),
        }
    }
}

/// Premultiplied BGRA over an opaque colour.
fn blend(under: Color, over: &[u8; 4], k: f32) -> Color {
    let [b, g, r, a] = over.map(|v| v as f32 / 255.0 * k);
    Color { r: under.r * (1.0 - a) + r, g: under.g * (1.0 - a) + g, b: under.b * (1.0 - a) + b, a: 1.0 }
}

/// The whole state as a picture.
fn draw(gfx: &Gfx, s: &mut State, ground: Ground) -> Canvas {
    let scene: Scene = s.scene();
    let wide = s.side.is_some();
    let w = view::W + if wide { view::SIDE } else { 0.0 };
    let mut c = Canvas::new(gfx, w + 2.0 * AIR, s.h + 2.0 * AIR, s.scale, s.theme.p.dark, ground);
    c.glass(rect(AIR, AIR, w, s.h), view::RADIUS, &s.theme);
    let main = (AIR + if wide && s.left { view::SIDE } else { 0.0 }, AIR);
    let side_at = (main.0 + s.side_x(), main.1);
    let port = |c: &mut Canvas, z: Zone, at: (f32, f32)| {
        let p = scene.port(z);
        let y = s.scroll_of(z).map_or(0.0, |s| s.target());
        c.parts(gfx, scene.parts(z), (at.0 + p.r.x, at.1 + p.r.y), Some((p, y)));
        // The scroll bar.
        if let Some((top, len)) = s.scroll_of(z).and_then(|s| s.thumb(y, p.r.h - 8.0)) {
            let mut bar = Part { size: (view::BAR_W, len), at: (p.r.right() + view::BAR_GAP, p.r.y + 4.0 + top), ..view::glow(&s.theme, Act::Back, rect(0.0, 0.0, view::BAR_W, len), 1.5) };
            bar.ops = vec![view::Op::Fill(rect(0.0, 0.0, view::BAR_W, len), 1.5, view::bar_color(&s.theme))];
            c.parts(gfx, &[bar], at, None);
        }
    };
    let (outer, inner) = if s.page == crate::state::Page::Main { (Zone::Main, Zone::List) } else { (Zone::Page, Zone::Form) };
    c.parts(gfx, scene.parts(outer), main, None);
    port(&mut c, inner, main);
    if s.page == crate::state::Page::Main {
        c.parts(gfx, scene.parts(Zone::Over), main, None);
    }
    if wide {
        c.parts(gfx, scene.parts(Zone::Side), side_at, None);
        port(&mut c, Zone::Doc, side_at);
    }
    if let Some((z, r)) = scene.caret {
        let y = s.scroll_of(z).map_or(0.0, |s| -s.target() + scene.port(z).r.y);
        let mut caret = view::glow(&s.theme, Act::Back, rect(r.x, r.y + y, 1.25, r.h), 0.0);
        caret.at.0 += if z == Zone::Form { view::PAD } else { 0.0 };
        caret.ops = vec![view::Op::Fill(rect(0.0, 0.0, 1.25, r.h), 0.0, s.theme.p.accent)];
        c.parts(gfx, &[caret], main, None);
    }
    c
}

fn select(s: &mut State, kind: Kind, nth: usize) {
    let i = (0..s.list.len()).filter(|i| s.item(*i).is_some_and(|x| x.kind == kind && !x.pinned)).nth(nth);
    if let Some(i) = i {
        s.choose_at(i);
    }
}
fn press(s: &mut State, keys: &[(u16, bool)]) {
    for (vk, ctrl) in keys {
        let scene = s.scene();
        s.key(*vk, Mods { ctrl: *ctrl, ..Default::default() }, &scene);
    }
}
/// Where a glyph is in the grid.
fn cell(s: &State, text: &str) -> u32 {
    let set = s.board.set().expect("an area with a grid");
    let i = s.glyphs.have(set).and_then(|t| t.table.find(text)).map(|f| f.0);
    s.panel().and_then(|p| p.grid.cells.iter().rposition(|c| Some(c.i) == i)).unwrap_or(0) as u32
}
fn pick(s: &mut State, texts: &[&str]) {
    for t in texts {
        let act = Act::Glyph(cell(s, t));
        s.act(act, Mods { shift: true, ..Default::default() });
    }
}
const RIGHT: (u16, bool) = (0x27, false);
const DOWN: (u16, bool) = (0x28, false);
const TAB: (u16, bool) = (0x09, false);

type Setup = fn(&mut State);
const VIEWS: &[(&str, Setup)] = &[
    ("list", |_| {}),
    ("list-hover", |s| {
        let id = s.item(4).map(|i| i.id).unwrap_or_default();
        s.point_at(Act::Row(id));
    }),
    ("list-numbers", |s| s.numbers = true),
    ("list-scrolled", |s| (0..11).for_each(|_| press(s, &[DOWN]))),
    ("search", |s| s.insert("rust le")),
    ("search-long", |s| {
        s.insert("eine ziemlich lange Suche, die nicht mehr ins Feld passt Straße");
        s.query.go(crate::edit::Step::WordLeft, true);
    }),
    ("nothing-found", |s| s.insert("xyzzy")),
    ("filter-images", |s| {
        s.act(Act::Filter(Filter::Images), Mods::default());
    }),
    ("preview-link", |s| {
        select(s, Kind::Link, 0);
        press(s, &[RIGHT]);
    }),
    ("preview-link-long", |s| {
        select(s, Kind::Link, 1);
        press(s, &[RIGHT]);
    }),
    ("preview-text", |s| {
        select(s, Kind::Text, 0);
        press(s, &[RIGHT]);
    }),
    ("preview-code", |s| {
        select(s, Kind::Code, 0);
        press(s, &[RIGHT]);
    }),
    ("preview-color", |s| {
        select(s, Kind::Color, 0);
        press(s, &[RIGHT]);
        s.act(Act::Value(1), Mods::default());
    }),
    ("preview-color-alpha", |s| {
        select(s, Kind::Color, 1);
        press(s, &[RIGHT]);
    }),
    ("preview-image", |s| {
        select(s, Kind::Image, 0);
        press(s, &[RIGHT]);
    }),
    ("preview-files", |s| {
        select(s, Kind::Files, 0);
        press(s, &[RIGHT]);
    }),
    ("preview-focus-left", |s| {
        s.left = true;
        select(s, Kind::Link, 0);
        press(s, &[RIGHT, RIGHT, RIGHT]);
    }),
    ("settings", |s| s.open_settings()),
    ("settings-end", |s| {
        s.set.excluded = vec!["keepass.exe".into(), "bitwarden.exe".into()];
        s.open_settings();
        press(s, &[(0x23, false)]);
    }),
    ("settings-clear", |s| {
        s.open_settings();
        s.set.limits.items = 5;
        press(s, &[TAB, TAB, DOWN, DOWN, DOWN, DOWN, DOWN, DOWN, DOWN]);
        s.act(Act::Clear, Mods::default());
        press(s, &[TAB, TAB]);
    }),
    ("paused", |s| s.set.paused = true),
    ("emoji", |s| s.switch(Board::Emoji)),
    ("emoji-people", |s| {
        s.set.skin = 2;
        s.switch(Board::Emoji);
        s.go_to_tab(2);
        press(s, &[DOWN, DOWN, RIGHT]);
    }),
    ("emoji-search", |s| {
        s.switch(Board::Emoji);
        s.insert("herz");
        press(s, &[DOWN, RIGHT]);
    }),
    ("emoji-tones", |s| {
        s.switch(Board::Emoji);
        s.go_to_tab(2);
        let n = cell(s, "👋");
        press(s, &[DOWN, DOWN]);
        s.menu(Some(n + 21));
        press(s, &[RIGHT, RIGHT, RIGHT]);
    }),
    ("emoji-skin", |s| {
        s.switch(Board::Emoji);
        s.act(Act::Skin, Mods::default());
    }),
    ("emoji-picked", |s| {
        s.switch(Board::Emoji);
        pick(s, &["🎉", "🥳", "🎂", "❤️"]);
        s.switch(Board::Kaomoji);
        pick(s, &[r"¯\_(ツ)_/¯"]);
        s.switch(Board::Emoji);
    }),
    ("emoji-nothing", |s| {
        s.switch(Board::Emoji);
        s.insert("xyzzy");
    }),
    ("kaomoji", |s| s.switch(Board::Kaomoji)),
    ("kaomoji-search", |s| {
        s.switch(Board::Kaomoji);
        s.insert("tisch");
    }),
    ("kaomoji-angry", |s| {
        s.switch(Board::Kaomoji);
        s.go_to_tab(5);
    }),
    ("symbols", |s| s.switch(Board::Symbols)),
    ("symbols-spaces", |s| {
        s.switch(Board::Symbols);
        let n = cell(s, "\u{202f}");
        press(s, &[(0x24, false)]);
        for _ in 0..n {
            press(s, &[RIGHT]);
        }
    }),
    ("symbols-search", |s| {
        s.switch(Board::Symbols);
        s.insert("strich");
    }),
];

/// PROBE: awkward things.
fn odd(gfx: &Rc<Gfx>, dir: &Path, only: &str) {
    use klippy_core::{Capture, Content};
    let _ = std::fs::create_dir_all(dir);
    let home = std::env::temp_dir().join(format!("klippy-odd-{}", std::process::id()));
    let text = |s: String| Content::Text { text: s, html: None, rtf: None };
    let png = |w: u32, h: u32| Content::Image { png: pic::encode(&(0..w * h).flat_map(|i| [(i % w * 255 / w) as u8, (i / w * 255 / h) as u8, 200, 255]).collect::<Vec<u8>>(), w, h).unwrap(), w, h };
    let things: Vec<(&str, Content)> = vec![
        ("jwt", text(format!("Token: {} und weiter", "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9".repeat(8)))),
        ("rtl", text("שלום עולם, זהו טקסט ארוך בעברית עם English באמצע.\nمرحبا بالعالم، هذا نص عربي طويل مع 123 أرقام و English في الوسط ونص إضافي.".into())),
        ("zalgo", text(format!("Z{0}a{0}l{0}g{0}o{0} normaler Text\nzweite Zeile", "\u{301}\u{302}\u{310}\u{316}\u{332}\u{353}\u{36b}\u{35c}".repeat(4)))),
        ("ctrl", text("\u{1b}[31mrot\u{1b}[0m \u{7}\u{8}\u{1} ende\nzwei\u{b}drei\u{c}vier".into())),
        ("cr", text("eins\rzwei\rdrei\r".repeat(400))),
        ("longlink", text(format!("https://www.example.com/{}?token={}", "WWWWMMMM%20".repeat(12), "a1b2c3d4e5f6".repeat(30)))),
        ("wide", png(20_000, 3)),
        ("tall", png(3, 20_000)),
        ("dot", png(1, 1)),
        ("strip", png(3000, 400)),
        ("files", Content::Files((0..40).map(|i| std::path::PathBuf::from(format!(r"C:\Users\ada\Documents\Ein sehr langer Ordnername ohne Ende\noch einer\Datei Nummer {i} mit einem wirklich langen Namen, der nicht passt.docx"))).collect())),
        ("dir", Content::Files(vec![r"C:\".into(), r"\\server\share\x.txt".into()])),
        ("cyr", text("Съешь же ещё этих мягких французских булок, да выпей чаю. ".repeat(500))),
        ("emoji", text("👩🏽‍💻👨‍👩‍👧‍👦🏳️‍🌈 Emoji im Text 😀 und danach".into())),
    ];
    let accents = [("violet", 0x8b7cf8), ("yellow", 0xffff00), ("black", 0), ("white", 0xffffff), ("grey", 0xd0d0d0), ("red", 0xe81123), ("navy", 0x000080)];
    let make = |name: &str, set: &Settings, dark, k: f32, german, accent, transparency: bool| {
        let folder = home.join(name);
        let _ = std::fs::remove_dir_all(&folder);
        let _ = std::fs::create_dir_all(&folder);
        let mut h = History::open(&folder, set.limits).unwrap();
        for (i, (n, c)) in things.iter().enumerate() {
            h.add(Capture { at: crate::state::unix_ms() - 40_000 * i as i64, source: Some(format!("{n}.exe")), content: c.clone() });
        }
        h.flush();
        let look = Look { dark, transparency, animations: true, accent };
        let mut s = State::new(h, set.clone(), Theme::new(look, set, german), gfx.shared.clone(), Images::blocking(), Glyphs::blocking(true), demo::recent());
        s.scale = k;
        s
    };
    let wanted = |n: &str| n.contains(only.trim_start_matches("odd").trim_start_matches('-'));
    let shot = |s: &mut State, name: &str, ground| draw(gfx, s, ground).save(&dir.join(format!("{name}.png")));
    let base = Settings::default();
    // Every thing with its preview.
    for (n, _) in &things {
        let name = format!("thing-{n}");
        if wanted(&name) {
            let mut s = make(&name, &base, true, 1.0, true, 0x8b7cf8, true);
            s.reset();
            let i = (0..s.list.len()).find(|i| s.item(*i).unwrap().source.as_deref() == Some(&format!("{n}.exe"))).unwrap();
            s.choose_at(i);
            press(&mut s, &[RIGHT]);
            // The rest of a long text.
            s.at += std::time::Duration::from_millis(100);
            s.due();
            shot(&mut s, &name, Ground::Wallpaper);
        }
    }
    for (label, k) in [("100", 1.0), ("125", 1.25), ("150", 1.5), ("175", 1.75), ("200", 2.0), ("250", 2.5), ("300", 3.0)] {
        for (view, setup) in [("list", None), ("settings", Some(0)), ("settingsend", Some(1)), ("kao", Some(2)), ("sym", Some(3)), ("emo", Some(4)), ("longquery", Some(5)), ("mark", Some(6)), ("problem", Some(7)), ("picked", Some(8))] {
            let name = format!("scale-{view}-{label}");
            if !wanted(&name) {
                continue;
            }
            let mut set = base.clone();
            set.excluded = (0..3).map(|i| format!("ein-sehr-langer-programmname-der-nicht-passen-kann-{i}.exe")).collect();
            set.limits.items = 123_456;
            set.limits.days = 9999;
            let mut s = make(&name, &set, k != 1.25, k, true, 0x8b7cf8, true);
            s.reset();
            s.shortcut = false;
            match setup {
                None => {}
                Some(0) => s.open_settings(),
                Some(1) => {
                    s.set.win_v = false;
                    s.open_settings();
                    press(&mut s, &[(0x23, false)]);
                }
                Some(2) => s.switch(Board::Kaomoji),
                Some(3) => s.switch(Board::Symbols),
                Some(4) => s.switch(Board::Emoji),
                Some(5) => s.insert(&"lange Suche ".repeat(341)),
                Some(6) => s.insert("im"),
                Some(7) => s.problem = Some("Es steht nicht genug Speicherplatz auf dem Datenträger zur Verfügung. (os error 112)".into()),
                _ => {
                    s.switch(Board::Kaomoji);
                    for i in 0..50 {
                        s.act(Act::Glyph(i), Mods { shift: true, ..Default::default() });
                    }
                }
            }
            shot(&mut s, &name, Ground::Wallpaper);
        }
    }
    for h in [218.0, 280.0, 320.0] {
        for view in ["list", "color", "link", "image", "empty", "emoji", "picked", "tones", "settings"] {
            let name = format!("low-{view}-{h}");
            if !wanted(&name) {
                continue;
            }
            let mut s = make(&name, &base, true, 1.0, true, 0x8b7cf8, true);
            if view == "color" {
                s.history.add(Capture { at: crate::state::unix_ms(), source: None, content: text("#336699".into()) });
            }
            s.reset();
            s.tall = h;
            s.set_height(h);
            match view {
                "color" => press(&mut s, &[RIGHT]),
                "link" => {
                    s.choose_at(5);
                    press(&mut s, &[RIGHT]);
                }
                "image" => {
                    s.choose_at(9);
                    press(&mut s, &[RIGHT]);
                }
                "empty" => s.act(Act::Filter(Filter::Links), Mods::default()).clear(),
                "emoji" => s.switch(Board::Emoji),
                "picked" => {
                    s.switch(Board::Emoji);
                    pick(&mut s, &["🎉", "🥳"]);
                }
                "tones" => {
                    s.switch(Board::Emoji);
                    s.act(Act::Skin, Mods::default());
                }
                "settings" => s.open_settings(),
                _ => {}
            }
            if view == "empty" {
                s.insert("xyzzy");
            }
            shot(&mut s, &name, Ground::Wallpaper);
        }
    }
    for (a, accent) in accents {
        for dark in [true, false] {
            for solid in [true, false] {
                let name = format!("accent-{a}-{}-{}", if dark { "dark" } else { "light" }, if solid { "solid" } else { "live" });
                if !wanted(&name) {
                    continue;
                }
                let mut s = make(&name, &base, dark, 1.0, true, accent, !solid);
                s.reset();
                s.insert("text");
                press(&mut s, &[RIGHT]);
                shot(&mut s, &name, Ground::Page);
                s.reset();
                s.open_settings();
                shot(&mut s, &format!("{name}-settings"), Ground::Page);
            }
        }
    }
    for (l, words) in [("de", &DE), ("en", &EN)] {
        for (i, (a, b)) in [(words.elevated, words.elevated_hint), (words.lost, words.lost_hint), (words.not_copied, words.not_copied_hint), (words.no_shortcut, words.no_shortcut_hint)].into_iter().enumerate() {
            let name = format!("notice-{l}-{i}");
            if wanted(&name) {
                let t = Theme::new(Look { dark: true, transparency: true, animations: true, accent: 0 }, &base, true);
                let part = notice::build(&t, &gfx.shared, icon::SHIELD, a, b);
                let mut c = Canvas::new(gfx, notice::NOTICE_W + 2.0 * AIR, notice::NOTICE_H + 2.0 * AIR, 1.0, true, Ground::Wallpaper);
                c.glass(rect(AIR, AIR, notice::NOTICE_W, notice::NOTICE_H), notice::NOTICE_R, &t);
                c.parts(gfx, &[part], (AIR, AIR), None);
                c.save(&dir.join(format!("{name}.png")));
            }
        }
    }
    let _ = std::fs::remove_dir_all(home);
}

pub fn run(gfx: &Rc<Gfx>, dir: &Path, only: Option<&str>) {
    if let Some(o) = only.filter(|o| o.starts_with("odd")) {
        return odd(gfx, dir, o);
    }
    let _ = std::fs::create_dir_all(dir);
    let home = std::env::temp_dir().join(format!("klippy-render-{}", std::process::id()));
    let look = |dark| Look { dark, transparency: true, animations: true, accent: 0x8b7cf8 };
    let base = Settings::default();
    let make = |name: &str, set: &Settings, dark, k: f32, german, full: bool| {
        let folder = home.join(name);
        let _ = std::fs::create_dir_all(&folder);
        let mut h = History::open(&folder, set.limits).expect("a history in a temporary folder");
        if full {
            demo::fill(&mut h, german);
            h.flush();
        }
        let mut s = State::new(h, set.clone(), Theme::new(look(dark), set, german), gfx.shared.clone(), Images::blocking(), Glyphs::blocking(true), demo::recent());
        s.scale = k;
        s
    };
    let wanted = |name: &str| only.is_none_or(|o| name.contains(o));
    for dark in [true, false] {
        for k in [1.0, 1.5] {
            let tail = format!("{}-{}", if dark { "dark" } else { "light" }, (k * 100.0) as u32);
            let mut s = make(&tail, &base, dark, k, true, true);
            for (name, setup) in VIEWS {
                let name = format!("{name}-{tail}");
                if !wanted(&name) {
                    continue;
                }
                s.set = base.clone();
                s.left = false;
                s.reset();
                setup(&mut s);
                draw(gfx, &mut s, Ground::Wallpaper).save(&dir.join(format!("{name}.png")));
            }
            for (name, en, ground, solid, full) in [("page", false, Ground::Page, false, true), ("solid", false, Ground::Wallpaper, true, true), ("english", true, Ground::Wallpaper, false, true), ("empty", false, Ground::Wallpaper, false, false)] {
                let name = format!("{name}-{tail}");
                if !wanted(&name) {
                    continue;
                }
                let set = Settings { glass: if solid { settings::Glass::Solid } else { settings::Glass::Live }, ..base.clone() };
                let mut s = make(&name, &set, dark, k, !en, full);
                s.reset();
                if name.starts_with("page") {
                    select(&mut s, Kind::Text, 0);
                    press(&mut s, &[RIGHT]);
                }
                draw(gfx, &mut s, ground).save(&dir.join(format!("{name}.png")));
            }
            let name = format!("notice-{tail}");
            if wanted(&name) {
                let t = Theme::new(look(dark), &base, true);
                let words = if k > 1.0 { &EN } else { &DE };
                let part = notice::build(&t, &gfx.shared, icon::SHIELD, words.elevated, words.elevated_hint);
                let mut c = Canvas::new(gfx, notice::NOTICE_W + 2.0 * AIR, notice::NOTICE_H + 2.0 * AIR, k, dark, Ground::Wallpaper);
                c.glass(rect(AIR, AIR, notice::NOTICE_W, notice::NOTICE_H), notice::NOTICE_R, &t);
                c.parts(gfx, &[part], (AIR, AIR), None);
                c.save(&dir.join(format!("{name}.png")));
            }
        }
    }
    let _ = std::fs::remove_dir_all(home);
}
