//! The icon in the taskbar and its menu. Its window is also the one that hears about a new theme.
use crate::image::{make_icon, Icon};
use crate::win::{fired, handler, once, wide, Place, Pump, APP};
use crate::{look, Event, Look, Pixels, Result, Sink, TrayCommand, TrayState};
use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::*;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{w, PCWSTR};

const CLICK: u32 = APP;
const UPDATE: u32 = APP + 1;
const START: u32 = APP + 2;
/// Timers, each running only right after something has happened.
const RETRY: usize = 1;
const SETTLE: usize = 2;
/// Changing the theme announces itself a dozen times.
const SETTLE_MS: u32 = 120;
const ID: u32 = 1;

/// The tray icon, on a thread of its own. While it exists, `Event::Theme` comes through the same sink.
pub struct Tray {
    pump: Pump,
    state: Arc<Mutex<TrayState>>,
}

impl Tray {
    /// Returns at once; the icon appears as soon as the taskbar is there.
    pub fn new(sink: Sink, s: TrayState) -> Result<Tray> {
        let state = Arc::new(Mutex::new(s));
        let ours = state.clone();
        let pump = Pump::spawn("klippy-tray", "tray", Place::Broadcasts, move |hwnd| {
            // SAFETY: a literal name; our own window. The filter matters only when we run as administrator.
            let explorer_started = unsafe {
                let msg = RegisterWindowMessageW(w!("TaskbarCreated"));
                let _ = ChangeWindowMessageFilterEx(hwnd, msg, MSGFLT_ALLOW, None);
                PostMessageW(Some(hwnd), START, WPARAM(0), LPARAM(0))?;
                msg
            };
            let t = Icons {
                hwnd,
                sink,
                state: ours,
                icon: RefCell::new(None),
                drawn: Cell::new(None),
                look: Cell::new(look::look()),
                tries: Cell::new(0),
                menu: Cell::new(false),
                clicked: Cell::new(0),
            };
            handler(move |msg, w, l| {
                match msg {
                    START => {
                        look::dark_menus();
                        t.add();
                    }
                    CLICK => t.clicked(l.0 as u32 & 0xFFFF, w.0 as i16 as i32, (w.0 >> 16) as i16 as i32),
                    UPDATE => t.refresh(),
                    WM_TIMER if w.0 == RETRY => {
                        fired(hwnd, RETRY);
                        t.add();
                    }
                    WM_TIMER if w.0 == SETTLE => {
                        fired(hwnd, SETTLE);
                        t.settled();
                    }
                    WM_SETTINGCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED | WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SYSCOLORCHANGE => {
                        once(hwnd, SETTLE, SETTLE_MS);
                        return false;
                    }
                    WM_DESTROY => t.remove(),
                    m if m == explorer_started => {
                        t.tries.set(0);
                        t.add();
                    }
                    _ => return false,
                }
                true
            })
        })?;
        Ok(Tray { pump, state })
    }

    pub fn update(&self, s: TrayState) {
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = s;
        self.pump.post(UPDATE, 0);
    }
}

struct Icons {
    hwnd: HWND,
    sink: Sink,
    state: Arc<Mutex<TrayState>>,
    icon: RefCell<Option<Icon>>,
    /// Size, dark taskbar and state that `icon` was drawn for.
    drawn: Cell<Option<(u32, bool, TrayState)>>,
    look: Cell<Look>,
    tries: Cell<u32>,
    menu: Cell<bool>,
    clicked: Cell<i32>,
}

