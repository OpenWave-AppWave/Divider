//! Issue references (contracts/tracker.md "References") and the GitHub
//! repository of a git remote URL (research R5).

/// A parsed reference; accounts are resolved by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefInput {
    Jira {
        /// `jira@<name>:KEY`: the account's name in `trackers.toml`.
        account: Option<String>,
        /// From a browser URL: the site.
        site: Option<String>,
        key: String,
    },
    GitHub {
        /// `owner/repo`; `None` for `gh:#N` (from the repository's origin).
        repo: Option<String>,
        number: u32,
    },
}

/// Parses `input`; `bare` accepts a plain `PROJ-123` (CLI only).
pub fn parse(input: &str, bare: bool) -> Result<RefInput, String> {
    let s = input.trim();
    let bad = || format!("not an issue reference: {s}");
    if let Some(rest) = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
    {
        let rest = rest.split(['?', '#']).next().unwrap_or("");
        let (host, path) = rest.split_once('/').ok_or_else(bad)?;
        let host = host.to_ascii_lowercase();
        if host == "github.com" || host == "www.github.com" {
            let parts: Vec<&str> = path.trim_end_matches('/').split('/').collect();
            if let [owner, repo, "issues" | "pull", n] = parts[..] {
                let repo = format!("{owner}/{repo}");
                if check_repo(&repo) {
                    return Ok(RefInput::GitHub {
                        repo: Some(repo),
                        number: number(n).ok_or_else(bad)?,
                    });
                }
            }
            return Err(bad());
        }
        if divider_proto::task::check_jira_site(&host).is_ok()
            && let Some(key) = path.trim_end_matches('/').strip_prefix("browse/")
            && is_jira_key(key)
        {
            return Ok(RefInput::Jira {
                account: None,
                site: Some(host),
                key: key.to_owned(),
            });
        }
        return Err(bad());
    }
    if let Some(rest) = s.strip_prefix("jira") {
        let (account, key) = match rest.strip_prefix(':') {
            Some(key) => (None, key),
            None => {
                let rest = rest.strip_prefix('@').ok_or_else(bad)?;
                let (name, key) = rest.split_once(':').ok_or_else(bad)?;
                if !check_account_name(name) {
                    return Err(bad());
                }
                (Some(name.to_owned()), key)
            }
        };
        if !is_jira_key(key) {
            return Err(bad());
        }
        return Ok(RefInput::Jira {
            account,
            site: None,
            key: key.to_owned(),
        });
    }
    if let Some(rest) = s.strip_prefix("gh:").or_else(|| s.strip_prefix("github:")) {
        let (repo, n) = match rest.rsplit_once('#') {
            Some(("", n)) => (None, n),
            Some((repo, n)) => {
                if !check_repo(repo) {
                    return Err(bad());
                }
                (Some(repo.to_owned()), n)
            }
            None => (None, rest),
        };
        return Ok(RefInput::GitHub {
            repo,
            number: number(n).ok_or_else(bad)?,
        });
    }
    if bare && is_jira_key(s) {
        return Ok(RefInput::Jira {
            account: None,
            site: None,
            key: s.to_owned(),
        });
    }
    Err(bad())
}

/// `^[A-Z][A-Z0-9_]+-[1-9][0-9]*$`.
pub fn is_jira_key(s: &str) -> bool {
    let Some((project, n)) = s.split_once('-') else {
        return false;
    };
    let mut p = project.bytes();
    p.next().is_some_and(|b| b.is_ascii_uppercase())
        && project.len() >= 2
        && p.all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        && n.len() <= 10
        && n.bytes().next().is_some_and(|b| (b'1'..=b'9').contains(&b))
        && n.bytes().all(|b| b.is_ascii_digit())
}

/// `^[A-Za-z0-9-]{1,39}/[A-Za-z0-9._-]{1,100}$`.
pub fn check_repo(repo: &str) -> bool {
    let Some((owner, name)) = repo.split_once('/') else {
        return false;
    };
    (1..=39).contains(&owner.len())
        && owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && (1..=100).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && name != "."
        && name != ".."
}

/// `^[a-z0-9_-]{1,32}$` (contracts/config.md).
pub fn check_account_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// `1..=2^31`.
fn number(s: &str) -> Option<u32> {
    let n: u64 = s.parse().ok()?;
    (s.bytes().all(|b| b.is_ascii_digit()) && (1..=(1u64 << 31)).contains(&n)).then_some(n as u32)
}

