//! The OSC 7501 records of one session: one per id, replaced whole by each
//! report, removed by `clear` (with everything beneath), capped at 256 with
//! the least recently updated evicted.

use std::collections::BTreeMap;

use divider_proto::rpc::AgentState;

use super::osc7501::{Action, Fields, Report};

pub const MAX_RECORDS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Record {
    pub fields: Fields,
    /// Logical time of the last update (for eviction and freshness).
    pub tick: u64,
    pub updated_ms: u64,
}

#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct Records {
    map: BTreeMap<String, Record>,
}

/// Roll-up order: blocked > error > working > done > idle.
pub fn rank(state: AgentState) -> u8 {
    match state {
        AgentState::Unknown => 0,
        AgentState::Idle => 1,
        AgentState::Done => 2,
        AgentState::Working => 3,
        AgentState::Error => 4,
        AgentState::Blocked => 5,
    }
}

impl Records {
    pub fn apply(&mut self, report: Report, tick: u64, now_ms: u64) {
        match report.action {
            Action::Clear => self.clear(&report.id),
            Action::Set(fields) => {
                if !self.map.contains_key(&report.id) && self.map.len() >= MAX_RECORDS {
                    let oldest = self
                        .map
                        .iter()
                        .min_by_key(|(_, r)| r.tick)
                        .map(|(id, _)| id.clone())
                        .expect("non-empty");
                    self.map.remove(&oldest);
                }
                self.map.insert(
                    report.id,
                    Record {
                        fields,
                        tick,
                        updated_ms: now_ms,
                    },
                );
            }
        }
    }

    /// Removes `id` and its descendants; the root (`""`) removes all.
    fn clear(&mut self, id: &str) {
        if id.is_empty() {
            self.map.clear();
            return;
        }
        let prefix = format!("{id}/");
        self.map
            .retain(|k, _| k != id && !k.starts_with(prefix.as_str()));
    }

    pub fn clear_all(&mut self) {
        self.map.clear();
    }

