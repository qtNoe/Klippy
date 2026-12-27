//! Two windows that act as one. The picture has no redirection bitmap, shows the glass with its shadow
//! and lets every click through. The hand is as large as the glass itself, shows nothing, and has the
//! keyboard and the mouse. So whatever is next to the glass can be clicked although the shadow lies on it.
//!
//! The window procedure only writes down what happened. Nothing re-enters the program halfway
//! through a change.
use crate::load::Loaded;
use crate::state::Mods;
use klippy_platform::{Area, Event, Pasted};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::Ime::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub enum Ev {
    Key(u16, Mods),
    KeyUp(u16),
    Text(String),
    /// What an input method is working on; empty when it is done.
    Compose(String),
    /// Client pixels of the hand.
    Move(i32, i32),
    Leave,
    Down { x: i32, y: i32, double: bool, mods: Mods },
    Up,
    /// The mouse was taken away in the middle of a drag.
    Lost,
    /// The right button, or the key that stands in for it.
    Menu(Option<(i32, i32)>),
    /// Screen pixels.
    Wheel { delta: i32, x: i32, y: i32 },
    Active(bool),
    Timer,
    /// Resolution or monitors changed.
    Display,
    /// The scale is another one, perhaps only because we moved to another monitor.
    Scale,
    Close,
    /// A screen reader pressed something.
    Invoke(crate::view::Act),
    Os(Event),
    Loaded(Loaded),
    Glyphs(crate::glyphs::Got),
    Pasted(Pasted),
    /// The clipboard could not be had.
    NotCopied,
}

/// Events from the window procedure and from other threads, in the order they happened.
#[derive(Default)]
pub struct Inbox {
    list: Mutex<Vec<Ev>>,
    to: AtomicIsize,
    posted: AtomicBool,
}

impl Inbox {
    pub fn push(&self, e: Ev) {
        self.list.lock().unwrap_or_else(|e| e.into_inner()).push(e);
        self.wake();
    }
    /// `GetMessageW` handles sent messages without returning, so something posted has to follow.
    fn wake(&self) {
        let to = self.to.load(Ordering::Acquire);
        if to != 0 && !self.posted.swap(true, Ordering::AcqRel) {
            unsafe {
                let _ = PostMessageW(Some(HWND(to as _)), WM_WAKE, WPARAM(0), LPARAM(0));
            }
        }
    }
    pub fn take(&self) -> Vec<Ev> {
        self.posted.store(false, Ordering::Release);
        std::mem::take(&mut *self.list.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

const WM_WAKE: u32 = WM_APP + 1;
const CLASS: PCWSTR = w!("KlippyWindow");

static INBOX: OnceLock<Arc<Inbox>> = OnceLock::new();
/// The pointer is over something to type in.
static TEXT_CURSOR: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The first half of a character outside the basic plane.
    static HIGH: Cell<Option<u16>> = const { Cell::new(None) };
    static TRACKING: Cell<bool> = const { Cell::new(false) };
    /// What must be done before Windows shuts down; there is no going back to the loop after that.
    static LAST_WISH: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}

/// Something was pressed in another way than with mouse or keys.
pub fn invoke(act: crate::view::Act) {
    if let Some(i) = INBOX.get() {
        i.push(Ev::Invoke(act));
    }
}

pub fn on_shutdown(f: impl Fn() + 'static) {
    LAST_WISH.set(Some(Box::new(f)));
}

pub fn mods() -> Mods {
    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) < 0 };
    Mods { ctrl: down(VK_CONTROL), shift: down(VK_SHIFT), alt: down(VK_MENU) }
}

fn point(l: LPARAM) -> (i32, i32) {
    (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32)
}

unsafe fn composition(h: HWND, what: IME_COMPOSITION_STRING) -> Option<String> {
    let ctx = ImmGetContext(h);
    if ctx.is_invalid() {
        return None;
    }
    let bytes = ImmGetCompositionStringW(ctx, what, None, 0).max(0) as usize;
    let mut buf = vec![0u16; bytes / 2];
    ImmGetCompositionStringW(ctx, what, Some(buf.as_mut_ptr() as _), bytes as u32);
    let _ = ImmReleaseContext(h, ctx);
    Some(String::from_utf16_lossy(&buf))
}

unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let Some(inbox) = INBOX.get() else { return DefWindowProcW(h, msg, w, l) };
    let send = |e| {
        inbox.push(e);
        LRESULT(0)
    };
    match msg {
        WM_WAKE => LRESULT(0),
        WM_KEYDOWN => send(Ev::Key(w.0 as u16, mods())),
        WM_KEYUP | WM_SYSKEYUP => {
            inbox.push(Ev::KeyUp(w.0 as u16));
            DefWindowProcW(h, msg, w, l)
        }
        WM_CHAR => {
            let unit = w.0 as u16;
            let first = HIGH.take();
            if (0xd800..0xdc00).contains(&unit) {
                HIGH.set(Some(unit));
                return LRESULT(0);
            }
            let s: String = char::decode_utf16(first.into_iter().chain([unit])).flatten().filter(|c| !c.is_control()).collect();
            if s.is_empty() {
                LRESULT(0)
            } else {
                send(Ev::Text(s))
            }
        }
        WM_IME_SETCONTEXT => DefWindowProcW(h, msg, w, LPARAM(l.0 & !(ISC_SHOWUICOMPOSITIONWINDOW as isize))),
        WM_IME_STARTCOMPOSITION => LRESULT(0),
        WM_IME_COMPOSITION => {
            let has = |f: IME_COMPOSITION_STRING| l.0 as u32 & f.0 != 0;
            if has(GCS_RESULTSTR) {
                if let Some(s) = composition(h, GCS_RESULTSTR) {
                    inbox.push(Ev::Text(s));
                }
            }
            if has(GCS_COMPSTR) || l.0 == 0 {
                inbox.push(Ev::Compose(composition(h, GCS_COMPSTR).unwrap_or_default()));
            }
            LRESULT(0)
        }
        WM_IME_ENDCOMPOSITION => send(Ev::Compose(String::new())),
        WM_MOUSEMOVE => {
            if !TRACKING.replace(true) {
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
            }
            let (x, y) = point(l);
            send(Ev::Move(x, y))
        }
        WM_MOUSELEAVE => {
            TRACKING.set(false);
            send(Ev::Leave)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            SetCapture(h);
            let (x, y) = point(l);
            send(Ev::Down { x, y, double: msg == WM_LBUTTONDBLCLK, mods: mods() })
        }
        WM_LBUTTONUP => {
            inbox.push(Ev::Up);
            let _ = ReleaseCapture();
            LRESULT(0)
        }
        // Windows makes one of these from the right button, from the menu key and from Shift+F10.
        WM_CONTEXTMENU => {
            let (x, y) = point(l);
            let mut at = POINT { x, y };
            let _ = ScreenToClient(h, &mut at);
            send(Ev::Menu((l.0 as i32 != -1).then_some((at.x, at.y))))
        }
        WM_CAPTURECHANGED => send(Ev::Lost),
        WM_MOUSEWHEEL => {
            let (x, y) = point(l);
            send(Ev::Wheel { delta: (w.0 >> 16) as i16 as i32, x, y })
        }
        WM_SETCURSOR if (l.0 & 0xffff) as u32 == HTCLIENT => {
            set_cursor();
            LRESULT(1)
        }
        WM_ACTIVATE => send(Ev::Active(w.0 & 0xffff != WA_INACTIVE as usize)),
        WM_TIMER => send(Ev::Timer),
        WM_DISPLAYCHANGE => send(Ev::Display),
        WM_DPICHANGED => send(Ev::Scale),
        WM_CLOSE => send(Ev::Close),
        WM_ENDSESSION => {
            if w.0 != 0 {
                LAST_WISH.with_borrow(|f| f.iter().for_each(|f| f()));
            }
            LRESULT(0)
        }
        WM_GETOBJECT => crate::access::answer(h, w, l).unwrap_or_else(|| DefWindowProcW(h, msg, w, l)),
        _ => DefWindowProcW(h, msg, w, l),
    }
}

fn set_cursor() {
    let which = if TEXT_CURSOR.load(Ordering::Relaxed) { IDC_IBEAM } else { IDC_ARROW };
    unsafe { SetCursor(LoadCursorW(None, which).ok()) };
}

/// COM on this thread for as long as it lives.
pub struct Com(bool);
impl Com {
    pub fn new() -> Com {
        Com(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok() })
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() }
        }
    }
}

pub struct Windows {
    pub picture: HWND,
    pub hand: HWND,
    timer: Cell<Option<Instant>>,
    shown: Cell<bool>,
}

