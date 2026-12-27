//! Puts scenes on the screen. Every part has a layer of its own that is painted again only when what it
//! consists of has changed; where parts go and how they get there is up to the compositor.
use crate::panel::Board;
use crate::place::{Place, Size};
use crate::state::{Page, State};
use crate::view::{self, notice, Key, Part, Port as PortArea, Scene, Slide, Theme, Zone, BAR_W};
use smooth_compose::glass::{drive, fade, follow, go};
use smooth_compose::parts::{bloom, Caret, Port};
use smooth_compose::{Gfx, Glass, GlassStyle, Layer, Shape};
use smooth_motion::{Animated, Motion, Spring};
use smooth_shapes::color::Color;
use smooth_shapes::{rect, Rect};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::core::*;
use windows_numerics::Vector2;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;

struct Slot {
    layer: Layer,
    part: Part,
    x: Animated,
    y: Animated,
}

/// The parts of one zone.
struct Group {
    levels: Vec<ContainerVisual>,
    slots: HashMap<Key, Slot>,
    /// Layers without a part, to be used again.
    spare: Vec<Layer>,
    /// Still fading.
    going: Vec<(Instant, Layer)>,
}

/// How a group is brought up to date.
#[derive(Clone, Copy)]
struct Way {
    k: f32,
    motion: Motion,
    /// Everything that changes its place gets there on a spring.
    animate: bool,
    /// How the lower edge of the glass moves, if it does.
    edge: Option<Spring>,
    /// Nobody is looking: no movement and no fading.
    hidden: bool,
    now: Instant,
}

const LEVELS: usize = 4;
const SPARE: usize = 10;

impl Group {
    fn new(gfx: &Gfx, on: &ContainerVisual) -> Result<Group> {
        let mut levels = vec![];
        for _ in 0..LEVELS {
            let v = gfx.compositor.CreateContainerVisual()?;
            on.Children()?.InsertAtTop(&v)?;
            levels.push(v);
        }
        Ok(Group { levels, slots: HashMap::new(), spare: vec![], going: vec![] })
    }
    fn paint(layer: &Layer, part: &Part, k: f32) -> Result<()> {
        layer.paint(part.size.0, part.size.1, k, |p| part.ops.iter().for_each(|o| o.draw(p)))
    }
    fn sync(&mut self, gfx: &Rc<Gfx>, parts: Vec<Part>, w: Way) -> Result<()> {
        let mut old = std::mem::take(&mut self.slots);
        // First everything that stays, so that layers of what goes can be used for what comes.
        let mut fresh = vec![];
        for part in parts {
            let Some(mut s) = old.remove(&part.key) else {
                fresh.push(part);
                continue;
            };
            if s.part.ops != part.ops || s.part.size != part.size || s.layer.stale() {
                Self::paint(&s.layer, &part, w.k)?;
            }
            if s.part.at != part.at {
                let spring = match part.slide {
                    _ if w.hidden => None,
                    Slide::Follow => w.motion.follow(),
                    Slide::Rest => w.motion.shift().filter(|_| w.animate),
                };
                drive(&s.layer.visual, h!("Offset.X"), &mut s.x, part.at.0, spring, w.now, w.k)?;
                let spring = if part.low && !w.hidden { w.edge.or(spring) } else { spring };
                drive(&s.layer.visual, h!("Offset.Y"), &mut s.y, part.at.1, spring, w.now, w.k)?;
            }
            s.part = part;
            self.slots.insert(s.part.key, s);
        }
        for (_, s) in old {
            let time = if s.part.fade || w.animate { w.motion.fade_out() } else { Duration::ZERO };
            if w.hidden || time.is_zero() {
                self.shelve(s.layer)?;
            } else {
                fade(&s.layer.visual, None, 0.0, time, Duration::ZERO)?;
                self.going.push((w.now + time, s.layer));
            }
        }
        for part in fresh {
            let size = part.size;
            let same = self.spare.iter().position(|l| l.size() == ((size.0 * w.k).ceil() as i32, (size.1 * w.k).ceil() as i32));
            let layer = match same.or(self.spare.len().checked_sub(1)) {
                Some(i) => self.spare.swap_remove(i),
                None => gfx.layer()?,
            };
            Self::paint(&layer, &part, w.k)?;
            let (x, y) = (Animated::new(part.at.0), Animated::new(part.at.1));
            follow(&layer.visual, h!("Offset.X"), &x, w.now, w.k)?;
            follow(&layer.visual, h!("Offset.Y"), &y, w.now, w.k)?;
            let soft = !w.hidden && (part.fade || w.animate);
            let time = if part.level == 2 { w.motion.arrive() } else { w.motion.fade_in() };
            fade(&layer.visual, soft.then_some(0.0), 1.0, if soft { time } else { Duration::ZERO }, Duration::ZERO)?;
            self.levels[part.level as usize % LEVELS].Children()?.InsertAtTop(&layer.visual)?;
            self.slots.insert(part.key, Slot { layer, part, x, y });
        }
        Ok(())
    }
    fn shelve(&mut self, l: Layer) -> Result<()> {
        if let Ok(p) = l.visual.Parent() {
            p.Children()?.Remove(&l.visual)?;
        }
        if self.spare.len() < SPARE {
            self.spare.push(l);
        }
        Ok(())
    }
    /// Take away what has faded. Says when to look again.
    fn tick(&mut self, now: Instant) -> Result<Option<Instant>> {
        let (gone, going): (Vec<_>, Vec<_>) = std::mem::take(&mut self.going).into_iter().partition(|(t, _)| now >= *t);
        self.going = going;
        for (_, l) in gone {
            self.shelve(l)?;
        }
        Ok(self.going.iter().map(|(t, _)| *t).min())
    }
    /// Everything goes, and the memory with it.
    fn clear(&mut self) -> Result<()> {
        for v in &self.levels {
            v.Children()?.RemoveAll()?;
        }
        self.slots.clear();
        self.spare.clear();
        self.going.clear();
        Ok(())
    }
}

