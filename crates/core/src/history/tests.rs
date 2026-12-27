use super::*;
use crate::testing::TempDir;
use rusqlite::Connection;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

const NOW: i64 = 1_772_805_600_000;

fn open(dir: &TempDir) -> History {
    open_with(dir, Limits::default())
}
fn open_with(dir: &TempDir, limits: Limits) -> History {
    History::open(&dir.0, limits).unwrap()
}
fn text(s: &str) -> Content {
    Content::Text { text: s.into(), html: None, rtf: None }
}
fn html(s: &str, html: &str) -> Content {
    Content::Text { text: s.into(), html: Some(html.into()), rtf: None }
}
fn image(seed: u8, len: usize) -> Content {
    Content::Image { png: (0..len).map(|i| (i as u8).wrapping_mul(31) ^ seed).collect(), w: 640, h: 480 }
}
fn capture(at: i64, content: Content) -> Capture {
    Capture { at, source: Some("notepad.exe".into()), content }
}
fn add(h: &mut History, at: i64, s: &str) -> ItemId {
    h.add(capture(at, text(s))).unwrap()
}
fn previews(h: &History) -> Vec<&str> {
    h.items().iter().map(|i| &*i.preview).collect()
}
fn found<'a>(h: &'a History, query: &str, filter: Filter) -> Vec<&'a str> {
    h.search(query, filter).into_iter().map(|i| &*h.items()[i as usize].preview).collect()
}
fn names(dir: &TempDir) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(&dir.0).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}
/// Whether the bytes are anywhere in the folder, whatever the file.
fn on_disk(dir: &TempDir, needle: &str) -> bool {
    let mut folders = vec![dir.0.clone()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if fs::read(&path).unwrap_or_default().windows(needle.len()).any(|w| w == needle.as_bytes()) {
                return true;
            }
        }
    }
    false
}
/// Another program that has the database locked for writing.
fn blocker(dir: &TempDir) -> Connection {
    let db = Connection::open(dir.0.join("history.db")).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    db
}

