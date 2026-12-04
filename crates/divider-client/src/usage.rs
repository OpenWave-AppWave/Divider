//! Usage across hosts (spec 014 contracts/client-api.md, research R12):
//! accounts merged by key, each window from the freshest reading, never
//! summed; session figures per host. Pure, no I/O.

use std::collections::BTreeMap;
use std::time::Instant;

use divider_proto::rpc::{AccountUsage, Billing, LimitWindow, SessionUsage};

use crate::UsageEvent;

/// A reading counts as stale after this long.
pub const STALE_MS: u64 = 10 * 60 * 1000;

#[derive(Debug, Clone, PartialEq)]
struct HostUsage {
    now_ms: u64,
    received_at: Instant,
    accounts: BTreeMap<String, AccountUsage>,
    sessions: BTreeMap<u64, SessionUsage>,
}

impl HostUsage {
    /// The host's clock now, from its last `now_ms`.
    fn now_at(&self, at: Instant) -> u64 {
        self.now_ms
            .saturating_add(at.saturating_duration_since(self.received_at).as_millis() as u64)
    }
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

/// The last usage of every host (data-model.md UsageBoard).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageBoard {
    /// In the order hosts first reported (ties go to the first).
    hosts: Vec<(String, HostUsage)>,
}

/// One account over every host that reported it.
#[derive(Debug, Clone, PartialEq)]
pub struct MergedAccount {
    pub key: String,
    pub provider: String,
    pub label: String,
    pub plan: Option<String>,
    pub billing: Billing,
    pub windows: Vec<MergedWindow>,
    /// Every host that reported the account.
    pub hosts: Vec<String>,
}

/// A window and where its reading came from.
#[derive(Debug, Clone, PartialEq)]
pub struct MergedWindow {
    pub window: LimitWindow,
    pub host: String,
    pub age_ms: u64,
    pub is_reset: bool,
    pub is_stale: bool,
}

impl UsageBoard {
    pub fn apply(&mut self, host: &str, event: &UsageEvent) {
        self.apply_at(host, event, Instant::now());
    }

    pub fn apply_at(&mut self, host: &str, event: &UsageEvent, at: Instant) {
        let h = match self.hosts.iter_mut().position(|(n, _)| n == host) {
            Some(i) => &mut self.hosts[i].1,
            None => {
                self.hosts.push((
                    host.to_owned(),
                    HostUsage {
                        now_ms: 0,
                        received_at: at,
                        accounts: BTreeMap::new(),
                        sessions: BTreeMap::new(),
                    },
                ));
                &mut self.hosts.last_mut().expect("pushed").1
            }
        };
        h.received_at = at;
        match event {
            UsageEvent::Snapshot(s) => {
                h.now_ms = s.now_ms;
                h.accounts = s
                    .accounts
                    .iter()
                    .map(|a| (a.key.clone(), a.clone()))
                    .collect();
                h.sessions = s.sessions.iter().map(|s| (s.session, s.clone())).collect();
            }
            UsageEvent::Changed(c) => {
                h.now_ms = c.now_ms;
                for a in &c.accounts {
                    h.accounts.insert(a.key.clone(), a.clone());
                }
                for s in &c.sessions {
                    h.sessions.insert(s.session, s.clone());
                }
            }
        }
    }

    /// `status.removed`.
    pub fn remove_session(&mut self, host: &str, session: u64) {
        if let Some((_, h)) = self.hosts.iter_mut().find(|(n, _)| n == host) {
            h.sessions.remove(&session);
        }
    }

    /// The owner removed the host (offline hosts keep their records).
    pub fn forget(&mut self, host: &str) {
        self.hosts.retain(|(n, _)| n != host);
    }

    pub fn session(&self, host: &str, session: u64) -> Option<&SessionUsage> {
        self.hosts
            .iter()
            .find(|(n, _)| n == host)
            .and_then(|(_, h)| h.sessions.get(&session))
    }

