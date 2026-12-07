//! A rough estimate of Claude's weekly limit between real readings.
//!
//! The desktop app's readings can be hours apart. Local transcripts record the tokens of every
//! reply, so past pairs of readings show roughly how much work moves the weekly figure by one
//! point, and that projects the figure forward from the last reading. It is a range, never a
//! single number, and it only sees work done on this computer: use from a phone, the web or
//! another computer isn't in these transcripts, so the real figure can be higher.
//!
//! Only timestamps, model names and token counts are read. Nothing is saved.

use super::claude_transcript::parse_timestamp_ms;
use serde_json::Value;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const WEEK_MS: u64 = 7 * 24 * 3_600_000;
/// Fewer past pairs than this is too little to project from.
const MIN_PAIRS: usize = 4;
const MAX_DEPTH: usize = 4;

/// One reply: when it was written and how heavy it was, in rough price units.
pub type Reply = (u64, f64);

/// Heavier models and written output count for more, as they do in list prices. The real formula
/// isn't published, which is one reason the result is a range.
fn weight(model: &str, usage: &Value) -> f64 {
    let model = model.to_ascii_lowercase();
    let tier = if model.contains("haiku") {
        1.0
    } else if model.contains("sonnet") {
        3.0
    } else {
        5.0
    };
    let n = |k: &str| usage[k].as_f64().unwrap_or(0.0);
    tier * (n("input_tokens")
        + 5.0 * n("output_tokens")
        + 1.25 * n("cache_creation_input_tokens")
        + 0.1 * n("cache_read_input_tokens"))
}

fn has_usage(line: &[u8]) -> bool {
    const NEEDLE: &[u8] = b"\"usage\"";
    line.starts_with(b"{") && line.windows(NEEDLE.len()).any(|w| w == NEEDLE)
}

/// Replies in one transcript written after `since`. `seen` drops the copies that a transcript
/// keeps of the same reply.
fn scan(path: &Path, since: u64, seen: &mut HashSet<String>, out: &mut Vec<Reply>) {
    let Ok(file) = File::open(path) else { return };
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if !has_usage(&line) {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&line) else { continue };
        let message = &v["message"];
        if v["type"] != "assistant" || !message["usage"].is_object() {
            continue;
        }
        let Some(t) = v["timestamp"].as_str().and_then(parse_timestamp_ms) else { continue };
        if t <= since {
            continue;
        }
        let key = format!("{}|{}", message["id"].as_str().unwrap_or(""), v["requestId"].as_str().unwrap_or(""));
        if seen.insert(key) {
            out.push((t, weight(message["model"].as_str().unwrap_or(""), &message["usage"])));
        }
    }
}

fn transcripts(dir: &Path, changed_after: u64, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(listing) = fs::read_dir(dir) else { return };
    for item in listing.flatten() {
        let path = item.path();
        let Ok(meta) = item.metadata() else { continue };
        if meta.is_dir() {
            if depth < MAX_DEPTH {
                transcripts(&path, changed_after, depth + 1, out);
            }
        } else if path.extension().is_some_and(|e| e == "jsonl") {
            let changed = meta.modified().ok().and_then(|m| m.duration_since(UNIX_EPOCH).ok());
            if changed.is_none_or(|d| d.as_millis() as u64 > changed_after) {
                out.push(path);
            }
        }
    }
}

/// Every reply written after `since`, oldest first. Transcripts untouched since then are skipped.
pub fn replies(projects: &Path, since: u64) -> Vec<Reply> {
    let mut files = Vec::new();
    transcripts(projects, since, 0, &mut files);
    let (mut seen, mut out) = (HashSet::new(), Vec::new());
    for f in &files {
        scan(f, since, &mut seen, &mut out);
    }
    out.sort_by_key(|r| r.0);
    out
}

/// The last weekly reset at or before `t`, given any one known reset time.
fn last_reset(anchor_ms: u64, t: u64) -> u64 {
    if t >= anchor_ms {
        anchor_ms + (t - anchor_ms) / WEEK_MS * WEEK_MS
    } else {
        anchor_ms - (anchor_ms - t).div_ceil(WEEK_MS) * WEEK_MS
    }
}

/// What the estimate says about right now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Estimate {
    pub low: u8,
    pub high: u8,
    /// The week started over after the last real reading, so that reading no longer applies.
    pub reset_since_reading: bool,
    /// When the current week ends, in seconds since the epoch.
    pub resets_secs: u64,
}

