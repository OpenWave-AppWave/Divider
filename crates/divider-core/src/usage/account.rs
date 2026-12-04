//! Accounts (research R8): non-secret keys, readable labels and the window
//! update rule (data-model.md AccountState).

use std::collections::BTreeMap;

use divider_proto::rpc::{AccountUsage, Billing, LimitWindow, Merge};
use sha2::{Digest, Sha256};

/// Accounts without a reading for this long are dropped.
pub const EXPIRE_MS: u64 = 8 * 24 * 3600 * 1000;
const MAX_WINDOWS: usize = 16;
const MAX_LABEL: usize = 80;

/// `ak_` + 16 hex digits of sha256(family "\n" identity).
pub fn key(family: &str, identity: &str) -> String {
    let d = Sha256::digest(format!("{family}\n{identity}"));
    let hex: String = d[..8].iter().map(|b| format!("{b:02x}")).collect();
    format!("ak_{hex}")
}

/// What an account is, as far as an official tool told us.
#[derive(Debug, Clone, PartialEq)]
pub struct Identity {
    pub key: String,
    pub provider: String,
    pub label: String,
    pub plan: Option<String>,
    pub billing: Billing,
    pub merge: Merge,
    /// The email-only key this account absorbs (Anthropic org accounts).
    pub email_key: Option<String>,
}

/// Anthropic account with organisation and email.
pub fn anthropic(org_id: &str, email: &str, plan: Option<&str>, billing: Billing) -> Identity {
    let email = email.to_lowercase();
    Identity {
        key: key("anthropic", &format!("{org_id}\n{email}")),
        provider: "anthropic".into(),
        label: label("Claude", plan, Some(&email)),
        plan: plan.map(str::to_owned),
        billing,
        merge: Merge::Global,
        email_key: Some(anthropic_email_key(&email)),
    }
}

/// The key of an Anthropic account known only by its email (omp history).
pub fn anthropic_email_key(email: &str) -> String {
    key("anthropic", &format!("email\n{}", email.to_lowercase()))
}

pub fn anthropic_email_only(email: &str, plan: Option<&str>) -> Identity {
    Identity {
        key: anthropic_email_key(email),
        provider: "anthropic".into(),
        label: label("Claude", plan, Some(email)),
        plan: plan.map(str::to_owned),
        billing: Billing::Subscription,
        merge: Merge::Global,
        email_key: None,
    }
}

/// OpenAI (ChatGPT/Codex) account by email.
pub fn openai(email: &str, plan: Option<&str>, billing: Billing) -> Identity {
    Identity {
        key: key("openai", &email.to_lowercase()),
        provider: "openai".into(),
        label: label("Codex", plan, Some(email)),
        plan: plan.map(str::to_owned),
        billing,
        merge: Merge::Global,
        email_key: None,
    }
}

/// Another omp provider's account.
pub fn other(provider: &str, id: &str, plan: Option<&str>) -> Identity {
    Identity {
        key: key(provider, &format!("{provider}\n{}", id.to_lowercase())),
        provider: provider.to_owned(),
        label: label(provider, plan, id.contains('@').then_some(id)),
        plan: plan.map(str::to_owned),
        billing: Billing::Unknown,
        merge: Merge::Global,
        email_key: None,
    }
}

/// An account whose identity is unknown: scoped to this host and folder.
pub fn fallback(provider: &str, host: &str, folder: &str) -> Identity {
    let name = match provider {
        "anthropic" => "Claude",
        "openai" => "Codex",
        p => p,
    };
    let short = folder
        .rsplit(['/', '\\'])
        .find(|s| !s.is_empty())
        .unwrap_or(folder);
    Identity {
        key: key(provider, &format!("local\n{host}\n{folder}")),
        provider: provider.to_owned(),
        label: clip(&format!("{name} · {short} on {host}")),
        plan: None,
        billing: Billing::Unknown,
        merge: Merge::Host,
        email_key: None,
    }
}

/// `Claude Max 20x · m…@d…`.
fn label(name: &str, plan: Option<&str>, email: Option<&str>) -> String {
    let mut s = name.to_owned();
    if let Some(p) = plan.filter(|p| !p.is_empty()) {
        s.push(' ');
        s.push_str(&pretty_plan(p));
    }
    if let Some(e) = email {
        s.push_str(" · ");
        s.push_str(&mask_email(e));
    }
    clip(&s)
}

