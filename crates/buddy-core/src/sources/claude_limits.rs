//! Claude's plan limits: the 5-hour and weekly windows.
//!
//! Two local sources, and whichever is newer wins:
//! - Claude Code hands the limits to a status line command, the only documented place they appear.
//!   `buddy claude-statusline` saves them, which covers terminal sessions.
//! - The Claude desktop app keeps a small history of its own, `plan-usage-history.json`. It is
//!   undocumented, and the app only adds to it often after its usage panel has been opened.
//!
//! Nothing is fetched and no sign-in is read. With neither source there is nothing to show.

use super::claude_usage::{self, Estimate, Model};
use serde_json::{json, Value};
use std::fs;
use std::io;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    /// How much of the window is used, 0 to 100.
    pub percent: u8,
    /// When the window resets, in seconds since the Unix epoch. Zero when unknown.
    pub resets_secs: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    pub five_hour: Option<Window>,
    pub seven_day: Option<Window>,
    /// When these figures were handed over.
    pub fetched_ms: u64,
    /// True when they come from the desktop app's history, which the person can refresh.
    pub from_desktop: bool,
    /// Where the weekly figure probably is now, when the reading is old enough to have moved.
    pub weekly_now: Option<Estimate>,
}

fn window(v: &Value) -> Option<Window> {
    let percent = v["used_percentage"].as_f64()?.round().clamp(0.0, 100.0) as u8;
    let resets_secs = v["resets_at"].as_f64().map_or(0, |s| s.max(0.0) as u64);
    Some(Window { percent, resets_secs })
}

fn window_json(w: Option<Window>) -> Value {
    w.map_or(Value::Null, |w| json!({ "used_percentage": w.percent, "resets_at": w.resets_secs }))
}

/// Save the limits from a status line payload. A payload without them, which is normal before a
/// session's first reply, keeps the figures already saved and only records that it was seen.
pub fn save(path: &Path, input: &str, now: u64) -> io::Result<()> {
    // Some shells put a byte-order mark in front of what they pipe.
    let payload: Value = serde_json::from_str(input.trim_start_matches('\u{feff}')).unwrap_or(Value::Null);
    let mut body = fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    body["seen_ms"] = json!(now);
    let limits = &payload["rate_limits"];
    let (five, seven) = (window(&limits["five_hour"]), window(&limits["seven_day"]));
    if five.is_some() || seven.is_some() {
        body["fetched_ms"] = json!(now);
        body["five_hour"] = window_json(five);
        body["seven_day"] = window_json(seven);
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // Rename into place so a reader never sees half a file.
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, body.to_string())?;
    fs::rename(tmp, path)
}

/// The saved limits, without any window that has already reset.
pub fn read(path: &Path, now: u64) -> Option<Limits> {
    let v: Value = serde_json::from_str(&fs::read_to_string(path).ok()?).ok()?;
    let live = |w: Option<Window>| w.filter(|w| w.resets_secs == 0 || w.resets_secs * 1000 > now);
    let limits = Limits {
        five_hour: live(window(&v["five_hour"])),
        seven_day: live(window(&v["seven_day"])),
        fetched_ms: v["fetched_ms"].as_u64()?,
        from_desktop: false,
        weekly_now: None,
    };
    (limits.five_hour.is_some() || limits.seven_day.is_some()).then_some(limits)
}

const FIVE_HOURS_MS: u64 = 5 * 3_600_000;
const SEVEN_DAYS_MS: u64 = 7 * 24 * 3_600_000;

/// The newest reading in the desktop app's history. It carries no reset times, so a reading
/// older than its own window says nothing about the current one and is dropped.
pub fn read_history(path: &Path, now: u64) -> Option<Limits> {
    let v: Value = serde_json::from_str(&fs::read_to_string(path).ok()?).ok()?;
    let newest = v["samples"].as_array()?.iter().max_by_key(|s| s["t"].as_u64().unwrap_or(0))?;
    let fetched_ms = newest["t"].as_u64()?;
    let age = now.saturating_sub(fetched_ms);
    let percent = |key: &str, window_ms: u64| {
        let p = newest["u"][key].as_f64().filter(|_| age < window_ms)?;
        Some(Window { percent: p.round().clamp(0.0, 100.0) as u8, resets_secs: 0 })
    };
    let limits = Limits {
        five_hour: percent("fh", FIVE_HOURS_MS),
        seven_day: percent("sd", SEVEN_DAYS_MS),
        fetched_ms,
        from_desktop: true,
        weekly_now: None,
    };
    (limits.five_hour.is_some() || limits.seven_day.is_some()).then_some(limits)
}

