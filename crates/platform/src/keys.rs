//! The shortcut.
use crate::win::{fired, handler, once, Place, Pump, APP, NO_KEY, OWN_INPUT};
use crate::{caret, Event, Result, Sink};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{RegisterSuspendResumeNotification, UnregisterSuspendResumeNotification, HPOWERNOTIFY};
use windows::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const TOGGLE: u32 = APP;
const MODE: u32 = APP + 1;
const LATE: u32 = APP + 2;
const HOTKEY: i32 = 1;
/// A timer, only while `LATE` has not worked yet.
const RETRY: usize = 1;

/// Win+V through a low-level keyboard hook on a thread of its own; without it, Ctrl+Shift+V as an ordinary hotkey.
pub struct Keys {
    pump: Pump,
    active: Arc<AtomicBool>,
}

impl Keys {
    /// Fails when the shortcut is not available, e.g. because another program has Ctrl+Shift+V.
    pub fn start(sink: Sink, win_v: bool) -> Result<Keys> {
        caret::warm();
        let active = Arc::new(AtomicBool::new(true));
        let (known, works) = (active.clone(), active.clone());
        let pump = Pump::spawn("klippy-keys", "keys", Place::MessageOnly, move |hwnd| {
            // SAFETY: the pseudo handle always means the calling thread.
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) };
            let mode = RefCell::new(Some(Mode::new(hwnd, win_v)?));
            // Not worth keeping the caller waiting for.
            // SAFETY: posts to our own window.
            unsafe { PostMessageW(Some(hwnd), LATE, WPARAM(0), LPARAM(0)) }?;
            let switch = move |win_v: bool| {
                // The old one goes first: both must never run at once.
                mode.replace(None);
                let new = Mode::new(hwnd, win_v).ok();
                known.store(new.is_some(), Ordering::Relaxed);
                mode.replace(new);
            };
            let (now, tries) = (Cell::new(win_v), Cell::new(0));
            let wakes = Wakes::new(hwnd);
            handler(move |msg, w, _| {
                let _keep = &wakes;
                match msg {
                    TOGGLE | WM_HOTKEY => sink(Event::Toggle),
                    // Also when the last try has failed: the other program may have let go of the shortcut by now.
                    MODE if (w.0 != 0) != now.get() || !works.load(Ordering::Relaxed) => {
                        now.set(w.0 != 0);
                        switch(now.get());
                    }
                    MODE => {}
                    LATE | WM_TIMER => {
                        fired(hwnd, RETRY);
                        // Can fail while the service is still starting, right after logging on.
                        // SAFETY: our own window; Windows forgets it when it is destroyed.
                        let heard = unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) }.is_ok();
                        if !heard && tries.get() < 6 {
                            tries.set(tries.get() + 1);
                            once(hwnd, RETRY, 1000 << tries.get());
                        }
                    }
                    // Windows silently removes a hook that has answered too late a few times, which happens while the
                    // computer is waking up and everything is slow. So put a fresh one in afterwards.
                    WM_WTSSESSION_CHANGE if w.0 as u32 == WTS_SESSION_UNLOCK && now.get() => switch(true),
                    WM_POWERBROADCAST if w.0 as u32 == PBT_APMRESUMEAUTOMATIC && now.get() => switch(true),
                    _ => return false,
                }
                true
            })
        })?;
        Ok(Keys { pump, active })
    }

    pub fn set_win_v(&self, on: bool) {
        self.pump.post(MODE, on as usize);
    }

    /// False when the last `set_win_v` could not get its shortcut.
    pub fn active(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }
}

/// Tells a window that does not get broadcasts when the computer wakes up.
struct Wakes(Option<HPOWERNOTIFY>);
impl Wakes {
    fn new(hwnd: HWND) -> Self {
        // SAFETY: our own window.
        Self(unsafe { RegisterSuspendResumeNotification(HANDLE(hwnd.0), DEVICE_NOTIFY_WINDOW_HANDLE) }.ok())
    }
}
impl Drop for Wakes {
    fn drop(&mut self) {
        if let Some(n) = self.0.take() {
            // SAFETY: registered in `new`.
            let _ = unsafe { UnregisterSuspendResumeNotification(n) };
        }
    }
}