/// A group that is scrolled.
struct Scrolled {
    /// Everything of it, the bar as well.
    root: ContainerVisual,
    port: Port,
    group: Group,
    bar: Layer,
    shape: (PortArea, f32),
    moves: Option<u32>,
}

impl Scrolled {
    fn new(gfx: &Rc<Gfx>, on: &ContainerVisual) -> Result<Scrolled> {
        let root = gfx.compositor.CreateContainerVisual()?;
        on.Children()?.InsertAtTop(&root)?;
        let port = Port::new(gfx)?;
        root.Children()?.InsertAtTop(&port.visual)?;
        let bar = gfx.layer()?;
        root.Children()?.InsertAtTop(&bar.visual)?;
        Ok(Scrolled { group: Group::new(gfx, &port.scroller)?, root, port, bar, shape: Default::default(), moves: None })
    }
    fn sync(&mut self, gfx: &Rc<Gfx>, parts: Vec<Part>, area: PortArea, scroll: Option<&crate::scroll::Scroll>, bar: Color, w: Way) -> Result<()> {
        self.group.sync(gfx, parts, w)?;
        let Some(s) = scroll else { return Ok(()) };
        if self.shape != (area, w.k) || self.bar.stale() {
            self.shape = (area, w.k);
            let px = |v: f32| (v * w.k).round();
            let r = rect(px(area.r.x), px(area.r.y), px(area.r.w), px(area.r.h));
            self.port.shape(r, area.total * w.k, area.soft * w.k)?;
            let thumb = s.thumb(0.0, area.r.h - 8.0);
            self.bar.visual.SetIsVisible(thumb.is_some())?;
            if let Some((_, len)) = thumb {
                self.bar.paint(BAR_W, len, w.k, |p| p.fill(p.area(), BAR_W / 2.0, bar))?;
                let way = area.r.h - 8.0 - len;
                self.port.tie(&self.bar.visual.cast()?, px(area.r.right() + view::BAR_GAP), px(area.r.y + 4.0), way * w.k, (s.max() * w.k).max(1.0))?;
            }
        }
        let (motion, moves) = s.motion();
        if self.moves != Some(moves) {
            self.moves = Some(moves);
            follow(&self.port.scroller, h!("Offset.Y"), &motion, w.now, -w.k)?;
        }
        Ok(())
    }
    /// Show only so much from the top, less what is cut off at the bottom of that.
    fn cut(&self, h: f32, from: f32, to: f32, w: Way) -> Result<()> {
        let Some(spring) = w.edge.filter(|_| !w.hidden && from != to) else { return self.root.SetClip(None) };
        let clip = self.root.Compositor()?.CreateInsetClip()?;
        self.root.SetSize(Vector2 { X: view::W * w.k, Y: h })?;
        self.root.SetClip(&clip)?;
        go(&clip, h!("BottomInset"), Some(from), to, Some(spring), Duration::ZERO)
    }
    fn clear(&mut self) -> Result<()> {
        (self.shape, self.moves) = (Default::default(), None);
        self.group.clear()
    }
}

