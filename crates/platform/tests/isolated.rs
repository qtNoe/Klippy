//! Tests with a real clipboard and real windows, but not the user's: every window station has its own, and this program starts
//! itself again in another one before it does anything else. Every access checks that again.
use klippy_core::{Capture, Content};
use klippy_platform::*;
use std::cell::Cell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::READ_CONTROL;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Environment::GetCommandLineW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::WindowsProgramming::QueryProcessCycleTime;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{w, PCWSTR, PWSTR};

const TEXT: u32 = 13;
const DIB: u32 = 8;
const DIBV5: u32 = 17;
const HDROP: u32 = 15;

/// Name of the window station or desktop.
fn name(object: HANDLE) -> String {
    let mut name = [0u16; 128];
    unsafe { GetUserObjectInformationW(object, UOI_NAME, Some(name.as_mut_ptr().cast()), 256, None) }.unwrap();
    String::from_utf16_lossy(&name).trim_end_matches('\0').to_string()
}
fn station() -> String {
    name(HANDLE(unsafe { GetProcessWindowStation() }.unwrap().0))
}

/// Ends the program unless it is safely away from the user's clipboard.
fn check() {
    if station().eq_ignore_ascii_case("WinSta0") {
        eprintln!("still at the user's clipboard: stopping");
        std::process::exit(3);
    }
}

/// Makes the station and starts this program again inside it: threads begin where their process was started, so
/// moving over only later would leave them on the user's desktop.
fn start_elsewhere() -> i32 {
    const ALL: u32 = 0x37F | READ_CONTROL.0;
    let mut command: Vec<u16> = unsafe { GetCommandLineW().as_wide() }.iter().copied().chain([0]).collect();
    unsafe {
        // Only administrators may choose a name. Windows makes one up from the logon session; Git Bash hides its
        // consoles in the same one. Runs of this test must not meet there, so they wait for each other.
        let turn = CreateMutexW(None, false, w!(r"Local\KlippyTestClipboard")).unwrap();
        WaitForSingleObject(turn, 60_000);
        let (home, before) = (GetProcessWindowStation().unwrap(), GetClipboardSequenceNumber());
        let station = CreateWindowStationW(PCWSTR::null(), 0, ALL, None).unwrap();
        SetProcessWindowStation(station).unwrap();
        let _desktop = CreateDesktopW(w!("KlippyTest"), PCWSTR::null(), None, DESKTOP_CONTROL_FLAGS(0), 0x1FF, None).unwrap();
        let mut place: Vec<u16> = format!("{}\\KlippyTest\0", self::station()).encode_utf16().collect();
        std::env::set_var(INSIDE, "1");
        // There is one instance per folder, and the user's may be running.
        std::env::set_var("KLIPPY_HOME", std::env::temp_dir().join("klippy-isolated"));
        let start = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, lpDesktop: PWSTR(place.as_mut_ptr()), ..Default::default() };
        let mut child = PROCESS_INFORMATION::default();
        CreateProcessW(None, Some(PWSTR(command.as_mut_ptr())), None, None, true, Default::default(), None, None, &start, &mut child)
            .unwrap();
        WaitForSingleObject(child.hProcess, INFINITE);
        let mut code = 1;
        GetExitCodeProcess(child.hProcess, &mut code).unwrap();
        SetProcessWindowStation(home).unwrap();
        println!("changes of the user's clipboard meanwhile: {}", GetClipboardSequenceNumber() - before);
        code as i32
    }
}
const INSIDE: &str = "KLIPPY_TEST_INSIDE";

fn arrived() {
    let look_around = || {
        check();
        unsafe { GetSystemMetrics(SM_CXSCREEN) };
        assert_eq!(name(HANDLE(unsafe { GetThreadDesktop(GetCurrentThreadId()) }.unwrap().0)), "KlippyTest");
    };
    look_around();
    std::thread::spawn(look_around).join().unwrap();
    copy(&[]);
    assert_eq!(unsafe { CountClipboardFormats() }, 0);
    println!("isolated in {}", station());
}

