//! The program the user works in: remember it, give it the focus back, paste or type into it.
use crate::keys::{is_down, send, stroke, tap};
use crate::win::{Handle, OWN_INPUT};
use crate::{caret, Area, Pasted};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Security::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// The window the user was working in when the shortcut was pressed.
#[derive(Clone, Debug)]
pub struct Target {
    hwnd: isize,
    process: u32,
    thread: u32,
    /// The part of the window that had the keyboard.
    focus: isize,
    caret: Option<Area>,
    ask: Option<Arc<caret::Ask>>,
}

impl Target {
    /// Call before showing our own window.
    pub fn current() -> Target {
        // SAFETY: returns a handle or nothing.
        Self::of(unsafe { GetForegroundWindow() })
    }

    fn of(hwnd: HWND) -> Target {
        let mut process = 0;
        // SAFETY: writes to a local; 0 for a window that does not exist.
        let thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process)) };
        if thread == 0 || is_taskbar(hwnd) {
            return Target { hwnd: 0, process, thread, focus: 0, caret: None, ask: None };
        }
        let (focus, caret) = caret::of_thread(thread);
        // Asking our own process would only wait for the thread that asks.
        let ask = if caret.is_none() && process != std::process::id() {
            caret::ask(if focus != 0 { focus } else { hwnd.0 as isize })
        } else {
            None
        };
        Target { hwnd: hwnd.0 as isize, process, thread, focus, caret, ask }
    }

    /// The text caret, if the program tells. Answers within about 15 ms after `current` or gives up.
    pub fn caret(&self) -> Option<Area> {
        self.caret.or_else(|| self.ask.as_ref()?.wait())
    }

    /// Gives the focus back, waits until the window has it and all keys are up, presses Ctrl+V.
    /// Runs on its own thread; `done` is called there. Best called while our own window still has the focus: a key
    /// that is still held then repeats there and not in the other program.
    pub fn paste(&self, done: Box<dyn FnOnce(Pasted) + Send>) {
        let (ctrl, v) = (VK_CONTROL.0, VK_V.0);
        self.send(vec![stroke(ctrl, false), stroke(v, false), stroke(v, true), stroke(ctrl, true)], done);
    }

    /// The same, but types the characters themselves. The clipboard keeps what is on it.
    pub fn type_text(&self, text: &str, done: Box<dyn FnOnce(Pasted) + Send>) {
        self.send(typed(text), done);
    }

    fn send(&self, input: Vec<INPUT>, done: Box<dyn FnOnce(Pasted) + Send>) {
        // Should there be no thread to be had, the closure is dropped, and `Answer` with it; nothing is typed.
        let _ = std::thread::Builder::new().name("klippy-paste".into()).spawn(self.work(input, done));
    }

    fn work(&self, input: Vec<INPUT>, done: Box<dyn FnOnce(Pasted) + Send>) -> impl FnOnce() + Send + 'static {
        let (target, mut answer) = (self.clone(), Answer(Some(done)));
        move || answer.give(run(&mut Live { start: Instant::now(), target, input }))
    }
}

/// Calls `done` once, whatever happens: until then our own window, by now invisible, holds on to the keyboard.
struct Answer(Option<Box<dyn FnOnce(Pasted) + Send>>);
impl Answer {
    fn give(&mut self, p: Pasted) {
        if let Some(done) = self.0.take() {
            done(p);
        }
    }
}
impl Drop for Answer {
    fn drop(&mut self) {
        self.give(Pasted::Lost);
    }
}

/// In front after a click on our icon in it, but there is nothing to write in.
fn is_taskbar(hwnd: HWND) -> bool {
    let mut name = [0u16; 32];
    // SAFETY: writes to a local.
    let len = unsafe { GetClassNameW(hwnd, &mut name) }.max(0) as usize;
    ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"].contains(&String::from_utf16_lossy(&name[..len]).as_str())
}

/// Launchers hide when they lose the keyboard, the Start menu is cloaked, and a dialog locks the window it belongs to.
/// Windows would bring all of them to the front, and what we type there would be gone.
fn reachable(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: writes to a local of the size given; a stale handle only makes the calls fail.
    unsafe {
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size_of::<u32>() as u32);
        cloaked == 0 && IsWindowVisible(hwnd).as_bool() && IsWindowEnabled(hwnd).as_bool()
    }
}

