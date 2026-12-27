//! Ties everything together: events change the state, the state becomes a scene, the scene goes on the stage.
use crate::glyphs::Glyphs;
use crate::load::Images;
use crate::panel::Board;
use crate::place::{place, Place, Size};
use klippy_core::settings::Position;
use crate::stage::Stage;
use crate::state::{unix_ms, Effect, Hot, Mods, Page, State};
use crate::view::{self, icon, main, notice, Act, Role, Scene, Theme, Zone};
use crate::win::{self, Ev, Inbox, Windows};
use klippy_core::glyphs::Recent;
use klippy_core::{Capture, Content, History, Settings};
use klippy_platform::{self as os, Area, Event, Keys, Look, Pasted, Target, Tray, TrayCommand, TrayState, WatchRules, Watcher};
use smooth_compose::Gfx;
use smooth_shapes::Rect;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsWindow, PostQuitMessage, SetForegroundWindow};

/// How much of the outside world there is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Real,
    /// Invented data; reads and writes nothing outside, takes no keys.
    Demo,
    /// Like `Demo`, beside the screen and without ever taking the focus.
    Bench,
}

/// What was there before the window.
pub struct Start {
    pub dir: PathBuf,
    pub history: History,
    pub set: Settings,
    pub look: Look,
    pub german: bool,
}

/// What holds on to the system; let go of in this order.
#[derive(Default)]
pub struct System {
    pub sink: Option<os::Sink>,
    pub keys: Option<Keys>,
    pub watcher: Option<Watcher>,
    pub tray: Option<Tray>,
}

enum Drag {
    /// Selecting text in a field that begins at this x, in main coordinates.
    Text(f32),
    /// Where the thumb of the scroll bar is held, from its top.
    Bar(Zone, f32),
    /// Pressed, but not let go yet.
    Press(Hot),
}

pub struct App {
    pub state: State,
    stage: Stage,
    win: Windows,
    inbox: Arc<Inbox>,
    mode: Mode,
    dir: PathBuf,
    german: bool,
    look: Look,
    pub sys: System,
    scene: Scene,
    place: Place,
    open: bool,
    /// The keyboard goes back to where it was, except when it was taken from us.
    target: Option<Target>,
    before: HWND,
    drag: Option<Drag>,
    /// Pointer position when it opened: resting there does not count as pointing.
    resting: Option<(i32, i32)>,
    /// Paint once for the next opening.
    prepare_at: Option<Instant>,
    trim_at: Option<Instant>,
    /// Layers have been given up; what they held is free once the compositor has heard of it.
    sweep_at: Option<Instant>,
    notice_until: Option<Instant>,
    /// Windows did not let us have the keyboard at once; ask again.
    focus_at: Option<Instant>,
    /// When the shortcut has been changed for sure, or could not be.
    check_at: Option<Instant>,
}

/// After closing, wait a little before giving memory back: people open it twice in a row.
const TRIM: Duration = Duration::from_millis(1200);
/// How long the compositor takes to let go of what was given up.
const SWEEP: Duration = Duration::from_millis(250);
/// Several copies in a row are painted once.
const PREPARE: Duration = Duration::from_millis(120);
const NOTICE: Duration = Duration::from_millis(4200);
/// How close to the edge the scroll bar can be grabbed.
const GRAB: f32 = 12.0;

impl App {
    pub fn new(gfx: &Rc<Gfx>, inbox: Arc<Inbox>, mode: Mode, start: Start) -> windows::core::Result<App> {
        let Start { dir, history, set, look, german } = start;
        let win = Windows::new(&inbox)?;
        let stage = Stage::new(gfx, win.picture)?;
        let to = inbox.clone();
        let images = Images::new(move |l| to.push(Ev::Loaded(l)));
        let theme = Theme::new(look, &set, german);
        let to = inbox.clone();
        let glyphs = Glyphs::new(dir.clone(), move |g| to.push(Ev::Glyphs(g)));
        let mut state = State::new(history, set, theme, gfx.shared.clone(), images, glyphs, Recent::load(&dir));
        state.scale = os::screen_at(0, 0).scale;
        let area = Area::default();
        let place = place(Default::default(), area, Area { x: 0, y: 0, w: 1920, h: 1080 }, state.scale, view::H);
        let mut app = App {
            state,
            stage,
            win,
            inbox,
            mode,
            dir,
            german,
            look,
            sys: System::default(),
            scene: Scene::default(),
            place,
            open: false,
            target: None,
            before: HWND::default(),
            drag: None,
            resting: None,
            prepare_at: None,
            trim_at: Some(Instant::now() + TRIM),
            sweep_at: None,
            notice_until: None,
            focus_at: None,
            check_at: None,
        };
        // Painted now, so that the first opening is as fast as every other.
        app.sync();
        Ok(app)
    }
    /// Closed, and nothing to be seen any more.
    pub fn over(&self) -> bool {
        !self.open && !self.stage.visible()
    }
    /// Whether a timer is running.
    pub fn waits(&self) -> bool {
        self.win.waits()
    }
    /// The middle of the list, in screen pixels.
    pub fn middle(&self) -> (i32, i32) {
        let g = self.place.on_screen(self.place.narrow);
        (g.x + g.w / 2, g.y + g.h / 2)
    }

