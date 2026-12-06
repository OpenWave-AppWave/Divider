//! URLs printed by a session (spec 018 contracts/detection.md "URL hints"):
//! a streaming escape-sequence skipper collects each line's printable
//! bytes, and at the line's end every `http(s)://` with a local host and an
//! explicit port becomes a hint, normalised to `<scheme>://localhost:<port><path>`.

/// Printable bytes kept per line.
const MAX_LINE: usize = 2048;
/// Longest normalised URL.
const MAX_URL: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum State {
    #[default]
    Ground,
    Esc,
    Csi,
    /// OSC, DCS, APC, PM, SOS: until BEL or ST.
    Str,
    StrEsc,
}

/// One session's scanner (not handed over: research R9).
#[derive(Debug, Default)]
pub struct UrlScanner {
    state: State,
    line: Vec<u8>,
}

impl UrlScanner {
    /// Feeds output; `hint(port, url)` for each local URL of each line ended.
    pub fn feed(&mut self, data: &[u8], host: &HostNames, mut hint: impl FnMut(u16, String)) {
        for &b in data {
            self.state = match self.state {
                State::Ground => match b {
                    0x1b => State::Esc,
                    b'\n' => {
                        if memchr::memmem::find(&self.line, b"://").is_some() {
                            for (port, url) in find_urls(&self.line, host) {
                                hint(port, url);
                            }
                        }
                        self.line.clear();
                        State::Ground
                    }
                    0..=0x1f | 0x7f => State::Ground,
                    _ => {
                        if self.line.len() < MAX_LINE {
                            self.line.push(b);
                        }
                        State::Ground
                    }
                },
                State::Esc => match b {
                    b'[' => State::Csi,
                    b']' | b'P' | b'_' | b'^' | b'X' => State::Str,
                    _ => State::Ground,
                },
                State::Csi => match b {
                    0x40..=0x7e => State::Ground,
                    _ => State::Csi,
                },
                State::Str => match b {
                    0x07 => State::Ground,
                    0x1b => State::StrEsc,
                    _ => State::Str,
                },
                State::StrEsc => match b {
                    b'\\' => State::Ground,
                    0x1b => State::StrEsc,
                    _ => State::Str,
                },
            };
        }
    }
}

/// The names a printed URL may use for this machine.
#[derive(Debug, Clone, Default)]
pub struct HostNames {
    /// Lowercase `gethostname` and its first label.
    names: Vec<String>,
}

impl HostNames {
    pub fn new(hostname: &str) -> HostNames {
        let full = hostname.trim().to_ascii_lowercase();
        let mut names = Vec::new();
        if !full.is_empty() {
            if let Some((short, _)) = full.split_once('.') {
                names.push(short.to_owned());
            }
            names.push(full);
        }
        HostNames { names }
    }

    fn is_local(&self, host: &str) -> bool {
        let h = host.to_ascii_lowercase();
        if h == "localhost" || h.ends_with(".localhost") || h == "0.0.0.0" {
            return true;
        }
        if let Some(inner) = h.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
            return matches!(inner.parse::<std::net::Ipv6Addr>(), Ok(a) if a.is_loopback() || a.is_unspecified());
        }
        if let Ok(a) = h.parse::<std::net::Ipv4Addr>() {
            return a.is_loopback();
        }
        self.names.contains(&h)
    }
}

/// Every local URL in one line of printable text.
fn find_urls(line: &[u8], host: &HostNames) -> Vec<(u16, String)> {
    let text = String::from_utf8_lossy(line);
    let mut out = Vec::new();
    let mut rest: &str = &text;
    while let Some(i) = rest.find("http") {
        let tail = &rest[i..];
        let (scheme, after) = if let Some(a) = tail.strip_prefix("http://") {
            ("http", a)
        } else if let Some(a) = tail.strip_prefix("https://") {
            ("https", a)
        } else {
            rest = &tail[4..];
            continue;
        };
        rest = after;
        if let Some(found) = parse(scheme, after, host) {
            out.push(found);
        }
    }
    out
}

