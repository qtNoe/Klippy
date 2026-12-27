//! Tries on the real desktop what no test can: the keyboard hook, coming to the front, the caret of other programs,
//! pasting, the tray icon and its menu. Run it by hand:
//!
//! ```text
//! cargo run -p klippy-platform --example live            Win+V
//! cargo run -p klippy-platform --example live -- hotkey  Ctrl+Shift+V
//! ```
//!
//! Put the caret into some text field and press the shortcut. A small window must appear below the caret and have the
//! keyboard. Enter pastes a line of text into the text field (THIS REPLACES YOUR CLIPBOARD), Esc closes the window.
//! Copies are listed by kind and size only. "Quit" in the tray menu ends the program.
use klippy_core::Content;
use klippy_platform::*;
use std::cell::RefCell;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{GetStockObject, HBRUSH, WHITE_BRUSH};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::w;

struct App {
    events: Receiver<(Instant, Event)>,
    tray: Tray,
    state: TrayState,
    target: Option<Target>,
}
thread_local!(static APP: RefCell<Option<App>> = const { RefCell::new(None) });

fn main() -> Result<()> {
    let win_v = !std::env::args().any(|a| a == "hotkey");
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }?;
    let hwnd = unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(window),
            lpszClassName: w!("KlippyLive"),
            hbrBackground: HBRUSH(GetStockObject(WHITE_BRUSH).0),
            ..Default::default()
        };
        RegisterClassW(&class);
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.lpszClassName,
            w!("Enter: paste, Esc: close"),
            WS_POPUPWINDOW | WS_CAPTION,
            0,
            0,
            360,
            120,
            None,
            None,
            None,
            None,
        )?
    };
    let (send, events) = channel();
    let (send, to) = (Mutex::new(send), hwnd.0 as isize);
    let sink: Sink = Arc::new(move |e| {
        let _ = send.lock().unwrap().send((Instant::now(), e));
        let _ = unsafe { PostMessageW(Some(HWND(to as _)), WM_APP, WPARAM(0), LPARAM(0)) };
    });
    let Some(_first) = single_instance(sink.clone()) else {
        println!("already running; that one has been told");
        return Ok(());
    };
    let state = TrayState { paused: false, autostart: autostart(), german: german() };
    println!("{:?}, autostart {}, data in {}", look(), state.autostart, data_dir().display());
    let tray = Tray::new(sink.clone(), state)?;
    let _watcher = Watcher::start(sink.clone(), WatchRules::default())?;
    let _keys = Keys::start(sink, win_v)?;
    APP.set(Some(App { events, tray, state, target: None }));
    println!("ready; press {}", if win_v { "Win+V" } else { "Ctrl+Shift+V" });
    let mut m = MSG::default();
    while unsafe { GetMessageW(&mut m, None, 0, 0) }.0 > 0 {
        unsafe { DispatchMessageW(&m) };
    }
    APP.set(None);
    Ok(())
}

/// Shows or hides the window and says how that went.
fn toggle(hwnd: HWND, pressed: Instant) {
    if unsafe { IsWindowVisible(hwnd) }.as_bool() {
        let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
        return;
    }
    let target = Target::current();
    let caret = target.caret();
    let asked = pressed.elapsed();
    let (x, y) = caret.map_or_else(pointer, |c| (c.x, c.y + c.h));
    let screen = screen_at(x, y);
    unsafe {
        let _ = SetWindowPos(hwnd, None, x, y + 4, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_SHOWWINDOW);
        let front = focus(hwnd.0 as isize);
        println!(
            "caret {caret:?} after {asked:?}; in front: {front}, keyboard: {}, {:?} after the key; {screen:?}",
            GetFocus() == hwnd,
            pressed.elapsed()
        );
    }
    APP.with_borrow_mut(|a| a.as_mut().unwrap().target = Some(target));
}

fn paste(hwnd: HWND) {
    let Some(target) = APP.with_borrow_mut(|a| a.as_mut().unwrap().target.take()) else { return };
    let start = Instant::now();
    let content = Content::Text { text: "Klippy was here".into(), html: None, rtf: None };
    if let Err(e) = write_clipboard(&content, false) {
        return println!("clipboard: {e}");
    }
    let to = hwnd.0 as isize;
    // The window stays until the keys are up, so that a held Enter does not end up in the other program.
    target.paste(Box::new(move |r| {
        println!("pasted: {r:?} after {:?}", start.elapsed());
        let _ = unsafe { ShowWindowAsync(HWND(to as _), SW_HIDE) };
    }));
}

fn on_event(hwnd: HWND, at: Instant, event: Event) {
    match event {
        Event::Toggle => toggle(hwnd, at),
        Event::Again => println!("started a second time"),
        Event::Theme => println!("theme: {:?}", look()),
        Event::Copied(c) => {
            let what = match c.content {
                Content::Text { text, html, rtf } => {
                    format!("text of {} characters, html {}, rtf {}", text.chars().count(), html.is_some(), rtf.is_some())
                }
                Content::Image { png, w, h } => format!("picture {w}×{h}, {} KB", png.len() / 1024),
                Content::Files(f) => format!("{} files", f.len()),
            };
            println!("copied from {:?}: {what}", c.source);
        }
        Event::Tray(c) => {
            println!("tray: {c:?}");
            APP.with_borrow_mut(|a| {
                let a = a.as_mut().unwrap();
                match c {
                    TrayCommand::Pause => a.state.paused ^= true,
                    // Only the check mark: this is a test and must not register itself.
                    TrayCommand::Autostart => a.state.autostart ^= true,
                    TrayCommand::Quit => unsafe { PostQuitMessage(0) },
                    _ => {}
                }
                a.tray.update(a.state);
            });
        }
    }
}

extern "system" fn window(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_APP => {
            while let Some((at, e)) = APP.with_borrow(|a| a.as_ref().and_then(|a| a.events.try_recv().ok())) {
                on_event(hwnd, at, e);
            }
        }
        WM_KEYDOWN if w.0 == VK_RETURN.0 as usize => paste(hwnd),
        WM_KEYDOWN if w.0 == VK_ESCAPE.0 as usize => drop(unsafe { ShowWindow(hwnd, SW_HIDE) }),
        _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
    LRESULT(0)
}
