//! Antigravity (Google Antigravity IDE / 2.0 / CLI) adapter.
//!
//! Antigravity gives every conversation and every spawned subagent its own UUID folder under
//! `~/.gemini/antigravity/brain/<conversation-id>/`, writing each step live to
//! `.system_generated/logs/transcript.jsonl` and optional task checklists to `task.md`.
//!
//! When lifecycle hooks (`~/.gemini/config/hooks.json`) are enabled, they also write immediate
//! status transitions (`busy`, `waiting`, `background`, `idle`, `error`) to
//! `~/.cappy-buddy-ai/antigravity/<conversation-id>.json`. Combining both sources gives instant
//! state changes from hooks while discovering sessions and subagents automatically from disk.

use crate::model::{Activity, Detail, Entry};
use crate::sources::claude_transcript::{parse_timestamp_ms, rough_percent};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub const SOURCE: &str = "antigravity";

/// Keep recent conversations visible as idle for 6 hours.
const IDLE_TTL_MS: u64 = 6 * 3600 * 1000;
/// A turn with no new step for 15 minutes (for example after a cancel with no hook) is treated as idle.
const STALE_ACTIVE_MS: u64 = 15 * 60 * 1000;
/// A tool, question or background job produces no steps while it runs, so it gets longer.
const LONG_RUN_MS: u64 = 2 * 3600 * 1000;
/// With session details off the transcript isn't opened, so only its modified time is known.
const METADATA_ACTIVE_MS: u64 = 2 * 60 * 1000;
const TAIL_STATUS_BYTES: u64 = 64 * 1024;
const INITIAL_TAIL: u64 = 2 * 1024 * 1024;
const MAX_LINE: usize = 4 * 1024 * 1024;
const MAX_MESSAGE_CHARS: usize = 280;
const MAX_TITLE_CHARS: usize = 40;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum StepState {
    Pending,
    Active,
    Done,
}

fn activity_from_hook(status: &str) -> Activity {
    match status {
        "starting" => Activity::Starting,
        "busy" | "working" => Activity::Working,
        "waiting" => Activity::NeedsYou,
        "background" | "shell" => Activity::Background,
        "idle" | "done" => Activity::Idle,
        "error" | "failed" => Activity::Failed,
        _ => Activity::Unknown,
    }
}

pub fn is_conversation_id(name: &str) -> bool {
    name.len() >= 8
        && !name.starts_with('.')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn short_id(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

fn hook_file(dir: &Path, id: &str) -> PathBuf {
    let clean: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '-' })
        .take(64)
        .collect();
    dir.join(format!("{clean}.json"))
}

/// Write a hook state record atomically so the widget never reads a half-written file.
pub fn write_hook(dir: &Path, id: &str, status: &str, now: u64) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let body = json!({
        "conversationId": id,
        "status": status,
        "updatedAt": now,
    });
    let path = hook_file(dir, id);
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, body.to_string())?;
    fs::rename(tmp, path)
}

/// Process a hook payload from Antigravity's `stdin` and return the JSON response expected on `stdout`.
pub fn handle_hook_stdin(dir: &Path, event: &str, input: &str, now: u64) -> String {
    let Ok(v) = serde_json::from_str::<Value>(input) else {
        return "{}".into();
    };
    let Some(id) = v["conversationId"].as_str().filter(|s| !s.is_empty()) else {
        return "{}".into();
    };
    match event {
        "SessionStart" | "PreInvocation" | "PostToolUse" => {
            let _ = write_hook(dir, id, "busy", now);
            "{}".into()
        }
        "PreToolUse" => {
            let tool = v["toolCall"]["name"].as_str().unwrap_or("");
            let status = if tool == "ask_question" { "waiting" } else { "busy" };
            let _ = write_hook(dir, id, status, now);
            r#"{"decision":"allow"}"#.into()
        }
        "Stop" => {
            let reason = v["terminationReason"].as_str().unwrap_or("");
            let fully_idle = v["fullyIdle"].as_bool().unwrap_or(true);
            let status = if reason == "ERROR" {
                "error"
            } else if !fully_idle {
                "background"
            } else {
                "idle"
            };
            let _ = write_hook(dir, id, status, now);
            "{}".into()
        }
        _ => "{}".into(),
    }
}

fn unquote(v: &Value) -> Option<&str> {
    v.as_str().map(|s| s.trim_matches('"')).filter(|s| !s.is_empty())
}

