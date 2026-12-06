//! Document sync with a language server (spec 016 research R4, R12): edit
//! batches from the editor become `didChange` content changes, with ranges
//! on the text as last sent and columns in the server's position encoding.

use divider_client::lsp::encoding::Encoding;
use ropey::{LineType, Rope};
use serde_json::{Value, json};

/// One edit as the editor reports it: byte offsets into the text before
/// it (`start..old_end`) and after it (`start..new_end`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edit {
    pub start: usize,
    pub old_end: usize,
    pub new_end: usize,
}

/// The server's view of one document.
pub struct DocSync {
    /// The text as last sent.
    pub sent: Rope,
    pub encoding: Encoding,
    /// The server takes only whole texts (`TextDocumentSyncKind::Full`).
    pub full_only: bool,
    /// The next change must be the whole text (`documentTaken`, reload).
    pub needs_full: bool,
}

/// An LSP position of byte `b` in `rope`.
pub fn position(rope: &Rope, b: usize, enc: Encoding) -> Value {
    let line = rope.byte_to_line_idx(b, LineType::LF);
    let start = rope.line_to_byte_idx(line, LineType::LF);
    let character = match enc {
        Encoding::Utf8 => b - start,
        Encoding::Utf16 => rope.byte_to_utf16_idx(b) - rope.byte_to_utf16_idx(start),
        Encoding::Utf32 => rope.byte_to_char_idx(b) - rope.byte_to_char_idx(start),
    };
    json!({"line": line, "character": character})
}

/// The byte offset of LSP position `(line, character)` in `rope`, clamped
/// to the line's end (and to a character start).
pub fn offset(rope: &Rope, line: u32, character: u32, enc: Encoding) -> usize {
    let lines = rope.len_lines(LineType::LF);
    let line = (line as usize).min(lines.saturating_sub(1));
    let start = rope.line_to_byte_idx(line, LineType::LF);
    let text = rope.line(line, LineType::LF).to_string();
    let text = text.strip_suffix('\n').unwrap_or(&text);
    let col = divider_client::lsp::encoding::from_lsp(text, character, enc);
    start + text.char_indices().nth(col).map_or(text.len(), |(i, _)| i)
}

fn full(text: &Rope) -> Value {
    json!({"text": text.to_string()})
}

impl DocSync {
    pub fn new(text: &str, encoding: Encoding, full_only: bool) -> DocSync {
        DocSync {
            sent: Rope::from_str(text),
            encoding,
            full_only,
            needs_full: false,
        }
    }

    /// Content changes for one edit batch; `edits` pair each edit with the
    /// text after it (as the editor's edits event does). `sent` follows.
    pub fn changes(&mut self, edits: &[(Edit, &Rope)]) -> Vec<Value> {
        let Some((_, last)) = edits.last() else {
            return Vec::new();
        };
        if self.full_only || self.needs_full {
            self.needs_full = false;
            self.sent = (*last).clone();
            return vec![full(&self.sent)];
        }
        let mut out = Vec::with_capacity(edits.len());
        for (e, after) in edits {
            let valid = e.start <= e.old_end
                && e.old_end <= self.sent.len()
                && e.start <= e.new_end
                && e.new_end <= after.len();
            if !valid {
                // Out of step: the whole text puts the server right.
                self.sent = (*last).clone();
                return vec![full(&self.sent)];
            }
            let range = json!({
                "start": position(&self.sent, e.start, self.encoding),
                "end": position(&self.sent, e.old_end, self.encoding),
            });
            let text = after.slice(e.start..e.new_end).to_string();
            self.sent.remove(e.start..e.old_end);
            self.sent.insert(e.start, &text);
            out.push(json!({"range": range, "text": text}));
        }
        out
    }