/// `host:port/path` after the scheme.
fn parse(scheme: &str, after: &str, names: &HostNames) -> Option<(u16, String)> {
    let end = after
        .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`'))
        .unwrap_or(after.len());
    let mut url = &after[..end];
    // Trailing punctuation belongs to the sentence.
    url = url.trim_end_matches(['.', ',', ';', ':', ')', ']']);
    let (host, rest) = if url.starts_with('[') {
        let close = url.find(']')?;
        (&url[..=close], &url[close + 1..])
    } else {
        let i = url.find([':', '/', '?', '#']).unwrap_or(url.len());
        (&url[..i], &url[i..])
    };
    if !names.is_local(host) {
        return None;
    }
    let rest = rest.strip_prefix(':')?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=5).contains(&digits) {
        return None;
    }
    let port: u16 = rest[..digits].parse().ok().filter(|p| *p > 0)?;
    let mut path = &rest[digits..];
    if !path.is_empty() && !path.starts_with(['/', '?', '#']) {
        return None;
    }
    if let Some(i) = path.find('#') {
        path = &path[..i];
    }
    let path = if path.is_empty() || path.starts_with('?') {
        format!("/{path}")
    } else {
        path.to_owned()
    };
    let mut url = format!("{scheme}://localhost:{port}{path}");
    if url.len() > MAX_URL {
        let mut cut = MAX_URL;
        while !url.is_char_boundary(cut) {
            cut -= 1;
        }
        url.truncate(cut);
    }
    Some((port, url))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(chunks: &[&[u8]]) -> Vec<(u16, String)> {
        let names = HostNames::new("vps-1.example.net");
        let mut s = UrlScanner::default();
        let mut out = Vec::new();
        for c in chunks {
            s.feed(c, &names, |p, u| out.push((p, u)));
        }
        out
    }

    fn one(line: &str) -> Vec<(u16, String)> {
        scan(&[line.as_bytes(), b"\n"])
    }

    #[test]
    fn contract_examples() {
        assert_eq!(
            one("  \u{279c}  Local:   http://localhost:\x1b[1m5173\x1b[22m/"),
            [(5173, "http://localhost:5173/".into())]
        );
        assert_eq!(
            one("Serving HTTP on 0.0.0.0 port 8000 (http://0.0.0.0:8000/) ..."),
            [(8000, "http://localhost:8000/".into())]
        );
        assert_eq!(
            one("ready - started server on [::]:3000, url: http://localhost:3000"),
            [(3000, "http://localhost:3000/".into())]
        );
        assert_eq!(
            one("see http://vps-1:8080/admin."),
            [(8080, "http://localhost:8080/admin".into())]
        );
        assert_eq!(
            one("http://VPS-1.example.net:81/x?y=1#frag"),
            [(81, "http://localhost:81/x?y=1".into())]
        );
        assert_eq!(
            one("[::1] http://[::1]:4000 and https://127.0.0.2:4443/s"),
            [
                (4000, "http://localhost:4000/".into()),
                (4443, "https://localhost:4443/s".into())
            ]
        );
        assert_eq!(
            one("http://app.localhost:5000/"),
            [(5000, "http://localhost:5000/".into())]
        );
        for ignored in [
            "https://example.com:8443/",
            "http://localhost/",
            "http://127.0.0.1:99999",
            "http://127.0.0.1:0/",
            "http://localhost:80abc",
            "http://[2001:db8::1]:80/",
            "ftp://localhost:21/",
        ] {
            assert!(one(ignored).is_empty(), "{ignored}");
        }
    }

    #[test]
    fn split_chunks_crlf_and_osc8() {
        // A CSI cut across chunks and a URL cut across chunks.
        assert_eq!(
            scan(&[
                b"Local: http://local",
                b"host:\x1b[",
                b"1m51",
                b"73\x1b[22m/\r\n"
            ]),
            [(5173, "http://localhost:5173/".into())]
        );
        // An OSC 8 hyperlink around the URL (its target is not text).
        let osc8 = b"\x1b]8;;http://localhost:1111/\x1b\\http://localhost:2222/\x1b]8;;\x07\n";
        assert_eq!(scan(&[osc8]), [(2222, "http://localhost:2222/".into())]);
        // Progress lines with \r keep accumulating until \n.
        assert_eq!(
            scan(&[b"50%\r100%\rhttp://localhost:9", b"000\n"]),
            [(9000, "http://localhost:9000/".into())]
        );
    }

    #[test]
    fn long_lines_are_cut() {
        let mut line = vec![b'x'; 3 * 1024];
        line.extend_from_slice(b" http://localhost:7000/\n");
        assert!(scan(&[&line]).is_empty(), "beyond 2 KiB");
        let mut ok = vec![b'x'; 100];
        ok.extend_from_slice(b" http://localhost:7000/");
        ok.extend_from_slice(&[b'y'; 3000]);
        ok.push(b'\n');
        let got = scan(&[&ok]);
        assert_eq!(got.len(), 1);
        assert!(got[0].1.len() <= MAX_URL);
    }
}