fn format(name: &str) -> u32 {
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    unsafe { RegisterClipboardFormatW(PCWSTR(name.as_ptr())) }
}

fn open() {
    open_as(None);
}
fn open_as(owner: Option<HWND>) {
    check();
    for _ in 0..200 {
        if unsafe { OpenClipboard(owner) }.is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("clipboard stays closed");
}

/// Another program copies something.
fn copy(parts: &[(u32, Vec<u8>)]) {
    open();
    unsafe {
        EmptyClipboard().unwrap();
        for (format, data) in parts {
            let m = GlobalAlloc(GMEM_MOVEABLE, data.len()).unwrap();
            std::ptr::copy_nonoverlapping(data.as_ptr(), GlobalLock(m).cast(), data.len());
            let _ = GlobalUnlock(m);
            SetClipboardData(*format, Some(HANDLE(m.0))).unwrap();
        }
        CloseClipboard().unwrap();
    }
}

fn paste(format: u32) -> Option<Vec<u8>> {
    open();
    unsafe {
        let data = GetClipboardData(format).ok().map(|h| {
            let m = HGLOBAL(h.0);
            let v = std::slice::from_raw_parts(GlobalLock(m) as *const u8, GlobalSize(m)).to_vec();
            let _ = GlobalUnlock(m);
            v
        });
        CloseClipboard().unwrap();
        data
    }
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}
fn text(s: &str) -> Vec<(u32, Vec<u8>)> {
    vec![(TEXT, utf16(s))]
}
fn plain(s: &str) -> Content {
    Content::Text { text: s.into(), html: None, rtf: None }
}
/// A 32-bit picture whose colours depend on `seed`.
fn dib(w: i32, h: i32, seed: u8) -> Vec<u8> {
    let mut v: Vec<u8> = [40, w, h, 32 << 16 | 1, 0, 0, 0, 0, 0, 0].iter().flat_map(|n: &i32| n.to_le_bytes()).collect();
    v.extend((0..w * h).flat_map(|i| [i as u8 ^ seed, (i / w) as u8, seed, 0]));
    v
}


/// A program of our own name with a window, which offers its things only on demand and renders them all when it closes.
struct Program(HWND);
thread_local! {
    static ASKED: Cell<u32> = const { Cell::new(0) };
    /// What it does when somebody asks for its text.
    static RENDER: Cell<fn()> = const { Cell::new(|| ()) };
}
fn put(format: u32, data: &[u8]) {
    unsafe {
        let m = GlobalAlloc(GMEM_MOVEABLE, data.len()).unwrap();
        std::ptr::copy_nonoverlapping(data.as_ptr(), GlobalLock(m).cast(), data.len());
        let _ = GlobalUnlock(m);
        SetClipboardData(format, Some(HANDLE(m.0))).unwrap();
    }
}
impl Program {
    fn new() -> Program {
        unsafe extern "system" fn procedure(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            match m {
                WM_RENDERFORMAT => {
                    ASKED.set(ASKED.get() + 1);
                    RENDER.get()();
                }
                WM_RENDERALLFORMATS => {
                    open_as(Some(h));
                    if GetClipboardOwner() == Ok(h) {
                        RENDER.get()();
                    }
                    CloseClipboard().unwrap();
                }
                _ => return DefWindowProcW(h, m, w, l),
            }
            LRESULT(0)
        }
        check();
        ASKED.set(0);
        unsafe {
            let class = WNDCLASSW { lpfnWndProc: Some(procedure), lpszClassName: w!("KlippyTestProgram"), ..Default::default() };
            RegisterClassW(&class);
            let (style, ex) = Default::default();
            Program(CreateWindowExW(ex, class.lpszClassName, None, style, 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None).unwrap())
        }
    }
    /// `None`: on demand.
    fn copy(&self, parts: &[(u32, Option<Vec<u8>>)]) {
        open_as(Some(self.0));
        unsafe {
            EmptyClipboard().unwrap();
            for (format, data) in parts {
                match data {
                    Some(d) => put(*format, d),
                    None => drop(SetClipboardData(*format, None)),
                }
            }
            CloseClipboard().unwrap();
        }
    }
    /// Answers messages for this long.
    fn run(&self, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        let mut msg = MSG::default();
        while Instant::now() < end {
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&msg) };
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    fn close(self) {
        unsafe { DestroyWindow(self.0) }.unwrap();
    }
}
fn my_name() -> String {
    std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().to_lowercase()
}

struct Seen {
    events: Receiver<Capture>,
    watcher: Watcher,
}
impl Seen {
    fn new(rules: WatchRules) -> Seen {
        let (tx, events) = channel();
        let tx = Mutex::new(tx);
        let sink: Sink = Arc::new(move |e| {
            if let Event::Copied(c) = e {
                let _ = tx.lock().unwrap().send(c);
            }
        });
        Seen { events, watcher: Watcher::start(sink, rules).unwrap() }
    }
    fn next(&self) -> Capture {
        self.events.recv_timeout(Duration::from_secs(5)).expect("a copy")
    }
    fn nothing(&self) {
        let extra = self.events.recv_timeout(Duration::from_millis(350));
        assert!(extra.is_err(), "unexpected: {extra:?}");
    }
}
fn watch() -> Seen {
    Seen::new(WatchRules { max_bytes: 1 << 20, ..Default::default() })
}

fn copies_text() {
    let s = watch();
    let t = Instant::now();
    copy(&text("Grüße 🙂\r\nzwei"));
    let c = s.next();
    println!("  copy to event: {:?}", t.elapsed());
    assert_eq!(c.content, plain("Grüße 🙂\r\nzwei"));
    let me = std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().to_lowercase();
    // The test copies without a window, and nothing is in front on this desktop.
    assert!(c.source.is_none() || c.source == Some(me), "{:?}", c.source);
    assert!(c.at > 1_700_000_000_000);
    s.nothing();
}

fn copies_formatted_text() {
    let s = watch();
    let html = b"Version:0.9\r\nStartHTML:0<b>x</b>".to_vec();
    let rtf = br"{\rtf1 x}".to_vec();
    copy(&[
        (TEXT, utf16("x")),
        (format("HTML Format"), [&html[..], b"\0junk"].concat()),
        (format("Rich Text Format"), [&rtf[..], b"\0"].concat()),
        (DIB, dib(4, 4, 1)),
    ]);
    assert_eq!(s.next().content, Content::Text { text: "x".into(), html: Some(html), rtf: Some(rtf) });
    s.nothing();
}

fn copies_files() {
    let s = watch();
    let mut data = vec![20u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0];
    data.extend(utf16("C:\\ä.txt\0D:\\x y"));
    data.extend([0, 0]);
    copy(&[(HDROP, data), (TEXT, utf16("not me"))]);
    assert_eq!(s.next().content, Content::Files(vec!["C:\\ä.txt".into(), "D:\\x y".into()]));
}

fn copies_pictures() {
    let s = watch();
    copy(&[(DIB, dib(30, 20, 7))]);
    let Content::Image { png, w, h } = s.next().content else { panic!("no picture") };
    assert_eq!((w, h), (30, 20));
    assert!(png.starts_with(b"\x89PNG"));
    // The PNG a program offers is kept as it is, without the memory behind it.
    copy(&[(DIB, dib(9, 9, 1)), (format("PNG"), [&png[..], &[0; 9]].concat())]);
    assert_eq!(s.next().content, Content::Image { png: png.clone(), w: 30, h: 20 });
    // A broken one is not; Word gives a lone picture a blank as its text.
    copy(&[(TEXT, utf16(" ")), (format("PNG"), b"broken".to_vec()), (DIB, dib(9, 9, 1))]);
    assert!(matches!(s.next().content, Content::Image { w: 9, h: 9, .. }));
    s.nothing();
}

fn respects_privacy() {
    let s = watch();
    for mark in ["ExcludeClipboardContentFromMonitorProcessing", "Clipboard Viewer Ignore"] {
        copy(&[(TEXT, utf16("secret")), (format(mark), vec![0])]);
        s.nothing();
    }
    copy(&[(TEXT, utf16("secret")), (format("CanIncludeInClipboardHistory"), vec![0, 0, 0, 0])]);
    s.nothing();
    copy(&[(TEXT, utf16("public")), (format("CanIncludeInClipboardHistory"), vec![1, 0, 0, 0])]);
    assert_eq!(s.next().content, plain("public"));
}

/// The data of a private copy is offered only on demand, so it would show if anybody asked for it.
fn never_reads_private_data() {
    thread_local!(static ASKED: Cell<u32> = const { Cell::new(0) });
    unsafe extern "system" fn source(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if m == WM_RENDERFORMAT {
            ASKED.set(ASKED.get() + 1);
        }
        DefWindowProcW(h, m, w, l)
    }
    let s = watch();
    check();
    unsafe {
        let class = WNDCLASSW { lpfnWndProc: Some(source), lpszClassName: w!("KlippyTestSource"), ..Default::default() };
        RegisterClassW(&class);
        let window = CreateWindowExW(
            Default::default(),
            class.lpszClassName,
            None,
            Default::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
        .unwrap();
        for private in [true, false] {
            OpenClipboard(Some(window)).unwrap();
            EmptyClipboard().unwrap();
            let _ = SetClipboardData(TEXT, None);
            if private {
                let _ = SetClipboardData(format("ExcludeClipboardContentFromMonitorProcessing"), None);
            }
            CloseClipboard().unwrap();
            let end = Instant::now() + Duration::from_millis(400);
            let mut msg = MSG::default();
            while Instant::now() < end {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(ASKED.get() > 0, !private, "asked {} times, private: {private}", ASKED.get());
        }
        DestroyWindow(window).unwrap();
    }
    s.nothing();
}

fn follows_the_rules() {
    let s = watch();
    s.watcher.set_rules(WatchRules { paused: true, max_bytes: 100, ..Default::default() });
    copy(&text("paused"));
    s.nothing();
    s.watcher.set_rules(WatchRules { max_bytes: 100, ..Default::default() });
    copy(&text(&"x".repeat(100)));
    copy(&[(DIB, dib(100, 100, 3))]);
    s.nothing();
    copy(&text("small"));
    assert_eq!(s.next().content, plain("small"));
    // Formatting that is too large goes, its text stays.
    copy(&[(TEXT, utf16("a")), (format("HTML Format"), vec![b'x'; 101])]);
    assert_eq!(s.next().content, plain("a"));
}

/// Needs a clipboard owner with a known name: a window of this program.
fn excludes_programs() {
    let me = std::env::current_exe().unwrap().file_stem().unwrap().to_string_lossy().to_uppercase();
    let s = Seen::new(WatchRules { excluded: vec![me.clone()], ..Default::default() });
    let owned = |t: &str| unsafe {
        check();
        let window =
            CreateWindowExW(Default::default(), w!("STATIC"), None, Default::default(), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)
                .unwrap();
        OpenClipboard(Some(window)).unwrap();
        EmptyClipboard().unwrap();
        let data = utf16(t);
        let m = GlobalAlloc(GMEM_MOVEABLE, data.len()).unwrap();
        std::ptr::copy_nonoverlapping(data.as_ptr(), GlobalLock(m).cast(), data.len());
        let _ = GlobalUnlock(m);
        SetClipboardData(TEXT, Some(HANDLE(m.0))).unwrap();
        CloseClipboard().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        DestroyWindow(window).unwrap();
    };
    owned("excluded");
    s.nothing();
    s.watcher.set_rules(WatchRules::default());
    owned("allowed");
    assert_eq!(s.next().source, Some(format!("{}.exe", me.to_lowercase())));
}

fn one_copy_is_one_event() {
    let s = watch();
    // Several changes for one copy, the last one complete.
    copy(&text("a"));
    std::thread::sleep(Duration::from_millis(20));
    copy(&text("ab"));
    std::thread::sleep(Duration::from_millis(30));
    copy(&text("abc"));
    assert_eq!(s.next().content, plain("abc"));
    // The same again a little later.
    std::thread::sleep(Duration::from_millis(200));
    copy(&text("abc"));
    s.nothing();
    // But later still it is a copy of its own.
    std::thread::sleep(Duration::from_millis(1000));
    copy(&text("abc"));
    assert_eq!(s.next().content, plain("abc"));
    // Quickly one after the other, but different: all of them, in order.
    for n in 0..5 {
        copy(&text(&n.to_string()));
        std::thread::sleep(Duration::from_millis(130));
    }
    for n in 0..5 {
        assert_eq!(s.next().content, plain(&n.to_string()));
    }
    s.nothing();
}

fn a_busy_program_does_not_hold_us_up_forever() {
    let s = watch();
    let start = Instant::now();
    let mut n = 0;
    let got = loop {
        copy(&text(&format!("frame {n}")));
        n += 1;
        if let Ok(c) = s.events.try_recv() {
            break c;
        }
        assert!(start.elapsed() < Duration::from_secs(3));
        std::thread::sleep(Duration::from_millis(15));
    };
    assert!(matches!(got.content, Content::Text { .. }));
}

fn waits_for_a_clipboard_in_use() {
    let s = watch();
    copy(&text("patience"));
    open();
    std::thread::sleep(Duration::from_millis(600));
    unsafe { CloseClipboard() }.unwrap();
    assert_eq!(s.next().content, plain("patience"));
}

fn writes_everything_back() {
    let s = watch();
    let html = b"Version:0.9<b>x</b>".to_vec();
    let rich = Content::Text { text: "ä\nb".into(), html: Some(html.clone()), rtf: Some(b"{\\rtf1}".to_vec()) };
    write_clipboard(&rich, false).unwrap();
    assert_eq!(paste(TEXT).unwrap(), utf16("ä\nb"));
    assert_eq!(paste(format("HTML Format")).unwrap(), [&html[..], b"\0"].concat());
    assert_eq!(paste(format("Rich Text Format")).unwrap(), b"{\\rtf1}\0");
    write_clipboard(&rich, true).unwrap();
    assert_eq!(paste(TEXT).unwrap(), utf16("ä\nb"));
    assert_eq!(paste(format("HTML Format")), None);

    let files = Content::Files(vec![PathBuf::from("C:\\a b.txt"), PathBuf::from("C:\\ä")]);
    write_clipboard(&files, false).unwrap();
    assert!(paste(HDROP).unwrap().ends_with(&[&utf16("C:\\a b.txt")[..], &utf16("C:\\ä"), &[0, 0]].concat()));
    assert_eq!(paste(format("Preferred DropEffect")).unwrap(), [1, 0, 0, 0]);
    write_clipboard(&files, true).unwrap();
    assert_eq!(paste(TEXT).unwrap(), utf16("C:\\a b.txt\r\nC:\\ä"));
    s.nothing();

    copy(&[(DIB, dib(31, 17, 5))]);
    let picture = s.next().content;
    write_clipboard(&picture, false).unwrap();
    let Content::Image { png, .. } = &picture else { panic!("no picture") };
    assert_eq!(&paste(format("PNG")).unwrap(), png);
    let v5 = paste(DIBV5).unwrap();
    assert_eq!(v5[..12], [&124u32.to_le_bytes()[..], &31u32.to_le_bytes(), &17u32.to_le_bytes()].concat());
    // Bottom row first, as in the original, now with an opaque alpha channel.
    let original: Vec<u8> = dib(31, 17, 5)[40..].chunks(4).flat_map(|p| [p[0], p[1], p[2], 255]).collect();
    assert!(v5[124..] == original);
    s.nothing();

    // What another program copies next is seen again.
    copy(&text("next"));
    assert_eq!(s.next().content, plain("next"));
}

fn large_pictures() {
    let s = Seen::new(WatchRules { max_bytes: 64 << 20, ..Default::default() });
    let data = dib(3840, 2160, 9);
    copy(&[(DIB, data)]);
    let t = Instant::now();
    let c = s.next().content;
    let Content::Image { png, w: 3840, h: 2160 } = &c else { panic!("no picture") };
    println!("  4K: {:?} from copy to event, {} KB", t.elapsed(), png.len() / 1024);
    let t = Instant::now();
    write_clipboard(&c, false).unwrap();
    println!("  4K: {:?} to write it back", t.elapsed());
    s.nothing();
}

/// The mark is there only once somebody asks for the text.
fn respects_a_mark_that_comes_with_the_text() {
    let s = watch();
    let p = Program::new();
    for mark in ["ExcludeClipboardContentFromMonitorProcessing", "CanIncludeInClipboardHistory"] {
        thread_local!(static MARK: Cell<u32> = const { Cell::new(0) });
        MARK.set(format(mark));
        RENDER.set(|| {
            put(TEXT, &utf16("secret"));
            put(MARK.get(), &[0; 4]);
        });
        ASKED.set(0);
        p.copy(&[(TEXT, None)]);
        p.run(250);
        assert_eq!(ASKED.get(), 1);
        s.nothing();
    }
}

/// `CanIncludeInClipboardHistory` should be a number of four bytes, but who knows.
fn respects_privacy_of_any_size() {
    let s = watch();
    // Not an empty one: Windows does not take a block without a byte.
    for (value, public) in [(vec![0], false), (vec![0; 9], false), (vec![1], true), (vec![0, 0, 0, 0, 1], false)] {
        for first in [true, false] {
            let mut parts = vec![(TEXT, utf16(&format!("{value:?} {first}")))];
            parts.insert(!first as usize, (format("CanIncludeInClipboardHistory"), value.clone()));
            copy(&parts);
            if public {
                assert_eq!(s.next().content, plain(&format!("{value:?} {first}")));
            } else {
                s.nothing();
            }
        }
    }
}

/// A program that closes writes down what it had only promised. That is a change without an owner, but not a new copy.
fn a_program_that_closes_copies_nothing() {
    RENDER.set(|| put(TEXT, &utf16("mine")));
    let s = Seen::new(WatchRules { excluded: vec![my_name()], ..Default::default() });
    let p = Program::new();
    p.copy(&[(TEXT, None)]);
    p.run(200);
    p.close();
    s.nothing();
    // Nor right after copying.
    let p = Program::new();
    p.copy(&[(TEXT, None)]);
    p.run(20);
    p.close();
    s.nothing();

    // Copied during a pause and closed after it.
    s.watcher.set_rules(WatchRules { paused: true, ..Default::default() });
    let p = Program::new();
    p.copy(&[(TEXT, None)]);
    p.run(200);
    s.watcher.set_rules(WatchRules::default());
    p.close();
    s.nothing();

    // Copied and kept long ago; perhaps the user has deleted it since.
    let p = Program::new();
    p.copy(&[(TEXT, None)]);
    p.run(1300);
    assert_eq!(s.next().source, Some(my_name()));
    p.close();
    s.nothing();

    // Whoever copies something and closes at once has copied it all the same.
    copy(&text("between"));
    s.next();
    let p = Program::new();
    p.copy(&[(TEXT, None)]);
    p.run(20);
    p.close();
    let c = s.next();
    assert_eq!((c.content, c.source), (plain("mine"), Some(my_name())));

    // And after all that a copy without an owner is seen, even of the same.
    s.watcher.set_rules(WatchRules { excluded: vec![my_name()], ..Default::default() });
    let p = Program::new();
    p.copy(&text("mine").into_iter().map(|(f, d)| (f, Some(d))).collect::<Vec<_>>());
    p.run(200);
    p.close();
    copy(&text("mine"));
    assert_eq!(s.next().content, plain("mine"));
}

/// An excluded program copies while we are waiting for the clipboard that somebody else has just used.
fn a_copy_that_gets_in_between_keeps_its_source() {
    let s = Seen::new(WatchRules { excluded: vec![my_name()], ..Default::default() });
    let p = Program::new();
    copy(&text("harmless"));
    // While it is open, we want to read "harmless" and wait.
    std::thread::sleep(Duration::from_millis(40));
    open_as(Some(p.0));
    std::thread::sleep(Duration::from_millis(80));
    unsafe { EmptyClipboard() }.unwrap();
    put(TEXT, &utf16("secret"));
    unsafe { CloseClipboard() }.unwrap();
    p.run(200);
    s.nothing();
    p.close();
}

/// So often that there is never a quiet moment, and hardly time for a timer.
fn a_very_busy_program_does_not_hold_us_up_either() {
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) }.unwrap();
    let s = watch();
    let (start, mut n) = (Instant::now(), 0);
    while s.events.try_recv().is_err() && start.elapsed() < Duration::from_secs(2) {
        copy(&text(&format!("frame {n}")));
        n += 1;
        while start.elapsed() < Duration::from_millis(n * 4) {
            std::hint::spin_loop();
        }
    }
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_NORMAL) }.unwrap();
    println!("  read after {:?} and {n} copies", start.elapsed());
    assert!(start.elapsed() < Duration::from_millis(1000));
}

