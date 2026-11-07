//! Follows a Claude Code transcript for its task list and latest message.
//!
//! This is the only code that touches conversation files. It reads forward from a saved position,
//! keeps the task list and the latest assistant message in memory, and never stores or sends them.
//! The format is undocumented, so anything unrecognized is skipped.

use crate::model::{Activity, Detail, Entry};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// How far back to look when a session is first opened.
const INITIAL_TAIL: u64 = 2 * 1024 * 1024;
/// Lines this long hold images or blobs, never a task list.
const MAX_LINE: usize = 4 * 1024 * 1024;
const MAX_MESSAGE_CHARS: usize = 280;

#[derive(Clone, Copy, PartialEq, Debug)]
enum StepState {
    Pending,
    Active,
    Done,
}

impl StepState {
    fn parse(s: &str) -> Self {
        match s {
            "completed" => StepState::Done,
            "in_progress" => StepState::Active,
            _ => StepState::Pending,
        }
    }
}

/// Parse a timestamp such as `2026-11-06T15:32:52.479Z` into milliseconds since the epoch.
pub fn parse_timestamp_ms(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[10] != b'T' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hh, mm, ss) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let frac = s.get(20..23).and_then(|f| f.parse::<u64>().ok()).unwrap_or(0);
    // Days from civil date, after Howard Hinnant's algorithm.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + hh * 3600 + mm * 60 + ss;
    u64::try_from(secs).ok().map(|v| v * 1000 + frac)
}

/// True when a user record is a new prompt, not a tool result coming back.
pub fn is_new_prompt(v: &Value) -> bool {
    if v["type"] != "user" || v["isSidechain"] == true {
        return false;
    }
    match v["message"]["content"].as_array() {
        Some(blocks) => !blocks.iter().any(|b| b["type"] == "tool_result"),
        None => true,
    }
}

/// Worth parsing: skips the bulky bookkeeping records by their first bytes.
pub fn is_conversation_line(line: &[u8]) -> bool {
    if line.len() > MAX_LINE {
        return false;
    }
    !line.starts_with(b"{\"type\":\"")
        || line.starts_with(b"{\"type\":\"user\"")
        || line.starts_with(b"{\"type\":\"assistant\"")
}

fn clean_message(text: &str) -> Option<String> {
    let plain: String = text.replace("**", "").replace('`', "");
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    if plain.is_empty() {
        return None;
    }
    if plain.chars().count() <= MAX_MESSAGE_CHARS {
        return Some(plain);
    }
    let cut: String = plain.chars().take(MAX_MESSAGE_CHARS).collect();
    Some(format!("{}...", cut.trim_end()))
}

/// Rough percentage from task steps: half credit for the active step, and never 0 or 100 while
/// work continues. Rounded to tens, because it is only ever a rough figure.
pub fn rough_percent(done: usize, active: usize, total: usize) -> Option<u8> {
    if total == 0 {
        return None;
    }
    let raw = (done as f32 + active.min(1) as f32 * 0.5) / total as f32;
    Some(((raw * 10.0).round() as u8 * 10).clamp(10, 90))
}

#[derive(Default)]
pub struct Follower {
    path: PathBuf,
    offset: u64,
    steps: Vec<(String, StepState)>,
    latest: Option<String>,
    turn_start_ms: Option<u64>,
    last_activity_ms: Option<u64>,
}

impl Follower {
    pub fn open(path: PathBuf) -> Self {
        let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        Follower { path, offset: size.saturating_sub(INITIAL_TAIL), ..Default::default() }
    }

