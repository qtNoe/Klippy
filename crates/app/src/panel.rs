//! The areas beside the clipboard: emoji, emoticons and symbols. Each is a grid with a search of its own.
//! What is chosen there is typed into the program, so the clipboard keeps what is on it.
use crate::edit::Edit;
use crate::glyphs::{slot, Sheet};
use crate::grid::{Cell, Grid, Section, Way};
use crate::scroll::Scroll;
use crate::state::{Effect, Mods, Page, State};
use crate::view::{glyphs as looks, main, Act, HEAD};
use klippy_core::glyphs::{Set, TONES};
use smooth_shapes::Rect;
use std::rc::Rc;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// What the glass shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Board {
    Clips,
    Emoji,
    Kaomoji,
    Symbols,
}

impl Board {
    pub const ALL: [Board; 4] = [Board::Clips, Board::Emoji, Board::Kaomoji, Board::Symbols];
    pub fn set(self) -> Option<Set> {
        match self {
            Board::Clips => None,
            Board::Emoji => Some(Set::Emoji),
            Board::Kaomoji => Some(Set::Kaomoji),
            Board::Symbols => Some(Set::Symbols),
        }
    }
}

/// One of the grids.
#[derive(Default)]
pub struct Panel {
    pub grid: Grid,
    /// The sections there are without a search.
    pub tabs: Vec<Section>,
    pub tab: usize,
    pub chosen: usize,
    /// Where going up and down began.
    column: Option<f32>,
    /// The scrolling the tab belongs to; once it is another one, the tab is as well.
    seen: f32,
}

/// The choice of a skin tone.
#[derive(Clone, Debug, PartialEq)]
pub struct Tones {
    /// The emoji it is for, or the usual tone of all of them.
    pub of: Option<u32>,
    /// What it hangs on to, in main coordinates.
    pub from: Rect,
    pub chosen: u8,
}

/// Something waiting to be inserted together with others.
#[derive(Clone, Debug, PartialEq)]
pub struct Picked {
    pub set: Set,
    pub text: String,
    /// The emoji it is.
    pub tile: Option<(u32, u8)>,
}

/// Nobody needs more at once, and the row has an end.
const PICKED: usize = 50;
/// The selection keeps this distance from the edges, where things fade out.
const AIR: f32 = 12.0;

impl State {
    pub fn panel(&self) -> Option<&Panel> {
        self.board.set().map(|s| &self.panels[s as usize])
    }
    fn panel_mut(&mut self) -> Option<&mut Panel> {
        self.board.set().map(|s| &mut self.panels[s as usize])
    }
    fn sheet(&mut self) -> Option<Rc<Sheet>> {
        let set = self.board.set()?;
        self.glyphs.sheet(set)
    }
    pub fn cell(&self, n: u32) -> Option<Cell> {
        self.panel()?.grid.cells.get(n as usize).copied()
    }
    /// What the pointer is on, else what the keyboard is on.
    pub fn named_cell(&self) -> Option<Cell> {
        let hot = self.hot.as_ref().filter(|_| !self.by_keys).and_then(|h| if let Act::Glyph(n) = h.act { Some(n) } else { None });
        self.cell(hot.unwrap_or(self.panel()?.chosen as u32))
    }

    /// The clipboard again, and nothing left of the last time.
    pub fn reset_boards(&mut self) {
        self.board = Board::Clips;
        (self.tones, self.picked) = (None, vec![]);
        self.panels = Default::default();
        self.parked = std::array::from_fn(|_| (Edit::default(), Scroll::new(0.0)));
    }
    pub fn switch(&mut self, to: Board) {
        if self.board == to {
            return;
        }
        (self.side, self.focus, self.hot, self.tones, self.numbers) = (None, None, None, None, false);
        // The pointer lies on something it was not moved to.
        self.by_keys = true;
        self.query.composing.clear();
        self.park(self.board);
        self.board = to;
        self.park(to);
        self.h = if to == Board::Clips { self.low } else { self.tall };
        if to == Board::Emoji {
            self.glyphs.prepare(self.scale, self.set.skin);
        }
        match self.panel() {
            None => self.history_changed(),
            // Untouched since it was left.
            Some(p) if !p.grid.is_empty() => self.fit(),
            Some(_) => self.fill(),
        }
    }
    /// Put the search and the scrolling of an area away, or take them back.
    fn park(&mut self, b: Board) {
        let (query, scroll) = &mut self.parked[b as usize];
        std::mem::swap(&mut self.query, query);
        std::mem::swap(&mut self.scroll, scroll);
    }
    pub fn next_board(&mut self, by: isize) {
        let i = (self.board as isize + by).rem_euclid(Board::ALL.len() as isize);
        self.switch(Board::ALL[i as usize]);
    }

