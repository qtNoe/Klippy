//! The clipboard: notice copies, read them, put things back.
use crate::dib::{self, Dib};
use crate::image;
use crate::win::{fail, fired, handler, once, unwide, wide, Handle, Place, Pump, Window};
use crate::{Event, Result, Sink, WatchRules};
use klippy_core::{Capture, Content};
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT, DROPEFFECT_COPY};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{w, PCWSTR, PWSTR};

/// Many programs change the clipboard several times for one copy. Read once it has been quiet for this long ...
const QUIET: u32 = 70;
/// ... or after this long, should it never be.
const PATIENCE: Duration = Duration::from_millis(400);
/// Some come back later with the very same thing. Within this time it is not a second copy.
const SAME: i64 = 1000;
const READ: usize = 1;
/// How often to try to open the clipboard, 5 ms apart. Reading is tried again later, writing is not.
const READ_TRIES: u32 = 20;
const WRITE_TRIES: u32 = 200;

struct Formats {
    html: u32,
    rtf: u32,
    png: u32,
    effect: u32,
    /// On everything we write ourselves.
    own: u32,
    /// Either one alone means: nobody may keep this.
    private: [u32; 2],
    history: u32,
}
fn formats() -> &'static Formats {
    static F: OnceLock<Formats> = OnceLock::new();
    // SAFETY: the names are NUL-terminated literals.
    let id = |name: PCWSTR| unsafe { RegisterClipboardFormatW(name) };
    F.get_or_init(|| Formats {
        html: id(w!("HTML Format")),
        rtf: id(w!("Rich Text Format")),
        png: id(w!("PNG")),
        effect: id(w!("Preferred DropEffect")),
        own: id(w!("Klippy Own Content")),
        private: [id(w!("ExcludeClipboardContentFromMonitorProcessing")), id(w!("Clipboard Viewer Ignore"))],
        history: id(w!("CanIncludeInClipboardHistory")),
    })
}

