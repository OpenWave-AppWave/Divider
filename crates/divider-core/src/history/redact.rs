//! Redaction before anything reaches disk or a search result (research R9,
//! contracts/storage.md "Redaction"): env-mode key values held by sessions
//! (longest first, ≥ 8 bytes) → `«key:NAME»`, then a fixed list of token
//! formats → `«secret»`. No regex dependency: a hand-written scanner.

use std::borrow::Cow;
use std::fmt;

use divider_proto::rpc::Secret;

pub const SECRET: &str = "«secret»";
const MIN_VALUE: usize = 8;

/// The values to replace, from the vault's env-mode grants.
#[derive(Default)]
pub struct Set {
    generation: Option<u64>,
    /// (replacement, value), longest value first.
    values: Vec<(String, Secret)>,
}

impl fmt::Debug for Set {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "redact::Set({} values)", self.values.len())
    }
}

impl Set {
    /// Values shorter than 8 bytes are dropped (too many false hits).
    pub fn new(generation: u64, values: Vec<(String, Secret)>) -> Set {
        let mut values: Vec<(String, Secret)> = values
            .into_iter()
            .filter(|(_, v)| v.expose().len() >= MIN_VALUE)
            .map(|(name, v)| (format!("«key:{}»", clean_name(&name)), v))
            .collect();
        values.sort_by_key(|(_, v)| std::cmp::Reverse(v.expose().len()));
        Set {
            generation: Some(generation),
            values,
        }
    }

    pub fn generation(&self) -> Option<u64> {
        self.generation
    }

    /// One journal line; `in_key` carries a private-key block across lines.
    pub fn line(&self, line: &str, in_key: &mut bool) -> String {
        let mut out = String::with_capacity(line.len());
        self.push_line(line, in_key, &mut out);
        out
    }

    /// [`Set::line`] appended to `out` (no allocation for an ordinary line).
    pub fn push_line(&self, line: &str, in_key: &mut bool, out: &mut String) {
        let mut s = Cow::Borrowed(line);
        for (repl, v) in &self.values {
            if memchr::memmem::find(s.as_bytes(), v.expose().as_bytes()).is_some() {
                s = Cow::Owned(s.replace(v.expose(), repl));
            }
        }
        key_blocks(&tokens(&s), in_key, out);
    }

    /// A multi-line text (a transcript message, a screen).
    pub fn text(&self, text: &str) -> String {
        let mut in_key = false;
        let mut out = String::with_capacity(text.len());
        for (i, l) in text.split('\n').enumerate() {
            if i > 0 {
                out.push('\n');
            }
            self.push_line(l, &mut in_key, &mut out);
        }
        out
    }
}

/// The key's display name for the marker: no control characters, ≤ 64.
fn clean_name(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control() && *c != '»')
        .take(64)
        .collect()
}

fn is_token(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// Length of the run of bytes matching `ok` from `at`.
fn run(b: &[u8], at: usize, ok: impl Fn(u8) -> bool) -> usize {
    b[at..].iter().take_while(|&&c| ok(c)).count()
}

/// The length of a token starting at `i` (after a non-token byte), if any.
fn token_at(b: &[u8], i: usize) -> Option<usize> {
    let rest = &b[i..];
    let starts = |p: &[u8]| rest.starts_with(p);
    // Specific prefixes first.
    for (prefix, min) in [(&b"sk-ant-"[..], 20), (b"sk-proj-", 20)] {
        if starts(prefix) {
            let n = run(b, i + prefix.len(), is_token);
            return (n >= min).then_some(prefix.len() + n);
        }
    }
    if starts(b"sk-") {
        let n = run(b, i + 3, is_token);
        return (n >= 32).then_some(3 + n);
    }
    for p in [b"ghp_", b"gho_", b"ghu_", b"ghs_", b"ghr_"] {
        if starts(p) {
            let n = run(b, i + 4, |c| c.is_ascii_alphanumeric());
            return (n >= 36).then_some(4 + n);
        }
    }
    if starts(b"github_pat_") {
        let n = run(b, i + 11, |c| c.is_ascii_alphanumeric() || c == b'_');
        return (n >= 22).then_some(11 + n);
    }
    if starts(b"glpat-") {
        let n = run(b, i + 6, is_token);
        return (n >= 20).then_some(6 + n);
    }
    if rest.len() > 5
        && starts(b"xox")
        && matches!(rest[3], b'a' | b'b' | b'p' | b'r' | b's')
        && rest[4] == b'-'
    {
        let n = run(b, i + 5, |c| c.is_ascii_alphanumeric() || c == b'-');
        return (n >= 10).then_some(5 + n);
    }
    if starts(b"AKIA") || starts(b"ASIA") {
        let n = run(b, i + 4, |c| c.is_ascii_uppercase() || c.is_ascii_digit());
        let end = i + 4 + n;
        let bounded = end == b.len() || !b[end].is_ascii_alphanumeric();
        return (n == 16 && bounded).then_some(20);
    }
    if starts(b"AIza") {
        let n = run(b, i + 4, is_token);
        return (n >= 35).then_some(4 + n);
    }
    None
}

/// Token formats → `«secret»`.
fn tokens(s: &str) -> Cow<'_, str> {
    let b = s.as_bytes();
    let mut out = String::new();
    let (mut i, mut copied) = (0, 0);
    while i < b.len() {
        let boundary = i == 0 || !is_token(b[i - 1]);
        if boundary
            && matches!(b[i], b's' | b'g' | b'x' | b'A')
            && let Some(n) = token_at(b, i)
        {
            out.push_str(&s[copied..i]);
            out.push_str(SECRET);
            i += n;
            copied = i;
            continue;
        }
        i += 1;
    }
    if copied == 0 {
        return Cow::Borrowed(s);
    }
    out.push_str(&s[copied..]);
    Cow::Owned(out)
}