pub struct Stage {
    pub gfx: Rc<Gfx>,
    _target: DesktopWindowTarget,
    glass: Glass,
    /// The colours the glass was made for.
    styled: Option<(smooth_compose::Backdrop, smooth_shapes::color::Palette, f32)>,
    k: f32,
    /// Everything but the notice; as large as the glass without the preview.
    body: ContainerVisual,
    pages: [ContainerVisual; 2],
    page: Page,
    main: Group,
    /// One shows the area that is open, the other the one that was open before, for as long as it fades.
    lists: [Scrolled; 2],
    front: usize,
    board: Board,
    list_gone: Option<Instant>,
    over: Group,
    /// Height of the glass, as the state has it.
    h: f32,
    settings: Group,
    form: Scrolled,
    side_box: ContainerVisual,
    side: Group,
    doc: Scrolled,
    side_open: bool,
    /// When the preview has faded and can be thrown away.
    side_gone: Option<Instant>,
    note_box: ContainerVisual,
    note: Group,
    caret: Caret,
    caret_at: Option<(Zone, Rect)>,
    caret_color: Option<Color>,
    lights: Vec<(Instant, ContainerVisual)>,
}

impl Stage {
    pub fn new(gfx: &Rc<Gfx>, window: HWND) -> Result<Stage> {
        let c = &gfx.compositor;
        let target = unsafe { c.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(window, true)? };
        let glass = Glass::new(gfx, (1.0, 1.0))?;
        target.SetRoot(&glass.root)?;
        let new = |on: &ContainerVisual| -> Result<ContainerVisual> {
            let v = c.CreateContainerVisual()?;
            on.Children()?.InsertAtTop(&v)?;
            Ok(v)
        };
        let body = new(&glass.content)?;
        let (side_box, main, settings, note_box) = (new(&body)?, new(&body)?, new(&body)?, new(&glass.content)?);
        settings.SetOpacity(0.0)?;
        side_box.SetOpacity(0.0)?;
        let caret = Caret::new(gfx, Color::WHITE)?;
        Ok(Stage {
            gfx: gfx.clone(),
            _target: target,
            styled: None,
            k: 1.0,
            main: Group::new(gfx, &main)?,
            lists: [Scrolled::new(gfx, &main)?, Scrolled::new(gfx, &main)?],
            front: 0,
            board: Board::Clips,
            list_gone: None,
            over: Group::new(gfx, &main)?,
            h: 0.0,
            settings: Group::new(gfx, &settings)?,
            form: Scrolled::new(gfx, &settings)?,
            side: Group::new(gfx, &side_box)?,
            doc: Scrolled::new(gfx, &side_box)?,
            note: Group::new(gfx, &note_box)?,
            glass,
            body,
            pages: [main, settings],
            page: Page::Main,
            side_box,
            side_open: false,
            side_gone: None,
            note_box,
            caret,
            caret_at: None,
            caret_color: None,
            lights: vec![],
        })
    }

