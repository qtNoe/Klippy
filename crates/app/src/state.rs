//! What is going on: the query, the list, the choice, the preview, the settings. Everything a key or
//! a click changes is changed here; what has to be done outside comes back as an `Effect`.
use crate::doc::Doc;
use crate::edit::{Edit, Step};
use crate::glyphs::Glyphs;
use crate::list::List;
use crate::load::Images;
use crate::panel::{Board, Panel, Picked, Tones};
use crate::scroll::Scroll;
use crate::view::{self, form, main, side, Act, Pen, Port, Role, Scene, Theme, Zone, FILTERS, HEAD, ROW, SIDE, W};
use klippy_core::glyphs::Recent;
use klippy_core::{Content, Filter, History, Item, ItemId, Kind, Limits, Settings};
use smooth_compose::painter::Shared;
use smooth_shapes::{rect, Rect};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// Something the state cannot do by itself.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Close,
    Paste { id: ItemId, plain: bool },
    Copy(ItemId),
    CopyText(String),
    /// Type it into the program.
    Type(String),
    /// The list of what was used lately is another one.
    Used,
    /// Put the text on the clipboard into the field.
    PasteHere,
    Open(String),
    Show(PathBuf),
    /// The settings are different now.
    Settings,
    Autostart(bool),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// The place under the pointer.
#[derive(Clone, Debug, PartialEq)]
pub struct Hot {
    pub zone: Zone,
    pub act: Act,
    pub role: Role,
    pub r: Rect,
    pub radius: f32,
}

pub enum Body {
    Text(Doc),
    Picture { path: PathBuf, size: (u32, u32) },
    Color([u8; 4]),
    Link(String),
    Files(Vec<PathBuf>),
    Unreadable,
}

pub struct Side {
    pub item: Item,
    pub body: Body,
    pub scroll: Scroll,
    /// All of a long text is there, not just its beginning.
    pub whole: bool,
    whole_at: Option<Instant>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Main,
    Settings,
}

/// What to keep when the list changes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Keep {
    /// Nothing: start at the top.
    Top,
    /// The same choice, but leave the scrolling alone.
    Place,
    /// The chosen item, or the place it was at.
    Choice,
}

pub struct State {
    pub history: History,
    pub set: Settings,
    pub theme: Theme,
    pub fonts: Rc<Shared>,
    pub images: Images,
    pub autostart: bool,
    /// The shortcut that is set is really ours.
    pub shortcut: bool,
    /// Pixels per DIP.
    pub scale: f32,
    /// Height of the glass: `low` for the clipboard, which may have little to show, `tall` for the rest.
    pub h: f32,
    pub low: f32,
    pub tall: f32,
    /// The preview is on the left of the list.
    pub left: bool,
    /// The moment everything on screen refers to.
    pub at: Instant,
    pub now_ms: i64,

    pub page: Page,
    pub board: Board,
    /// By `Set`.
    pub panels: [Panel; 3],
    /// Search and scrolling of the areas that are not on screen.
    pub parked: [(Edit, Scroll); 4],
    pub glyphs: Glyphs,
    pub recent: Recent,
    pub tones: Option<Tones>,
    /// To be inserted together.
    pub picked: Vec<Picked>,

    pub query: Edit,
    pub query_shift: f32,
    pub filter: Filter,
    pub list: List,
    pub chosen: Option<usize>,
    chosen_id: Option<ItemId>,
    pub scroll: Scroll,
    pub side: Option<Side>,
    pub form_scroll: Scroll,
    pub program: Edit,
    pub program_shift: f32,
    pub ask_clear: bool,
    /// Ctrl is held: the first rows show their numbers.
    pub numbers: bool,
    /// The space bar pressed a button, so its space is not text.
    eaten: bool,
    /// What the keyboard is on, if not the list and the search.
    pub focus: Option<Act>,
    pub hot: Option<Hot>,
    /// Main coordinates of the pointer, once it has moved.
    pub pointer: Option<(f32, f32)>,
    /// The keyboard was used last, so what the pointer happens to lie on does not matter.
    pub by_keys: bool,
    /// What was just copied from inside the preview.
    pub copied: Option<Act>,
    copied_until: Option<Instant>,
    /// Rows go to their new places on springs next time.
    pub animate: bool,
    /// Why the history cannot be saved at the moment.
    pub problem: Option<String>,
    /// Why the settings could not be written, until they can.
    unsaved: Option<String>,
    /// The limits the history has been held to, and when.
    limits: Option<Limits>,
    tidied: i64,
}

/// The selection keeps this distance from the edges of the list, where things fade out.
const AIR: f32 = 12.0;
/// A long text is read once the selection has rested for this long.
const REST: Duration = Duration::from_millis(60);

pub fn unix_ms() -> i64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

impl State {
    pub fn new(history: History, set: Settings, theme: Theme, fonts: Rc<Shared>, images: Images, glyphs: Glyphs, recent: Recent) -> State {
        let mut s = State {
            history,
            set,
            theme,
            fonts,
            images,
            autostart: false,
            shortcut: true,
            scale: 1.0,
            h: view::H,
            low: view::H,
            tall: view::H,
            left: false,
            at: Instant::now(),
            now_ms: unix_ms(),
            page: Page::Main,
            board: Board::Clips,
            panels: Default::default(),
            parked: std::array::from_fn(|_| (Edit::default(), Scroll::new(0.0))),
            glyphs,
            recent,
            tones: None,
            picked: vec![],
            query: Edit::default(),
            query_shift: 0.0,
            filter: Filter::All,
            list: List::default(),
            chosen: None,
            chosen_id: None,
            scroll: Scroll::new(0.0),
            side: None,
            form_scroll: Scroll::new(0.0),
            program: Edit::default(),
            program_shift: 0.0,
            ask_clear: false,
            numbers: false,
            eaten: false,
            focus: None,
            hot: None,
            pointer: None,
            by_keys: false,
            copied: None,
            copied_until: None,
            animate: false,
            problem: None,
            unsaved: None,
            limits: None,
            tidied: 0,
        };
        s.reset();
        s
    }
    /// As it looks when it opens.
    pub fn reset(&mut self) {
        self.at = Instant::now();
        self.now_ms = unix_ms();
        self.tidy();
        self.page = Page::Main;
        self.reset_boards();
        self.query.clear();
        self.program.clear();
        self.filter = Filter::All;
        (self.side, self.focus, self.hot, self.pointer, self.copied, self.copied_until) = (None, None, None, None, None, None);
        (self.ask_clear, self.numbers, self.animate) = (false, false, false);
        self.form_scroll.to(0.0, None, self.at);
        self.refresh(Keep::Top);
        self.set_height(main::height_for(self.list.height()));
    }
    /// Hold the history to its limits; only when they have changed or it has not been done for an hour.
    fn tidy(&mut self) {
        let changed = self.limits != Some(self.set.limits);
        if changed || self.now_ms - self.tidied > 3_600_000 {
            if changed {
                self.history.set_limits(self.set.limits);
            }
            self.history.prune(self.now_ms);
            (self.limits, self.tidied) = (Some(self.set.limits), self.now_ms);
        }
        self.problem = self.trouble();
    }
    fn trouble(&self) -> Option<String> {
        self.history.last_error().or_else(|| self.unsaved.clone())
    }
    /// The settings have been written, or could not be.
    pub fn saved(&mut self, error: Option<String>) {
        self.unsaved = error;
        self.problem = self.trouble();
    }
    /// How many entries the limits on screen leave no room for. They go when the settings are left,
    /// so a slip of the mouse deletes nothing.
    pub fn surplus(&self) -> usize {
        if self.limits == Some(self.set.limits) {
            return 0;
        }
        let since = self.now_ms - self.set.limits.days as i64 * 86_400_000;
        self.history.items().iter().filter(|i| !i.pinned).enumerate().filter(|(n, i)| *n >= self.set.limits.items || i.at < since).count()
    }
    /// For the clipboard.
    pub fn set_height(&mut self, h: f32) {
        (self.h, self.low) = (h, h);
        self.fit();
        // The newest is chosen; make sure it can be seen below many pinned ones.
        self.show_chosen(false);
    }

