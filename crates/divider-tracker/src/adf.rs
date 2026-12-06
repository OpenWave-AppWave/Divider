//! Atlassian Document Format → markdown (research R4): total, never fails;
//! unknown nodes give their children's text; nesting deeper than 64 is
//! dropped.

use std::collections::HashMap;

use serde_json::Value;

const MAX_DEPTH: usize = 64;

/// Markdown of an ADF document (or any node); `media` maps media ids to
/// attachment names.
pub fn to_markdown(doc: &Value, media: &HashMap<String, String>) -> String {
    let r = Renderer { media };
    let out = match doc["type"].as_str() {
        Some("doc") | None => r.blocks(doc["content"].as_array(), 0),
        Some(_) => r.blocks(Some(&vec![doc.clone()]), 0),
    };
    out.trim_end().to_owned()
}

/// Every text of a document, for marker searches.
pub fn plain_text(doc: &Value) -> String {
    let mut out = String::new();
    collect_text(doc, 0, &mut out);
    out
}

fn collect_text(v: &Value, depth: usize, out: &mut String) {
    if depth > MAX_DEPTH {
        return;
    }
    if let Some(t) = v["text"].as_str() {
        out.push_str(t);
    }
    if let Some(children) = v["content"].as_array() {
        for c in children {
            collect_text(c, depth + 1, out);
        }
        out.push('\n');
    }
}

struct Renderer<'a> {
    media: &'a HashMap<String, String>,
}