/// Every weekly reading the desktop app has kept, as (time, percent), oldest first.
pub fn weekly_readings(history_files: &[std::path::PathBuf]) -> Vec<(u64, u8)> {
    let mut out = Vec::new();
    for f in history_files {
        let parsed = fs::read_to_string(f).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok());
        for s in parsed.iter().flat_map(|v| v["samples"].as_array()).flatten() {
            if let (Some(t), Some(p)) = (s["t"].as_u64(), s["u"]["sd"].as_f64()) {
                out.push((t, p.round().clamp(0.0, 100.0) as u8));
            }
        }
    }
    out.sort_by_key(|r| r.0);
    out
}

/// One weekly reset time, in milliseconds: from a status line payload if one was ever saved,
/// otherwise from Claude Code's cached figures.
fn weekly_anchor_ms(statusline_file: &Path, config_file: &Path) -> Option<u64> {
    let saved = fs::read_to_string(statusline_file).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok());
    saved
        .and_then(|v| v["seven_day"]["resets_at"].as_u64())
        .filter(|s| *s > 0)
        .map(|s| s * 1000)
        .or_else(|| claude_usage::anchor_from_config(config_file))
}

/// Learn how local work moves the weekly figure. Reads token counts from every transcript since
/// the first reading, so call it off the main thread.
pub fn learn_weekly(
    statusline_file: &Path,
    config_file: &Path,
    history_files: &[std::path::PathBuf],
    projects: &Path,
) -> Option<Model> {
    let anchor = weekly_anchor_ms(statusline_file, config_file)?;
    let readings = weekly_readings(history_files);
    let replies = claude_usage::replies(projects, readings.first()?.0);
    Model::learn(&readings, &replies, anchor)
}

impl Limits {
    /// Add an estimate of the weekly figure now. Exact figures from a status line don't need one.
    pub fn with_estimate(mut self, model: &Model, history_files: &[std::path::PathBuf], projects: &Path, now: u64) -> Self {
        if !self.from_desktop {
            return self;
        }
        if let Some(reading) = weekly_readings(history_files).last().copied() {
            let since = claude_usage::replies(projects, model.counting_from(reading.0, now));
            self.weekly_now = model.estimate(reading, &since, now);
        }
        self
    }
}

/// The most recent figures from either source.
pub fn latest(statusline_file: &Path, history_files: &[std::path::PathBuf], now: u64) -> Option<Limits> {
    history_files
        .iter()
        .filter_map(|f| read_history(f, now))
        .chain(read(statusline_file, now))
        .max_by_key(|l| l.fetched_ms)
}

/// A rough span: minutes, then hours, then days.
fn span(ms: u64) -> String {
    let minutes = ms / 60_000;
    match minutes {
        0..=59 => format!("{} min", minutes.max(1)),
        60..=2879 => format!("{} h", minutes / 60),
        _ => format!("{} days", minutes / 1440),
    }
}

/// How old the figures may be before the panel says so.
const FRESH_MS: u64 = 10 * 60_000;
/// The desktop app adds a reading about every 15 minutes while it is sampling.
const STALE_MS: u64 = 30 * 60_000;

