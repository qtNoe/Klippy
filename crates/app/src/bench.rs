//! `--bench`: how fast it is, with a thousand entries. The window opens beside the screen and never
//! takes the focus, so it can run while somebody works.
use crate::app::{App, Mode, Start};
use crate::demo;
use crate::mem;
use crate::state::Mods;
use crate::win::{self, Ev, Inbox};
use klippy_core::{History, Settings};
use klippy_platform::{Event, Look};
use smooth_compose::Gfx;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

struct Bench {
    app: App,
    gfx: Rc<Gfx>,
    inbox: Arc<Inbox>,
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}
fn report(what: &str, mut times: Vec<f64>) {
    times.sort_by(f64::total_cmp);
    let at = |q: f64| times[((times.len() - 1) as f64 * q).round() as usize];
    println!("{what:<44} median {:6.2} ms   95 % {:6.2} ms   most {:6.2} ms   n {}", at(0.5), at(0.95), at(1.0), times.len());
}

impl Bench {
    /// Turn the loop until a time has passed.
    fn rest(&mut self, d: Duration) {
        let to = self.inbox.clone();
        let done = Arc::new(AtomicBool::new(false));
        let over = done.clone();
        std::thread::spawn(move || {
            std::thread::sleep(d);
            over.store(true, Ordering::Release);
            to.push(Ev::KeyUp(0));
        });
        while !done.load(Ordering::Acquire) && win::pump() {
            self.turn();
        }
    }
    fn turn(&mut self) {
        let events = self.inbox.take();
        if !events.is_empty() {
            self.app.turn(events);
        }
    }
    /// From an event to the moment the compositor has everything: our work, then until it has arrived there.
    fn time(&mut self, f: impl FnOnce(&mut App)) -> (f64, f64) {
        let start = Instant::now();
        f(&mut self.app);
        let ours = ms(start.elapsed());
        if let Ok(done) = self.gfx.compositor.RequestCommitAsync() {
            let to = self.inbox.clone();
            let arrived = Arc::new(AtomicBool::new(false));
            let flag = arrived.clone();
            let asked = done.when(move |_| {
                flag.store(true, Ordering::Release);
                to.push(Ev::KeyUp(0));
            });
            while asked.is_ok() && !arrived.load(Ordering::Acquire) && win::pump() {
                self.turn();
            }
        }
        (ours, ms(start.elapsed()))
    }
    /// Turn the loop until something is the case. Says how long that took.
    fn until(&mut self, done: impl Fn(&App) -> bool) -> f64 {
        let start = Instant::now();
        while !done(&self.app) && start.elapsed() < Duration::from_secs(40) && win::pump() {
            self.turn();
        }
        ms(start.elapsed())
    }
    fn memory(&self, when: &str) {
        let m = mem::used();
        println!("memory {when}: private {:.1} MB, working set {:.1} MB", m.0 as f64 / 1e6, m.1 as f64 / 1e6);
    }
    /// The other areas, from the first time ever.
    fn glyphs(&mut self) {
        let toggle = || vec![Ev::Os(Event::Toggle)];
        let next = |app: &mut App| app.turn(vec![Ev::Key(VK_TAB.0, Mods { ctrl: true, ..Default::default() })]);
        let shown = |app: &App| app.state.panel().is_some_and(|p| !p.grid.is_empty()) && !app.state.glyphs.progress().1;
        let count = |app: &App| app.state.panel().map_or(0, |p| p.grid.cells.len());
        for again in [false, true] {
            self.app.turn(toggle());
            self.rest(Duration::from_millis(400));
            let (ours, all) = self.time(next);
            let there = all + self.until(shown);
            println!("emoji, {}: work {ours:.2} ms, handed over {all:.2} ms, all on screen after {there:.1} ms", if again { "opened again after a trim" } else { "the first time on this computer" });
            if !again {
                self.series("  wheel while the others are being painted", 40, 16, |app, _| {
                    let g = app.middle();
                    app.turn(vec![Ev::Wheel { delta: -360, x: g.0, y: g.1 }])
                });
                let all = self.until(|app| app.state.glyphs.progress().0 >= count(app));
                println!("  all {} are painted after another {:.1} s", count(&self.app), all / 1000.0);
                self.app.turn(toggle());
                self.rest(Duration::from_millis(3500));
                self.memory("after closing, trimmed");
            }
        }
        let typed: Vec<char> = "herz katze sonne pizza rakete".chars().collect();
        self.series("emoji typing", typed.len(), 25, |app, i| app.turn(vec![Ev::Text(typed[i].to_string())]));
        self.sweep("emoji typing", |app, i| app.turn(if i % 2 == 0 { vec![Ev::Text("q".into())] } else { vec![Ev::Key(VK_BACK.0, Default::default())] }));
        self.series("emoji deleting", typed.len(), 25, |app, _| app.turn(vec![Ev::Key(VK_BACK.0, Default::default())]));
        self.series("emoji arrow down", 40, 20, |app, _| app.turn(vec![Ev::Key(VK_DOWN.0, Default::default())]));
        self.series("emoji page down", 20, 20, |app, _| app.turn(vec![Ev::Key(VK_NEXT.0, Default::default())]));
        self.sweep("emoji page down and up", |app, i| app.turn(vec![Ev::Key(if i % 2 == 0 { VK_NEXT.0 } else { VK_PRIOR.0 }, Default::default())]));
        self.series("emoji wheel", 40, 16, |app, i| {
            let g = app.middle();
            app.turn(vec![Ev::Wheel { delta: if i < 25 { -240 } else { 240 }, x: g.0, y: g.1 }])
        });
        self.series("emoji next section", 18, 60, |app, _| app.turn(vec![Ev::Key(VK_TAB.0, Default::default())]));
        self.memory("with the emoji open");
        self.series("switching between the areas", 16, 120, |app, _| next(app));
        self.app.turn(toggle());
        self.rest(Duration::from_millis(3500));
        self.memory("after closing, trimmed");
    }
    /// The desktop takes pictures only at its own pace, so the time until one is handed over depends on when in
    /// the frame it all begins. Here that is at every moment of it; what it takes when no waiting is involved
    /// shows in the best ones.
    fn sweep(&mut self, what: &str, mut f: impl FnMut(&mut App, usize)) {
        let mut all: Vec<f64> = (0..40)
            .map(|i| {
                self.rest(Duration::from_micros(20_000 + i * 700));
                self.time(|app| f(app, i as usize)).1
            })
            .collect();
        all.sort_by(f64::total_cmp);
        println!("{:<44} best   {:6.2} ms   median {:6.2} ms   most {:6.2} ms", format!("{what}, at any moment: handed over"), all[1], all[all.len() / 2], all[all.len() - 1]);
    }
    fn series(&mut self, what: &str, n: usize, pause: u64, mut f: impl FnMut(&mut App, usize)) {
        let (mut ours, mut all) = (vec![], vec![]);
        for i in 0..n {
            let (a, b) = self.time(|app| f(app, i));
            ours.push(a);
            all.push(b);
            self.rest(Duration::from_millis(pause));
        }
        report(&format!("{what}: work"), ours);
        report(&format!("{what}: handed over"), all);
    }
}

