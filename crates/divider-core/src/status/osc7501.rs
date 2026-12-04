//! OSC 7501 program status reports, revision 0.4: parsing the body that
//! follows `7501;` (https://www.superlogical.com/rex/docs/build/program-status).
//!
//! A report that breaks a limit, carries undecodable base64 or text with
//! control characters is discarded whole; malformed pairs are skipped.

use divider_proto::rpc::{AgentState, BlockedKind};

/// Whole sequence, `OSC` through `ST`.
pub const MAX_SEQUENCE: usize = 4096;
const MAX_KEY: usize = 16;
const MAX_MSG_ENCODED: usize = 2732;
const MAX_MSG: usize = 2048;
const MAX_TITLE_ENCODED: usize = 256;
const MAX_TITLE: usize = 192;
const MAX_APP: usize = 32;
const MAX_ID: usize = 128;
const MAX_SEGMENT: usize = 32;
const MAX_DEPTH: usize = 8;

/// What a record holds after a report (every key of that report).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Fields {
    /// Never `Unknown`.
    pub state: AgentState,
    pub kind: Option<BlockedKind>,
    pub progress: Option<u8>,
    pub app: Option<String>,
    pub title: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Set(Fields),
    /// Remove the record and everything beneath it (root: every record).
    Clear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// `""` is the root record.
    pub id: String,
    pub action: Action,
}

/// Parses the pairs of one report (the bytes after `7501;`, before ST).
pub fn parse(body: &[u8]) -> Option<Report> {
    let (mut state, mut id, mut kind, mut progress, mut app, mut title, mut msg) =
        (None, None, None, None, None, None, None);
    for pair in body.split(|&b| b == b':') {
        let Some(eq) = pair.iter().position(|&b| b == b'=') else {
            continue;
        };
        let key = pair[..eq].trim_ascii();
        let value = pair[eq + 1..].trim_ascii();
        if key.len() > MAX_KEY {
            return None;
        }
        if key.is_empty() || !key.iter().all(u8::is_ascii_lowercase) {
            continue;
        }
        if !value.iter().all(is_value) {
            // A skipped id would make the report overwrite the root record.
            if key == b"id" {
                return None;
            }
            continue;
        }
        let slot = match key {
            b"state" => &mut state,
            b"id" => &mut id,
            b"kind" => &mut kind,
            b"progress" => &mut progress,
            b"app" => &mut app,
            b"title" => &mut title,
            b"msg" => &mut msg,
            _ => continue,
        };
        *slot = Some(value);
    }
    let state = match state? {
        b"idle" => AgentState::Idle,
        b"working" => AgentState::Working,
        b"done" => AgentState::Done,
        b"blocked" => AgentState::Blocked,
        b"error" => AgentState::Error,
        b"clear" => AgentState::Unknown,
        _ => return None,
    };
    let id = match id {
        None => String::new(),
        Some(id) => valid_id(id)?,
    };
    // Limits are checked for every pair before anything is applied.
    let title = text(title, MAX_TITLE_ENCODED, MAX_TITLE)?;
    let message = text(msg, MAX_MSG_ENCODED, MAX_MSG)?;
    if app.is_some_and(|a| a.len() > MAX_APP) {
        return None;
    }
    if state == AgentState::Unknown {
        return Some(Report {
            id,
            action: Action::Clear,
        });
    }
    let live = matches!(state, AgentState::Working | AgentState::Blocked);
    let fields = Fields {
        state,
        kind: kind
            .filter(|_| state == AgentState::Blocked)
            .and_then(|k| match k {
                b"permission" => Some(BlockedKind::Permission),
                b"question" => Some(BlockedKind::Question),
                b"auth" => Some(BlockedKind::Auth),
                _ => None,
            }),
        progress: progress
            .filter(|_| live)
            .filter(|p| !p.is_empty() && p.len() <= 3 && p.iter().all(u8::is_ascii_digit))
            .and_then(|p| std::str::from_utf8(p).ok()?.parse::<u8>().ok())
            .filter(|&p| p <= 100),
        app: app
            .filter(|a| !a.is_empty() && a.iter().all(|&b| is_name(b)))
            .map(|a| String::from_utf8_lossy(a).into_owned()),
        title,
        message,
    };
    Some(Report {
        id,
        action: Action::Set(fields),
    })
}

