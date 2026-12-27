//! What the other modules share: threads that own a window, waiting, handles, wide strings.
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc;
use std::thread::JoinHandle;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{w, Error, Result, PCWSTR};

/// `dwExtraInfo` of all input we send, so that our own hook lets it pass.
pub const OWN_INPUT: usize = 0x4B4C_4950;
/// A key no keyboard has and no program reacts to.
pub const NO_KEY: u16 = 0xE8;

pub const CLASS: PCWSTR = w!("Klippy.Worker");
/// Windows sends messages from here upwards only to those who registered them.
pub const APP: u32 = WM_APP;

pub fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

/// The text before the first NUL.
pub fn unwide(s: &[u16]) -> String {
    String::from_utf16_lossy(s.split(|c| *c == 0).next().unwrap_or_default())
}

pub fn fail(text: &str) -> Error {
    Error::new(E_FAIL, text)
}

/// A kernel handle that closes itself.
pub struct Handle(pub HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: whoever fills `Handle` hands over an open handle nobody else closes.
        let _ = unsafe { CloseHandle(self.0) };
    }
}
// SAFETY: kernel handles are valid in the whole process.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

/// COM works on every thread from now on, also on those that never initialise it.
pub fn com() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: only counts; the multithreaded apartment then lives as long as the process.
    ONCE.call_once(|| {
        let _ = unsafe { CoIncrementMTAUsage() };
    });
}

/// While this lives, the thread sees and gives physical pixels, whatever the program declared.
pub struct PhysicalPixels(DPI_AWARENESS_CONTEXT);
impl PhysicalPixels {
    pub fn new() -> Self {
        // SAFETY: changes only the calling thread, and `drop` puts the old value back.
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}
impl Drop for PhysicalPixels {
    fn drop(&mut self) {
        if !self.0 .0.is_null() {
            // SAFETY: the value came from the same function.
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}

/// Something one thread waits for and another one signals.
pub struct Signal(Handle);
impl Signal {
    pub fn new() -> Result<Self> {
        // SAFETY: plain call; the result is checked.
        Ok(Self(Handle(unsafe { CreateEventW(None, true, false, None) }?)))
    }
    pub fn set(&self) {
        // SAFETY: the handle lives as long as `self`.
        let _ = unsafe { SetEvent(self.0 .0) };
    }
    /// Ordinary waits end with the 15.6 ms clock tick; this one is exact to about half a millisecond.
    pub fn wait(&self, limit: std::time::Duration) -> bool {
        // SAFETY: both handles live until the end of this function.
        unsafe {
            if WaitForSingleObject(self.0 .0, 0) == WAIT_OBJECT_0 {
                return true;
            }
            let Ok(timer) = CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0) else {
                return WaitForSingleObject(self.0 .0, limit.as_millis() as u32) == WAIT_OBJECT_0;
            };
            let timer = Handle(timer);
            let due = -((limit.as_nanos() / 100) as i64).max(1);
            if SetWaitableTimer(timer.0, &due, 0, None, None, false).is_err() {
                return false;
            }
            WaitForMultipleObjects(&[self.0 .0, timer.0], false, INFINITE) == WAIT_OBJECT_0
        }
    }
}

/// Gets the messages of one window. Returns false to let Windows handle this one.
pub type Handler = Box<dyn Fn(u32, WPARAM, LPARAM) -> bool>;
/// Tells the compiler what a closure is.
pub fn handler(f: impl Fn(u32, WPARAM, LPARAM) -> bool + 'static) -> Result<Handler> {
    Ok(Box::new(f))
}

#[derive(Clone, Copy, PartialEq)]
pub enum Place {
    /// Gets only what is sent to it.
    MessageOnly,
    /// An invisible top-level window: also gets what Windows announces to everybody.
    Broadcasts,
}

/// A thread that sleeps in `GetMessageW` and owns one invisible window. Dropping it ends the thread.
pub struct Pump {
    hwnd: isize,
    thread: Option<JoinHandle<()>>,
}

impl Pump {
    /// `setup` runs on the new thread; its error comes back here.
    pub fn spawn(name: &str, title: &str, place: Place, setup: impl FnOnce(HWND) -> Result<Handler> + Send + 'static) -> Result<Pump> {
        let (tell, told) = mpsc::channel::<Result<isize>>();
        let title = wide(title);
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let _pixels = PhysicalPixels::new();
                let window = match Window::new(&title, place) {
                    Ok(w) => w,
                    Err(e) => return drop(tell.send(Err(e))),
                };
                match setup(window.0) {
                    Ok(handler) => {
                        let _ = tell.send(Ok(window.0 .0 as isize));
                        window.run(&handler);
                    }
                    Err(e) => drop(tell.send(Err(e))),
                }
            })
            .map_err(|_| fail("could not start a thread"))?;
        let hwnd = told.recv().map_err(|_| fail("a thread ended early"))??;
        Ok(Pump { hwnd, thread: Some(thread) })
    }