    /// Read whatever was added since the last call.
    pub fn poll(&mut self) {
        let Ok(meta) = fs::metadata(&self.path) else { return };
        self.last_activity_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64);
        let size = meta.len();
        if size < self.offset {
            self.offset = 0; // The file was replaced.
        }
        if size - self.offset > 4 * INITIAL_TAIL {
            self.offset = size - INITIAL_TAIL;
        }
        if size == self.offset {
            return;
        }
        let mut buf = Vec::with_capacity((size - self.offset) as usize);
        let Ok(mut f) = File::open(&self.path) else { return };
        if f.seek(SeekFrom::Start(self.offset)).is_err() || f.read_to_end(&mut buf).is_err() {
            return;
        }
        // Only whole lines. The rest is read next time, once it is finished.
        let Some(end) = buf.iter().rposition(|&b| b == b'\n') else { return };
        for line in buf[..end].split(|&b| b == b'\n') {
            self.feed(line);
        }
        self.offset += end as u64 + 1;
    }

    fn feed(&mut self, line: &[u8]) {
        if !is_conversation_line(line) {
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else { return };
        if is_new_prompt(&v) {
            self.steps.clear();
            self.latest = None;
            self.turn_start_ms = v["timestamp"].as_str().and_then(parse_timestamp_ms);
            return;
        }
        if v["type"] != "assistant" || v["isSidechain"] == true {
            return;
        }
        let Some(blocks) = v["message"]["content"].as_array() else { return };
        for b in blocks {
            match b["type"].as_str() {
                Some("text") => {
                    if let Some(m) = b["text"].as_str().and_then(clean_message) {
                        self.latest = Some(m);
                    }
                }
                Some("tool_use") => self.tool(b["name"].as_str().unwrap_or(""), &b["input"]),
                _ => {}
            }
        }
    }

    fn tool(&mut self, name: &str, input: &Value) {
        if name == "TodoWrite" {
            if let Some(todos) = input["todos"].as_array() {
                self.steps = todos.iter().filter_map(|t| step(&t["content"], &t["status"])).collect();
            }
        } else if name.ends_with("update_plan") {
            if let Some(items) = input["items"].as_array() {
                self.steps = items.iter().filter_map(|t| step(&t["content"], &t["status"])).collect();
                return;
            }
            if input["advance"] == true {
                self.advance();
            }
            for d in input["done"].as_array().into_iter().flatten() {
                self.set_step(d, StepState::Done);
            }
            self.set_step(&input["start"], StepState::Active);
        }
    }

    fn advance(&mut self) {
        if let Some(s) = self.steps.iter_mut().find(|s| s.1 == StepState::Active) {
            s.1 = StepState::Done;
        }
        if let Some(s) = self.steps.iter_mut().find(|s| s.1 == StepState::Pending) {
            s.1 = StepState::Active;
        }
    }

    /// Step numbers start at 1 in the plan's own format.
    fn set_step(&mut self, number: &Value, state: StepState) {
        let Some(n) = number.as_u64().filter(|n| *n > 0) else { return };
        if let Some(s) = self.steps.get_mut(n as usize - 1) {
            s.1 = state;
        }
    }

    pub fn detail(&self) -> Detail {
        let count = |w: StepState| self.steps.iter().filter(|s| s.1 == w).count();
        let current = self
            .steps
            .iter()
            .find(|s| s.1 == StepState::Active)
            .or_else(|| self.steps.iter().find(|s| s.1 == StepState::Pending));
        Detail {
            steps_done: count(StepState::Done),
            steps_total: self.steps.len(),
            step: current.map(|s| s.0.clone()),
            latest: self.latest.clone(),
            turn_start_ms: self.turn_start_ms,
            last_activity_ms: self.last_activity_ms,
        }
    }

    pub fn percent(&self) -> Option<u8> {
        let count = |w: StepState| self.steps.iter().filter(|s| s.1 == w).count();
        rough_percent(count(StepState::Done), count(StepState::Active), self.steps.len())
    }
}

fn step(content: &Value, status: &Value) -> Option<(String, StepState)> {
    Some((content.as_str()?.to_string(), StepState::parse(status.as_str().unwrap_or(""))))
}

/// Find a session's transcript. Folder names are derived from the working directory, and their
/// spelling varies, so look the session up instead of rebuilding the name.
pub fn find_transcript(projects: &Path, session_id: &str) -> Option<PathBuf> {
    let file = format!("{session_id}.jsonl");
    fs::read_dir(projects).ok()?.flatten().map(|d| d.path().join(&file)).find(|p| p.is_file())
}

/// Adds task-list detail to active Claude Code and Antigravity entries.
#[derive(Default)]
pub struct Insights {
    followers: HashMap<String, Follower>,
    antigravity: crate::sources::antigravity::AgInsights,
}

impl Insights {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enrich(&mut self, entries: &mut [Entry], projects: &Path) {
        let live: HashSet<String> = entries
            .iter()
            .filter(|e| e.source != crate::sources::antigravity::SOURCE)
            .filter_map(|e| e.session_id.clone())
            .collect();
        self.followers.retain(|id, _| live.contains(id));
        for e in entries.iter_mut().filter(|e| e.source != crate::sources::antigravity::SOURCE) {
            let Some(id) = e.session_id.clone() else { continue };
            if !e.activity.is_active() && e.activity != Activity::Idle {
                continue;
            }
            if !self.followers.contains_key(&id) {
                let Some(path) = find_transcript(projects, &id) else { continue };
                self.followers.insert(id.clone(), Follower::open(path));
            }
            let Some(f) = self.followers.get_mut(&id) else { continue };
            if e.activity.is_active() {
                f.poll();
                e.detail = f.detail();
                e.progress = f.percent();
            }
        }
        self.antigravity.enrich(entries, &crate::paths::antigravity_brain_dir());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt() -> String {
        r#"{"type":"user","timestamp":"2026-11-06T15:32:52.479Z","message":{"content":"go"}}"#.into()
    }

