//! Per-model prices (data-model.md PriceTable): the shipped `prices.toml`,
//! with the owner's `<config>/divider/prices.toml` tried first.

use divider_proto::rpc::Tokens;
use serde::Deserialize;

const SHIPPED: &str = include_str!("prices.toml");

/// USD per million tokens of one model family.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Price {
    #[serde(rename = "match")]
    pub pattern: String,
    pub input: f64,
    pub output: f64,
    pub cache_write: f64,
    pub cache_read: f64,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub as_of: String,
}

impl Price {
    fn matches(&self, model: &str) -> bool {
        match self.pattern.strip_suffix('*') {
            Some(prefix) => model.starts_with(prefix),
            None => model == self.pattern,
        }
    }

    /// Cost of `t` tokens, USD.
    pub fn cost(&self, t: &Tokens) -> f64 {
        (t.input as f64 * self.input
            + t.output as f64 * self.output
            + t.cache_write as f64 * self.cache_write
            + t.cache_read as f64 * self.cache_read)
            / 1e6
    }

    fn valid(&self) -> bool {
        !self.pattern.is_empty()
            && [self.input, self.output, self.cache_write, self.cache_read]
                .iter()
                .all(|p| p.is_finite() && *p >= 0.0)
    }
}

#[derive(Debug, Deserialize)]
struct File {
    #[serde(default)]
    model: Vec<Price>,
}

/// Override entries first, then the shipped ones.
#[derive(Debug, Clone)]
pub struct Prices {
    entries: Vec<Price>,
}

impl Prices {
    /// The shipped table plus the owner's override file, if any.
    pub fn load() -> Prices {
        let path = crate::config_dir().map(|d| d.join("prices.toml"));
        let text = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok());
        Prices::with_override(text.as_deref(), |e| {
            if let Some(p) = &path {
                crate::log!("{} ignored: {e}", p.display());
            }
        })
    }

    pub fn with_override(text: Option<&str>, on_error: impl FnOnce(String)) -> Prices {
        let mut entries = Vec::new();
        if let Some(text) = text {
            match parse(text) {
                Ok(e) => entries = e,
                Err(e) => on_error(e),
            }
        }
        entries.extend(parse(SHIPPED).expect("shipped price table parses"));
        Prices { entries }
    }

    pub fn find(&self, model: &str) -> Option<&Price> {
        self.entries.iter().find(|p| p.matches(model))
    }
}

fn parse(text: &str) -> Result<Vec<Price>, String> {
    let file: File = toml::from_str(text).map_err(|e| e.to_string())?;
    match file.model.iter().find(|p| !p.valid()) {
        Some(bad) => Err(format!("invalid entry {:?}", bad.pattern)),
        None => Ok(file.model),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(input: u64, output: u64, cache_write: u64, cache_read: u64) -> Tokens {
        Tokens {
            input,
            output,
            cache_write,
            cache_read,
        }
    }

    #[test]
    fn specific_entries_win_and_prefixes_need_the_star() {
        let p = Prices::with_override(None, |_| panic!());
        assert_eq!(p.find("claude-opus-5-5").unwrap().input, 4.0);
        assert_eq!(p.find("claude-opus-5").unwrap().input, 5.0);
        assert_eq!(p.find("claude-opus-4-20250514").unwrap().input, 15.0);
        assert_eq!(p.find("gpt-5.4-mini").unwrap().input, 0.75);
        assert_eq!(p.find("gpt-5").unwrap().input, 1.25);
        // Exact entries do not match longer ids.
        assert!(p.find("gpt-5-codex").is_none());
        assert!(p.find("some-local-model").is_none());
    }

    #[test]
    fn override_first_and_invalid_override_ignored() {
        let o = "[[model]]\nmatch = \"claude-opus-5-5\"\ninput = 1.0\noutput = 2.0\n\
                 cache_write = 3.0\ncache_read = 4.0\n";
        let p = Prices::with_override(Some(o), |e| panic!("{e}"));
        assert_eq!(p.find("claude-opus-5-5").unwrap().input, 1.0);
        let mut logged = None;
        let bad = o.replace("1.0", "-1.0");
        let p = Prices::with_override(Some(&bad), |e| logged = Some(e));
        assert!(logged.is_some());
        assert_eq!(p.find("claude-opus-5-5").unwrap().input, 4.0);
        let mut logged = None;
        Prices::with_override(Some("[[model]\n"), |e| logged = Some(e));
        assert!(logged.is_some());
    }

    #[test]
    fn cost_is_tokens_times_price_per_million() {
        let p = Prices::with_override(None, |_| panic!());
        let opus = p.find("claude-opus-5-5").unwrap();
        // 1M input at $4, 0.5M output at $20, 2M cache write at $5, 10M read at $0.20.
        let c = opus.cost(&t(1_000_000, 500_000, 2_000_000, 10_000_000));
        assert!((c - (4.0 + 10.0 + 10.0 + 2.0)).abs() < 1e-9, "{c}");
    }

    #[test]
    fn every_shipped_entry_has_a_source_and_a_date() {
        for p in parse(SHIPPED).unwrap() {
            assert!(p.source.starts_with("https://"), "{}", p.pattern);
            assert_eq!(p.as_of.len(), 10, "{}", p.pattern);
            assert!(p.valid(), "{}", p.pattern);
        }
    }
}
