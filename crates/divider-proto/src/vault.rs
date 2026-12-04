//! Key vault rules shared by clients (while the owner types) and the daemon
//! (at grant time): variable names, values, host patterns, methods, header
//! (spec 010 data-model.md Item). One copy, so both sides agree.

use std::net::{Ipv4Addr, Ipv6Addr};

use crate::rpc::{Grant, GrantMode};

/// Most grants one session may receive.
pub const MAX_GRANTS: usize = 32;
/// Most host patterns per key.
pub const MAX_HOSTS: usize = 16;
/// Longest value accepted, in bytes.
pub const MAX_VALUE: usize = 16384;
/// Methods a key may be restricted to.
pub const METHODS: [&str; 9] = [
    "GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "CONNECT", "TRACE",
];

/// Variables Divider sets itself, or that change how programs start or
/// reach the network: a key must not replace them.
const RESERVED: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "PWD",
    "LANG",
    "NODE_USE_ENV_PROXY",
    "NODE_OPTIONS",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CURL_CA_BUNDLE",
    "REQUESTS_CA_BUNDLE",
    "GIT_SSL_CAINFO",
    "CARGO_HTTP_CAINFO",
    "PIP_CERT",
    "AWS_CA_BUNDLE",
    "NODE_EXTRA_CA_CERTS",
    "DENO_CERT",
];
/// Reserved in any letter case.
const RESERVED_ANY_CASE: &[&str] = &["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY", "NO_PROXY"];
const RESERVED_PREFIXES: &[&str] = &["LC_", "LD_", "DYLD_", "BASH_FUNC_", "DIVIDER_"];

/// Checks an environment variable name for a key.
pub fn check_env(name: &str) -> Result<(), String> {
    let mut bytes = name.bytes();
    let first_ok = bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_');
    if !first_ok || name.len() > 128 || !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(format!(
            "{name:?} is not a variable name ([A-Za-z_][A-Za-z0-9_]*, at most 128)"
        ));
    }
    if name == "CLAUDE_CODE_OAUTH_TOKEN" {
        return Err("agent logins are managed by the agent itself, not the vault".into());
    }
    let upper = name.to_ascii_uppercase();
    if RESERVED.contains(&name)
        || RESERVED_ANY_CASE.contains(&upper.as_str())
        || RESERVED_PREFIXES.iter().any(|p| name.starts_with(p))
    {
        return Err(format!("{name} is reserved: Divider or the system sets it"));
    }
    Ok(())
}

/// Checks a key value: 1–16384 bytes, no NUL; hidden keys travel in an
/// HTTP header, so only printable ASCII and tab.
pub fn check_value(value: &str, mode: GrantMode) -> Result<(), String> {
    if value.is_empty() || value.len() > MAX_VALUE {
        return Err(format!("the value must have 1-{MAX_VALUE} bytes"));
    }
    if value.contains('\0') {
        return Err("the value contains a NUL byte".into());
    }
    if mode == GrantMode::Hidden
        && !value
            .bytes()
            .all(|b| b == b'\t' || (0x20..=0x7e).contains(&b))
    {
        return Err(
            "a hidden key must be printable ASCII (it is sent in an HTTP header); use env mode"
                .into(),
        );
    }
    Ok(())
}

/// A parsed host pattern: `*.example.com:443` → wildcard, `example.com`, 443.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Pattern {
    wildcard: bool,
    host: String,
    port: u16,
}

fn parse_port(s: &str) -> Result<u16, String> {
    match s.parse::<u16>() {
        Ok(p) if p > 0 => Ok(p),
        _ => Err(format!("{s:?} is not a port (1-65535)")),
    }
}

fn check_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 63
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !label.starts_with('-')
        && !label.ends_with('-')
}