    fn style(&mut self, t: &Theme, k: f32) -> Result<()> {
        let want = (t.backdrop, t.p, k);
        if self.styled != Some(want) {
            self.glass.style(&GlassStyle::new(&self.gfx, t.backdrop, k, view::shadow(t))?, &t.p)?;
            self.styled = Some(want);
        }
        if self.caret_color != Some(t.p.accent) {
            self.caret.visual.SetBrush(&self.gfx.compositor.CreateColorBrushWithColor(smooth_compose::glass::ui_color(t.p.accent))?)?;
            self.caret_color = Some(t.p.accent);
        }
        Ok(())
    }

    /// Bring the picture up to date with the state. Costs next to nothing if nothing changed.
    pub fn sync(&mut self, s: &State, scene: &mut Scene, hidden: bool) -> Result<()> {
        if self.k != s.scale {
            self.k = s.scale;
            for g in [&mut self.main, &mut self.over, &mut self.settings, &mut self.side, &mut self.note] {
                g.clear()?;
            }
            for l in self.lists.iter_mut().chain([&mut self.form, &mut self.doc]) {
                l.clear()?;
            }
            self.caret_at = None;
        }
        self.style(&s.theme, s.scale)?;
        let t = &s.theme;
        let edge = if s.h > self.h { t.motion.grow() } else { t.motion.retreat() }.filter(|_| s.h != self.h);
        let grown = (s.h - self.h) * s.scale;
        self.h = s.h;
        let w = Way { k: s.scale, motion: t.motion, animate: s.animate, edge, hidden, now: s.at };
        let bar = view::bar_color(t);
        // The scene keeps its places for the pointer; the drawing operations go to the layers.
        let mut take = |z| scene.parts_mut(z).iter_mut().map(|p| Part { ops: std::mem::take(&mut p.ops), spots: vec![], ..*p }).collect::<Vec<_>>();
        let (main, list, page, form, side, doc, over) = (take(Zone::Main), take(Zone::List), take(Zone::Page), take(Zone::Form), take(Zone::Side), take(Zone::Doc), take(Zone::Over));
        self.main.sync(&self.gfx, main, w)?;
        if s.board != self.board {
            self.turn_over(s.board, grown, w)?;
        }
        self.lists[self.front].sync(&self.gfx, list, scene.list_port, Some(&s.scroll), bar, w)?;
        self.over.sync(&self.gfx, over, w)?;

        if s.page == Page::Settings {
            self.settings.sync(&self.gfx, page, w)?;
            self.form.sync(&self.gfx, form, scene.form_port, Some(&s.form_scroll), bar, w)?;
        }
        if s.page != self.page {
            self.page = s.page;
            let (on, off, from) = if s.page == Page::Settings { (1, 0, 20.0) } else { (0, 1, -20.0) };
            let quick = |d: Duration| if hidden { Duration::ZERO } else { d };
            fade(&self.pages[off], None, 0.0, quick(t.motion.fade_out()), Duration::ZERO)?;
            fade(&self.pages[on], None, 1.0, quick(t.motion.arrive()), Duration::ZERO)?;
            if let (false, Some(spring)) = (hidden, t.motion.grow()) {
                smooth_compose::glass::go(&self.pages[on], h!("Offset.X"), Some(from * s.scale), 0.0, Some(spring), Duration::ZERO)?;
            }
        }

        if s.side.is_some() {
            self.side.sync(&self.gfx, side, w)?;
            self.doc.sync(&self.gfx, doc, scene.doc_port, s.scroll_of(Zone::Doc), bar, w)?;
            if !self.side_open || hidden {
                self.side_gone = None;
                let x = (s.side_x() * s.scale).round();
                // No further than the gap between the two, or it would show through the search field.
                let from = if s.left { view::PAD } else { -view::PAD } * s.scale;
                let spring = t.motion.grow().filter(|_| !hidden);
                smooth_compose::glass::go(&self.side_box, h!("Offset.X"), spring.map(|_| x + from), x, spring, Duration::ZERO)?;
                fade(&self.side_box, None, 1.0, if hidden { Duration::ZERO } else { t.motion.arrive() }, Duration::ZERO)?;
            }
            self.side_open = true;
        } else if std::mem::take(&mut self.side_open) {
            let time = if hidden { Duration::ZERO } else { t.motion.fade_out() };
            fade(&self.side_box, None, 0.0, time, Duration::ZERO)?;
            self.side_gone = Some(s.at + time);
        }

        if self.caret_at != scene.caret {
            let k = s.scale;
            match scene.caret {
                Some((zone, r)) => {
                    let on: ContainerVisual = if zone == Zone::Form { self.form.port.scroller.clone() } else { self.pages[0].clone() };
                    if self.caret_at.map(|c| c.0) != Some(zone) {
                        if let Ok(p) = self.caret.visual.Parent() {
                            p.Children()?.Remove(&self.caret.visual)?;
                        }
                        on.Children()?.InsertAtTop(&self.caret.visual)?;
                    }
                    self.caret.visual.SetIsVisible(true)?;
                    self.caret.place(rect(r.x * k, r.y * k, (1.25 * k).round(), r.h * k))?;
                }
                None => self.caret.visual.SetIsVisible(false)?,
            }
            self.caret_at = scene.caret;
        }
        Ok(())
    }

