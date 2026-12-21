//! The text in the search box: caret, selection and editing keys.

#[derive(Default)]
pub struct Edit {
    pub text: Vec<u16>,
    pub caret: usize,
    /// The other end of the selection; equal to `caret` when nothing is selected.
    pub anchor: usize,
}

const MAX: usize = 512;

fn low_surrogate(c: u16) -> bool {
    (0xDC00..0xE000).contains(&c)
}

impl Edit {
    pub fn string(&self) -> String {
        String::from_utf16_lossy(&self.text)
    }
    pub fn selection(&self) -> std::ops::Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }
    pub fn selected(&self) -> String {
        String::from_utf16_lossy(&self.text[self.selection()])
    }
    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
    }
    pub fn clear(&mut self) {
        *self = Edit::default();
    }

    pub fn insert(&mut self, s: &[u16]) {
        let sel = self.selection();
        let clean = s.iter().map(|c| if matches!(c, 9 | 10 | 13) { 32 } else { *c }).filter(|c| *c >= 32 && *c != 127);
        let mut new: Vec<u16> = clean.collect();
        new.truncate(MAX.saturating_sub(self.text.len() - sel.len()));
        let at = sel.start + new.len();
        self.text.splice(sel, new);
        self.caret = at;
        self.anchor = at;
    }

    fn step(&self, from: usize, right: bool, word: bool) -> usize {
        let t = &self.text;
        let space = |i: usize| t[i] == 32;
        let mut i = from;
        if word && right {
            while i < t.len() && !space(i) {
                i += 1;
            }
            while i < t.len() && space(i) {
                i += 1;
            }
        } else if word {
            while i > 0 && space(i - 1) {
                i -= 1;
            }
            while i > 0 && !space(i - 1) {
                i -= 1;
            }
        } else if right {
            i = (i + 1).min(t.len());
            if i < t.len() && low_surrogate(t[i]) {
                i += 1;
            }
        } else {
            i = i.saturating_sub(1);
            if i > 0 && low_surrogate(t[i]) {
                i -= 1;
            }
        }
        i
    }

    pub fn move_to(&mut self, at: usize, extend: bool) {
        self.caret = at.min(self.text.len());
        if !extend {
            self.anchor = self.caret;
        }
    }

    pub fn arrow(&mut self, right: bool, word: bool, extend: bool) {
        let sel = self.selection();
        let at = if !extend && !word && !sel.is_empty() {
            if right { sel.end } else { sel.start }
        } else {
            self.step(self.caret, right, word)
        };
        self.move_to(at, extend);
    }

    /// Backspace or Delete; `word` removes a whole word.
    pub fn delete(&mut self, forward: bool, word: bool) {
        if self.selection().is_empty() {
            self.anchor = self.step(self.caret, forward, word);
        }
        self.insert(&[]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }
    #[test]
    fn editing() {
        let mut e = Edit::default();
        e.insert(&u("hello big world"));
        e.delete(false, true);
        assert_eq!(e.string(), "hello big ");
        e.arrow(false, true, true);
        assert_eq!(e.selected(), "big ");
        e.insert(&u("😀"));
        assert_eq!(e.string(), "hello 😀");
        e.delete(false, false);
        assert_eq!(e.string(), "hello ");
        e.move_to(0, false);
        e.delete(true, false);
        assert_eq!(e.string(), "ello ");
        e.select_all();
        e.insert(&u("a\r\nb"));
        assert_eq!(e.string(), "a  b");
        e.insert(&vec![65; 9999]);
        assert_eq!(e.text.len(), MAX);
        e.select_all();
        e.delete(true, false);
        e.delete(false, true);
        e.arrow(false, false, false);
        e.arrow(true, true, false);
        assert_eq!((e.text.len(), e.caret), (0, 0));
    }
}