fn parse_pattern(input: &str) -> Result<Pattern, String> {
    let s = input.trim().to_ascii_lowercase();
    if s.contains("://") || s.contains('/') {
        return Err(format!(
            "{input:?}: give a domain only (no scheme, no path), e.g. api.example.com"
        ));
    }
    if !s.is_ascii() {
        return Err(format!(
            "{input:?}: enter international domains in their xn-- (punycode) form"
        ));
    }
    // `[v6]` or `[v6]:port`.
    if let Some(rest) = s.strip_prefix('[') {
        let (addr, after) = rest
            .split_once(']')
            .ok_or_else(|| format!("{input:?}: missing ]"))?;
        let ip: Ipv6Addr = addr
            .parse()
            .map_err(|_| format!("{input:?} is not an IPv6 address"))?;
        let port = match after {
            "" => 443,
            p => parse_port(
                p.strip_prefix(':')
                    .ok_or_else(|| format!("{input:?}: bad port"))?,
            )?,
        };
        return Ok(Pattern {
            wildcard: false,
            host: format!("[{ip}]"),
            port,
        });
    }
    let (host, port) = match s.rsplit_once(':') {
        Some((h, p)) => (h.to_owned(), parse_port(p)?),
        None => (s.clone(), 443),
    };
    if host.parse::<Ipv4Addr>().is_ok() {
        return Ok(Pattern {
            wildcard: false,
            host,
            port,
        });
    }
    let (wildcard, domain) = match host.strip_prefix("*.") {
        Some(d) => (true, d.to_owned()),
        None => (false, host.clone()),
    };
    let labels: Vec<&str> = domain.split('.').collect();
    let numeric_tld = labels
        .last()
        .is_some_and(|l| l.bytes().all(|b| b.is_ascii_digit()));
    if domain.contains('*')
        || domain.len() > 253
        || numeric_tld
        || !labels.iter().all(|l| check_label(l))
    {
        return Err(format!(
            "{input:?} is not a domain pattern (api.example.com or *.example.com)"
        ));
    }
    if labels.len() < 2 {
        return Err(format!(
            "{input:?}: give at least two labels{}",
            if wildcard {
                " after *. (e.g. *.example.com)"
            } else {
                " (e.g. api.example.com)"
            }
        ));
    }
    Ok(Pattern {
        wildcard,
        host: domain,
        port,
    })
}

/// Validates a host pattern and returns its canonical form (lower case,
/// `:443` omitted).
pub fn normalize_host(pattern: &str) -> Result<String, String> {
    let p = parse_pattern(pattern)?;
    let star = if p.wildcard { "*." } else { "" };
    Ok(if p.port == 443 {
        format!("{star}{}", p.host)
    } else {
        format!("{star}{}:{}", p.host, p.port)
    })
}

/// Whether `pattern` allows `host:port` (`host` as in a CONNECT request,
/// IPv6 in brackets). `*.example.com` matches subdomains only.
pub fn host_matches(pattern: &str, host: &str, port: u16) -> bool {
    let Ok(p) = parse_pattern(pattern) else {
        return false;
    };
    if p.port != port {
        return false;
    }
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if p.wildcard {
        host.len() > p.host.len() + 1
            && host.ends_with(&p.host)
            && host.as_bytes()[host.len() - p.host.len() - 1] == b'.'
    } else {
        host == p.host
    }
}

/// Checks a method restriction: 1–9 distinct known methods, upper case.
pub fn check_methods(methods: &[String]) -> Result<(), String> {
    if methods.is_empty() || methods.len() > METHODS.len() {
        return Err("give 1-9 methods, or none for any".into());
    }
    for (i, m) in methods.iter().enumerate() {
        if !METHODS.contains(&m.as_str()) {
            return Err(format!("{m:?} is not one of {}", METHODS.join(" ")));
        }
        if methods[..i].contains(m) {
            return Err(format!("{m} is listed twice"));
        }
    }
    Ok(())
}

/// Checks a header name (RFC 9110 token characters).
pub fn check_header(name: &str) -> Result<(), String> {
    let token = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
    if name.is_empty() || name.len() > 128 || !name.bytes().all(token) {
        return Err(format!("{name:?} is not a header name"));
    }
    Ok(())
}

/// Checks a key's name (shown everywhere, never secret).
pub fn check_name(name: &str) -> Result<(), String> {
    let n = name.chars().count();
    if n == 0 || n > 64 || name.chars().any(char::is_control) {
        return Err("a key name has 1-64 characters and no control characters".into());
    }
    Ok(())
}

/// A hidden key without domains cannot be granted.
pub fn needs_domains(mode: GrantMode, hosts: &[String]) -> bool {
    mode == GrantMode::Hidden && hosts.is_empty()
}