/// What one transcript step says: the activity, and whether a tool is still out.
///
/// A command waiting for approval looks exactly like one that is running, because neither writes
/// a step until it ends. So an approval can't be told from the transcript and isn't guessed at.
fn infer_line(line: &[u8]) -> Option<(Activity, bool)> {
    let v: Value = serde_json::from_slice(line).ok()?;
    Some(match v["type"].as_str()? {
        "PLANNER_RESPONSE" => match v["tool_calls"].as_array().filter(|c| !c.is_empty()) {
            Some(calls) if calls.iter().any(|c| c["name"] == "ask_question") => (Activity::NeedsYou, true),
            Some(_) => (Activity::Working, true),
            None if v["status"] == "ERROR" => (Activity::Failed, false),
            None => (Activity::Idle, false),
        },
        // Input, tool results and system messages all mean the model is about to respond.
        _ => (Activity::Working, v["status"] == "RUNNING"),
    })
}

/// A background job is announced by a `RUNNING` step and ends with a system message.
fn background_job_open<'a>(earlier_lines: impl Iterator<Item = &'a [u8]>) -> bool {
    for line in earlier_lines {
        let Ok(v) = serde_json::from_slice::<Value>(line) else { continue };
        match v["type"].as_str() {
            Some("SYSTEM_MESSAGE" | "USER_INPUT") => return false,
            Some("GENERIC") if v["status"] == "RUNNING" => return true,
            _ => {}
        }
    }
    false
}

/// A session's state from the end of its transcript, newest line last.
fn tail_state(tail: &[u8]) -> Option<(Activity, bool)> {
    let mut lines = tail.rsplit(|&b| b == b'\n').filter(|l| !l.is_empty());
    let (activity, tool_out) = infer_line(lines.next()?)?;
    if activity == Activity::Idle && background_job_open(lines) {
        return Some((Activity::Background, true));
    }
    Some((activity, tool_out))
}

/// Turns an active state that has gone silent for too long into idle, wherever it came from.
fn expire(state: Activity, last_ms: u64, tool_out: bool, now: u64) -> Activity {
    let long = tool_out || matches!(state, Activity::Background | Activity::NeedsYou);
    let limit = if long { LONG_RUN_MS } else { STALE_ACTIVE_MS };
    if state.is_active() && now.saturating_sub(last_ms) > limit {
        Activity::Idle
    } else {
        state
    }
}

/// The transcript's end, up to its last complete line.
fn read_tail(path: &Path) -> Option<Vec<u8>> {
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    if len == 0 {
        return None;
    }
    let start = len.saturating_sub(TAIL_STATUS_BYTES);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::with_capacity((len - start) as usize);
    f.read_to_end(&mut buf).ok()?;
    let end = buf.iter().rposition(|&b| b == b'\n')?;
    buf.truncate(end);
    Some(buf)
}

fn modified_ms(path: &Path) -> Option<u64> {
    fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis() as u64)
}

fn read_hooks(dir: &Path, now: u64) -> HashMap<String, (Activity, u64)> {
    let mut out = HashMap::new();
    let Ok(listing) = fs::read_dir(dir) else { return out };
    for item in listing.flatten() {
        let path = item.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let parsed = fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok());
        let Some(v) = parsed else { continue };
        let Some(id) = v["conversationId"].as_str().map(str::to_string) else { continue };
        let Some(updated) = v["updatedAt"].as_u64() else { continue };
        if now.saturating_sub(updated) > IDLE_TTL_MS {
            let _ = fs::remove_file(&path);
            continue;
        }
        let act = v["status"].as_str().map_or(Activity::Unknown, activity_from_hook);
        out.insert(id, (act, updated));
    }
    out
}

