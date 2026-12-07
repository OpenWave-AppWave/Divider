//! GitHub Releases as an update source (spec 023 contracts/client-github.md
//! "Locate"): stable from the `releases/latest` web redirect (no API
//! request), preview from one REST list request; everything else by tag.

use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;

use super::feed::Location;
use super::fetch;
use super::{Channel, UntrustedReason, UpdateError};

/// The repository releases come from (install scripts carry the same).
pub const GITHUB_REPO: &str = "OpenWave-AppWave/Divider";
/// The REST release list (preview channel).
const LIST_LIMIT: u64 = 4 * 1024 * 1024;

/// `https://github.com/<repo>/releases/download/<tag>/`: every file of a
/// GitHub list must live here.
pub(crate) fn download_base(tag: &str) -> String {
    format!("https://github.com/{GITHUB_REPO}/releases/download/{tag}/")
}

/// The release list of `tag`.
pub(crate) fn manifest(tag: &str) -> Location {
    Location::Http(format!("{}manifest.json", download_base(tag)))
}

/// The tag of the newest release of `channel`.
pub(crate) fn locate(channel: Channel) -> Result<String, UpdateError> {
    match channel {
        Channel::Stable => {
            let url = format!("https://github.com/{GITHUB_REPO}/releases/latest");
            let (code, redirect) = fetch::redirect_probe(&url)?;
            stable_tag(code, &redirect)
        }
        Channel::Preview => {
            let url = format!("https://api.github.com/repos/{GITHUB_REPO}/releases?per_page=10");
            let (code, headers, body) = fetch::api_get(&url, LIST_LIMIT)?;
            match code {
                200 => newest_tag(&body)?.ok_or(UpdateError::NoRelease {
                    channel: Channel::Preview,
                }),
                403 | 429 => Err(rate_limited(&headers, now())),
                _ => Err(UpdateError::Unreachable(format!(
                    "api.github.com answered {code}"
                ))),
            }
        }
    }
}

/// A Divider release tag: `v` + a semantic version.
fn is_tag(tag: &str) -> bool {
    tag.strip_prefix('v')
        .is_some_and(|v| divider_proto::version::cmp(v, v).is_some())
}

/// The stable tag from the `releases/latest` answer.
pub(crate) fn stable_tag(code: u16, redirect: &str) -> Result<String, UpdateError> {
    let releases = format!("https://github.com/{GITHUB_REPO}/releases");
    match code {
        302 if redirect == releases => Err(UpdateError::NoRelease {
            channel: Channel::Stable,
        }),
        302 => {
            let Some(tag) = redirect
                .strip_prefix(&releases)
                .and_then(|r| r.strip_prefix("/tag/"))
                .filter(|t| !t.is_empty() && !t.contains(['/', '?', '#']))
            else {
                return Err(UpdateError::Unreachable(format!(
                    "github.com answered {code}"
                )));
            };
            let tag = super::feed::percent_decode(tag).unwrap_or_else(|| tag.to_owned());
            if !is_tag(&tag) {
                return Err(UpdateError::Untrusted(UntrustedReason::BadManifest(
                    format!(
                        "latest release tag {:?} is not a Divider version",
                        tag.chars().take(64).collect::<String>()
                    ),
                )));
            }
            Ok(tag)
        }
        403 | 429 => Err(UpdateError::RateLimited { reset_epoch: None }),
        _ => Err(UpdateError::Unreachable(format!(
            "github.com answered {code}"
        ))),
    }
}

#[derive(Deserialize)]
struct ListedRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<ListedAsset>,
}

#[derive(Deserialize)]
struct ListedAsset {
    name: String,
}

/// The highest-version published release that carries a signed list.
pub(crate) fn newest_tag(body: &[u8]) -> Result<Option<String>, UpdateError> {
    let list: Vec<ListedRelease> = serde_json::from_slice(body).map_err(|_| {
        UpdateError::Unreachable("GitHub returned an unexpected release list".into())
    })?;
    let has = |r: &ListedRelease, name: &str| r.assets.iter().any(|a| a.name == name);
    Ok(list
        .into_iter()
        .filter(|r| {
            !r.draft
                && is_tag(&r.tag_name)
                && has(r, "manifest.json")
                && has(r, "manifest.json.minisig")
        })
        .map(|r| r.tag_name)
        .max_by(|a, b| {
            divider_proto::version::cmp(&a[1..], &b[1..]).unwrap_or(std::cmp::Ordering::Equal)
        }))
}

/// A `403`/`429` from the REST API, with the time the limit resets.
pub(crate) fn rate_limited(headers: &str, now: u64) -> UpdateError {
    let header = |name: &str| {
        headers.lines().rev().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case(name)
                .then(|| v.trim().to_owned())
        })
    };
    let number = |name: &str| header(name).and_then(|v| v.parse::<u64>().ok());
    let reset_epoch = if header("x-ratelimit-remaining").as_deref() == Some("0") {
        number("x-ratelimit-reset")
    } else {
        number("retry-after").map(|s| now + s)
    };
    UpdateError::RateLimited { reset_epoch }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