/// A GitHub issue key: `owner/repo#N`.
pub fn github_key(repo: &str, number: u32) -> String {
    format!("{repo}#{number}")
}

/// Splits `owner/repo#N`.
pub fn split_github_key(key: &str) -> Option<(&str, u32)> {
    let (repo, n) = key.rsplit_once('#')?;
    (check_repo(repo)).then_some(())?;
    Some((repo, number(n)?))
}

/// `owner/repo` of a GitHub remote URL: `git@github.com:o/r(.git)`,
/// `https://github.com/o/r(.git)`, `ssh://git@github.com/o/r(.git)`.
pub fn github_remote(url: &str) -> Option<String> {
    let url = url.trim();
    let path = if let Some(p) = url.strip_prefix("git@github.com:") {
        p
    } else {
        let rest = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
            .or_else(|| url.strip_prefix("ssh://"))
            .or_else(|| url.strip_prefix("git://"))?;
        let rest = rest.rsplit_once('@').map_or(rest, |(_, r)| r);
        let (host, path) = rest.split_once('/')?;
        let host = host.split(':').next().unwrap_or("");
        if !host.eq_ignore_ascii_case("github.com") {
            return None;
        }
        path
    };
    let repo = path.trim_end_matches('/');
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    check_repo(repo).then(|| repo.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jira(account: Option<&str>, site: Option<&str>, key: &str) -> RefInput {
        RefInput::Jira {
            account: account.map(str::to_owned),
            site: site.map(str::to_owned),
            key: key.into(),
        }
    }

    fn gh(repo: Option<&str>, number: u32) -> RefInput {
        RefInput::GitHub {
            repo: repo.map(str::to_owned),
            number,
        }
    }

    #[test]
    fn reference_table() {
        let ok = [
            ("jira:PROJ-123", jira(None, None, "PROJ-123")),
            ("jira@acme:PROJ-1", jira(Some("acme"), None, "PROJ-1")),
            (
                "https://acme.atlassian.net/browse/PROJ-123?focusedCommentId=1#x",
                jira(None, Some("acme.atlassian.net"), "PROJ-123"),
            ),
            ("gh:owner/repo#12", gh(Some("owner/repo"), 12)),
            ("github:o-1/r.x_y#3", gh(Some("o-1/r.x_y"), 3)),
            ("gh:#12", gh(None, 12)),
            ("gh:12", gh(None, 12)),
            (
                "https://github.com/owner/repo/issues/12",
                gh(Some("owner/repo"), 12),
            ),
            (
                "https://github.com/owner/repo/pull/7/",
                gh(Some("owner/repo"), 7),
            ),
            ("  jira:AB_2-9  ", jira(None, None, "AB_2-9")),
        ];
        for (input, want) in ok {
            assert_eq!(parse(input, false), Ok(want), "{input}");
        }
        assert_eq!(parse("PROJ-5", true), Ok(jira(None, None, "PROJ-5")));
        for bad in [
            "PROJ-5",
            "jira:proj-1",
            "jira:P-1",
            "jira:PROJ-0",
            "jira:PROJ-01",
            "jira@Acme:PROJ-1",
            "gh:owner/repo#0",
            "gh:owner/repo#2147483649",
            "gh:own er/repo#1",
            "gh:o/..#1",
            "https://github.com/owner/repo/commits/1",
            "https://evil.com/browse/PROJ-1",
            "https://acme.atlassian.net/jira/PROJ-1",
            "",
            "hello",
        ] {
            assert!(parse(bad, false).is_err(), "{bad}");
        }
        assert!(
            parse("nonsense", false)
                .unwrap_err()
                .starts_with("not an issue reference")
        );
    }

    #[test]
    fn remotes() {
        for url in [
            "git@github.com:o/r.git",
            "git@github.com:o/r",
            "https://github.com/o/r.git",
            "https://github.com/o/r/",
            "ssh://git@github.com/o/r.git",
            "https://user:pw@github.com/o/r",
        ] {
            assert_eq!(github_remote(url).as_deref(), Some("o/r"), "{url}");
        }
        assert_eq!(github_remote("git@gitlab.com:o/r.git"), None);
        assert_eq!(github_remote("https://example.com/o/r"), None);
        assert_eq!(split_github_key("o/r#12"), Some(("o/r", 12)));
        assert_eq!(split_github_key("o/r"), None);
    }
}