fn cpu() -> (f64, u64) {
    let (mut a, mut b, mut kernel, mut user) = Default::default();
    let mut cycles = 0;
    // SAFETY: writes to locals.
    unsafe {
        let _ = GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut kernel, &mut user);
        let _ = windows::Win32::System::WindowsProgramming::QueryProcessCycleTime(GetCurrentProcess(), &mut cycles);
    }
    let t = |f: windows::Win32::Foundation::FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) as f64 / 10_000.0;
    (t(kernel) + t(user), cycles)
}

/// `since_start` is how long it took until `main` was reached.
pub fn run(since_start: Duration, inbox: Arc<Inbox>, look: Look) {
    let home = std::env::temp_dir().join(format!("klippy-bench-{}", std::process::id()));
    std::fs::create_dir_all(&home).expect("a temporary folder");
    let set = Settings::default();
    {
        let mut h = History::open(&home, set.limits).expect("a history in a temporary folder");
        demo::fill_up(&mut h, 1000 - 20);
        demo::fill(&mut h, true);
        let text = "Eine Zeile, wie sie in einem langen Protokoll steht, mit Zahlen: 4711, 0815.\r\n".repeat(26_000);
        h.add(klippy_core::Capture { at: crate::state::unix_ms() - 7 * 86_400_000, source: None, content: klippy_core::Content::Text { text: format!("Protokoll\r\n{text}"), html: None, rtf: None } });
    }

    let start = Instant::now();
    let gfx = Gfx::new().expect("graphics");
    let graphics = ms(start.elapsed());
    let history = History::open(&home, set.limits).expect("the same history again");
    let opened = ms(start.elapsed()) - graphics;
    let entries = history.items().len();
    let app = App::new(&gfx, inbox.clone(), Mode::Bench, Start { dir: home.clone(), history, set, look, german: true }).expect("a window");
    let ready = ms(start.elapsed());
    println!("start: main after {:.1} ms, graphics {graphics:.1} ms, history {opened:.1} ms, window and first picture {:.1} ms; ready after {:.1} ms", ms(since_start), ready - graphics - opened, ready + ms(since_start));
    println!("entries: {entries}");

    let mut b = Bench { app, gfx, inbox };
    b.rest(Duration::from_millis(1600));
    b.memory("before the first opening, trimmed");

    let (mut ours, mut all, mut frames) = (vec![], vec![], vec![]);
    for _ in 0..12 {
        let (a, c) = b.time(|app| app.turn(vec![Ev::Os(Event::Toggle)]));
        let start = Instant::now();
        // SAFETY: waits for the next frame of the desktop.
        let _ = unsafe { DwmFlush() };
        ours.push(a);
        all.push(c);
        frames.push(c + ms(start.elapsed()));
        b.rest(Duration::from_millis(180));
        b.app.turn(vec![Ev::Os(Event::Toggle)]);
        b.rest(Duration::from_millis(220));
    }
    println!("opening, the very first: work {:.2} ms, handed over {:.2} ms", ours[0], all[0]);
    report("opening: work", ours);
    report("opening: handed over", all);
    report("opening: until the frame after that is out", frames);

    b.app.turn(vec![Ev::Os(Event::Toggle)]);
    b.rest(Duration::from_millis(300));
    let typed: Vec<char> = "hafen rechnung montag projekt".chars().collect();
    b.series("typing", typed.len(), 25, |app, i| app.turn(vec![Ev::Text(typed[i].to_string())]));
    b.sweep("typing", |app, i| app.turn(if i % 2 == 0 { vec![Ev::Text("q".into())] } else { vec![Ev::Key(VK_BACK.0, Default::default())] }));
    b.series("deleting", typed.len(), 25, |app, _| app.turn(vec![Ev::Key(VK_BACK.0, Default::default())]));
    b.series("arrow down", 40, 20, |app, _| app.turn(vec![Ev::Key(VK_DOWN.0, Default::default())]));
    b.series("page down", 20, 20, |app, _| app.turn(vec![Ev::Key(VK_NEXT.0, Default::default())]));
    b.sweep("page down and up", |app, i| app.turn(vec![Ev::Key(if i % 2 == 0 { VK_NEXT.0 } else { VK_PRIOR.0 }, Default::default())]));
    let g = b.app.middle();
    b.series("wheel", 40, 16, move |app, i| app.turn(vec![Ev::Wheel { delta: if i < 25 { -120 } else { 120 }, x: g.0, y: g.1 }]));
    b.app.turn(vec![Ev::Key(VK_HOME.0, Default::default())]);
    b.rest(Duration::from_millis(100));
    b.series("preview opens and closes", 12, 60, |app, i| app.turn(vec![Ev::Key(if i % 2 == 0 { VK_RIGHT.0 } else { VK_LEFT.0 }, Default::default())]));
    b.app.turn(vec![Ev::Key(VK_RIGHT.0, Default::default())]);
    b.series("arrow down with preview", 18, 90, |app, _| app.turn(vec![Ev::Key(VK_DOWN.0, Default::default())]));
    b.app.turn(vec![Ev::Key(VK_LEFT.0, Default::default()), Ev::Text("protokoll".into())]);
    let long = b.app.state.chosen_item().map_or(0, |i| i.count);
    b.app.turn(vec![Ev::Key(VK_RIGHT.0, Default::default())]);
    let start = Instant::now();
    while b.app.state.side.as_ref().is_some_and(|s| !s.whole) && win::pump() {
        b.turn();
    }
    println!("a text of {long} characters is there after {:.1} ms, 60 of them waiting for the selection to rest", ms(start.elapsed()));
    b.series("page down in it", 20, 30, |app, _| {
        if let Some(s) = &mut app.state.side {
            let (at, to) = (Instant::now(), s.scroll.target() + 4000.0);
            s.scroll.to(to, None, at);
        }
        app.sync();
    });
    b.memory("while open with preview");
    b.app.turn(vec![Ev::Os(Event::Toggle)]);
    b.rest(Duration::from_millis(3500));
    b.memory("after closing, trimmed");
    b.glyphs();

    let (before, cycles) = cpu();
    b.rest(Duration::from_secs(5));
    let (now, more) = cpu();
    println!("idle for 5 s: {:.2} ms of processor time, {:.2} million cycles, timer set: {}", now - before, (more - cycles) as f64 / 1e6, b.app.waits());
    drop(b);
    demo::clean_up(&home);
}
