//! Emoji, emoticons and symbols, ready to be shown. A thread reads the lists, asks the font what it can
//! draw and paints the emoji, those on screen first. Each takes milliseconds to paint, so the pixels go
//! into a file: from the second time on they are there at once. The thread ends when nothing is open.
use klippy_core::glyphs::{Set, Table, TONES};
use smooth_compose::painter::Shared;
use smooth_compose::{Bitmap, EmojiFont, Face, Sprites};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;
use windows::Win32::Foundation::ERROR_SHARING_VIOLATION;
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL};

/// Size of the font and of the square an emoji is painted into, in DIPs.
pub const SIZE: f32 = 28.0;
pub const TILE: f32 = 34.0;
/// Size of the emoticons in their tiles.
pub const KAOMOJI: f32 = 14.0;

/// A list with what depends on this computer.
pub struct Sheet {
    pub table: Table,
    /// By glyph: can be drawn.
    pub ok: Vec<bool>,
    /// By glyph: how wide it is, for those that differ in width.
    pub widths: Vec<f32>,
}

impl Sheet {
    fn load(set: Set) -> Sheet {
        let table = Table::new(set);
        let all = 0..table.glyphs.len() as u32;
        let ok = match EmojiFont::open() {
            Ok(f) if set == Set::Emoji => all.clone().map(|i| f.draws(&table.text(i, 0))).collect(),
            _ => vec![true; all.len()],
        };
        let widths = match Shared::new() {
            Ok(s) if set == Set::Kaomoji => all.map(|i| s.measure(&table.text(i, 0), KAOMOJI, 400, Face::Text).0.ceil()).collect(),
            _ => vec![],
        };
        Sheet { table, ok, widths }
    }
}

/// The pixels of an emoji. They lie in one piece of memory with many others, which is given back as a whole.
#[derive(Clone)]
pub struct Tile {
    all: Arc<Vec<u8>>,
    at: usize,
    pub px: u32,
}
impl Tile {
    pub fn bgra(&self) -> &[u8] {
        &self.all[self.at..self.at + (self.px * self.px * 4) as usize]
    }
}
impl PartialEq for Tile {
    fn eq(&self, o: &Tile) -> bool {
        Arc::ptr_eq(&self.all, &o.all) && self.at == o.at
    }
}

/// An emoji in a tone, as a number.
pub fn slot(i: u32, tone: u8) -> u32 {
    i * TONES as u32 + tone as u32
}
fn unslot(slot: u32) -> (u32, u8) {
    (slot / TONES as u32, (slot % TONES as u32) as u8)
}

pub enum Got {
    Sheet(Box<Sheet>),
    /// For squares of so many pixels. `first` says that everything painted earlier is there now.
    Tiles { px: u32, tiles: Vec<(u32, Tile)>, first: bool },
}

/// What the thread is to do next.
#[derive(Default)]
struct Orders {
    load: Vec<Set>,
    /// Pixels per DIP; emoji are wanted once it is set.
    scale: f32,
    /// On screen now.
    want: Vec<u32>,
    /// The tone all the others are painted in when there is time.
    tone: u8,
    end: bool,
}

