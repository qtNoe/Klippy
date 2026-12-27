//! Where the text caret is. Programs answer in three different ways: the caret of Windows itself, the older
//! accessibility interface (Chrome and everything built on it), and UI Automation (terminals, WPF, WinUI).
//! The last two ask the other program, which may be slow or hang, so a thread of its own does that.
use crate::win::{com, fail, PhysicalPixels, Signal};
use crate::{Area, Result};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER, SAFEARRAY};
use windows::Win32::System::Ole::{SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetUBound, SafeArrayUnaccessData};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::HiDpi::{GetWindowDpiAwarenessContext, LogicalToPhysicalPointForPerMonitorDPI, SetThreadDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::Interface;

const LIMIT: Duration = Duration::from_millis(15);
/// After this the helper gives a program up and is free for the next question.
const GIVE_UP_MS: u32 = 250;

/// The window of this thread that has the keyboard, and the caret if it is one of Windows' own.
pub fn of_thread(thread: u32) -> (isize, Option<Area>) {
    let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    // SAFETY: `info` says its own size.
    if unsafe { GetGUIThreadInfo(thread, &mut info) }.is_err() {
        return (0, None);
    }
    let caret = (!info.hwndCaret.is_invalid()).then(|| to_screen(info.hwndCaret, info.rcCaret)).flatten();
    (info.hwndFocus.0 as isize, caret.filter(|a| plausible(*a, info.hwndCaret)))
}

/// The rectangle is in the pixels its window believes in, which are not the real ones for programs that Windows scales.
fn to_screen(hwnd: HWND, r: RECT) -> Option<Area> {
    let (mut a, mut b) = (POINT { x: r.left, y: r.top }, POINT { x: r.right, y: r.bottom });
    // SAFETY: writes to locals; the thread gets its own setting back.
    unsafe {
        let ours = SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(hwnd));
        let ok = [&mut a, &mut b]
            .into_iter()
            .all(|p| ClientToScreen(hwnd, p).as_bool() && LogicalToPhysicalPointForPerMonitorDPI(Some(hwnd), p).as_bool());
        SetThreadDpiAwarenessContext(ours);
        ok.then(|| Area { x: a.x, y: a.y, w: (b.x - a.x).max(1), h: b.y - a.y })
    }
}

/// Some programs keep a dummy caret in a corner or forget one outside.
fn plausible(a: Area, hwnd: HWND) -> bool {
    let _pixels = PhysicalPixels::new();
    let mut r = RECT::default();
    // SAFETY: writes to a local.
    if unsafe { GetWindowRect(GetAncestor(hwnd, GA_ROOT), &mut r) }.is_err() {
        return false;
    }
    (4..=600).contains(&a.h) && a.x >= r.left - 2 && a.x <= r.right + 2 && a.y >= r.top && a.y.saturating_add(a.h) <= r.bottom + 2
}

/// A question to the helper. Asked when the shortcut is pressed, so that part of the time is over when it is needed.
pub struct Ask {
    hwnd: isize,
    since: Instant,
    answer: OnceLock<Option<Area>>,
    ready: Signal,
}
impl std::fmt::Debug for Ask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.answer.get())
    }
}
impl Ask {
    pub fn wait(&self) -> Option<Area> {
        self.ready.wait(LIMIT.saturating_sub(self.since.elapsed()));
        self.answer.get().copied().flatten()
    }
}

struct Helper {
    asks: mpsc::Sender<Arc<Ask>>,
    /// Still with an earlier question, probably in a program that hangs.
    busy: AtomicBool,
}
fn helper() -> Option<&'static Helper> {
    static HELPER: OnceLock<Option<Helper>> = OnceLock::new();
    let make = || {
        let (asks, asked) = mpsc::channel::<Arc<Ask>>();
        // Busy until it has loaded everything.
        std::thread::Builder::new().name("klippy-caret".into()).spawn(move || serve(asked)).ok()?;
        Some(Helper { asks, busy: AtomicBool::new(true) })
    };
    HELPER.get_or_init(make).as_ref()
}
fn done() {
    if let Some(h) = helper() {
        h.busy.store(false, Ordering::Release);
    }
}