    /// Another area comes from the side it is on in the row of areas, and the one before goes.
    /// `grown` is how much higher the glass gets.
    fn turn_over(&mut self, to: Board, grown: f32, w: Way) -> Result<()> {
        let from = if to as u8 > self.board as u8 { 18.0 } else { -18.0 } * self.k;
        let quick = |d: Duration| if w.hidden { Duration::ZERO } else { d };
        self.board = to;
        let old = &self.lists[self.front];
        fade(&old.root, None, 0.0, quick(w.motion.fade_out()), Duration::ZERO)?;
        self.list_gone = Some(w.now + quick(w.motion.fade_out()));
        // The line at the bottom is on its way, and nothing may show behind it.
        let foot = (self.h - view::main::FOOT) * self.k;
        if grown < 0.0 {
            old.cut(foot - grown, 0.0, -grown, w)?;
        }
        self.front = 1 - self.front;
        let new = &self.lists[self.front];
        new.cut(foot, grown.max(0.0), 0.0, w)?;
        fade(&new.root, None, 1.0, quick(w.motion.arrive()), Duration::ZERO)?;
        let spring = w.motion.grow().filter(|_| !w.hidden);
        go(&new.root, h!("Offset.X"), spring.map(|_| from), 0.0, spring, Duration::ZERO)
    }