/// The keys that write a text: one for each unit of UTF-16. All of it goes to Windows in one piece, so that nothing
/// comes between the halves of a character or the parts of an emoji.
fn typed(text: &str) -> Vec<INPUT> {
    let key = |unit: u16, up: KEYBD_EVENT_FLAGS| {
        let ki = KEYBDINPUT { wScan: unit, dwFlags: KEYEVENTF_UNICODE | up, dwExtraInfo: OWN_INPUT, ..Default::default() };
        INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } }
    };
    text.encode_utf16().flat_map(|unit| [key(unit, KEYBD_EVENT_FLAGS(0)), key(unit, KEYEVENTF_KEYUP)]).collect()
}

/// Everything `run` needs to know and do, so that it can be tested without a desktop.
trait Desk {
    /// Milliseconds.
    fn now(&self) -> u64;
    fn pause(&mut self);
    /// Still there, and something can be written in it.
    fn exists(&self) -> bool;
    fn elevated(&self) -> bool;
    fn keys_held(&self) -> bool;
    fn in_front(&self) -> bool;
    fn has_keyboard(&self) -> bool;
    fn bring_to_front(&mut self);
    fn press(&mut self) -> bool;
}

/// How long somebody may keep Enter down before we give up.
const KEYS: u64 = 1500;
const FRONT: u64 = 250;
const KEYBOARD: u64 = 120;

fn wait<D: Desk>(d: &mut D, limit: u64, ready: impl Fn(&D) -> bool) -> bool {
    let start = d.now();
    while !ready(d) {
        if d.now() - start >= limit {
            return false;
        }
        d.pause();
    }
    true
}

fn run<D: Desk>(d: &mut D) -> Pasted {
    // First of all: as soon as we answer, our window goes, and a held Enter repeats in whatever comes to the front then.
    let released = wait(d, KEYS, |d| !d.keys_held());
    if !d.exists() {
        return Pasted::Lost;
    }
    if d.elevated() {
        d.bring_to_front();
        return Pasted::Elevated;
    }
    // Twice, because the window that was in front a moment ago may just be busy closing.
    let mut front = d.in_front();
    for _ in 0..2 {
        if !front {
            d.bring_to_front();
            front = wait(d, FRONT, D::in_front);
        }
    }
    if !released || !front {
        return Pasted::Lost;
    }
    // Windows gives the keyboard to the window first and only then to the text field in it.
    wait(d, KEYBOARD, D::has_keyboard);
    // Somebody may have pressed something or changed the window in the meantime.
    if !wait(d, KEYS, |d| !d.keys_held()) || !d.in_front() || !d.press() {
        return Pasted::Lost;
    }
    Pasted::Yes
}

struct Live {
    start: Instant,
    target: Target,
    /// The keys to press once everything is ready.
    input: Vec<INPUT>,
}
impl Live {
    fn hwnd(&self) -> HWND {
        HWND(self.target.hwnd as _)
    }
}
impl Desk for Live {
    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    fn pause(&mut self) {
        std::thread::sleep(Duration::from_millis(3));
    }
    fn exists(&self) -> bool {
        let mut process = 0;
        // SAFETY: writes to a local. The process is compared because Windows uses window handles again.
        let thread = unsafe { GetWindowThreadProcessId(self.hwnd(), Some(&mut process)) };
        thread != 0 && thread == self.target.thread && process == self.target.process && reachable(self.hwnd())
    }
    fn elevated(&self) -> bool {
        above_us(self.target.process)
    }
    fn keys_held(&self) -> bool {
        // Digits because of Ctrl+1 to Ctrl+9.
        [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN, VK_RETURN, VK_V]
            .iter()
            .map(|k| k.0)
            .chain(VK_0.0..=VK_9.0)
            .chain(VK_NUMPAD0.0..=VK_NUMPAD9.0)
            .any(is_down)
    }
    fn in_front(&self) -> bool {
        // SAFETY: returns a handle or nothing.
        self.exists() && unsafe { GetForegroundWindow() } == self.hwnd()
    }
    fn has_keyboard(&self) -> bool {
        let focus = caret::of_thread(self.target.thread).0;
        focus != 0 && (focus == self.target.focus || self.target.focus == 0)
    }
    fn bring_to_front(&mut self) {
        focus(self.target.hwnd);
    }
    fn press(&mut self) -> bool {
        send(&self.input)
    }
}