    /// Every session record: (host, usage).
    pub fn sessions(&self) -> impl Iterator<Item = (&str, &SessionUsage)> {
        self.hosts
            .iter()
            .flat_map(|(n, h)| h.sessions.values().map(move |s| (n.as_str(), s)))
    }

    pub fn accounts(&self) -> Vec<MergedAccount> {
        self.accounts_at(Instant::now())
    }

    /// Accounts merged by key; ordered by provider (Anthropic, OpenAI,
    /// others), then label.
    pub fn accounts_at(&self, at: Instant) -> Vec<MergedAccount> {
        let mut by_key: BTreeMap<&str, (MergedAccount, u64)> = BTreeMap::new();
        for (host, h) in &self.hosts {
            let now = h.now_at(at);
            for a in h.accounts.values() {
                let entry = by_key.entry(a.key.as_str()).or_insert_with(|| {
                    (
                        MergedAccount {
                            key: a.key.clone(),
                            provider: a.provider.clone(),
                            label: a.label.clone(),
                            plan: a.plan.clone(),
                            billing: a.billing,
                            windows: Vec::new(),
                            hosts: Vec::new(),
                        },
                        a.observed_ms,
                    )
                });
                let (m, newest) = entry;
                if a.observed_ms > *newest {
                    *newest = a.observed_ms;
                    m.provider.clone_from(&a.provider);
                    m.label.clone_from(&a.label);
                    m.plan.clone_from(&a.plan);
                    m.billing = a.billing;
                }
                m.hosts.push(host.clone());
                for w in &a.windows {
                    let merged = MergedWindow {
                        window: w.clone(),
                        host: host.clone(),
                        age_ms: now.saturating_sub(w.observed_ms),
                        is_reset: w.resets_ms.is_some_and(|r| r <= now),
                        is_stale: now.saturating_sub(w.observed_ms) > STALE_MS,
                    };
                    match m.windows.iter_mut().find(|x| x.window.id() == w.id()) {
                        Some(x) if w.observed_ms > x.window.observed_ms => *x = merged,
                        Some(_) => {}
                        None => m.windows.push(merged),
                    }
                }
            }
        }
        let mut out: Vec<MergedAccount> = by_key
            .into_values()
            .map(|(mut m, _)| {
                m.windows.sort_by(|a, b| {
                    (a.window.minutes, &a.window.scope).cmp(&(b.window.minutes, &b.window.scope))
                });
                m
            })
            .filter(|m| !m.windows.is_empty())
            .collect();
        let rank = |p: &str| match p {
            "anthropic" => 0,
            "openai" => 1,
            _ => 2,
        };
        out.sort_by(|a, b| (rank(&a.provider), &a.label).cmp(&(rank(&b.provider), &b.label)));
        out
    }
}

/// Display helpers shared by desktop, TUI and CLI (data-model.md formats).
pub mod usage_fmt {
    use divider_proto::rpc::{Billing, SessionUsage};

    /// `5h`, `wk`, `day`, `<h>h`, `<d>d`, then the scope (`wk fable`).
    pub fn window_label(minutes: u32, scope: Option<&str>) -> String {
        let base = match minutes {
            300 => "5h".to_owned(),
            10080 => "wk".to_owned(),
            1440 => "day".to_owned(),
            m if m < 60 => format!("{m}m"),
            m if m.is_multiple_of(60) && m < 2880 => format!("{}h", m / 60),
            m if m.is_multiple_of(1440) => format!("{}d", m / 1440),
            m => format!("{}h", m.div_ceil(60)),
        };
        match scope {
            Some(s) => format!("{base} {s}"),
            None => base,
        }
    }

    /// `999`, `1.2k`, `41k`, `1.2M`.
    pub fn tokens(n: u64) -> String {
        match n {
            0..=999 => n.to_string(),
            1_000..=9_999 => format!("{:.1}k", n as f64 / 1e3),
            10_000..=999_999 => format!("{}k", n / 1_000),
            1_000_000..=9_999_999 => format!("{:.1}M", n as f64 / 1e6),
            _ => format!("{}M", n / 1_000_000),
        }
    }

