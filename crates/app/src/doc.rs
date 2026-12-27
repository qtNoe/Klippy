//! A long text, broken into lines only where it is looked at. Until then heights are estimates.
use smooth_compose::painter::Shared;
use smooth_compose::{Face, Paragraph};
use std::ops::Range;
use std::rc::Rc;

pub struct Doc {
    text: String,
    blocks: Vec<Block>,
    w: f32,
    size: f32,
    face: Face,
}

struct Block {
    range: Range<usize>,
    h: f32,
    para: Option<Rc<Paragraph>>,
}

/// A block ends at the first line break after this many bytes or lines …
const BYTES: usize = 900;
const LINES: usize = 14;
/// … and at the latest here, even in the middle of a line.
const LONGEST: usize = 3000;

/// Consecutive pieces of the text without the line break they end with.
fn split(text: &str) -> Vec<Range<usize>> {
    let mut out = vec![];
    let (mut start, mut lines) = (0, 0);
    let mut push = |a: usize, b: usize| {
        let mut a = a;
        while b - a > LONGEST {
            let mut cut = a + LONGEST;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            // Rather between two words.
            let at = text[a..cut].rfind(' ').filter(|i| *i > LONGEST / 2).map_or(cut, |i| a + i + 1);
            out.push(a..at);
            a = at;
        }
        out.push(a..b);
    };
    for (i, _) in text.match_indices('\n') {
        lines += 1;
        if i - start >= BYTES || lines >= LINES {
            push(start, i);
            (start, lines) = (i + 1, 0);
        }
    }
    push(start, text.len());
    out
}

impl Doc {
    pub fn new(text: &str, code: bool, w: f32) -> Doc {
        // Tabs would otherwise jump to stops far apart.
        let text = text.trim_end().replace("\r\n", "\n").replace('\t', "    ");
        let (size, face) = if code { (12.0, Face::Mono) } else { (13.0, Face::Text) };
        let (line, column) = if code { (14.1, 7.03) } else { (17.3, 6.4) };
        let guess = |r: &Range<usize>| text[r.clone()].split('\n').map(|l| (l.len() as f32 * column / w).ceil().max(1.0) * line).sum();
        let blocks = split(&text).into_iter().map(|range| Block { h: guess(&range), range, para: None }).collect();
        Doc { text, blocks, w, size, face }
    }
    pub fn height(&self) -> f32 {
        self.blocks.iter().map(|b| b.h).sum()
    }
    pub fn lines(&self) -> usize {
        self.text.split('\n').count()
    }
    /// Break what lies between two heights into lines, and forget the rest.
    pub fn look(&mut self, fonts: &Shared, from: f32, to: f32) {
        let mut y = 0.0;
        for b in &mut self.blocks {
            if y + b.h < from || y > to {
                b.para = None;
            } else if b.para.is_none() {
                if let Some(p) = fonts.paragraph(&self.text[b.range.clone()], self.size, 400, self.face, self.w) {
                    // Whole pixels at every scale Windows offers, so the blocks stand still while scrolling.
                    b.h = (p.height / 4.0).ceil() * 4.0;
                    if b.range.end == self.text.len() || self.text.as_bytes()[b.range.end] == b'\n' {
                        b.h = b.h.min(p.height.ceil());
                    }
                    b.para = Some(Rc::new(p));
                }
            }
            y += b.h;
        }
    }
    /// The blocks that are broken into lines: number, top, height, text.
    pub fn shown(&self) -> impl Iterator<Item = (u32, f32, f32, Rc<Paragraph>)> + use<'_> {
        let mut y = 0.0;
        self.blocks.iter().enumerate().filter_map(move |(i, b)| {
            let top = y;
            y += b.h;
            b.para.clone().map(|p| (i as u32, top, b.h, p))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whole(text: &str) -> Vec<Range<usize>> {
        let r = split(text);
        assert_eq!((r[0].start, r.last().unwrap().end), (0, text.len()));
        for w in r.windows(2) {
            let gap = &text[w[0].end..w[1].start];
            assert!(gap == "\n" || gap.is_empty(), "nothing is lost");
        }
        r
    }
    #[test]
    fn splitting_loses_nothing() {
        assert_eq!(whole("").len(), 1);
        assert_eq!(whole("one\ntwo").len(), 1);
        assert_eq!(whole(&"line\n".repeat(140)).len(), 11);
        let long = "ü".repeat(20_000);
        assert!(whole(&long).iter().all(|r| r.len() <= LONGEST));
        let words = "word ".repeat(5_000);
        assert!(whole(&words).iter().all(|r| r.len() <= LONGEST && words[r.clone()].starts_with("word")));
        whole(&"\n".repeat(1000));
    }
    #[test]
    fn only_what_is_seen_is_broken_into_lines() {
        let fonts = Shared::new().unwrap();
        let mut d = Doc::new(&"The quick brown fox jumps over the lazy dog.\n".repeat(100_000), false, 340.0);
        let guess = d.height();
        d.look(&fonts, 0.0, 400.0);
        assert!(d.shown().count() <= 4);
        assert!((d.height() - guess).abs() < guess * 0.05);
        d.look(&fonts, 1e6, 1e6 + 400.0);
        let shown: Vec<_> = d.shown().collect();
        assert!(shown.len() <= 4 && shown[0].1 < 1e6 && shown.last().unwrap().1 + shown.last().unwrap().2 >= 1e6 + 300.0);
        assert_eq!(d.lines(), 100_000);
    }
}