/// Whether Windows would throw away what we type there: it does for programs with more rights than we have.
fn above_us(process: u32) -> bool {
    match (integrity(process), integrity(std::process::id())) {
        (Some(theirs), Some(ours)) => theirs > ours,
        // We may not even look: that is no ordinary program.
        _ => true,
    }
}

/// How much Windows trusts a process: 0x2000 for ordinary ones, 0x3000 for an administrator's.
fn integrity(process: u32) -> Option<u32> {
    // SAFETY: the buffer is large and aligned enough for a label with a SID; the SID points into it.
    unsafe {
        let process = Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?);
        let mut token = Default::default();
        OpenProcessToken(process.0, TOKEN_QUERY, &mut token).ok()?;
        let token = Handle(token);
        let (mut label, mut len) = ([0u64; 16], 0);
        GetTokenInformation(token.0, TokenIntegrityLevel, Some(label.as_mut_ptr().cast()), size_of_val(&label) as u32, &mut len).ok()?;
        let sid = (*label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        let last = (*GetSidSubAuthorityCount(sid)).checked_sub(1)?;
        Some(*GetSidSubAuthority(sid, last as u32))
    }
}

/// Bring a window to the front, reliably, right after the shortcut. Windows allows this only to the program that got
/// the last input, and a keyboard hook does not count as getting it.
pub fn focus(hwnd: isize) -> bool {
    let window = HWND(hwnd as _);
    // SAFETY: plain calls with a handle, possibly stale, which only makes them fail.
    let front = || unsafe { GetForegroundWindow() } == window;
    // SAFETY: as above.
    let try_it = || unsafe { SetForegroundWindow(window) }.as_bool() && front();
    if front() {
        return true;
    }
    // A mouse that does not move: does nothing, but makes us the last one with input.
    let mi = MOUSEINPUT { dwExtraInfo: OWN_INPUT, ..Default::default() };
    send(&[INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } }]);
    if try_it() {
        return true;
    }
    // Windows documents that whoever gets a hotkey may come to the front. So give ourselves one.
    own_hotkey() && try_it()
}

/// Registers a hotkey on a key that does not exist, presses it and waits for it to arrive.
fn own_hotkey() -> bool {
    /// Unassigned, and not the one `keys` uses.
    const KEY: u16 = 0x9F;
    const ID: i32 = 0x4B4C;
    // The user usually still holds Win.
    let mut mods = MOD_NOREPEAT;
    for (keys, m) in [([VK_LWIN, VK_RWIN], MOD_WIN), ([VK_CONTROL; 2], MOD_CONTROL), ([VK_SHIFT; 2], MOD_SHIFT), ([VK_MENU; 2], MOD_ALT)] {
        if keys.iter().any(|k| is_down(k.0)) {
            mods |= m;
        }
    }
    // SAFETY: registered for this thread and taken back on this thread.
    unsafe {
        if RegisterHotKey(None, ID, mods, KEY as u32).is_err() {
            return false;
        }
        tap(KEY);
        let came = hotkey_came(ID);
        let _ = UnregisterHotKey(None, ID);
        came
    }
}