/// `[A-Za-z0-9_.,+/=-]`
fn is_value(b: &u8) -> bool {
    b.is_ascii_alphanumeric() || b"_.,+/=-".contains(b)
}

/// `[A-Za-z0-9_.+-]`: id segments and `app`.
fn is_name(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"_.+-".contains(&b)
}

fn valid_id(id: &[u8]) -> Option<String> {
    if id.len() > MAX_ID {
        return None;
    }
    let mut depth = 0;
    for seg in id.split(|&b| b == b'/') {
        depth += 1;
        if seg.is_empty() || seg.len() > MAX_SEGMENT || !seg.iter().all(|&b| is_name(b)) {
            return None;
        }
    }
    (depth <= MAX_DEPTH).then(|| String::from_utf8_lossy(id).into_owned())
}

/// A base64 text value: `Some(None)` when absent, `None` when the report
/// must be discarded. Invisible formatting (bidi overrides) is removed.
fn text(value: Option<&[u8]>, max_encoded: usize, max: usize) -> Option<Option<String>> {
    let Some(value) = value else {
        return Some(None);
    };
    if value.len() > max_encoded {
        return None;
    }
    let bytes = base64(value)?;
    if bytes.len() > max {
        return None;
    }
    let s = String::from_utf8(bytes).ok()?;
    if s.chars().any(char::is_control) {
        return None;
    }
    Some(Some(s.chars().filter(|c| !is_bidi_control(*c)).collect()))
}

fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Standard base64, padding optional.
pub(crate) fn base64(s: &[u8]) -> Option<Vec<u8>> {
    let s = s.strip_suffix(b"==").or(s.strip_suffix(b"=")).unwrap_or(s);
    if s.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for &c in s {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// Standard base64 with padding (tests and recorded-stream generators).
#[cfg(any(test, feature = "testkit"))]
pub fn b64_encode(s: &str) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in s.as_bytes().chunks(3) {
        let n = chunk.iter().fold(0u32, |a, &b| (a << 8) | u32::from(b)) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(s: &str) -> String {
        b64_encode(s)
    }

    fn set(body: &str) -> Fields {
        match parse(body.as_bytes()).expect("parsed").action {
            Action::Set(f) => f,
            Action::Clear => panic!("clear"),
        }
    }

    #[test]
    fn base64_with_and_without_padding() {
        assert_eq!(base64(b"aGk=").unwrap(), b"hi");
        assert_eq!(base64(b"aGk").unwrap(), b"hi");
        assert_eq!(base64(b"").unwrap(), b"");
        assert_eq!(base64(b"QXBwbHkgMyB0byBhZGQ/").unwrap(), b"Apply 3 to add?");
        assert!(base64(b"a").is_none());
        assert!(base64(b"a=b=").is_none());
        assert!(base64(b"a-bc").is_none());
    }

    #[test]
    fn the_spec_example() {
        let r = parse(
            b"state=blocked:kind=permission:app=terraform:msg=QXBwbHkgMyB0byBhZGQsIDEgdG8gY2hhbmdlLCAwIHRvIGRlc3Ryb3k/",
        )
        .unwrap();
        assert_eq!(r.id, "");
        assert_eq!(
            r.action,
            Action::Set(Fields {
                state: AgentState::Blocked,
                kind: Some(BlockedKind::Permission),
                progress: None,
                app: Some("terraform".into()),
                title: None,
                message: Some("Apply 3 to add, 1 to change, 0 to destroy?".into()),
            })
        );
    }

    #[test]
    fn pairs_are_trimmed_skipped_and_last_wins() {
        let f = set(" state = working : bogus : =x : Key=1 : app=a : app=cargo : future=1");
        assert_eq!(f.state, AgentState::Working);
        assert_eq!(f.app.as_deref(), Some("cargo"));
        // A byte outside the value set skips only that pair.
        let f = set("state=idle:app=a;b:app=ok");
        assert_eq!(f.app.as_deref(), Some("ok"));
    }

    #[test]
    fn state_is_required_and_known() {
        assert!(parse(b"app=x").is_none());
        assert!(parse(b"state=sleeping").is_none());
        assert!(parse(b"").is_none());
        for s in ["idle", "working", "done", "blocked", "error"] {
            assert!(parse(format!("state={s}").as_bytes()).is_some(), "{s}");
        }
        assert_eq!(
            parse(b"state=clear:id=build").unwrap(),
            Report {
                id: "build".into(),
                action: Action::Clear
            }
        );
    }

    #[test]
    fn kind_and_progress_only_where_they_mean_something() {
        assert_eq!(set("state=working:kind=auth").kind, None);
        assert_eq!(set("state=blocked:kind=auth").kind, Some(BlockedKind::Auth));
        assert_eq!(set("state=blocked:kind=coffee").kind, None);
        assert_eq!(set("state=working:progress=40").progress, Some(40));
        assert_eq!(set("state=blocked:progress=100").progress, Some(100));
        assert_eq!(set("state=working:progress=101").progress, None);
        assert_eq!(set("state=working:progress=-1").progress, None);
        assert_eq!(set("state=working:progress=4.5").progress, None);
        assert_eq!(set("state=done:progress=40").progress, None);
    }

    #[test]
    fn app_charset_and_limit() {
        assert_eq!(
            set("state=idle:app=claude-code").app.as_deref(),
            Some("claude-code")
        );
        assert_eq!(
            set("state=idle:app=a/b").app,
            None,
            "outside the app set: absent"
        );
        assert!(parse(format!("state=idle:app={}", "a".repeat(33)).as_bytes()).is_none());
    }

    #[test]
    fn ids_follow_the_grammar_and_limits() {
        assert_eq!(parse(b"state=idle:id=build/test").unwrap().id, "build/test");
        for bad in ["a//b", "/a", "a/", "a b", "a,b"] {
            assert!(
                parse(format!("state=idle:id={bad}").as_bytes()).is_none(),
                "{bad}"
            );
        }
        let deep = ["s"; 8].join("/");
        assert!(parse(format!("state=idle:id={deep}").as_bytes()).is_some());
        let deeper = ["s"; 9].join("/");
        assert!(parse(format!("state=idle:id={deeper}").as_bytes()).is_none());
        assert!(parse(format!("state=idle:id={}", "x".repeat(33)).as_bytes()).is_none());
        let long = vec!["x".repeat(32); 4].join("/") + "/y";
        assert!(long.len() > 128);
        assert!(parse(format!("state=idle:id={long}").as_bytes()).is_none());
    }

    #[test]
    fn text_values_are_checked_before_anything_applies() {
        assert_eq!(
            set(&format!("state=done:title={}", b64("Build")))
                .title
                .as_deref(),
            Some("Build")
        );
        // Control characters, bad base64 and invalid UTF-8 discard the report.
        assert!(parse(format!("state=done:msg={}", b64("a\nb")).as_bytes()).is_none());
        assert!(parse(format!("state=done:msg={}", b64("a\u{85}b")).as_bytes()).is_none());
        assert!(parse(b"state=done:msg=abcde").is_none(), "5 base64 chars");
        assert!(
            parse(b"state=done:msg=@@@@").is_some(),
            "outside the value set: pair skipped"
        );
        assert!(parse(b"state=done:msg=/w==").is_none(), "0xff is not UTF-8");
        // Limits: encoded size first, then decoded size.
        assert!(parse(format!("state=done:msg={}", b64(&"a".repeat(2048))).as_bytes()).is_some());
        assert!(parse(format!("state=done:msg={}", b64(&"a".repeat(2049))).as_bytes()).is_none());
        assert!(parse(format!("state=done:title={}", b64(&"a".repeat(193))).as_bytes()).is_none());
        assert!(parse(format!("state=done:k{}=1", "x".repeat(16)).as_bytes()).is_none());
        // Bidi overrides are disarmed, not rejected.
        assert_eq!(
            set(&format!("state=done:msg={}", b64("ok\u{202e}txt")))
                .message
                .as_deref(),
            Some("oktxt")
        );
    }
}