fn writing_waits_for_a_clipboard_in_use() {
    open();
    let writer = std::thread::spawn(|| write_clipboard(&plain("patience"), false));
    std::thread::sleep(Duration::from_millis(400));
    unsafe { CloseClipboard() }.unwrap();
    writer.join().unwrap().unwrap();
    assert_eq!(paste(TEXT).unwrap(), utf16("patience"));
}

/// Everything that is opened, locked, allocated or created is given back.
fn leaks_nothing() {
    use windows::Win32::System::ProcessStatus::*;
    let used = || unsafe {
        let (mut handles, me) = (0, GetCurrentProcess());
        GetProcessHandleCount(me, &mut handles).unwrap();
        let mut m = PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
        GetProcessMemoryInfo(me, (&mut m as *mut PROCESS_MEMORY_COUNTERS_EX).cast(), m.cb).unwrap();
        (handles, GetGuiResources(me, GR_GDIOBJECTS), GetGuiResources(me, GR_USEROBJECTS), m.PrivateUsage >> 10)
    };
    let s = watch();
    let big = "x".repeat(200_000);
    let mut round = |n: u8| {
        copy(&[(DIB, dib(300, 200, n))]);
        let picture = s.next().content;
        copy(&[(TEXT, utf16(&format!("{n}{big}"))), (format("HTML Format"), vec![b'h'; 200_000])]);
        let words = s.next().content;
        for c in [&picture, &words, &Content::Files(vec![PathBuf::from("C:\\a"); 5000])] {
            write_clipboard(c, false).unwrap();
        }
        let broken = Content::Image { png: b"broken".to_vec(), w: 1, h: 1 };
        assert!(write_clipboard(&broken, false).is_err());
    };
    (0..10).for_each(&mut round);
    let before = used();
    (10..40).for_each(&mut round);
    let after = used();
    println!("  handles, GDI, USER, KB: {before:?} -> {after:?}");
    assert!(after.0 < before.0 + 10 && after.1 < before.1 + 5 && after.2 < before.2 + 5 && after.3 < before.3 + 4096);
}

