//! Edits to several files from a language server (spec 016 research R14):
//! a `WorkspaceEdit` becomes per-file text edits; open buffers changed since
//! the request discard the whole result; open buffers are edited (and saved
//! when they were clean), unopened files are read, edited and written only
//! if unchanged; file operations are refused.

use divider_client::HostPlatform;
use divider_client::lsp::encoding::Encoding;
use divider_client::lsp::uri_to_path;
use ropey::Rope;
use serde_json::Value;

use super::sync::offset;

/// One text edit with LSP positions (server encoding).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub start: (u32, u32),
    pub end: (u32, u32),
    pub new_text: String,
}

/// The edits of one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEdits {
    pub path: String,
    pub edits: Vec<TextEdit>,
}

pub const FILE_OPERATIONS: &str = "Divider can't apply file operations from language servers";

fn text_edit(v: &Value) -> Option<TextEdit> {
    let p = |p: &Value| {
        Some((
            p.get("line")?.as_u64()? as u32,
            p.get("character")?.as_u64()? as u32,
        ))
    };
    Some(TextEdit {
        start: p(v.pointer("/range/start")?)?,
        end: p(v.pointer("/range/end")?)?,
        new_text: v.get("newText")?.as_str()?.to_owned(),
    })
}

/// The files of a `WorkspaceEdit` (`changes` or `documentChanges`), merged
/// per path in first-seen order; file operations → `Err`.
pub fn files_of(edit: &Value, platform: HostPlatform) -> Result<Vec<FileEdits>, &'static str> {
    let mut out: Vec<FileEdits> = Vec::new();
    let mut add = |uri: &str, edits: &[Value]| -> Result<(), &'static str> {
        let path = uri_to_path(uri, platform)
            .ok_or("a language server sent an edit outside the host's files")?;
        let edits: Vec<TextEdit> = edits.iter().filter_map(text_edit).collect();
        match out.iter_mut().find(|f| f.path == path) {
            Some(f) => f.edits.extend(edits),
            None => out.push(FileEdits { path, edits }),
        }
        Ok(())
    };
    if let Some(dc) = edit.get("documentChanges").and_then(Value::as_array) {
        for c in dc {
            if c.get("kind").is_some() {
                return Err(FILE_OPERATIONS);
            }
            let uri = c
                .pointer("/textDocument/uri")
                .and_then(Value::as_str)
                .unwrap_or("");
            let edits = c
                .get("edits")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            add(uri, &edits)?;
        }
    } else if let Some(ch) = edit.get("changes").and_then(Value::as_object) {
        for (uri, edits) in ch {
            add(uri, edits.as_array().map(Vec::as_slice).unwrap_or(&[]))?;
        }
    }
    Ok(out)
}

/// An open document as the plan sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenDoc {
    /// Edit batches when the request was sent and now.
    pub revision_at_request: u64,
    pub revision: u64,
    pub modified: bool,
}

/// What to do with each file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Open buffers: apply as one undo step; save after when `save`.
    pub open: Vec<(FileEdits, bool)>,
    /// Files not open: read, edit, write if unchanged.
    pub unopened: Vec<FileEdits>,
}

/// Splits `files` by whether they are open; a buffer changed since the
/// request discards the whole result (`Err(file name)`).
pub fn plan(files: Vec<FileEdits>, open: impl Fn(&str) -> Option<OpenDoc>) -> Result<Plan, String> {
    let mut p = Plan {
        open: Vec::new(),
        unopened: Vec::new(),
    };
    for f in files {
        match open(&f.path) {
            Some(d) if d.revision != d.revision_at_request => {
                return Err(f
                    .path
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(&f.path)
                    .to_owned());
            }
            Some(d) => p.open.push((f, !d.modified)),
            None => p.unopened.push(f),
        }
    }
    Ok(p)
}