/// Find Antigravity sessions. With `details` off no transcript is opened, so status comes from
/// hooks and the transcript's modified time alone.
pub fn read(hooks_dir: &Path, brain_dir: &Path, now: u64, details: bool) -> Vec<Entry> {
    let mut hooks = read_hooks(hooks_dir, now);
    let mut out = Vec::new();

    if let Ok(listing) = fs::read_dir(brain_dir) {
        for item in listing.flatten() {
            let file_name = item.file_name();
            let id = file_name.to_string_lossy();
            if !is_conversation_id(&id) {
                continue;
            }
            let transcript = item.path().join(".system_generated").join("logs").join("transcript.jsonl");
            let Some(mod_ms) = modified_ms(&transcript) else { continue };
            let hook = hooks.remove(id.as_ref());
            if now.saturating_sub(mod_ms) > IDLE_TTL_MS && hook.is_none() {
                continue;
            }
            let (transcript_act, tool_out) = if details {
                read_tail(&transcript).and_then(|t| tail_state(&t)).unwrap_or((Activity::Idle, false))
            } else {
                let recent = now.saturating_sub(mod_ms) <= METADATA_ACTIVE_MS;
                // Nothing says whether a tool is out, so don't risk calling a long job finished.
                (if recent { Activity::Working } else { Activity::Idle }, true)
            };

            let state = match hook {
                Some((h_act, h_ms)) if !details || h_ms >= mod_ms => h_act,
                Some((Activity::Background, _)) if transcript_act == Activity::Idle => Activity::Background,
                _ => transcript_act,
            };
            let last_ms = hook.map_or(mod_ms, |(_, h_ms)| h_ms.max(mod_ms));
            let state = expire(state, last_ms, tool_out, now);

            let name = format!("Antigravity ({})", short_id(&id));
            let mut entry = Entry::new(format!("{SOURCE}:{id}"), SOURCE, name, state);
            entry.session_id = Some(id.into_owned());
            out.push(entry);
        }
    }

    for (id, (state, h_ms)) in hooks {
        let name = format!("Antigravity ({})", short_id(&id));
        let mut entry = Entry::new(format!("{SOURCE}:{id}"), SOURCE, name, expire(state, h_ms, false, now));
        entry.session_id = Some(id);
        out.push(entry);
    }
    out
}

fn clean_text(text: &str, max_chars: usize) -> Option<String> {
    let plain: String = text.replace("**", "").replace('`', "");
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    if plain.is_empty() {
        return None;
    }
    if plain.chars().count() <= max_chars {
        return Some(plain);
    }
    let cut: String = plain.chars().take(max_chars).collect();
    Some(format!("{}...", cut.trim_end()))
}

/// Extract a short session title from the first `USER_INPUT` step of an Antigravity transcript.
pub fn parse_title_from_first_line(line: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(line).ok()?;
    let content = v["content"].as_str()?;
    if let Some(start) = content.find("<USER_REQUEST>") {
        let rest = &content[start + "<USER_REQUEST>".len()..];
        let body = rest.split("</USER_REQUEST>").next().unwrap_or(rest);
        let first_line = body.lines().map(str::trim).find(|l| !l.is_empty())?;
        let topic = clean_text(first_line, MAX_TITLE_CHARS)?;
        Some(format!("AGY: {topic}"))
    } else {
        let first_line = content.lines().map(str::trim).find(|l| !l.is_empty())?;
        let topic = clean_text(first_line, MAX_TITLE_CHARS)?;
        Some(format!("AGY Subagent: {topic}"))
    }
}

fn read_first_line(path: &Path) -> Option<Vec<u8>> {
    let mut f = File::open(path).ok()?;
    let mut buf = vec![0u8; 8192];
    let n = f.read(&mut buf).ok()?;
    buf.truncate(n);
    let end = buf.iter().position(|&b| b == b'\n').unwrap_or(buf.len());
    if end == 0 { None } else { Some(buf[..end].to_vec()) }
}

/// Parse markdown checklist items (`- [x]`, `- [/]`, `- [ ]`) from an Antigravity `task.md` artifact.
pub fn parse_task_markdown(md: &str) -> Vec<(String, StepState)> {
    let mut steps = Vec::new();
    for raw in md.lines() {
        let line = raw.trim_start();
        let rest = line.strip_prefix("- ").or_else(|| line.strip_prefix("* "));
        let Some(rest) = rest else { continue };
        let (state, label) = if let Some(t) = rest.strip_prefix("[x] ").or_else(|| rest.strip_prefix("[X] ")) {
            (StepState::Done, t)
        } else if let Some(t) = rest.strip_prefix("[/] ") {
            (StepState::Active, t)
        } else if let Some(t) = rest.strip_prefix("[ ] ") {
            (StepState::Pending, t)
        } else {
            continue;
        };
        if let Some(clean) = clean_text(label, 80) {
            steps.push((clean, state));
        }
    }
    steps
}