/// How much work moves the weekly figure by one point, learned from past readings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Model {
    /// The cautious and the generous ends: the quartiles of past pairs.
    per_point: (f64, f64),
    anchor_ms: u64,
}

impl Model {
    /// `readings` are (time, weekly percent) pairs, oldest first. `anchor_ms` is any weekly reset.
    pub fn learn(readings: &[(u64, u8)], replies: &[Reply], anchor_ms: u64) -> Option<Model> {
        let mut ratios = Vec::new();
        for pair in readings.windows(2) {
            let ((t0, p0), (t1, p1)) = (pair[0], pair[1]);
            // A week boundary inside the pair makes the change meaningless.
            if p1 <= p0 || last_reset(anchor_ms, t1) > t0 {
                continue;
            }
            let work: f64 = replies.iter().filter(|r| r.0 > t0 && r.0 <= t1).map(|r| r.1).sum();
            if work > 0.0 {
                ratios.push(work / f64::from(p1 - p0));
            }
        }
        if ratios.len() < MIN_PAIRS {
            return None;
        }
        ratios.sort_by(|a, b| a.total_cmp(b));
        let at = |q: usize| ratios[(ratios.len() - 1) * q / 4];
        Some(Model { per_point: (at(1), at(3)), anchor_ms })
    }

    /// Where the weekly figure probably is now, from the last real reading and the replies since.
    /// `since` must hold every reply after the earlier of that reading and the last reset.
    pub fn estimate(&self, reading: (u64, u8), since: &[Reply], now: u64) -> Option<Estimate> {
        let reset = last_reset(self.anchor_ms, now);
        let reset_since_reading = reset > reading.0;
        let (from, base) = if reset_since_reading { (reset, 0.0) } else { (reading.0, f64::from(reading.1)) };
        let work: f64 = since.iter().filter(|r| r.0 > from && r.0 <= now).map(|r| r.1).sum();
        if work == 0.0 && !reset_since_reading {
            return None; // Nothing new here, so the reading stands.
        }
        // Rounded to fives: anything finer would look more exact than it is.
        let fives = |points: f64| ((base + points).min(100.0) / 5.0).round() as u8 * 5;
        let (low, high) = (fives(work / self.per_point.1), fives(work / self.per_point.0));
        Some(Estimate { low, high, reset_since_reading, resets_secs: (reset + WEEK_MS) / 1000 })
    }

    /// The reading or the last reset, whichever is later: where `estimate` starts counting.
    pub fn counting_from(&self, reading_ms: u64, now: u64) -> u64 {
        last_reset(self.anchor_ms, now).max(reading_ms)
    }
}

impl Estimate {
    pub fn text(&self) -> String {
        if self.low == self.high {
            format!("about {}%", self.high)
        } else {
            format!("about {}-{}%", self.low, self.high)
        }
    }
}