/// There is no taskbar here, as right after logging on.
fn tray_without_a_taskbar() {
    let (tx, rx) = channel();
    let tx = Mutex::new(tx);
    let sink: Sink = Arc::new(move |e| tx.lock().unwrap().send(matches!(e, Event::Theme)).unwrap());
    let state = TrayState { paused: false, autostart: false, german: true };
    let start = Instant::now();
    let tray = Tray::new(sink, state).unwrap();
    assert!(start.elapsed() < Duration::from_millis(200), "{:?}", start.elapsed());
    tray.update(TrayState { paused: true, ..state });
    // Nothing has really changed, so there is nothing to tell.
    let window = unsafe { FindWindowW(w!("Klippy.Worker"), w!("tray")) }.unwrap();
    for _ in 0..10 {
        unsafe { SendMessageW(window, WM_SETTINGCHANGE, None, None) };
    }
    assert!(rx.recv_timeout(Duration::from_millis(400)).is_err());
    let start = Instant::now();
    drop(tray);
    assert!(start.elapsed() < Duration::from_millis(500), "{:?}", start.elapsed());
}

/// Several threads and windows, and not one of them does anything.
fn idle_costs_nothing() {
    let cycles = || {
        let mut c = 0;
        unsafe { QueryProcessCycleTime(GetCurrentProcess(), &mut c) }.unwrap();
        c
    };
    let _s = watch();
    let _first = single_instance(Arc::new(|_| {})).expect("only one here");
    let _ = Target::current();
    std::thread::sleep(Duration::from_millis(500));
    let before = cycles();
    std::thread::sleep(Duration::from_millis(1500));
    let used = cycles() - before;
    println!("  {used} cycles in 1.5 s");
    assert!(used < 2_000_000);
}

