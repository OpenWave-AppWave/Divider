//! The product version (spec 013 data-model.md "Version"): one build-time
//! value for install ids, `hello`, `--version` and update ordering.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

/// A release channel (spec 013): `stable`, or `preview` (pre-releases of
/// the next stable; preview also carries every newer stable).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Stable,
    Preview,
}

impl Channel {
    pub fn as_str(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Preview => "preview",
        }
    }

    /// The channel a version belongs to (spec 023): `Preview` for a SemVer
    /// pre-release, else `Stable` (also for unparsable text).
    pub fn of(version: &str) -> Channel {
        match semver::Version::parse(version) {
            Ok(v) if !v.pre.is_empty() => Channel::Preview,
            _ => Channel::Stable,
        }
    }
}

/// The channel used when nothing is saved: the one this build belongs to.
pub fn default_channel() -> Channel {
    Channel::of(VERSION)
}

impl std::str::FromStr for Channel {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "stable" => Ok(Channel::Stable),
            "preview" => Ok(Channel::Preview),
            _ => Err(format!("unknown channel {s:?} (stable or preview)")),
        }
    }
}

impl std::fmt::Display for Channel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `DIVIDER_VERSION` at build time (set by `scripts/release.sh`), else the
/// workspace version.
pub const VERSION: &str = match option_env!("DIVIDER_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

/// SemVer 2.0 precedence of `a` and `b` (build metadata ignored); `None`
/// when either does not parse, so garbage is never "newer".
pub fn cmp(a: &str, b: &str) -> Option<Ordering> {
    let a = semver::Version::parse(a).ok()?;
    let b = semver::Version::parse(b).ok()?;
    Some(a.cmp_precedence(&b))
}

/// `candidate` is strictly newer than `running`.
pub fn newer(candidate: &str, running: &str) -> bool {
    cmp(candidate, running) == Some(Ordering::Greater)
}

/// The version updates are compared against: [`VERSION`]; debug builds
/// honour `DIVIDER_UPDATE_TEST_RUNNING` (end-to-end tests only).
pub fn running() -> String {
    #[cfg(debug_assertions)]
    if let Ok(v) = std::env::var("DIVIDER_UPDATE_TEST_RUNNING")
        && !v.is_empty()
    {
        return v;
    }
    VERSION.to_owned()
}

/// The version part of an instance name (`<version>-<sha16>`).
pub fn of_instance(instance: &str) -> &str {
    instance.rsplit_once('-').map_or(instance, |(v, _)| v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_follows_semver() {
        let order = [
            "0.3.0-preview.9",
            "0.3.0-preview.10",
            "0.3.0",
            "0.3.1-preview.1",
            "0.3.1",
            "1.0.0",
        ];
        for pair in order.windows(2) {
            assert!(newer(pair[1], pair[0]), "{} > {}", pair[1], pair[0]);
            assert!(!newer(pair[0], pair[1]), "{} < {}", pair[0], pair[1]);
        }
        assert_eq!(cmp("0.3.0+abc", "0.3.0+def"), Some(Ordering::Equal));
        assert!(!newer("0.3.0+b", "0.3.0"));
    }

    #[test]
    fn garbage_is_never_newer() {
        for bad in ["", "v1.0.0", "1.0", "1.0.0.0", "latest", "1.0.0-"] {
            assert_eq!(cmp(bad, "0.0.1"), None, "{bad:?}");
            assert!(!newer(bad, "0.0.1"));
            assert!(!newer("9.9.9", bad));
        }
    }

    #[test]
    fn instance_version_part() {
        assert_eq!(
            of_instance("0.3.0-preview.4-0123456789abcdef"),
            "0.3.0-preview.4"
        );
        assert_eq!(of_instance("0.0.1-dev"), "0.0.1");
    }

    #[test]
    fn channel_of_a_version() {
        assert_eq!(Channel::of("0.0.1-preview.300"), Channel::Preview);
        assert_eq!(Channel::of("1.0.0-rc.1"), Channel::Preview);
        assert_eq!(Channel::of("0.1.0"), Channel::Stable);
        assert_eq!(Channel::of("garbage"), Channel::Stable);
    }
}
