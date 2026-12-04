//! `.env` import (spec 010 research R15): `KEY=VALUE` lines, optional
//! `export `, `#` comments, single quotes (literal), double quotes (`\n`,
//! `\"`, `\\`, may span lines), unquoted values trimmed and cut at ` #`;
//! `${…}` kept literally with a warning.

use divider_proto::rpc::Secret;

/// One assignment found in the file (data-model.md Import entry).
#[derive(Debug, Clone)]
pub struct Entry {
    pub line: u32,
    pub env: String,
    pub value: Secret,
    /// Invalid names are listed but cannot be imported.
    pub valid: bool,
    pub selected: bool,
    pub suggested_hosts: Vec<String>,
    pub warnings: Vec<String>,
}

/// Parses `.env` text; later duplicates win (the earlier one is dropped with
/// a warning on the survivor).
pub fn parse(text: &str) -> Vec<Entry> {
    let text = text.replace("\r\n", "\n");
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out: Vec<Entry> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let number = i as u32 + 1;
        let raw = lines[i].trim_start();
        i += 1;
        if raw.is_empty() || raw.starts_with('#') {
            continue;
        }
        let raw = raw.strip_prefix("export ").map_or(raw, str::trim_start);
        let Some((name, rest)) = raw.split_once('=') else {
            continue;
        };
        let name = name.trim().to_owned();
        let rest = rest.trim_start();
        let mut warnings = Vec::new();
        let value = if let Some(body) = rest.strip_prefix('\'') {
            match body.find('\'') {
                Some(end) => body[..end].to_owned(),
                None => {
                    warnings.push("unterminated single quote".to_owned());
                    body.to_owned()
                }
            }
        } else if let Some(body) = rest.strip_prefix('"') {
            // Double quotes may span lines.
            let mut acc = String::new();
            let mut chunk = body.to_owned();
            loop {
                if unescape_until_quote(&chunk, &mut acc).is_some() {
                    break;
                }
                if i >= lines.len() {
                    warnings.push("unterminated double quote".to_owned());
                    break;
                }
                acc.push('\n');
                chunk = lines[i].to_owned();
                i += 1;
            }
            acc
        } else {
            let cut = rest.find(" #").map_or(rest, |p| &rest[..p]);
            cut.trim().to_owned()
        };
        if value.contains("${") {
            warnings.push("${…} is kept literally (no expansion)".to_owned());
        }
        let valid = divider_proto::vault::check_env(&name).is_ok();
        if !valid {
            warnings.push(format!("{name:?} cannot be imported as a variable name"));
        }
        if let Some(pos) = out.iter().position(|e| e.env == name) {
            out.remove(pos);
            warnings.push("defined more than once: the last one wins".to_owned());
        }
        out.push(Entry {
            line: number,
            suggested_hosts: super::hints::suggest(&name),
            env: name,
            value: Secret::new(value),
            selected: valid,
            valid,
            warnings,
        });
    }
    out
}

/// Appends `chunk` to `acc` with escapes resolved up to the closing quote;
/// `Some(())` when the quote was found.
fn unescape_until_quote(chunk: &str, acc: &mut String) -> Option<()> {
    let mut chars = chunk.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(()),
            '\\' => match chars.next() {
                Some('n') => acc.push('\n'),
                Some('"') => acc.push('"'),
                Some('\\') => acc.push('\\'),
                Some(other) => {
                    acc.push('\\');
                    acc.push(other);
                }
                None => acc.push('\\'),
            },
            c => acc.push(c),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get<'a>(e: &'a [Entry], name: &str) -> &'a Entry {
        e.iter().find(|x| x.env == name).unwrap()
    }

    #[test]
    fn the_supported_forms() {
        let text = "# comment\n\
            export OPENAI_API_KEY=sk-proj-abc  # trailing\n\
            SINGLE='a \"b\" #c'\n\
            DOUBLE=\"line1\\nline2 \\\"q\\\" \\\\ end\"\n\
            MULTI=\"first\nsecond\"\n\
            URL=http://x/#frag\n\
            REF=${HOME}/x\n\
            1BAD=x\n\
            DUP=one\n\
            DUP=two\n\
            EMPTY=\n";
        let e = parse(text);
        assert_eq!(get(&e, "OPENAI_API_KEY").value.expose(), "sk-proj-abc");
        assert_eq!(get(&e, "OPENAI_API_KEY").line, 2);
        assert_eq!(
            get(&e, "OPENAI_API_KEY").suggested_hosts,
            ["api.openai.com"]
        );
        assert_eq!(get(&e, "SINGLE").value.expose(), "a \"b\" #c");
        assert_eq!(
            get(&e, "DOUBLE").value.expose(),
            "line1\nline2 \"q\" \\ end"
        );
        assert_eq!(get(&e, "MULTI").value.expose(), "first\nsecond");
        assert_eq!(get(&e, "URL").value.expose(), "http://x/#frag");
        assert!(get(&e, "REF").warnings[0].contains("literally"));
        assert_eq!(get(&e, "REF").value.expose(), "${HOME}/x");
        let bad = get(&e, "1BAD");
        assert!(!bad.valid && !bad.selected);
        let dup = get(&e, "DUP");
        assert_eq!(dup.value.expose(), "two");
        assert!(dup.warnings.iter().any(|w| w.contains("last one wins")));
        assert_eq!(e.iter().filter(|x| x.env == "DUP").count(), 1);
        assert_eq!(get(&e, "EMPTY").value.expose(), "");
    }

    #[test]
    fn crlf_files() {
        let e = parse("A=1\r\nB=\"x\r\ny\"\r\n");
        assert_eq!(get(&e, "A").value.expose(), "1");
        assert_eq!(get(&e, "B").value.expose(), "x\ny");
        assert_eq!(get(&e, "B").line, 2);
    }
}