    // --- picture

    /// Bring the screen up to date. Costs next to nothing if nothing has changed.
    pub fn sync(&mut self) {
        let mut scene = self.state.scene();
        // What is under the pointer may only appear because of the pointer, like the buttons of a row.
        for _ in 0..3 {
            let hot = if self.drag.is_some() { self.state.hot.clone() } else { self.state.pointer.and_then(|at| self.state.hit(&scene, at)) };
            if hot == self.state.hot {
                break;
            }
            self.state.hot = hot;
            scene = self.state.scene();
        }
        let hidden = !self.open;
        if self.stage.sync(&self.state, &mut scene, hidden).is_err() {
            self.recover();
            scene = self.state.scene();
            if let Err(e) = self.stage.sync(&self.state, &mut scene, hidden) {
                eprintln!("painting failed: {e}");
            }
        }
        if self.open {
            self.win.text_cursor(self.state.hot.as_ref().is_some_and(|h| h.role == Role::Field));
            if scene.caret != self.scene.caret {
                self.place_ime(&scene);
            }
            crate::access::publish(self.win.hand, &self.state, &scene, self.main_on_screen(), self.state.scale);
        }
        self.state.animate = false;
        self.scene = scene;
    }
    fn recover(&mut self) {
        self.stage.gfx.recover();
    }
    fn place_ime(&self, scene: &Scene) {
        let Some((zone, r)) = scene.caret else { return };
        let k = self.state.scale;
        let (dx, dy) = self.main_in_hand();
        let y = if zone == Zone::Form { scene.form_port.r.y - self.state.form_scroll.target() } else { 0.0 };
        let x = if zone == Zone::Form { view::PAD } else { 0.0 };
        self.win.ime_at(((r.x + x) * k + dx) as i32, ((r.y + y) * k + dy) as i32, (r.h * k) as i32);
    }
    /// The glass as it is now, without what is still moving.
    fn glass(&self) -> Rect {
        self.place.glass(self.size())
    }
    fn size(&self) -> Size {
        match (&self.state.side, self.state.board) {
            (Some(_), _) => Size::Wide,
            (None, Board::Clips) => Size::Narrow,
            _ => Size::Tall,
        }
    }
    /// The origin of the main view, in pixels from the corner of the hand.
    fn main_in_hand(&self) -> (f32, f32) {
        let g = self.glass();
        (if self.place.left { g.w - self.place.narrow.w } else { 0.0 }, 0.0)
    }
    fn main_on_screen(&self) -> (f32, f32) {
        let (g, (dx, dy)) = (self.place.on_screen(self.glass()), self.main_in_hand());
        (g.x as f32 + dx, g.y as f32 + dy)
    }

    // --- opening and closing