/// `max_20x` → `Max 20x`.
pub fn pretty_plan(plan: &str) -> String {
    let words = plan.replace(['_', '-'], " ");
    let mut c = words.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// `mark@divider.dev` → `m…@d…`.
pub fn mask_email(e: &str) -> String {
    let (user, domain) = e.split_once('@').unwrap_or((e, ""));
    let first = |s: &str| s.chars().next().map(String::from).unwrap_or_default();
    if domain.is_empty() {
        format!("{}…", first(user))
    } else {
        format!("{}…@{}…", first(user), first(domain))
    }
}

fn clip(s: &str) -> String {
    s.chars().take(MAX_LABEL).collect()
}

/// A scope is `[A-Za-z0-9_.-]{1,32}`.
pub fn valid_scope(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

/// A window from a source, checked and clamped; `None` when unusable.
pub fn window(
    minutes: i64,
    scope: Option<&str>,
    used_pct: f64,
    resets_ms: Option<u64>,
    observed_ms: u64,
    source: divider_proto::rpc::UsageSource,
) -> Option<LimitWindow> {
    if !(1..=525_600).contains(&minutes) || !used_pct.is_finite() {
        return None;
    }
    Some(LimitWindow {
        minutes: minutes as u32,
        scope: scope.filter(|s| valid_scope(s)).map(str::to_owned),
        used_pct: used_pct.clamp(0.0, 100.0) as f32,
        resets_ms,
        observed_ms,
        source,
    })
}

type WindowId = (u32, Option<String>);

/// One account's latest readings.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountState {
    pub id: Identity,
    pub windows: BTreeMap<WindowId, LimitWindow>,
    /// Newest reading or identity time.
    pub observed_ms: u64,
}

impl AccountState {
    pub fn new(id: Identity, observed_ms: u64) -> Self {
        Self {
            id,
            windows: BTreeMap::new(),
            observed_ms,
        }
    }

    /// The window rule: a reading replaces a window when it is not older;
    /// `true` when something changed.
    pub fn update(&mut self, w: LimitWindow) -> bool {
        let id = (w.minutes, w.scope.clone());
        match self.windows.get(&id) {
            Some(old) if old.observed_ms > w.observed_ms || *old == w => return false,
            None if self.windows.len() >= MAX_WINDOWS => return false,
            _ => {}
        }
        self.observed_ms = self.observed_ms.max(w.observed_ms);
        self.windows.insert(id, w);
        true
    }

    /// Takes another record of the same account (rekey, relay, store).
    pub fn absorb(&mut self, other: AccountState) -> bool {
        let mut changed = false;
        for w in other.windows.into_values() {
            changed |= self.update(w);
        }
        self.observed_ms = self.observed_ms.max(other.observed_ms);
        changed
    }

    /// Replaces the descriptive fields (a newer identity reading).
    pub fn set_identity(&mut self, id: Identity, observed_ms: u64) -> bool {
        self.observed_ms = self.observed_ms.max(observed_ms);
        let changed = self.id != id;
        self.id = id;
        changed
    }

    pub fn expired(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.observed_ms) > EXPIRE_MS
    }

    pub fn usage(&self) -> AccountUsage {
        AccountUsage {
            key: self.id.key.clone(),
            provider: self.id.provider.clone(),
            label: self.id.label.clone(),
            plan: self.id.plan.clone(),
            billing: self.id.billing,
            merge: self.id.merge,
            windows: self.windows.values().cloned().collect(),
            observed_ms: self.observed_ms,
        }
    }

    /// From a stored or relayed record.
    pub fn from_usage(u: AccountUsage, email_key: Option<String>) -> Option<Self> {
        if !valid_key(&u.key) {
            return None;
        }
        let mut s = AccountState::new(
            Identity {
                key: u.key,
                provider: u.provider,
                label: clip(&u.label),
                plan: u.plan,
                billing: u.billing,
                merge: u.merge,
                email_key,
            },
            u.observed_ms,
        );
        for w in u.windows {
            if let Some(w) = window(
                i64::from(w.minutes),
                w.scope.as_deref(),
                f64::from(w.used_pct),
                w.resets_ms,
                w.observed_ms,
                w.source,
            ) {
                s.update(w);
            }
        }
        Some(s)
    }
}