enum Mode {
    Hook(#[allow(dead_code)] Hook),
    HotKey(#[allow(dead_code)] HotKey),
}
impl Mode {
    fn new(hwnd: HWND, win_v: bool) -> Result<Mode> {
        Ok(if win_v { Mode::Hook(Hook::new(hwnd)?) } else { Mode::HotKey(HotKey::new(hwnd)?) })
    }
}

struct HotKey(HWND);
impl HotKey {
    fn new(hwnd: HWND) -> Result<Self> {
        // SAFETY: our own window on this thread.
        unsafe { RegisterHotKey(Some(hwnd), HOTKEY, MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT, VK_V.0 as u32) }?;
        Ok(Self(hwnd))
    }
}
impl Drop for HotKey {
    fn drop(&mut self) {
        // SAFETY: registered in `new`.
        let _ = unsafe { UnregisterHotKey(Some(self.0), HOTKEY) };
    }
}

thread_local! {
    /// The hook's state and the window that gets `TOGGLE`. The hook runs on the thread that installed it.
    static HOOK: Cell<(Chord, isize)> = const { Cell::new((Chord::NEW, 0)) };
}

struct Hook(HHOOK);
impl Hook {
    fn new(hwnd: HWND) -> Result<Self> {
        HOOK.set((Chord::NEW, hwnd.0 as isize));
        // SAFETY: `on_key` has the right signature and stays loaded.
        Ok(Self(unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), Some(GetModuleHandleW(None)?.into()), 0) }?))
    }
}
impl Drop for Hook {
    fn drop(&mut self) {
        // SAFETY: installed in `new`.
        let _ = unsafe { UnhookWindowsHookEx(self.0) };
    }
}

/// Every key press of the whole computer waits for this. Nothing in here may block or panic.
unsafe extern "system" fn on_key(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = &*(l.0 as *const KBDLLHOOKSTRUCT);
        if k.dwExtraInfo != OWN_INPUT {
            let (mut chord, hwnd) = HOOK.get();
            let stroke =
                Stroke { vk: k.vkCode, down: !k.flags.contains(LLKHF_UP), injected: k.flags.contains(LLKHF_INJECTED), time: k.time };
            let verdict = chord.key(stroke, held);
            HOOK.set((chord, hwnd));
            if verdict == Verdict::Toggle {
                // Otherwise Windows sees Win going down and up with nothing in between and opens the Start menu.
                tap(NO_KEY);
                let _ = PostMessageW(Some(HWND(hwnd as _)), TOGGLE, WPARAM(0), LPARAM(0));
            }
            if verdict != Verdict::Pass {
                return LRESULT(1);
            }
        }
    }
    CallNextHookEx(None, code, w, l)
}

fn held() -> Held {
    let down = |k: VIRTUAL_KEY| is_down(k.0);
    Held { win: down(VK_LWIN) || down(VK_RWIN), other: down(VK_SHIFT) || down(VK_CONTROL) || down(VK_MENU) }
}

pub fn is_down(vk: u16) -> bool {
    // SAFETY: takes a number, returns a number.
    unsafe { GetAsyncKeyState(vk as i32) < 0 }
}

/// Press and release a key, marked as ours.
pub fn tap(vk: u16) {
    send(&[stroke(vk, false), stroke(vk, true)]);
}

pub fn stroke(vk: u16, up: bool) -> INPUT {
    // Remote desktops and virtual machines look at the scan code.
    // SAFETY: takes a number, returns a number.
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
    let ki = KEYBDINPUT {
        wVk: VIRTUAL_KEY(vk),
        wScan: scan,
        dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() },
        time: 0,
        dwExtraInfo: OWN_INPUT,
    };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } }
}

/// False when Windows did not take all of it.
pub fn send(input: &[INPUT]) -> bool {
    // SAFETY: the slice is valid and the size is that of its elements.
    unsafe { SendInput(input, size_of::<INPUT>() as i32) as usize == input.len() }
}