    pub fn post(&self, msg: u32, w: usize) {
        // SAFETY: posting to a window that is gone only fails.
        let _ = unsafe { PostMessageW(Some(HWND(self.hwnd as _)), msg, WPARAM(w), LPARAM(0)) };
    }
}

impl Drop for Pump {
    fn drop(&mut self) {
        self.post(WM_CLOSE, 0);
        if let Some(t) = self.thread.take().filter(|t| t.thread().id() != std::thread::current().id()) {
            // The thread takes hook and tray icon away, so wait for it, but never hang on it.
            // SAFETY: `t` keeps the handle open.
            unsafe { WaitForSingleObject(HANDLE(t.as_raw_handle()), 2000) };
        }
    }
}

/// An invisible window on the thread that created it.
pub struct Window(pub HWND);
impl Window {
    pub fn new(title: &[u16], place: Place) -> Result<Window> {
        debug_assert_eq!(title.last(), Some(&0));
        // SAFETY: class and title are NUL-terminated and outlive the calls; `procedure` is `extern "system"`.
        unsafe {
            let module: HINSTANCE = GetModuleHandleW(None)?.into();
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(procedure),
                hInstance: module,
                lpszClassName: CLASS,
                ..Default::default()
            };
            // Fails from the second window on because the class exists. Any other reason makes the next call fail.
            RegisterClassExW(&class);
            let parent = (place == Place::MessageOnly).then_some(HWND_MESSAGE);
            CreateWindowExW(WS_EX_TOOLWINDOW, CLASS, PCWSTR(title.as_ptr()), WS_POPUP, 0, 0, 0, 0, parent, None, Some(module), None)
                .map(Window)
        }
    }

    fn run(self, handler: &Handler) {
        // SAFETY: `handler` outlives the loop, and `procedure` stops using the pointer at WM_NCDESTROY.
        unsafe {
            SetWindowLongPtrW(self.0, GWLP_USERDATA, handler as *const Handler as isize);
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
    }
}
impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: same thread that created it. After WM_CLOSE it is gone already and this only fails.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let handler = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Handler;
    if msg == WM_NCDESTROY {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        if !handler.is_null() {
            PostQuitMessage(0);
        }
    } else if !handler.is_null() {
        if let Ok(true) = catch_unwind(AssertUnwindSafe(|| (*handler)(msg, w, l))) {
            return LRESULT(0);
        }
    }
    DefWindowProcW(hwnd, msg, w, l)
}

/// (Re)start a timer that fires once; `fired` must be called when its WM_TIMER arrives.
pub fn once(hwnd: HWND, id: usize, ms: u32) {
    // SAFETY: the window belongs to the calling thread.
    unsafe { SetTimer(Some(hwnd), id, ms, None) };
}
pub fn fired(hwnd: HWND, id: usize) {
    // SAFETY: as above; stopping a timer that does not run only fails.
    let _ = unsafe { KillTimer(Some(hwnd), id) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn pump_delivers_and_ends() {
        let (tx, rx) = mpsc::channel();
        let p = Pump::spawn("test", "t", Place::MessageOnly, move |_| {
            handler(move |msg, w, _| {
                if msg == APP {
                    tx.send(w.0).unwrap();
                    assert_ne!(w.0, 1, "a panic in a handler stays there");
                }
                msg == APP
            })
        })
        .unwrap();
        for n in 0..3 {
            p.post(APP, n);
        }
        drop(p);
        assert_eq!(rx.iter().collect::<Vec<_>>(), [0, 1, 2]);
    }

    #[test]
    fn pump_reports_a_failed_setup() {
        let r = Pump::spawn("test", "t", Place::MessageOnly, |_| Err(fail("no")));
        assert_eq!(r.err().unwrap().message(), "no");
    }

    #[test]
    fn waiting_is_exact() {
        let s = Signal::new().unwrap();
        let t = Instant::now();
        assert!(!s.wait(Duration::from_millis(15)));
        let took = t.elapsed();
        assert!(took >= Duration::from_millis(14) && took < Duration::from_millis(40), "{took:?}");
        s.set();
        assert!(s.wait(Duration::from_millis(15)));
    }

    #[test]
    fn strings() {
        assert_eq!(unwide(&wide("Grüße 🙂")), "Grüße 🙂");
        assert_eq!(unwide(&[]), "");
    }
}