/// A weekly reset time from Claude Code's own cached figures, in milliseconds. It may be weeks
/// old, which is fine: the reset falls on the same weekday and hour every week.
pub fn anchor_from_config(config: &Path) -> Option<u64> {
    let v: Value = serde_json::from_str(&fs::read_to_string(config).ok()?).ok()?;
    v["cachedUsageUtilization"]["utilization"]["seven_day"]["resets_at"].as_str().and_then(parse_timestamp_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 3_600_000;
    const ANCHOR: u64 = 10 * WEEK_MS;

    /// Readings an hour apart where every point of the limit costs between 80 and 120 units.
    fn learned() -> Model {
        let start = ANCHOR + HOUR;
        let readings: Vec<(u64, u8)> = (0..6).map(|i| (start + i * HOUR, (i * 10) as u8)).collect();
        let costs = [800.0, 900.0, 1000.0, 1100.0, 1200.0];
        let replies: Vec<Reply> = costs.iter().enumerate().map(|(i, c)| (start + i as u64 * HOUR + 1, *c)).collect();
        Model::learn(&readings, &replies, ANCHOR).unwrap()
    }

    #[test]
    fn projects_a_range_from_the_last_reading() {
        let m = learned();
        assert_eq!(m.per_point, (90.0, 110.0));
        let reading = (ANCHOR + 10 * HOUR, 60);
        let e = m.estimate(reading, &[(reading.0 + 1, 1980.0)], reading.0 + HOUR).unwrap();
        assert_eq!((e.low, e.high, e.reset_since_reading), (80, 80, false));
        assert_eq!(e.text(), "about 80%");
        let e = m.estimate(reading, &[(reading.0 + 1, 1000.0)], reading.0 + HOUR).unwrap();
        assert_eq!(e.text(), "about 70%");
        let e = m.estimate(reading, &[(reading.0 + 1, 3000.0)], reading.0 + HOUR).unwrap();
        assert_eq!(e.text(), "about 85-95%");
        assert_eq!(e.resets_secs, (ANCHOR + WEEK_MS) / 1000);
    }

    #[test]
    fn nothing_new_keeps_the_reading_and_the_cap_is_100() {
        let m = learned();
        let reading = (ANCHOR + 10 * HOUR, 60);
        assert_eq!(m.estimate(reading, &[], reading.0 + HOUR), None);
        assert_eq!(m.estimate(reading, &[(reading.0 - 5, 999.0)], reading.0 + HOUR), None);
        let e = m.estimate(reading, &[(reading.0 + 1, 1e9)], reading.0 + HOUR).unwrap();
        assert_eq!((e.low, e.high), (100, 100));
    }

    #[test]
    fn a_new_week_starts_from_zero() {
        let m = learned();
        let reading = (ANCHOR + 10 * HOUR, 60);
        let now = ANCHOR + WEEK_MS + 2 * HOUR;
        let since = [(reading.0 + 1, 5000.0), (ANCHOR + WEEK_MS + HOUR, 1000.0)];
        let e = m.estimate(reading, &since, now).unwrap();
        assert_eq!((e.low, e.high, e.reset_since_reading), (10, 10, true));
        assert_eq!(m.counting_from(reading.0, now), ANCHOR + WEEK_MS);
        assert_eq!(m.estimate(reading, &[], now).unwrap().text(), "about 0%");
    }

    #[test]
    fn too_little_history_or_a_week_boundary_teaches_nothing() {
        let readings = [(ANCHOR + HOUR, 10), (ANCHOR + 2 * HOUR, 20)];
        assert_eq!(Model::learn(&readings, &[(ANCHOR + HOUR + 1, 500.0)], ANCHOR), None);
        // The same five pairs, but each one straddles a reset.
        let readings: Vec<(u64, u8)> = (0..6).map(|i| (ANCHOR - HOUR + i * WEEK_MS, (i * 10) as u8)).collect();
        let replies: Vec<Reply> = (0..5).map(|i| (ANCHOR + i * WEEK_MS, 100.0)).collect();
        assert_eq!(Model::learn(&readings, &replies, ANCHOR), None);
    }

    #[test]
    fn resets_are_found_on_both_sides_of_the_anchor() {
        assert_eq!(last_reset(ANCHOR, ANCHOR), ANCHOR);
        assert_eq!(last_reset(ANCHOR, ANCHOR + WEEK_MS + 5), ANCHOR + WEEK_MS);
        assert_eq!(last_reset(ANCHOR, ANCHOR - 5), ANCHOR - WEEK_MS);
    }

    #[test]
    fn reads_replies_once_and_only_after_the_start() {
        let dir = std::env::temp_dir().join(format!("buddy-usage-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("project")).unwrap();
        let reply = |id: &str, time: &str| {
            format!(
                r#"{{"type":"assistant","timestamp":"{time}","requestId":"r","message":{{"id":"{id}","model":"claude-haiku-5-5","usage":{{"input_tokens":10,"output_tokens":2,"cache_read_input_tokens":100}}}}}}"#
            )
        };
        let lines = [
            reply("a", "2026-11-06T10:00:00.000Z"),
            reply("a", "2026-11-06T10:00:00.000Z"),
            reply("b", "2026-11-06T11:00:00.000Z"),
            r#"{"type":"user","timestamp":"2026-11-06T11:00:00.000Z","message":{"usage":{}}}"#.to_string(),
        ];
        fs::write(dir.join("project").join("s.jsonl"), lines.join("\n")).unwrap();
        let all = replies(&dir, 0);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].1, 10.0 + 10.0 + 10.0);
        let ten = parse_timestamp_ms("2026-11-06T10:00:00.000Z").unwrap();
        assert_eq!(replies(&dir, ten).len(), 1);
    }
}