/// A checklist last touched before the current turn began belongs to earlier work. When the turn's
/// start isn't known, for example in a very long transcript, the checklist gets the benefit of the doubt.
fn task_is_current(task_modified_ms: Option<u64>, turn_start_ms: Option<u64>) -> bool {
    task_modified_ms.is_some_and(|m| turn_start_ms.is_none_or(|start| m >= start))
}

#[derive(Default)]
pub struct AgFollower {
    transcript: PathBuf,
    task_md: PathBuf,
    offset: u64,
    title: Option<String>,
    steps: Vec<(String, StepState)>,
    tool_step: Option<String>,
    latest: Option<String>,
    turn_start_ms: Option<u64>,
    last_activity_ms: Option<u64>,
}

impl AgFollower {
    pub fn open(dir: PathBuf) -> Self {
        let transcript = dir.join(".system_generated").join("logs").join("transcript.jsonl");
        let task_md = dir.join("task.md");
        let size = fs::metadata(&transcript).map(|m| m.len()).unwrap_or(0);
        let title = read_first_line(&transcript).and_then(|l| parse_title_from_first_line(&l));
        AgFollower {
            transcript,
            task_md,
            offset: size.saturating_sub(INITIAL_TAIL),
            title,
            ..Default::default()
        }
    }

    pub fn title(&mut self) -> Option<&str> {
        if self.title.is_none() {
            self.title = read_first_line(&self.transcript).and_then(|l| parse_title_from_first_line(&l));
        }
        self.title.as_deref()
    }

    pub fn poll(&mut self) {
        self.poll_transcript();
        // After the transcript, so a new prompt is seen before its old checklist is trusted.
        self.steps = if task_is_current(modified_ms(&self.task_md), self.turn_start_ms) {
            fs::read_to_string(&self.task_md).map(|md| parse_task_markdown(&md)).unwrap_or_default()
        } else {
            Vec::new()
        };
    }