#[derive(Default)]
struct Desk {
    orders: Mutex<Orders>,
    news: Condvar,
}
impl Desk {
    fn orders(&self) -> MutexGuard<'_, Orders> {
        self.orders.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Whoever holds it can give orders; without anybody the thread ends.
struct Boss(Arc<Desk>);
impl Drop for Boss {
    fn drop(&mut self) {
        self.0.orders().end = true;
        self.0.news.notify_one();
    }
}

type Done = Arc<dyn Fn(Got) + Send + Sync>;

pub struct Glyphs {
    sheets: [Option<Rc<Sheet>>; 3],
    asked: HashSet<Set>,
    tiles: RefCell<HashMap<u32, Tile>>,
    /// The one that is shown in another size.
    image: RefCell<Option<(u32, Rc<Bitmap>)>>,
    px: u32,
    /// What was painted earlier has been read, so what is missing now will take a moment.
    pub read: bool,
    desk: Option<Boss>,
    dir: PathBuf,
    /// Without it everything is done at once.
    done: Option<Done>,
    /// Paints for pictures and tests.
    painter: Option<(EmojiFont, Cell<Option<Rc<Sprites>>>)>,
}

impl Glyphs {
    /// `done` is called on the thread that does the work.
    pub fn new(dir: PathBuf, done: impl Fn(Got) + Send + Sync + 'static) -> Glyphs {
        Glyphs { done: Some(Arc::new(done)), dir, ..Self::blocking(false) }
    }
    /// Without `paint` the emoji stay empty.
    pub fn blocking(paint: bool) -> Glyphs {
        let painter = EmojiFont::open().ok().filter(|_| paint).map(|f| (f, Cell::new(None)));
        Glyphs { sheets: [None, None, None], asked: HashSet::new(), tiles: Default::default(), image: Default::default(), px: 0, read: false, desk: None, dir: PathBuf::new(), done: None, painter }
    }
    fn desk(&mut self) -> Option<Arc<Desk>> {
        let done = self.done.clone()?;
        if self.desk.is_none() {
            let desk = Arc::new(Desk::default());
            let (d, dir) = (desk.clone(), self.dir.clone());
            std::thread::Builder::new().name("glyphs".into()).spawn(move || work(&d, &dir, &*done)).ok()?;
            self.desk = Some(Boss(desk));
        }
        self.desk.as_ref().map(|b| b.0.clone())
    }
    pub fn have(&self, set: Set) -> Option<&Rc<Sheet>> {
        self.sheets[set as usize].as_ref()
    }
    /// The list, if it is there; else it is on its way.
    pub fn sheet(&mut self, set: Set) -> Option<Rc<Sheet>> {
        if self.sheets[set as usize].is_none() && self.asked.insert(set) {
            match self.desk() {
                Some(d) => {
                    d.orders().load.push(set);
                    d.news.notify_one();
                }
                None => self.sheets[set as usize] = Some(Rc::new(Sheet::load(set))),
            }
        }
        self.sheets[set as usize].clone()
    }
    /// Emoji of this scale are about to be shown, most of them in this tone.
    pub fn prepare(&mut self, scale: f32, tone: u8) {
        let px = (TILE * scale).round() as u32;
        if self.px != px {
            self.px = px;
            self.read = self.done.is_none();
            self.tiles.borrow_mut().clear();
            self.image.take();
            if let Some((_, p)) = &self.painter {
                p.set(None);
            }
        }
        if let Some(d) = self.desk() {
            let mut o = d.orders();
            if (o.scale, o.tone) != (scale, tone) {
                (o.scale, o.tone) = (scale, tone);
                d.news.notify_one();
            }
        }
    }
    pub fn image(&self, i: u32, tone: u8) -> Option<Rc<Bitmap>> {
        let slot = slot(i, tone);
        let mut kept = self.image.borrow_mut();
        if kept.as_ref().is_none_or(|k| k.0 != slot) {
            let t = self.tile(i, tone)?;
            *kept = Some((slot, Rc::new(Bitmap { w: t.px, h: t.px, bgra: t.bgra().to_vec() })));
        }
        kept.as_ref().map(|k| k.1.clone())
    }
    pub fn tile(&self, i: u32, tone: u8) -> Option<Tile> {
        let slot = slot(i, tone);
        if let Some(b) = self.tiles.borrow().get(&slot) {
            return Some(b.clone());
        }
        let ((font, kept), sheet) = (self.painter.as_ref()?, self.sheets[Set::Emoji as usize].as_ref()?);
        let sprites = match kept.take() {
            Some(s) => s,
            None => Rc::new(Sprites::new(font, self.px, SIZE * self.px as f32 / TILE).ok()?),
        };
        let b = sprites.draw(&sheet.table.text(i, tone));
        kept.set(Some(sprites));
        let t = Tile { all: Arc::new(b.ok()?.bgra), at: 0, px: self.px };
        self.tiles.borrow_mut().insert(slot, t.clone());
        Some(t)
    }
    /// These are on screen and still missing, the most urgent first.
    pub fn want(&self, slots: Vec<u32>) {
        if let Some(Boss(d)) = &self.desk {
            let mut o = d.orders();
            if o.want != slots {
                o.want = slots;
                d.news.notify_one();
            }
        }
    }
    /// How many are painted, and whether some of those on screen are not.
    pub fn progress(&self) -> (usize, bool) {
        (self.tiles.borrow().len(), self.desk.as_ref().is_some_and(|Boss(d)| !d.orders().want.is_empty()))
    }
    /// Says whether something that is on screen may look different now.
    pub fn arrived(&mut self, got: Got) -> bool {
        match got {
            Got::Sheet(s) => {
                let set = s.table.set;
                self.sheets[set as usize] = Some(Rc::new(*s));
                true
            }
            Got::Tiles { px, tiles, first } if px == self.px => {
                self.read |= first;
                let wanted = self.desk.as_ref().is_some_and(|Boss(d)| {
                    let o = d.orders();
                    tiles.iter().any(|(s, _)| o.want.contains(s))
                });
                self.tiles.borrow_mut().extend(tiles);
                wanted || first
            }
            Got::Tiles { .. } => false,
        }
    }
    /// Nothing is open: the pictures go, and the thread with everything it holds. The lists are small and stay.
    pub fn trim(&mut self) {
        self.desk = None;
        self.tiles.take();
        self.image.take();
        // A list that was asked for but did not come any more has to be asked for again.
        let sheets = &self.sheets;
        self.asked.retain(|s| sheets[*s as usize].is_some());
        (self.px, self.read) = (0, false);
    }
}

/// How many painted emoji are handed over at a time: a row.
const BATCH: usize = 8;

fn work(desk: &Desk, dir: &Path, done: &(dyn Fn(Got) + Send + Sync)) {
    let _com = crate::win::Com::new();
    let mut studio: Option<Studio> = None;
    loop {
        let mut o = desk.orders();
        let task = loop {
            if o.end {
                return;
            }
            if let Some(set) = o.load.pop() {
                break Task::Load(set);
            }
            if o.scale > 0.0 {
                match &studio {
                    Some(s) if s.scale == o.scale => {
                        if let Some(task) = s.next(&o.want, o.tone) {
                            break task;
                        }
                    }
                    _ => break Task::Set(o.scale),
                }
            }
            o = desk.news.wait(o).unwrap_or_else(|e| e.into_inner());
        };
        drop(o);
        match task {
            Task::Load(set) => done(Got::Sheet(Box::new(Sheet::load(set)))),
            Task::Set(scale) => {
                let Ok((s, tiles)) = Studio::new(scale, dir) else {
                    // Without emoji there are still the lists to be read.
                    desk.orders().scale = 0.0;
                    continue;
                };
                done(Got::Tiles { px: s.px, tiles, first: true });
                studio = Some(s);
            }
            Task::Paint { slots, seen } => {
                // Every other program is more important than the emoji nobody looks at yet.
                // SAFETY: for this thread.
                let _ = unsafe { SetThreadPriority(GetCurrentThread(), if seen { THREAD_PRIORITY_NORMAL } else { THREAD_PRIORITY_BELOW_NORMAL }) };
                if let Some(s) = &mut studio {
                    let tiles = s.paint(slots);
                    done(Got::Tiles { px: s.px, tiles, first: false });
                }
            }
        }
    }
}

enum Task {
    Load(Set),
    /// Get ready for another scale.
    Set(f32),
    /// `seen` when they are on screen.
    Paint { slots: Vec<u32>, seen: bool },
}

/// Everything for painting emoji of one size.
struct Studio {
    scale: f32,
    px: u32,
    table: Table,
    ok: Vec<bool>,
    sprites: Sprites,
    /// Painted, now or earlier.
    there: HashSet<u32>,
    store: Option<File>,
}

impl Studio {
    fn new(scale: f32, dir: &Path) -> windows::core::Result<(Studio, Vec<(u32, Tile)>)> {
        let px = (TILE * scale).round() as u32;
        let font = EmojiFont::open()?;
        let table = Table::new(Set::Emoji);
        let ok: Vec<bool> = (0..table.glyphs.len() as u32).map(|i| font.draws(&table.text(i, 0))).collect();
        let sprites = Sprites::new(&font, px, SIZE * px as f32 / TILE)?;
        let (store, tiles) = match open(&dir.join(format!("emoji-{px}.cache")), px, stamp(&font.version(), &table)) {
            Ok((f, t)) => (Some(f), t),
            Err(_) => (None, vec![]),
        };
        let there = tiles.iter().map(|(s, _)| *s).collect();
        Ok((Studio { scale, px, table, ok, sprites, there, store }, tiles))
    }
    /// What to paint next: what is on screen, then everything else from the beginning.
    fn next(&self, want: &[u32], tone: u8) -> Option<Task> {
        let mut missing: Vec<u32> = want.iter().copied().filter(|s| !self.there.contains(s)).take(BATCH).collect();
        let seen = !missing.is_empty();
        if !seen {
            let usual = |i: u32| slot(i, if self.table.has_tones(i) { tone } else { 0 });
            missing = (0..self.ok.len() as u32).filter(|i| self.ok[*i as usize]).map(usual).filter(|s| !self.there.contains(s)).take(BATCH).collect();
        }
        (!missing.is_empty()).then_some(Task::Paint { slots: missing, seen })
    }
    fn paint(&mut self, slots: Vec<u32>) -> Vec<(u32, Tile)> {
        let mut out = vec![];
        let mut bytes = Vec::with_capacity(slots.len() * (4 + (self.px * self.px * 4) as usize));
        for s in slots {
            let (i, tone) = unslot(s);
            // Whatever goes wrong is not tried again.
            self.there.insert(s);
            if let Ok(b) = self.sprites.draw(&self.table.text(i, tone)) {
                bytes.extend_from_slice(&s.to_le_bytes());
                out.push((s, bytes.len()));
                bytes.extend_from_slice(&b.bgra);
            }
        }
        // A full disk only means that they are painted again the next time.
        if self.store.as_mut().is_some_and(|f| f.write_all(&bytes).is_err()) {
            self.store = None;
        }
        let all = Arc::new(bytes);
        out.into_iter().map(|(s, at)| (s, Tile { all: all.clone(), at, px: self.px })).collect()
    }
}

const MAGIC: &[u8; 8] = b"KLIPPEM1";
const HEAD: usize = 24;

/// Changes with everything the pictures depend on besides their size.
fn stamp(version: &str, table: &Table) -> u64 {
    let texts = (0..table.glyphs.len() as u32).flat_map(|i| table.text(i, 0).into_owned().into_bytes());
    let sizes = [SIZE, TILE].into_iter().flat_map(f32::to_le_bytes);
    version.bytes().chain(sizes).chain(texts).fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

/// The file with the pictures, ready for more, and what is in it. One that does not fit is started anew.
fn open(file: &Path, px: u32, stamp: u64) -> io::Result<(File, Vec<(u32, Tile)>)> {
    // Not `append`: Windows then refuses to make it shorter. And for us alone: the thread of the last time may
    // still be at its last row, and two that write would spoil it.
    let mut how = OpenOptions::new();
    how.read(true).write(true).create(true).truncate(false).share_mode(0);
    let mut tries = 0;
    let mut f = loop {
        match how.open(file) {
            Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION.0 as i32) && tries < 20 => tries += 1,
            r => break r?,
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let mut all = vec![];
    f.read_to_end(&mut all)?;
    let head: Vec<u8> = [&MAGIC[..], &stamp.to_le_bytes(), &(px as u64).to_le_bytes()].concat();
    if !all.starts_with(&head) {
        f.set_len(0)?;
        f.rewind()?;
        f.write_all(&head)?;
        return Ok((f, vec![]));
    }
    let one = 4 + (px * px * 4) as usize;
    // When the computer was cut off, the last one may be too short, or be nothing but zeros.
    let slots: Vec<u32> = all[HEAD..].chunks_exact(one).take_while(|r| r[4..].iter().any(|b| *b != 0)).map(|r| u32::from_le_bytes([r[0], r[1], r[2], r[3]])).collect();
    f.set_len((HEAD + slots.len() * one) as u64)?;
    f.seek(SeekFrom::End(0))?;
    let all = Arc::new(all);
    let tile = |(n, s)| (s, Tile { all: all.clone(), at: HEAD + n * one + 4, px });
    Ok((f, slots.into_iter().enumerate().map(tile).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::c_void;
    use std::sync::mpsc;
    use windows::Win32::Graphics::DirectWrite::*;
    use windows_core::{implement, w, IUnknown, Ref, Result, BOOL};

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Folder {
            let dir = std::env::temp_dir().join(format!("klippy-glyphs-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            crate::demo::clean_up(&self.0);
        }
    }

    #[test]
    fn the_file_keeps_what_was_painted() {
        let dir = Folder::new("file");
        let path = dir.0.join("x.cache");
        let record = |slot: u32, v: u8| [&slot.to_le_bytes()[..], &[v; 16]].concat();
        let (mut f, had) = open(&path, 2, 7).unwrap();
        assert!(had.is_empty());
        f.write_all(&record(5, 1)).unwrap();
        // Cut off in the middle.
        f.write_all(&record(6, 2)[..9]).unwrap();
        drop(f);
        let (mut f, had) = open(&path, 2, 7).unwrap();
        assert_eq!(had.iter().map(|(s, t)| (*s, t.bgra()[0], t.bgra().len())).collect::<Vec<_>>(), [(5, 1, 16)]);
        f.write_all(&record(8, 3)).unwrap();
        drop(f);
        let (_, had) = open(&path, 2, 7).unwrap();
        assert_eq!(had.iter().map(|(s, t)| (*s, t.bgra()[15])).collect::<Vec<_>>(), [(5, 1), (8, 3)]);
        // Never written because the power went off.
        let (mut f, _) = open(&path, 2, 7).unwrap();
        f.write_all(&record(0, 0)).unwrap();
        f.write_all(&record(9, 9)).unwrap();
        assert!(open(&path, 2, 7).is_err(), "somebody else is writing");
        drop(f);
        assert_eq!(open(&path, 2, 7).unwrap().1.len(), 2);
        // Another font, then another size.
        assert!(open(&path, 2, 8).unwrap().1.is_empty());
        assert!(open(&path, 3, 8).unwrap().1.is_empty());
    }

    /// The way it goes when somebody opens the emoji for the first time, and for the second.
    #[test]
    fn what_is_wanted_comes_first() {
        let dir = Folder::new("order");
        for again in [false, true] {
            let (tx, rx) = mpsc::channel();
            let tx = Mutex::new(tx);
            let mut g = Glyphs::new(dir.0.clone(), move |got| drop(tx.lock().unwrap().send(got)));
            assert!(g.sheet(Set::Emoji).is_none() && g.sheet(Set::Kaomoji).is_none());
            let next = |g: &mut Glyphs, ready: fn(&Glyphs) -> bool| {
                while !ready(g) {
                    g.arrived(rx.recv_timeout(Duration::from_secs(20)).unwrap());
                }
            };
            next(&mut g, |g| g.sheets[0].is_some() && g.sheets[1].is_some());
            let s = g.sheet(Set::Emoji).unwrap();
            assert!(s.ok.iter().filter(|ok| **ok).count() > 1000 && s.widths.is_empty());
            let k = g.sheet(Set::Kaomoji).unwrap();
            assert!(k.ok.iter().all(|ok| *ok) && k.widths.iter().all(|w| (8.0..340.0).contains(w)), "{:?}", k.widths);

            let want = vec![slot(900, 0), slot(200, 3)];
            g.prepare(0.5, 0);
            g.want(want.clone());
            next(&mut g, |g| g.read);
            assert_eq!(g.tile(900, 0).is_some(), again, "from the file");
            next(&mut g, |g| g.tile(900, 0).is_some() && g.tile(200, 3).is_some());
            assert!(g.tiles.borrow().len() < 60 || again);
            assert_eq!(g.tile(900, 0).unwrap().px, 17);
            g.trim();
            assert!(g.tile(900, 0).is_none() && g.sheet(Set::Emoji).is_some());
        }
    }

    /// Looks at what is drawn instead of drawing it.
    #[implement(IDWriteTextRenderer)]
    struct Boxes(Arc<Mutex<u32>>);
    impl IDWritePixelSnapping_Impl for Boxes_Impl {
        fn IsPixelSnappingDisabled(&self, _: *const c_void) -> Result<BOOL> {
            Ok(true.into())
        }
        fn GetCurrentTransform(&self, _: *const c_void, m: *mut DWRITE_MATRIX) -> Result<()> {
            // SAFETY: the caller has room for one.
            unsafe { *m = DWRITE_MATRIX { m11: 1.0, m22: 1.0, ..Default::default() } };
            Ok(())
        }
        fn GetPixelsPerDip(&self, _: *const c_void) -> Result<f32> {
            Ok(1.0)
        }
    }
    impl IDWriteTextRenderer_Impl for Boxes_Impl {
        fn DrawGlyphRun(&self, _: *const c_void, _: f32, _: f32, _: DWRITE_MEASURING_MODE, run: *const DWRITE_GLYPH_RUN, _: *const DWRITE_GLYPH_RUN_DESCRIPTION, _: Ref<IUnknown>) -> Result<()> {
            // SAFETY: the run is valid for this call, and says how many glyphs it has.
            let glyphs = unsafe { std::slice::from_raw_parts((*run).glyphIndices, (*run).glyphCount as usize) };
            *self.0.lock().unwrap() += glyphs.iter().filter(|g| **g == 0).count() as u32;
            Ok(())
        }
        fn DrawUnderline(&self, _: *const c_void, _: f32, _: f32, _: *const DWRITE_UNDERLINE, _: Ref<IUnknown>) -> Result<()> {
            Ok(())
        }
        fn DrawStrikethrough(&self, _: *const c_void, _: f32, _: f32, _: *const DWRITE_STRIKETHROUGH, _: Ref<IUnknown>) -> Result<()> {
            Ok(())
        }
        fn DrawInlineObject(&self, _: *const c_void, _: f32, _: f32, _: Ref<IDWriteInlineObject>, _: BOOL, _: BOOL, _: Ref<IUnknown>) -> Result<()> {
            Ok(())
        }
    }

    /// No emoticon and no symbol has a box in it.
    #[test]
    fn everything_can_be_drawn() {
        let boxes = |text: &str| -> u32 {
            let n = Arc::new(Mutex::new(0));
            let to: IDWriteTextRenderer = Boxes(n.clone()).into();
            // SAFETY: plain calls with locals that outlive them.
            unsafe {
                let f: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
                let format = f.CreateTextFormat(w!("Segoe UI Variable Text"), None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, 14.0, w!("")).unwrap();
                f.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(), &format, 1000.0, 100.0).unwrap().Draw(None, &to, 0.0, 0.0).unwrap();
            }
            let n = *n.lock().unwrap();
            n
        };
        assert!(boxes("\u{10fffd}") > 0, "a box is recognised");
        for set in [Set::Kaomoji, Set::Symbols] {
            let t = Table::new(set);
            let bad: Vec<_> = (0..t.glyphs.len() as u32).filter(|i| t.glyphs[*i as usize].label.is_empty()).map(|i| t.text(i, 0)).filter(|s| boxes(s) > 0).collect();
            assert!(bad.is_empty(), "{bad:?}");
        }
    }
}