    /// A whole-text change (after `documentTaken`, a reload, a restart).
    pub fn replace_all(&mut self, text: &Rope) -> Vec<Value> {
        self.needs_full = false;
        self.sent = text.clone();
        vec![full(text)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Applies `(start, old_end, new text)` to `text`, returning the edit.
    fn edit(text: &mut String, start: usize, old_end: usize, new: &str) -> (Edit, Rope) {
        text.replace_range(start..old_end, new);
        (
            Edit {
                start,
                old_end,
                new_end: start + new.len(),
            },
            Rope::from_str(text),
        )
    }

    fn apply(original: &str, changes: &[Value], enc: Encoding) -> String {
        let mut rope = Rope::from_str(original);
        for c in changes {
            let Some(r) = c.get("range") else {
                rope = Rope::from_str(c["text"].as_str().unwrap());
                continue;
            };
            let pos = |p: &Value| {
                offset(
                    &rope,
                    p["line"].as_u64().unwrap() as u32,
                    p["character"].as_u64().unwrap() as u32,
                    enc,
                )
            };
            let (s, e) = (pos(&r["start"]), pos(&r["end"]));
            rope.remove(s..e);
            rope.insert(s, c["text"].as_str().unwrap());
        }
        rope.to_string()
    }

    #[test]
    fn single_and_multi_cursor_batches_in_each_encoding() {
        let original = "fn 😀(é: 中) {\n    let a = 1;\n}\n";
        for enc in [Encoding::Utf8, Encoding::Utf16, Encoding::Utf32] {
            let mut text = original.to_owned();
            let mut sync = DocSync::new(&text, enc, false);
            // Two cursors: insert after the emoji line's `{` and on line 2.
            let a = edit(
                &mut text,
                original.find('{').unwrap() + 1,
                original.find('{').unwrap() + 1,
                " //x",
            );
            let second = text.find("let").unwrap();
            let b = edit(&mut text, second, second + 3, "const");
            let batch = [(a.0, &a.1), (b.0, &b.1)];
            let changes = sync.changes(&batch);
            assert_eq!(changes.len(), 2);
            assert_eq!(apply(original, &changes, enc), text, "{enc:?}");
            assert_eq!(sync.sent.to_string(), text);
            // A delete across lines.
            let before = text.clone();
            let s = text.find('é').unwrap();
            let e = text.find("const").unwrap();
            let c = edit(&mut text, s, e, "");
            let changes = sync.changes(&[(c.0, &c.1)]);
            assert_eq!(apply(&before, &changes, enc), text, "{enc:?}");
        }
        let mut text = "a😀b".to_owned();
        let mut sync = DocSync::new(&text, Encoding::Utf16, false);
        let e = edit(&mut text, 5, 6, "c");
        let ch = sync.changes(&[(e.0, &e.1)]);
        assert_eq!(
            ch[0]["range"]["start"],
            json!({"line": 0, "character": 3}),
            "😀 is 2 UTF-16 units"
        );
    }

    #[test]
    fn full_text_cases() {
        let mut text = "one\ntwo\n".to_owned();
        let mut sync = DocSync::new(&text, Encoding::Utf16, true);
        let e = edit(&mut text, 0, 3, "uno");
        assert_eq!(
            sync.changes(&[(e.0, &e.1)]),
            [json!({"text": "uno\ntwo\n"})]
        );
        let mut sync = DocSync::new(&text, Encoding::Utf16, false);
        sync.needs_full = true;
        let e = edit(&mut text, 0, 0, "x");
        assert_eq!(
            sync.changes(&[(e.0, &e.1)]),
            [json!({"text": "xuno\ntwo\n"})]
        );
        assert!(!sync.needs_full);
        // A whole-text replace.
        let all = Rope::from_str("new");
        assert_eq!(sync.replace_all(&all), [json!({"text": "new"})]);
        // Edits out of step with `sent` fall back to the whole text.
        let e = Edit {
            start: 10,
            old_end: 99,
            new_end: 10,
        };
        assert_eq!(sync.changes(&[(e, &all)]), [json!({"text": "new"})]);
    }

    #[test]
    fn offsets_clamp() {
        let r = Rope::from_str("ab😀\nx");
        assert_eq!(offset(&r, 0, 99, Encoding::Utf16), 6);
        assert_eq!(
            offset(&r, 0, 3, Encoding::Utf16),
            2,
            "inside the pair: its start"
        );
        assert_eq!(offset(&r, 9, 0, Encoding::Utf16), 7, "past the last line");
        assert_eq!(
            position(&r, 7, Encoding::Utf8),
            json!({"line": 1, "character": 0})
        );
    }
}
