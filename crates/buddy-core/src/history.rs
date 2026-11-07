//! Learns how long turns usually take, from timestamps in local transcripts.
//!
//! Turn lengths have a long tail, and time left doesn't shrink steadily as a turn runs. So the
//! estimate is a range for "given it has run this long", which readjusts by itself. Only durations
//! are kept and cached, never any content.

use crate::sources::claude_transcript::{is_conversation_line, is_new_prompt, parse_timestamp_ms};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::Path;

/// Longer than this means someone walked away and came back.
const MAX_TURN_SECS: u64 = 6 * 3600;
const MIN_HISTORY: usize = 30;
const MIN_LONGER_TURNS: usize = 10;

/// Turn lengths in seconds, one per finished turn.
pub fn turn_durations(path: &Path) -> Vec<u32> {
    let mut out = Vec::new();
    let Ok(file) = File::open(path) else { return out };
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let mut line = Vec::new();
    let mut turn: Option<(u64, u64)> = None;
    let finish = |t: Option<(u64, u64)>, out: &mut Vec<u32>| {
        if let Some((start, end)) = t {
            let secs = end.saturating_sub(start) / 1000;
            if secs > 0 && secs < MAX_TURN_SECS {
                out.push(secs as u32);
            }
        }
    };
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if !is_conversation_line(&line) {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&line) else { continue };
        let Some(ms) = v["timestamp"]
            .as_str()
            .or_else(|| v["created_at"].as_str())
            .and_then(parse_timestamp_ms)
        else {
            continue;
        };
        if is_new_prompt(&v) || v["type"] == "USER_INPUT" {
            finish(turn.take(), &mut out);
            turn = Some((ms, ms));
        } else if (v["type"] == "assistant" && v["isSidechain"] != true) || v["source"] == "MODEL" {
            if let Some(t) = turn.as_mut() {
                t.1 = ms;
            }
        }
    }
    finish(turn, &mut out);
    out
}

#[derive(Default)]
pub struct Estimator {
    sorted: Vec<u32>,
}

impl Estimator {
    pub fn new(mut durations: Vec<u32>) -> Self {
        durations.sort_unstable();
        Estimator { sorted: durations }
    }

    /// Likely seconds left after running this long: from the 25th to the 80th percentile of what
    /// past turns of at least this length did. `None` when history can't honestly say.
    pub fn remaining(&self, elapsed_secs: u32) -> Option<(u32, u32)> {
        if self.sorted.len() < MIN_HISTORY {
            return None;
        }
        let start = self.sorted.partition_point(|d| *d <= elapsed_secs);
        let longer = &self.sorted[start..];
        if longer.len() < MIN_LONGER_TURNS {
            return None;
        }
        let at = |p: f32| longer[(longer.len() as f32 * p) as usize] - elapsed_secs;
        Some((at(0.25), at(0.8)))
    }
}

/// Read every transcript once, reusing cached results for files that haven't changed. The cache
/// holds durations only.
pub fn load(projects: &Path, cache: &Path) -> Estimator {
    let old: Value = fs::read_to_string(cache)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null);
    let mut files: HashMap<String, Value> = HashMap::new();
    let mut all = Vec::new();
    let folders = fs::read_dir(projects).into_iter().flatten().flatten();
    for transcript in folders.flat_map(|d| fs::read_dir(d.path()).into_iter().flatten().flatten()) {
        let path = transcript.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else { continue };
        let len = transcript.metadata().map(|m| m.len()).unwrap_or(0);
        let known = &old[&name];
        let durations: Vec<u32> = if known["len"].as_u64() == Some(len) {
            known["turns"].as_array().into_iter().flatten().filter_map(|t| t.as_u64()).map(|t| t as u32).collect()
        } else {
            turn_durations(&path)
        };
        all.extend_from_slice(&durations);
        files.insert(name, json!({ "len": len, "turns": durations }));
    }
    let agy_brain = crate::paths::antigravity_brain_dir();
    for item in fs::read_dir(&agy_brain).into_iter().flatten().flatten() {
        let id = item.file_name().to_string_lossy().into_owned();
        let path = item.path().join(".system_generated").join("logs").join("transcript.jsonl");
        let Ok(meta) = fs::metadata(&path) else { continue };
        let len = meta.len();
        let key = format!("agy-{id}.jsonl");
        let known = &old[&key];
        let durations: Vec<u32> = if known["len"].as_u64() == Some(len) {
            known["turns"].as_array().into_iter().flatten().filter_map(|t| t.as_u64()).map(|t| t as u32).collect()
        } else {
            turn_durations(&path)
        };
        all.extend_from_slice(&durations);
        files.insert(key, json!({ "len": len, "turns": durations }));
    }
    if let Some(dir) = cache.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _ = fs::write(cache, Value::from(serde_json::Map::from_iter(files)).to_string());
    Estimator::new(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn estimator() -> Estimator {
        Estimator::new((1..=100).map(|n| n * 10).collect())
    }

    #[test]
    fn range_comes_from_turns_at_least_this_long() {
        let (lo, hi) = estimator().remaining(600).unwrap();
        assert!(lo < hi);
        assert_eq!((lo, hi), (110, 330));
    }

    #[test]
    fn range_readjusts_as_time_passes() {
        let early = estimator().remaining(60).unwrap();
        let late = estimator().remaining(600).unwrap();
        assert_ne!(early, late);
    }

    #[test]
    fn no_guess_without_enough_history() {
        assert_eq!(Estimator::new(vec![100; 5]).remaining(10), None);
    }

    #[test]
    fn no_guess_beyond_anything_seen() {
        assert_eq!(estimator().remaining(960), None);
    }

    #[test]
    fn durations_ignore_tool_results_and_subagents() {
        let dir = std::env::temp_dir().join(format!("buddy-history-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.jsonl");
        let body = [
            r#"{"type":"user","timestamp":"2026-11-06T10:00:00.000Z","message":{"content":"go"}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-06T10:00:30.000Z","message":{"content":[]}}"#,
            r#"{"type":"user","timestamp":"2026-11-06T10:00:40.000Z","message":{"content":[{"type":"tool_result"}]}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-06T10:01:40.000Z","message":{"content":[]}}"#,
            r#"{"type":"assistant","isSidechain":true,"timestamp":"2026-11-06T10:09:00.000Z","message":{"content":[]}}"#,
            r#"{"type":"user","timestamp":"2026-11-06T11:00:00.000Z","message":{"content":"next"}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-06T11:00:05.000Z","message":{"content":[]}}"#,
        ]
        .join("\n");
        fs::write(&path, body).unwrap();
        assert_eq!(turn_durations(&path), vec![100, 5]);
    }
}
