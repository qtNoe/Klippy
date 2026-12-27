//! Klippy: what was copied, a key away.
//!
//! `klippy` runs in the background and opens with Win+V. For trying things out:
//! `--demo` opens with invented things, without touching the clipboard, the keys or saved data,
//! and with `--aside` beside the screen, for tests that must not get in the way;
//! `--render <folder> [name]` paints the views into files; `--bench` measures.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod access;
mod app;
mod bench;
mod demo;
mod doc;
mod edit;
mod glyphs;
mod grid;
mod list;
mod load;
mod mem;
mod panel;
mod pic;
mod place;
mod render;
mod scroll;
mod stage;
mod state;
mod strings;
mod view;
mod win;

use app::{App, Mode, Start};
use klippy_core::{History, Settings};
use klippy_platform as os;
use smooth_compose::Gfx;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use win::{Ev, Inbox};
use windows::core::{Result, HSTRING};
use windows::System::DispatcherQueueController;
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::Win32::System::WinRT::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

/// The compositor needs one on the thread that uses it, for as long as the thread lives.
fn dispatcher() -> Result<DispatcherQueueController> {
    let options = DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_NONE };
    // SAFETY: the structure is filled in and says how large it is.
    unsafe { CreateDispatcherQueueController(options) }
}

/// How long ago this process was started.
fn age() -> Duration {
    let (mut start, mut a, mut b, mut c) = Default::default();
    // SAFETY: writes to locals.
    let _ = unsafe { GetProcessTimes(GetCurrentProcess(), &mut start, &mut a, &mut b, &mut c) };
    // Windows counts from 1601, in steps of 100 ns.
    let start = ((start.dwHighDateTime as u64) << 32 | start.dwLowDateTime as u64).saturating_sub(116_444_736_000_000_000);
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    now.saturating_sub(Duration::from_nanos(start * 100))
}

fn say(title: &str, text: &str) {
    // SAFETY: both strings outlive the call.
    unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from(title), MB_OK | MB_ICONERROR) };
}

fn main() {
    let since_start = age();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |a: &str| args.iter().any(|x| x == a);
    // SAFETY: before any window is made.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        if !args.is_empty() {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
    let _com = win::Com::new();
    let _queue = dispatcher();
    let result = if has("--render") {
        let rest: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
        let dir = rest.first().map_or("render", |s| s.as_str());
        Gfx::new().map(|gfx| render::run(&gfx, Path::new(dir), rest.get(1).map(|s| s.as_str())))
    } else if has("--bench") {
        bench::run(since_start, Arc::default(), os::look());
        Ok(())
    } else if has("--demo") {
        demo(if has("--aside") { Mode::Bench } else { Mode::Demo }, if has("--few") { 3 } else { 900 })
    } else {
        real()
    };
    if let Err(e) = result {
        eprintln!("{e}");
        say("Klippy", &e.to_string());
    }
}

fn turn(app: &RefCell<App>, inbox: &Inbox) {
    let events = inbox.take();
    if !events.is_empty() {
        app.borrow_mut().turn(events);
    }
}

fn real() -> Result<()> {
    let inbox: Arc<Inbox> = Arc::default();
    let to = inbox.clone();
    let sink: os::Sink = Arc::new(move |e| to.push(Ev::Os(e)));
    // Two of us with one history would lose entries. The other one opens instead.
    let Some(_only) = os::single_instance(sink.clone()) else { return Ok(()) };
    let german = os::german();
    let dir = os::data_dir();
    let set = Settings::load(&dir);
    let history = match History::open(&dir, set.limits) {
        Ok(h) => h,
        Err(e) => {
            say("Klippy", &format!("{}\n\n{e}", if german { strings::DE.no_history } else { strings::EN.no_history }));
            return Ok(());
        }
    };
    let gfx = Gfx::new()?;
    let app = App::new(&gfx, inbox.clone(), Mode::Real, Start { dir, history, set, look: os::look(), german })?;
    let app = Rc::new(RefCell::new(app));
    let last = Rc::downgrade(&app);
    win::on_shutdown(move || {
        if let Some(app) = last.upgrade() {
            if let Ok(app) = app.try_borrow() {
                app.state.history.flush();
            }
        }
    });
    {
        let mut a = app.borrow_mut();
        a.state.autostart = os::autostart();
        a.sys.sink = Some(sink.clone());
        a.sys.watcher = os::Watcher::start(sink.clone(), a.rules()).ok();
        a.sys.tray = os::Tray::new(sink.clone(), a.tray_state()).ok();
        match os::Keys::start(sink, a.state.set.win_v) {
            Ok(k) => a.sys.keys = Some(k),
            Err(_) => a.no_shortcut(),
        }
    }
    while win::pump() {
        turn(&app, &inbox);
    }
    // First nothing new comes in, then what is there is written down.
    app.borrow_mut().sys = Default::default();
    turn(&app, &inbox);
    Ok(())
}

fn demo(mode: Mode, entries: usize) -> Result<()> {
    let inbox: Arc<Inbox> = Arc::default();
    let home = std::env::temp_dir().join(format!("klippy-demo-{}", std::process::id()));
    let german = os::german();
    let set = Settings::default();
    let _ = std::fs::create_dir_all(&home);
    match History::open(&home, set.limits) {
        Ok(mut history) => {
            demo::fill_up(&mut history, entries);
            if entries > 20 {
                demo::fill(&mut history, german);
            }
            let gfx = Gfx::new()?;
            let app = RefCell::new(App::new(&gfx, inbox.clone(), mode, Start { dir: home.clone(), history, set, look: os::look(), german })?);
            app.borrow_mut().show();
            while !app.borrow().over() && win::pump() {
                turn(&app, &inbox);
            }
        }
        Err(e) => eprintln!("{e}"),
    }
    demo::clean_up(&home);
    Ok(())
}