#[derive(Clone, Copy)]
struct Stroke {
    vk: u32,
    down: bool,
    /// Sent by a program, not typed.
    injected: bool,
    /// Milliseconds; wraps around.
    time: u32,
}
/// What Windows itself says about the modifiers.
#[derive(Clone, Copy, Default)]
struct Held {
    win: bool,
    other: bool,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Verdict {
    Pass,
    Swallow,
    /// Swallow it and open or close Klippy.
    Toggle,
}

/// Decides about every key. Modifiers are never swallowed, so Windows always knows which ones are really down, and a
/// release that went missing (lock screen, UAC prompt) cannot leave a wrong idea of them here. Only V needs a memory.
#[derive(Clone, Copy)]
struct Chord {
    /// Typed and injected keys come from different sources and are followed separately.
    v: [V; 2],
}
#[derive(Clone, Copy)]
struct V {
    state: Went,
    /// No other key went down since: another "down" is the keyboard repeating it.
    repeats: bool,
    time: u32,
}
#[derive(Clone, Copy, PartialEq)]
enum Went {
    Up,
    Through,
    Swallowed,
}
/// Keyboards repeat after at most a second, the accessibility settings allow two. A "down" later than that is a new
/// press whose release before was lost.
const LONGEST_REPEAT: u32 = 2500;

impl Chord {
    const NEW: Chord = Chord { v: [V { state: Went::Up, repeats: false, time: 0 }; 2] };