impl Windows {
    pub fn new(inbox: &Arc<Inbox>) -> Result<Windows> {
        unsafe {
            let _ = INBOX.set(inbox.clone());
            let module: HINSTANCE = GetModuleHandleW(None)?.into();
            RegisterClassW(&WNDCLASSW { style: CS_DBLCLKS, lpfnWndProc: Some(proc), hInstance: module, lpszClassName: CLASS, ..Default::default() });
            let make = |ex, name| CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | ex, CLASS, name, WS_POPUP, 0, 0, 1, 1, None, None, Some(module), None);
            let picture = make(WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT, w!(""))?;
            let hand = make(WINDOW_EX_STYLE(0), w!("Klippy"))?;
            SetLayeredWindowAttributes(picture, COLORREF(0), 255, LWA_ALPHA)?;
            let yes = BOOL(1);
            let all = [DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_EXCLUDED_FROM_PEEK];
            for (h, a) in [(picture, DWMWA_USE_HOSTBACKDROPBRUSH)].into_iter().chain(all.map(|a| (picture, a))).chain(all.map(|a| (hand, a))) {
                let _ = DwmSetWindowAttribute(h, a, &yes as *const _ as _, size_of::<BOOL>() as u32);
            }
            inbox.to.store(hand.0 as isize, Ordering::Release);
            inbox.wake();
            Ok(Windows { picture, hand, timer: Cell::new(None), shown: Cell::new(false) })
        }
    }
    fn set(&self, h: HWND, a: Area, show: bool) {
        let flags = SWP_NOACTIVATE | if show { SWP_SHOWWINDOW } else { SET_WINDOW_POS_FLAGS(0) };
        unsafe {
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), a.x, a.y, a.w, a.h, flags);
        }
    }
    /// Without a hand it can only be looked at.
    pub fn show(&self, picture: Area, hand: Option<Area>) {
        self.set(self.picture, picture, true);
        if let Some(a) = hand {
            self.set(self.hand, a, true);
        }
        self.shown.set(true);
    }
    /// The glass has another shape now.
    pub fn grasp(&self, a: Area) {
        self.set(self.hand, a, false);
    }
    /// Give keyboard and mouse back at once, while the picture is still fading.
    pub fn let_go(&self) {
        unsafe {
            let _ = ShowWindow(self.hand, SW_HIDE);
        }
    }
    pub fn hide(&self) {
        if self.shown.replace(false) {
            unsafe {
                let _ = ShowWindow(self.picture, SW_HIDE);
            }
        }
    }
    pub fn text_cursor(&self, on: bool) {
        if TEXT_CURSOR.swap(on, Ordering::Relaxed) != on {
            set_cursor();
        }
    }
    /// Ask for `Ev::Timer` at a time, or for none. There is one timer at most, and none when nothing is due.
    pub fn wake_at(&self, at: Option<Instant>) {
        if self.timer.replace(at) == at {
            return;
        }
        unsafe {
            match at {
                Some(t) => {
                    let ms = t.saturating_duration_since(Instant::now()).max(Duration::from_millis(1)).as_micros().div_ceil(1000) as u32;
                    SetTimer(Some(self.hand), 1, ms, None);
                }
                None => {
                    let _ = KillTimer(Some(self.hand), 1);
                }
            }
        }
    }
    pub fn waits(&self) -> bool {
        self.timer.get().is_some()
    }
    /// The timer went off, and would do so again.
    pub fn timer_done(&self) {
        self.timer.set(None);
        unsafe {
            let _ = KillTimer(Some(self.hand), 1);
        }
    }
    /// Where an input method shows its suggestions: next to this area, client pixels of the hand.
    pub fn ime_at(&self, x: i32, y: i32, h: i32) {
        unsafe {
            let ctx = ImmGetContext(self.hand);
            if !ctx.is_invalid() {
                let area = RECT { left: x, top: y, right: x + 1, bottom: y + h };
                let _ = ImmSetCandidateWindow(ctx, &CANDIDATEFORM { dwIndex: 0, dwStyle: CFS_EXCLUDE, ptCurrentPos: POINT { x, y: y + h }, rcArea: area });
                let _ = ImmReleaseContext(self.hand, ctx);
            }
        }
    }
}

/// Wait for the next message and take everything that came with it. `false` when it is time to go.
pub fn pump() -> bool {
    unsafe {
        let mut m = MSG::default();
        // The compositor sends out changes from inside `GetMessageW`, so no other way of waiting will do.
        if GetMessageW(&mut m, None, 0, 0).0 <= 0 {
            return false;
        }
        loop {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
            if !PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                return true;
            }
            if m.message == WM_QUIT {
                return false;
            }
        }
    }
}

/// The text on the clipboard, for pasting into a field.
pub fn clipboard_text(owner: HWND) -> Option<String> {
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        OpenClipboard(Some(owner)).ok()?;
        let read = || {
            let h = HGLOBAL(GetClipboardData(CF_UNICODETEXT).ok()?.0);
            let p = GlobalLock(h) as *const u16;
            if p.is_null() {
                return None;
            }
            // A field is no place for more than this.
            let most = (GlobalSize(h) / 2).min(4096);
            let units = std::slice::from_raw_parts(p, most);
            let end = units.iter().position(|u| *u == 0).unwrap_or(most);
            let s = String::from_utf16_lossy(&units[..end]);
            let _ = GlobalUnlock(h);
            Some(s)
        };
        let s = read();
        let _ = CloseClipboard();
        s
    }
}
