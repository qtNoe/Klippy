//! The text in a one-line field: caret, selection, words. Positions are byte offsets on character borders.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edit {
    text: String,
    caret: usize,
    /// The other end of the selection.
    anchor: usize,
    /// What an input method has not committed yet; shown at the caret.
    pub composing: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Left,
    Right,
    WordLeft,
    WordRight,
    Home,
    End,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Edit {
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.composing.is_empty()
    }
    pub fn caret(&self) -> usize {
        self.caret
    }
    pub fn selection(&self) -> std::ops::Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }
    pub fn selected(&self) -> &str {
        &self.text[self.selection()]
    }
    /// Nothing selected and nothing to the right of the caret.
    pub fn at_end(&self) -> bool {
        self.selection().is_empty() && self.caret == self.text.len()
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    fn char_left(&self, from: usize) -> usize {
        self.text[..from].char_indices().next_back().map_or(0, |(i, _)| i)
    }
    fn char_right(&self, from: usize) -> usize {
        self.text[from..].chars().next().map_or(from, |c| from + c.len_utf8())
    }
    /// The beginning of the word before `from`.
    fn word_left(&self, from: usize) -> usize {
        let mut chars = self.text[..from].char_indices().rev().skip_while(|(_, c)| !is_word(*c)).peekable();
        let mut at = 0;
        while let Some((i, _)) = chars.next_if(|(_, c)| is_word(*c)) {
            at = i;
        }
        at
    }
    /// The beginning of the word after the one at `from`.
    fn word_right(&self, from: usize) -> usize {
        let rest = &self.text[from..];
        let mut chars = rest.char_indices().skip_while(|(_, c)| is_word(*c)).skip_while(|(_, c)| !is_word(*c));
        chars.next().map_or(self.text.len(), |(i, _)| from + i)
    }
    pub fn go(&mut self, step: Step, extend: bool) {
        let sel = self.selection();
        // Without Shift an arrow leaves a selection at the side it points to.
        let to = match step {
            Step::Left if !extend && !sel.is_empty() => sel.start,
            Step::Right if !extend && !sel.is_empty() => sel.end,
            Step::Left => self.char_left(self.caret),
            Step::Right => self.char_right(self.caret),
            Step::WordLeft => self.word_left(self.caret),
            Step::WordRight => self.word_right(self.caret),
            Step::Home => 0,
            Step::End => self.text.len(),
        };
        self.place(to, extend);
    }
    /// Put the caret at a byte offset, e.g. where the mouse is.
    pub fn place(&mut self, at: usize, extend: bool) {
        self.caret = (0..=at.min(self.text.len())).rev().find(|i| self.text.is_char_boundary(*i)).unwrap_or(0);
        if !extend {
            self.anchor = self.caret;
        }
    }
    pub fn select_all(&mut self) {
        (self.anchor, self.caret) = (0, self.text.len());
    }
    pub fn select_word(&mut self, at: usize) {
        self.place(at, false);
        let left = self.text[..self.caret].char_indices().rev().take_while(|(_, c)| is_word(*c)).last().map_or(self.caret, |(i, _)| i);
        let right = self.text[self.caret..].char_indices().find(|(_, c)| !is_word(*c)).map_or(self.text.len(), |(i, _)| self.caret + i);
        (self.anchor, self.caret) = (left, right);
    }
    /// Type or paste over the selection. Line breaks and tabs become spaces, other control characters go.
    pub fn insert(&mut self, s: &str) {
        let clean: String = s.trim_end_matches(['\r', '\n']).replace("\r\n", " ").chars().map(|c| if matches!(c, '\n' | '\r' | '\t') { ' ' } else { c }).filter(|c| !c.is_control()).collect();
        let sel = self.selection();
        self.text.replace_range(sel.clone(), &clean);
        self.place(sel.start + clean.len(), false);
    }
    /// Remove the selection, or what lies between the caret and where `step` leads. Says whether anything went.
    pub fn delete(&mut self, step: Step) -> bool {
        if self.selection().is_empty() {
            self.go(step, true);
        }
        let sel = self.selection();
        self.text.replace_range(sel.clone(), "");
        self.place(sel.start, false);
        !sel.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(s: &str) -> Edit {
        let mut e = Edit::default();
        e.insert(s);
        e
    }

    #[test]
    fn typing_replaces_the_selection() {
        let mut e = edit("hello");
        assert!(e.at_end());
        e.select_all();
        assert_eq!(e.selected(), "hello");
        e.insert("é🎉");
        assert_eq!((e.text(), e.caret()), ("é🎉", 6));
    }
    #[test]
    fn steps_never_split_a_character() {
        let mut e = edit("a🎉ü");
        for want in [5, 1, 0, 0] {
            e.go(Step::Left, false);
            assert_eq!(e.caret(), want);
        }
        for want in [1, 5, 7, 7] {
            e.go(Step::Right, false);
            assert_eq!(e.caret(), want);
        }
        e.place(3, false);
        assert_eq!(e.caret(), 1, "inside the emoji means before it");
        assert!(e.delete(Step::Right));
        assert_eq!(e.text(), "aü");
    }
    #[test]
    fn words() {
        let mut e = edit("cargo run --release  now");
        let mut stops = vec![];
        while e.caret() > 0 {
            e.go(Step::WordLeft, false);
            stops.push(e.caret());
        }
        assert_eq!(stops, [21, 12, 6, 0]);
        e.go(Step::WordRight, false);
        assert_eq!(e.caret(), 6);
        e.go(Step::WordRight, true);
        assert_eq!(e.selected(), "run --");
        e.go(Step::End, false);
        assert!(e.delete(Step::WordLeft));
        assert_eq!(e.text(), "cargo run --release  ");
        e.select_word(8);
        assert_eq!(e.selected(), "run");
        e.select_word(11);
        assert_eq!(e.selected(), "", "between words");
    }
    #[test]
    fn arrows_leave_a_selection_at_their_side() {
        let mut e = edit("abcdef");
        e.place(2, false);
        e.place(5, true);
        let mut f = e.clone();
        e.go(Step::Left, false);
        f.go(Step::Right, false);
        assert_eq!((e.caret(), f.caret()), (2, 5));
        assert!(e.selection().is_empty() && !e.at_end());
    }
    #[test]
    fn pasting_stays_on_one_line() {
        assert_eq!(edit("one\r\ntwo\tthree\u{7}\r\n").text(), "one two three");
    }
    #[test]
    fn nothing_to_delete() {
        let mut e = edit("x");
        assert!(!e.delete(Step::Right));
        assert!(e.delete(Step::Left) && !e.delete(Step::Left) && e.is_empty());
    }
}
