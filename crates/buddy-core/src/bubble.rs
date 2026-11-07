//! Decides what the speech bubble and the hover panel say.

use crate::history::Estimator;
use crate::model::{eta_text, Activity, Entry, Mood};
use crate::track::Tracker;

/// The prompt can be written slightly before the session reports that it is busy.
const GRACE_MS: u64 = 30_000;

#[derive(Clone, PartialEq, Debug)]
pub struct Bubble {
    pub top: String,
    pub bottom: Option<String>,
    pub alert: bool,
}

/// Rough time left. Under a minute reads as "under 1", and exact-looking figures are avoided.
pub fn range_text(lo_secs: u32, hi_secs: u32) -> String {
    let minutes = |s: u32| s.div_ceil(60).max(1);
    let (lo, hi) = (minutes(lo_secs), minutes(hi_secs));
    if hi >= 90 {
        let hours = |m: u32| m.div_ceil(60);
        return if hours(lo) == hours(hi) {
            format!("ABOUT {} H LEFT", hours(hi))
        } else {
            format!("{}-{} H LEFT", hours(lo), hours(hi))
        };
    }
    if hi == 1 {
        "UNDER 1 MIN LEFT".into()
    } else if lo == hi {
        format!("ABOUT {hi} MIN LEFT")
    } else {
        format!("{lo}-{hi} MIN LEFT")
    }
}

fn minutes_since(from: Option<u64>, now: u64) -> Option<u64> {
    from.map(|t| now.saturating_sub(t) / 60_000).filter(|m| *m >= 1)
}

/// A short elapsed time: minutes, then hours.
pub fn elapsed_text(minutes: u64) -> String {
    if minutes < 90 {
        format!("{minutes} MIN")
    } else {
        format!("{} H", minutes.div_ceil(60))
    }
}

/// When this run began. A run we watched start is exact. The transcript is only trusted for runs
/// already going when we launched, because a session that has just woken up still shows its
/// previous prompt for a moment.
fn started(e: &Entry, tracker: &Tracker) -> Option<u64> {
    if tracker.saw_start(&e.id) {
        return tracker.started_ms(&e.id);
    }
    e.detail.turn_start_ms.or_else(|| tracker.started_ms(&e.id))
}

/// True while a transcript's task list and message still belong to the previous turn.
fn detail_is_old(e: &Entry, tracker: &Tracker) -> bool {
    if e.session_id.is_none() || !tracker.saw_start(&e.id) {
        return false;
    }
    match (e.detail.turn_start_ms, tracker.started_ms(&e.id)) {
        (Some(turn), Some(run)) => turn + GRACE_MS < run,
        _ => true,
    }
}

fn progress(e: &Entry, tracker: &Tracker) -> Option<u8> {
    e.progress.filter(|_| !detail_is_old(e, tracker))
}

fn time_line(e: &Entry, tracker: &Tracker, est: Option<&Estimator>, now: u64) -> Option<String> {
    if let Some(t) = e.eta_ms {
        return Some(eta_text(t, now).to_uppercase());
    }
    let start = started(e, tracker);
    let elapsed = start.map(|t| (now.saturating_sub(t) / 1000) as u32);
    if let (Some(est), Some(secs)) = (est, elapsed) {
        if let Some((lo, hi)) = est.remaining(secs) {
            return Some(range_text(lo, hi));
        }
    }
    minutes_since(start, now).map(|m| format!("RUNNING {}", elapsed_text(m)))
}

/// The bubble for the current state. Nothing is shown while everything sleeps.
pub fn compose(
    entries: &[Entry],
    mood: Mood,
    tracker: &Tracker,
    est: Option<&Estimator>,
    now: u64,
) -> Option<Bubble> {
    let first = |a: Activity| entries.iter().find(|e| e.activity == a);
    if let Some(e) = first(Activity::NeedsYou) {
        let waited = minutes_since(tracker.changed_ms(&e.id), now);
        let bottom = waited.map(|m| format!("WAITING {}", elapsed_text(m)));
        return Some(Bubble { top: "NEEDS YOU".into(), bottom, alert: true });
    }
    if first(Activity::Failed).is_some() {
        return Some(Bubble { top: "FAILED".into(), bottom: None, alert: true });
    }
    // With several running, follow the one you have waited on longest.
    let working = entries
        .iter()
        .filter(|e| matches!(e.activity, Activity::Working | Activity::Starting))
        .min_by_key(|e| started(e, tracker).unwrap_or(u64::MAX));
    if let Some(e) = working {
        let top = progress(e, tracker).map_or("WORKING".to_string(), |p| format!("~{p}%"));
        return Some(Bubble { top, bottom: time_line(e, tracker, est, now), alert: false });
    }
    if let Some(e) = first(Activity::Background) {
        let ran = minutes_since(tracker.changed_ms(&e.id), now);
        let bottom = ran.map(|m| format!("RUNNING {}", elapsed_text(m)));
        return Some(Bubble { top: "BACKGROUND JOB".into(), bottom, alert: false });
    }
    (mood == Mood::Happy).then(|| Bubble { top: "DONE!".into(), bottom: None, alert: false })
}