    /// Something has arrived from the thread that paints.
    pub fn glyphs_arrived(&mut self, got: crate::glyphs::Got) -> bool {
        let sheet = matches!(got, crate::glyphs::Got::Sheet(_));
        let news = self.glyphs.arrived(got);
        if sheet && self.panel().is_some_and(|p| p.grid.is_empty()) {
            self.fill();
        }
        news && self.board != Board::Clips
    }

    /// Work out what the grid shows, and start at the top.
    pub fn fill(&mut self) {
        let (Some(set), Some(sheet)) = (self.board.set(), self.sheet()) else { return };
        let table = &sheet.table;
        let skin = |i: u32| (i, if table.has_tones(i) { self.set.skin } else { 0 });
        let drawn = |i: &u32| sheet.ok[*i as usize];
        let query = self.query.text().trim();
        let mut sections = vec![];
        if query.is_empty() {
            sections.push((Section::Recent, self.recent.of(set).iter().filter_map(|t| table.find(t)).filter(|(i, _)| drawn(i)).collect::<Vec<_>>()));
            sections.extend(table.groups.iter().enumerate().map(|(n, g)| (Section::Group(n as u8), g.glyphs.clone().filter(drawn).map(skin).collect())));
        } else {
            sections.push((Section::Found, table.search(query, self.theme.german).into_iter().filter(drawn).map(skin).collect()));
        }
        let grid = Grid::new(set, sections, |i| sheet.widths.get(i as usize).copied().unwrap_or(0.0));
        let searching = !query.is_empty();
        let p = &mut self.panels[set as usize];
        if !searching {
            p.tabs = grid.heads.iter().map(|h| h.section).collect();
        }
        (p.grid, p.chosen, p.tab, p.column) = (grid, 0, 0, None);
        self.tones = None;
        self.fit();
        self.scroll.to(0.0, None, self.at);
        self.choose_cell(0, false);
    }
    /// The view has another height, or there is more or less in it.
    pub fn fit(&mut self) {
        let total = match self.panel() {
            Some(p) => p.grid.height,
            None => self.list.height(),
        };
        self.scroll.resize(self.list_area().h, total + 4.0, self.at);
    }
    /// The part of the main view that is scrolled.
    pub fn list_area(&self) -> Rect {
        let r = main::list_area(self.h);
        Rect { h: r.h - if self.picked.is_empty() || self.board == Board::Clips { 0.0 } else { looks::STRIP }, ..r }
    }