    fn shape(&self, p: &Place, size: Size) -> Shape {
        Shape { rect: p.glass(size), radius: view::RADIUS * self.k }
    }
    pub fn open(&mut self, p: &Place, t: &Theme) -> Result<()> {
        self.note_box.SetIsVisible(false)?;
        self.body.SetIsVisible(true)?;
        self.glass.resize_overlay(p.win.w as f32, p.win.h as f32)?;
        let (ax, ay) = p.anchor();
        self.glass.set_anchor(ax, ay)?;
        self.glass.move_to(self.shape(p, Size::Narrow), None)?;
        self.glass.pin(&self.body, p.narrow.w, p.narrow.h)?;
        self.glass.pop_in(p.from, t.motion.open(), t.motion.fade_in())
    }
    /// The glass takes the preview in or lets it go, or makes room for more rows.
    pub fn reshape(&self, p: &Place, size: Size, t: &Theme) -> Result<()> {
        let inner = if size == Size::Tall { p.tall } else { p.narrow };
        self.glass.pin(&self.body, inner.w, inner.h)?;
        self.glass.move_to(self.shape(p, size), if size == Size::Narrow { t.motion.retreat() } else { t.motion.grow() })
    }
    pub fn close(&self, t: &Theme) -> Result<()> {
        self.glass.pop_out(t.motion.fade_out())
    }
    pub fn visible(&self) -> bool {
        self.glass.visible() || self.glass.leaving()
    }
    /// A small piece of glass with a few words, in the middle of a window of this size.
    pub fn notice(&mut self, part: Part, t: &Theme, k: f32, (w, h): (f32, f32)) -> Result<()> {
        self.style(t, k)?;
        let (nw, nh) = ((notice::NOTICE_W * k).round(), (notice::NOTICE_H * k).round());
        let r = rect(((w - nw) / 2.0).round(), ((h - nh) / 2.0).round(), nw, nh);
        self.note.sync(&self.gfx, vec![part], Way { k, motion: t.motion, animate: false, edge: None, hidden: true, now: Instant::now() })?;
        self.body.SetIsVisible(false)?;
        self.note_box.SetIsVisible(true)?;
        self.glass.hide()?;
        self.glass.resize_overlay(w, h)?;
        self.glass.set_anchor(0.0, 0.0)?;
        self.glass.move_to(Shape { rect: r, radius: notice::NOTICE_R * k }, None)?;
        self.glass.pin(&self.note_box, nw, nh)?;
        self.glass.pop_in((r.cx(), r.bottom()), t.motion.open(), t.motion.fade_in())
    }
    /// Light where something was pressed. `r` and `at` are in the zone.
    pub fn press(&mut self, zone: Zone, r: Rect, radius: f32, at: (f32, f32), t: &Theme) -> Result<()> {
        let time = t.motion.bloom();
        if time.is_zero() {
            return Ok(());
        }
        let k = self.k;
        let on = match zone {
            Zone::Main => &self.main,
            Zone::List => &self.lists[self.front].group,
            Zone::Over => &self.over,
            Zone::Page => &self.settings,
            Zone::Form => &self.form.group,
            Zone::Side => &self.side,
            _ => &self.doc.group,
        };
        let c = if t.p.dark { Color::WHITE.alpha(0.20) } else { t.p.accent.alpha(0.16) };
        let v = bloom(&self.gfx, r.scale(k), radius * k, (at.0 * k, at.1 * k), c, time)?;
        on.levels[LEVELS - 1].Children()?.InsertAtTop(&v)?;
        self.lights.push((Instant::now() + time, v));
        Ok(())
    }

    /// Finish what takes time. Says when to call again, and whether the glass has just disappeared.
    pub fn tick(&mut self, now: Instant) -> Result<(Option<Instant>, bool)> {
        let leaving = self.glass.leaving();
        let mut next = vec![self.glass.tick(now)?];
        let gone = leaving && !self.glass.leaving();
        for g in [&mut self.main, &mut self.over, &mut self.settings, &mut self.form.group, &mut self.side, &mut self.doc.group] {
            next.push(g.tick(now)?);
        }
        for l in &mut self.lists {
            next.push(l.group.tick(now)?);
        }
        if self.list_gone.is_some_and(|t| now >= t) {
            self.list_gone = None;
            self.lists[1 - self.front].clear()?;
        }
        next.push(self.list_gone);
        if self.side_gone.is_some_and(|t| now >= t) {
            self.side_gone = None;
            self.side.clear()?;
            self.doc.clear()?;
        }
        next.push(self.side_gone);
        let (over, lights) = std::mem::take(&mut self.lights).into_iter().partition(|(t, _)| now >= *t);
        self.lights = lights;
        let over: Vec<(Instant, ContainerVisual)> = over;
        for (_, v) in over {
            if let Ok(p) = v.Parent() {
                p.Children()?.Remove(&v)?;
            }
        }
        next.push(self.lights.iter().map(|(t, _)| *t).min());
        Ok((next.into_iter().flatten().min(), gone))
    }
    /// Let go of everything that is not needed to open again.
    pub fn trim(&mut self) -> Result<()> {
        for g in [&mut self.side, &mut self.settings, &mut self.note, &mut self.over] {
            g.clear()?;
        }
        for l in [&mut self.doc, &mut self.form, &mut self.lists[1 - self.front]] {
            l.clear()?;
        }
        for g in [&mut self.main, &mut self.lists[self.front].group] {
            g.spare.clear();
        }
        self.list_gone = None;
        self.side_gone = None;
        Ok(())
    }
}

#[cfg(test)]
mod probe {
    use super::*;
    use crate::view::{Op, Pen};
    use smooth_compose::painter::Shared;

