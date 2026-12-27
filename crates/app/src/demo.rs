//! Invented things that could have been copied, for pictures, tests and trying things out.
use crate::pic;
use crate::state::unix_ms;
use klippy_core::glyphs::{Recent, Set};
use klippy_core::{Capture, Content, History};
use std::path::{Path, PathBuf};
use std::time::Duration;

const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
const DAY: i64 = 24 * HOUR;

const CODE: &str = r#"pub fn place(at: Area, work: Area, k: f32) -> Place {
    let px = |v: f32| (v * k).round();
    let (w, h) = (px(400.0), px(520.0));
    let x = (at.x as f32 - px(28.0)).clamp(left, right - w);
    // Below the caret if it fits, else above.
    let above = bottom - (at.y + at.h) as f32 < h;
    let y = if above { at.y as f32 - h } else { at.y as f32 };
    Place { x, y, w, h, above }
}

#[test]
fn stays_inside() {
    let p = place(caret(1900, 1000), WORK, 1.5);
    assert!(p.x + p.w <= 1920.0 && p.y >= 0.0);
}"#;

const LETTER: &str = "Hallo Ada,

danke für die Unterlagen. Ich habe sie heute Morgen durchgesehen und drei Stellen markiert, an denen die Zahlen nicht zusammenpassen:

1. Die Miete für das zweite Quartal steht einmal mit 4.200 € und einmal mit 4.350 € in der Tabelle.
2. Im Protokoll vom 14. Mai fehlt der Beschluss über die neue Hafenordnung.
3. Die Anschrift des Büros ist noch die alte. Richtig ist: Am Nordkai 12, 24103 Kiel.

Könntest du das bis Donnerstag klären? Dann geht alles zusammen in die Post, und wir sparen uns die zweite Runde mit dem Notar. Am Freitag bin ich unterwegs, aber telefonisch erreichbar.

Für das Treffen am 21. habe ich den kleinen Saal reserviert. Wir haben ihn von 9 bis 13 Uhr, Kaffee ist bestellt. Bring bitte die blaue Mappe mit, die liegt noch bei dir im Regal.

Viele Grüße
Ola";

/// Delete the folder of a demonstration. Whoever paints emoji may still have a file in it open for a moment.
pub fn clean_up(home: &Path) {
    for _ in 0..100 {
        if std::fs::remove_dir_all(home).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// What somebody may have used lately.
pub fn recent() -> Recent {
    let mut r = Recent::default();
    let all = [
        (Set::Emoji, &["🌊", "☕", "👩🏽‍💻", "✨", "🙈", "🎉", "👍", "❤️", "😅", "🚀", "😂"][..]),
        (Set::Kaomoji, &["(•_•) ( •_•)>⌐■-■ (⌐■_■)", "ʕ•ᴥ•ʔ", "(╯°□°)╯︵ ┻━┻", r"¯\_(ツ)_/¯"][..]),
        (Set::Symbols, &["½", "→", "€", "\u{a0}", "…", "–"][..]),
    ];
    for (set, texts) in all {
        texts.iter().for_each(|t| r.note(set, t));
    }
    r
}

/// A picture that looks like something, made of soft light.
fn picture(w: u32, h: u32, kind: u32) -> Vec<u8> {
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    let mix = |a: [f32; 3], b: [f32; 3], t: f32| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t.clamp(0.0, 1.0));
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let aspect = w as f32 / h as f32;
            let c = match kind {
                // A planet with light behind its edge.
                0 => {
                    let d = ((u - 0.5) * aspect).hypot(v - 0.42);
                    let edge = (1.0 - ((d - 0.4) / 0.035).abs()).max(0.0).powi(2) * (0.25 + v);
                    let body = if d < 0.4 { mix([6.0, 8.0, 40.0], [30.0, 60.0, 220.0], (d / 0.4).powi(3) * v * 1.5) } else { mix([4.0, 6.0, 16.0], [70.0, 10.0, 80.0], (u * v * 1.3 - (d - 0.4)).max(0.0)) };
                    mix(body, [214.0, 110.0, 255.0], edge)
                }
                // Hills in the evening.
                1 => {
                    let sky = mix([38.0, 44.0, 96.0], [250.0, 150.0, 96.0], v * 1.6);
                    let sun = (1.0 - ((u - 0.68) * aspect).hypot(v - 0.46) / 0.09).clamp(0.0, 0.14) / 0.14;
                    let hill = |f: f32, a: f32, o: f32| o + a * (u * f).sin() + a * 0.4 * (u * f * 2.3 + 1.0).sin();
                    let mut c = mix(sky, [255.0, 236.0, 190.0], sun);
                    for (f, a, o, col) in [(5.0, 0.05, 0.62, [120.0, 84.0, 120.0]), (7.0, 0.05, 0.74, [70.0, 56.0, 96.0]), (4.0, 0.06, 0.88, [30.0, 28.0, 56.0])] {
                        if v > hill(f, a, o) {
                            c = col;
                        }
                    }
                    c
                }
                // A chart in a window.
                _ => {
                    let bar = (u * 12.0) as i32;
                    let tall = 0.25 + 0.5 * ((bar * 37 % 11) as f32 / 11.0);
                    let inside = (1..11).contains(&bar) && (0.18..0.82).contains(&(u * 12.0).fract()) && v < 0.88 && v > 0.88 - tall;
                    let line = v > 0.12 && v < 0.89 && (v * 8.0).fract() < 0.012;
                    if v < 0.07 { [226.0, 228.0, 236.0] } else if inside { mix([110.0, 92.0, 246.0], [86.0, 170.0, 255.0], 1.0 - v) } else if line { [224.0, 226.0, 232.0] } else { [250.0, 250.0, 252.0] }
                }
            };
            px.extend([c[2] as u8, c[1] as u8, c[0] as u8, 255]);
        }
    }
    px
}