#[test]
fn everything_survives_a_restart() {
    let dir = TempDir::new();
    let long = "Ä😀ß\r\n".repeat(SEARCH_CHARS);
    let paths = vec![PathBuf::from(r"C:\Bilder\Müller 😀.png"), PathBuf::from(r"D:\"), PathBuf::from(r"\\server\share\b.txt")];
    let contents = [
        text("kurz"),
        Content::Text { text: long.clone(), html: Some(vec![0, 255, 1]), rtf: Some(b"{\\rtf1}".to_vec()) },
        html("formatiert", "<b>formatiert</b>"),
        text("mit\0Null"),
        image(1, 100_000),
        Content::Files(paths.clone()),
    ];
    let mut h = open(&dir);
    let ids: Vec<_> = contents.iter().zip(NOW..).map(|(c, at)| h.add(capture(at, c.clone())).unwrap()).collect();
    h.pin(ids[2], true);
    h.pin(ids[0], true);
    h.touch(ids[1], NOW + 100);
    let before = h.items().to_vec();
    assert_eq!(before.iter().map(|i| i.id).collect::<Vec<_>>(), [ids[0], ids[2], ids[1], ids[5], ids[4], ids[3]]);
    drop(h);
    assert_eq!(names(&dir), ["history.db", "images"], "closing folds the log into the database");

    let h = open(&dir);
    assert_eq!(h.items(), before);
    for (id, content) in ids.iter().zip(&contents) {
        assert!(h.pending(*id).is_none());
        assert_eq!(h.content(*id).unwrap(), *content);
    }
    let item = h.get(ids[1]).unwrap();
    assert_eq!((item.count as usize, item.preview.chars().count()), (SEARCH_CHARS * 5, 2_000));
    assert!(long.starts_with(&*item.preview));
    let item = h.get(ids[5]).unwrap();
    assert_eq!((&*item.preview, item.count, item.path.as_ref()), ("Müller 😀.png\nD:\\\nb.txt", 3, Some(&paths[0])));
    let item = h.get(ids[4]).unwrap();
    assert_eq!((&*item.preview, item.count, item.size), ("", 0, (640, 480)));
    assert_eq!(fs::read(item.path.as_ref().unwrap()).unwrap().len(), 100_000);
}

#[cfg(windows)]
#[test]
fn file_names_that_are_not_unicode() {
    use std::os::windows::ffi::OsStringExt;
    let dir = TempDir::new();
    let odd = Content::Files(vec![PathBuf::from(std::ffi::OsString::from_wide(&[0x43, 0x3a, 0x5c, 0xd800, 0x41]))]);
    let id = open(&dir).add(capture(NOW, odd.clone())).unwrap();
    assert_eq!(open(&dir).content(id).unwrap(), odd);
}

#[test]
fn nothing_waits_for_the_disk() {
    let dir = TempDir::new();
    let mut h = open(&dir);
    let old = add(&mut h, NOW, "vorher");
    h.flush();
    assert_eq!(h.last_error(), None);

    let lock = blocker(&dir);
    let start = Instant::now();
    let a = add(&mut h, NOW + 1, "neu");
    let b = h.add(capture(NOW + 2, image(3, 50_000))).unwrap();
    let c = h.add(capture(NOW + 3, html("neu", "<i>neu</i>"))).unwrap();
    h.pin(old, true);
    let gone = add(&mut h, NOW + 4, "gleich wieder weg");
    h.remove(gone);
    assert_eq!(a, c);
    assert_eq!(h.content(a).unwrap(), html("neu", "<i>neu</i>"));
    assert_eq!(h.content(b).unwrap(), image(3, 50_000));
    assert_eq!(h.content(old).unwrap(), text("vorher"), "reading works while somebody writes");
    assert!(h.content(gone).is_err());
    assert!(start.elapsed().as_millis() < 200, "{:?}", start.elapsed());
    assert!(h.pending(b).is_some());
    h.flush();
    assert!(h.last_error().is_some(), "still locked");
    let before = h.items().to_vec();

    lock.execute_batch("ROLLBACK").unwrap();
    while h.last_error().is_some() {
        assert!(start.elapsed().as_secs() < 20, "not tried again without being asked");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(h.pending(a).is_none() && h.pending(b).is_none());
    assert_eq!(h.content(a).unwrap(), html("neu", "<i>neu</i>"));
    drop(h);
    assert_eq!(open(&dir).items(), before);
}

#[test]
fn a_job_that_can_never_be_written_takes_no_others_with_it() {
    let dir = TempDir::new();
    let mut h = open(&dir);
    add(&mut h, NOW, "a");
    h.flush();
    let db = Connection::open(dir.0.join("history.db")).unwrap();
    db.execute_batch("CREATE TRIGGER t BEFORE INSERT ON clips WHEN new.head = 'b' BEGIN SELECT raise(ABORT, 'no'); END").unwrap();
    drop(db);
    let lock = blocker(&dir);
    let b = add(&mut h, NOW + 1, "b");
    add(&mut h, NOW + 2, "c");
    lock.execute_batch("ROLLBACK").unwrap();
    h.flush();
    assert_eq!(h.content(b).unwrap(), text("b"), "still there for this session");
    drop(h);
    assert_eq!(previews(&open(&dir)), ["c", "a"]);
}

#[test]
fn the_same_again_moves_up_and_keeps_its_pin() {
    let dir = TempDir::new();
    let mut h = open(&dir);
    let a = add(&mut h, NOW, "a");
    let b = add(&mut h, NOW + 1, "b");
    let c = add(&mut h, NOW + 2, "c");
    assert_eq!(h.add(Capture { at: NOW + 3, source: Some("code.exe".into()), content: text("a") }), Some(a));
    assert_eq!(previews(&h), ["a", "c", "b"]);
    assert_eq!((h.items()[0].at, h.items()[0].source.as_deref()), (NOW + 3, Some("code.exe")));
    h.pin(b, true);
    h.pin(c, true);
    assert_eq!(add(&mut h, NOW + 4, "b"), b);
    assert_eq!(previews(&h), ["b", "c", "a"]);
    assert!(h.items()[0].pinned);
    // The clock was set back: still to the top.
    let d = add(&mut h, NOW + 5, "d");
    assert_eq!(add(&mut h, NOW - 999, "a"), a);
    assert_eq!(h.items().iter().map(|i| i.id).collect::<Vec<_>>(), [b, c, a, d]);

    let i = h.add(capture(NOW + 6, image(1, 999))).unwrap();
    assert_ne!(h.add(capture(NOW + 7, image(2, 999))), Some(i));
    assert_eq!(h.add(capture(NOW + 8, image(1, 999))), Some(i));
    let files = |names: &[&str]| Content::Files(names.iter().map(PathBuf::from).collect());
    let f = h.add(capture(NOW + 9, files(&["x/a", "x/b"]))).unwrap();
    assert_ne!(h.add(capture(NOW + 9, files(&["y/a", "x/b"]))), Some(f));
    assert_eq!(h.add(capture(NOW + 9, files(&["x/a", "x/b"]))), Some(f));
    for differs in ["a ", "A", "a\n"] {
        assert_ne!(add(&mut h, NOW + 10, differs), a);
    }
    let before = h.items().to_vec();
    drop(h);
    let mut h = open(&dir);
    assert_eq!(h.items(), before);
    assert_eq!(add(&mut h, NOW + 11, "a"), a, "known from before the restart");
}

#[test]
fn the_newest_formatting_wins() {
    let dir = TempDir::new();
    let mut h = open(&dir);
    let long = "wort ".repeat(3_000);
    for reopen in [false, true] {
        for content in [html(&long, "<b>1</b>"), html(&long, "<b>2</b>"), text(&long), html(&long, "<b>3</b>")] {
            let id = h.add(capture(NOW, content.clone())).unwrap();
            if reopen {
                drop(h);
                h = open(&dir);
            }
            assert_eq!(h.content(id).unwrap(), content);
            h.flush();
            assert_eq!(h.content(id).unwrap(), content);
            assert_eq!(h.items().len(), 1);
        }
    }
}

/// Equal hashes alone must not make two texts the same.
#[test]
fn a_hash_collision_is_not_a_duplicate() {
    let dir = TempDir::new();
    let mut h = open(&dir);
    let a = add(&mut h, NOW, "a");
    h.extras[0].hash = content_hash(&text("b"));
    let b = add(&mut h, NOW + 1, "b");
    assert_ne!(a, b);
    assert_eq!(previews(&h), ["b", "a"]);
}

#[test]
fn nothing_worth_keeping() {
    let dir = TempDir::new();
    let mut h = open(&dir);
    for content in [text(""), text(" \r\n\t\u{a0}\u{3000}"), html(" ", "<img>"), Content::Files(vec![]), image(0, 0)] {
        assert_eq!(h.add(capture(NOW, content)), None);
    }
    assert!(h.items().is_empty());
}

#[test]
fn order_and_pins() {
    let dir = TempDir::new();
    let mut h = open(&dir);
    let ids: Vec<_> = ["a", "b", "c", "d"].iter().zip(NOW..).map(|(s, at)| add(&mut h, at, s)).collect();
    h.pin(ids[1], true);
    h.pin(ids[0], true);
    h.pin(ids[1], true);
    assert_eq!(previews(&h), ["a", "b", "d", "c"], "pinning twice changes nothing");
    h.touch(ids[1], NOW + 10);
    h.touch(ids[2], NOW + 10);
    assert_eq!(previews(&h), ["b", "a", "c", "d"]);
    h.pin(ids[0], false);
    assert_eq!(previews(&h), ["b", "c", "d", "a"], "back to its place in time");
    add(&mut h, NOW + 1, "older one arriving late");
    assert_eq!(previews(&h), ["b", "c", "d", "older one arriving late", "a"]);
    h.touch(999, NOW);
    h.pin(999, true);
    h.remove(999);
    h.remove(ids[2]);
    h.clear();
    assert_eq!(previews(&h), ["b"]);
    drop(h);
    assert_eq!(previews(&open(&dir)), ["b"]);
}

#[test]
fn limits_leave_pinned_ones_alone() {
    let dir = TempDir::new();
    let mut h = open_with(&dir, Limits { items: 3, days: 10 });
    let old = add(&mut h, NOW - 100 * DAY_MS, "old");
    h.pin(old, true);
    for (i, s) in ["a", "b", "c", "d", "e"].iter().enumerate() {
        add(&mut h, NOW - (10 - i as i64 * 2) * DAY_MS, s);
    }
    assert_eq!(previews(&h), ["old", "e", "d", "c"]);
    assert_eq!(h.add(capture(NOW - 50 * DAY_MS, text("no room"))), None);
    h.prune(NOW + 4 * DAY_MS);
    assert_eq!(previews(&h), ["old", "e", "d", "c"], "ten days old is not over ten days");
    h.prune(NOW + 4 * DAY_MS + 1);
    assert_eq!(previews(&h), ["old", "e", "d"]);
    h.set_limits(Limits { items: 1, days: 10 });
    assert_eq!(h.items().len(), 3);
    h.prune(NOW);
    assert_eq!(previews(&h), ["old", "e"]);
    drop(h);
    assert_eq!(previews(&open_with(&dir, Limits { items: 0, days: 10 })), ["old"]);
    assert_eq!(previews(&open(&dir)), ["old"]);
}

#[test]
fn a_damaged_database_is_set_aside() {
    let content = |dir: &TempDir| {
        let mut h = open(dir);
        for i in 0..200 {
            add(&mut h, NOW + i, &format!("{i} {}", "text ".repeat(400)));
        }
        h.add(capture(NOW + 999, image(1, 5_000))).unwrap();
    };
    type Damage<'a> = (&'a str, &'a dyn Fn(&Path));
    let damage: [Damage; 6] = [
        ("garbage", &|db| fs::write(db, "this is not a database, it only looks like one".repeat(100)).unwrap()),
        ("truncated", &|db| fs::OpenOptions::new().write(true).open(db).unwrap().set_len(20_000).unwrap()),
        ("overwritten inside", &|db| {
            let mut bytes = fs::read(db).unwrap();
            bytes[4_096..].iter_mut().for_each(|b| *b = 0xa5);
            fs::write(db, bytes).unwrap();
        }),
        ("another table layout", &|db| {
            Connection::open(db).unwrap().execute_batch("ALTER TABLE clips RENAME COLUMN head TO x").unwrap()
        }),
        ("a foreign database", &|db| {
            fs::remove_file(db).unwrap();
            Connection::open(db).unwrap().execute_batch("CREATE TABLE other(x)").unwrap();
        }),
        ("wrong type", &|db| {
            let sql = "ALTER TABLE clips RENAME TO c; CREATE TABLE clips AS SELECT * FROM c; UPDATE clips SET at = 'x'";
            Connection::open(db).unwrap().execute_batch(sql).unwrap();
        }),
    ];
    for (what, damage) in damage {
        let dir = TempDir::new();
        content(&dir);
        damage(&dir.0.join("history.db"));
        let broken = fs::read(dir.0.join("history.db")).unwrap();
        for round in 0..2 {
            let mut h = open(&dir);
            assert_eq!(h.items().len(), round, "{what}");
            add(&mut h, NOW, "new");
        }
        let names = names(&dir);
        let aside = names.iter().find(|n| n.starts_with("history.damaged-2") && n.ends_with(".db")).expect(what);
        assert!(fs::read(dir.0.join(aside)).unwrap() == broken, "{what}: not kept as it was");
        let images = names.iter().find(|n| n.starts_with("images.damaged-2")).expect(what);
        assert_eq!(fs::read_dir(dir.0.join(images)).unwrap().count(), 1, "{what}: its images too");
        assert_eq!(names.len(), 4, "{what}: {names:?}");
    }
}

/// The start only reads the list. Damage further back shows when something is read or written there.
#[test]
fn damage_noticed_later_is_dealt_with_at_the_next_start() {
    let dir = TempDir::new();
    let mut h = open(&dir);
    let a = add(&mut h, NOW, &"x".repeat(500_000));
    drop(h);
    let db = dir.0.join("history.db");
    let mut bytes = fs::read(&db).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle..middle + 100_000].fill(0xee);
    fs::write(&db, bytes).unwrap();

    let h = open(&dir);
    assert_eq!(h.items().len(), 1);
    assert!(h.content(a).is_err());
    drop(h);
    assert!(open(&dir).items().is_empty());
    let names = names(&dir);
    assert!(names.iter().any(|n| n.starts_with("history.damaged-2")), "{names:?}");
    assert!(!names.iter().any(|n| n.contains("suspect")), "{names:?}");
}

#[test]
fn a_database_from_the_future_is_set_aside() {
    let dir = TempDir::new();
    add(&mut open(&dir), NOW, "a");
    Connection::open(dir.0.join("history.db")).unwrap().execute_batch("PRAGMA user_version = 2").unwrap();
    assert!(open(&dir).items().is_empty());
    assert!(names(&dir).iter().any(|n| n.starts_with("history.newer-2")));
}

#[test]
fn a_locked_database_is_an_error_and_not_damage() {
    let dir = TempDir::new();
    drop(open(&dir));
    let db = Connection::open(dir.0.join("history.db")).unwrap();
    db.execute_batch("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE").unwrap();
    assert!(History::open(&dir.0, Limits::default()).is_err());
    drop(db);
    assert_eq!(names(&dir), ["history.db", "images"]);
}

/// Copies the folder while everything is open, which is what a killed process leaves behind.
#[test]
fn a_crash_loses_nothing_that_was_flushed() {
    let (dir, copy) = (TempDir::new(), TempDir::new());
    let mut h = open(&dir);
    let a = add(&mut h, NOW, "a");
    let i = h.add(capture(NOW + 1, image(1, 5_000))).unwrap();
    h.flush();
    fs::create_dir_all(copy.0.join("images")).unwrap();
    for name in ["history.db", "history.db-wal", "images/2.png"] {
        fs::copy(dir.0.join(name), copy.0.join(name)).unwrap();
    }
    assert!(fs::metadata(copy.0.join("history.db-wal")).unwrap().len() > 0);
    // What the crash interrupted: a file without a row, one half written, and the end of the log missing.
    fs::write(copy.0.join("images/3.png"), "x").unwrap();
    fs::write(copy.0.join("images/4.tmp"), "x").unwrap();
    fs::write(copy.0.join("images/holiday.png"), "not ours").unwrap();
    let mut log = fs::read(copy.0.join("history.db-wal")).unwrap();
    log.extend([7; 3_000]);
    fs::write(copy.0.join("history.db-wal"), log).unwrap();

    let after = open(&copy);
    assert_eq!(after.items(), {
        let mut items = h.items().to_vec();
        items[0].path = Some(copy.0.join("images").join("2.png"));
        items
    });
    assert_eq!(after.content(a).unwrap(), text("a"));
    assert_eq!(after.content(i).unwrap(), image(1, 5_000));
    after.flush();
    let mut left: Vec<_> = fs::read_dir(copy.0.join("images")).unwrap().map(|e| e.unwrap().file_name()).collect();
    left.sort();
    assert_eq!(left, ["2.png", "holiday.png"]);
}

#[test]
fn an_image_without_its_file_is_dropped() {
    let dir = TempDir::new();
    let mut h = open(&dir);
    add(&mut h, NOW, "a");
    let i = h.add(capture(NOW + 1, image(1, 5_000))).unwrap();
    let path = h.get(i).unwrap().path.clone().unwrap();
    drop(h);
    fs::remove_file(path).unwrap();
    assert_eq!(previews(&open(&dir)), ["a"]);
    let rows: i64 =
        Connection::open(dir.0.join("history.db")).unwrap().query_row("SELECT count(*) FROM clips", [], |r| r.get(0)).unwrap();
    assert_eq!(rows, 1);
}

#[test]
fn removed_clips_are_gone_from_the_disk() {
    let dir = TempDir::new();
    let mut h = open(&dir);
    for i in 0..50 {
        add(&mut h, NOW + i, &format!("Nachbar {i} {}", "x".repeat(i as usize * 40)));
    }
    let secret = |n: usize| {
        let filler = "lorem ipsum ".repeat(n);
        Content::Text {
            text: format!("GEHEIM-1 {filler} GEHEIM-2"),
            html: Some(format!("{filler} GEHEIM-3").into()),
            rtf: Some(b"GEHEIM-4".to_vec()),
        }
    };
    let short = h.add(capture(NOW + 60, secret(1))).unwrap();
    let long = h.add(capture(NOW + 61, secret(5_000))).unwrap();
    let picture = h.add(capture(NOW + 62, Content::Image { png: b"GEHEIM-5".to_vec(), w: 1, h: 1 })).unwrap();
    let files = h.add(capture(NOW + 63, Content::Files(vec!["C:/GEHEIM-6.txt".into()]))).unwrap();
    h.flush();
    assert!((1..=6).all(|n| on_disk(&dir, &format!("GEHEIM-{n}"))));
    for id in [short, long, picture, files] {
        h.content(id).unwrap();
        h.remove(id);
    }
    h.flush();
    assert!(!on_disk(&dir, "GEHEIM"), "while running");
    assert!(on_disk(&dir, "Nachbar 49"));
    h.clear();
    h.flush();
    assert!(!on_disk(&dir, "Nachbar"));
    drop(h);
    assert!(!on_disk(&dir, "GEHEIM") && !on_disk(&dir, "Nachbar"));
}

#[test]
fn the_file_shrinks_again() {
    let dir = TempDir::new();
    let mut h = open(&dir);
    for i in 0..20 {
        add(&mut h, NOW, &format!("{i}{}", "x".repeat(1 << 20)));
    }
    h.flush();
    h.clear();
    h.flush();
    let size: u64 = ["history.db", "history.db-wal"].iter().map(|n| fs::metadata(dir.0.join(n)).unwrap().len()).sum();
    assert!(size < 200_000, "{size}");
}

#[test]
fn search_order_and_filters() {
    let dir = TempDir::new();
    let mut h = open(&dir);
    let deep = format!("{}\n{}nadel", "Heu", "stroh ".repeat(700));
    let items = [
        "Suppennadel",
        "Nadel alt",
        "eine Nadel",
        "Nadel neu",
        &deep,
        "https://nadel.de",
        "#abcdef",
        "let nadel = 1;",
        "anderes",
    ];
    for (s, at) in items.iter().zip(NOW..) {
        add(&mut h, at, s);
    }
    h.add(capture(NOW + 20, image(1, 10))).unwrap();
    h.add(Capture { at: NOW + 21, source: Some("nadel.exe".into()), content: Content::Files(vec!["C:/Nadel/Faden.txt".into()]) })
        .unwrap();

    let deep = &deep[..2_000];
    assert_eq!(
        found(&h, "nadel", Filter::All),
        ["Nadel neu", "Nadel alt", "let nadel = 1;", "https://nadel.de", "eine Nadel", deep, "Suppennadel", "Faden.txt"]
    );
    assert_eq!(found(&h, "nadel", Filter::Links), ["https://nadel.de"]);
    assert_eq!(found(&h, "faden", Filter::Files), ["Faden.txt"]);
    assert_eq!(found(&h, "notepad", Filter::Images), [""]);
    assert_eq!(found(&h, "", Filter::Text).len(), 8);
    assert_eq!(found(&h, " \t ", Filter::Text), found(&h, "", Filter::Text));
    assert_eq!(h.search("", Filter::All), (0..11).collect::<Vec<u32>>());
    assert!(found(&h, "gibt es nicht", Filter::All).is_empty());
    h.pin(h.items()[10].id, true);
    assert_eq!(found(&h, "nadel", Filter::Text).last(), Some(&"Suppennadel"), "a pin does not beat a better match");
}

/// Files without a row are cleared away at the start. A new image must not get the name of one that is still waiting for that.
#[test]
fn a_new_image_is_not_taken_for_one_left_over() {
    let dir = TempDir::new();
    add(&mut open(&dir), NOW, "a");
    fs::write(dir.0.join("images/2.png"), "left over by a crash").unwrap();
    let lock = blocker(&dir);
    let mut h = open(&dir);
    let i = h.add(capture(NOW + 1, image(1, 5_000))).unwrap();
    h.flush();
    lock.execute_batch("ROLLBACK").unwrap();
    h.flush();
    assert_eq!((h.last_error(), h.content(i).unwrap()), (None, image(1, 5_000)));
    drop(h);
    let h = open(&dir);
    assert_eq!(h.items().len(), 2);
    assert_eq!(h.content(i).unwrap(), image(1, 5_000));
    h.flush();
    assert_eq!(fs::read_dir(dir.0.join("images")).unwrap().count(), 1, "the other one is gone");
}

/// Like a picture that is too large for what is left of the disk.
#[test]
fn an_image_that_cannot_be_written_holds_nothing_else_up() {
    let dir = TempDir::new();
    let mut h = open(&dir);
    let a = add(&mut h, NOW, "GEHEIM-1");
    h.flush();
    fs::create_dir(dir.0.join("images/2.tmp")).unwrap();
    let i = h.add(capture(NOW + 1, image(1, 5_000))).unwrap();
    h.flush();
    add(&mut h, NOW + 2, "c");
    h.pin(i, true);
    h.remove(a);
    h.flush();
    assert!(h.last_error().is_some() && !on_disk(&dir, "GEHEIM"));
    assert_eq!(h.content(i).unwrap(), image(1, 5_000));
    let db = Connection::open(dir.0.join("history.db")).unwrap();
    let written = || db.query_row("SELECT group_concat(head) FROM clips", [], |r| r.get::<_, String>(0)).unwrap();
    assert_eq!(written(), "c");

    fs::remove_dir(dir.0.join("images/2.tmp")).unwrap();
    h.flush();
    assert_eq!(h.last_error(), None);
    let before = h.items().to_vec();
    drop((h, db));
    assert_eq!(open(&dir).items(), before, "and it is written with its pin as soon as that works");
}

#[test]
fn removing_what_could_not_be_written_leaves_nothing() {
    let dir = TempDir::new();
    let mut h = open(&dir);
    // The file can be made, but not get its name.
    fs::create_dir(dir.0.join("images/1.png")).unwrap();
    let i = h.add(capture(NOW, Content::Image { png: b"GEHEIM".to_vec(), w: 1, h: 1 })).unwrap();
    h.flush();
    assert!(h.last_error().is_some());
    assert!(!on_disk(&dir, "GEHEIM"), "half a picture only takes up room");
    h.remove(i);
    h.flush();
    assert_eq!(h.last_error(), None);
}

#[cfg(windows)]
#[test]
fn an_image_open_elsewhere_goes_as_soon_as_it_can() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = TempDir::new();
    let mut h = open(&dir);
    let i = h.add(capture(NOW, image(1, 5_000))).unwrap();
    h.flush();
    let path = h.get(i).unwrap().path.clone().unwrap();
    let reader = fs::OpenOptions::new().read(true).share_mode(1).open(&path).unwrap();
    h.remove(i);
    h.flush();
    assert!(path.exists());
    drop(reader);
    let start = Instant::now();
    while path.exists() {
        assert!(start.elapsed().as_secs() < 5, "still there");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Windows corrects the clock now and then, after a start with another system by hours.
#[test]
fn what_is_new_is_on_top_after_the_clock_was_set_back() {
    let dir = TempDir::new();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    let mut h = open_with(&dir, Limits { items: 3, days: 30 });
    for (s, hours) in [("a", 8), ("b", 9), ("c", 10)] {
        add(&mut h, now + hours * 3_600_000, s);
    }
    assert!(h.add(capture(now, text("d"))).is_some());
    add(&mut h, now + 1, "e");
    assert_eq!(previews(&h), ["e", "d", "c"]);
    drop(h);
    assert_eq!(previews(&open(&dir)), ["e", "d", "c"]);
}

/// Random operations against a simple model, with restarts in between.
#[test]
fn behaves_like_the_model() {
    #[derive(Clone, Debug, PartialEq)]
    struct Model {
        id: ItemId,
        name: String,
        at: i64,
        pinned: bool,
        moved: u32,
    }
    let dir = TempDir::new();
    let limits = Limits { items: 12, days: 1 };
    let mut h = open_with(&dir, limits);
    let mut model: Vec<Model> = Vec::new();
    let mut n = 42u64;
    let mut random = |below: u64| {
        n = n.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (n >> 33) % below
    };
    let mut now = NOW;
    for step in 1..=3_000u32 {
        now += random(3) as i64 * 1_000_000;
        let i = random(model.len().max(1) as u64) as usize;
        let newest = model.iter().filter(|m| !m.pinned).map(|m| m.at).max().unwrap_or(now).max(now);
        match (random(12), model.get_mut(i)) {
            (0..=5, _) => {
                let name = format!("Eintrag {}", random(40));
                let id = add(&mut h, now, &name);
                match model.iter_mut().find(|m| m.name == name) {
                    Some(m) => {
                        assert_eq!(m.id, id);
                        (m.at, m.moved) = (if m.pinned { now } else { newest }, step);
                    }
                    None => model.push(Model { id, name, at: now, pinned: false, moved: step }),
                }
            }
            (6, Some(m)) => {
                h.touch(m.id, now);
                (m.at, m.moved) = (if m.pinned { now } else { newest }, step);
            }
            (7 | 8, Some(m)) => {
                let on = random(3) == 0;
                h.pin(m.id, on);
                if on && !m.pinned {
                    m.moved = step;
                }
                m.pinned = on;
            }
            (9, Some(m)) => {
                h.remove(m.id);
                model.remove(i);
            }
            (10, _) => {
                h.prune(now);
                model.retain(|m| m.pinned || m.at >= now - DAY_MS);
            }
            _ if step % 10 == 0 => {
                drop(h);
                h = open_with(&dir, limits);
            }
            _ => {}
        }
        model.sort_by_key(|m| Reverse((m.pinned, if m.pinned { 0 } else { m.at }, m.moved)));
        let pinned = model.iter().filter(|m| m.pinned).count();
        // Unpinning may leave one too many until the next `add`, `prune` or start.
        model.truncate(pinned + limits.items.max(h.items().len() - h.pinned()));
        let real: Vec<_> = h.items().iter().map(|i| (i.id, i.preview.to_string(), i.at, i.pinned)).collect();
        let expected: Vec<_> = model.iter().map(|m| (m.id, m.name.clone(), m.at, m.pinned)).collect();
        assert_eq!(real, expected, "step {step}");
        assert_eq!(h.items().len(), h.extras.len());
    }
    for item in h.items() {
        assert_eq!(h.content(item.id).unwrap(), text(&item.preview));
    }
}

// --- Measuring: cargo test --release -p klippy-core -- --ignored --nocapture --test-threads=1 ---

/// A thousand items as they come up at work: words, sentences, links, code, whole pages, images, files.
fn realistic(h: &mut History) {
    let words = "der die das Rechnung Müller Übersicht Projekt meeting schedule function return value Straße Kunde Angebot über \
                 naïve résumé report update server database Termin morgen heute Zugang Größe config error warning index"
        .split(' ')
        .collect::<Vec<_>>();
    let mut n = 1u64;
    let mut random = |below: usize| {
        n = n.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (n >> 33) as usize % below
    };
    let programs = ["chrome.exe", "code.exe", "outlook.exe", "notepad.exe", "explorer.exe", "winword.exe"];
    for i in 0..1_000 {
        let mut say = |count: usize| (0..count).map(|_| words[random(words.len())]).collect::<Vec<_>>().join(" ");
        let content = match i % 20 {
            0..=6 => text(&format!("{} {i}", say(3))),
            7..=10 => html(&format!("{} {i}.\r\n{}", say(15), say(30)), &"<p>x</p>".repeat(200)),
            11..=13 => text(&format!("https://www.example.com/{}/{i}?q={}", say(2).replace(' ', "/"), say(1))),
            14 | 15 => text(&format!("fn f{i}() {{\n    let x = \"{}\";\n    return x;\n}}\n", say(60))),
            16 => text(&format!("{i} {}", say(1_500))),
            17 => text(&format!("#{:06x}", i * 4_099)),
            18 => image(i as u8, 20_000 + i),
            _ => Content::Files(vec![format!("C:/Projekte/{} {i}.pdf", say(2)).into()]),
        };
        h.add(Capture { at: NOW + i as i64 * 60_000, source: Some(programs[i % programs.len()].into()), content }).unwrap();
    }
    assert_eq!(h.items().len(), 1_000);
}

#[test]
#[ignore = "measures; run it in release"]
fn bench() {
    let ms = |start: Instant| start.elapsed().as_secs_f64() * 1_000.0;
    let dir = TempDir::new();
    let mut h = open(&dir);
    let start = Instant::now();
    realistic(&mut h);
    println!("add                 {:8.4} ms each, on the calling thread", ms(start) / 1_000.0);
    let start = Instant::now();
    h.flush();
    println!("rest of the writing {:8.1} ms", ms(start));
    let index: usize = h.extras.iter().map(|e| e.hay.bytes()).sum();
    println!("search index        {:8.2} MB for {} items", index as f64 / 1e6, h.items().len());

    println!("{:<28}{:>6} {:>9} {:>9}", "search", "hits", "median ms", "worst ms");
    let phrase = "rechnung muller projekt";
    let typing: Vec<&str> = phrase.char_indices().map(|(i, c)| &phrase[..i + c.len_utf8()]).collect();
    let mut all = Vec::new();
    for query in
        typing.iter().copied().chain(["e", "mueller", "Größe", "nicht vorhanden", "zzz", "e e e e", "999", "example.com", ""])
    {
        let mut times: Vec<f64> = (0..200)
            .map(|_| {
                let start = Instant::now();
                std::hint::black_box(h.search(std::hint::black_box(query), Filter::All));
                ms(start)
            })
            .collect();
        times.sort_by(f64::total_cmp);
        println!("{query:<28}{:>6} {:>9.3} {:>9.3}", h.search(query, Filter::All).len(), times[100], times[199]);
        all.extend(times);
    }
    all.sort_by(f64::total_cmp);
    println!(
        "all keystrokes: median {:.3} ms, 99 % {:.3} ms, worst {:.3} ms",
        all[all.len() / 2],
        all[all.len() * 99 / 100],
        all[all.len() - 1]
    );

    let title = crate::text::title(&h.items()[3]);
    let start = Instant::now();
    (0..1_000).for_each(|_| drop(std::hint::black_box(crate::matches(&title, "mueller rechnung"))));
    println!("matches (one title) {:8.4} ms", ms(start) / 1_000.0);

    let (big, again) = (image(9, 32 << 20), image(9, 32 << 20));
    let start = Instant::now();
    h.add(capture(NOW * 2, big)).unwrap();
    println!("add 32 MB image     {:8.2} ms", ms(start));
    h.flush();
    let start = Instant::now();
    h.add(capture(NOW * 2, again)).unwrap();
    println!("the same again      {:8.2} ms (reads and compares)", ms(start));
    drop(h);
    let full = TempDir::new();
    let mut worst = open(&full);
    for i in 0..1_000 {
        add(&mut worst, NOW, &format!("{i} {}", "Übung in Prosa, ".repeat(400)));
    }
    let bytes: usize = worst.extras.iter().map(|e| e.hay.bytes()).sum();
    for query in ["p", "prosa", "uebung", "zzz"] {
        let start = Instant::now();
        (0..20).for_each(|_| drop(std::hint::black_box(worst.search(query, Filter::All))));
        println!("all items full ({:.1} MB): {query:<8}{:8.3} ms", bytes as f64 / 1e6, ms(start) / 20.0);
    }
    drop(worst);
    for suspect in [false, true] {
        if suspect {
            fs::write(full.0.join("history.suspect"), "").unwrap();
        }
        let start = Instant::now();
        let opened = open(&full);
        let mb = fs::metadata(full.0.join("history.db")).unwrap().len() as f64 / 1e6;
        println!(
            "open, all items full ({mb:.1} MB){} {:.2} ms",
            if suspect { " with quick_check after a crash" } else { "" },
            ms(start)
        );
        drop(opened);
    }
    for _ in 0..3 {
        let start = Instant::now();
        let h = open(&dir);
        let opened = ms(start);
        std::thread::sleep(std::time::Duration::from_millis(50));
        let start = Instant::now();
        h.content(h.items()[5].id).unwrap();
        let first = ms(start);
        let start = Instant::now();
        h.content(h.items()[25].id).unwrap();
        println!("open                {opened:8.2} ms, first content 50 ms later {first:.3} ms, another {:.3} ms", ms(start));
    }
}