/// The opened clipboard. Nobody else can use it meanwhile, so keep it only for copying memory.
struct Clipboard;
impl Clipboard {
    fn open(owner: HWND, patience: u32) -> Result<Clipboard> {
        let mut tries = 0;
        loop {
            // SAFETY: a window of the calling thread; closed again in `drop`.
            match unsafe { OpenClipboard(Some(owner)) } {
                Ok(()) => return Ok(Clipboard),
                Err(e) if tries == patience => return Err(e),
                Err(_) => tries += 1,
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn has(&self, format: u32) -> bool {
        // SAFETY: takes a number.
        unsafe { IsClipboardFormatAvailable(format) }.is_ok()
    }

    /// Lets `f` see the memory of a format. Not for formats that are not memory, such as CF_BITMAP.
    fn with<R>(&self, format: u32, f: impl FnOnce(&[u8]) -> R) -> Option<R> {
        if !self.has(format) {
            return None;
        }
        struct Lock(HGLOBAL);
        impl Drop for Lock {
            fn drop(&mut self) {
                // SAFETY: locked below. Reports an "error" whenever the count reaches zero.
                let _ = unsafe { GlobalUnlock(self.0) };
            }
        }
        // SAFETY: the memory belongs to the clipboard and stays while it is open and locked; nobody writes to it.
        unsafe {
            let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
            let start = GlobalLock(memory) as *const u8;
            if start.is_null() {
                return None;
            }
            let _lock = Lock(memory);
            Some(f(std::slice::from_raw_parts(start, GlobalSize(memory))))
        }
    }

    /// Whichever bitmap the source has put there itself; Windows offers the other one, converted, after it.
    fn bitmap_format(&self) -> Option<u32> {
        let (dib, v5) = (CF_DIB.0 as u32, CF_DIBV5.0 as u32);
        let mut f = 0;
        loop {
            // SAFETY: takes and returns numbers; the clipboard is open.
            f = unsafe { EnumClipboardFormats(f) };
            if f == 0 || f == dib || f == v5 {
                return (f != 0).then_some(f);
            }
        }
    }
}
impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: opened by this thread.
        let _ = unsafe { CloseClipboard() };
    }
}

/// What was on the clipboard, before the slow part.
#[derive(Hash)]
enum Raw {
    Files(Vec<PathBuf>),
    Text { text: String, html: Option<Vec<u8>>, rtf: Option<Vec<u8>> },
    Png { png: Vec<u8>, w: u32, h: u32 },
    Dib(Vec<u8>),
}

/// Pictures shrink a lot when they become PNGs. What is this much larger than allowed is not even tried.
const SHRINK: usize = 16;

/// Ours, or marked as something nobody may keep.
fn forbidden(c: &Clipboard) -> bool {
    let f = formats();
    // The last is a number that says yes or no. If it cannot be read, somebody still meant to restrict something.
    c.has(f.own)
        || f.private.iter().any(|p| c.has(*p))
        || c.has(f.history) && !c.with(f.history, |b| b.iter().take(4).any(|b| *b != 0)).unwrap_or(false)
}

/// `None` when there is nothing we can keep or are allowed to keep.
fn read(c: &Clipboard, max: usize) -> Option<Raw> {
    if forbidden(c) {
        return None;
    }
    // Asked again: a program that renders on demand may add its mark only together with the data.
    take(c, max).filter(|_| !forbidden(c))
}

fn take(c: &Clipboard, max: usize) -> Option<Raw> {
    let f = formats();
    if let Some(files) = c.with(CF_HDROP.0 as u32, |b| (b.len() <= max).then(|| parse_files(b)).flatten()).flatten() {
        return Some(Raw::Files(files));
    }
    let picture = c.has(f.png) || c.bitmap_format().is_some();
    let text = match c.with(CF_UNICODETEXT.0 as u32, |b| (b.len() <= max).then(|| parse_text(b))) {
        Some(None) => return None,
        Some(Some(text)) => text,
        None => String::new(),
    };
    // Word gives a lone picture a blank as its text.
    let blank = if picture { text.trim().is_empty() } else { text.is_empty() };
    if !blank {
        let rich =
            |format| c.with(format, |b| Some(dib::until_nul(b)).filter(|b| !b.is_empty() && b.len() <= max).map(<[u8]>::to_vec)).flatten();
        return Some(Raw::Text { text, html: rich(f.html), rtf: rich(f.rtf) });
    }

    let png = c.with(f.png, |b| dib::png_size(b).filter(|p| p.0 <= max).map(|(len, w, h)| Raw::Png { png: b[..len].to_vec(), w, h }));
    if let Some(png) = png.flatten() {
        return Some(png);
    }
    c.with(c.bitmap_format()?, |b| (b.len() <= max.saturating_mul(SHRINK)).then(|| Raw::Dib(b.to_vec()))).flatten()
}

fn u16s(bytes: &[u8]) -> impl Iterator<Item = u16> + '_ {
    bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]))
}

fn parse_text(bytes: &[u8]) -> String {
    char::decode_utf16(u16s(bytes).take_while(|c| *c != 0)).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}

/// A DROPFILES structure: where the names start, a point, a flag, whether they are UTF-16; then the names, each ending
/// with NUL, and one more NUL.
fn parse_files(b: &[u8]) -> Option<Vec<PathBuf>> {
    let u32_at = |at: usize| Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?));
    let names = b.get(u32_at(0)? as usize..)?;
    let names: Vec<u16> = if u32_at(16)? != 0 { u16s(names).collect() } else { from_ansi(names) };
    let files: Vec<PathBuf> = names.split(|c| *c == 0).take_while(|n| !n.is_empty()).map(|n| OsString::from_wide(n).into()).collect();
    (!files.is_empty()).then_some(files)
}

fn from_ansi(b: &[u8]) -> Vec<u16> {
    use windows::Win32::Globalization::{MultiByteToWideChar, CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS};
    // At most one UTF-16 unit per byte.
    let mut out = vec![0; b.len()];
    // SAFETY: both slices carry their lengths.
    let n = unsafe { MultiByteToWideChar(CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), b, Some(&mut out)) };
    out.truncate(n.max(0) as usize);
    out
}

fn build_files(files: &[PathBuf]) -> Vec<u8> {
    let mut b = vec![0u8; 20];
    b[0] = 20;
    b[16] = 1;
    let names = files.iter().flat_map(|f| f.as_os_str().encode_wide().chain([0])).chain([0]);
    b.extend(names.flat_map(u16::to_le_bytes));
    b
}

struct Job {
    at: i64,
    source: Option<String>,
    raw: Raw,
    max: usize,
}

/// Clipboard listener on a thread of its own. Honours the formats that mark private content.
pub struct Watcher {
    // First, so that the listener ends before the thread it feeds.
    _pump: Pump,
    rules: Arc<Mutex<WatchRules>>,
}

