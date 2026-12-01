//! Small reusable UI state types: a Unicode-aware single-line text input and
//! a scrollable list cursor. Pure state, unit-tested without a terminal.
use ratatui::text::Span;

/// Single-line text input. The cursor is a char index; display widths come
/// from Ratatui's Unicode width handling (wide CJK characters count 2).
#[derive(Debug, Clone, Default)]
pub struct TextInput {
    text: String,
    cursor: usize,
    /// Characters were refused because the input is full.
    truncated: bool,
}
/// Longest text an input accepts (the launch-settings limit per value).
pub const MAX_INPUT: usize = 16 * 1024;
impl TextInput {
    pub fn with(text: &str) -> Self {
        Self {
            cursor: text.chars().count(),
            text: text.into(),
            truncated: false,
        }
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    /// Some typed or pasted characters did not fit.
    pub fn truncated(&self) -> bool {
        self.truncated
    }
    fn byte(&self, chars: usize) -> usize {
        self.text
            .char_indices()
            .nth(chars)
            .map_or(self.text.len(), |(i, _)| i)
    }
    pub fn insert(&mut self, c: char) {
        if c.is_control() {
            return;
        }
        if self.text.len() + c.len_utf8() > MAX_INPUT {
            self.truncated = true;
            return;
        }
        let at = self.byte(self.cursor);
        self.text.insert(at, c);
        self.cursor += 1;
    }
    pub fn paste(&mut self, s: &str) {
        for c in s.chars().filter(|c| !c.is_control()) {
            self.insert(c);
        }
    }
    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            let at = self.byte(self.cursor);
            self.text.remove(at);
        }
    }
    pub fn delete(&mut self) {
        if self.cursor < self.text.chars().count() {
            let at = self.byte(self.cursor);
            self.text.remove(at);
        }
    }
    pub fn left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }
    pub fn right(&mut self) {
        self.cursor = (self.cursor + 1).min(self.text.chars().count());
    }
    pub fn home(&mut self) {
        self.cursor = 0;
    }
    pub fn end(&mut self) {
        self.cursor = self.text.chars().count();
    }
    /// Visible slice and cursor column for a field `width` cells wide.
    pub fn view(&self, width: usize) -> (String, u16) {
        let before = &self.text[..self.byte(self.cursor)];
        let mut skip = 0;
        while Span::raw(&before[self.byte_of(before, skip)..]).width() >= width.max(1) {
            skip += 1;
        }
        let start = self.byte_of(&self.text, skip);
        let shown: String = {
            let mut out = String::new();
            for c in self.text[start..].chars() {
                if Span::raw(format!("{out}{c}")).width() > width {
                    break;
                }
                out.push(c);
            }
            out
        };
        let col = Span::raw(&before[self.byte_of(before, skip)..]).width();
        (shown, u16::try_from(col).unwrap_or(u16::MAX))
    }
    fn byte_of(&self, s: &str, chars: usize) -> usize {
        s.char_indices().nth(chars).map_or(s.len(), |(i, _)| i)
    }
}

/// Cursor and scroll offset of a list of `len` rows shown in `height` rows.
#[derive(Debug, Clone, Copy, Default)]
pub struct ListNav {
    pub selected: usize,
    pub offset: usize,
}
impl ListNav {
    pub fn clamp(&mut self, len: usize) {
        if len == 0 {
            self.selected = 0;
            self.offset = 0;
        } else if self.selected >= len {
            self.selected = len - 1;
        }
    }
    pub fn up(&mut self, len: usize) {
        self.selected = self.selected.saturating_sub(1);
        self.clamp(len);
    }
    pub fn down(&mut self, len: usize) {
        self.selected = (self.selected + 1).min(len.saturating_sub(1));
    }
    pub fn page_up(&mut self, len: usize, height: usize) {
        self.selected = self.selected.saturating_sub(height.max(1));
        self.clamp(len);
    }
    pub fn page_down(&mut self, len: usize, height: usize) {
        self.selected = (self.selected + height.max(1)).min(len.saturating_sub(1));
    }
    pub fn home(&mut self) {
        self.selected = 0;
    }
    pub fn end(&mut self, len: usize) {
        self.selected = len.saturating_sub(1);
    }
    /// Adjust the offset so the selection is visible; returns the offset.
    pub fn scroll(&mut self, height: usize) -> usize {
        let h = height.max(1);
        if self.selected < self.offset {
            self.offset = self.selected;
        } else if self.selected >= self.offset + h {
            self.offset = self.selected + 1 - h;
        }
        self.offset
    }
    /// Select the row under a mouse click at `row` (relative to the list top).
    pub fn click(&mut self, row: usize, len: usize) -> bool {
        let target = self.offset + row;
        if target < len {
            self.selected = target;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_input_editing_and_width() {
        let mut t = TextInput::default();
        for c in "世界ab".chars() {
            t.insert(c);
        }
        t.insert('\u{1b}');
        assert_eq!(t.text(), "世界ab", "control characters are never inserted");
        t.left();
        t.left();
        t.backspace();
        assert_eq!(t.text(), "世ab");
        t.home();
        t.delete();
        assert_eq!(t.text(), "ab");
        let mut wide = TextInput::with("世界世界世界");
        let (shown, col) = wide.view(5);
        assert!(Span::raw(shown.as_str()).width() <= 5);
        assert!(col <= 5);
        wide.home();
        assert_eq!(wide.view(5).1, 0);
        t.paste("x\ny");
        assert_eq!(t.text(), "xyab");
    }
    #[test]
    fn list_navigation_scrolls_and_clicks() {
        let mut n = ListNav::default();
        n.end(50);
        assert_eq!((n.selected, n.scroll(10)), (49, 40));
        n.page_up(50, 10);
        assert_eq!(n.selected, 39);
        assert_eq!(n.scroll(10), 39);
        n.home();
        assert_eq!(n.scroll(10), 0);
        assert!(n.click(3, 50) && n.selected == 3);
        assert!(!n.click(60, 50));
        n.clamp(0);
        assert_eq!(n.selected, 0);
        n.down(0);
        assert_eq!(n.selected, 0);
    }
}