#[derive(Clone, PartialEq, Debug)]
pub struct PanelItem {
    pub title: String,
    pub status: String,
    pub step: Option<String>,
    pub latest: Option<String>,
}

/// Hover panel contents: one item per active session, and how many others are idle.
pub fn panel(entries: &[Entry], tracker: &Tracker, est: Option<&Estimator>, now: u64) -> (Vec<PanelItem>, usize) {
    let mut items = Vec::new();
    for e in entries.iter().filter(|e| e.activity.is_active() || e.activity == Activity::Failed) {
        let mut status = e.activity.label().to_string();
        if let Some(p) = progress(e, tracker) {
            status.push_str(&format!(", about {p}%"));
        }
        if e.activity == Activity::Working {
            if let Some(t) = time_line(e, tracker, est, now) {
                status.push_str(&format!(", {}", t.to_lowercase()));
            }
        }
        if let Some(m) = minutes_since(e.detail.last_activity_ms, now) {
            status.push_str(&format!(", last activity {m} min ago"));
        }
        let old = detail_is_old(e, tracker);
        let step = e.detail.step.as_ref().filter(|_| !old).map(|s| {
            if e.detail.steps_total > 0 {
                let number = e.detail.steps_done + 1;
                format!("Step {} of {}: {s}", number.min(e.detail.steps_total), e.detail.steps_total)
            } else {
                s.clone()
            }
        });
        let latest = e.detail.latest.clone().filter(|_| !old);
        items.push(PanelItem { title: e.name.clone(), status, step, latest });
    }
    let idle = entries.iter().filter(|e| e.activity == Activity::Idle).count();
    (items, idle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(activity: Activity) -> Entry {
        Entry::new("a".into(), "test", "Job".into(), activity)
    }

    fn tracked(e: &Entry, t: u64) -> Tracker {
        let mut tr = Tracker::new();
        tr.update(std::slice::from_ref(e), t);
        tr
    }

    fn history() -> Estimator {
        Estimator::new((1..=100).map(|n| n * 10).collect())
    }

    #[test]
    fn ranges_read_naturally() {
        assert_eq!(range_text(130, 350), "3-6 MIN LEFT");
        assert_eq!(range_text(10, 50), "UNDER 1 MIN LEFT");
        assert_eq!(range_text(290, 300), "ABOUT 5 MIN LEFT");
        assert_eq!(range_text(3600, 7200), "1-2 H LEFT");
    }

    #[test]
    fn percent_on_top_and_time_underneath() {
        let mut e = entry(Activity::Working);
        e.progress = Some(60);
        let t = tracked(&e, 0);
        let b = compose(&[e], Mood::Work, &t, Some(&history()), 600_000).unwrap();
        assert_eq!(b.top, "~60%");
        assert_eq!(b.bottom.as_deref(), Some("2-6 MIN LEFT"));
    }

    #[test]
    fn no_task_list_means_no_percentage() {
        let e = entry(Activity::Working);
        let t = tracked(&e, 0);
        let b = compose(&[e], Mood::Work, &t, Some(&history()), 600_000).unwrap();
        assert_eq!(b.top, "WORKING");
    }

    #[test]
    fn a_declared_estimate_beats_history() {
        let mut e = entry(Activity::Working);
        e.eta_ms = Some(1_200_000);
        let t = tracked(&e, 0);
        let b = compose(&[e], Mood::Work, &t, Some(&history()), 600_000).unwrap();
        assert_eq!(b.bottom.as_deref(), Some("ABOUT 10 MIN LEFT"));
    }

    #[test]
    fn running_past_all_history_says_so_instead_of_guessing() {
        let e = entry(Activity::Working);
        let t = tracked(&e, 0);
        let b = compose(&[e], Mood::Work, &t, Some(&history()), 3_000_000).unwrap();
        assert_eq!(b.bottom.as_deref(), Some("RUNNING 50 MIN"));
    }

    /// A session that wakes up 20 hours later still shows its old prompt for a moment. This crashed
    /// the app by asking for "RUNNING 1208 MIN", and it would have shown the old task list.
    #[test]
    fn a_waking_session_does_not_inherit_its_previous_turn() {
        let hour = 3_600_000;
        let idle = entry(Activity::Idle);
        let mut t = Tracker::new();
        t.update(std::slice::from_ref(&idle), 20 * hour);
        let mut woke = entry(Activity::Working);
        woke.session_id = Some("s".into());
        woke.progress = Some(70);
        woke.detail.turn_start_ms = Some(hour);
        woke.detail.step = Some("Old step".into());
        woke.detail.latest = Some("Old message".into());
        t.update(std::slice::from_ref(&woke), 21 * hour);

        let b = compose(std::slice::from_ref(&woke), Mood::Work, &t, None, 21 * hour + 5_000).unwrap();
        assert_eq!((b.top.as_str(), b.bottom), ("WORKING", None));
        let (items, _) = panel(&[woke], &t, None, 21 * hour + 5_000);
        assert_eq!((items[0].step.clone(), items[0].latest.clone()), (None, None));
    }

    #[test]
    fn a_turn_already_running_at_launch_keeps_its_real_start() {
        let mut e = entry(Activity::Working);
        e.session_id = Some("s".into());
        e.detail.turn_start_ms = Some(0);
        e.progress = Some(50);
        let t = tracked(&e, 600_000);
        let b = compose(&[e], Mood::Work, &t, None, 660_000).unwrap();
        assert_eq!((b.top.as_str(), b.bottom.as_deref()), ("~50%", Some("RUNNING 11 MIN")));
    }

    #[test]
    fn every_line_the_bubble_can_say_fits() {
        use crate::sprite::MAX_BUBBLE_CHARS as MAX;
        let fits = |s: String| assert!(s.chars().count() <= MAX, "{s} is too long");
        for m in (0..200).chain([1_000, 10_000, 100_000, 500_000]) {
            fits(format!("RUNNING {}", elapsed_text(m)));
            fits(format!("WAITING {}", elapsed_text(m)));
            fits(eta_text((m + 1) * 60_000, 0).to_uppercase());
        }
        // Turns over 6 hours are ignored, so a range can't go beyond that.
        for lo in (0..360).step_by(3) {
            for hi in (lo..360).step_by(3) {
                fits(range_text(lo * 60, hi * 60));
            }
        }
        fits(eta_text(0, 1).to_uppercase());
        for top in ["WORKING", "NEEDS YOU", "BACKGROUND JOB", "FAILED", "DONE!"] {
            fits(top.to_string());
        }
    }

    #[test]
    fn long_waits_read_in_hours() {
        assert_eq!(elapsed_text(89), "89 MIN");
        assert_eq!(elapsed_text(1208), "21 H");
    }

    #[test]
    fn needs_you_takes_over() {
        let e = entry(Activity::NeedsYou);
        let t = tracked(&e, 0);
        let b = compose(&[entry(Activity::Working), e], Mood::Wait, &t, None, 120_000).unwrap();
        assert_eq!((b.top.as_str(), b.bottom.as_deref(), b.alert), ("NEEDS YOU", Some("WAITING 2 MIN"), true));
    }

    #[test]
    fn sleeping_has_no_bubble() {
        let e = entry(Activity::Idle);
        let t = tracked(&e, 0);
        assert_eq!(compose(&[e], Mood::Sleep, &t, None, 1000), None);
    }

    #[test]
    fn panel_lists_active_work_and_counts_idle() {
        let mut e = entry(Activity::Working);
        e.progress = Some(40);
        e.detail.step = Some("Build it".into());
        e.detail.steps_done = 1;
        e.detail.steps_total = 4;
        e.detail.latest = Some("Compiling now".into());
        let t = tracked(&e, 0);
        let (items, idle) = panel(&[e, entry(Activity::Idle)], &t, None, 1000);
        assert_eq!(idle, 1);
        assert_eq!(items[0].step.as_deref(), Some("Step 2 of 4: Build it"));
        assert!(items[0].status.contains("about 40%"));
        assert_eq!(items[0].latest.as_deref(), Some("Compiling now"));
    }
}