impl Watcher {
    pub fn start(sink: Sink, rules: WatchRules) -> Result<Watcher> {
        let rules = Arc::new(Mutex::new(rules));
        let ours = rules.clone();
        let (jobs, work) = mpsc::channel();
        // One thread, not one per picture: copies arrive in the order they were made.
        std::thread::Builder::new()
            .name("klippy-encode".into())
            .spawn(move || encode_all(work, sink))
            .map_err(|_| fail("could not start a thread"))?;
        let pump = Pump::spawn("klippy-clipboard", "clipboard", Place::MessageOnly, move |hwnd| {
            // SAFETY: our own window; Windows removes the listener with it.
            unsafe { AddClipboardFormatListener(hwnd) }?;
            let w = Watch { hwnd, rules: ours, jobs, burst: RefCell::new(None), seen: Cell::new(0), tries: Cell::new(0), done: Cell::default() };
            handler(move |msg, id, _| {
                match msg {
                    WM_CLIPBOARDUPDATE => w.changed(),
                    WM_TIMER if id.0 == READ => w.quiet(),
                    _ => return false,
                }
                true
            })
        })?;
        Ok(Watcher { _pump: pump, rules })
    }

    pub fn set_rules(&self, rules: WatchRules) {
        *self.rules.lock().unwrap_or_else(|e| e.into_inner()) = rules;
    }
}

struct Burst {
    since: Instant,
    at: i64,
    source: Option<String>,
    owner: Option<HWND>,
    /// The owner's earlier copy has been dealt with already.
    again: bool,
}
struct Watch {
    hwnd: HWND,
    rules: Arc<Mutex<WatchRules>>,
    jobs: mpsc::Sender<Job>,
    burst: RefCell<Option<Burst>>,
    /// Windows counts the changes; this is the last one we have read.
    seen: Cell<u32>,
    tries: Cell<u32>,
    /// The owner of the last copy dealt with. When it closes, it may write down what it had only promised.
    done: Cell<HWND>,
}

fn closed(window: HWND) -> bool {
    // SAFETY: takes a handle, which may be stale.
    !window.is_invalid() && !unsafe { IsWindow(Some(window)) }.as_bool()
}

fn owner() -> Option<HWND> {
    // SAFETY: returns a window handle.
    unsafe { GetClipboardOwner() }.ok()
}