const BEGIN: &str = "-----BEGIN ";
const END: &str = "-----END ";

/// `-----BEGIN … PRIVATE KEY-----` up to `-----END … -----`, across lines,
/// appended to `out`.
fn key_blocks(line: &str, in_key: &mut bool, out: &mut String) {
    let mut rest = line;
    loop {
        if *in_key {
            match rest.find(END) {
                Some(e) => {
                    let after = &rest[e + END.len()..];
                    let close = after.find("-----").map_or(after.len(), |c| c + 5);
                    out.push_str(SECRET);
                    rest = &after[close..];
                    *in_key = false;
                }
                None => {
                    out.push_str(SECRET);
                    return;
                }
            }
        } else {
            match begin_private(rest) {
                Some(b) => {
                    out.push_str(&rest[..b]);
                    rest = &rest[b..];
                    *in_key = true;
                    // Skip the BEGIN marker itself before looking for END.
                    let marker = rest.find("KEY-----").map_or(rest.len(), |k| k + 8);
                    rest = &rest[marker..];
                    if let Some(e) = rest.find(END) {
                        let after = &rest[e + END.len()..];
                        let close = after.find("-----").map_or(after.len(), |c| c + 5);
                        out.push_str(SECRET);
                        rest = &after[close..];
                        *in_key = false;
                    } else {
                        out.push_str(SECRET);
                        return;
                    }
                }
                None => {
                    out.push_str(rest);
                    return;
                }
            }
        }
    }
}

/// Where a `-----BEGIN [A-Z ]*PRIVATE KEY-----` marker starts.
fn begin_private(s: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = s[from..].find(BEGIN) {
        let at = from + i;
        let label = &s[at + BEGIN.len()..];
        let n = label
            .bytes()
            .take_while(|c| c.is_ascii_uppercase() || *c == b' ')
            .count();
        if label[..n].ends_with("PRIVATE KEY") && label[n..].starts_with("-----") {
            return Some(at);
        }
        from = at + BEGIN.len();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(values: &[(&str, &str)]) -> Set {
        Set::new(
            1,
            values
                .iter()
                .map(|(n, v)| ((*n).to_owned(), Secret::new((*v).to_owned())))
                .collect(),
        )
    }

    #[test]
    fn env_values_longest_first_and_short_dropped() {
        let s = set(&[("A", "abcdefgh"), ("B", "abcdefgh-longer"), ("C", "short")]);
        let mut k = false;
        assert_eq!(
            s.line("x abcdefgh-longer y abcdefgh short", &mut k),
            "x «key:B» y «key:A» short"
        );
        let s = set(&[("bad\x1bname»", "0123456789")]);
        assert_eq!(s.line("0123456789", &mut k), "«key:badname»");
        assert_eq!(format!("{s:?}"), "redact::Set(1 values)");
        assert!(!format!("{s:?}").contains("0123456789"));
    }

    #[test]
    fn token_formats_positive_and_near_miss() {
        let a32 = "a".repeat(32);
        let cases = [
            (format!("sk-ant-api03-{}", "x".repeat(20)), true),
            ("sk-ant-short".to_owned(), false),
            (format!("sk-proj-{}", "Y".repeat(24)), true),
            (format!("sk-{a32}"), true),
            (format!("sk-{}", "a".repeat(31)), false),
            (format!("ghp_{}", "A1".repeat(18)), true),
            (format!("ghp_{}", "A".repeat(35)), false),
            (format!("github_pat_{}", "B".repeat(22)), true),
            (format!("github_pat_{}", "B".repeat(21)), false),
            (format!("glpat-{}", "c".repeat(20)), true),
            (format!("glpat-{}", "c".repeat(19)), false),
            ("xoxb-1234567890".to_owned(), true),
            ("xoxz-1234567890".to_owned(), false),
            ("AKIAIOSFODNN7EXAMPLE".to_owned(), true),
            ("AKIAIOSFODNN7EXAMPL".to_owned(), false),
            ("AKIAIOSFODNN7EXAMPLEX".to_owned(), false),
            (format!("AIza{}", "d".repeat(35)), true),
            (format!("AIza{}", "d".repeat(34)), false),
            (format!("mysk-{a32}"), false),
        ];
        let s = Set::default();
        for (text, hit) in cases {
            let mut k = false;
            let out = s.line(&format!("token={text} end"), &mut k);
            assert_eq!(out == "token=«secret» end", hit, "{text} → {out}");
        }
    }

    #[test]
    fn private_key_blocks_across_lines() {
        let s = Set::default();
        let mut k = false;
        assert_eq!(
            s.line("key: -----BEGIN RSA PRIVATE KEY-----", &mut k),
            "key: «secret»"
        );
        assert!(k);
        assert_eq!(s.line("MIIEowIBAAKCAQEA", &mut k), "«secret»");
        assert_eq!(
            s.line("-----END RSA PRIVATE KEY----- done", &mut k),
            "«secret» done"
        );
        assert!(!k);
        let t = s.text("a\n-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----\nb");
        assert_eq!(t, "a\n«secret»\n«secret»\n«secret»\nb");
        assert_eq!(
            s.text("x -----BEGIN OPENSSH PRIVATE KEY----- abc -----END OPENSSH PRIVATE KEY----- y"),
            "x «secret» y"
        );
        assert_eq!(
            s.text("-----BEGIN CERTIFICATE-----"),
            "-----BEGIN CERTIFICATE-----"
        );
    }
}