/// `edits` applied to `text` (positions converted with this text, applied
/// from the last to the first).
pub fn apply(text: &str, edits: &[TextEdit], enc: Encoding) -> String {
    let mut rope = Rope::from_str(text);
    let mut spans: Vec<(usize, usize, &str)> = edits
        .iter()
        .map(|e| {
            let s = offset(&rope, e.start.0, e.start.1, enc);
            let end = offset(&rope, e.end.0, e.end.1, enc).max(s);
            (s, end, e.new_text.as_str())
        })
        .collect();
    // Stable: edits at the same position keep their order.
    spans.sort_by_key(|(s, e, _)| (*s, *e));
    for (s, e, t) in spans.into_iter().rev() {
        rope.remove(s..e);
        rope.insert(s, t);
    }
    rope.to_string()
}

/// "Renamed foo to bar in 7 files" / "<title>: changed 7 files", plus the
/// skipped ones (≤ 5 names, then "and K more").
pub fn summary(head: &str, changed: usize, skipped: &[String]) -> String {
    let files = if changed == 1 {
        "1 file".to_owned()
    } else {
        format!("{changed} files")
    };
    let mut s = format!("{head} {files}");
    if !skipped.is_empty() {
        let names: Vec<&str> = skipped.iter().take(5).map(String::as_str).collect();
        let mut list = names.join(", ");
        if skipped.len() > 5 {
            list.push_str(&format!(" and {} more", skipped.len() - 5));
        }
        let n = skipped.len();
        let verb = if n == 1 {
            "file changed meanwhile and was"
        } else {
            "files changed meanwhile and were"
        };
        s.push_str(&format!(". {n} {verb} skipped: {list}"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn te(l: u32, c: u32, l2: u32, c2: u32, t: &str) -> Value {
        json!({"range": {"start": {"line": l, "character": c}, "end": {"line": l2, "character": c2}}, "newText": t})
    }

    #[test]
    fn files_changes_and_document_changes() {
        let e =
            json!({"changes": {"file:///p/a.rs": [te(0, 0, 0, 3, "bar")], "file:///p/b.rs": []}});
        let f = files_of(&e, HostPlatform::Unix).unwrap();
        assert_eq!(f.len(), 2);
        assert_eq!(
            f.iter().find(|f| f.path == "/p/a.rs").unwrap().edits[0].new_text,
            "bar"
        );
        let e = json!({"documentChanges": [
            {"textDocument": {"uri": "file:///p/a.rs", "version": 3}, "edits": [te(0, 0, 0, 1, "x")]},
            {"textDocument": {"uri": "file:///p/a.rs", "version": 3}, "edits": [te(1, 0, 1, 1, "y")]}
        ]});
        let f = files_of(&e, HostPlatform::Unix).unwrap();
        assert_eq!((f.len(), f[0].edits.len()), (1, 2));
        let e = json!({"documentChanges": [{"kind": "rename", "oldUri": "file:///a", "newUri": "file:///b"}]});
        assert_eq!(files_of(&e, HostPlatform::Unix), Err(FILE_OPERATIONS));
    }

    #[test]
    fn plan_rules() {
        let f = |p: &str| FileEdits {
            path: p.into(),
            edits: vec![],
        };
        let open = |p: &str| match p {
            "/clean.rs" => Some(OpenDoc {
                revision_at_request: 3,
                revision: 3,
                modified: false,
            }),
            "/dirty.rs" => Some(OpenDoc {
                revision_at_request: 5,
                revision: 5,
                modified: true,
            }),
            "/stale.rs" => Some(OpenDoc {
                revision_at_request: 1,
                revision: 2,
                modified: true,
            }),
            _ => None,
        };
        let p = plan(vec![f("/clean.rs"), f("/dirty.rs"), f("/x.rs")], open).unwrap();
        assert_eq!(
            p.open
                .iter()
                .map(|(f, s)| (f.path.as_str(), *s))
                .collect::<Vec<_>>(),
            [("/clean.rs", true), ("/dirty.rs", false)]
        );
        assert_eq!(p.unopened[0].path, "/x.rs");
        assert_eq!(
            plan(vec![f("/clean.rs"), f("/stale.rs")], open),
            Err("stale.rs".into())
        );
    }

    #[test]
    fn apply_and_summary() {
        let edits: Vec<TextEdit> = [
            te(0, 3, 0, 6, "bar"),
            te(1, 8, 1, 11, "bar"),
            te(0, 0, 0, 0, "// "),
        ]
        .iter()
        .map(|v| text_edit(v).unwrap())
        .collect();
        assert_eq!(
            apply(
                "fn foo() {}\n    let foo2 = foo;\n",
                &edits[..2],
                Encoding::Utf16
            ),
            "fn bar() {}\n    let bar2 = foo;\n"
        );
        assert_eq!(
            apply("fn foo()", &edits[2..], Encoding::Utf16),
            "// fn foo()"
        );
        // UTF-16 columns after an emoji.
        let e = text_edit(&te(0, 3, 0, 4, "Z")).unwrap();
        assert_eq!(apply("😀ab", &[e], Encoding::Utf16), "😀aZ");
        assert_eq!(
            summary("Renamed foo to bar in", 7, &[]),
            "Renamed foo to bar in 7 files"
        );
        let skipped: Vec<String> = (0..7).map(|i| format!("f{i}.rs")).collect();
        assert_eq!(
            summary("Fix: changed", 1, &skipped[..2]),
            "Fix: changed 1 file. 2 files changed meanwhile and were skipped: f0.rs, f1.rs"
        );
        assert!(summary("x", 2, &skipped).ends_with("f4.rs and 2 more"));
    }

    /// SC-007: a 20-file rename (10 open, 10 not, conflicts injected on
    /// random unopened files), 10 times: every file holds the new text or is
    /// reported skipped.
    #[test]
    fn rename_across_twenty_files() {
        let mut seed = 7u64;
        let mut rnd = |n: u64| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        for _ in 0..10 {
            // Host files: (text, etag); open buffers for the first 10.
            let mut host: Vec<(String, u64)> = (0..20)
                .map(|_| ("use foo;\nfoo();\n".to_owned(), 1))
                .collect();
            let mut buffers: Vec<String> = host[..10].iter().map(|(t, _)| t.clone()).collect();
            let files: Vec<FileEdits> = (0..20)
                .map(|i| FileEdits {
                    path: format!("/p/f{i}.rs"),
                    edits: [te(0, 4, 0, 7, "bar"), te(1, 0, 1, 3, "bar")]
                        .iter()
                        .map(|v| text_edit(v).unwrap())
                        .collect(),
                })
                .collect();
            let idx = |p: &str| {
                p.trim_start_matches("/p/f")
                    .trim_end_matches(".rs")
                    .parse::<usize>()
                    .unwrap()
            };
            let p = plan(files, |path| {
                (idx(path) < 10).then_some(OpenDoc {
                    revision_at_request: 0,
                    revision: 0,
                    modified: false,
                })
            })
            .unwrap();
            for (f, save) in &p.open {
                let i = idx(&f.path);
                buffers[i] = apply(&buffers[i], &f.edits, Encoding::Utf16);
                assert!(*save);
                host[i] = (buffers[i].clone(), host[i].1 + 1);
            }
            let mut skipped = Vec::new();
            for f in &p.unopened {
                let i = idx(&f.path);
                let (text, etag) = host[i].clone();
                let new = apply(&text, &f.edits, Encoding::Utf16);
                // An agent writes between the read and the conditional write.
                if rnd(3) == 0 {
                    host[i] = ("agent\n".into(), host[i].1 + 1);
                }
                if host[i].1 == etag {
                    host[i] = (new, etag + 1);
                } else {
                    skipped.push(f.path.clone());
                }
            }
            for (i, (text, _)) in host.iter().enumerate() {
                let path = format!("/p/f{i}.rs");
                assert!(
                    text == "use bar;\nbar();\n" || (skipped.contains(&path) && text == "agent\n"),
                    "{path}: {text}"
                );
            }
        }
    }
}
