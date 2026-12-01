//! Domain suggestions for well-known key names (spec 010 research R15); the
//! owner confirms them.

const HINTS: &[(&str, &[&str])] = &[
    ("OPENAI_API_KEY", &["api.openai.com"]),
    ("ANTHROPIC_API_KEY", &["api.anthropic.com"]),
    ("GITHUB_TOKEN", &["api.github.com", "github.com"]),
    ("GH_TOKEN", &["api.github.com", "github.com"]),
    ("GITLAB_TOKEN", &["gitlab.com"]),
    ("GEMINI_API_KEY", &["generativelanguage.googleapis.com"]),
    ("GOOGLE_API_KEY", &["generativelanguage.googleapis.com"]),
    ("MISTRAL_API_KEY", &["api.mistral.ai"]),
    ("GROQ_API_KEY", &["api.groq.com"]),
    ("OPENROUTER_API_KEY", &["openrouter.ai"]),
    ("HF_TOKEN", &["huggingface.co"]),
    ("STRIPE_SECRET_KEY", &["api.stripe.com"]),
    ("STRIPE_API_KEY", &["api.stripe.com"]),
    ("SENTRY_AUTH_TOKEN", &["sentry.io"]),
    ("SLACK_BOT_TOKEN", &["slack.com"]),
    ("CLOUDFLARE_API_TOKEN", &["api.cloudflare.com"]),
];

/// Suggested domains for variable `env` (empty when unknown).
pub fn suggest(env: &str) -> Vec<String> {
    HINTS
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(env))
        .map(|(_, hosts)| hosts.iter().map(|h| (*h).to_owned()).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn known_and_unknown_and_all_valid() {
        assert_eq!(super::suggest("ANTHROPIC_API_KEY"), ["api.anthropic.com"]);
        assert_eq!(super::suggest("gh_token")[0], "api.github.com");
        assert!(super::suggest("MY_THING").is_empty());
        for (_, hosts) in super::HINTS {
            for h in *hosts {
                divider_proto::vault::normalize_host(h).unwrap();
            }
        }
    }
}