    fn choose_cell(&mut self, i: usize, glide: bool) {
        let on = self.theme.motion.follow().filter(|_| glide);
        let (set, at) = (self.board.set(), self.at);
        let Some(p) = set.map(|s| &mut self.panels[s as usize]).filter(|p| !p.grid.is_empty()) else { return };
        p.chosen = i.min(p.grid.cells.len() - 1);
        let r = p.grid.cells[p.chosen].r;
        p.tab = p.grid.section_of(p.chosen);
        // The first row of a section brings its heading along.
        let head = if p.grid.heads.iter().any(|h| h.y + HEAD == r.y) { HEAD - AIR } else { 0.0 };
        self.scroll.reveal(r.y - head, r.h + head, AIR, on, at);
        p.seen = self.scroll.target();
    }
    fn walk(&mut self, to: Way, times: usize) {
        let Some(p) = self.panel_mut().filter(|p| !p.grid.is_empty()) else { return };
        let x = p.column.unwrap_or(p.grid.cells[p.chosen].r.cx());
        let i = (0..times).fold(p.chosen, |i, _| p.grid.step(i, to, x));
        p.column = matches!(to, Way::Up | Way::Down).then_some(x);
        self.choose_cell(i, true);
    }
    /// Go to a section, out of a search as well.
    pub fn go_to_tab(&mut self, n: usize) {
        if !self.query.is_empty() {
            self.query.clear();
            self.fill();
        }
        let (on, at) = (self.theme.motion.scroll(), self.at);
        let Some(p) = self.panel().filter(|p| n < p.grid.heads.len()) else { return };
        let (first, y) = (p.grid.heads[n].first, p.grid.heads[n].y);
        self.scroll.to(y, on, at);
        let to = self.scroll.target();
        if let Some(p) = self.panel_mut() {
            (p.chosen, p.tab, p.column, p.seen) = (first, n, None, to);
        }
    }
    fn next_tab(&mut self, by: isize) {
        if let Some(p) = self.panel().filter(|p| !p.tabs.is_empty()) {
            let n = (p.tab as isize + by).rem_euclid(p.tabs.len() as isize);
            self.go_to_tab(if self.query.is_empty() { n as usize } else { 0 });
        }
    }
    /// The tab goes with the scrolling, whoever does it.
    pub fn follow_scroll(&mut self) {
        let (y, view) = (self.scroll.target(), self.scroll.view);
        if let Some(p) = self.panel_mut().filter(|p| p.seen != y) {
            (p.seen, p.tab) = (y, p.grid.section_at(y, view));
        }
    }
    /// Ask for the pictures that are on screen and not there yet.
    pub fn order_tiles(&self, missing: Vec<(u32, u8)>) {
        self.glyphs.want(missing.into_iter().map(|(i, tone)| slot(i, tone)).collect());
    }

    // --- taking something

    /// Insert it, copy it or put it with the others.
    fn take(&mut self, i: u32, tone: u8, m: Mods) -> Vec<Effect> {
        let (Some(set), Some(sheet)) = (self.board.set(), self.sheet()) else { return vec![] };
        let text = sheet.table.text(i, tone).into_owned();
        self.tones = None;
        if m.shift {
            if self.picked.len() < PICKED {
                self.picked.push(Picked { set, text, tile: (set == Set::Emoji).then_some((i, tone)) });
                self.refit();
            }
            return vec![];
        }
        self.recent.note(set, &text);
        if m.ctrl { vec![Effect::Used, Effect::CopyText(text), Effect::Close] } else { vec![Effect::Used, Effect::Type(text)] }
    }
    fn take_all(&mut self) -> Vec<Effect> {
        let all = std::mem::take(&mut self.picked);
        for p in &all {
            self.recent.note(p.set, &p.text);
        }
        let text = all.into_iter().map(|p| p.text).collect();
        self.refit();
        vec![Effect::Used, Effect::Type(text)]
    }
    /// The row with what was picked came or went.
    fn refit(&mut self) {
        self.fit();
        if let Some(p) = self.panel() {
            self.choose_cell(p.chosen, true);
        }
    }
    fn unpick(&mut self) {
        if self.picked.pop().is_some() && self.picked.is_empty() {
            self.refit();
        }
    }

    // --- skin tones

    /// Offer the tones for an emoji of the grid. `n` is its cell.
    fn open_tones(&mut self, n: u32) {
        let Some(c) = self.cell(n) else { return };
        if self.sheet().is_some_and(|s| s.table.has_tones(c.i)) {
            let area = self.list_area();
            let from = c.r.offset(area.x, area.y - self.scroll.target());
            self.tones = Some(Tones { of: Some(c.i), from, chosen: c.tone });
            if let Some(p) = self.panel_mut() {
                p.chosen = n as usize;
            }
        }
    }
    /// Asked for with the right button, or with a key if there is no point.
    pub fn menu(&mut self, at: Option<u32>) {
        if self.page == Page::Main && self.board == Board::Emoji && self.tones.take().is_none() {
            let chosen = self.panel().map(|p| p.chosen as u32);
            if let Some(n) = at.or(chosen) {
                self.open_tones(n);
            }
        }
    }
    fn set_skin(&mut self, tone: u8) -> Vec<Effect> {
        self.set.skin = tone;
        self.glyphs.prepare(self.scale, tone);
        self.tones = None;
        // Everything stays where it is, only in another colour.
        if let Some(sheet) = self.sheet() {
            for c in self.panels[Set::Emoji as usize].grid.cells.iter_mut().filter(|c| sheet.table.has_tones(c.i)) {
                c.tone = tone;
            }
        }
        vec![Effect::Settings]
    }