    /// Opens where the settings say, on the monitor with the pointer.
    pub fn show(&mut self) {
        self.notice_until = None;
        self.state.at = Instant::now();
        let (px, py) = os::pointer();
        if self.mode == Mode::Real {
            // While something is still being pasted, the window in front may be our own.
            let front = unsafe { GetForegroundWindow() };
            if front != self.win.hand || self.target.is_none() {
                self.before = front;
                self.target = Some(Target::current());
            }
        }
        // "2 min" becomes "5 min".
        self.state.reset();
        self.sync();
        let (spot, at) = match self.mode {
            // The same place every time.
            Mode::Bench => (Position::Cursor, Area { x: 600, y: 200, w: 1, h: 20 }),
            _ => (self.state.set.position, Area { x: px, y: py, w: 0, h: 0 }),
        };
        let screen = os::screen_at(at.x + at.w / 2, at.y + at.h / 2);
        if self.mode == Mode::Demo {
            self.before = unsafe { GetForegroundWindow() };
        }
        self.place = place(spot, at, screen.work, screen.scale, self.state.h);
        if self.mode == Mode::Bench {
            // Where nobody can see it, but composed all the same.
            self.place.win.x = -30_000;
        }
        self.state.scale = screen.scale;
        self.state.left = self.place.left;
        self.state.tall = self.place.tall.h / screen.scale;
        self.state.set_height(self.place.narrow.h / screen.scale);
        self.resting = Some((px, py));
        self.drag = None;
        self.open = true;
        (self.prepare_at, self.trim_at, self.sweep_at) = (None, None, None);
        // The keyboard first: what is typed from now on waits in our queue while we paint.
        self.win.show(self.place.win, Some(self.place.on_screen(self.glass())));
        if self.mode != Mode::Bench && !os::focus(self.win.hand.0 as isize) {
            self.focus_at = Some(self.state.at + Duration::from_millis(60));
        }
        self.sync();
        if self.stage.open(&self.place, &self.state.theme).is_err() {
            self.recover();
        }
    }
    /// `back`: the keyboard returns to the window that had it.
    pub fn close(&mut self, back: bool) {
        if !std::mem::replace(&mut self.open, false) {
            return;
        }
        self.drag = None;
        let _ = self.stage.close(&self.state.theme);
        if back && self.mode != Mode::Bench {
            self.back();
        }
        self.win.let_go();
        self.win.text_cursor(false);
        crate::access::withdraw();
        self.trim_at = Some(Instant::now() + TRIM);
    }
    /// The keyboard returns to the window that had it.
    fn back(&self) {
        unsafe {
            if GetForegroundWindow() == self.win.hand && IsWindow(Some(self.before)).as_bool() {
                let _ = SetForegroundWindow(self.before);
            }
        }
    }
    /// The glass has faded: get ready for the next time while nobody is waiting.
    fn closed(&mut self) {
        self.win.hide();
        self.state.reset();
        self.sync();
    }
    /// A few words after the window has closed.
    fn notice(&mut self, glyph: char, title: &'static str, hint: &'static str) {
        if self.open {
            return;
        }
        let k = self.state.scale;
        let part = notice::build(&self.state.theme, &self.state.fonts, glyph, title, hint);
        // Where the glass was, or low on the screen if it was nowhere yet.
        let air = (56.0 * k).round();
        let (w, h) = ((notice::NOTICE_W * k).round() + 2.0 * air, (notice::NOTICE_H * k).round() + 2.0 * air);
        let g = self.place.on_screen(self.place.narrow);
        let work = os::screen_at(g.x + g.w / 2, g.y + g.h / 2).work;
        let y = if self.place.above { g.y + g.h - h as i32 + air as i32 } else { g.y - air as i32 };
        let area = Area { x: g.x + g.w / 2 - w as i32 / 2, y: y.clamp(work.y, (work.y + work.h - h as i32).max(work.y)), w: w as i32, h: h as i32 };
        self.closed();
        if self.stage.notice(part, &self.state.theme, k, (w, h)).is_ok() {
            self.win.show(area, None);
            self.notice_until = Some(Instant::now() + NOTICE);
            self.trim_at = Some(Instant::now() + NOTICE + TRIM);
        }
    }

    // --- events