    #[link(name = "user32")]
    extern "system" {
        fn PrintWindow(h: HWND, dc: windows::Win32::Graphics::Gdi::HDC, flags: u32) -> i32;
    }

    #[test]
    fn sizes() {
        let _com = crate::win::Com::new();
        let _q = crate::dispatcher().unwrap();
        let gfx = Gfx::new().unwrap();
        for h in [8000.0, 16384.0, 16385.0, 20000.0, 32768.0, 51900.0] {
            let l = gfx.layer().unwrap();
            println!("{h}: {:?}", l.paint(340.0, h, 1.0, |p| p.fill(p.area(), 0.0, Color::WHITE)));
        }
        let s = Shared::new().unwrap();
        for (n, t) in [("cr", "\r".repeat(3000)), ("ls", "\u{2028}".repeat(1000)), ("vt", "\u{b}".repeat(1000)), ("ff", "\u{c}".repeat(1000)), ("nel", "\u{85}".repeat(1000)), ("xxx", "x".repeat(3000)), ("wwww", "W".repeat(1000)), ("base64", "aGVsbG8gd29ybGQ".repeat(200)), ("ü", "ü".repeat(1000)), ("url", format!("https://a.de/{}", "a1b2c3d4e5f6".repeat(20))), ("fdfa", "\u{fdfa}".repeat(100)), ("12433", "\u{12433}".repeat(100)), ("a12433", format!("a{}", "\u{12433}".repeat(100))), ("cjk", "漢".repeat(1000)), ("emoji", "😀".repeat(700)), ("bism", "\u{fdfd}".repeat(1000)), ("bism ", "\u{fdfd} ".repeat(750)), ("w", "W ".repeat(1500)), ("tib", "ༀ".repeat(1000)), ("cunei", "𒐫".repeat(750)), ("zalgo", "a\u{301}\u{302}\u{303}\u{304}\u{305}".repeat(270)), ("crlf", "a\u{2029}".repeat(700))] {
            let p = s.paragraph(&t, 13.0, 400, smooth_compose::Face::Text, 342.0).unwrap();
            println!("{n}: {} width {}", p.height, s.measure(&t, 13.0, 400, smooth_compose::Face::Text).0);
        }
    }

    #[test]
    fn print() {
        let _com = crate::win::Com::new();
        let _q = crate::dispatcher().unwrap();
        let gfx = Gfx::new().unwrap();
        let win = crate::win::Windows::new(&std::sync::Arc::default()).unwrap();
        let root = gfx.compositor.CreateContainerVisual().unwrap();
        let target = unsafe { gfx.compositor.cast::<ICompositorDesktopInterop>().unwrap().CreateDesktopWindowTarget(win.picture, true).unwrap() };
        target.SetRoot(&root).unwrap();
        let l = gfx.layer().unwrap();
        l.paint(100.0, 100.0, 1.0, |p| p.fill(p.area(), 0.0, Color { r: 1.0, g: 0.5, b: 0.25, a: 1.0 })).unwrap();
        root.Children().unwrap().InsertAtTop(&l.visual).unwrap();
        win.show(klippy_platform::Area { x: -30000, y: 200, w: 200, h: 200 }, None);
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_millis(400) {
            win.wake_at(Some(Instant::now() + Duration::from_millis(20)));
            crate::win::pump();
            win.timer_done();
        }
        use windows::Win32::Graphics::Gdi::*;
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            let mut bits = std::ptr::null_mut();
            let info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: 40, biWidth: 200, biHeight: -200, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
            let b = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            SelectObject(dc, b.into());
            let ok = PrintWindow(win.picture, dc, 2);
            let px = std::slice::from_raw_parts(bits as *const [u8; 4], 200 * 200);
            println!("ok {ok} {:?} {:?} {:?}", px[0], px[50 * 200 + 50], px[150 * 200 + 150]);
        }
        let _ = (Op::Fill(rect(0.0, 0.0, 1.0, 1.0), 0.0, Color::WHITE), std::mem::size_of::<Pen>());
    }
}