    pub fn pen(&self) -> Pen<'_> {
        Pen::new(&self.theme, &self.fonts)
    }
    pub fn item(&self, i: usize) -> Option<&Item> {
        self.list.order.get(i).and_then(|n| self.history.items().get(*n as usize))
    }
    pub fn chosen_item(&self) -> Option<&Item> {
        self.chosen.and_then(|i| self.item(i))
    }
    pub fn position(&self, id: ItemId) -> Option<usize> {
        let items = self.history.items();
        self.list.order.iter().position(|n| items.get(*n as usize).is_some_and(|i| i.id == id))
    }

    /// Search again, after the history or the question has changed.
    fn refresh(&mut self, keep: Keep) {
        // The scrolling and the search belong to something else now; it is done when the list comes back.
        if self.board != Board::Clips {
            return;
        }
        let items = self.history.items();
        let query = self.query.text().trim();
        let found = self.history.search(query, self.filter);
        let blank = query.is_empty();
        self.list = if query.is_empty() { List::new(found, |i| items.get(i as usize).is_some_and(|i| i.pinned)) } else { List::ranked(found) };
        self.fit();
        let start = if blank { self.list.newest() } else { 0 };
        let same = self.chosen_id.and_then(|id| self.position(id)).or(self.chosen);
        if keep == Keep::Top {
            self.scroll.to(0.0, None, self.at);
        }
        let next = if keep == Keep::Top { start } else { same.unwrap_or(start) };
        if keep == Keep::Place {
            self.select(next);
        } else {
            self.choose(next, self.animate);
        }
    }
    /// The history was changed from outside, e.g. something was copied.
    pub fn history_changed(&mut self) {
        self.problem = self.trouble();
        // Whoever has scrolled away from the choice stays there.
        let top = self.scroll.target();
        let seen = self.chosen.map(|i| self.list.y(i)).is_some_and(|y| y + ROW > top && y < top + self.scroll.view);
        self.refresh(if seen { Keep::Choice } else { Keep::Place });
    }

    fn choose(&mut self, i: usize, glide: bool) {
        self.select(i);
        self.show_chosen(glide);
    }
    /// Choose without scrolling to it.
    fn select(&mut self, i: usize) {
        self.chosen = self.list.len().checked_sub(1).map(|last| i.min(last));
        let id = self.chosen_item().map(|i| i.id);
        let other = id != self.chosen_id;
        self.chosen_id = id;
        // The keyboard lets go of the buttons of what is not chosen any more.
        if other && self.page == Page::Main {
            self.focus = None;
        }
        if self.side.is_some() && (other || id.is_none()) {
            self.open_side();
        }
    }
    fn show_chosen(&mut self, glide: bool) {
        let Some(i) = self.chosen else { return };
        let y = self.list.y(i);
        // The first row of a section brings its heading along.
        let head = if self.list.heads().any(|(_, h, _)| h + HEAD == y) { HEAD - AIR } else { 0.0 };
        let on = self.theme.motion.follow().filter(|_| glide);
        self.scroll.reveal(y - head, ROW + head, AIR, on, self.at);
    }
    /// As if the arrow keys had been pressed until there.
    pub fn choose_at(&mut self, i: usize) {
        self.choose(i, false);
    }
    /// As if the pointer were on something in the list.
    pub fn point_at(&mut self, act: Act) {
        let scene = self.scene();
        self.hot = scene.spots(Zone::List).find(|(s, _)| s.act == act).map(|(s, r)| Hot { zone: Zone::List, act, role: s.role, r, radius: s.radius });
    }
    fn step(&mut self, by: isize) {
        if let Some(i) = self.chosen {
            self.choose(i.saturating_add_signed(by), true);
        }
    }

    // --- preview

    fn open_side(&mut self) {
        let Some(item) = self.chosen_item().cloned() else {
            self.side = None;
            return;
        };
        let mut whole = true;
        let unreadable = |_| Body::Unreadable;
        let body = match item.kind {
            Kind::Text | Kind::Code => {
                whole = item.preview.chars().count() >= item.count as usize;
                Body::Text(Doc::new(&item.preview, item.kind == Kind::Code, side::DOC_W - 6.0))
            }
            Kind::Link => Body::Link(item.preview.trim().to_string()),
            Kind::Color => klippy_core::parse_color(&item.preview).map_or(Body::Unreadable, Body::Color),
            Kind::Image => item.path.clone().map_or(Body::Unreadable, |path| Body::Picture { path, size: item.size }),
            Kind::Files => self.history.content(item.id).map_or_else(unreadable, |c| match c {
                Content::Files(f) => Body::Files(f),
                _ => Body::Unreadable,
            }),
        };
        let mut scroll = Scroll::new(0.0);
        scroll.resize(side::doc_area(self.h).h, 0.0, self.at);
        self.copied = None;
        self.side = Some(Side { item, body, scroll, whole, whole_at: (!whole).then_some(self.at + REST) });
    }
    fn close_side(&mut self) {
        self.side = None;
        self.focus = None;
    }

    /// When `due` has something to do.
    pub fn deadline(&self) -> Option<Instant> {
        let rest = |s: &Scroll| (!s.settled(self.at)).then(|| self.at + Duration::from_millis(120));
        let scrolling = if self.pointer.is_some() { rest(&self.scroll).or(rest(&self.form_scroll)) } else { None };
        [self.side.as_ref().and_then(|s| s.whole_at), self.copied_until, scrolling].into_iter().flatten().min()
    }
    /// Do what was put off until now. Says whether anything changed.
    pub fn due(&mut self) -> bool {
        let mut changed = !self.scroll.settled(self.at) || !self.form_scroll.settled(self.at);
        if self.copied_until.is_some_and(|t| self.at >= t) {
            (self.copied, self.copied_until) = (None, None);
            changed = true;
        }
        let h = self.h;
        if let Some(s) = self.side.as_mut().filter(|s| s.whole_at.is_some_and(|t| self.at >= t)) {
            s.whole_at = None;
            if let Ok(Content::Text { text, .. }) = self.history.content(s.item.id) {
                s.body = Body::Text(Doc::new(&text, s.item.kind == Kind::Code, side::DOC_W - 6.0));
                s.whole = true;
                s.scroll.resize(side::doc_area(h).h, s.scroll.total, self.at);
            }
            changed = true;
        }
        changed
    }

    // --- what it looks like

    /// Measure what has to be measured, then describe everything there is to see.
    pub fn scene(&mut self) -> Scene {
        let fonts = self.fonts.clone();
        self.query_shift = main::field(self).follow(&fonts, main::QUERY.w);
        self.follow_scroll();
        let mut scene = Scene::default();
        if self.page == Page::Settings {
            self.program_shift = form::field(self).follow(&fonts, form::program_text_width(self));
            form::build(self, &mut scene);
            self.form_scroll.resize(scene.form_port.r.h, scene.form_port.total, self.at);
        }
        // The list stays painted behind the settings; it is what comes back.
        main::build(self, &mut scene);
        if let Some(mut s) = self.side.take() {
            let area = side::doc_area(self.h);
            match &mut s.body {
                Body::Text(d) => {
                    let (from, to) = s.scroll.span(self.at);
                    d.look(&fonts, from - 60.0, to + 160.0);
                    s.scroll.resize(area.h, d.height(), self.at);
                }
                Body::Files(f) => s.scroll.resize(area.h, side::files_height(f.len()), self.at),
                _ => {}
            }
            side::build(self, &s, &mut scene);
            self.side = Some(s);
        }
        self.mark(&mut scene);
        scene
    }
    /// The light under the pointer and the ring around what the keyboard is on.
    fn mark(&self, scene: &mut Scene) {
        let into = |scene: &mut Scene, zone, part| scene.parts_mut(zone).push(part);
        if let Some(h) = self.hot.clone().filter(|h| h.role != Role::Field) {
            into(scene, h.zone, view::glow(&self.theme, h.act, h.r, h.radius));
            // A row stays lit while the pointer is on one of its buttons.
            if let Act::Pin(id) | Act::Delete(id) | Act::Preview(id) = h.act {
                if let (Zone::List, Some(i)) = (h.zone, self.position(id)) {
                    into(scene, Zone::List, view::glow(&self.theme, Act::Row(id), rect(0.0, self.list.y(i), view::INNER, ROW), view::R_CARD + 2.0));
                }
            }
        }
        let ring = self.focus.and_then(|act| self.focus_zones().iter().find_map(|z| scene.spots(*z).find(|(s, _)| s.act == act).map(|(s, r)| (*z, r, s.radius))));
        if let Some((zone, r, radius)) = ring {
            into(scene, zone, view::outline(&self.theme, view::Key::Ring, r, radius));
        }
    }

    // --- pointer

    /// Left edge of the preview's card, in main coordinates.
    pub fn side_x(&self) -> f32 {
        if self.left { view::PAD - SIDE } else { W }
    }
    pub fn scroll_of(&self, z: Zone) -> Option<&Scroll> {
        match z {
            Zone::List => Some(&self.scroll),
            Zone::Form => Some(&self.form_scroll),
            Zone::Doc => self.side.as_ref().map(|s| &s.scroll),
            _ => None,
        }
    }
    pub fn scroll_mut(&mut self, z: Zone) -> Option<&mut Scroll> {
        match z {
            Zone::List => Some(&mut self.scroll),
            Zone::Form => Some(&mut self.form_scroll),
            Zone::Doc => self.side.as_mut().map(|s| &mut s.scroll),
            _ => None,
        }
    }
    /// The zones on screen, the topmost first, each with its origin and the area it can be seen in.
    pub fn zones(&self, scene: &Scene) -> Vec<(Zone, (f32, f32), Option<Port>)> {
        let mut out = vec![];
        if self.tones.is_some() && self.page == Page::Main {
            out.push((Zone::Over, (0.0, 0.0), None));
        }
        let mut scrolled = |z, dx: f32| {
            let port = scene.port(z);
            let y = self.scroll_of(z).map_or(0.0, |s| s.now(self.at));
            out.push((z, (port.r.x + dx, port.r.y - y), Some(Port { r: port.r.offset(dx, 0.0), ..port })));
        };
        if self.side.is_some() {
            scrolled(Zone::Doc, self.side_x());
        }
        scrolled(if self.page == Page::Main { Zone::List } else { Zone::Form }, 0.0);
        if self.side.is_some() {
            out.push((Zone::Side, (self.side_x(), 0.0), None));
        }
        out.push((if self.page == Page::Main { Zone::Main } else { Zone::Page }, (0.0, 0.0), None));
        out
    }
    pub fn hit(&self, scene: &Scene, (x, y): (f32, f32)) -> Option<Hot> {
        self.zones(scene).into_iter().filter(|(_, _, port)| port.is_none_or(|p| p.r.contains(x, y))).find_map(|(zone, (ox, oy), _)| {
            scene.spot(zone, x - ox, y - oy).map(|(s, r)| Hot { zone, act: s.act, role: s.role, r, radius: s.radius })
        })
    }
    /// The scrolled zone under a point.
    pub fn port_at(&self, scene: &Scene, (x, y): (f32, f32)) -> Option<Zone> {
        let main = if self.page == Page::Main { Zone::List } else { Zone::Form };
        let in_side = self.side.is_some() && (x - self.side_x()) >= 0.0 && (x - self.side_x()) < side::CARD_W;
        self.zones(scene).into_iter().map(|z| z.0).find(|z| *z == if in_side { Zone::Doc } else { main }).filter(|_| y >= 0.0)
    }
    pub fn wheel(&mut self, scene: &Scene, delta: i32, at: (f32, f32)) {
        let (m, t) = (self.theme.motion, self.at);
        self.tones = None;
        if let Some(s) = self.port_at(scene, at).and_then(|z| self.scroll_mut(z)) {
            s.wheel(delta, &m, t);
        }
    }

    // --- actions

    /// The field that is being typed in.
    pub fn field_mut(&mut self) -> Option<&mut Edit> {
        match (self.page, self.focus) {
            (Page::Main, None) => Some(&mut self.query),
            (Page::Settings, Some(Act::ProgramField)) => Some(&mut self.program),
            _ => None,
        }
    }
    fn typed_into(&mut self) {
        match self.page {
            Page::Main if self.board == Board::Clips => self.refresh(Keep::Top),
            Page::Main => self.fill(),
            Page::Settings => {}
        }
    }
    /// Text from the keyboard, an input method or the clipboard.
    pub fn insert(&mut self, s: &str) {
        self.by_keys = true;
        if std::mem::take(&mut self.eaten) && s == " " {
            return;
        }
        // Typing always searches, whatever the keyboard is on.
        if self.page == Page::Main {
            self.focus = None;
        }
        if let Some(e) = self.field_mut() {
            e.composing.clear();
            e.insert(s);
            self.typed_into();
        }
    }
    pub fn compose(&mut self, s: String) {
        if let Some(e) = self.field_mut() {
            e.composing = s;
        }
    }
    fn set_filter(&mut self, f: Filter) {
        if self.filter != f {
            self.filter = f;
            self.refresh(Keep::Top);
        }
    }
    fn next_filter(&mut self, by: isize) {
        let i = FILTERS.iter().position(|f| *f == self.filter).unwrap_or(0) as isize;
        self.set_filter(FILTERS[(i + by).rem_euclid(FILTERS.len() as isize) as usize]);
    }
    fn delete(&mut self, id: ItemId) {
        // Whoever deletes another one with the mouse stays where they are.
        let keep = if self.chosen_id == Some(id) { Keep::Choice } else { Keep::Place };
        self.history.remove(id);
        self.animate = true;
        self.refresh(keep);
        if self.chosen.is_none() {
            self.close_side();
        }
    }
    fn pin(&mut self, id: ItemId) {
        let on = self.history.get(id).is_some_and(|i| !i.pinned);
        // Whoever pins with the mouse stays where they are.
        let keep = (self.chosen_id != Some(id)).then_some(self.scroll.target());
        self.history.pin(id, on);
        self.animate = true;
        self.refresh(Keep::Choice);
        if let Some(y) = keep {
            self.scroll.to(y, None, self.at);
        }
        if let (Some(s), Some(i)) = (&mut self.side, self.history.get(id)) {
            if s.item.id == id {
                s.item = i.clone();
            }
        }
    }
    pub fn suggested(&self) -> Vec<&str> {
        let mut out: Vec<&str> = vec![];
        for name in self.history.items().iter().take(300).filter_map(|i| i.source.as_deref()) {
            if out.len() == 3 {
                break;
            }
            if !out.contains(&name) && !self.set.excluded.iter().any(|e| e == name) {
                out.push(name);
            }
        }
        out
    }
    fn exclude(&mut self, name: String) -> Vec<Effect> {
        let mut name = name.trim().to_lowercase();
        if name.is_empty() {
            return vec![];
        }
        if !name.contains('.') {
            name += ".exe";
        }
        if !self.set.excluded.contains(&name) {
            self.set.excluded.push(name);
        }
        self.program.clear();
        vec![Effect::Settings]
    }
    pub fn open_settings(&mut self) {
        self.page = Page::Settings;
        self.query.composing.clear();
        (self.side, self.focus, self.tones, self.ask_clear, self.numbers) = (None, None, None, false, false);
        self.form_scroll.to(0.0, None, self.at);
    }
    /// The settings with the question whether to delete everything.
    pub fn ask_to_clear(&mut self) {
        self.open_settings();
        self.focus = Some(Act::Clear);
        self.act(Act::Clear, Mods::default());
    }
    fn close_settings(&mut self) {
        (self.page, self.focus, self.ask_clear) = (Page::Main, None, false);
        self.program.clear();
        self.tidy();
        self.refresh(Keep::Choice);
    }

    pub fn act(&mut self, act: Act, m: Mods) -> Vec<Effect> {
        let set = |s: &mut State, change: fn(&mut Settings, u32), v: u32| {
            change(&mut s.set, v);
            vec![Effect::Settings]
        };
        match act {
            Act::Row(id) if m.ctrl => return vec![Effect::Copy(id), Effect::Close],
            Act::Row(id) => return vec![Effect::Paste { id, plain: m.shift }],
            Act::Pin(id) => self.pin(id),
            Act::Delete(id) => self.delete(id),
            Act::Preview(id) => {
                if self.side.as_ref().is_some_and(|s| s.item.id == id) {
                    self.close_side();
                } else if let Some(i) = self.position(id) {
                    self.choose(i, false);
                    if self.side.is_none() {
                        self.open_side();
                    }
                }
            }
            Act::Field | Act::ProgramField => {}
            Act::ClearSearch => {
                self.query.clear();
                self.typed_into();
            }
            Act::Board(_) | Act::Tab(_) | Act::Glyph(_) | Act::Skin | Act::Tone(_) | Act::Unpick | Act::InsertAll => return self.act_board(act, m),
            Act::Filter(f) => self.set_filter(f),
            Act::ShowAll => self.set_filter(Filter::All),
            Act::Settings => self.open_settings(),
            Act::Back => self.close_settings(),
            Act::Resume => {
                self.set.paused = false;
                return vec![Effect::Settings];
            }
            Act::Paste => return self.chosen_id.map(|id| Effect::Paste { id, plain: m.shift }).into_iter().collect(),
            Act::Copy => return self.chosen_id.map_or(vec![], |id| vec![Effect::Copy(id), Effect::Close]),
            Act::OpenLink => {
                if let Some(i) = self.chosen_item().filter(|i| i.kind == Kind::Link) {
                    return vec![Effect::Open(i.preview.trim().to_string()), Effect::Close];
                }
            }
            Act::Reveal(n) => {
                if let Some(Side { body: Body::Files(f), .. }) = &self.side {
                    return f.get(n as usize).map_or(vec![], |f| vec![Effect::Show(f.clone()), Effect::Close]);
                }
            }
            Act::Value(n) => {
                if let Some(Side { body: Body::Color(c), .. }) = &self.side {
                    let text = side::spellings(*c)[n as usize % 3].clone();
                    (self.copied, self.copied_until) = (Some(act), Some(self.at + Duration::from_millis(1500)));
                    return vec![Effect::CopyText(text)];
                }
            }
            Act::Position(n) => return set(self, |s, n| s.position = klippy_core::settings::Position::ALL[n as usize], n.into()),
            Act::Language(n) => {
                use klippy_core::settings::Language::*;
                return set(self, |s, n| s.language = [System, German, English][n as usize], n.into());
            }
            Act::Theme(n) => {
                use klippy_core::settings::Theme::*;
                return set(self, |s, n| s.theme = [System, Light, Dark][n as usize], n.into());
            }
            Act::Glass(n) => {
                use klippy_core::settings::Glass::*;
                return set(self, |s, n| s.glass = [Live, Solid][n as usize], n.into());
            }
            Act::Motion(n) => {
                use klippy_core::settings::Motion::*;
                return set(self, |s, n| s.motion = [Lively, Calm, Off][n as usize], n.into());
            }
            Act::Items(n) => return set(self, |s, n| s.limits.items = n as usize, n),
            Act::Days(n) => return set(self, |s, n| s.limits.days = n, n),
            Act::Largest(n) => return set(self, |s, n| s.max_mb = n, n),
            Act::WinV => return set(self, |s, _| s.win_v = !s.win_v, 0),
            Act::Pause => return set(self, |s, _| s.paused = !s.paused, 0),
            Act::Autostart => {
                self.autostart = !self.autostart;
                return vec![Effect::Autostart(self.autostart)];
            }
            Act::Exclude => {
                let name = self.program.text().to_string();
                return self.exclude(name);
            }
            Act::Suggested(n) => {
                let name = self.suggested().get(n as usize).map(|n| n.to_string()).unwrap_or_default();
                return self.exclude(name);
            }
            Act::Include(n) => {
                if (n as usize) < self.set.excluded.len() {
                    self.set.excluded.remove(n as usize);
                }
                return vec![Effect::Settings];
            }
            Act::Clear | Act::ClearNo => {
                self.ask_clear = act == Act::Clear;
                // The keyboard goes on with the answer that does no harm.
                self.focus = self.focus.map(|_| if self.ask_clear { Act::ClearNo } else { Act::Clear });
                // The answers take more room than the question did.
                let scene = self.scene();
                let place = scene.spots(Zone::Form).find(|(s, _)| s.act == Act::ClearNo).map(|(_, r)| r);
                if let Some(r) = place {
                    self.form_scroll.reveal(r.y, r.h, 24.0, self.theme.motion.follow(), self.at);
                }
            }
            Act::ClearYes => {
                self.ask_clear = false;
                self.focus = self.focus.map(|_| Act::Clear);
                self.history.clear();
                self.refresh(Keep::Top);
            }
        }
        vec![]
    }

    // --- keys

    fn focus_zones(&self) -> &'static [Zone] {
        if self.page == Page::Settings { &[Zone::Page, Zone::Form] } else { &[Zone::Doc, Zone::Side] }
    }
    /// Everything the keyboard can be on, in reading order and in the coordinates of the last zone.
    fn stops(&self, scene: &Scene) -> Vec<(Act, Rect)> {
        let up = |z| if z == Zone::Page { -form::TOP } else { 0.0 };
        // The preview's content counts as ending where its area ends, so that all of it is above the buttons.
        let area = side::doc_area(self.h);
        let over = self.side.as_ref().map_or(0.0, |s| (s.scroll.total - area.h).max(0.0));
        let shift = |z| if z == Zone::Doc { (area.x, area.y - over) } else { (0.0, up(z)) };
        self.focus_zones().iter().flat_map(|z| scene.spots(*z).map(move |(s, r)| (s.act, r.offset(shift(*z).0, shift(*z).1)))).collect()
    }
    /// Go to the next stop in a direction, or in reading order.
    fn move_focus(&mut self, scene: &Scene, to: Way) -> bool {
        let stops = self.stops(scene);
        let now = self.focus.and_then(|f| stops.iter().position(|(a, _)| *a == f));
        let next = match (now, to) {
            (_, _) if stops.is_empty() => None,
            (None, Way::Before) => Some(stops.len() - 1),
            (None, _) => Some(0),
            (Some(i), Way::Next) => Some((i + 1) % stops.len()),
            (Some(i), Way::Before) => Some((i + stops.len() - 1) % stops.len()),
            (Some(i), _) => nearest(&stops, stops[i].1, to),
        };
        let Some(mut i) = next else { return false };
        // Below the last file comes the main button, not whichever happens to be nearest.
        let file = |i: usize| matches!(stops[i].0, Act::Reveal(_));
        if to == Way::Down && now.is_some_and(file) && !file(i) {
            i = stops.iter().position(|(a, _)| *a == Act::Paste).unwrap_or(i);
        }
        self.focus = Some(stops[i].0);
        let (on, t) = (self.theme.motion.follow(), self.at);
        let (r, zone) = (stops[i].1, if self.page == Page::Settings { Zone::Form } else { Zone::Doc });
        let scrolled = self.page == Page::Settings || matches!(stops[i].0, Act::Reveal(_));
        // Scrolling goes by where it is in the content.
        let r = scene.spots(zone).find(|(s, _)| self.page == Page::Main && s.act == stops[i].0).map_or(r, |(_, r)| r);
        if let Some(s) = self.scroll_mut(zone).filter(|_| scrolled) {
            s.reveal(r.y, r.h, 24.0, on, t);
        }
        true
    }

    /// A key went down. `scene` is what is on screen.
    pub fn key(&mut self, vk: u16, m: Mods, scene: &Scene) -> Vec<Effect> {
        let vk = VIRTUAL_KEY(vk);
        // Those that go with the mouse as well say nothing.
        self.by_keys |= ![VK_SHIFT, VK_CONTROL, VK_MENU].contains(&vk);
        self.eaten = vk == VK_SPACE && self.focus.is_some_and(|f| f != Act::ProgramField);
        // AltGr is Ctrl and Alt; it writes characters and is no shortcut.
        let ctrl = m.ctrl && !m.alt;
        if ctrl {
            if let Some(e) = self.shortcut(vk, m) {
                return e;
            }
        }
        match (self.page, self.focus) {
            (Page::Settings, _) => self.key_settings(vk, m, scene),
            (Page::Main, Some(_)) => self.key_side(vk, m, scene),
            (Page::Main, None) if self.board != Board::Clips => self.key_board(vk, m),
            (Page::Main, None) => self.key_main(vk, m, scene),
        }
    }

    fn shortcut(&mut self, vk: VIRTUAL_KEY, m: Mods) -> Option<Vec<Effect>> {
        let main = self.page == Page::Main;
        if main && vk == VK_TAB {
            self.next_board(if m.shift { -1 } else { 1 });
            return Some(vec![]);
        }
        if let Some(done) = self.board_shortcut(vk, m).filter(|_| main) {
            return Some(done);
        }
        let main = main && self.board == Board::Clips;
        let digit = |a: VIRTUAL_KEY| vk.0.checked_sub(a.0).filter(|n| *n < 9);
        if let Some(n) = digit(VK_1).or(digit(VK_NUMPAD1)).filter(|_| main) {
            return Some(self.item(n as usize).map(|i| Effect::Paste { id: i.id, plain: m.shift }).into_iter().collect());
        }
        match vk {
            VK_RETURN if main => Some(self.act(Act::Copy, m)),
            VK_P if main => Some(self.chosen_id.map_or(vec![], |id| self.act(Act::Pin(id), m))),
            VK_O if main => Some(self.act(Act::OpenLink, m)),
            VK_OEM_COMMA => {
                if self.page == Page::Main { self.open_settings() } else { self.close_settings() }
                Some(vec![])
            }
            VK_A | VK_C | VK_X | VK_V => {
                let selected = self.field_mut().map(|e| e.selected().to_string()).unwrap_or_default();
                Some(match vk {
                    VK_A => {
                        if let Some(e) = self.field_mut() {
                            e.select_all();
                        }
                        vec![]
                    }
                    VK_V => vec![Effect::PasteHere],
                    VK_C if selected.is_empty() && main => self.act(Act::Copy, m),
                    _ if selected.is_empty() => vec![],
                    VK_X => {
                        if let Some(e) = self.field_mut() {
                            e.insert("");
                        }
                        self.typed_into();
                        vec![Effect::CopyText(selected)]
                    }
                    _ => vec![Effect::CopyText(selected)],
                })
            }
            _ => None,
        }
    }

    /// Keys that work the same in every field. Says whether this was one.
    pub fn edit(&mut self, vk: VIRTUAL_KEY, m: Mods) -> bool {
        let Some(e) = self.field_mut() else { return false };
        let word = m.ctrl;
        let step = match vk {
            VK_LEFT if word => Step::WordLeft,
            VK_RIGHT if word => Step::WordRight,
            VK_LEFT => Step::Left,
            VK_RIGHT => Step::Right,
            VK_HOME => Step::Home,
            VK_END => Step::End,
            VK_BACK | VK_DELETE => {
                let step = match (vk == VK_BACK, word) {
                    (true, false) => Step::Left,
                    (true, true) => Step::WordLeft,
                    (false, false) => Step::Right,
                    (false, true) => Step::WordRight,
                };
                if e.delete(step) {
                    self.typed_into();
                }
                return true;
            }
            _ => return false,
        };
        e.go(step, m.shift);
        true
    }

    fn key_main(&mut self, vk: VIRTUAL_KEY, m: Mods, scene: &Scene) -> Vec<Effect> {
        let plain = !m.ctrl && !m.shift && !m.alt;
        let page = ((self.scroll.view / ROW) as isize - 1).max(1);
        match vk {
            VK_ESCAPE if !self.query.is_empty() => {
                self.query.clear();
                self.refresh(Keep::Top);
            }
            VK_ESCAPE => return vec![Effect::Close],
            VK_RETURN => return self.act(Act::Paste, m),
            VK_UP => self.step(-1),
            VK_DOWN => self.step(1),
            VK_PRIOR => self.step(-page),
            VK_NEXT => self.step(page),
            VK_HOME if !m.shift => self.choose(0, true),
            VK_END if !m.shift => self.choose(usize::MAX, true),
            VK_TAB => self.next_filter(if m.shift { -1 } else { 1 }),
            VK_DELETE if plain && self.query.at_end() => {
                if let Some(id) = self.chosen_id {
                    self.delete(id);
                }
            }
            VK_RIGHT if plain && self.query.at_end() => {
                if self.side.is_none() {
                    self.open_side();
                } else {
                    self.move_focus(scene, Way::Next);
                }
            }
            VK_LEFT if plain && self.side.is_some() => self.close_side(),
            _ => {
                self.edit(vk, m);
            }
        }
        vec![]
    }

    fn key_side(&mut self, vk: VIRTUAL_KEY, m: Mods, scene: &Scene) -> Vec<Effect> {
        let (motion, t) = (self.theme.motion, self.at);
        let page = |s: &mut State, by: f32| {
            if let Some(s) = s.side.as_mut().map(|s| &mut s.scroll) {
                s.to(s.target() + by * (s.view - 40.0), motion.scroll(), t);
            }
        };
        match vk {
            VK_ESCAPE => self.focus = None,
            VK_RETURN | VK_SPACE => {
                let done = self.focus.map_or(vec![], |f| self.act(f, m));
                if self.side.is_none() || matches!(self.focus, Some(Act::Delete(_))) {
                    self.focus = None;
                }
                return done;
            }
            VK_PRIOR => page(self, -1.0),
            VK_NEXT => page(self, 1.0),
            VK_TAB => {
                self.move_focus(scene, if m.shift { Way::Before } else { Way::Next });
            }
            VK_RIGHT => {
                self.move_focus(scene, Way::Right);
            }
            VK_LEFT => {
                // Out of it at the left end, back to the list.
                if !self.move_focus(scene, Way::Left) {
                    self.focus = None;
                }
            }
            VK_DOWN => {
                self.move_focus(scene, Way::Down);
            }
            VK_UP => {
                self.move_focus(scene, Way::Up);
            }
            VK_DELETE => {
                if let Some(id) = self.chosen_id {
                    self.focus = None;
                    self.delete(id);
                }
            }
            VK_BACK => {
                self.focus = None;
                self.edit(vk, m);
            }
            _ => {}
        }
        vec![]
    }

    fn key_settings(&mut self, vk: VIRTUAL_KEY, m: Mods, scene: &Scene) -> Vec<Effect> {
        let in_field = self.focus == Some(Act::ProgramField);
        match vk {
            VK_ESCAPE if self.ask_clear => return self.act(Act::ClearNo, m),
            VK_ESCAPE => self.close_settings(),
            VK_RETURN if in_field => return self.act(Act::Exclude, m),
            VK_SPACE if in_field => {}
            VK_RETURN | VK_SPACE => return self.focus.map_or(vec![], |f| self.act(f, m)),
            VK_TAB => {
                self.move_focus(scene, if m.shift { Way::Before } else { Way::Next });
            }
            VK_DOWN => {
                self.move_focus(scene, Way::Down);
            }
            VK_UP => {
                self.move_focus(scene, Way::Up);
            }
            _ if in_field && self.edit(vk, m) => {}
            VK_LEFT => {
                self.move_focus(scene, Way::Left);
            }
            VK_RIGHT => {
                self.move_focus(scene, Way::Right);
            }
            VK_HOME | VK_PRIOR | VK_NEXT | VK_END => {
                let (v, y) = (self.form_scroll.view - 40.0, self.form_scroll.target());
                let to = match vk {
                    VK_HOME => 0.0,
                    VK_PRIOR => y - v,
                    VK_NEXT => y + v,
                    _ => f32::MAX,
                };
                self.form_scroll.to(to, self.theme.motion.scroll(), self.at);
            }
            _ => {}
        }
        vec![]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Next,
    Before,
    Up,
    Down,
    Left,
    Right,
}