    fn key(&mut self, k: Stroke, held: impl FnOnce() -> Held) -> Verdict {
        let v = &mut self.v[k.injected as usize];
        if k.vk != VK_V.0 as u32 {
            v.repeats &= !k.down;
            return Verdict::Pass;
        }
        if !k.down {
            return match std::mem::replace(&mut v.state, Went::Up) {
                Went::Swallowed => Verdict::Swallow,
                _ => Verdict::Pass,
            };
        }
        let again = v.state != Went::Up && v.repeats && k.time.wrapping_sub(v.time) < LONGEST_REPEAT;
        v.time = k.time;
        if again {
            return if v.state == Went::Swallowed { Verdict::Swallow } else { Verdict::Pass };
        }
        let held = held();
        let ours = held.win && !held.other;
        v.state = if ours { Went::Swallowed } else { Went::Through };
        v.repeats = true;
        if ours {
            Verdict::Toggle
        } else {
            Verdict::Pass
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Verdict::*;
    use super::*;

    const WIN: u32 = VK_LWIN.0 as u32;
    const CTRL: u32 = VK_LCONTROL.0 as u32;
    const SHIFT: u32 = VK_LSHIFT.0 as u32;
    const ALT: u32 = VK_LMENU.0 as u32;
    const KEY_V: u32 = VK_V.0 as u32;
    const KEY_C: u32 = VK_C.0 as u32;

    /// A keyboard and the part of Windows that remembers which keys are down.
    struct Board {
        chord: Chord,
        down: Vec<u32>,
        time: u32,
        injected: bool,
    }
    impl Board {
        fn new() -> Self {
            Self { chord: Chord::NEW, down: vec![], time: u32::MAX - 100, injected: false }
        }
        fn key(&mut self, vk: u32, down: bool) -> Verdict {
            self.time = self.time.wrapping_add(30);
            let held = Held { win: self.down.contains(&WIN), other: self.down.iter().any(|k| [CTRL, SHIFT, ALT].contains(k)) };
            let r = self.chord.key(Stroke { vk, down, injected: self.injected, time: self.time }, || held);
            if r == Pass {
                self.down.retain(|k| *k != vk);
                if down {
                    self.down.push(vk);
                }
            }
            r
        }
        fn press(&mut self, vk: u32) -> Verdict {
            self.key(vk, true)
        }
        fn release(&mut self, vk: u32) -> Verdict {
            self.key(vk, false)
        }
        /// The release happened where the hook does not see it, but Windows does.
        fn lose(&mut self, vk: u32) {
            self.down.retain(|k| *k != vk);
        }
    }

    #[test]
    fn win_v_opens_once_and_is_swallowed() {
        let mut b = Board::new();
        assert_eq!(b.press(WIN), Pass);
        assert_eq!(b.press(KEY_V), Toggle);
        assert_eq!([b.press(KEY_V), b.press(KEY_V)], [Swallow, Swallow]);
        assert_eq!(b.release(KEY_V), Swallow);
        assert_eq!(b.release(WIN), Pass);
        assert_eq!([b.press(KEY_V), b.release(KEY_V)], [Pass, Pass]);
    }

    #[test]
    fn win_stays_down_for_the_next_v() {
        let mut b = Board::new();
        b.press(WIN);
        for _ in 0..3 {
            assert_eq!(b.press(KEY_V), Toggle);
            assert_eq!(b.release(KEY_V), Swallow);
        }
    }

    #[test]
    fn win_released_first() {
        let mut b = Board::new();
        b.press(WIN);
        assert_eq!(b.press(KEY_V), Toggle);
        assert_eq!(b.release(WIN), Pass);
        assert_eq!(b.press(KEY_V), Swallow, "still the same press");
        assert_eq!(b.release(KEY_V), Swallow);
        assert_eq!(b.press(KEY_V), Pass);
    }

    #[test]
    fn right_win_counts_too_and_other_modifiers_do_not() {
        for other in [CTRL, SHIFT, ALT] {
            for order in [[WIN, other], [other, WIN]] {
                let mut b = Board::new();
                order.iter().for_each(|k| assert_eq!(b.press(*k), Pass));
                assert_eq!([b.press(KEY_V), b.press(KEY_V), b.release(KEY_V)], [Pass; 3]);
            }
        }
        let mut c = Chord::NEW;
        assert_eq!(c.key(Stroke { vk: KEY_V, down: true, injected: false, time: 0 }, || Held { win: true, other: false }), Toggle);
    }

    #[test]
    fn everything_else_passes() {
        let mut b = Board::new();
        for vk in (0..=255).filter(|k| *k != KEY_V) {
            assert_eq!([b.press(vk), b.press(vk), b.release(vk)], [Pass; 3]);
        }
        b.press(CTRL);
        assert_eq!([b.press(KEY_V), b.release(KEY_V)], [Pass, Pass]);
    }

    #[test]
    fn modifier_released_while_v_repeats_does_not_open() {
        let mut b = Board::new();
        b.press(WIN);
        b.press(CTRL);
        assert_eq!(b.press(KEY_V), Pass);
        b.release(CTRL);
        assert_eq!(b.press(KEY_V), Pass, "a repeat goes where its press went");
        assert_eq!(b.release(KEY_V), Pass);
        assert_eq!(b.press(KEY_V), Toggle);
    }

    #[test]
    fn lost_release_of_win() {
        let mut b = Board::new();
        b.press(WIN);
        b.press(0x4C); // Win+L: the lock screen gets the releases
        b.lose(WIN);
        b.lose(0x4C);
        assert_eq!([b.press(KEY_V), b.release(KEY_V)], [Pass, Pass]);
        b.press(WIN);
        assert_eq!(b.press(KEY_V), Toggle);
    }

    #[test]
    fn lost_release_of_a_swallowed_v() {
        // Another key came in between.
        let mut b = Board::new();
        b.press(WIN);
        assert_eq!(b.press(KEY_V), Toggle);
        b.press(0x4C);
        b.lose(WIN);
        assert_eq!([b.press(KEY_V), b.release(KEY_V)], [Pass, Pass]);
        // Or time went by.
        let mut b = Board::new();
        b.press(WIN);
        assert_eq!(b.press(KEY_V), Toggle);
        b.lose(WIN);
        b.time = b.time.wrapping_add(60_000);
        assert_eq!([b.press(KEY_V), b.release(KEY_V)], [Pass, Pass]);
    }

    #[test]
    fn lost_release_of_a_passed_v() {
        let mut b = Board::new();
        assert_eq!(b.press(KEY_V), Pass);
        b.lose(KEY_V);
        b.press(WIN);
        assert_eq!(b.press(KEY_V), Toggle);
        assert_eq!(b.release(KEY_V), Swallow);
    }

    #[test]
    fn release_without_a_press() {
        assert_eq!(Board::new().release(KEY_V), Pass);
    }

    #[test]
    fn typed_and_injected_keys_do_not_mix() {
        let mut b = Board::new();
        b.press(WIN);
        assert_eq!(b.press(KEY_V), Toggle);
        // A macro program pastes while our V is still held.
        b.injected = true;
        b.press(CTRL);
        assert_eq!([b.press(KEY_V), b.release(KEY_V)], [Pass, Pass]);
        b.release(CTRL);
        b.injected = false;
        assert_eq!([b.press(KEY_V), b.release(KEY_V)], [Swallow, Swallow]);
        // And it may press Win+V itself.
        b.injected = true;
        assert_eq!([b.press(KEY_V), b.release(KEY_V)], [Toggle, Swallow]);
    }

    #[test]
    fn other_key_while_v_is_held() {
        let mut b = Board::new();
        b.press(WIN);
        assert_eq!(b.press(KEY_V), Toggle);
        assert_eq!([b.press(KEY_C), b.release(KEY_C)], [Pass, Pass]);
        assert_eq!(b.release(KEY_V), Swallow);
    }
}
