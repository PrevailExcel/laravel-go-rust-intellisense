//! Position helpers: tree-sitter counts bytes, LSP counts UTF-16 units.

use crate::model::Span;

pub struct LineIndex<'a> {
    text: &'a str,
    /// Byte offset of the start of each line.
    starts: Vec<usize>,
}

impl<'a> LineIndex<'a> {
    pub fn new(text: &'a str) -> Self {
        let mut starts = vec![0];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                starts.push(i + 1);
            }
        }
        Self { text, starts }
    }

    pub fn line_of(&self, byte: usize) -> usize {
        match self.starts.binary_search(&byte) {
            Ok(i) => i,
            Err(i) => i - 1,
        }
    }

    pub fn line_text(&self, line: usize) -> &'a str {
        let start = self.starts.get(line).copied().unwrap_or(self.text.len());
        let end = self
            .starts
            .get(line + 1)
            .map(|e| e - 1)
            .unwrap_or(self.text.len());
        let s = &self.text[start..end.max(start)];
        s.strip_suffix('\r').unwrap_or(s)
    }

    /// UTF-16 column of a byte offset.
    pub fn col16(&self, byte: usize) -> u32 {
        let line = self.line_of(byte);
        let start = self.starts[line];
        let byte = byte.min(self.text.len());
        utf16_len(&self.text[start..byte])
    }

    /// A span for bytes `start..end` (clamped to the first line).
    pub fn span(&self, start: usize, end: usize) -> Span {
        let line = self.line_of(start);
        let line_end = self
            .starts
            .get(line + 1)
            .map(|e| e - 1)
            .unwrap_or(self.text.len());
        let end = end.min(line_end).max(start);
        Span {
            line: line as u32,
            start: self.col16(start),
            end: self.col16(end),
        }
    }

    /// Byte offset of an LSP position.
    pub fn offset(&self, line: u32, col16: u32) -> usize {
        let Some(&start) = self.starts.get(line as usize) else {
            return self.text.len();
        };
        let line_text = self.line_text(line as usize);
        let mut units = 0u32;
        for (i, ch) in line_text.char_indices() {
            if units >= col16 {
                return start + i;
            }
            units += ch.len_utf16() as u32;
        }
        start + line_text.len()
    }
}

pub fn utf16_len(s: &str) -> u32 {
    s.chars().map(|c| c.len_utf16() as u32).sum()
}

/// The inside of a quoted literal at bytes `start..end` of `text`:
/// `(content, content_start, content_end)`. Handles "..", `..` and r"..".
pub fn unquote(text: &str, start: usize, end: usize) -> Option<(String, usize, usize)> {
    let raw = text.get(start..end)?;
    let (open, close) = if raw.starts_with('"') && raw.ends_with('"') && raw.len() >= 2 {
        (1, 1)
    } else if raw.starts_with('`') && raw.ends_with('`') && raw.len() >= 2 {
        (1, 1)
    } else if raw.starts_with("r\"") && raw.ends_with('"') && raw.len() >= 3 {
        (2, 1)
    } else {
        return None;
    };
    let inner = &raw[open..raw.len() - close];
    if inner.contains('\n') {
        return None;
    }
    Some((inner.to_string(), start + open, end - close))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_columns_count_surrogates() {
        let t = "a\n\u{1F600}\"x\"";
        let idx = LineIndex::new(t);
        let quote = t.find('"').unwrap();
        assert_eq!(idx.col16(quote), 2);
        assert_eq!(idx.offset(1, 2), quote);
    }

    #[test]
    fn unquote_reads_go_and_rust_literals() {
        let t = r#"x("Users/Show") y(`raw`) z(r"a")"#;
        let s = t.find('"').unwrap();
        let e = t[s + 1..].find('"').unwrap() + s + 2;
        assert_eq!(unquote(t, s, e).unwrap().0, "Users/Show");
    }
}