    pub fn act_board(&mut self, act: Act, m: Mods) -> Vec<Effect> {
        match act {
            Act::Board(b) => self.switch(b),
            Act::Tab(n) => self.go_to_tab(n as usize),
            Act::Glyph(n) => {
                let Some(c) = self.cell(n) else { return vec![] };
                if let Some(p) = self.panel_mut() {
                    (p.chosen, p.column) = (n as usize, None);
                }
                // Whoever has begun to collect goes on collecting.
                let shift = m.shift || (!self.picked.is_empty() && !m.ctrl);
                return self.take(c.i, c.tone, Mods { shift, ..m });
            }
            Act::Skin => {
                let from = looks::skin_button(self.h);
                self.tones = if self.tones.is_some() { None } else { Some(Tones { of: None, from, chosen: self.set.skin }) };
            }
            Act::Tone(tone) => match self.tones.as_ref().map(|t| t.of) {
                Some(Some(i)) => {
                    let shift = m.shift || (!self.picked.is_empty() && !m.ctrl);
                    return self.take(i, tone, Mods { shift, ..m });
                }
                Some(None) => return self.set_skin(tone),
                None => {}
            },
            Act::Unpick => self.unpick(),
            Act::InsertAll => return self.take_all(),
            _ => {}
        }
        vec![]
    }

    /// Ctrl with something else, in a grid.
    pub fn board_shortcut(&mut self, vk: VIRTUAL_KEY, m: Mods) -> Option<Vec<Effect>> {
        let chosen = self.panel()?.chosen as u32;
        match vk {
            VK_RETURN => Some(self.cell(chosen).map_or(vec![], |c| self.take(c.i, c.tone, m))),
            VK_C if self.query.selection().is_empty() => Some(self.cell(chosen).map_or(vec![], |c| self.take(c.i, c.tone, m))),
            VK_T => {
                self.menu(None);
                Some(vec![])
            }
            VK_P | VK_O => Some(vec![]),
            _ => None,
        }
    }