    pub fn handle(&mut self, events: Vec<Ev>) {
        self.state.at = Instant::now();
        let mut changed = false;
        for e in events {
            changed |= self.event(e);
        }
        if changed && (self.open || !self.stage.visible()) {
            self.sync();
        }
        self.schedule();
    }
    fn schedule(&mut self) {
        let next = match self.stage.tick(self.state.at) {
            Ok((next, gone)) => {
                if gone && !self.open {
                    self.closed();
                }
                next
            }
            Err(_) => None,
        };
        let own = if self.open { self.state.deadline() } else { None };
        let wait = [next, own, self.prepare_at, self.trim_at, self.sweep_at, self.notice_until, self.focus_at, self.check_at].into_iter().flatten().min();
        self.win.wake_at(wait);
    }
    fn timer(&mut self) -> bool {
        self.win.timer_done();
        let now = self.state.at;
        let due = |t: &mut Option<Instant>| t.take_if(|t| now >= *t).is_some();
        if due(&mut self.notice_until) {
            let _ = self.stage.close(&self.state.theme);
        }
        if due(&mut self.prepare_at) && !self.open && !self.stage.visible() {
            self.state.reset();
            self.sync();
            self.trim_at.get_or_insert(now + TRIM);
        }
        if due(&mut self.trim_at) && !self.open && !self.stage.visible() {
            self.state.images.trim();
            self.state.glyphs.trim();
            let _ = self.stage.trim();
            self.sweep_at = Some(now + SWEEP);
        }
        if due(&mut self.sweep_at) && !self.open {
            self.stage.gfx.trim();
            crate::mem::trim();
        }
        let mut changed = self.open && self.state.due();
        if due(&mut self.focus_at) && self.open {
            os::focus(self.win.hand.0 as isize);
        }
        if due(&mut self.check_at) {
            self.state.shortcut = self.sys.keys.as_ref().is_some_and(|k| k.active());
            changed = self.open;
        }
        changed
    }

    fn event(&mut self, e: Ev) -> bool {
        match e {
            Ev::Os(e) => return self.outside(e),
            Ev::Loaded(l) => {
                self.state.images.arrived(l);
                return true;
            }
            Ev::Glyphs(g) => return self.state.glyphs_arrived(g),
            Ev::Pasted(p) => {
                let s = self.state.theme.s;
                match p {
                    Pasted::Yes => {}
                    Pasted::Elevated => self.notice(icon::SHIELD, s.elevated, s.elevated_hint),
                    Pasted::Lost => self.notice(icon::WARNING, s.lost, s.lost_hint),
                }
                if !self.open {
                    self.win.let_go();
                }
                return false;
            }
            Ev::NotCopied => {
                self.not_copied();
                return false;
            }
            Ev::Timer => return self.timer(),
            Ev::Display => {
                self.recover();
                // Everything is measured anew when it opens the next time.
                self.close(true);
                return true;
            }
            Ev::Scale => {
                let (x, y) = self.middle();
                if self.open && os::screen_at(x, y).scale != self.state.scale {
                    self.close(true);
                }
                return false;
            }
            Ev::Active(false) => {
                if self.mode == Mode::Real || self.mode == Mode::Demo {
                    self.close(false);
                }
                return false;
            }
            Ev::Close => {
                self.close(true);
                return false;
            }
            _ if !self.open => return false,
            _ => {}
        }
        match e {
            Ev::Key(vk, m) => {
                let was = self.state.numbers;
                self.state.numbers = m.ctrl && !m.alt && self.state.page == Page::Main && self.state.board == Board::Clips;
                if [VK_CONTROL, VK_SHIFT, VK_MENU].contains(&VIRTUAL_KEY(vk)) {
                    return was != self.state.numbers;
                }
                let done = self.state.key(vk, m, &self.scene);
                self.after(done);
                // A second key of the same burst must see what the first one did.
                self.scene = self.state.scene();
            }
            Ev::KeyUp(vk) if VIRTUAL_KEY(vk) == VK_CONTROL => return std::mem::take(&mut self.state.numbers),
            Ev::Text(s) => self.state.insert(&s),
            Ev::Compose(s) => self.state.compose(s),
            Ev::Move(x, y) => return self.moved(x, y),
            Ev::Leave => {
                self.state.pointer = None;
                return self.state.hot.is_some();
            }
            Ev::Down { x, y, double, mods } => {
                self.moved_to(x, y);
                self.down(double, mods);
            }
            Ev::Up => self.up(),
            Ev::Menu(at) => {
                if let Some((x, y)) = at {
                    self.moved_to(x, y);
                }
                let on = self.state.hot.as_ref().and_then(|h| if let Act::Glyph(n) = h.act { Some(n) } else { None });
                // Beside everything there is nothing to choose from.
                if at.is_none() || on.is_some() || self.state.tones.is_some() {
                    self.state.menu(on.filter(|_| at.is_some()));
                }
            }
            Ev::Lost => return self.drag.take().is_some(),
            Ev::Wheel { delta, x, y } => {
                let g = self.place.on_screen(self.glass());
                let at = self.to_main(x - g.x, y - g.y);
                self.state.wheel(&self.scene, delta, at);
            }
            Ev::Invoke(act) => {
                let done = self.state.act(act, Mods::default());
                self.after(done);
            }
            _ => return false,
        }
        true
    }