/// Windows gives no hotkeys to a desktop that nobody sits in front of. That must be an error and nothing worse.
fn a_shortcut_that_is_not_available() {
    let start = Instant::now();
    for _ in 0..5 {
        assert!(Keys::start(Arc::new(|_| {}), false).is_err());
    }
    assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
}

fn ends_cleanly() {
    for _ in 0..20 {
        let s = watch();
        copy(&text("x"));
        drop(s);
    }
}

fn main() {
    // `cargo test -- --list` and the like.
    if std::env::args().any(|a| a == "--list") {
        return;
    }
    if std::env::var_os(INSIDE).is_none() {
        std::process::exit(start_elsewhere());
    }
    arrived();
    let only = std::env::args().skip(1).find(|a| !a.starts_with('-'));
    let tests: &[(&str, fn())] = &[
        ("copies_text", copies_text),
        ("copies_formatted_text", copies_formatted_text),
        ("copies_files", copies_files),
        ("copies_pictures", copies_pictures),
        ("respects_privacy", respects_privacy),
        ("never_reads_private_data", never_reads_private_data),
        ("follows_the_rules", follows_the_rules),
        ("excludes_programs", excludes_programs),
        ("one_copy_is_one_event", one_copy_is_one_event),
        ("a_busy_program_does_not_hold_us_up_forever", a_busy_program_does_not_hold_us_up_forever),
        ("waits_for_a_clipboard_in_use", waits_for_a_clipboard_in_use),
        ("writes_everything_back", writes_everything_back),
        ("large_pictures", large_pictures),
        ("respects_a_mark_that_comes_with_the_text", respects_a_mark_that_comes_with_the_text),
        ("respects_privacy_of_any_size", respects_privacy_of_any_size),
        ("a_program_that_closes_copies_nothing", a_program_that_closes_copies_nothing),
        ("a_copy_that_gets_in_between_keeps_its_source", a_copy_that_gets_in_between_keeps_its_source),
        ("a_very_busy_program_does_not_hold_us_up_either", a_very_busy_program_does_not_hold_us_up_either),
        ("writing_waits_for_a_clipboard_in_use", writing_waits_for_a_clipboard_in_use),
        ("leaks_nothing", leaks_nothing),
        ("tray_without_a_taskbar", tray_without_a_taskbar),
        ("idle_costs_nothing", idle_costs_nothing),
        ("a_shortcut_that_is_not_available", a_shortcut_that_is_not_available),
        ("ends_cleanly", ends_cleanly),
    ];
    let mut failed = 0;
    for (name, test) in tests.iter().filter(|t| only.as_ref().is_none_or(|o| t.0.contains(o.as_str()))) {
        let ok = catch_unwind(AssertUnwindSafe(test)).is_ok();
        println!("test {name} ... {}", if ok { "ok" } else { "FAILED" });
        failed += !ok as i32;
    }
    copy(&[]);
    std::process::exit(failed.min(1));
}