/// Checks the rule fields shared by vault items and grants.
pub fn check_rules(
    mode: GrantMode,
    hosts: &[String],
    methods: Option<&[String]>,
    header: Option<&str>,
) -> Result<(), String> {
    match mode {
        GrantMode::Hidden => {
            if hosts.is_empty() {
                return Err("a hidden key needs at least one domain".into());
            }
            if hosts.len() > MAX_HOSTS {
                return Err(format!("at most {MAX_HOSTS} domains"));
            }
            for h in hosts {
                normalize_host(h)?;
            }
        }
        GrantMode::Env => {
            if !hosts.is_empty() || methods.is_some() || header.is_some() {
                return Err("an env-mode key has no domains, methods or header".into());
            }
        }
    }
    if let Some(m) = methods {
        check_methods(m)?;
    }
    if let Some(h) = header {
        check_header(h)?;
    }
    Ok(())
}

/// Why a grant is refused: the field and the reason (never the value).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejected {
    pub item: String,
    pub reason: String,
}

/// Checks one grant with the item rules.
pub fn check_grant(g: &Grant) -> Result<(), Rejected> {
    let reject = |reason: String| Rejected {
        item: g.item.clone(),
        reason,
    };
    if g.item.is_empty() || g.item.len() > 64 || g.project.is_empty() {
        return Err(reject("item and project are required".into()));
    }
    check_name(&g.name).map_err(reject)?;
    check_env(&g.env).map_err(reject)?;
    check_value(g.value.expose(), g.mode).map_err(reject)?;
    check_rules(g.mode, &g.hosts, g.methods.as_deref(), g.header.as_deref()).map_err(reject)?;
    Ok(())
}

