//! Which rows there are and where. Lengths are DIPs from the top of the content.
use crate::view::{HEAD, ROW};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Pinned,
    Recent,
    /// The answer to a query, the best first, pinned or not.
    Found,
}

/// The items to show, as indices into the history: pinned ones first, then the others.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct List {
    pub order: Vec<u32>,
    pinned: usize,
    ranked: bool,
}

impl List {
    pub fn new(found: Vec<u32>, is_pinned: impl Fn(u32) -> bool) -> List {
        let (mut order, rest): (Vec<u32>, Vec<u32>) = found.into_iter().partition(|i| is_pinned(*i));
        let pinned = order.len();
        order.extend(rest);
        List { order, pinned, ranked: false }
    }
    pub fn ranked(order: Vec<u32>) -> List {
        List { order, pinned: 0, ranked: true }
    }
    pub fn len(&self) -> usize {
        self.order.len()
    }
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }
    /// The first one that is not pinned, else the first.
    pub fn newest(&self) -> usize {
        if self.pinned < self.len() { self.pinned } else { 0 }
    }
    /// The headings, each with its place and how many rows follow.
    pub fn heads(&self) -> impl Iterator<Item = (Section, f32, usize)> {
        let recent = self.len() - self.pinned;
        let first = (self.pinned > 0).then_some((Section::Pinned, 0.0, self.pinned));
        let second = (recent > 0).then(|| (if self.ranked { Section::Found } else { Section::Recent }, self.y(self.pinned) - HEAD, recent));
        first.into_iter().chain(second)
    }
    /// The top of row `i`.
    pub fn y(&self, i: usize) -> f32 {
        let heads = (self.pinned > 0) as usize + (i >= self.pinned) as usize;
        heads as f32 * HEAD + i as f32 * ROW
    }
    pub fn height(&self) -> f32 {
        if self.is_empty() { 0.0 } else { self.y(self.len() - 1) + ROW }
    }
    /// The rows that show between two heights.
    pub fn rows(&self, from: f32, to: f32) -> std::ops::Range<usize> {
        let first = self.first_below(from);
        let mut end = first;
        while end < self.len() && self.y(end) < to {
            end += 1;
        }
        first..end
    }
    /// The first row whose lower edge is below `y`.
    fn first_below(&self, y: f32) -> usize {
        // Two headings at most, so the guess is never far off.
        let mut i = ((y / ROW) as usize).saturating_sub(2).min(self.len());
        while i < self.len() && self.y(i) + ROW <= y {
            i += 1;
        }
        i
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(pinned: u32, all: u32) -> List {
        List::new((0..all).rev().collect(), |i| i < pinned)
    }

    #[test]
    fn sections() {
        let l = list(2, 5);
        assert_eq!(l.order, [1, 0, 4, 3, 2]);
        assert_eq!(l.heads().collect::<Vec<_>>(), [(Section::Pinned, 0.0, 2), (Section::Recent, HEAD + 2.0 * ROW, 3)]);
        assert_eq!((l.y(0), l.y(2), l.height()), (HEAD, 2.0 * HEAD + 2.0 * ROW, 2.0 * HEAD + 5.0 * ROW));
        assert_eq!(l.newest(), 2);
        assert_eq!(list(0, 3).heads().collect::<Vec<_>>(), [(Section::Recent, 0.0, 3)]);
        assert_eq!(list(3, 3).heads().count(), 1);
        assert_eq!((list(3, 3).newest(), list(0, 0).heads().count(), list(0, 0).height()), (0, 0, 0.0));
    }
    #[test]
    fn all_that_shows_and_nothing_else() {
        for l in [list(0, 1000), list(3, 1000), list(7, 7), list(0, 0), list(1, 2)] {
            for step in 0..400 {
                let y = step as f32 * 137.0;
                let all: Vec<_> = (0..l.len()).filter(|i| l.y(*i) + ROW > y && l.y(*i) < y + 380.0).collect();
                assert_eq!(l.rows(y, y + 380.0).collect::<Vec<_>>(), all, "{y}");
            }
        }
    }
}