impl Renderer<'_> {
    /// Block nodes separated by blank lines.
    fn blocks(&self, nodes: Option<&Vec<Value>>, depth: usize) -> String {
        let Some(nodes) = nodes else {
            return String::new();
        };
        if depth > MAX_DEPTH {
            return String::new();
        }
        let parts: Vec<String> = nodes
            .iter()
            .map(|n| self.block(n, depth + 1))
            .filter(|s| !s.trim().is_empty())
            .collect();
        parts.join("\n\n")
    }

    fn block(&self, n: &Value, depth: usize) -> String {
        let content = n["content"].as_array();
        match n["type"].as_str().unwrap_or("") {
            "paragraph" => self.inlines(content, depth),
            "heading" => {
                let level = n["attrs"]["level"].as_u64().unwrap_or(1).clamp(1, 6) as usize;
                format!("{} {}", "#".repeat(level), self.inlines(content, depth))
            }
            "bulletList" => self.list(content, depth, |_| "- ".to_owned()),
            "orderedList" => {
                let start = n["attrs"]["order"].as_u64().unwrap_or(1);
                self.list(content, depth, |i| format!("{}. ", start + i as u64))
            }
            "taskList" => {
                let items: Vec<String> = content
                    .into_iter()
                    .flatten()
                    .map(|item| {
                        if item["type"] == "taskList" {
                            return indent(&self.block(item, depth + 1), "  ");
                        }
                        let mark = if item["attrs"]["state"] == "DONE" {
                            "[x]"
                        } else {
                            "[ ]"
                        };
                        let text = self.inlines(item["content"].as_array(), depth + 1);
                        format!("- {mark} {}", hang(&text, "  "))
                    })
                    .collect();
                items.join("\n")
            }
            "codeBlock" => {
                let text = self.text_of(content);
                let fence = "`".repeat(longest_run(&text, '`').max(2) + 1);
                let lang = n["attrs"]["language"].as_str().unwrap_or("");
                format!("{fence}{lang}\n{text}\n{fence}")
            }
            "blockquote" => indent(&self.blocks(content, depth), "> "),
            "panel" => {
                let label = match n["attrs"]["panelType"].as_str().unwrap_or("info") {
                    "note" => "Note",
                    "warning" => "Warning",
                    "error" => "Error",
                    "success" => "Success",
                    "tip" => "Tip",
                    _ => "Info",
                };
                indent(
                    &format!("**{label}:** {}", self.blocks(content, depth)),
                    "> ",
                )
            }
            "rule" => "---".to_owned(),
            "table" => self.table(content, depth),
            "expand" | "nestedExpand" => {
                let title = n["attrs"]["title"].as_str().unwrap_or("");
                let body = self.blocks(content, depth);
                if title.is_empty() {
                    body
                } else {
                    format!("**{title}**\n\n{body}")
                }
            }
            "mediaSingle" | "mediaGroup" => content
                .into_iter()
                .flatten()
                .map(|m| self.media_text(m))
                .collect::<Vec<_>>()
                .join("\n"),
            "media" => self.media_text(n),
            "blockCard" | "embedCard" => format!("<{}>", n["attrs"]["url"].as_str().unwrap_or("")),
            _ => match content {
                Some(c) if c.iter().any(|x| is_block(x)) => self.blocks(Some(c), depth),
                Some(c) => self.inlines(Some(c), depth),
                None => self.inline(n, depth),
            },
        }
    }

    fn list(
        &self,
        items: Option<&Vec<Value>>,
        depth: usize,
        bullet: impl Fn(usize) -> String,
    ) -> String {
        let mut out = Vec::new();
        for (i, item) in items.into_iter().flatten().enumerate() {
            let b = bullet(i);
            let body = self.blocks(item["content"].as_array(), depth + 1);
            // Paragraphs inside list items stay tight.
            let body = body.replace("\n\n", "\n");
            out.push(format!("{b}{}", hang(&body, &" ".repeat(b.len().min(4)))));
        }
        out.join("\n")
    }

    fn table(&self, rows: Option<&Vec<Value>>, depth: usize) -> String {
        let rows: Vec<Vec<String>> = rows
            .into_iter()
            .flatten()
            .map(|row| {
                row["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|cell| {
                        let text = self.blocks(cell["content"].as_array(), depth + 2);
                        text.split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ")
                            .replace('|', "\\|")
                    })
                    .collect()
            })
            .filter(|r: &Vec<String>| !r.is_empty())
            .collect();
        let Some(width) = rows.iter().map(Vec::len).max() else {
            return String::new();
        };
        let line = |r: &[String]| {
            let mut cells: Vec<String> = r.to_vec();
            cells.resize(width, String::new());
            format!("| {} |", cells.join(" | "))
        };
        let mut out = vec![line(&rows[0])];
        out.push(format!("|{}", " --- |".repeat(width)));
        out.extend(rows[1..].iter().map(|r| line(r)));
        out.join("\n")
    }

    fn inlines(&self, nodes: Option<&Vec<Value>>, depth: usize) -> String {
        if depth > MAX_DEPTH {
            return String::new();
        }
        nodes
            .into_iter()
            .flatten()
            .map(|n| self.inline(n, depth + 1))
            .collect()
    }

    fn inline(&self, n: &Value, depth: usize) -> String {
        let attrs = &n["attrs"];
        match n["type"].as_str().unwrap_or("") {
            "text" => marked(n["text"].as_str().unwrap_or(""), n["marks"].as_array()),
            "hardBreak" => "\n".to_owned(),
            "mention" => {
                let t = attrs["text"].as_str().unwrap_or("someone");
                if t.starts_with('@') {
                    t.to_owned()
                } else {
                    format!("@{t}")
                }
            }
            "emoji" => match attrs["text"].as_str() {
                Some(t) if !t.is_empty() => t.to_owned(),
                _ => attrs["shortName"].as_str().unwrap_or("").to_owned(),
            },
            "inlineCard" => format!("<{}>", attrs["url"].as_str().unwrap_or("")),
            "status" => format!("[{}]", attrs["text"].as_str().unwrap_or("")),
            "date" => attrs["timestamp"]
                .as_str()
                .and_then(|t| t.parse::<i64>().ok())
                .or_else(|| attrs["timestamp"].as_i64())
                .map(iso_date)
                .unwrap_or_default(),
            "mediaInline" | "media" => self.media_text(n),
            "placeholder" => String::new(),
            _ => match n["content"].as_array() {
                Some(c) => self.inlines(Some(c), depth),
                None => n["text"].as_str().unwrap_or("").to_owned(),
            },
        }
    }

    fn media_text(&self, n: &Value) -> String {
        let attrs = &n["attrs"];
        let id = attrs["id"].as_str().unwrap_or("");
        let name = self
            .media
            .get(id)
            .map(String::as_str)
            .or_else(|| attrs["alt"].as_str().filter(|a| !a.is_empty()))
            .unwrap_or(if id.is_empty() { "file" } else { id });
        format!("[attachment: {name}]")
    }

    fn text_of(&self, nodes: Option<&Vec<Value>>) -> String {
        nodes
            .into_iter()
            .flatten()
            .map(|n| match n["type"].as_str() {
                Some("hardBreak") => "\n",
                _ => n["text"].as_str().unwrap_or(""),
            })
            .collect()
    }
}

fn is_block(n: &Value) -> bool {
    matches!(
        n["type"].as_str(),
        Some(
            "paragraph"
                | "heading"
                | "bulletList"
                | "orderedList"
                | "taskList"
                | "codeBlock"
                | "blockquote"
                | "panel"
                | "rule"
                | "table"
                | "expand"
                | "nestedExpand"
                | "mediaSingle"
                | "mediaGroup"
                | "blockCard"
                | "embedCard"
        )
    )
}