fn hotkey_came(id: i32) -> bool {
    let start = Instant::now();
    let mut msg = MSG::default();
    // SAFETY: `msg` is a local.
    unsafe {
        loop {
            if PeekMessageW(&mut msg, None, WM_HOTKEY, WM_HOTKEY, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    // Comes no matter what is asked for. It is meant for the message loop of this thread.
                    PostQuitMessage(msg.wParam.0 as i32);
                    return false;
                }
                if msg.wParam.0 == id as usize {
                    return true;
                }
            }
            if start.elapsed() > Duration::from_millis(60) {
                return false;
            }
            MsgWaitForMultipleObjects(None, false, 10, QS_HOTKEY);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A desktop on paper. Times are in milliseconds, `None` means never.
    struct Paper {
        time: u64,
        gone: bool,
        elevated: bool,
        keys_up: Option<u64>,
        /// How long the window takes to come to the front.
        slow: Option<u64>,
        asked: Option<u64>,
        in_front: bool,
        keyboard: Option<u64>,
        /// Somebody clicks into another window.
        stolen: Option<u64>,
        log: Vec<&'static str>,
    }
    impl Paper {
        fn new() -> Self {
            Paper {
                time: 0,
                gone: false,
                elevated: false,
                keys_up: Some(0),
                slow: Some(0),
                asked: None,
                in_front: false,
                keyboard: Some(0),
                stolen: None,
                log: vec![],
            }
        }
        fn past(&self, t: Option<u64>) -> bool {
            t.is_some_and(|t| self.time >= t)
        }
        fn paste(&mut self) -> Pasted {
            run(self)
        }
    }
    impl Desk for Paper {
        fn now(&self) -> u64 {
            self.time
        }
        fn pause(&mut self) {
            self.time += 3;
        }
        fn exists(&self) -> bool {
            !self.gone
        }
        fn elevated(&self) -> bool {
            self.elevated
        }
        fn keys_held(&self) -> bool {
            !self.past(self.keys_up)
        }
        fn in_front(&self) -> bool {
            let came = self.asked.is_some_and(|a| self.past(self.slow.map(|s| a + s)));
            (self.in_front || came) && !self.past(self.stolen)
        }
        fn has_keyboard(&self) -> bool {
            self.past(self.keyboard)
        }
        fn bring_to_front(&mut self) {
            assert!(!self.keys_held() || self.time >= KEYS, "a held Enter would repeat in the other program");
            self.asked.get_or_insert(self.time);
            self.log.push("front");
        }
        fn press(&mut self) -> bool {
            assert!(!self.keys_held() && self.in_front());
            self.log.push("press");
            true
        }
    }

    #[test]
    fn pastes() {
        let mut d = Paper { keys_up: Some(80), slow: Some(30), keyboard: Some(140), ..Paper::new() };
        assert_eq!(d.paste(), Pasted::Yes);
        assert_eq!(d.log, ["front", "press"]);
        assert!(d.time >= 140 && d.time < 150, "{}", d.time);
    }

    #[test]
    fn at_once_when_everything_is_ready() {
        let mut d = Paper { in_front: true, ..Paper::new() };
        assert_eq!(d.paste(), Pasted::Yes);
        assert_eq!((d.time, &d.log[..]), (0, &["press"][..]));
    }

    #[test]
    fn unknown_text_field_is_no_reason_to_give_up() {
        let mut d = Paper { keyboard: None, ..Paper::new() };
        assert_eq!(d.paste(), Pasted::Yes);
    }

    #[test]
    fn never_types_into_the_wrong_window() {
        let mut d = Paper { slow: None, ..Paper::new() };
        assert_eq!((d.paste(), &d.log[..]), (Pasted::Lost, &["front", "front"][..]));
        let mut d = Paper { stolen: Some(50), keyboard: Some(60), ..Paper::new() };
        assert_eq!((d.paste(), &d.log[..]), (Pasted::Lost, &["front"][..]));
        let mut d = Paper { gone: true, ..Paper::new() };
        assert_eq!((d.paste(), d.log.len()), (Pasted::Lost, 0));
    }

    #[test]
    fn keeps_a_held_enter_even_if_the_window_is_gone() {
        let mut d = Paper { gone: true, keys_up: Some(600), ..Paper::new() };
        assert_eq!((d.paste(), d.log.len()), (Pasted::Lost, 0));
        assert!(d.time >= 600, "{}", d.time);
    }

    #[test]
    fn never_types_while_keys_are_held() {
        let mut d = Paper { keys_up: None, ..Paper::new() };
        assert_eq!((d.paste(), &d.log[..]), (Pasted::Lost, &["front"][..]), "but the focus goes back");
        assert!(d.time < KEYS + 300);
    }

    #[test]
    fn elevated() {
        let mut d = Paper { elevated: true, keys_up: Some(50), ..Paper::new() };
        assert_eq!((d.paste(), &d.log[..]), (Pasted::Elevated, &["front"][..]));
    }

    #[test]
    fn a_text_becomes_one_piece_of_input() {
        // A pair of surrogates, a tone, a joiner and something plain.
        let text = "👩🏽\u{200d}🚀–a";
        let keys = typed(text);
        let units: Vec<u16> = text.encode_utf16().collect();
        assert_eq!((units.len(), keys.len()), (9, 18));
        for (i, pair) in keys.as_chunks::<2>().0.iter().enumerate() {
            // SAFETY: `typed` makes nothing but keyboard input.
            let [down, up] = pair.map(|k| unsafe { k.Anonymous.ki });
            assert_eq!((down.wScan, up.wScan), (units[i], units[i]));
            assert_eq!((down.dwFlags, up.dwFlags), (KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
            assert_eq!((down.wVk, down.dwExtraInfo, up.dwExtraInfo), (VIRTUAL_KEY(0), OWN_INPUT, OWN_INPUT));
        }
        assert!(keys.iter().all(|k| k.r#type == INPUT_KEYBOARD));
        assert!(typed("").is_empty());
    }

    #[test]
    fn rights() {
        let ours = integrity(std::process::id()).unwrap();
        assert!((0x1000..=0x4000).contains(&ours), "{ours:x}");
        assert!(!above_us(std::process::id()));
        assert!(above_us(0), "nobody may look at the idle process");
        // The first process of Windows: has more rights unless we are the system ourselves.
        assert!(above_us(4) || ours >= 0x4000);
    }

    #[test]
    fn always_answers_once() {
        type Told = std::sync::mpsc::Receiver<Pasted>;
        let ask = || -> (Box<dyn FnOnce(Pasted) + Send>, Told) {
            let (tx, rx) = std::sync::mpsc::channel();
            (Box::new(move |r| tx.send(r).unwrap()), rx)
        };
        let nobody = Target::of(HWND::default());
        // No thread could be started.
        let (done, told) = ask();
        drop(nobody.work(vec![], done));
        assert_eq!(told.iter().collect::<Vec<_>>(), [Pasted::Lost]);
        // It ended in the middle.
        let (done, told) = ask();
        let mut answer = Answer(Some(done));
        let _ = std::thread::spawn(move || {
            let _keep = &mut answer;
            panic!("on purpose");
        })
        .join();
        assert_eq!(told.iter().collect::<Vec<_>>(), [Pasted::Lost]);
        // The ordinary way.
        let (done, told) = ask();
        Answer(Some(done)).give(Pasted::Yes);
        assert_eq!(told.iter().collect::<Vec<_>>(), [Pasted::Yes]);
    }

    /// Beside the screen and never active.
    #[test]
    fn only_windows_one_can_write_in() {
        // SAFETY: plain calls with a window of this thread.
        unsafe {
            let style = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let hwnd =
                CreateWindowExW(style, windows_core::w!("STATIC"), None, WS_POPUP, -30_000, -30_000, 9, 9, None, None, None, None).unwrap();
            let mut process = 0;
            let thread = GetWindowThreadProcessId(hwnd, Some(&mut process));
            let target = Target { hwnd: hwnd.0 as isize, process, thread, focus: 0, caret: None, ask: None };
            let live = Live { start: Instant::now(), target, input: vec![] };
            assert!(!live.exists(), "hidden, like a launcher that has lost the keyboard");
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            assert!(live.exists());
            let _ = EnableWindow(hwnd, false);
            assert!(!live.exists(), "locked by a dialog");
            let _ = EnableWindow(hwnd, true);
            assert!(live.exists());
            DestroyWindow(hwnd).unwrap();
            assert!(!live.exists());
        }
    }

    #[test]
    fn nobody_writes_in_the_taskbar() {
        // SAFETY: looks for a window. There is none on a computer without Explorer.
        if let Ok(taskbar) = unsafe { FindWindowW(windows_core::w!("Shell_TrayWnd"), None) } {
            assert_eq!(Target::of(taskbar).hwnd, 0);
        }
        assert!(!is_taskbar(HWND::default()));
    }

    #[test]
    fn waiting_for_the_hotkey_does_not_eat_the_end_of_the_program() {
        // SAFETY: only the queue of this thread.
        unsafe {
            PostQuitMessage(7);
            assert!(!hotkey_came(1));
            let mut m = MSG::default();
            assert!(PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool());
            assert_eq!((m.message, m.wParam.0), (WM_QUIT, 7));
        }
    }

    #[test]
    fn no_window() {
        let t = Target::of(HWND::default());
        assert_eq!(t.caret(), None);
        let (tx, rx) = std::sync::mpsc::channel();
        t.paste(Box::new(move |r| tx.send(r).unwrap()));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(Pasted::Lost));
        let (tx, rx) = std::sync::mpsc::channel();
        t.type_text("😀", Box::new(move |r| tx.send(r).unwrap()));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(Pasted::Lost));
    }
}