    fn outside(&mut self, e: Event) -> bool {
        match e {
            Event::Toggle if self.open => self.close(true),
            Event::Toggle | Event::Again | Event::Tray(TrayCommand::Open) => self.show(),
            Event::Copied(c) => return self.copied(c),
            Event::Tray(TrayCommand::Settings) => {
                if !self.open {
                    self.show();
                }
                self.state.open_settings();
                return true;
            }
            Event::Tray(TrayCommand::Clear) => {
                // The question belongs to the button, wherever the wish comes from.
                if !self.open {
                    self.show();
                }
                self.state.ask_to_clear();
                return true;
            }
            Event::Tray(TrayCommand::Pause) => {
                let done = self.state.act(Act::Pause, Mods::default());
                self.after(done);
                self.prepare_at = Some(self.state.at + PREPARE);
                return self.open;
            }
            Event::Tray(TrayCommand::Autostart) => {
                let done = self.state.act(Act::Autostart, Mods::default());
                self.after(done);
                return self.open;
            }
            Event::Tray(TrayCommand::Quit) => unsafe { PostQuitMessage(0) },
            Event::Theme => {
                self.look = os::look();
                self.restyle();
                return true;
            }
        }
        false
    }
    fn copied(&mut self, c: Capture) -> bool {
        self.state.history.add(c);
        if self.open {
            self.state.history_changed();
            return true;
        }
        self.prepare_at = Some(self.state.at + PREPARE);
        false
    }
    fn restyle(&mut self) {
        self.state.theme = Theme::new(self.look, &self.state.set, self.german);
    }

