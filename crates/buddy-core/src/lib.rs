//! Shared logic for Cappy Buddy: what is running, how it is doing, and how to draw it.
//!
//! Everything here is independent of any windowing system, so each desktop shell stays thin.

pub mod bubble;
pub mod history;
pub mod model;
pub mod paths;
pub mod platform;
pub mod settings;
pub mod sources;
pub mod sprite;
pub mod track;

pub use model::{Activity, Detail, Entry, Mood};
pub use platform::{NativeProbe, ProcessProbe};

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Collect entries from every source. `details` is the "Read session details" setting.
pub fn collect(probe: &dyn ProcessProbe, previous: &[Entry], now: u64, details: bool) -> Vec<Entry> {
    let mut entries = sources::claude_code::read(&paths::claude_sessions_dir(), probe, previous);
    entries.extend(sources::antigravity::read(
        &paths::antigravity_sessions_dir(),
        &paths::antigravity_brain_dir(),
        now,
        details,
    ));
    entries.extend(sources::reports::read(&paths::reports_dir(), probe, now));
    entries.sort_by(|a, b| a.id.cmp(&b.id));
    entries
}
