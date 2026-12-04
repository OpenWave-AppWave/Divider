//! `~/.divider/state/usage.json` (data-model.md "Stored file"): account
//! readings and, per session, where its usage is read from. No token
//! counts, no secrets; shared by every daemon of the host.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use divider_proto::rpc::AccountUsage;
use serde::{Deserialize, Serialize};

use super::account::AccountState;

const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredAccount {
    #[serde(flatten)]
    pub usage: AccountUsage,
    /// The email-only key an org account absorbs (a hash, not the email).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredSession {
    pub lineage: String,
    pub session: u64,
    pub agent: String,
    pub home: String,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub conversation_cost: BTreeMap<String, f64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    version: u32,
    #[serde(default)]
    accounts: Vec<StoredAccount>,
    #[serde(default)]
    sessions: Vec<StoredSession>,
}

fn read(path: &Path) -> File {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<File>(&b).ok())
        .filter(|f| f.version == VERSION)
        .unwrap_or_default()
}

/// Accounts (unexpired, valid) and this lineage's sessions.
pub fn load(path: &Path, lineage: &str, now_ms: u64) -> (Vec<AccountState>, Vec<StoredSession>) {
    let f = read(path);
    let accounts = f
        .accounts
        .into_iter()
        .filter_map(|a| AccountState::from_usage(a.usage, a.email_key))
        .filter(|a| !a.expired(now_ms))
        .collect();
    let sessions = f
        .sessions
        .into_iter()
        .filter(|s| s.lineage == lineage)
        .collect();
    (accounts, sessions)
}

/// Writes this daemon's accounts and sessions, keeping other daemons'
/// sessions and merging their accounts by the window rule (0600, atomic).
/// Keys in `gone` — accounts this daemon removed (rekeyed provisional,
/// folded email-only, expired) — are not taken back from the old file.
pub fn save(
    path: &Path,
    lineage: &str,
    accounts: &BTreeMap<String, AccountState>,
    gone: &HashSet<String>,
    sessions: Vec<StoredSession>,
    now_ms: u64,
) -> std::io::Result<()> {
    let old = read(path);
    let mut merged = accounts.clone();
    for a in old.accounts {
        if gone.contains(&a.usage.key) {
            continue;
        }
        if let Some(a) = AccountState::from_usage(a.usage, a.email_key) {
            match merged.get_mut(&a.id.key) {
                Some(mine) => {
                    mine.absorb(a);
                }
                None => {
                    merged.insert(a.id.key.clone(), a);
                }
            }
        }
    }
    let file = File {
        version: VERSION,
        accounts: merged
            .into_values()
            .filter(|a| !a.expired(now_ms))
            .map(|a| StoredAccount {
                email_key: a.id.email_key.clone(),
                usage: a.usage(),
            })
            .collect(),
        sessions: old
            .sessions
            .into_iter()
            .filter(|s| s.lineage != lineage)
            .chain(sessions)
            .collect(),
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec(&file).expect("json"))?;
    #[cfg(unix)]
    std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::super::account;
    use super::*;
    use divider_proto::rpc::{Billing, UsageSource};

    fn state(email: &str, pct: f64, at: u64) -> AccountState {
        let mut a = AccountState::new(
            account::anthropic("o", email, Some("max_20x"), Billing::Subscription),
            at,
        );
        a.update(
            account::window(
                300,
                None,
                pct,
                Some(at + 1000),
                at,
                UsageSource::ClaudeStatusline,
            )
            .unwrap(),
        );
        a
    }

    fn session(lineage: &str, id: u64) -> StoredSession {
        StoredSession {
            lineage: lineage.into(),
            session: id,
            agent: "claude".into(),
            home: "/h/.claude".into(),
            files: vec!["/h/.claude/projects/-p/a.jsonl".into()],
            conversation_cost: [("a".to_owned(), 1.5)].into(),
        }
    }

    #[test]
    fn round_trip_lineage_filter_and_merge_with_other_daemons() {
        let t = super::super::testutil::TempDir::new("store");
        let path = t.path().join("state/usage.json");
        let a = state("e@x", 10.0, 1_000);
        let mine: BTreeMap<_, _> = [(a.id.key.clone(), a.clone())].into();
        save(
            &path,
            "L1",
            &mine,
            &HashSet::new(),
            vec![session("L1", 7)],
            2_000,
        )
        .unwrap();
        // Another daemon (lineage L2) writes a newer reading of the account.
        let newer = state("e@x", 20.0, 1_500);
        save(
            &path,
            "L2",
            &[(newer.id.key.clone(), newer)].into(),
            &HashSet::new(),
            vec![session("L2", 3)],
            2_000,
        )
        .unwrap();
        let (accounts, sessions) = load(&path, "L1", 2_000);
        assert_eq!(accounts.len(), 1);
        assert_eq!(
            accounts[0].windows[&(300, None)].used_pct,
            20.0,
            "freshest wins"
        );
        assert_eq!(accounts[0].id.email_key, a.id.email_key);
        assert_eq!(sessions, [session("L1", 7)], "only this lineage");
        assert_eq!(load(&path, "L3", 2_000).1, []);
        // Expired accounts are dropped at load.
        assert!(
            load(&path, "L1", 1_500 + account::EXPIRE_MS + 1)
                .0
                .is_empty()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        // Nothing token-like or readable identity in the file.
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("e@x") && !text.contains("input"), "{text}");
        // An account this daemon removed is not taken back from the file.
        let gone: HashSet<String> = [a.id.key.clone()].into();
        save(&path, "L1", &BTreeMap::new(), &gone, Vec::new(), 2_000).unwrap();
        assert!(load(&path, "L1", 2_000).0.is_empty());
    }

    #[test]
    fn unknown_version_is_ignored() {
        let t = super::super::testutil::TempDir::new("store-v");
        let path = t.path().join("usage.json");
        std::fs::write(&path, r#"{"version": 9, "accounts": [{"bad": 1}]}"#).unwrap();
        assert_eq!(load(&path, "L", 0).0.len(), 0);
        std::fs::write(&path, "garbage").unwrap();
        save(&path, "L", &BTreeMap::new(), &HashSet::new(), Vec::new(), 0).unwrap();
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("\"version\":1")
        );
    }
}
