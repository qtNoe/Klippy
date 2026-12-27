//! Where the emoji, emoticons and symbols are: sections of rows of cells. Lengths are DIPs from the top.
use crate::view::{HEAD, INNER};
use klippy_core::glyphs::Set;
use smooth_shapes::{rect, Rect};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Recent,
    /// The n-th group of the list.
    Group(u8),
    Found,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    /// Which glyph, and in which tone.
    pub i: u32,
    pub tone: u8,
    pub r: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub y: f32,
    pub h: f32,
    pub cells: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Head {
    pub section: Section,
    pub y: f32,
    /// Its first cell.
    pub first: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Grid {
    pub cells: Vec<Cell>,
    pub rows: Vec<Row>,
    pub heads: Vec<Head>,
    pub height: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Way {
    Left,
    Right,
    Up,
    Down,
}

pub const EMOJI_H: f32 = 46.0;
const COLUMNS: usize = 8;
/// Between tiles.
const GAP: f32 = 6.0;
const KAOMOJI_H: f32 = 38.0;
const SYMBOL_H: f32 = 41.0;
/// On both sides of an emoticon in its tile.
const AIR: f32 = 12.0;

impl Grid {
    /// `width` is that of a glyph; it matters only for emoticons.
    pub fn new(set: Set, sections: impl IntoIterator<Item = (Section, Vec<(u32, u8)>)>, width: impl Fn(u32) -> f32) -> Grid {
        let mut g = Grid::default();
        for (section, glyphs) in sections.into_iter().filter(|(_, g)| !g.is_empty()) {
            if g.height > 0.0 {
                g.height += 6.0;
            }
            g.heads.push(Head { section, y: g.height, first: g.cells.len() });
            g.height += HEAD;
            match set {
                Set::Emoji => g.even(&glyphs, EMOJI_H, 0.0),
                Set::Symbols => g.even(&glyphs, SYMBOL_H, GAP),
                Set::Kaomoji => g.flow(&glyphs, &width),
            }
        }
        g
    }
    fn row(&mut self, h: f32, cells: impl Iterator<Item = (u32, u8, f32, f32)>) {
        let (y, first) = (self.height, self.cells.len());
        self.cells.extend(cells.map(|(i, tone, x, w)| Cell { i, tone, r: rect(x, y, w, h) }));
        self.rows.push(Row { y, h, cells: first..self.cells.len() });
    }
    fn even(&mut self, glyphs: &[(u32, u8)], h: f32, gap: f32) {
        let w = (INNER - gap * (COLUMNS - 1) as f32) / COLUMNS as f32;
        for row in glyphs.chunks(COLUMNS) {
            self.row(h, row.iter().enumerate().map(|(c, (i, tone))| (*i, *tone, c as f32 * (w + gap), w)));
            self.height += h + gap;
        }
        self.height -= gap;
    }
    /// As many as fit into a row, then the rest of it is shared out, so that all rows end in line.
    fn flow(&mut self, glyphs: &[(u32, u8)], width: impl Fn(u32) -> f32) {
        let mut from = 0;
        while from < glyphs.len() {
            let (mut to, mut used) = (from, 0.0);
            while to < glyphs.len() {
                let w = width(glyphs[to].0) + 2.0 * AIR + if to > from { GAP } else { 0.0 };
                if to > from && used + w > INNER {
                    break;
                }
                used += w;
                to += 1;
            }
            // The last row of a section stays as it is, unless it is nearly full anyway.
            let left = INNER - used;
            let more = if to < glyphs.len() || left < 40.0 { left / (to - from) as f32 } else { 0.0 };
            let mut x = 0.0;
            let row: Vec<_> = glyphs[from..to]
                .iter()
                .map(|(i, tone)| {
                    let w = width(*i) + 2.0 * AIR + more;
                    let at = (*i, *tone, x, w);
                    x += w + GAP;
                    at
                })
                .collect();
            self.row(KAOMOJI_H, row.into_iter());
            self.height += KAOMOJI_H + GAP;
            from = to;
        }
        self.height -= GAP;
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }
    /// The rows that show between two heights.
    pub fn rows(&self, from: f32, to: f32) -> Range<usize> {
        let first = self.rows.partition_point(|r| r.y + r.h <= from);
        first..self.rows.partition_point(|r| r.y < to).max(first)
    }
    /// The section a cell is in, as an index into `heads`.
    pub fn section_of(&self, cell: usize) -> usize {
        self.heads.partition_point(|h| h.first <= cell).saturating_sub(1)
    }
    /// The section at the top when scrolled to `y`, or the last one if there is nothing more below.
    pub fn section_at(&self, y: f32, view: f32) -> usize {
        if y + view >= self.height && y > 0.0 {
            return self.heads.len().saturating_sub(1);
        }
        // A heading counts as soon as nothing above it is worth looking at.
        self.heads.partition_point(|h| h.y <= y + 30.0).saturating_sub(1)
    }
    /// The cell next to this one. Up and down keep to `x`, the middle of where it all began.
    pub fn step(&self, from: usize, to: Way, x: f32) -> usize {
        let last = self.cells.len().saturating_sub(1);
        let row = self.rows.partition_point(|r| r.cells.end <= from);
        let other = match to {
            Way::Left => return from.saturating_sub(1),
            Way::Right => return (from + 1).min(last),
            Way::Up => row.checked_sub(1),
            Way::Down => Some(row + 1),
        };
        let Some(r) = other.and_then(|r| self.rows.get(r)) else { return from };
        r.cells.clone().min_by(|a, b| (self.cells[*a].r.cx() - x).abs().total_cmp(&(self.cells[*b].r.cx() - x).abs())).unwrap_or(from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn many(n: u32) -> Vec<(u32, u8)> {
        (0..n).map(|i| (i, 0)).collect()
    }
    fn emoji() -> Grid {
        Grid::new(Set::Emoji, [(Section::Recent, many(3)), (Section::Group(0), many(20)), (Section::Group(1), vec![]), (Section::Group(2), many(9))], |_| 0.0)
    }

    #[test]
    fn rows_of_eight_below_their_headings() {
        let g = emoji();
        assert_eq!((g.cells.len(), g.rows.len(), g.heads.len()), (32, 1 + 3 + 2, 3));
        assert_eq!(g.heads[1], Head { section: Section::Group(0), y: HEAD + EMOJI_H + 6.0, first: 3 });
        assert_eq!(g.heads[2].section, Section::Group(2));
        assert_eq!(g.rows[1].cells, 3..11);
        assert_eq!(g.cells[10].r.right(), INNER);
        assert_eq!(g.rows.last().unwrap().y + EMOJI_H, g.height);
        assert_eq!(Grid::new(Set::Emoji, [], |_| 0.0), Grid::default());
    }
    #[test]
    fn all_that_shows_and_nothing_else() {
        let g = emoji();
        for y in 0..400 {
            let (from, to) = (y as f32, y as f32 + 100.0);
            let all: Vec<usize> = (0..g.rows.len()).filter(|i| g.rows[*i].y + g.rows[*i].h > from && g.rows[*i].y < to).collect();
            assert_eq!(g.rows(from, to).collect::<Vec<_>>(), all);
        }
    }
    #[test]
    fn walks_in_all_directions() {
        let g = emoji();
        let x = |i: usize| g.cells[i].r.cx();
        assert_eq!((g.step(0, Way::Left, 0.0), g.step(2, Way::Right, 0.0), g.step(31, Way::Right, 0.0)), (0, 3, 31));
        // From the third of three to the third of eight, down to the end and back up in the same column.
        assert_eq!(g.step(2, Way::Down, x(2)), 5);
        let start = 3 + 7;
        let mut at = start;
        let mut way = vec![];
        for to in [Way::Down, Way::Down, Way::Down, Way::Down, Way::Down, Way::Up, Way::Up, Way::Up, Way::Up] {
            at = g.step(at, to, x(start));
            way.push(at);
        }
        assert_eq!(way, [18, 22, 30, 31, 31, 30, 22, 18, 10]);
        assert_eq!(g.step(0, Way::Up, x(0)), 0);
    }
    #[test]
    fn knows_where_it_is() {
        let g = emoji();
        assert_eq!([0, 2, 3, 22, 23, 31].map(|i| g.section_of(i)), [0, 0, 1, 1, 2, 2]);
        assert_eq!([0.0, 30.0, 60.0, 100.0, 150.0].map(|y| g.section_at(y, 120.0)), [0, 0, 1, 1, 1]);
        assert_eq!(g.section_at(g.height - 120.0, 120.0), 2, "the last one may be too short to get to the top");
        assert_eq!(g.section_at(0.0, 5000.0), 0, "everything shows at once");
    }
    #[test]
    fn emoticons_fill_their_rows() {
        let widths = [60.0, 90.0, 30.0, 200.0, 180.0, 340.0, 40.0, 40.0];
        let g = Grid::new(Set::Kaomoji, [(Section::Group(0), many(8))], |i| widths[i as usize]);
        assert!(g.rows.iter().map(|r| r.cells.len()).eq([3, 1, 1, 1, 2]), "{:?}", g.rows);
        for r in &g.rows[..4] {
            assert!((g.cells[r.cells.end - 1].r.right() - INNER).abs() < 0.01);
        }
        assert!(g.cells[7].r.right() < 200.0, "the last row does not stretch");
        for (c, w) in g.cells.iter().zip(widths) {
            assert!(c.r.w >= w + 10.0);
        }
        for r in &g.rows {
            assert!(r.cells.clone().skip(1).all(|i| (g.cells[i].r.x - g.cells[i - 1].r.right() - GAP).abs() < 0.01));
        }
    }
}