impl Watch {
    fn rules(&self) -> WatchRules {
        self.rules.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn changed(&self) {
        // SAFETY: returns a number.
        if self.seen.get() == unsafe { GetClipboardSequenceNumber() } {
            return;
        }
        let mut owner = owner();
        // A change without an owner, after the owner has closed: that was not a copy.
        if owner.is_none() && closed(self.done.get()) {
            self.done.take();
            return;
        }
        let done = self.done.take();
        let mut again = owner == Some(done);
        // The window may be just closing and no longer the owner. Whether it was is decided when it is quiet.
        if owner.is_none() && !done.is_invalid() {
            (owner, again) = (Some(done), true);
        }
        // Now, because by the time we read the program may be gone or another window in front.
        let source = source();
        let mut burst = self.burst.borrow_mut();
        let new = burst.is_none();
        let b = burst.get_or_insert_with(|| Burst { since: Instant::now(), at: now(), source: None, owner: None, again: false });
        // A program that closes right after copying has copied it all the same: the copy stays its own.
        if new || owner.is_some() || b.again {
            (b.source, b.owner, b.again) = (source, owner, again);
        }
        let left = PATIENCE.saturating_sub(b.since.elapsed()).as_millis() as u32;
        self.tries.set(0);
        once(self.hwnd, READ, QUIET.min(left));
    }

    fn quiet(&self) {
        fired(self.hwnd, READ);
        let Some(mut burst) = self.burst.take() else { return };
        // Copied before, and now written down by a program that is closing.
        if burst.again && burst.owner.is_some_and(closed) {
            return;
        }
        let rules = self.rules();
        let barred = |source: &Option<String>| source.as_deref().is_some_and(|s| excluded(s, &rules.excluded));
        if rules.paused || barred(&burst.source) {
            return self.dealt_with(burst.owner);
        }
        let max = if rules.max_bytes == 0 { usize::MAX } else { rules.max_bytes };
        let raw = match Clipboard::open(self.hwnd, READ_TRIES) {
            Ok(c) => {
                // Another program may have copied while we were waiting, and we have not heard of it yet.
                let holder = owner();
                if holder.is_some() && holder != burst.owner {
                    (burst.source, burst.owner) = (source(), holder);
                }
                let raw = if barred(&burst.source) { None } else { read(&c, max) };
                // SAFETY: returns a number. Still open, so nobody can have changed it since.
                self.seen.set(unsafe { GetClipboardSequenceNumber() });
                raw
            }
            // Somebody is keeping it open. Try a few more times, further and further apart.
            Err(_) if self.tries.get() < 5 => {
                self.tries.set(self.tries.get() + 1);
                self.burst.replace(Some(burst));
                return once(self.hwnd, READ, 100 << self.tries.get());
            }
            Err(_) => return,
        };
        self.dealt_with(burst.owner);
        if let Some(raw) = raw {
            let _ = self.jobs.send(Job { at: burst.at, source: burst.source, raw, max });
        }
    }

    fn dealt_with(&self, owner: Option<HWND>) {
        // Only one that still owns the clipboard has anything to write down when it closes.
        self.done.set(owner.filter(|o| self::owner() == Some(*o)).unwrap_or_default());
    }
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// `name` is lower case. The list may say `KeePass` or `KeePass.exe`.
fn excluded(name: &str, list: &[String]) -> bool {
    list.iter().map(|e| e.trim().to_lowercase()).any(|e| !e.is_empty() && (e == name || Some(e.as_str()) == name.strip_suffix(".exe")))
}

/// File name of the program that has written to the clipboard, else of the one in front.
fn source() -> Option<String> {
    // SAFETY: return window handles; that they may be stale by now is expected.
    let (owner, front) = unsafe { (GetClipboardOwner().ok(), GetForegroundWindow()) };
    owner.and_then(program).or_else(|| program(front))
}

fn program(hwnd: HWND) -> Option<String> {
    let (mut pid, mut path, mut len) = (0, [0u16; 1024], 1024);
    // SAFETY: writes to locals of the given size; the process handle closes itself.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let process = Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len).ok()?;
    }
    let path = unwide(&path[..len as usize]);
    path.rsplit('\\').next().filter(|n| !n.is_empty()).map(str::to_lowercase)
}

fn encode_all(work: mpsc::Receiver<Job>, sink: Sink) {
    let mut last = (0u64, i64::MIN);
    for job in work {
        let mut h = DefaultHasher::new();
        // The same from another program is not the same thing coming back.
        (&job.raw, &job.source).hash(&mut h);
        let (hash, at) = (h.finish(), job.at);
        let again = hash == last.0 && at.saturating_sub(last.1) < SAME;
        last = (hash, at);
        if again {
            continue;
        }
        // A picture no decoder has ever seen must not end this thread.
        let _ = catch_unwind(AssertUnwindSafe(|| {
            if let Some(content) = finish(job.raw, job.max) {
                sink(Event::Copied(Capture { at: job.at, source: job.source, content }));
            }
        }));
    }
}

fn finish(raw: Raw, max: usize) -> Option<Content> {
    Some(match raw {
        Raw::Files(f) => Content::Files(f),
        Raw::Text { text, html, rtf } => Content::Text { text, html, rtf },
        Raw::Png { png, w, h } => Content::Image { png, w, h },
        Raw::Dib(data) => {
            let dib = Dib::parse(&data)?;
            let png = image::encode_png(&dib).ok().filter(|p| p.len() <= max)?;
            Content::Image { png, w: dib.w, h: dib.h }
        }
    })
}

/// Memory on its way to the clipboard, which owns it once it has taken it.
struct Memory(HGLOBAL);
impl Memory {
    fn new(len: usize, fill: impl FnOnce(&mut [u8])) -> Result<Memory> {
        // SAFETY: the block has `len` zeroed bytes, and nobody else knows it yet.
        unsafe {
            let m = Memory(GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, len.max(1))?);
            let start = GlobalLock(m.0) as *mut u8;
            if start.is_null() {
                return Err(windows_core::Error::from_thread());
            }
            fill(std::slice::from_raw_parts_mut(start, len));
            let _ = GlobalUnlock(m.0);
            Ok(m)
        }
    }
    fn of(data: &[u8]) -> Result<Memory> {
        Self::new(data.len(), |m| m.copy_from_slice(data))
    }
    /// With a NUL behind it, where programs expect a string.
    fn text(data: &[u8]) -> Result<Memory> {
        Self::new(data.len() + 1, |m| m[..data.len()].copy_from_slice(data))
    }
    fn give(self, _open: &Clipboard, format: u32) -> Result<()> {
        // SAFETY: the clipboard is open and emptied by us. Only if this fails the memory is still ours to free.
        unsafe { SetClipboardData(format, Some(HANDLE(self.0 .0))) }?;
        std::mem::forget(self);
        Ok(())
    }
}
impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: allocated in `new` and not given away.
        let _ = unsafe { GlobalFree(Some(self.0)) };
    }
}