/// Start the helper, so that the first opening does not have to wait for it.
pub fn warm() {
    helper();
}

/// `hwnd` is the window with the keyboard. `None` when the helper is still busy.
pub fn ask(hwnd: isize) -> Option<Arc<Ask>> {
    let h = helper()?;
    // Before `busy` is set: only the helper takes that back.
    let ready = Signal::new().ok()?;
    if hwnd == 0 || h.busy.swap(true, Ordering::Acquire) {
        return None;
    }
    let ask = Arc::new(Ask { hwnd, since: Instant::now(), answer: OnceLock::new(), ready });
    h.asks.send(ask.clone()).ok()?;
    Some(ask)
}

fn serve(asked: mpsc::Receiver<Arc<Ask>>) {
    com();
    let _pixels = PhysicalPixels::new();
    let uia = automation();
    if let Ok(uia) = &uia {
        // Loads the rest of it, which would otherwise happen during the first question and take too long.
        // SAFETY: plain call; the result is not needed.
        let _ = unsafe { uia.GetRootElement() };
    }
    done();
    for ask in asked {
        let hwnd = HWND(ask.hwnd as _);
        // SAFETY: a window handle, possibly stale, which only makes the calls fail.
        let area = unsafe {
            match system_caret(hwnd) {
                // It always answers when there is a caret. Asking further would switch its accessibility machinery on,
                // which slows it down for good.
                Err(_) if is_chromium(hwnd) => Err(fail("no caret")),
                Err(_) => uia.as_ref().map_err(Clone::clone).and_then(|u| automation_caret(u)),
                found => found,
            }
        };
        let _ = ask.answer.set(area.ok().filter(|a| plausible(*a, hwnd)));
        ask.ready.set();
        done();
    }
}

fn automation() -> Result<IUIAutomation> {
    // SAFETY: COM is ready; plain calls on the new object.
    unsafe {
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        if let Ok(uia) = uia.cast::<IUIAutomation2>() {
            // The defaults are 2 and 20 seconds.
            let _ = uia.SetConnectionTimeout(GIVE_UP_MS);
            let _ = uia.SetTransactionTimeout(GIVE_UP_MS);
        }
        Ok(uia)
    }
}

unsafe fn is_chromium(hwnd: HWND) -> bool {
    let mut name = [0u16; 32];
    let len = GetClassNameW(hwnd, &mut name).max(0) as usize;
    String::from_utf16_lossy(&name[..len]).starts_with("Chrome_")
}

/// The older interface. Chrome, Edge, Electron and those that forward Windows' own caret know it.
unsafe fn system_caret(hwnd: HWND) -> Result<Area> {
    let mut found = std::ptr::null_mut();
    AccessibleObjectFromWindow(hwnd, OBJID_CARET.0 as u32, &IAccessible::IID, &mut found)?;
    if found.is_null() {
        return Err(fail("no caret"));
    }
    let caret = IAccessible::from_raw(found);
    let mut a = Area::default();
    caret.accLocation(&mut a.x, &mut a.y, &mut a.w, &mut a.h, &VARIANT::from(CHILDID_SELF as i32))?;
    a.w = a.w.max(1);
    if a.h <= 0 {
        Err(fail("no caret"))
    } else {
        Ok(a)
    }
}

unsafe fn automation_caret(uia: &IUIAutomation) -> Result<Area> {
    let focused = uia.GetFocusedElement()?;
    let caret = || -> Result<IUIAutomationTextRange> {
        let text: IUIAutomationTextPattern2 = focused.GetCurrentPatternAs(UIA_TextPattern2Id)?;
        let mut active = Default::default();
        text.GetCaretRange(&mut active)
    };
    let selection = || -> Result<IUIAutomationTextRange> {
        let text: IUIAutomationTextPattern = focused.GetCurrentPatternAs(UIA_TextPatternId)?;
        text.GetSelection()?.GetElement(0)
    };
    let range = caret().or_else(|_| selection())?;
    if let Some(a) = edge(&range, true) {
        return Ok(a);
    }
    // A caret has no width, so no rectangle either: take the character after it, at the end of a text the one before.
    let next = range.Clone()?;
    next.ExpandToEnclosingUnit(TextUnit_Character)?;
    if let Some(a) = edge(&next, false) {
        return Ok(a);
    }
    range.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -1)?;
    edge(&range, true).ok_or_else(|| fail("no caret"))
}