    pub fn key_board(&mut self, vk: VIRTUAL_KEY, m: Mods) -> Vec<Effect> {
        if let Some(t) = &mut self.tones {
            match vk {
                VK_LEFT => t.chosen = t.chosen.saturating_sub(1),
                VK_RIGHT => t.chosen = (t.chosen + 1).min(TONES - 1),
                VK_RETURN => {
                    let tone = t.chosen;
                    return self.act_board(Act::Tone(tone), m);
                }
                VK_ESCAPE => self.tones = None,
                _ => {
                    self.tones = None;
                    return self.key_board(vk, m);
                }
            }
            return vec![];
        }
        let plain = !m.ctrl && !m.shift && !m.alt;
        let rows = |s: &State| s.panel().and_then(|p| p.grid.rows.first()).map_or(1, |r| ((s.scroll.view / r.h) as usize).saturating_sub(1).max(1));
        match vk {
            VK_ESCAPE if !self.query.is_empty() => {
                self.query.clear();
                self.fill();
            }
            VK_ESCAPE if !self.picked.is_empty() => {
                self.picked.clear();
                self.refit();
            }
            VK_ESCAPE => return vec![Effect::Close],
            VK_RETURN if !m.shift && !self.picked.is_empty() => return self.take_all(),
            VK_RETURN => {
                let chosen = self.panel().map_or(0, |p| p.chosen as u32);
                return self.cell(chosen).map_or(vec![], |c| self.take(c.i, c.tone, m));
            }
            VK_LEFT if plain => self.walk(Way::Left, 1),
            VK_RIGHT if plain => self.walk(Way::Right, 1),
            VK_UP => self.walk(Way::Up, 1),
            VK_DOWN => self.walk(Way::Down, 1),
            VK_PRIOR => self.walk(Way::Up, rows(self)),
            VK_NEXT => self.walk(Way::Down, rows(self)),
            VK_HOME if !m.shift => self.choose_cell(0, true),
            VK_END if !m.shift => self.choose_cell(usize::MAX, true),
            VK_TAB => self.next_tab(if m.shift { -1 } else { 1 }),
            VK_BACK if self.query.is_empty() => self.unpick(),
            _ => {
                self.edit(vk, m);
            }
        }
        vec![]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests::{Test, CTRL, PLAIN, SHIFT};

    impl Test {
        fn board(name: &str, b: Board) -> Test {
            let mut t = Test::new(name);
            t.0.switch(b);
            t
        }
        fn glyph(&self) -> String {
            let (c, sheet) = (self.0.cell(self.0.panel().unwrap().chosen as u32).unwrap(), self.0.glyphs.have(self.0.board.set().unwrap()).unwrap());
            sheet.table.text(c.i, c.tone).into_owned()
        }
        fn press(&mut self, keys: &[VIRTUAL_KEY]) {
            for k in keys {
                self.key(*k, PLAIN);
            }
        }
    }
    fn typed(s: &str) -> Vec<Effect> {
        vec![Effect::Used, Effect::Type(s.into())]
    }

    #[test]
    fn every_area_keeps_its_own_search() {
        let mut t = Test::new("areas");
        t.0.insert("word");
        t.key(VK_TAB, CTRL);
        assert_eq!((t.0.board, t.0.query.text()), (Board::Emoji, ""));
        t.0.insert("herz");
        assert_eq!(t.glyph(), "❤️");
        t.key(VK_TAB, Mods { shift: true, ..CTRL });
        assert_eq!((t.0.board, t.0.query.text()), (Board::Clips, "word"));
        t.key(VK_TAB, Mods { shift: true, ..CTRL });
        assert_eq!((t.0.board, t.0.query.text()), (Board::Symbols, ""));
        t.0.switch(Board::Emoji);
        assert_eq!((t.0.query.text(), t.glyph().as_str()), ("herz", "❤️"));
        // The clipboard comes first at every opening, and nothing is left.
        t.0.reset();
        assert_eq!((t.0.board, t.0.query.text()), (Board::Clips, ""));
        t.0.switch(Board::Emoji);
        assert_eq!((t.0.query.text(), t.glyph().as_str()), ("", "😀"));
    }
    #[test]
    fn walks_and_inserts() {
        let mut t = Test::board("grid", Board::Emoji);
        t.press(&[VK_RIGHT, VK_RIGHT, VK_LEFT, VK_DOWN]);
        let second = t.glyph();
        t.press(&[VK_UP]);
        assert_eq!(t.glyph(), "😃");
        assert_eq!(t.key(VK_RETURN, PLAIN), typed("😃"));
        t.press(&[VK_DOWN]);
        assert_eq!(t.glyph(), second);
        assert_eq!(t.key(VK_RETURN, CTRL), [Effect::Used, Effect::CopyText(second.clone()), Effect::Close]);
        // The next time they come first.
        t.0.reset();
        t.0.switch(Board::Emoji);
        assert_eq!(t.0.panel().unwrap().tabs[0], Section::Recent);
        assert_eq!(t.glyph(), second);
        t.press(&[VK_RIGHT]);
        assert_eq!(t.glyph(), "😃");
        t.press(&[VK_END]);
        assert_eq!(t.0.panel().unwrap().tab, t.0.panel().unwrap().tabs.len() - 1);
        assert_eq!(t.0.scroll.target(), t.0.scroll.max());
    }
    #[test]
    fn collects_several() {
        let mut t = Test::board("collect", Board::Emoji);
        let whole = t.0.list_area().h;
        assert!(t.key(VK_RETURN, SHIFT).is_empty());
        assert_eq!(t.0.list_area().h, whole - looks::STRIP);
        t.press(&[VK_RIGHT]);
        t.key(VK_RETURN, SHIFT);
        // The search is edited first, then the row.
        t.0.insert("a");
        t.press(&[VK_BACK]);
        assert_eq!(t.0.picked.len(), 2);
        t.press(&[VK_BACK]);
        assert_eq!(t.0.picked.len(), 1);
        t.0.switch(Board::Symbols);
        // A click goes on collecting once it has begun.
        assert!(t.0.act(Act::Glyph(0), PLAIN).is_empty());
        assert_eq!(t.key(VK_RETURN, PLAIN), typed("😀–"));
        assert!(t.0.picked.is_empty());
        assert_eq!(t.0.recent.of(Set::Emoji), ["😀"]);
        assert_eq!(t.0.recent.of(Set::Symbols), ["–"]);
    }
    #[test]
    fn escape_goes_back_step_by_step() {
        let mut t = Test::board("escape", Board::Emoji);
        t.key(VK_RETURN, SHIFT);
        t.0.insert("daumen");
        t.key(VK_T, CTRL);
        assert!(t.0.tones.is_some());
        for left in [(false, true, 1), (false, false, 1), (false, false, 0)] {
            assert!(t.key(VK_ESCAPE, PLAIN).is_empty());
            assert_eq!((t.0.tones.is_some(), !t.0.query.is_empty(), t.0.picked.len()), left);
        }
        assert_eq!(t.key(VK_ESCAPE, PLAIN), [Effect::Close]);
    }
    #[test]
    fn one_tone_for_one_emoji() {
        let mut t = Test::board("tone", Board::Emoji);
        t.key(VK_T, CTRL);
        assert_eq!(t.0.tones, None, "a smiley has no skin");
        t.0.insert("daumen hoch");
        t.key(VK_T, CTRL);
        assert!(!t.0.scene().over.is_empty());
        t.press(&[VK_RIGHT, VK_RIGHT]);
        assert_eq!(t.key(VK_RETURN, PLAIN), typed("👍🏼"));
        // It comes back in that tone, while all the others stay as they are.
        t.0.reset();
        t.0.switch(Board::Emoji);
        assert_eq!(t.glyph(), "👍🏼");
        t.0.insert("daumen hoch");
        assert_eq!(t.glyph(), "👍");
    }
    #[test]
    fn one_tone_for_all() {
        let mut t = Test::board("skin", Board::Emoji);
        t.0.insert("daumen hoch");
        t.0.act(Act::Skin, PLAIN);
        assert_eq!(t.0.act(Act::Tone(5), PLAIN), [Effect::Settings]);
        assert_eq!((t.0.set.skin, t.glyph().as_str()), (5, "👍🏿"));
        t.0.query.clear();
        t.0.insert("herz");
        assert_eq!(t.glyph(), "❤️", "a heart has none");
    }
    #[test]
    fn sections_are_tabs() {
        let mut t = Test::board("tabs", Board::Kaomoji);
        let n = t.0.panel().unwrap().tabs.len();
        t.press(&[VK_TAB]);
        assert_eq!(t.0.panel().unwrap().tab, 1);
        t.key(VK_TAB, SHIFT);
        t.key(VK_TAB, SHIFT);
        assert_eq!(t.0.panel().unwrap().tab, n - 1);
        // It goes with the wheel.
        t.0.scroll.to(0.0, None, t.0.at);
        t.0.scene();
        t.0.follow_scroll();
        assert_eq!(t.0.panel().unwrap().tab, 0);
        // From a search it leads back to everything.
        t.0.insert("bär");
        assert_eq!(t.0.panel().unwrap().tabs.len(), n);
        t.0.act(Act::Tab(3), PLAIN);
        assert_eq!((t.0.query.text(), t.0.panel().unwrap().tab), ("", 3));
    }
    #[test]
    fn shows_no_more_than_there_is_room_for() {
        let mut t = Test::board("room", Board::Emoji);
        for vk in [VK_HOME, VK_NEXT, VK_NEXT, VK_END, VK_PRIOR] {
            t.key(vk, PLAIN);
            assert!(t.0.scene().list.len() < 40, "{}", t.0.scene().list.len());
        }
        let s = t.0.scene();
        assert!(s.list.iter().any(|p| p.key == crate::view::Key::Select));
    }
}