impl Limits {
    /// Lines for the top of the hover panel.
    pub fn lines(&self, now: u64) -> Vec<String> {
        let line = |name: &str, w: Window| {
            let resets = (w.resets_secs * 1000).checked_sub(now).filter(|_| w.resets_secs > 0);
            let resets = resets.map(|ms| format!(", resets in {}", span(ms))).unwrap_or_default();
            format!("{name}: {}% used{resets}", w.percent)
        };
        let mut out = Vec::new();
        if let Some(w) = self.five_hour {
            out.push(line("5-hour limit", w));
        }
        let resets = |e: Estimate| span((e.resets_secs * 1000).saturating_sub(now));
        match (self.seven_day, self.weekly_now) {
            (_, Some(e)) if e.reset_since_reading => {
                out.push(format!("Weekly limit: new week, now {}, resets in {}", e.text(), resets(e)));
            }
            (Some(w), Some(e)) => {
                out.push(format!("Weekly limit: {}% used, now {}, resets in {}", w.percent, e.text(), resets(e)));
            }
            (Some(w), None) => out.push(line("Weekly limit", w)),
            (None, _) => {}
        }
        let age = now.saturating_sub(self.fetched_ms);
        if age > FRESH_MS {
            out.push(format!("Limits as of {} ago", span(age)));
        }
        if self.from_desktop && age > STALE_MS {
            out.push("Open Usage in Claude's settings to refresh".into());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn file(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("buddy-limits-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d.join("claude-limits.json")
    }

    const PAYLOAD: &str = r#"{"model":{"id":"x"},"rate_limits":{
        "five_hour":{"used_percentage":6.4,"resets_at":20000},
        "seven_day":{"used_percentage":13,"resets_at":500000}}}"#;

    #[test]
    fn saved_limits_come_back_as_panel_lines() {
        let f = file("trip");
        save(&f, PAYLOAD, 10_000_000).unwrap();
        let l = read(&f, 10_000_000).unwrap();
        assert_eq!(l.five_hour, Some(Window { percent: 6, resets_secs: 20_000 }));
        assert_eq!(
            l.lines(10_000_000),
            ["5-hour limit: 6% used, resets in 2 h", "Weekly limit: 13% used, resets in 5 days"]
        );
        assert_eq!(l.lines(10_000_000 + 3_600_000).last().unwrap(), "Limits as of 1 h ago");
    }

    #[test]
    fn a_window_that_has_reset_is_dropped() {
        let f = file("reset");
        save(&f, PAYLOAD, 10_000_000).unwrap();
        let l = read(&f, 20_000_001).unwrap();
        assert_eq!(l.five_hour, None);
        assert!(l.seven_day.is_some());
        assert!(read(&f, 500_000_001).is_none());
    }

    #[test]
    fn a_payload_without_limits_keeps_the_saved_ones() {
        let f = file("keep");
        save(&f, PAYLOAD, 10_000_000).unwrap();
        save(&f, r#"{"model":{"id":"x"}}"#, 10_060_000).unwrap();
        save(&f, "not json", 10_070_000).unwrap();
        assert_eq!(read(&f, 10_070_000).unwrap().fetched_ms, 10_000_000);
    }

    fn history(tag: &str, body: &str) -> PathBuf {
        let f = file(tag).with_file_name("plan-usage-history.json");
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(&f, body).unwrap();
        f
    }

    const HOUR: u64 = 3_600_000;
    const HISTORY: &str = r#"{"version":2,"samples":[
        {"t":7200000,"org":"o","u":{"fh":45,"sd":62,"xu":0}},
        {"t":3600000,"org":"o","u":{"fh":14,"sd":44,"xu":0}}]}"#;

    #[test]
    fn desktop_history_gives_the_newest_reading() {
        let f = history("hist", HISTORY);
        let l = read_history(&f, 2 * HOUR + 60_000).unwrap();
        assert_eq!((l.five_hour.unwrap().percent, l.seven_day.unwrap().percent), (45, 62));
        assert_eq!(l.lines(2 * HOUR + 60_000), ["5-hour limit: 45% used", "Weekly limit: 62% used"]);
        assert_eq!(
            l.lines(5 * HOUR),
            [
                "5-hour limit: 45% used",
                "Weekly limit: 62% used",
                "Limits as of 3 h ago",
                "Open Usage in Claude's settings to refresh"
            ]
        );
    }

    #[test]
    fn an_old_reading_loses_its_five_hour_figure_then_everything() {
        let f = history("old", HISTORY);
        let l = read_history(&f, 8 * HOUR).unwrap();
        assert_eq!((l.five_hour, l.seven_day.map(|w| w.percent)), (None, Some(62)));
        assert!(read_history(&f, 8 * 24 * HOUR).is_none());
        assert!(read_history(&history("odd", r#"{"samples":"no"}"#), 1).is_none());
    }

    #[test]
    fn the_newer_source_wins() {
        let status = file("both");
        let hist = history("both-h", HISTORY);
        save(&status, PAYLOAD, 10_000_000).unwrap();
        // The status line reading is newer than the history's last sample.
        assert!(!latest(&status, std::slice::from_ref(&hist), 10_000_000).unwrap().from_desktop);
        // Without it, the history is used.
        assert!(latest(&file("gone"), &[hist], 10_000_000).unwrap().from_desktop);
    }

    #[test]
    fn an_estimate_is_added_to_the_weekly_line() {
        let f = history("est", HISTORY);
        let mut l = read_history(&f, 5 * HOUR).unwrap();
        let week = 7 * 24 * HOUR;
        l.weekly_now = Some(Estimate { low: 70, high: 80, reset_since_reading: false, resets_secs: week / 1000 });
        assert_eq!(l.lines(5 * HOUR)[1], "Weekly limit: 62% used, now about 70-80%, resets in 6 days");
        l.weekly_now = Some(Estimate { low: 0, high: 5, reset_since_reading: true, resets_secs: week / 1000 });
        assert_eq!(l.lines(5 * HOUR)[1], "Weekly limit: new week, now about 0-5%, resets in 6 days");
        assert_eq!(weekly_readings(&[f]), [(3_600_000, 44), (7_200_000, 62)]);
    }

    #[test]
    fn nothing_saved_means_nothing_shown() {
        assert!(read(&file("none"), 1).is_none());
    }
}
