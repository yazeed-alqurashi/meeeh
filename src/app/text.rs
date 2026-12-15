//! Single-line text field state (drawn by the view). Contents are wiped on drop.

use crate::util::{zeroize, zeroize_u16, Secret};

pub struct TextField {
    pub buf: Vec<u16>,
    pub caret: usize,
    /// Whole text selected (typing replaces it).
    pub all: bool,
    /// Shown as bullets.
    pub masked: bool,
    pub label: &'static str,
    pub placeholder: &'static str,
    pub max: usize,
}

impl Drop for TextField {
    fn drop(&mut self) {
        zeroize_u16(&mut self.buf);
    }
}

fn is_low(u: u16) -> bool {
    (0xDC00..0xE000).contains(&u)
}

impl TextField {
    pub fn new(label: &'static str, masked: bool) -> Self {
        Self { buf: Vec::with_capacity(256), caret: 0, all: false, masked, label, placeholder: "", max: 256 }
    }
    pub fn placeholder(mut self, p: &'static str) -> Self {
        self.placeholder = p;
        self
    }
    pub fn with_text(mut self, s: &str) -> Self {
        self.set(s);
        self
    }
    pub fn set(&mut self, s: &str) {
        zeroize_u16(&mut self.buf);
        self.buf = s.encode_utf16().take(self.max).collect();
        self.caret = self.buf.len();
        self.all = false;
    }
    pub fn clear(&mut self) {
        zeroize_u16(&mut self.buf);
        self.buf.clear();
        self.caret = 0;
        self.all = false;
    }
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
    pub fn text(&self) -> String {
        String::from_utf16_lossy(&self.buf)
    }
    /// The contents as UTF-8 in wiped-on-drop memory.
    pub fn secret(&self) -> Secret {
        let mut s = String::from_utf16_lossy(&self.buf);
        let out = Secret::new(s.as_bytes().to_vec());
        // SAFETY: zeroing the bytes of a String we own and drop immediately.
        unsafe { zeroize(s.as_bytes_mut()) };
        out
    }
    /// Text to draw (bullets when masked).
    pub fn display(&self) -> Vec<u16> {
        if self.masked {
            vec![0x2022; self.buf.iter().filter(|&&u| !is_low(u)).count()]
        } else {
            self.buf.clone()
        }
    }
    /// Caret index in display units.
    pub fn display_caret(&self) -> usize {
        if self.masked {
            self.buf[..self.caret].iter().filter(|&&u| !is_low(u)).count()
        } else {
            self.caret
        }
    }
    fn take_selection(&mut self) {
        if self.all {
            self.clear();
        }
    }
    pub fn insert_units(&mut self, units: &[u16]) {
        self.take_selection();
        for &u in units {
            if self.buf.len() >= self.max {
                break;
            }
            if u < 0x20 || u == 0x7F {
                continue;
            }
            self.buf.insert(self.caret, u);
            self.caret += 1;
        }
    }
    pub fn backspace(&mut self) {
        if self.all {
            return self.clear();
        }
        if self.caret > 0 {
            // never split a surrogate pair
            let mut start = self.caret - 1;
            if start > 0 && is_low(self.buf[start]) {
                start -= 1;
            }
            for u in &mut self.buf[start..self.caret] {
                *u = 0;
            }
            self.buf.drain(start..self.caret);
            self.caret = start;
        }
    }
    pub fn delete(&mut self) {
        if self.all {
            return self.clear();
        }
        if self.caret < self.buf.len() {
            let end = if self.caret + 1 < self.buf.len() && is_low(self.buf[self.caret + 1]) { self.caret + 2 } else { self.caret + 1 };
            for u in &mut self.buf[self.caret..end] {
                *u = 0;
            }
            self.buf.drain(self.caret..end);
        }
    }
    pub fn left(&mut self) {
        self.all = false;
        if self.caret > 0 {
            self.caret -= 1;
            if self.caret > 0 && is_low(self.buf[self.caret]) {
                self.caret -= 1;
            }
        }
    }
    pub fn right(&mut self) {
        self.all = false;
        if self.caret < self.buf.len() {
            self.caret += 1;
            if self.caret < self.buf.len() && is_low(self.buf[self.caret]) {
                self.caret += 1;
            }
        }
    }
    pub fn home(&mut self) {
        self.all = false;
        self.caret = 0;
    }
    pub fn end(&mut self) {
        self.all = false;
        self.caret = self.buf.len();
    }
    pub fn select_all(&mut self) {
        self.all = !self.buf.is_empty();
        self.caret = self.buf.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editing() {
        let mut t = TextField::new("x", true);
        t.insert_units(&"ab\u{1F600}c".encode_utf16().collect::<Vec<_>>());
        assert_eq!(t.display().len(), 4, "emoji counts as one bullet");
        t.left();
        t.backspace(); // removes the emoji (both units)
        assert_eq!(t.text(), "abc");
        t.select_all();
        t.insert_units(&[b'z' as u16]);
        assert_eq!(t.text(), "z");
        assert_eq!(t.secret().bytes(), b"z");
        t.insert_units(&[0x0A, 0x09]);
        assert_eq!(t.text(), "z", "control characters are ignored");
    }
}