impl Icons {
    fn state(&self) -> TrayState {
        *self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.hwnd, uID: ID, ..Default::default() }
    }

    /// Draws the icon if anything about it has changed.
    fn draw(&self) -> bool {
        // SAFETY: take and return numbers.
        let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()) }.clamp(16, 256) as u32;
        let want = (size, look::dark_taskbar(), self.state());
        if self.drawn.get() == Some(want) {
            return false;
        }
        if let Ok(icon) = make_icon(&picture(size, want.1, want.2.paused)) {
            self.icon.replace(Some(icon));
            self.drawn.set(Some(want));
        }
        true
    }

    fn full_data(&self) -> NOTIFYICONDATAW {
        let mut d = self.data();
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        d.uCallbackMessage = CLICK;
        d.hIcon = self.icon.borrow().as_ref().map_or(HICON::default(), |i| i.0);
        let s = self.state();
        let tip = match (s.paused, s.german) {
            (false, _) => "Klippy",
            (true, true) => "Klippy – pausiert",
            (true, false) => "Klippy – paused",
        };
        d.szTip.iter_mut().zip(wide(tip)).for_each(|(t, c)| *t = c);
        d
    }

    fn add(&self) {
        self.draw();
        let mut d = self.full_data();
        // SAFETY: `d` says its own size and lives longer than the calls; Explorer copies the icon.
        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &d).as_bool() || Shell_NotifyIconW(NIM_MODIFY, &d).as_bool() {
                d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &d);
            } else if self.tries.get() < 8 {
                // Explorer is still starting. Should it take longer, it tells us when it is ready.
                self.tries.set(self.tries.get() + 1);
                once(self.hwnd, RETRY, 250 << self.tries.get());
            }
        }
    }

    fn refresh(&self) {
        if self.draw() {
            // SAFETY: as in `add`.
            let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.full_data()) };
        }
    }

    fn remove(&self) {
        // SAFETY: as in `add`.
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data()) };
    }

    fn settled(&self) {
        let new = look::look();
        if self.look.replace(new) != new {
            look::dark_menus();
            (self.sink)(Event::Theme);
        }
        self.refresh();
    }

    fn clicked(&self, what: u32, x: i32, y: i32) {
        /// NIN_SELECT with the "by keyboard" bit.
        const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
        match what {
            NIN_SELECT | NIN_KEYSELECT => {
                // Enter on the icon arrives twice.
                // SAFETY: returns a number.
                let now = unsafe { GetMessageTime() };
                if now.wrapping_sub(self.clicked.replace(now)) as u32 > 200 {
                    (self.sink)(Event::Tray(TrayCommand::Open));
                }
            }
            WM_CONTEXTMENU if !self.menu.replace(true) => {
                let command = self.ask(x, y);
                self.menu.set(false);
                if let Some(c) = command {
                    (self.sink)(Event::Tray(c));
                }
            }
            _ => {}
        }
    }

    /// Shows the menu and waits for the answer. Messages for this window keep coming in meanwhile.
    fn ask(&self, x: i32, y: i32) -> Option<TrayCommand> {
        struct Menu(HMENU);
        impl Drop for Menu {
            fn drop(&mut self) {
                // SAFETY: created below, never attached to a window.
                let _ = unsafe { DestroyMenu(self.0) };
            }
        }
        let lines = menu(self.state());
        // SAFETY: our own menu and window; every text ends with NUL and is copied by the call.
        unsafe {
            let m = Menu(CreatePopupMenu().ok()?);
            for (n, line) in lines.iter().enumerate() {
                match line {
                    Some((_, text, checked)) => {
                        let text = wide(text);
                        AppendMenuW(m.0, if *checked { MF_STRING | MF_CHECKED } else { MF_STRING }, n + 1, PCWSTR(text.as_ptr())).ok()?;
                    }
                    None => AppendMenuW(m.0, MF_SEPARATOR, 0, PCWSTR::null()).ok()?,
                }
            }
            let _ = SetMenuDefaultItem(m.0, 0, 1);
            // Without both, the menu stays open when the user clicks somewhere else.
            let _ = SetForegroundWindow(self.hwnd);
            let chosen =
                TrackPopupMenuEx(m.0, (TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN).0, x, y, self.hwnd, None).0;
            let _ = PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            lines.get((chosen as usize).checked_sub(1)?)?.as_ref().map(|l| l.0)
        }
    }
}