/// Checks a session's grants: each valid, at most 32, `env` unique (with
/// `taken`, the names of grants inherited from the parent).
pub fn check_grants(grants: &[Grant], taken: &[&str]) -> Result<(), Rejected> {
    if grants.len() + taken.len() > MAX_GRANTS {
        return Err(Rejected {
            item: String::new(),
            reason: format!("at most {MAX_GRANTS} keys per session"),
        });
    }
    for (i, g) in grants.iter().enumerate() {
        check_grant(g)?;
        if taken.contains(&g.env.as_str()) || grants[..i].iter().any(|o| o.env == g.env) {
            return Err(Rejected {
                item: g.item.clone(),
                reason: format!("two keys use the variable {}", g.env),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::Secret;

    fn grant(env: &str, mode: GrantMode, value: &str, hosts: &[&str]) -> Grant {
        Grant {
            item: format!("item-{env}"),
            version: 1,
            name: env.into(),
            env: env.into(),
            mode,
            value: Secret::new(value.into()),
            project: "/p".into(),
            hosts: hosts.iter().map(|h| h.to_string()).collect(),
            methods: None,
            header: None,
        }
    }

    #[test]
    fn env_names_and_reserved_ones() {
        for ok in ["OPENAI_API_KEY", "_X", "a1", "GH_TOKEN"] {
            assert!(check_env(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "1A",
            "A-B",
            "A B",
            "PATH",
            "HOME",
            "https_proxy",
            "Https_Proxy",
            "NO_PROXY",
            "LC_ALL",
            "LD_PRELOAD",
            "DYLD_INSERT_LIBRARIES",
            "BASH_FUNC_x%%",
            "DIVIDER_SOCKET",
            "SSL_CERT_FILE",
            "NODE_OPTIONS",
            "NODE_EXTRA_CA_CERTS",
        ] {
            assert!(check_env(bad).is_err(), "{bad}");
        }
        assert!(
            check_env("CLAUDE_CODE_OAUTH_TOKEN")
                .unwrap_err()
                .contains("agent logins")
        );
        assert!(check_env(&"A".repeat(128)).is_ok());
        assert!(check_env(&"A".repeat(129)).is_err());
    }

    #[test]
    fn values_by_mode() {
        assert!(check_value("sk-ant-abc\tdef", GrantMode::Hidden).is_ok());
        assert!(check_value("line\r\nInjected: x", GrantMode::Hidden).is_err());
        assert!(check_value("a\nb", GrantMode::Hidden).is_err());
        assert!(check_value("a\nb", GrantMode::Env).is_ok());
        assert!(check_value("zażółć", GrantMode::Hidden).is_err());
        assert!(check_value("zażółć", GrantMode::Env).is_ok());
        assert!(check_value("", GrantMode::Env).is_err());
        assert!(check_value("a\0b", GrantMode::Env).is_err());
        assert!(check_value(&"x".repeat(MAX_VALUE + 1), GrantMode::Env).is_err());
    }

    #[test]
    fn host_patterns() {
        assert_eq!(normalize_host("API.OpenAI.com").unwrap(), "api.openai.com");
        assert_eq!(
            normalize_host("api.example.com:443").unwrap(),
            "api.example.com"
        );
        assert_eq!(
            normalize_host("*.example.com:8443").unwrap(),
            "*.example.com:8443"
        );
        assert_eq!(normalize_host("127.0.0.1:9000").unwrap(), "127.0.0.1:9000");
        assert_eq!(normalize_host("[::1]:8443").unwrap(), "[::1]:8443");
        for bad in [
            "*",
            "*.com",
            "com",
            "localhost",
            "a.*.com",
            "*.*.example.com",
            "https://api.example.com",
            "api.example.com/v1",
            "api.example.com:0",
            "api.example.com:70000",
            "-a.example.com",
            "*.127.0.0.1",
            "zażółć.pl",
            "",
        ] {
            assert!(normalize_host(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn matching() {
        assert!(host_matches("api.openai.com", "api.openai.com", 443));
        assert!(host_matches("api.openai.com", "API.OPENAI.COM", 443));
        assert!(!host_matches("api.openai.com", "api.openai.com", 8443));
        assert!(!host_matches("api.openai.com", "evil-api.openai.com", 443));
        assert!(host_matches("*.example.com", "a.example.com", 443));
        assert!(host_matches("*.example.com", "a.b.example.com", 443));
        assert!(!host_matches("*.example.com", "example.com", 443));
        assert!(!host_matches("*.example.com", "badexample.com", 443));
        assert!(host_matches("example.com:8443", "example.com", 8443));
        assert!(!host_matches("example.com:8443", "example.com", 443));
        assert!(host_matches("127.0.0.1:9000", "127.0.0.1", 9000));
        assert!(!host_matches("127.0.0.1:9000", "127.0.0.2", 9000));
        assert!(host_matches("[::1]", "[::1]", 443));
        assert!(!host_matches("*", "anything.com", 443));
        assert!(!host_matches("*.com", "anything.com", 443));
    }

    #[test]
    fn methods_header_and_rules() {
        assert!(check_methods(&["GET".into(), "POST".into()]).is_ok());
        assert!(check_methods(&["get".into()]).is_err());
        assert!(check_methods(&["GET".into(), "GET".into()]).is_err());
        assert!(check_methods(&[]).is_err());
        assert!(check_header("x-api-key").is_ok());
        assert!(check_header("Authorization").is_ok());
        assert!(check_header("bad header").is_err());
        assert!(check_header("x:y").is_err());
        assert!(check_rules(GrantMode::Env, &["a.com".into()], None, None).is_err());
        assert!(check_rules(GrantMode::Hidden, &[], None, None).is_err());
        assert!(needs_domains(GrantMode::Hidden, &[]));
        assert!(!needs_domains(GrantMode::Env, &[]));
        let many: Vec<String> = (0..17).map(|i| format!("h{i}.example.com")).collect();
        assert!(check_rules(GrantMode::Hidden, &many, None, None).is_err());
    }

    #[test]
    fn grants_unique_and_bounded_and_never_echo_values() {
        let a = grant("A", GrantMode::Hidden, "secret-MARKER", &["a.example.com"]);
        let b = grant("B", GrantMode::Env, "x", &[]);
        assert!(check_grants(&[a.clone(), b.clone()], &[]).is_ok());
        let mut dup = b.clone();
        dup.env = "A".into();
        dup.item = "other".into();
        assert!(check_grants(&[a.clone(), dup], &[]).is_err());
        assert!(check_grants(std::slice::from_ref(&b), &["B"]).is_err());
        let many: Vec<Grant> = (0..33)
            .map(|i| grant(&format!("K{i}"), GrantMode::Env, "x", &[]))
            .collect();
        assert!(check_grants(&many, &[]).is_err());
        let bad = grant(
            "A",
            GrantMode::Hidden,
            "secret-MARKER\r\n",
            &["a.example.com"],
        );
        let e = check_grants(&[bad], &[]).unwrap_err();
        assert!(!e.reason.contains("MARKER"), "{e:?}");
    }
}