    fn call(name: &str, input: &str) -> String {
        format!(
            r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","name":"{name}","input":{input}}}]}}}}"#
        )
    }

    fn fed(lines: &[String]) -> Follower {
        let mut f = Follower::default();
        for l in lines {
            f.feed(l.as_bytes());
        }
        f
    }

    const PLAN: &str = r#"{"items":[{"content":"One","status":"completed"},{"content":"Two","status":"in_progress"},{"content":"Three","status":"pending"},{"content":"Four","status":"pending"}]}"#;

    #[test]
    fn timestamps_match_a_known_instant() {
        assert_eq!(parse_timestamp_ms("2026-11-06T15:32:52.479Z"), Some(1_793_979_172_479));
        assert_eq!(parse_timestamp_ms("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(parse_timestamp_ms("nonsense"), None);
    }

    #[test]
    fn plan_gives_steps_and_percent() {
        let f = fed(&[prompt(), call("mcp__ccd_turn__update_plan", PLAN)]);
        let d = f.detail();
        assert_eq!((d.steps_done, d.steps_total), (1, 4));
        assert_eq!(d.step.as_deref(), Some("Two"));
        assert_eq!(f.percent(), Some(40));
    }

    #[test]
    fn advance_moves_to_the_next_step() {
        let f = fed(&[
            prompt(),
            call("mcp__ccd_turn__update_plan", PLAN),
            call("mcp__ccd_turn__update_plan", r#"{"advance":true}"#),
        ]);
        let d = f.detail();
        assert_eq!(d.steps_done, 2);
        assert_eq!(d.step.as_deref(), Some("Three"));
    }

    #[test]
    fn out_of_order_updates_work() {
        let f = fed(&[
            prompt(),
            call("mcp__ccd_turn__update_plan", PLAN),
            call("mcp__ccd_turn__update_plan", r#"{"done":[2],"start":4}"#),
        ]);
        assert_eq!(f.detail().step.as_deref(), Some("Four"));
    }

    #[test]
    fn todo_write_also_counts() {
        let input = r#"{"todos":[{"content":"A","status":"completed"},{"content":"B","status":"in_progress"}]}"#;
        assert_eq!(fed(&[prompt(), call("TodoWrite", input)]).detail().steps_total, 2);
    }

    #[test]
    fn a_new_prompt_clears_the_plan_but_a_tool_result_does_not() {
        let result = r#"{"type":"user","message":{"content":[{"type":"tool_result"}]}}"#.to_string();
        let f = fed(&[prompt(), call("update_plan", PLAN), result]);
        assert_eq!(f.detail().steps_total, 4);
        let f = fed(&[prompt(), call("update_plan", PLAN), prompt()]);
        assert_eq!(f.detail().steps_total, 0);
    }

    #[test]
    fn subagent_lines_are_ignored() {
        let side = r#"{"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"inner"}]}}"#;
        assert_eq!(fed(&[prompt(), side.to_string()]).detail().latest, None);
    }

    #[test]
    fn latest_message_is_cleaned_and_shortened() {
        let body = "word ".repeat(100);
        let msg = format!(
            r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"**Hi** `there`\n{body}"}}]}}}}"#
        );
        let latest = fed(&[prompt(), msg]).detail().latest.unwrap();
        assert!(latest.starts_with("Hi there word"));
        assert!(latest.chars().count() <= MAX_MESSAGE_CHARS + 3);
    }

    #[test]
    fn percent_is_rough_and_never_claims_done_or_zero() {
        assert_eq!(rough_percent(0, 1, 6), Some(10));
        assert_eq!(rough_percent(3, 0, 6), Some(50));
        assert_eq!(rough_percent(6, 0, 6), Some(90));
        assert_eq!(rough_percent(0, 0, 0), None);
    }

    #[test]
    fn bookkeeping_lines_are_skipped_cheaply() {
        assert!(!is_conversation_line(br#"{"type":"api-request-blob","x":1}"#));
        assert!(is_conversation_line(br#"{"parentUuid":"x","type":"assistant"}"#));
        assert!(is_conversation_line(br#"{"type":"user"}"#));
    }

    #[test]
    fn poll_reads_only_whole_lines_and_continues_later() {
        let dir = std::env::temp_dir().join(format!("buddy-follow-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.jsonl");
        let full = format!("{}\n{}\n", prompt(), call("update_plan", PLAN));
        let cut = full.len() - 20;
        fs::write(&path, &full[..cut]).unwrap();
        let mut f = Follower::open(path.clone());
        f.poll();
        assert_eq!(f.detail().steps_total, 0);
        fs::write(&path, &full).unwrap();
        f.poll();
        assert_eq!(f.detail().steps_total, 4);
    }
}