    /// Drops `working` and `blocked` records (process exit, shell prompt).
    /// Returns whether anything was removed.
    pub fn drop_live(&mut self) -> bool {
        let before = self.map.len();
        self.map
            .retain(|_, r| !matches!(r.fields.state, AgentState::Working | AgentState::Blocked));
        self.map.len() != before
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// The record that speaks for the session: the highest state, the most
    /// recently updated among equals.
    pub fn top(&self) -> Option<(&str, &Record)> {
        self.map
            .iter()
            .max_by_key(|(_, r)| (rank(r.fields.state), r.tick))
            .map(|(id, r)| (id.as_str(), r))
    }

    /// `app` of `id`, inherited from the nearest ancestor that has one.
    pub fn app(&self, id: &str) -> Option<&str> {
        let mut id = id;
        loop {
            if let Some(app) = self.map.get(id).and_then(|r| r.fields.app.as_deref()) {
                return Some(app);
            }
            if id.is_empty() {
                return None;
            }
            id = id.rsplit_once('/').map_or("", |(parent, _)| parent);
        }
    }

    /// The `app` of the most recently updated record that has one.
    pub fn latest_app(&self) -> Option<&str> {
        self.map
            .iter()
            .filter_map(|(id, r)| Some((r.tick, self.app(id)?)))
            .max_by_key(|(t, _)| *t)
            .map(|(_, app)| app)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Record)> {
        self.map.iter().map(|(id, r)| (id.as_str(), r))
    }

    /// Bytes held by the records' strings (memory bound checks).
    pub fn heap_bytes(&self) -> usize {
        self.map
            .iter()
            .map(|(id, r)| {
                let f = &r.fields;
                id.capacity()
                    + std::mem::size_of::<Record>()
                    + [&f.app, &f.title, &f.message]
                        .iter()
                        .map(|s| s.as_ref().map_or(0, String::capacity))
                        .sum::<usize>()
            })
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::super::osc7501::parse;
    use super::*;

    fn apply(r: &mut Records, body: &str, tick: u64) {
        r.apply(parse(body.as_bytes()).expect("valid"), tick, tick * 10);
    }

    fn states(r: &Records) -> Vec<(String, AgentState)> {
        r.iter()
            .map(|(id, rec)| (id.to_owned(), rec.fields.state))
            .collect()
    }

    #[test]
    fn a_report_replaces_its_record_completely() {
        let mut r = Records::default();
        apply(&mut r, "state=working:app=brew:progress=10", 1);
        apply(&mut r, "state=blocked:kind=auth", 2);
        let (id, top) = r.top().unwrap();
        assert_eq!(id, "");
        assert_eq!(top.fields.app, None, "app is not kept from the old record");
        assert_eq!(top.fields.progress, None);
        assert_eq!(top.updated_ms, 20);
    }

    #[test]
    fn clear_removes_the_subtree_and_root_clear_removes_all() {
        let mut r = Records::default();
        for (i, id) in ["build", "build/test", "build/test/unit", "buildx", "deploy"]
            .iter()
            .enumerate()
        {
            apply(&mut r, &format!("state=working:id={id}"), i as u64);
        }
        apply(&mut r, "state=clear:id=build", 9);
        let ids: Vec<_> = states(&r).into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, ["buildx", "deploy"]);
        apply(&mut r, "state=idle", 10);
        apply(&mut r, "state=clear", 11);
        assert!(r.is_empty());
    }

    #[test]
    fn roll_up_order_and_recency() {
        let mut r = Records::default();
        apply(&mut r, "state=idle", 1);
        apply(&mut r, "state=done:id=a", 2);
        assert_eq!(r.top().unwrap().0, "a");
        apply(&mut r, "state=working:id=b", 3);
        apply(&mut r, "state=working:id=c", 4);
        assert_eq!(r.top().unwrap().0, "c", "most recent among equals");
        apply(&mut r, "state=error:id=d", 5);
        assert_eq!(r.top().unwrap().0, "d");
        apply(&mut r, "state=blocked:id=e", 6);
        assert_eq!(r.top().unwrap().0, "e");
    }

    #[test]
    fn app_is_inherited_from_the_nearest_ancestor() {
        let mut r = Records::default();
        apply(&mut r, "state=working:app=deploy", 1);
        apply(&mut r, "state=working:id=eu/web", 2);
        apply(&mut r, "state=working:id=us:app=k8s", 3);
        apply(&mut r, "state=working:id=us/web", 4);
        assert_eq!(r.app("eu/web"), Some("deploy"));
        assert_eq!(r.app("us/web"), Some("k8s"));
        assert_eq!(r.latest_app(), Some("k8s"));
    }

    #[test]
    fn live_records_drop_and_done_error_survive() {
        let mut r = Records::default();
        apply(&mut r, "state=working", 1);
        apply(&mut r, "state=blocked:id=a", 2);
        apply(&mut r, "state=done:id=b", 3);
        apply(&mut r, "state=error:id=c", 4);
        apply(&mut r, "state=idle:id=d", 5);
        assert!(r.drop_live());
        assert_eq!(
            states(&r),
            [
                ("b".to_owned(), AgentState::Done),
                ("c".to_owned(), AgentState::Error),
                ("d".to_owned(), AgentState::Idle)
            ]
        );
        assert!(!r.drop_live());
    }

    #[test]
    fn the_least_recently_updated_record_is_evicted_at_the_cap() {
        let mut r = Records::default();
        for i in 0..MAX_RECORDS as u64 {
            apply(&mut r, &format!("state=idle:id=r{i}"), i);
        }
        // Updating r0 makes r1 the oldest.
        apply(&mut r, "state=working:id=r0", 1000);
        apply(&mut r, "state=idle:id=new", 1001);
        assert_eq!(r.iter().count(), MAX_RECORDS);
        assert!(r.iter().any(|(id, _)| id == "r0"));
        assert!(!r.iter().any(|(id, _)| id == "r1"));
        assert!(r.iter().any(|(id, _)| id == "new"));
    }

    #[test]
    fn memory_stays_under_one_mebibyte_at_the_limits() {
        use super::super::osc7501::b64_encode;
        let msg = b64_encode(&"m".repeat(2048));
        let title = b64_encode(&"t".repeat(192));
        let mut r = Records::default();
        for i in 0..1000u64 {
            let id = format!(
                "{}/{}/{}/{i:0>32}",
                "a".repeat(32),
                "b".repeat(32),
                "c".repeat(29)
            );
            assert_eq!(id.len(), 128);
            let body = format!(
                "state=working:id={id}:app={}:title={title}:msg={msg}",
                "a".repeat(32)
            );
            r.apply(parse(body.as_bytes()).expect("at the limits"), i, i);
        }
        assert_eq!(r.iter().count(), MAX_RECORDS);
        assert!(r.heap_bytes() < 1024 * 1024, "{} bytes", r.heap_bytes());
    }
}