    fn poll_transcript(&mut self) {
        let Ok(meta) = fs::metadata(&self.transcript) else { return };
        self.last_activity_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64);
        let size = meta.len();
        if size < self.offset {
            self.offset = 0;
        }
        if size - self.offset > 4 * INITIAL_TAIL {
            self.offset = size - INITIAL_TAIL;
        }
        if size == self.offset {
            return;
        }
        let mut buf = Vec::with_capacity((size - self.offset) as usize);
        let Ok(mut f) = File::open(&self.transcript) else { return };
        if f.seek(SeekFrom::Start(self.offset)).is_err() || f.read_to_end(&mut buf).is_err() {
            return;
        }
        let Some(end) = buf.iter().rposition(|&b| b == b'\n') else { return };
        for line in buf[..end].split(|&b| b == b'\n') {
            self.feed(line);
        }
        self.offset += end as u64 + 1;
    }

    fn feed(&mut self, line: &[u8]) {
        if line.is_empty() || line.len() > MAX_LINE {
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else { return };
        match v["type"].as_str() {
            Some("USER_INPUT") => {
                self.latest = None;
                self.tool_step = None;
                self.turn_start_ms = v["created_at"].as_str().and_then(parse_timestamp_ms);
            }
            Some("PLANNER_RESPONSE") => {
                if let Some(c) = v["content"].as_str().and_then(|s| clean_text(s, MAX_MESSAGE_CHARS)) {
                    self.latest = Some(c);
                } else if let Some(t) = v["thinking"].as_str().and_then(|s| clean_text(s, MAX_MESSAGE_CHARS)) {
                    self.latest = Some(t);
                }
                if let Some(calls) = v["tool_calls"].as_array() {
                    for call in calls {
                        let name = call["name"].as_str().unwrap_or("");
                        if let Some(summary) = unquote(&call["args"]["toolSummary"]) {
                            self.tool_step = Some(summary.to_string());
                        } else if name == "invoke_subagent" {
                            if let Some(role) = unquote(&call["args"]["Role"]) {
                                self.tool_step = Some(format!("Subagent: {role}"));
                            }
                        } else if name == "ask_question" {
                            self.tool_step = Some("Waiting for your answer".into());
                        }
                    }
                }
            }
            _ => {}
        }
    }

    pub fn detail(&self) -> Detail {
        let count = |w: StepState| self.steps.iter().filter(|s| s.1 == w).count();
        let current = self
            .steps
            .iter()
            .find(|s| s.1 == StepState::Active)
            .or_else(|| self.steps.iter().find(|s| s.1 == StepState::Pending))
            .map(|s| s.0.clone())
            .or_else(|| self.tool_step.clone());
        Detail {
            steps_done: count(StepState::Done),
            steps_total: self.steps.len(),
            step: current,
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

/// Enriches Antigravity entries with titles, `task.md` checklists, and live transcript details.
#[derive(Default)]
pub struct AgInsights {
    followers: HashMap<String, AgFollower>,
}

impl AgInsights {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enrich(&mut self, entries: &mut [Entry], brain_dir: &Path) {
        let live: HashSet<String> = entries
            .iter()
            .filter(|e| e.source == SOURCE)
            .filter_map(|e| e.session_id.clone())
            .collect();
        self.followers.retain(|id, _| live.contains(id));

        for e in entries.iter_mut().filter(|e| e.source == SOURCE) {
            let Some(id) = e.session_id.clone() else { continue };
            if !e.activity.is_active() && e.activity != Activity::Idle {
                continue;
            }
            if !self.followers.contains_key(&id) {
                let dir = brain_dir.join(&id);
                if !dir.is_dir() {
                    continue;
                }
                self.followers.insert(id.clone(), AgFollower::open(dir));
            }
            let Some(f) = self.followers.get_mut(&id) else { continue };
            if let Some(title) = f.title() {
                e.name = title.to_string();
            }
            if e.activity.is_active() {
                f.poll();
                e.detail = f.detail();
                e.progress = f.percent();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_main_and_subagent_titles() {
        let main_line = br#"{"step_index":0,"type":"USER_INPUT","content":"<USER_REQUEST>\nIs my capy-buddy-ai working with you too?\n</USER_REQUEST>"}"#;
        assert_eq!(
            parse_title_from_first_line(main_line).as_deref(),
            Some("AGY: Is my capy-buddy-ai working with you too...")
        );
        let sub_line = br#"{"step_index":0,"type":"USER_INPUT","content":"Check all unit tests in buddy-core"}"#;
        assert_eq!(
            parse_title_from_first_line(sub_line).as_deref(),
            Some("AGY Subagent: Check all unit tests in buddy-core")
        );
    }

    #[test]
    fn parses_task_markdown_checklists_and_rough_percent() {
        let md = "\
# Plan
- [x] First step
- [/] Second step
- [ ] Third step
- [ ] Fourth step
";
        let steps = parse_task_markdown(md);
        assert_eq!(steps.len(), 4);
        assert_eq!(steps[0], ("First step".into(), StepState::Done));
        assert_eq!(steps[1], ("Second step".into(), StepState::Active));
        let done = steps.iter().filter(|s| s.1 == StepState::Done).count();
        let active = steps.iter().filter(|s| s.1 == StepState::Active).count();
        assert_eq!(rough_percent(done, active, steps.len()), Some(40));
    }

    #[test]
    fn infers_working_waiting_and_idle_from_transcript_lines() {
        let user = br#"{"type":"USER_INPUT","status":"DONE"}"#;
        assert_eq!(infer_line(user), Some((Activity::Working, false)));

        let tool = br#"{"type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[{"name":"run_command","args":{"CommandLine":"cargo test"}}]}"#;
        assert_eq!(infer_line(tool), Some((Activity::Working, true)));

        let ask = br#"{"type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[{"name":"ask_question","args":{}}]}"#;
        assert_eq!(infer_line(ask), Some((Activity::NeedsYou, true)));

        let done = br#"{"type":"PLANNER_RESPONSE","status":"DONE","content":"All finished."}"#;
        assert_eq!(infer_line(done), Some((Activity::Idle, false)));
    }

    #[test]
    fn a_running_unsandboxed_command_is_not_mistaken_for_needing_you() {
        let bypass = br#"{"type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[{"name":"run_command","args":{"BypassSandbox":"\"true\""}}]}"#;
        assert_eq!(infer_line(bypass), Some((Activity::Working, true)));
    }

    #[test]
    fn a_system_message_means_the_model_is_resuming() {
        let tail = b"{\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\"}\n{\"type\":\"SYSTEM_MESSAGE\",\"status\":\"DONE\"}";
        assert_eq!(tail_state(tail), Some((Activity::Working, false)));
    }

    #[test]
    fn a_background_job_keeps_a_finished_response_from_reading_as_idle() {
        let started = "{\"type\":\"GENERIC\",\"status\":\"RUNNING\"}\n{\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\"}";
        assert_eq!(tail_state(started.as_bytes()), Some((Activity::Background, true)));

        let ended = format!("{started}\n{{\"type\":\"SYSTEM_MESSAGE\",\"status\":\"DONE\"}}\n{{\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\"}}");
        assert_eq!(tail_state(ended.as_bytes()), Some((Activity::Idle, false)));
    }

    #[test]
    fn silence_means_stale_only_after_the_limit_for_that_state() {
        let min = 60_000;
        let now = 1_000 * min;
        // No tool out: a turn that went quiet was probably cancelled.
        assert_eq!(expire(Activity::Working, now - 14 * min, false, now), Activity::Working);
        assert_eq!(expire(Activity::Working, now - 16 * min, false, now), Activity::Idle);
        // A long job or an unanswered question is quiet by nature.
        assert_eq!(expire(Activity::Working, now - 60 * min, true, now), Activity::Working);
        assert_eq!(expire(Activity::NeedsYou, now - 60 * min, false, now), Activity::NeedsYou);
        assert_eq!(expire(Activity::Background, now - 60 * min, false, now), Activity::Background);
        assert_eq!(expire(Activity::Working, now - 121 * min, true, now), Activity::Idle);
        assert_eq!(expire(Activity::Background, now - 121 * min, false, now), Activity::Idle);
        // Only active states go stale.
        assert_eq!(expire(Activity::Failed, 0, false, now), Activity::Failed);
    }

    #[test]
    fn an_old_checklist_is_ignored_in_a_new_turn() {
        assert!(!task_is_current(Some(1_000), Some(2_000)));
        assert!(task_is_current(Some(2_000), Some(2_000)));
        assert!(task_is_current(Some(1_000), None));
        assert!(!task_is_current(None, Some(2_000)));
    }

    fn fake_brain(label: &str, id: &str, line: &str) -> PathBuf {
        let brain = std::env::temp_dir().join(format!("buddy-agy-{label}-{}", std::process::id()));
        let logs = brain.join(id).join(".system_generated").join("logs");
        fs::create_dir_all(&logs).unwrap();
        fs::write(logs.join("transcript.jsonl"), format!("{line}\n")).unwrap();
        brain
    }

    #[test]
    fn session_details_off_means_the_transcript_is_not_parsed() {
        let id = "efa70ec6-4e91";
        let line = r#"{"type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[{"name":"ask_question"}]}"#;
        let brain = fake_brain("details", id, line);
        let no_hooks = brain.join("no-hooks");
        let now = crate::now_ms();
        // Only reading the line can reveal the question.
        assert_eq!(read(&no_hooks, &brain, now, true)[0].activity, Activity::NeedsYou);
        assert_eq!(read(&no_hooks, &brain, now, false)[0].activity, Activity::Working);
        let _ = fs::remove_dir_all(&brain);
    }

    #[test]
    fn a_stale_hook_does_not_keep_a_session_busy() {
        let id = "efa70ec6-4e92";
        let brain = fake_brain("stale", id, r#"{"type":"GENERIC","status":"DONE"}"#);
        let hooks = brain.join("hooks");
        let later = crate::now_ms() + 16 * 60 * 1000;
        write_hook(&hooks, id, "busy", later - 1).unwrap();
        assert_eq!(read(&hooks, &brain, later, true)[0].activity, Activity::Working);
        assert_eq!(read(&hooks, &brain, later + 16 * 60 * 1000, true)[0].activity, Activity::Idle);
        let _ = fs::remove_dir_all(&brain);
    }

    #[test]
    fn hook_stdin_writes_status_and_returns_contract_json() {
        let dir = std::env::temp_dir().join(format!("buddy-agy-hook-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let out = handle_hook_stdin(
            &dir,
            "Stop",
            r#"{"conversationId":"efa70ec6-4e91","terminationReason":"NO_TOOL_CALL","fullyIdle":false}"#,
            5_000,
        );
        assert_eq!(out, "{}");
        let entries = read(&dir, Path::new("/nonexistent"), 6_000, true);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].activity, Activity::Background);
        let _ = fs::remove_dir_all(&dir);
    }
}