    /// `≈$0.04`, `≈$1.20`, `≈$12`, `≈$1.2k`.
    pub fn dollars(usd: f64) -> String {
        let usd = usd.max(0.0);
        if usd < 10.0 {
            format!("≈${usd:.2}")
        } else if usd < 1000.0 {
            format!("≈${usd:.0}")
        } else {
            format!("≈${:.1}k", usd / 1000.0)
        }
    }

    /// `API price est.` unless the billing is an API key.
    pub fn cost_label(billing: Billing) -> &'static str {
        match billing {
            Billing::Api => "est.",
            _ => "API price est.",
        }
    }

    /// The amount is an API-price estimate (`*` on rows and titles).
    pub fn api_price_mark(s: &SessionUsage) -> bool {
        s.cost_usd.is_some() && s.billing != Billing::Api
    }

    /// `41k · ≈$1.20*`, `41k · ≈$1.20` (API billing), `41k · no price`.
    pub fn session(s: &SessionUsage) -> String {
        let t = tokens(s.tokens.total());
        match s.cost_usd {
            Some(c) => format!(
                "{t} · {}{}",
                dollars(c),
                if api_price_mark(s) { "*" } else { "" }
            ),
            None => format!("{t} · no price"),
        }
    }

    /// `1h14m` under 24 h, `Thu 09:00` under 7 days, else `Dec 12`
    /// (local time).
    pub fn reset_in(now_ms: u64, resets_ms: u64) -> String {
        reset_in_at(now_ms, resets_ms, local_offset_minutes())
    }

    pub fn reset_in_at(now_ms: u64, resets_ms: u64, offset_min: i32) -> String {
        let left = resets_ms.saturating_sub(now_ms);
        if left < 24 * 3_600_000 {
            return countdown(left);
        }
        let local_min = (resets_ms / 60_000) as i64 + i64::from(offset_min);
        let days = local_min.div_euclid(1440);
        let min = local_min.rem_euclid(1440);
        if left < 7 * 86_400_000 {
            // 1970-01-01 was a Thursday.
            const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
            format!(
                "{} {:02}:{:02}",
                DAYS[days.rem_euclid(7) as usize],
                min / 60,
                min % 60
            )
        } else {
            let (_, m, d) = civil(days);
            const MONTHS: [&str; 12] = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ];
            format!("{} {d}", MONTHS[(m - 1) as usize])
        }
    }

    /// Time left, minutes rounded up (`1h14m` while 73m01s remain).
    pub fn countdown(ms: u64) -> String {
        duration(ms.div_ceil(60_000) * 60_000)
    }

    /// `now`, `2m`, `1h14m`, `3h`, `2d`.
    pub fn duration(ms: u64) -> String {
        let m = ms / 60_000;
        match m {
            0 => "now".into(),
            1..=59 => format!("{m}m"),
            60..=1439 if m.is_multiple_of(60) => format!("{}h", m / 60),
            60..=1439 => format!("{}h{}m", m / 60, m % 60),
            _ => format!("{}d", m / 1440),
        }
    }

    /// (year, month, day) of a day count since 1970-01-01.
    fn civil(days: i64) -> (i64, i64, i64) {
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        (yoe + era * 400 + i64::from(m <= 2), m, d)
    }

    /// The local time zone's offset now, minutes east of UTC.
    pub fn local_offset_minutes() -> i32 {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
            // SAFETY: the structure is plain data filled by the call.
            unsafe {
                let mut tz: TIME_ZONE_INFORMATION = std::mem::zeroed();
                let id = GetTimeZoneInformation(&raw mut tz);
                let bias = if id == 2 {
                    tz.DaylightBias
                } else {
                    tz.StandardBias
                };
                -(tz.Bias + bias)
            }
        }
        #[cfg(unix)]
        {
            // SAFETY: `time(NULL)` and `localtime_r` into a zeroed struct.
            unsafe {
                let t = libc::time(std::ptr::null_mut());
                let mut tm: libc::tm = std::mem::zeroed();
                if libc::localtime_r(&t, &mut tm).is_null() {
                    0
                } else {
                    (tm.tm_gmtoff / 60) as i32
                }
            }
        }
        #[cfg(not(any(windows, unix)))]
        {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use divider_proto::rpc::{CostSource, Merge, Tokens, UsageChanged, UsageSnapshot, UsageSource};

    use super::*;

    fn w(minutes: u32, pct: f32, observed: u64) -> LimitWindow {
        LimitWindow {
            minutes,
            scope: None,
            used_pct: pct,
            resets_ms: Some(observed + 3_600_000),
            observed_ms: observed,
            source: UsageSource::ClaudeStatusline,
        }
    }

    fn acct(key: &str, label: &str, windows: Vec<LimitWindow>) -> AccountUsage {
        AccountUsage {
            key: key.into(),
            provider: "anthropic".into(),
            label: label.into(),
            plan: None,
            billing: Billing::Subscription,
            merge: Merge::Global,
            observed_ms: windows.iter().map(|w| w.observed_ms).max().unwrap_or(0),
            windows,
        }
    }

    fn snap(now: u64, accounts: Vec<AccountUsage>, sessions: Vec<SessionUsage>) -> UsageEvent {
        UsageEvent::Snapshot(UsageSnapshot {
            now_ms: now,
            accounts,
            sessions,
        })
    }

    fn session(id: u64, cost: Option<f64>, billing: Billing) -> SessionUsage {
        SessionUsage {
            session: id,
            agent: "claude".into(),
            account: None,
            model: None,
            tokens: Tokens {
                input: 1_000,
                output: 40_000,
                cache_write: 0,
                cache_read: 0,
            },
            cost_usd: cost,
            cost_source: CostSource::Agent,
            no_price_model: None,
            billing,
            observed_ms: 0,
        }
    }

    #[test]
    fn same_account_on_two_hosts_is_one_with_the_freshest_window_each() {
        let t0 = Instant::now();
        let mut b = UsageBoard::default();
        b.apply_at(
            "vps",
            &snap(
                1_000_000,
                vec![acct(
                    "ak_1",
                    "Claude Max",
                    vec![w(300, 60.0, 900_000), w(10080, 80.0, 990_000)],
                )],
                vec![],
            ),
            t0,
        );
        b.apply_at(
            "laptop",
            &snap(
                1_000_000,
                vec![acct(
                    "ak_1",
                    "Claude Max (new)",
                    vec![w(300, 70.0, 950_000), w(10080, 99.0, 100)],
                )],
                vec![],
            ),
            t0,
        );
        let a = b.accounts_at(t0);
        assert_eq!(a.len(), 1, "one chip");
        let m = &a[0];
        assert_eq!(m.hosts, ["vps", "laptop"]);
        assert_eq!(
            (m.windows[0].window.used_pct, m.windows[0].host.as_str()),
            (70.0, "laptop")
        );
        assert_eq!(
            (m.windows[1].window.used_pct, m.windows[1].host.as_str()),
            (80.0, "vps")
        );
        // Never a sum.
        assert!(m.windows.iter().all(|w| w.window.used_pct <= 100.0));
        assert_eq!(m.label, "Claude Max", "from the freshest record");
        assert_eq!(m.windows[0].age_ms, 50_000);
    }

    #[test]
    fn ties_go_to_the_first_host_and_flags_follow_the_host_clock() {
        let t0 = Instant::now();
        let mut b = UsageBoard::default();
        b.apply_at(
            "a",
            &snap(
                1_000,
                vec![acct("ak_1", "x", vec![w(300, 10.0, 500)])],
                vec![],
            ),
            t0,
        );
        b.apply_at(
            "b",
            &snap(
                1_000,
                vec![acct("ak_1", "x", vec![w(300, 20.0, 500)])],
                vec![],
            ),
            t0,
        );
        assert_eq!(b.accounts_at(t0)[0].windows[0].host, "a");
        // Ages advance with the client's own monotonic clock.
        let later = t0 + Duration::from_millis(3_600_000);
        let m = &b.accounts_at(later)[0].windows[0];
        assert!(
            m.is_stale && m.is_reset,
            "its reset (1 h after the reading) passed"
        );
        assert!(!b.accounts_at(t0)[0].windows[0].is_reset);
    }

    #[test]
    fn snapshots_replace_changes_merge_and_sessions_go_with_their_removal() {
        let t0 = Instant::now();
        let mut b = UsageBoard::default();
        b.apply_at(
            "h",
            &snap(
                1,
                vec![acct("ak_1", "x", vec![w(300, 1.0, 1)])],
                vec![session(7, Some(1.2), Billing::Subscription)],
            ),
            t0,
        );
        b.apply_at(
            "h",
            &UsageEvent::Changed(UsageChanged {
                now_ms: 2,
                accounts: vec![acct("ak_2", "y", vec![w(300, 2.0, 2)])],
                sessions: vec![session(8, None, Billing::Api)],
            }),
            t0,
        );
        assert_eq!(b.accounts_at(t0).len(), 2);
        assert!(b.session("h", 7).is_some() && b.session("h", 8).is_some());
        b.remove_session("h", 7);
        assert!(b.session("h", 7).is_none());
        b.apply_at("h", &snap(3, vec![], vec![]), t0);
        assert!(b.accounts_at(t0).is_empty() && b.session("h", 8).is_none());
        b.apply_at("h", &snap(3, vec![acct("ak_1", "x", vec![])], vec![]), t0);
        assert!(
            b.accounts_at(t0).is_empty(),
            "accounts without windows are not shown"
        );
        b.forget("h");
        assert_eq!(b.sessions().count(), 0);
    }

    #[test]
    fn formatters() {
        use usage_fmt::*;
        assert_eq!(window_label(300, None), "5h");
        assert_eq!(window_label(10080, Some("fable")), "wk fable");
        assert_eq!(window_label(1440, None), "day");
        assert_eq!(window_label(120, None), "2h");
        assert_eq!(window_label(43200, None), "30d");
        assert_eq!(tokens(999), "999");
        assert_eq!(tokens(1_234), "1.2k");
        assert_eq!(tokens(41_000), "41k");
        assert_eq!(tokens(1_234_567), "1.2M");
        assert_eq!(dollars(0.04), "≈$0.04");
        assert_eq!(dollars(1.2), "≈$1.20");
        assert_eq!(dollars(12.4), "≈$12");
        assert_eq!(dollars(1234.0), "≈$1.2k");
        assert_eq!(cost_label(Billing::Subscription), "API price est.");
        assert_eq!(cost_label(Billing::Unknown), "API price est.");
        assert_eq!(cost_label(Billing::Api), "est.");
        assert_eq!(
            session(&session_usage(Some(1.2), Billing::Subscription)),
            "41k · ≈$1.20*"
        );
        assert_eq!(
            session(&session_usage(Some(1.2), Billing::Api)),
            "41k · ≈$1.20"
        );
        assert_eq!(
            session(&session_usage(None, Billing::Unknown)),
            "41k · no price"
        );
        assert_eq!(reset_in_at(0, 74 * 60_000, 0), "1h14m");
        assert_eq!(reset_in_at(0, 59_000, 0), "1m");
        assert_eq!(reset_in_at(1, 74 * 60_000, 0), "1h14m", "rounded up");
        // 1970-01-01 is a Thursday; two days later 09:00 local at +60.
        assert_eq!(
            reset_in_at(0, (2 * 1440 + 8 * 60) * 60_000, 60),
            "Sat 09:00"
        );
        assert_eq!(reset_in_at(0, 40 * 86_400_000, 0), "Feb 10");
        assert_eq!(duration(3 * 3_600_000), "3h");
        assert_eq!(duration(2 * 86_400_000), "2d");
    }

    fn session_usage(cost: Option<f64>, billing: Billing) -> SessionUsage {
        session(1, cost, billing)
    }
}