/// `ak_` + 16 lowercase hex digits.
pub fn valid_key(k: &str) -> bool {
    k.strip_prefix("ak_").is_some_and(|h| {
        h.len() == 16
            && h.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// Folds each email-only Anthropic account into the one org account with
/// the same email, when exactly one exists; returns the keys removed.
pub fn fold_email_only(accounts: &mut BTreeMap<String, AccountState>) -> Vec<String> {
    let mut removed = Vec::new();
    let email_only: Vec<String> = accounts
        .keys()
        .filter(|k| {
            accounts
                .values()
                .any(|a| a.id.email_key.as_deref() == Some(k.as_str()))
        })
        .cloned()
        .collect();
    for k in email_only {
        let owners: Vec<String> = accounts
            .values()
            .filter(|a| a.id.email_key.as_deref() == Some(k.as_str()))
            .map(|a| a.id.key.clone())
            .collect();
        if let [owner] = owners.as_slice()
            && let Some(e) = accounts.remove(&k)
        {
            accounts.get_mut(owner).expect("owner").absorb(e);
            removed.push(k);
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use divider_proto::rpc::UsageSource;

    fn w(minutes: i64, pct: f64, observed: u64) -> LimitWindow {
        window(
            minutes,
            None,
            pct,
            None,
            observed,
            UsageSource::ClaudeStatusline,
        )
        .unwrap()
    }

    #[test]
    fn keys_are_stable_hashes_of_identity_and_never_contain_it() {
        let a = anthropic(
            "org-1",
            "Mark@Example.com",
            Some("max_20x"),
            Billing::Subscription,
        );
        let b = anthropic("org-1", "mark@example.com", None, Billing::Unknown);
        assert_eq!(a.key, b.key);
        assert!(valid_key(&a.key) && !a.key.contains("mark"));
        assert_eq!(a.label, "Claude Max 20x · m…@e…");
        assert_ne!(
            a.key,
            anthropic("org-2", "mark@example.com", None, Billing::Unknown).key
        );
        assert_eq!(
            a.email_key.as_deref(),
            Some(anthropic_email_key("MARK@example.com").as_str())
        );
        assert_ne!(
            openai("mark@example.com", None, Billing::Unknown).key,
            a.key
        );
        let o = other("zai", "Acct-9", Some("pro"));
        assert_eq!(o.key, key("zai", "zai\nacct-9"));
        let h1 = fallback("anthropic", "vps", "/home/kc/.claude");
        let h2 = fallback("anthropic", "laptop", "/home/kc/.claude");
        assert_ne!(h1.key, h2.key);
        assert_eq!(h1.merge, Merge::Host);
        assert_eq!(h1.label, "Claude · .claude on vps");
    }

    #[test]
    fn newer_or_equal_readings_replace_and_omitted_windows_stay() {
        let id = anthropic("o", "e@x", None, Billing::Subscription);
        let mut a = AccountState::new(id, 0);
        assert!(a.update(w(300, 10.0, 100)));
        assert!(a.update(w(10080, 50.0, 100)));
        assert!(!a.update(w(300, 99.0, 50)), "older reading ignored");
        assert!(a.update(w(300, 20.0, 100)), "equal time replaces");
        assert!(a.update(w(300, 30.0, 200)));
        assert_eq!(a.windows.len(), 2, "the weekly window stays");
        assert_eq!(a.windows[&(300, None)].used_pct, 30.0);
        assert_eq!(a.observed_ms, 200);
        assert!(window(0, None, 1.0, None, 1, UsageSource::Omp).is_none());
        assert_eq!(
            window(5, None, 140.0, None, 1, UsageSource::Omp)
                .unwrap()
                .used_pct,
            100.0
        );
        assert_eq!(
            window(5, Some("bad scope!"), 1.0, None, 1, UsageSource::Omp)
                .unwrap()
                .scope,
            None
        );
    }

    #[test]
    fn accounts_expire_after_eight_days_without_a_reading() {
        let mut a = AccountState::new(anthropic("o", "e@x", None, Billing::Unknown), 0);
        a.update(w(300, 1.0, 1_000));
        assert!(!a.expired(1_000 + EXPIRE_MS));
        assert!(a.expired(1_001 + EXPIRE_MS));
    }

    #[test]
    fn email_only_accounts_fold_into_the_single_org_account() {
        let mut m = BTreeMap::new();
        let e = AccountState {
            windows: [((300, None), w(300, 40.0, 10))].into(),
            ..AccountState::new(anthropic_email_only("e@x", None), 10)
        };
        m.insert(e.id.key.clone(), e.clone());
        assert!(fold_email_only(&mut m).is_empty(), "no org account yet");
        let org = AccountState::new(anthropic("o", "E@x", None, Billing::Subscription), 5);
        m.insert(org.id.key.clone(), org.clone());
        assert_eq!(fold_email_only(&mut m), vec![e.id.key.clone()]);
        assert_eq!(m.len(), 1);
        assert_eq!(m[&org.id.key].windows[&(300, None)].used_pct, 40.0);
        // Two org accounts with that email: no fold (never a wrong merge).
        let mut m = BTreeMap::new();
        m.insert(e.id.key.clone(), e.clone());
        for o in ["o1", "o2"] {
            let a = AccountState::new(anthropic(o, "e@x", None, Billing::Unknown), 1);
            m.insert(a.id.key.clone(), a);
        }
        assert!(fold_email_only(&mut m).is_empty());
    }

    #[test]
    fn absorb_never_sums() {
        let mut a = AccountState::new(fallback("openai", "h", "/c"), 0);
        a.update(w(300, 30.0, 10));
        let mut b = AccountState::new(openai("e@x", None, Billing::Unknown), 0);
        b.update(w(300, 40.0, 20));
        b.absorb(a);
        assert_eq!(b.windows[&(300, None)].used_pct, 40.0);
    }
}