    /// Do what the state asked for.
    fn after(&mut self, effects: Vec<Effect>) {
        for e in effects {
            match e {
                Effect::Close => self.close(true),
                Effect::Paste { id, plain } => self.paste(id, plain),
                Effect::Copy(id) => match self.state.history.content(id) {
                    Ok(c) => {
                        self.state.history.touch(id, unix_ms());
                        self.write(c, false);
                    }
                    Err(_) => {
                        self.not_copied();
                        break;
                    }
                },
                Effect::Type(text) => self.type_text(text),
                Effect::Used => {
                    if self.mode == Mode::Real {
                        let (recent, dir) = (self.state.recent.clone(), self.dir.clone());
                        std::thread::spawn(move || recent.save(&dir));
                    }
                }
                Effect::CopyText(text) => self.write(Content::Text { text, html: None, rtf: None }, false),
                Effect::PasteHere => {
                    let text = if self.mode == Mode::Real { win::clipboard_text(self.win.hand) } else { Some("demo".into()) };
                    if let Some(t) = text {
                        self.state.insert(&t);
                    }
                }
                Effect::Open(url) if self.mode == Mode::Real => {
                    let _ = os::open_link(&url);
                }
                Effect::Show(file) if self.mode == Mode::Real => {
                    // Explorer takes its time to answer.
                    std::thread::spawn(move || {
                        let _com = win::Com::new();
                        os::reveal(&file)
                    });
                }
                Effect::Settings => self.apply(),
                Effect::Autostart(on) if self.mode == Mode::Real => {
                    if os::set_autostart(on).is_err() {
                        self.state.autostart = os::autostart();
                    }
                    self.tell_tray();
                }
                Effect::Open(_) | Effect::Show(_) | Effect::Autostart(_) => {}
            }
        }
    }
    /// Large pictures take a moment to convert, so that happens elsewhere.
    fn write(&self, c: Content, plain: bool) {
        if self.mode == Mode::Real {
            let to = self.inbox.clone();
            std::thread::spawn(move || {
                let _com = win::Com::new();
                if os::write_clipboard(&c, plain).is_err() {
                    to.push(Ev::NotCopied);
                }
            });
        }
    }
    fn not_copied(&mut self) {
        let s = self.state.theme.s;
        if self.open {
            self.close(true);
        } else {
            self.back();
            self.win.let_go();
        }
        self.notice(icon::WARNING, s.not_copied, s.not_copied_hint);
    }
    fn paste(&mut self, id: klippy_core::ItemId, plain: bool) {
        let Ok(c) = self.state.history.content(id) else { return self.not_copied() };
        self.state.history.touch(id, unix_ms());
        let Some(target) = self.leave() else { return };
        let to = self.inbox.clone();
        std::thread::spawn(move || {
            let _com = win::Com::new();
            match os::write_clipboard(&c, plain) {
                Ok(()) => target.paste(Box::new(move |p| to.push(Ev::Pasted(p)))),
                Err(_) => to.push(Ev::NotCopied),
            }
        });
    }
    /// Without the clipboard, so what is on it stays. Only when typing fails the text goes there after all.
    fn type_text(&mut self, text: String) {
        let Some(target) = self.leave() else { return };
        let to = self.inbox.clone();
        target.clone().type_text(
            &text.clone(),
            Box::new(move |p| {
                let _com = win::Com::new();
                let kept = p == Pasted::Yes || os::write_clipboard(&Content::Text { text, html: None, rtf: None }, false).is_ok();
                to.push(if kept { Ev::Pasted(p) } else { Ev::NotCopied });
            }),
        );
    }
    /// Close because something goes into the program, and say which.
    fn leave(&mut self) -> Option<Target> {
        let Some(target) = self.target.clone().filter(|_| self.mode == Mode::Real) else {
            self.close(true);
            return None;
        };
        // The picture goes at once. The keyboard stays with us until the other window has it: a key that is
        // still held down then repeats here and not there.
        self.open = false;
        self.trim_at = Some(Instant::now() + TRIM);
        let _ = self.stage.close(&self.state.theme);
        crate::access::withdraw();
        Some(target)
    }
    /// Settings were changed: write them down and let everybody know.
    fn apply(&mut self) {
        self.restyle();
        if self.mode != Mode::Real {
            return;
        }
        let saved = self.state.set.save(&self.dir);
        self.state.saved(saved.err().map(|e| e.to_string()));
        let win_v = self.state.set.win_v;
        match (&self.sys.keys, &self.sys.sink) {
            (Some(k), _) => {
                k.set_win_v(win_v);
                // The keys have a thread of their own; it answers in its own time.
                self.check_at = Some(self.state.at + Duration::from_millis(150));
            }
            (None, Some(sink)) => {
                self.sys.keys = Keys::start(sink.clone(), win_v).ok();
                self.state.shortcut = self.sys.keys.is_some();
            }
            _ => {}
        }
        if let Some(w) = &self.sys.watcher {
            w.set_rules(self.rules());
        }
        self.tell_tray();
    }
    pub fn rules(&self) -> WatchRules {
        let s = &self.state.set;
        WatchRules { paused: s.paused, excluded: s.excluded.clone(), max_bytes: s.max_mb as usize * 1024 * 1024 }
    }
    pub fn tray_state(&self) -> TrayState {
        TrayState { paused: self.state.set.paused, autostart: self.state.autostart, german: self.state.theme.german }
    }
    fn tell_tray(&self) {
        if let Some(t) = &self.sys.tray {
            t.update(self.tray_state());
        }
    }
    /// The shortcut could not be had.
    pub fn no_shortcut(&mut self) {
        self.state.shortcut = false;
        let s = self.state.theme.s;
        self.notice(icon::WARNING, s.no_shortcut, s.no_shortcut_hint);
        self.schedule();
    }

    // --- mouse