/// Put something on the clipboard without the watcher reporting it. `plain`: only text; files become their paths.
/// A picture has no text and is written as it is.
pub fn write_clipboard(c: &Content, plain: bool) -> Result<()> {
    let f = formats();
    let utf16 = |s: &str| {
        let s = wide(s);
        Memory::new(s.len() * 2, |m| m.chunks_exact_mut(2).zip(s).for_each(|(m, c)| m.copy_from_slice(&c.to_le_bytes())))
    };
    // All the work comes first, so that the clipboard is open only for a moment.
    let mut parts = vec![(f.own, Memory::of(&[1])?)];
    match c {
        Content::Text { text, html, rtf } => {
            if let Some(h) = html.as_ref().filter(|_| !plain) {
                parts.push((f.html, Memory::text(h)?));
            }
            if let Some(r) = rtf.as_ref().filter(|_| !plain) {
                parts.push((f.rtf, Memory::text(r)?));
            }
            parts.push((CF_UNICODETEXT.0 as u32, utf16(text)?));
        }
        Content::Files(files) if plain => {
            let names: Vec<_> = files.iter().map(|f| f.to_string_lossy()).collect();
            parts.push((CF_UNICODETEXT.0 as u32, utf16(&names.join("\r\n"))?));
        }
        Content::Files(files) => {
            parts.push((CF_HDROP.0 as u32, Memory::of(&build_files(files))?));
            parts.push((f.effect, Memory::of(&DROPEFFECT_COPY.0.to_le_bytes())?));
        }
        Content::Image { png, .. } => {
            parts.push((f.png, Memory::of(png)?));
            let p = image::decode_png(png)?;
            parts.push((CF_DIBV5.0 as u32, Memory::new(dib::V5 + p.bgra.len(), |m| dib::write_v5(p.w, p.h, &p.bgra, m))?));
        }
    }
    // Without an owner Windows does not promise to take anything.
    let owner = Window::new(&wide("writer"), Place::MessageOnly)?;
    let open = Clipboard::open(owner.0, WRITE_TRIES)?;
    // SAFETY: open, and owned by our window.
    unsafe { EmptyClipboard() }?;
    parts.into_iter().try_for_each(|(format, memory)| memory.give(&open, format))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_there_and_back() {
        let files = vec![PathBuf::from(r"C:\Grüße 🙂.txt"), PathBuf::from(r"\\srv\a b")];
        assert_eq!(parse_files(&build_files(&files)), Some(files));
        assert_eq!(parse_files(&build_files(&[])), None);
        let mut ansi = vec![0u8; 20];
        ansi[0] = 20;
        ansi.extend(b"C:\\a\0C:\\b\0\0rest");
        assert_eq!(parse_files(&ansi), Some(vec!["C:\\a".into(), "C:\\b".into()]));
        for n in 0..20 {
            assert_eq!(parse_files(&ansi[..n]), None);
        }
        ansi[3] = 255;
        assert_eq!(parse_files(&ansi), None, "names start outside");
    }

    #[test]
    fn text_ends_at_nul() {
        let b: Vec<u8> = "ä🙂\r\n\0rest".encode_utf16().chain([0xD800]).flat_map(u16::to_le_bytes).collect();
        assert_eq!(parse_text(&b), "ä🙂\r\n");
        assert_eq!(parse_text(&[0, 0xD8, 65, 0, 7]), "\u{FFFD}A");
    }

    #[test]
    fn exclusion() {
        let list = [" KeePass.exe".to_string(), "Bitwarden".into(), "".into()];
        assert!(excluded("keepass.exe", &list) && excluded("bitwarden.exe", &list));
        assert!(!excluded("code.exe", &list) && !excluded(".exe", &list));
    }
}
