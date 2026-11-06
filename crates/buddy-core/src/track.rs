//! Turns successive scans into changes and alerts.

use crate::model::{mood_for, Activity, Entry, Mood};
use std::collections::HashMap;

/// Short turns finishing are normal, so they get a happy moment but no pop-up.
pub const MIN_FINISH_ALERT_SECS: u64 = 120;
const HAPPY_MS: u64 = 6_000;

#[derive(Clone, PartialEq, Debug)]
pub enum Alert {
    NeedsYou { name: String },
    Finished { name: String, secs: u64 },
    Failed { name: String },
}

#[derive(Clone, PartialEq, Debug)]
pub struct Change {
    pub name: String,
    pub activity: Activity,
}

#[derive(Default)]
pub struct Update {
    pub changes: Vec<Change>,
    pub alerts: Vec<Alert>,
}

struct Seen {
    activity: Activity,
    started_ms: u64,
    changed_ms: u64,
    /// True when this run began while we were watching, so `started_ms` is exact.
    saw_start: bool,
}

#[derive(Default)]
pub struct Tracker {
    seen: HashMap<String, Seen>,
    primed: bool,
    happy_until: u64,
}

impl Tracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update(&mut self, entries: &[Entry], now: u64) -> Update {
        let mut up = Update::default();
        let mut next = HashMap::new();
        for e in entries {
            let old = self.seen.get(&e.id);
            let was = old.map(|o| o.activity);
            let working_before = was.is_some_and(Activity::is_active);
            let started_ms = match old {
                Some(o) if working_before && e.activity.is_active() => o.started_ms,
                _ => now,
            };
            let changed_ms = match old {
                Some(o) if was == Some(e.activity) => o.changed_ms,
                _ => now,
            };
            let saw_start = match old {
                Some(o) if working_before && e.activity.is_active() => o.saw_start,
                _ => self.primed,
            };
            next.insert(e.id.clone(), Seen { activity: e.activity, started_ms, changed_ms, saw_start });
            if was == Some(e.activity) {
                continue;
            }
            up.changes.push(Change { name: e.name.clone(), activity: e.activity });
            if !self.primed {
                continue; // Whatever was already happening at launch isn't news.
            }
            match e.activity {
                Activity::NeedsYou => up.alerts.push(Alert::NeedsYou { name: e.name.clone() }),
                Activity::Failed => up.alerts.push(Alert::Failed { name: e.name.clone() }),
                Activity::Idle | Activity::Finished if working_before => {
                    self.happy_until = now + HAPPY_MS;
                    let secs = now.saturating_sub(old.map_or(now, |o| o.started_ms)) / 1000;
                    if secs >= MIN_FINISH_ALERT_SECS {
                        up.alerts.push(Alert::Finished { name: e.name.clone(), secs });
                    }
                }
                _ => {}
            }
        }
        self.seen = next;
        self.primed = true;
        up
    }

    /// When this entry's current run of activity began.
    pub fn started_ms(&self, id: &str) -> Option<u64> {
        self.seen.get(id).map(|s| s.started_ms)
    }

    /// True when this run began while the tracker was watching.
    pub fn saw_start(&self, id: &str) -> bool {
        self.seen.get(id).is_some_and(|s| s.saw_start)
    }

    /// When this entry entered its current state.
    pub fn changed_ms(&self, id: &str) -> Option<u64> {
        self.seen.get(id).map(|s| s.changed_ms)
    }

    pub fn mood(&self, entries: &[Entry], now: u64) -> Mood {
        let mood = mood_for(entries);
        if now < self.happy_until && matches!(mood, Mood::Sleep | Mood::Unknown) {
            Mood::Happy
        } else {
            mood
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(activity: Activity) -> Vec<Entry> {
        vec![Entry::new("a".into(), "test", "Job".into(), activity)]
    }

    #[test]
    fn no_alerts_for_the_state_found_at_launch() {
        let mut t = Tracker::new();
        assert!(t.update(&e(Activity::NeedsYou), 0).alerts.is_empty());
    }

    #[test]
    fn alerts_once_when_needing_you() {
        let mut t = Tracker::new();
        t.update(&e(Activity::Working), 0);
        let a = t.update(&e(Activity::NeedsYou), 1000).alerts;
        assert_eq!(a, vec![Alert::NeedsYou { name: "Job".into() }]);
        assert!(t.update(&e(Activity::NeedsYou), 2000).alerts.is_empty());
    }

    #[test]
    fn short_turn_is_happy_without_a_popup() {
        let mut t = Tracker::new();
        t.update(&e(Activity::Idle), 0);
        t.update(&e(Activity::Working), 1_000);
        assert!(t.update(&e(Activity::Idle), 30_000).alerts.is_empty());
        assert_eq!(t.mood(&e(Activity::Idle), 31_000), Mood::Happy);
        assert_eq!(t.mood(&e(Activity::Idle), 40_000), Mood::Sleep);
    }

    #[test]
    fn long_turn_counts_time_across_a_permission_wait() {
        let mut t = Tracker::new();
        t.update(&e(Activity::Idle), 0);
        t.update(&e(Activity::Working), 0);
        t.update(&e(Activity::NeedsYou), 100_000);
        t.update(&e(Activity::Working), 150_000);
        let a = t.update(&e(Activity::Idle), 200_000).alerts;
        assert_eq!(a, vec![Alert::Finished { name: "Job".into(), secs: 200 }]);
    }

    #[test]
    fn background_job_finishing_counts_as_finished() {
        let mut t = Tracker::new();
        t.update(&e(Activity::Working), 0);
        t.update(&e(Activity::Background), 10_000);
        let a = t.update(&e(Activity::Idle), 400_000).alerts;
        assert_eq!(a, vec![Alert::Finished { name: "Job".into(), secs: 400 }]);
    }
}