    fn to_main(&self, x: i32, y: i32) -> (f32, f32) {
        let ((dx, dy), k) = (self.main_in_hand(), self.state.scale);
        ((x as f32 - dx) / k, (y as f32 - dy) / k)
    }
    fn moved_to(&mut self, x: i32, y: i32) {
        self.resting = None;
        let at = Some(self.to_main(x, y));
        self.state.by_keys &= self.state.pointer == at;
        self.state.pointer = at;
        if self.drag.is_none() {
            self.state.hot = self.state.pointer.and_then(|at| self.state.hit(&self.scene, at));
        }
    }
    fn moved(&mut self, x: i32, y: i32) -> bool {
        // Windows reports a move when a window appears under a pointer that lies still.
        let g = self.place.on_screen(self.glass());
        if self.resting == Some((x + g.x, y + g.y)) {
            return false;
        }
        let was = self.state.hot.clone();
        self.moved_to(x, y);
        let (mx, my) = self.state.pointer.unwrap_or_default();
        match &self.drag {
            Some(Drag::Text(left)) => {
                let at = self.hit_text(mx - left);
                if let Some(e) = self.state.field_mut() {
                    e.place(at, true);
                }
                true
            }
            Some(Drag::Bar(zone, held)) => {
                let (zone, held) = (*zone, *held);
                let port = self.scene.port(zone).r;
                let at = self.state.at;
                if let Some(s) = self.state.scroll_mut(zone) {
                    s.to(s.at_thumb(my - port.y - 4.0 - held, port.h - 8.0), None, at);
                }
                true
            }
            Some(Drag::Press(_)) => false,
            None => was != self.state.hot,
        }
    }
    fn hit_text(&self, x: f32) -> usize {
        let field = if self.state.page == Page::Main { main::field(&self.state) } else { crate::view::form::field(&self.state) };
        field.hit(&self.state.fonts, x)
    }
    /// The scroll bar under the pointer: which one, and where its thumb is held.
    fn bar_at(&self, (x, y): (f32, f32)) -> Option<(Zone, f32)> {
        let zone = self.state.port_at(&self.scene, (x, y))?;
        let port = self.scene.port(zone).r;
        let x = if zone == Zone::Doc { x - self.state.side_x() } else { x };
        let (top, len) = self.state.scroll_of(zone).and_then(|s| s.thumb(s.now(self.state.at), port.h - 8.0))?;
        let y = y - port.y - 4.0;
        let on = x >= port.right() && x < port.right() + GRAB && (0.0..port.h).contains(&y);
        on.then(|| (zone, if (top..top + len).contains(&y) { y - top } else { len / 2.0 }))
    }
    fn down(&mut self, double: bool, m: Mods) {
        let at = self.state.pointer.unwrap_or_default();
        if let Some((zone, held)) = self.bar_at(at) {
            self.drag = Some(Drag::Bar(zone, held));
            let port = self.scene.port(zone).r;
            let (motion, now) = (self.state.theme.motion, self.state.at);
            if let Some(s) = self.state.scroll_mut(zone) {
                s.to(s.at_thumb(at.1 - port.y - 4.0 - held, port.h - 8.0), motion.scroll(), now);
            }
            return;
        }
        // A click beside the choice of tones only closes it.
        if self.state.tones.is_some() && self.state.hot.as_ref().is_none_or(|h| h.zone != Zone::Over) {
            self.state.tones = None;
            return;
        }
        let Some(hot) = self.state.hot.clone() else { return };
        if hot.role == Role::Field {
            self.state.focus = (hot.act == Act::ProgramField).then_some(hot.act);
            let left = if hot.act == Act::Field { main::QUERY.x } else { view::PAD + hot.r.x + 12.0 };
            let to = self.hit_text(at.0 - left);
            if let Some(e) = self.state.field_mut() {
                if double {
                    e.select_word(to);
                } else {
                    e.place(to, m.shift);
                }
            }
            self.drag = Some(Drag::Text(left));
            return;
        }
        let origin = self.zone_origin(hot.zone);
        let _ = self.stage.press(hot.zone, hot.r, hot.radius, (at.0 - origin.0, at.1 - origin.1), &self.state.theme);
        self.drag = Some(Drag::Press(hot));
    }
    /// Where a zone begins, in main coordinates.
    fn zone_origin(&self, z: Zone) -> (f32, f32) {
        let port = self.scene.port(z).r;
        let y = self.state.scroll_of(z).map_or(0.0, |s| port.y - s.now(self.state.at));
        match z {
            Zone::List | Zone::Form => (port.x, y),
            Zone::Doc => (self.state.side_x() + port.x, y),
            Zone::Side => (self.state.side_x(), 0.0),
            _ => (0.0, 0.0),
        }
    }
    fn up(&mut self) {
        let Some(Drag::Press(pressed)) = self.drag.take() else { return };
        // Only what was pressed and let go in the same place counts.
        let here = self.state.pointer.and_then(|at| self.state.hit(&self.scene, at));
        if here.is_some_and(|h| h.act == pressed.act) {
            let done = self.state.act(pressed.act, win::mods());
            self.after(done);
        }
    }
}

/// The glass has to know when there is more or less in it.
impl App {
    fn reshape(&mut self, was: Size) {
        let size = self.size();
        if self.open && self.place.glass(size) != self.place.glass(was) {
            self.win.grasp(self.place.on_screen(self.place.glass(size)));
            let _ = self.stage.reshape(&self.place, size, &self.state.theme);
        }
    }
    pub fn turn(&mut self, events: Vec<Ev>) {
        let was = self.size();
        self.handle(events);
        self.reshape(was);
    }
}