type Line = Option<(TrayCommand, &'static str, bool)>;
/// `None` is a line between groups.
fn menu(s: TrayState) -> [Line; 8] {
    use TrayCommand::*;
    let t = |german, english| if s.german { german } else { english };
    [
        Some((Open, t("Öffnen", "Open"), false)),
        Some((Pause, t("Pause", "Pause"), s.paused)),
        None,
        Some((Settings, t("Einstellungen …", "Settings…"), false)),
        Some((Autostart, t("Mit Windows starten", "Start with Windows"), s.autostart)),
        Some((Clear, t("Verlauf leeren …", "Clear history…"), false)),
        None,
        Some((Quit, t("Beenden", "Quit"), false)),
    ]
}

/// A clipboard in the style of the other taskbar icons: thin lines, white or black. Straight alpha.
fn picture(size: u32, dark: bool, paused: bool) -> Pixels {
    let ink = if dark { 255 } else { 0 };
    // Everything in units of a sixteenth of the icon, on whole pixels at size 16.
    let unit = size as f32 / 16.0;
    let mut bgra = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let p = ((x as f32 + 0.5) / unit, (y as f32 + 0.5) / unit);
            let board = rect(p, (2.5, 2.5, 13.5, 14.5), 2.0).abs() - 0.5;
            let clip = rect(p, (5.0, 1.0, 11.0, 4.0), 1.2);
            let inside = if paused {
                rect(p, (6.0, 6.5, 7.2, 11.5), 0.5).min(rect(p, (8.8, 6.5, 10.0, 11.5), 0.5))
            } else {
                rect(p, (5.0, 7.0, 11.0, 8.0), 0.4).min(rect(p, (5.0, 10.0, 9.0, 11.0), 0.4))
            };
            let distance = board.min(clip).min(inside) * unit;
            let alpha = (0.5 - distance).clamp(0.0, 1.0) * if paused { 0.6 } else { 1.0 };
            bgra.extend([ink, ink, ink, (alpha * 255.0).round() as u8]);
        }
    }
    Pixels { w: size, h: size, bgra }
}

/// Distance to a rounded rectangle (left, top, right, bottom); negative inside.
fn rect((x, y): (f32, f32), (l, t, r, b): (f32, f32, f32, f32), radius: f32) -> f32 {
    let dx = (x - (l + r) / 2.0).abs() - (r - l) / 2.0 + radius;
    let dy = (y - (t + b) / 2.0).abs() - (b - t) / 2.0 + radius;
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATE: TrayState = TrayState { paused: false, autostart: true, german: true };

    #[test]
    fn menus() {
        let german = menu(STATE);
        let english = menu(TrayState { german: false, paused: true, ..STATE });
        assert_eq!(german.map(|l| l.map(|l| l.0)), english.map(|l| l.map(|l| l.0)));
        let checked = |m: [Line; 8]| m.into_iter().flatten().filter(|l| l.2).map(|l| l.0).collect::<Vec<_>>();
        assert_eq!(checked(german), [TrayCommand::Autostart]);
        assert_eq!(checked(english), [TrayCommand::Pause, TrayCommand::Autostart]);
        assert_eq!(german[0].unwrap().1, "Öffnen");
        assert_eq!(german.iter().flatten().count(), 6);
    }

    #[test]
    fn icons() {
        for size in [16, 20, 24, 32, 48] {
            let normal = picture(size, true, false);
            assert_eq!(normal.bgra.len(), (size * size * 4) as usize);
            let at = |p: &Pixels, x: u32, y: u32| p.bgra[((y * size + x) * 4 + 3) as usize];
            assert_eq!(at(&normal, 0, 0), 0);
            assert!(at(&normal, size / 2, size * 5 / 32) > 200, "the clip");
            assert!(normal.bgra != picture(size, true, true).bgra && normal.bgra != picture(size, false, false).bgra);
            make_icon(&normal).unwrap();
        }
    }
}