/// Text with its marks; `code` wins over the others.
fn marked(text: &str, marks: Option<&Vec<Value>>) -> String {
    let marks: Vec<&Value> = marks.into_iter().flatten().collect();
    let has = |t: &str| marks.iter().any(|m| m["type"] == t);
    let mut s = if has("code") {
        let fence = "`".repeat(longest_run(text, '`') + 1);
        let pad = if text.starts_with('`') || text.ends_with('`') {
            " "
        } else {
            ""
        };
        format!("{fence}{pad}{text}{pad}{fence}")
    } else {
        text.to_owned()
    };
    if s.trim().is_empty() {
        return s;
    }
    if has("strike") {
        s = format!("~~{s}~~");
    }
    if has("em") {
        s = format!("_{s}_");
    }
    if has("strong") {
        s = format!("**{s}**");
    }
    if let Some(link) = marks.iter().find(|m| m["type"] == "link") {
        let href = link["attrs"]["href"].as_str().unwrap_or("");
        s = format!("[{s}]({href})");
    }
    s
}

fn longest_run(s: &str, c: char) -> usize {
    let (mut best, mut cur) = (0, 0);
    for ch in s.chars() {
        if ch == c {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    best
}

/// Every line prefixed.
fn indent(s: &str, prefix: &str) -> String {
    s.lines()
        .map(|l| {
            if l.is_empty() {
                prefix.trim_end().to_owned()
            } else {
                format!("{prefix}{l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Lines after the first indented (list item bodies).
fn hang(s: &str, pad: &str) -> String {
    let mut lines = s.lines();
    let mut out = lines.next().unwrap_or("").to_owned();
    for l in lines {
        out.push('\n');
        if !l.is_empty() {
            out.push_str(pad);
            out.push_str(l);
        }
    }
    out
}

/// `YYYY-MM-DD` (UTC) of a Unix time in milliseconds.
pub fn iso_date(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    // Civil from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn md(doc: Value) -> String {
        to_markdown(&doc, &HashMap::new())
    }

    fn p(content: Value) -> Value {
        json!({"type": "paragraph", "content": content})
    }

    fn t(text: &str) -> Value {
        json!({"type": "text", "text": text})
    }

    #[test]
    fn marks_and_inline_nodes() {
        let doc = json!({"type": "doc", "version": 1, "content": [p(json!([
            {"type": "text", "text": "bold", "marks": [{"type": "strong"}]}, t(" "),
            {"type": "text", "text": "it", "marks": [{"type": "em"}]}, t(" "),
            {"type": "text", "text": "a`b", "marks": [{"type": "code"}, {"type": "strong"}]}, t(" "),
            {"type": "text", "text": "gone", "marks": [{"type": "strike"}]}, t(" "),
            {"type": "text", "text": "site", "marks": [{"type": "link", "attrs": {"href": "https://x.y"}}]},
            {"type": "hardBreak"},
            {"type": "mention", "attrs": {"id": "1", "text": "@Kasia"}}, t(" "),
            {"type": "emoji", "attrs": {"shortName": ":smile:", "text": "😄"}}, t(" "),
            {"type": "status", "attrs": {"text": "IN PROGRESS", "color": "blue"}}, t(" "),
            {"type": "date", "attrs": {"timestamp": "1764288000000"}}, t(" "),
            {"type": "inlineCard", "attrs": {"url": "https://a.b/c"}},
            {"type": "text", "text": "under", "marks": [{"type": "underline"}, {"type": "textColor", "attrs": {"color": "#f00"}}]}
        ]))]});
        assert_eq!(
            md(doc),
            "**bold** _it_ **``a`b``** ~~gone~~ [site](https://x.y)\n@Kasia 😄 [IN PROGRESS] 2025-11-28 <https://a.b/c>under"
        );
    }

    #[test]
    fn code_fences_outgrow_inner_backticks_and_depth_is_limited() {
        let doc = json!({"type": "doc", "content": [{"type": "codeBlock", "attrs": {"language": "rust"},
            "content": [t("let s = \"```\";")]}]});
        assert_eq!(md(doc), "````rust\nlet s = \"```\";\n````");
        let mut deep = p(json!([t("bottom")]));
        for _ in 0..200 {
            deep = json!({"type": "blockquote", "content": [deep]});
        }
        let out = md(json!({"type": "doc", "content": [deep, p(json!([t("after")]))]}));
        assert!(!out.contains("bottom") && out.ends_with("after"), "{out}");
    }

    #[test]
    fn unknown_nodes_keep_their_text_and_plain_text_finds_markers() {
        let doc = json!({"type": "doc", "content": [
            {"type": "futureBlock", "content": [p(json!([t("inner")]))]},
            p(json!([{"type": "futureInline", "text": "x"}, t(" divider-task 7f3a9c21#2")]))
        ]});
        assert_eq!(md(doc.clone()), "inner\n\nx divider-task 7f3a9c21#2");
        assert!(plain_text(&doc).contains("divider-task 7f3a9c21#2"));
    }

    #[test]
    fn dates() {
        assert_eq!(iso_date(0), "1970-01-01");
        assert_eq!(iso_date(951_782_400_000), "2000-02-29");
        assert_eq!(iso_date(-86_400_000), "1969-12-31");
    }
}
