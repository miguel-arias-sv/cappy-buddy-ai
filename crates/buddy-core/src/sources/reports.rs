//! The universal adapter. Any script, agent or hook can drop a small JSON file here, which is how
//! tools with no adapter of their own, or no feedback at all, still reach the character.

use crate::model::{Activity, Entry};
use crate::platform::ProcessProbe;
use serde_json::{json, Value};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const SOURCE: &str = "report";
pub const DEFAULT_TTL_SECS: u64 = 6 * 3600;
/// How long a completed task stays listed.
pub const FINISHED_TTL_SECS: u64 = 120;

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub id: String,
    pub name: String,
    pub status: String,
    /// The process doing the work. The report disappears when it exits.
    pub pid: Option<u32>,
    pub proc_start: Option<u64>,
    pub eta_ms: Option<u64>,
    /// Rough percentage complete, 0 to 100.
    pub progress: Option<u8>,
    pub updated_ms: u64,
    pub ttl_secs: u64,
}

fn activity(status: &str) -> Option<Activity> {
    Some(match status {
        "working" => Activity::Working,
        "background" => Activity::Background,
        "waiting" => Activity::NeedsYou,
        "done" => Activity::Finished,
        "error" => Activity::Failed,
        _ => return None,
    })
}

pub fn valid_status(status: &str) -> bool {
    activity(status).is_some()
}

/// Reduce an id to a safe file name.
pub fn sanitize_id(id: &str) -> String {
    let clean: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '-' })
        .take(64)
        .collect();
    if clean.is_empty() { "task".into() } else { clean }
}

fn file_for(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{}.json", sanitize_id(id)))
}

pub fn write(dir: &Path, r: &Report) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let body = json!({
        "id": sanitize_id(&r.id), "name": r.name, "status": r.status, "pid": r.pid,
        "proc_start": r.proc_start.map(|v| v.to_string()), "eta_ms": r.eta_ms,
        "progress": r.progress, "updated_ms": r.updated_ms, "ttl_secs": r.ttl_secs,
    });
    // Rename into place so a reader never sees half a file.
    let path = file_for(dir, &r.id);
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, body.to_string())?;
    fs::rename(tmp, path)
}

pub fn remove(dir: &Path, id: &str) -> io::Result<()> {
    fs::remove_file(file_for(dir, id))
}

fn parse(v: &Value) -> Option<Report> {
    Some(Report {
        id: v["id"].as_str()?.to_string(),
        name: v["name"].as_str()?.to_string(),
        status: v["status"].as_str()?.to_string(),
        pid: v["pid"].as_u64().map(|p| p as u32),
        proc_start: v["proc_start"].as_str().and_then(|s| s.parse().ok()),
        eta_ms: v["eta_ms"].as_u64(),
        progress: v["progress"].as_u64().map(|p| p.min(100) as u8),
        updated_ms: v["updated_ms"].as_u64()?,
        ttl_secs: v["ttl_secs"].as_u64().unwrap_or(DEFAULT_TTL_SECS),
    })
}

pub fn read(dir: &Path, probe: &dyn ProcessProbe, now: u64) -> Vec<Entry> {
    let mut out = Vec::new();
    let Ok(listing) = fs::read_dir(dir) else { return out };
    for item in listing.flatten() {
        let path = item.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let parsed = fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| parse(&v));
        let Some(r) = parsed else { continue };
        let expired = now.saturating_sub(r.updated_ms) > r.ttl_secs * 1000;
        let gone = r.pid.is_some_and(|p| !probe.alive(p, r.proc_start));
        if expired || gone {
            let _ = fs::remove_file(&path);
            continue;
        }
        let state = activity(&r.status).unwrap_or(Activity::Unknown);
        let mut entry = Entry::new(format!("{SOURCE}:{}", r.id), SOURCE, r.name, state);
        entry.eta_ms = r.eta_ms;
        entry.progress = r.progress;
        out.push(entry);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(bool);
    impl ProcessProbe for Fake {
        fn alive(&self, _: u32, _: Option<u64>) -> bool {
            self.0
        }
        fn start_time(&self, _: u32) -> Option<u64> {
            None
        }
        fn has_shell_descendant(&self, _: u32) -> bool {
            false
        }
    }

    fn folder(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("buddy-report-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn report(pid: Option<u32>) -> Report {
        Report {
            id: "Long Job!".into(),
            name: "Simulation".into(),
            status: "working".into(),
            pid,
            proc_start: Some(134_384_062_292_028_702),
            eta_ms: Some(5_000),
            progress: Some(40),
            updated_ms: 1_000,
            ttl_secs: 60,
        }
    }

    #[test]
    fn round_trip() {
        let d = folder("trip");
        write(&d, &report(None)).unwrap();
        let e = read(&d, &Fake(true), 2_000);
        assert_eq!(e[0].id, "report:long-job-");
        assert_eq!(e[0].activity, Activity::Working);
        assert_eq!(e[0].eta_ms, Some(5_000));
        assert_eq!(e[0].progress, Some(40));
    }

    #[test]
    fn expired_reports_are_cleaned_up() {
        let d = folder("old");
        write(&d, &report(None)).unwrap();
        assert!(read(&d, &Fake(true), 62_000).is_empty());
        assert_eq!(fs::read_dir(&d).unwrap().count(), 0);
    }

    #[test]
    fn report_ends_with_its_process() {
        let d = folder("pid");
        write(&d, &report(Some(42))).unwrap();
        assert!(read(&d, &Fake(false), 2_000).is_empty());
    }

    #[test]
    fn ids_cannot_escape_the_folder() {
        assert_eq!(sanitize_id("../../evil"), "------evil");
        assert_eq!(sanitize_id(""), "task");
    }
}
