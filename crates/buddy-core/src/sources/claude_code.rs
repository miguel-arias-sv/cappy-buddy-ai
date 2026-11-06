//! Claude Code keeps one record per running session in `~/.claude/sessions/<pid>.json`.
//!
//! The format is undocumented, so unknown fields are ignored and unknown statuses surface as
//! [`Activity::Unknown`] rather than a guess. File age means nothing: the file is rewritten only
//! when the status changes. Only files named `<digits>.json` are opened, because that folder also
//! holds `.key` files, which must never be read.

use crate::model::{Activity, Entry};
use crate::platform::ProcessProbe;
use std::fs;
use std::path::Path;

pub const SOURCE: &str = "claude-code";

/// The session's process id, when this file name is a session record.
pub fn session_pid(file_name: &str) -> Option<u32> {
    let stem = file_name.strip_suffix(".json")?;
    if stem.is_empty() || !stem.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    stem.parse().ok()
}

fn activity(status: Option<&str>) -> Activity {
    match status {
        None => Activity::Starting,
        Some("busy") => Activity::Working,
        Some("waiting") => Activity::NeedsYou,
        Some("shell") => Activity::Background,
        Some("idle") => Activity::Idle,
        Some(_) => Activity::Unknown,
    }
}

pub fn read(dir: &Path, probe: &dyn ProcessProbe, previous: &[Entry]) -> Vec<Entry> {
    let mut out = Vec::new();
    let Ok(listing) = fs::read_dir(dir) else { return out };
    for item in listing.flatten() {
        let file_name = item.file_name();
        let Some(pid) = session_pid(&file_name.to_string_lossy()) else { continue };
        let id = format!("{SOURCE}:{pid}");
        let parsed = fs::read_to_string(item.path())
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());
        let Some(v) = parsed else {
            // Caught mid-write: keep the last known state.
            out.extend(previous.iter().find(|e| e.id == id).cloned());
            continue;
        };
        let start = v["procStart"].as_str().and_then(|s| s.parse().ok());
        if !probe.alive(pid, start) {
            continue; // Left behind by a crash, or the id was recycled.
        }
        let mut state = activity(v["status"].as_str());
        if state == Activity::Idle && probe.has_shell_descendant(pid) {
            state = Activity::Background;
        }
        let name = v["name"].as_str().filter(|s| !s.is_empty()).unwrap_or("Claude Code");
        out.push(Entry { id, source: SOURCE, name: name.to_string(), activity: state, eta_ms: None });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Fake {
        alive: bool,
        shell: bool,
    }
    impl ProcessProbe for Fake {
        fn alive(&self, _: u32, _: Option<u64>) -> bool {
            self.alive
        }
        fn start_time(&self, _: u32) -> Option<u64> {
            None
        }
        fn has_shell_descendant(&self, _: u32) -> bool {
            self.shell
        }
    }

    fn folder(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("buddy-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn with_session(tag: &str, body: &str) -> PathBuf {
        let d = folder(tag);
        fs::write(d.join("123.json"), body).unwrap();
        d
    }

    #[test]
    fn only_digit_json_files_are_sessions() {
        assert_eq!(session_pid("123.json"), Some(123));
        assert_eq!(session_pid("123.abcdef.key"), None);
        assert_eq!(session_pid("123.abc.json"), None);
        assert_eq!(session_pid(".json"), None);
    }

    #[test]
    fn maps_statuses_and_ignores_unknown_fields() {
        let d = with_session("map", r#"{"status":"waiting","name":"Tables","newField":{"a":1}}"#);
        let e = read(&d, &Fake { alive: true, shell: false }, &[]);
        assert_eq!(e[0].activity, Activity::NeedsYou);
        assert_eq!(e[0].name, "Tables");
    }

    #[test]
    fn a_status_from_the_future_is_unknown() {
        let d = with_session("future", r#"{"status":"pondering"}"#);
        assert_eq!(read(&d, &Fake { alive: true, shell: false }, &[])[0].activity, Activity::Unknown);
    }

    #[test]
    fn missing_status_means_starting() {
        let d = with_session("start", "{}");
        assert_eq!(read(&d, &Fake { alive: true, shell: false }, &[])[0].activity, Activity::Starting);
    }

    #[test]
    fn dead_process_is_dropped() {
        let d = with_session("dead", r#"{"status":"busy"}"#);
        assert!(read(&d, &Fake { alive: false, shell: false }, &[]).is_empty());
    }

    #[test]
    fn idle_with_a_shell_underneath_is_background_work() {
        let d = with_session("bg", r#"{"status":"idle"}"#);
        assert_eq!(read(&d, &Fake { alive: true, shell: true }, &[])[0].activity, Activity::Background);
    }

    #[test]
    fn half_written_file_keeps_the_last_state() {
        let d = with_session("partial", r#"{"status":"bu"#);
        let old = Entry {
            id: "claude-code:123".into(),
            source: SOURCE,
            name: "Old".into(),
            activity: Activity::Working,
            eta_ms: None,
        };
        let e = read(&d, &Fake { alive: true, shell: false }, std::slice::from_ref(&old));
        assert_eq!(e, vec![old]);
    }
}
