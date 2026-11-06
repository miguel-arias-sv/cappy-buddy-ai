//! The common vocabulary every agent adapter translates into.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Activity {
    /// Just appeared, no status yet.
    Starting,
    /// Actively working on a turn or task.
    Working,
    /// The turn ended but a job it started is still running.
    Background,
    /// Blocked until the person answers.
    NeedsYou,
    /// Open, doing nothing.
    Idle,
    /// A reported task completed.
    Finished,
    /// A reported task failed.
    Failed,
    /// The source gave a status this version does not understand.
    Unknown,
}

impl Activity {
    pub fn label(self) -> &'static str {
        match self {
            Activity::Starting => "starting",
            Activity::Working => "working",
            Activity::Background => "background job",
            Activity::NeedsYou => "needs you",
            Activity::Idle => "idle",
            Activity::Finished => "finished",
            Activity::Failed => "failed",
            Activity::Unknown => "unknown",
        }
    }

    /// True while something is still in progress.
    pub fn is_active(self) -> bool {
        matches!(self, Activity::Starting | Activity::Working | Activity::Background | Activity::NeedsYou)
    }
}

/// What a tool has said about its own progress. Everything here is optional, and text stays in
/// memory only.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Detail {
    pub steps_done: usize,
    pub steps_total: usize,
    /// The step being worked on.
    pub step: Option<String>,
    /// The tool's latest message.
    pub latest: Option<String>,
    /// When the current turn began.
    pub turn_start_ms: Option<u64>,
    /// When the tool last wrote anything.
    pub last_activity_ms: Option<u64>,
}

/// One tracked session or task.
#[derive(Clone, PartialEq, Debug)]
pub struct Entry {
    /// Stable across scans, unique across sources.
    pub id: String,
    /// Adapter name, such as "claude-code" or "report".
    pub source: &'static str,
    pub name: String,
    pub activity: Activity,
    /// Estimated finish time, when someone declared one.
    pub eta_ms: Option<u64>,
    /// Rough percentage complete, when the tool gives enough to say.
    pub progress: Option<u8>,
    /// Links an entry to its transcript, for tools that have one.
    pub session_id: Option<String>,
    pub detail: Detail,
}

impl Entry {
    pub fn new(id: String, source: &'static str, name: String, activity: Activity) -> Self {
        Entry { id, source, name, activity, eta_ms: None, progress: None, session_id: None, detail: Detail::default() }
    }
}

/// What the character is doing. Every state is visibly alive, so silence never looks frozen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mood {
    Sleep,
    Work,
    /// Work is happening, but out of sight.
    Quiet,
    Wait,
    Happy,
    Worried,
    Unknown,
}

impl Mood {
    pub const ALL: [Mood; 7] =
        [Mood::Sleep, Mood::Work, Mood::Quiet, Mood::Wait, Mood::Happy, Mood::Worried, Mood::Unknown];
}

/// Most urgent state wins.
pub fn mood_for(entries: &[Entry]) -> Mood {
    let any = |a: Activity| entries.iter().any(|e| e.activity == a);
    if any(Activity::NeedsYou) {
        Mood::Wait
    } else if any(Activity::Failed) {
        Mood::Worried
    } else if any(Activity::Working) || any(Activity::Starting) {
        Mood::Work
    } else if any(Activity::Background) {
        Mood::Quiet
    } else if any(Activity::Unknown) {
        Mood::Unknown
    } else {
        Mood::Sleep
    }
}

/// A declared estimate in words. Never a countdown: estimates are rough by nature.
pub fn eta_text(eta_ms: u64, now: u64) -> String {
    if eta_ms <= now {
        return "past its estimate".into();
    }
    let mins = (eta_ms - now).div_ceil(60_000);
    if mins >= 90 {
        format!("about {} h left", mins.div_ceil(60))
    } else {
        format!("about {mins} min left")
    }
}

/// Number shown on the character's badge.
pub fn active_count(entries: &[Entry]) -> usize {
    entries.iter().filter(|e| e.activity.is_active()).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(activity: Activity) -> Entry {
        Entry::new("a".into(), "test", "a".into(), activity)
    }

    #[test]
    fn needing_you_outranks_everything() {
        let e = [entry(Activity::Working), entry(Activity::Failed), entry(Activity::NeedsYou)];
        assert_eq!(mood_for(&e), Mood::Wait);
    }

    #[test]
    fn background_job_keeps_the_character_awake() {
        assert_eq!(mood_for(&[entry(Activity::Idle), entry(Activity::Background)]), Mood::Quiet);
    }

    #[test]
    fn nothing_running_means_sleep() {
        assert_eq!(mood_for(&[]), Mood::Sleep);
        assert_eq!(mood_for(&[entry(Activity::Idle)]), Mood::Sleep);
    }

    #[test]
    fn unrecognized_status_never_looks_like_sleep() {
        assert_eq!(mood_for(&[entry(Activity::Unknown)]), Mood::Unknown);
    }
}