/// The left edge of the first line or the right edge of the last one.
unsafe fn edge(range: &IUIAutomationTextRange, end: bool) -> Option<Area> {
    let numbers = floats(range.GetBoundingRectangles().ok()?)?;
    let mut lines = numbers.chunks_exact(4).filter(|r| r[3] > 0.0);
    let r = if end { lines.next_back() } else { lines.next() }?;
    let x = if end { r[0] + r[2] } else { r[0] };
    Some(Area { x: x.round() as i32, y: r[1].round() as i32, w: 1, h: r[3].round() as i32 })
}

unsafe fn floats(array: *mut SAFEARRAY) -> Option<Vec<f64>> {
    if array.is_null() {
        return None;
    }
    let mut data: *mut c_void = std::ptr::null_mut();
    let mut read = || {
        let last = SafeArrayGetUBound(array, 1).ok()?;
        SafeArrayAccessData(array, &mut data).ok()?;
        // An empty one, the usual answer for a caret, may come without any data.
        let len = if data.is_null() { 0 } else { (last + 1).max(0) as usize };
        let all = if len == 0 { vec![] } else { std::slice::from_raw_parts(data as *const f64, len).to_vec() };
        let _ = SafeArrayUnaccessData(array);
        Some(all)
    };
    let all = read();
    let _ = SafeArrayDestroy(array);
    all.filter(|a| !a.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::wide;
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::HiDpi::*;
    use windows_core::{w, PCWSTR};

    /// A window nobody sees, scaled by Windows like that of an old program, or not.
    #[test]
    fn caret_of_a_scaled_program() {
        for context in [DPI_AWARENESS_CONTEXT_UNAWARE, DPI_AWARENESS_CONTEXT_SYSTEM_AWARE, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2] {
            // SAFETY: plain window calls on this thread.
            unsafe {
                let before = SetThreadDpiAwarenessContext(context);
                let title = wide("hidden");
                let hwnd = CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    w!("STATIC"),
                    PCWSTR(title.as_ptr()),
                    WS_POPUP,
                    100,
                    80,
                    400,
                    300,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
                SetThreadDpiAwarenessContext(before);
                let _pixels = PhysicalPixels::new();
                let mut r = RECT::default();
                GetWindowRect(hwnd, &mut r).unwrap();
                let scale = (r.right - r.left) as f32 / 400.0;
                let a = to_screen(hwnd, RECT { left: 40, top: 20, right: 42, bottom: 40 }).unwrap();
                let near = |a: i32, b: f32| (a as f32 - b).abs() <= 1.5;
                assert!(
                    near(a.x, r.left as f32 + 40.0 * scale) && near(a.y, r.top as f32 + 20.0 * scale) && near(a.h, 20.0 * scale),
                    "{a:?} in {r:?}, scale {scale}"
                );
                assert!(plausible(a, hwnd));
                // Asked the way it really happens, the numbers still are those of the program.
                SetThreadDpiAwarenessContext(context);
                CreateCaret(hwnd, None, 2, 20).unwrap();
                SetCaretPos(40, 20).unwrap();
                SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                let b = of_thread(windows::Win32::System::Threading::GetCurrentThreadId()).1.expect("a caret");
                assert!((a.x - b.x).abs() <= 1 && (a.y - b.y).abs() <= 1 && (a.h - b.h).abs() <= 1, "{a:?} {b:?}, scale {scale}");
                assert!(
                    !plausible(Area { h: 0, ..a }, hwnd)
                        && !plausible(Area { x: r.right + 9, ..a }, hwnd)
                        && !plausible(Area { y: r.top - 9, ..a }, hwnd)
                        && !plausible(Area { y: i32::MAX - 5, ..a }, hwnd)
                );
                DestroyWindow(hwnd).unwrap();
            }
        }
    }

    #[test]
    fn own_caret_of_windows() {
        // SAFETY: plain window calls on this thread. The window is hidden and does not get the focus.
        unsafe {
            let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, w!("STATIC"), None, WS_POPUP, 100, 80, 400, 300, None, None, None, None).unwrap();
            let me = windows::Win32::System::Threading::GetCurrentThreadId();
            assert_eq!(of_thread(me).1, None);
            CreateCaret(hwnd, None, 2, 18).unwrap();
            SetCaretPos(30, 40).unwrap();
            let a = of_thread(me).1.expect("a caret");
            let _pixels = PhysicalPixels::new();
            let mut r = RECT::default();
            GetWindowRect(hwnd, &mut r).unwrap();
            assert!(a.x >= r.left + 30 && a.y >= r.top + 40 && a.h >= 18 && a.y + a.h < r.bottom, "{a:?} in {r:?}");
            DestroyWindow(hwnd).unwrap();
        }
    }

    #[test]
    fn numbers_of_a_rectangle() {
        use windows::Win32::System::Ole::{SafeArrayAllocDescriptorEx, SafeArrayCreateVector, SafeArrayPutElement};
        use windows::Win32::System::Variant::VT_R8;
        // SAFETY: `floats` takes each array over and destroys it.
        unsafe {
            let full = SafeArrayCreateVector(VT_R8, 0, 4);
            for (i, v) in [1.5f64, 2.0, 0.0, 18.0].iter().enumerate() {
                SafeArrayPutElement(full, &(i as i32), (v as *const f64).cast()).unwrap();
            }
            assert_eq!(floats(full), Some(vec![1.5, 2.0, 0.0, 18.0]));
            assert_eq!(floats(SafeArrayCreateVector(VT_R8, 0, 0)), None);
            // Nothing in it, and no memory for that either.
            assert_eq!(floats(SafeArrayAllocDescriptorEx(VT_R8, 1).unwrap()), None);
            assert_eq!(floats(std::ptr::null_mut()), None);
        }
    }

    #[test]
    fn a_program_that_hangs_does_not_hold_us_up() {
        let (tell, told) = mpsc::channel();
        let (wake, sleeping) = mpsc::channel::<()>();
        let hanging = std::thread::spawn(move || {
            // The class name keeps the helper from asking the user's own programs as well.
            // SAFETY: plain window calls on this thread, which then does not answer messages until it is woken.
            unsafe {
                let class = WNDCLASSW { lpfnWndProc: Some(plain), lpszClassName: w!("Chrome_KlippyTest"), ..Default::default() };
                RegisterClassW(&class);
                let hwnd =
                    CreateWindowExW(WS_EX_TOOLWINDOW, class.lpszClassName, None, WS_POPUP, 0, 0, 9, 9, None, None, None, None).unwrap();
                tell.send(hwnd.0 as isize).unwrap();
                let _ = sleeping.recv();
                DestroyWindow(hwnd).unwrap();
            }
        });
        let hwnd = told.recv().unwrap();
        let ready = |limit: Duration| {
            let start = Instant::now();
            while helper().unwrap().busy.load(Ordering::Acquire) {
                assert!(start.elapsed() < limit, "the helper does not come back");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        ready(Duration::from_secs(5));

        let start = Instant::now();
        let first = ask(hwnd).expect("free");
        assert_eq!(first.wait(), None);
        assert!(start.elapsed() < Duration::from_millis(40), "{:?}", start.elapsed());
        let start = Instant::now();
        assert!(ask(hwnd).is_none(), "still busy with it");
        assert!(start.elapsed() < Duration::from_millis(5));
        drop(wake);
        hanging.join().unwrap();
        ready(Duration::from_secs(5));
        assert!(ask(hwnd).is_some());
    }
    unsafe extern "system" fn plain(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        DefWindowProcW(h, m, w, l)
    }

    #[test]
    fn a_window_that_is_gone() {
        let gone = HWND(0x7FFF_FFF0 as _);
        assert_eq!(to_screen(gone, RECT::default()), None);
        assert!(!plausible(Area { x: 0, y: 0, w: 1, h: 20 }, gone));
        assert_eq!(of_thread(1), (0, None));
        assert!(ask(0).is_none());
    }
}