fn image(w: u32, h: u32, kind: u32) -> Content {
    Content::Image { png: pic::encode(&picture(w, h, kind), w, h).unwrap_or_default(), w, h }
}
fn text(s: &str) -> Content {
    Content::Text { text: s.into(), html: None, rtf: None }
}

/// The history the pictures show.
pub fn fill(h: &mut History, german: bool) {
    let say = |de: &str, en: &str| text(if german { de } else { en });
    let win = |names: &[&str]| Content::Files(names.iter().map(|n| PathBuf::from(r"C:\Windows").join(n)).collect());
    let now = unix_ms();
    let things: Vec<(i64, &str, Content)> = vec![
        (0, "msedge.exe", text("https://www.rust-lang.org/learn/get-started")),
        (2 * MIN, "explorer.exe", win(&["notepad.exe", "win.ini", "System32", "explorer.exe", "regedit.exe"])),
        (3 * MIN, "outlook.exe", text(LETTER)),
        (6 * MIN, "figma.exe", text("#2f7cf6")),
        (9 * MIN, "snippingtool.exe", image(1920, 1200, 0)),
        (14 * MIN, "code.exe", text(CODE)),
        (31 * MIN, "photos.exe", image(1600, 1000, 1)),
        (52 * MIN, "windowsterminal.exe", text("cargo build --release --target x86_64-pc-windows-msvc && ./target/release/klippy --bench")),
        (HOUR + 5 * MIN, "excel.exe", image(1200, 900, 2)),
        (2 * HOUR, "msedge.exe", text("https://learn.microsoft.com/de-de/windows/win32/api/winuser/nf-winuser-setwindowshookexw?view=windows&tabs=remarks#low-level-keyboard-hooks")),
        (3 * HOUR, "teams.exe", say("Der Raum ist ab 14 Uhr frei, der Beamer steht schon.", "The room is free from 2 pm, the projector is set up already.")),
        (4 * HOUR, "figma.exe", text("rgba(139, 124, 248, 0.5)")),
        (5 * HOUR, "excel.exe", text("DE89 3704 0044 0532 0130 00")),
        (DAY, "outlook.exe", say("Donaudampfschifffahrtsgesellschaftskapitänsmützenabzeichen", "A rather long title that does not fit into one line of the list and has to end with dots")),
        (DAY + HOUR, "msedge.exe", text("https://github.com/rust-lang/rust/issues/42")),
        (2 * DAY, "explorer.exe", win(&["win.ini"])),
        (3 * DAY, "code.exe", text("SELECT id, title FROM items WHERE pinned = 1 ORDER BY at DESC;")),
    ];
    let old = things.into_iter().rev();
    for (ago, source, content) in old {
        h.add(Capture { at: now - ago, source: Some(source.into()), content });
    }
    for (ago, content) in [(5 * DAY, say("Mit freundlichen Grüßen\nAda Nowak", "Kind regards,\nAda Nowak")), (4 * DAY, say("Treffpunkt Nordeingang, 13:00", "Meet at the north entrance, 13:00"))] {
        if let Some(id) = h.add(Capture { at: now - ago, source: Some("notepad.exe".into()), content }) {
            h.pin(id, true);
        }
    }
}

/// So many texts that scrolling and searching have something to do.
pub fn fill_up(h: &mut History, n: usize) {
    const WORDS: [&str; 24] = ["Hafen", "Rechnung", "blue", "Montag", "release", "Notiz", "Kaffee", "window", "Bericht", "Angebot", "render", "Zeile", "Projekt", "clipboard", "Termin", "Entwurf", "Adresse", "north", "Lieferung", "version", "Vertrag", "Straße", "update", "Ordner"];
    let now = unix_ms();
    let mut seed = 7u32;
    let mut next = |n: usize| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) as usize % n
    };
    for i in 0..n {
        let len = if next(5) == 0 { 60 + next(240) } else { 3 + next(9) };
        let words: Vec<&str> = (0..len).map(|_| WORDS[next(WORDS.len())]).collect();
        let s = match next(8) {
            0 => format!("https://www.example.org/{}/{i}", words[..2].join("/").to_lowercase()),
            _ => format!("{} {i}", words.join(" ")),
        };
        h.add(Capture { at: now - 6 * DAY - (n - i) as i64 * 11 * MIN, source: Some(["code.exe", "msedge.exe", "outlook.exe"][next(3)].into()), content: text(&s) });
    }
}