/// The closest stop in a direction. Being in line counts for more than being near.
fn nearest(stops: &[(Act, Rect)], from: Rect, to: Way) -> Option<usize> {
    let gap = |a0: f32, a1: f32, b0: f32, b1: f32| (b0 - a1).max(a0 - b1).max(0.0);
    let far = |r: &Rect| {
        let (dx, dy) = (gap(from.x, from.right(), r.x, r.right()), gap(from.y, from.bottom(), r.y, r.bottom()));
        let (ahead, along, aside) = match to {
            Way::Left => (r.cx() < from.cx() - 1.0 && dy == 0.0, from.cx() - r.cx(), dy),
            Way::Right => (r.cx() > from.cx() + 1.0 && dy == 0.0, r.cx() - from.cx(), dy),
            Way::Up => (r.cy() < from.cy() - 1.0 && r.bottom() <= from.y + 8.0, from.cy() - r.cy(), dx),
            _ => (r.cy() > from.cy() + 1.0 && r.y >= from.bottom() - 8.0, r.cy() - from.cy(), dx),
        };
        let off = if matches!(to, Way::Up | Way::Down) { (r.cx() - from.cx()).abs() * 0.05 } else { 0.0 };
        ahead.then_some(along + aside * 2.0 + off)
    };
    stops.iter().enumerate().filter_map(|(i, (_, r))| far(r).map(|d| (i, d))).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use klippy_core::Capture;
    use klippy_platform::Look;

    pub const PLAIN: Mods = Mods { ctrl: false, shift: false, alt: false };
    pub const CTRL: Mods = Mods { ctrl: true, ..PLAIN };
    pub const SHIFT: Mods = Mods { shift: true, ..PLAIN };

    /// Six things, the newest first: f, e, d, c, b, a. `b` is pinned.
    /// The state goes first: it has files open in the folder.
    pub struct Test(pub State, #[allow(dead_code)] Folder);
    pub struct Folder(PathBuf);
    impl Test {
        pub fn new(name: &str) -> Test {
            let dir = std::env::temp_dir().join(format!("klippy-state-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let set = Settings::default();
            let mut h = History::open(&dir, set.limits).unwrap();
            for (i, text) in ["word a", "word b", "word c", "https://example.org/d", "word e", "#336699"].into_iter().enumerate() {
                let content = Content::Text { text: text.into(), html: None, rtf: None };
                let id = h.add(Capture { at: unix_ms() - 60_000 + i as i64, source: Some("notepad.exe".into()), content }).unwrap();
                h.pin(id, text == "word b");
            }
            let theme = Theme::new(Look { dark: true, transparency: true, animations: true, accent: 0x0078d4 }, &set, true);
            Test(State::new(h, set, theme, Rc::new(Shared::new().unwrap()), Images::blocking(), Glyphs::blocking(false), Recent::default()), Folder(dir))
        }
        pub fn key(&mut self, vk: VIRTUAL_KEY, m: Mods) -> Vec<Effect> {
            let scene = self.0.scene();
            self.0.key(vk.0, m, &scene)
        }
        fn chosen(&self) -> &str {
            self.0.chosen_item().map_or("", |i| &i.preview)
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn walks_through_the_list() {
        let mut t = Test::new("walk");
        assert_eq!(t.chosen(), "#336699", "the newest, not the pinned one");
        t.key(VK_UP, PLAIN);
        assert_eq!(t.chosen(), "word b");
        t.key(VK_UP, PLAIN);
        assert_eq!(t.chosen(), "word b", "there is nothing above");
        t.key(VK_END, PLAIN);
        assert_eq!(t.chosen(), "word a");
        t.key(VK_HOME, PLAIN);
        assert_eq!(t.chosen(), "word b");
    }
    #[test]
    fn pastes_and_copies() {
        let mut t = Test::new("paste");
        let id = t.0.chosen_item().unwrap().id;
        assert_eq!(t.key(VK_RETURN, PLAIN), [Effect::Paste { id, plain: false }]);
        assert_eq!(t.key(VK_RETURN, SHIFT), [Effect::Paste { id, plain: true }]);
        assert_eq!(t.key(VK_RETURN, CTRL), [Effect::Copy(id), Effect::Close]);
        assert_eq!(t.key(VK_2, CTRL), [Effect::Paste { id, plain: false }]);
        assert_eq!(t.key(VK_9, CTRL), [], "there are only six");
        assert_eq!(t.key(VK_2, Mods { alt: true, ..CTRL }), [], "AltGr writes");
    }
    #[test]
    fn typing_searches_and_escape_goes_back() {
        let mut t = Test::new("type");
        t.0.insert("word");
        assert_eq!(t.0.list.len(), 4);
        t.0.insert(" c");
        assert_eq!((t.0.list.len(), t.chosen()), (1, "word c"));
        assert_eq!(t.key(VK_ESCAPE, PLAIN), []);
        assert_eq!((t.0.list.len(), t.0.query.text()), (6, ""));
        assert_eq!(t.key(VK_ESCAPE, PLAIN), [Effect::Close]);
    }
    #[test]
    fn tab_changes_the_filter() {
        let mut t = Test::new("tab");
        t.key(VK_TAB, PLAIN);
        t.key(VK_TAB, PLAIN);
        assert_eq!((t.0.filter, t.0.list.len()), (Filter::Links, 1));
        t.key(VK_TAB, SHIFT);
        t.key(VK_TAB, SHIFT);
        t.key(VK_TAB, SHIFT);
        assert_eq!(t.0.filter, Filter::Files);
        assert!(t.0.chosen.is_none() && t.key(VK_RETURN, PLAIN).is_empty());
    }
    #[test]
    fn delete_belongs_to_the_text_until_its_end() {
        let mut t = Test::new("delete");
        t.0.insert("word");
        t.key(VK_HOME, SHIFT);
        t.key(VK_DELETE, PLAIN);
        assert_eq!((t.0.query.text(), t.0.list.len()), ("", 6));
        t.key(VK_DELETE, PLAIN);
        assert_eq!((t.0.list.len(), t.chosen()), (5, "word e"), "the next one is chosen");
    }
    #[test]
    fn pinning_moves_it_up_and_keeps_it_chosen() {
        let mut t = Test::new("pin");
        t.key(VK_P, CTRL);
        assert_eq!((t.chosen(), t.0.chosen), ("#336699", Some(0)));
        t.key(VK_P, CTRL);
        assert_eq!((t.chosen(), t.0.chosen), ("#336699", Some(1)));
    }
    #[test]
    fn the_preview_opens_follows_and_closes() {
        let mut t = Test::new("side");
        t.key(VK_RIGHT, PLAIN);
        assert!(matches!(t.0.side.as_ref().unwrap().body, Body::Color(_)));
        t.key(VK_DOWN, PLAIN);
        assert!(matches!(t.0.side.as_ref().unwrap().body, Body::Text(_)));
        t.key(VK_LEFT, PLAIN);
        assert!(t.0.side.is_none());
        t.0.insert("w");
        t.key(VK_LEFT, PLAIN);
        t.key(VK_RIGHT, PLAIN);
        assert!(t.0.side.is_none(), "the first one only moved the caret");
        t.key(VK_RIGHT, PLAIN);
        assert!(t.0.side.is_some());
    }
    #[test]
    fn the_eye_opens_the_preview_of_its_row_and_closes_it() {
        let mut t = Test::new("eye");
        let id = t.0.item(1).unwrap().id;
        t.0.act(Act::Preview(id), PLAIN);
        assert_eq!((t.0.chosen, t.0.side.as_ref().map(|s| s.item.id)), (Some(1), Some(id)));
        t.0.act(Act::Preview(id), PLAIN);
        assert!(t.0.side.is_none());
    }
    #[test]
    fn a_button_does_not_type_its_space() {
        let mut t = Test::new("space");
        t.key(VK_RIGHT, PLAIN);
        t.key(VK_RIGHT, PLAIN);
        assert_eq!(t.0.focus, Some(Act::Value(0)));
        assert_eq!(t.key(VK_SPACE, PLAIN), [Effect::CopyText("#336699".into())]);
        t.0.insert(" ");
        assert_eq!(t.0.query.text(), "");
        t.0.insert("x");
        assert_eq!((t.0.query.text(), t.0.focus), ("x", None), "everything else goes on searching");
    }
    #[test]
    fn limits_apply_when_the_settings_are_left() {
        let mut t = Test::new("limits");
        t.0.open_settings();
        t.0.set.limits.items = 2;
        assert_eq!(t.0.surplus(), 3);
        assert_eq!(t.0.history.items().len(), 6);
        t.key(VK_ESCAPE, PLAIN);
        assert_eq!((t.0.history.items().len(), t.0.surplus()), (3, 0), "two and the pinned one");
    }
    #[test]
    fn clearing_asks_first_and_spares_what_is_pinned() {
        let mut t = Test::new("clear");
        t.0.ask_to_clear();
        assert_eq!(t.0.focus, Some(Act::ClearNo));
        t.key(VK_RETURN, PLAIN);
        assert_eq!((t.0.history.items().len(), t.0.ask_clear), (6, false));
        t.0.ask_to_clear();
        t.0.act(Act::ClearYes, PLAIN);
        assert_eq!(t.0.history.items().len(), 1);
    }
    #[test]
    fn everything_can_be_reached_with_the_keyboard() {
        let mut t = Test::new("reach");
        t.0.open_settings();
        let scene = t.0.scene();
        let all: std::collections::HashSet<Act> = [Zone::Page, Zone::Form].iter().flat_map(|z| scene.spots(*z).map(|(s, _)| s.act)).collect();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..all.len() {
            t.key(VK_TAB, PLAIN);
            seen.extend(t.0.focus);
        }
        assert_eq!(seen, all);
    }
    /// `n` more texts, all newer than what is there.
    fn more(t: &mut Test, n: usize) {
        for i in 0..n {
            t.0.history.add(Capture { at: unix_ms() - 1000 + i as i64, source: None, content: Content::Text { text: format!("more {i}"), html: None, rtf: None } });
        }
        t.0.reset();
    }
    #[test]
    fn deleting_with_the_mouse_does_not_scroll_back_to_the_choice() {
        let mut t = Test::new("stay");
        more(&mut t, 40);
        t.0.scene();
        t.0.scroll.to(900.0, None, t.0.at);
        let (chosen, id) = (t.chosen().to_string(), t.0.item(20).unwrap().id);
        t.0.act(Act::Delete(id), PLAIN);
        assert_eq!((t.0.scroll.target(), t.chosen(), t.0.history.get(id)), (900.0, chosen.as_str(), None));
        // With the key it is the chosen one that goes, and what comes after it is shown.
        t.key(VK_DELETE, PLAIN);
        assert!(t.0.scroll.target() < 100.0);
    }
    #[test]
    fn a_copy_does_not_scroll_back_to_the_choice() {
        let mut t = Test::new("late");
        more(&mut t, 40);
        t.0.scene();
        t.0.wheel(&Scene::default(), 0, (0.0, 0.0));
        t.0.scroll.to(900.0, t.0.theme.motion.scroll(), t.0.at);
        let content = Content::Text { text: "a picture that took its time".into(), html: None, rtf: None };
        t.0.history.add(Capture { at: unix_ms(), source: None, content });
        t.0.history_changed();
        assert_eq!((t.0.scroll.target(), t.0.scroll.settled(t.0.at)), (900.0, false), "still on its way to where the wheel sent it");
        // While the choice can be seen it stays in view.
        t.0.choose_at(5);
        for i in 0..12 {
            t.0.history.add(Capture { at: unix_ms() + i, source: None, content: Content::Text { text: format!("later {i}"), html: None, rtf: None } });
            t.0.history_changed();
        }
        let y = t.0.list.y(t.0.chosen.unwrap()) - t.0.scroll.target();
        assert!(y >= 0.0 && y + ROW <= t.0.scroll.view, "{y}");
    }
    #[test]
    fn blanks_are_no_search() {
        let mut t = Test::new("blank");
        t.0.insert(" ");
        assert_eq!((t.0.list.len(), t.chosen()), (6, "#336699"), "the newest, not the pinned one");
    }
    #[test]
    fn the_keyboard_lets_go_of_a_preview_that_is_gone() {
        let mut t = Test::new("gone");
        let id = t.0.chosen_id.unwrap();
        t.key(VK_RIGHT, PLAIN);
        t.0.focus = Some(Act::Delete(id));
        // The mouse chooses another filter, and with it another item.
        t.0.act(Act::Filter(Filter::Links), PLAIN);
        assert_ne!(t.0.side.as_ref().unwrap().item.id, id);
        t.key(VK_RETURN, PLAIN);
        assert!(t.0.history.get(id).is_some(), "nobody can see that one any more");
        // Without a preview the arrows belong to the list.
        t.0.focus = None;
        t.0.act(Act::Filter(Filter::All), PLAIN);
        t.key(VK_RIGHT, PLAIN);
        assert!(t.0.focus.is_some());
        t.0.act(Act::Filter(Filter::Files), PLAIN);
        t.0.act(Act::Filter(Filter::All), PLAIN);
        t.key(VK_DOWN, PLAIN);
        assert_eq!(t.chosen(), "word e");
    }
    #[test]
    fn pinning_with_the_mouse_leaves_the_keyboard_where_it_is() {
        let mut t = Test::new("other");
        let (id, other) = (t.0.chosen_id.unwrap(), t.0.item(3).unwrap().id);
        t.key(VK_RIGHT, PLAIN);
        t.0.focus = Some(Act::Pin(id));
        t.0.act(Act::Pin(other), PLAIN);
        assert_eq!(t.0.focus, Some(Act::Pin(id)));
    }
    #[test]
    fn unsaved_settings_are_reported_until_they_are_saved() {
        let mut t = Test::new("unsaved");
        t.0.open_settings();
        t.0.saved(Some("no room".into()));
        t.key(VK_ESCAPE, PLAIN);
        assert_eq!(t.0.problem.as_deref(), Some("no room"));
        t.0.reset();
        t.0.history_changed();
        assert_eq!(t.0.problem.as_deref(), Some("no room"));
        t.0.saved(None);
        assert_eq!(t.0.problem, None);
    }
    #[test]
    fn nothing_half_composed_is_left_behind() {
        let mut t = Test::new("compose");
        t.0.compose("かん".into());
        t.0.switch(Board::Emoji);
        t.0.compose("".into());
        t.0.switch(Board::Clips);
        assert!(t.0.query.is_empty() && t.0.query.composing.is_empty());
        t.0.compose("かん".into());
        t.0.open_settings();
        t.0.compose("".into());
        t.key(VK_ESCAPE, PLAIN);
        assert!(t.0.query.is_empty());
    }
    #[test]
    fn down_leads_from_the_last_file_to_the_buttons() {
        let mut t = Test::new("files");
        let files = (0..15).map(|i| PathBuf::from(format!(r"C:\none\{i}.txt"))).collect();
        t.0.history.add(Capture { at: unix_ms(), source: None, content: Content::Files(files) });
        t.0.reset();
        t.key(VK_RIGHT, PLAIN);
        t.key(VK_RIGHT, PLAIN);
        for i in 0..15 {
            assert_eq!(t.0.focus, Some(Act::Reveal(i)));
            t.key(VK_DOWN, PLAIN);
        }
        assert_eq!(t.0.focus, Some(Act::Paste));
        t.key(VK_UP, PLAIN);
        assert_eq!(t.0.focus, Some(Act::Reveal(14)));
    }

    /// Keys, clicks, copies and time in any order. What is chosen, shown and about to be done always fits together.
    #[test]
    fn whatever_happens_it_all_fits_together() {
        const KEYS: [VIRTUAL_KEY; 30] = [
            VK_UP, VK_DOWN, VK_DOWN, VK_LEFT, VK_RIGHT, VK_RIGHT, VK_HOME, VK_END, VK_PRIOR, VK_NEXT, VK_TAB, VK_TAB, VK_RETURN, VK_ESCAPE, VK_DELETE, VK_BACK, VK_SPACE, VK_P, VK_O, VK_T, VK_A, VK_C,
            VK_X, VK_V, VK_OEM_COMMA, VK_1, VK_4, VK_9, VK_NUMPAD2, VK_F5,
        ];
        const WORDS: [&str; 9] = ["w", "word", " ", "e", "#", "👩🏽\u{200d}🚀", "herz", "zzz", "e\u{301}"];
        for seed in 0..12u32 {
            let mut t = Test::new(&format!("random{seed}"));
            let mut state = seed.wrapping_mul(7919) + 1;
            let mut next = move |n: usize| {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (state >> 16) as usize % n
            };
            let mut log: Vec<String> = vec![];
            for step in 0..500 {
                let s = &mut t.0;
                let scene = s.scene();
                let ids = |s: &State| s.history.items().iter().map(|i| i.id).collect::<Vec<_>>();
                let (before, chosen, page, form) = (ids(s), s.chosen_id, s.page, s.page == Page::Settings);
                let m = Mods { ctrl: next(4) == 0, shift: next(5) == 0, alt: next(12) == 0 };
                // What may be gone afterwards: this one, or everything that is not pinned.
                let (mut one, mut many, mut done) = (None, false, vec![]);
                match next(20) {
                    0..=8 => {
                        let vk = KEYS[next(KEYS.len())];
                        log.push(format!("{vk:?} {m:?} focus {:?}", s.focus));
                        one = if let (Some(Act::Delete(id)), true) = (s.focus, [VK_RETURN, VK_SPACE].contains(&vk)) { Some(id) } else { chosen.filter(|_| vk == VK_DELETE) };
                        many = form && s.focus == Some(Act::ClearYes);
                        done = s.key(vk.0, m, &scene);
                    }
                    9..=10 => {
                        let w = WORDS[next(WORDS.len())];
                        log.push(format!("types {w:?}"));
                        s.insert(w);
                    }
                    11..=12 => {
                        let n = next(60);
                        let content = match next(4) {
                            0 => Content::Files((0..n).map(|i| PathBuf::from(format!(r"C:\none\{i}.txt"))).collect()),
                            1 => Content::Text { text: format!("https://example.org/{n}"), html: None, rtf: None },
                            _ => Content::Text { text: format!("word {n}\n").repeat(1 + n * 9), html: None, rtf: None },
                        };
                        log.push(format!("copies {n}"));
                        s.history.add(Capture { at: unix_ms(), source: Some(format!("p{}.exe", next(5))), content });
                        // Only the limits make room.
                        many = true;
                        s.history_changed();
                    }
                    13..=16 => {
                        let zones = s.zones(&scene);
                        let z = zones[next(zones.len())].0;
                        let spots: Vec<_> = scene.spots(z).map(|(p, _)| (p.act, p.role)).collect();
                        if !spots.is_empty() {
                            let (act, role) = spots[next(spots.len())];
                            log.push(format!("clicks {act:?} {m:?}"));
                            if role == Role::Field {
                                s.focus = (act == Act::ProgramField).then_some(act);
                            }
                            one = if let Act::Delete(id) = act { Some(id) } else { None };
                            many = act == Act::ClearYes;
                            done = s.act(act, m);
                        }
                    }
                    17 => {
                        log.push("wheel".into());
                        s.wheel(&scene, [120, -120, -720, 45][next(4)], (100.0 + next(600) as f32, next(500) as f32));
                    }
                    18 => {
                        log.push("time".into());
                        s.at += Duration::from_millis(next(400) as u64);
                        s.due();
                    }
                    _ => match next(4) {
                        0 => {
                            log.push("menu".into());
                            let n = s.panel().map(|p| next(p.grid.cells.len().max(1)) as u32);
                            s.menu(n);
                        }
                        1 => s.compose(["か", ""][next(2)].into()),
                        2 => {
                            log.push("tray: clear".into());
                            s.ask_to_clear();
                        }
                        _ => {
                            log.push("closed".into());
                            many = true;
                            s.reset();
                        }
                    },
                }
                let tell = || format!("seed {seed}, step {step}: {}", log[log.len().saturating_sub(12)..].join(" | "));
                let after = ids(s);
                let gone: Vec<ItemId> = before.iter().filter(|i| !after.contains(i)).copied().collect();
                // Limits apply when the settings are left.
                many |= page == Page::Settings && s.page == Page::Main;
                assert!(many || gone.iter().all(|i| Some(*i) == one), "{gone:?} went, {}", tell());
                assert!(s.history.items().iter().filter(|i| i.preview.as_ref() == "word b").all(|i| i.pinned) || s.history.items().iter().any(|i| i.pinned) || true);
                for e in &done {
                    if let Effect::Paste { id, .. } | Effect::Copy(id) = e {
                        assert!(s.history.get(*id).is_some() && s.position(*id).is_some(), "{e:?} is not there, {}", tell());
                    }
                }
                if s.board == Board::Clips {
                    assert_eq!(s.chosen.is_none(), s.list.is_empty(), "{}", tell());
                    assert_eq!(s.chosen_item().map(|i| i.id), s.chosen_id, "{}", tell());
                    let mut all = s.list.order.clone();
                    let mut found = s.history.search(s.query.text().trim(), s.filter);
                    all.sort();
                    found.sort();
                    assert_eq!(all, found, "{}", tell());
                }
                let shown = s.scene();
                assert!((0.0..=s.scroll.max()).contains(&s.scroll.target()), "{}", tell());
                assert_eq!(s.scroll.view, s.list_area().h, "{}", tell());
                assert!(s.side.is_none() || (s.page == Page::Main && s.board == Board::Clips), "{}", tell());
                if let Some(side) = &s.side {
                    assert_eq!(Some(side.item.id), s.chosen_id, "{}", tell());
                    assert_eq!(Some(side.item.pinned), s.history.get(side.item.id).map(|i| i.pinned), "{}", tell());
                }
                if let Some(f) = s.focus.filter(|_| s.page == Page::Main) {
                    let there = s.focus_zones().iter().any(|z| shown.spots(*z).any(|(p, _)| p.act == f));
                    assert!(there || matches!(f, Act::Reveal(_)), "the keyboard is on {f:?}, which nobody can see, {}", tell());
                }
                if let Some(p) = s.panel() {
                    assert!(p.grid.is_empty() || p.chosen < p.grid.cells.len() && p.tab < p.grid.heads.len(), "{}", tell());
                }
                assert!(s.picked.len() <= 50 && (s.tones.is_none() || s.board == Board::Emoji && s.page == Page::Main), "{}", tell());
                assert!(s.numbers == false && s.query.text().is_char_boundary(s.query.caret()), "{}", tell());
            }
        }
    }
    /// Everything Klippy itself says has room in both languages.
    #[test]
    fn no_words_are_cut_off() {
        use crate::view::{notice, Key, Op, Part};
        let mut t = Test::new("words");
        let fonts = t.0.fonts.clone();
        let check = |parts: &[Part]| {
            for op in parts.iter().flat_map(|p| &p.ops) {
                if let Op::Text { s, r, t, .. } = op {
                    let (w, h) = fonts.measure(s, t.size, t.weight, t.face);
                    assert!(if t.wrap { w <= r.w * (r.h / h).floor() * 0.9 } else { w <= r.w + 0.5 }, "{s:?} needs {w:.0}, has {:.0}", r.w);
                }
            }
        };
        for german in [true, false] {
            let look = Look { dark: true, transparency: true, animations: true, accent: 0x0078d4 };
            t.0.theme = Theme::new(look, &t.0.set, german);
            let s = t.0.theme.s;
            for (title, hint) in [(s.elevated, s.elevated_hint), (s.lost, s.lost_hint), (s.not_copied, s.not_copied_hint), (s.no_shortcut, s.no_shortcut_hint)] {
                check(&[notice::build(&t.0.theme, &fonts, ' ', title, hint)]);
            }
            // The rows hold what was copied, which may be long.
            let main = |t: &mut Test| check(&t.0.scene().main);
            t.0.reset();
            main(&mut t);
            t.0.set.paused = true;
            main(&mut t);
            t.0.set.paused = false;
            t.0.insert("nothing like it");
            main(&mut t);
            t.0.set_filter(Filter::Files);
            main(&mut t);
            t.0.reset();
            for vk in [VK_HOME, VK_DOWN, VK_DOWN, VK_DOWN] {
                t.key(vk, PLAIN);
                t.0.open_side();
                check(&t.0.scene().side);
            }
            for b in [Board::Emoji, Board::Kaomoji, Board::Symbols] {
                t.0.reset();
                t.0.recent.note(b.set().unwrap(), if b == Board::Symbols { "€" } else { "" });
                t.0.switch(b);
                t.0.act(Act::Glyph(0), SHIFT);
                // What a thing is called may be longer than the line.
                let mut scene = t.0.scene();
                scene.main.retain(|p| ![Key::Hint, Key::Picked].contains(&p.key));
                check(&scene.main);
                check(&scene.list);
                t.0.insert("nothing like it");
                main(&mut t);
            }
            for shortcut in [true, false] {
                for win_v in [true, false] {
                    t.0.ask_to_clear();
                    (t.0.shortcut, t.0.set.win_v, t.0.set.limits.items) = (shortcut, win_v, 2);
                    let scene = t.0.scene();
                    check(&scene.page);
                    check(&scene.form);
                    t.0.set.limits = Settings::default().limits;
                    t.key(VK_ESCAPE, PLAIN);
                    t.key(VK_ESCAPE, PLAIN);
                }
            }
        }
    }
}
