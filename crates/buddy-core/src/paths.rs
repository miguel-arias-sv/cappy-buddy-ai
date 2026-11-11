use std::path::PathBuf;

pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// Claude Code's live session records.
pub fn claude_sessions_dir() -> PathBuf {
    home().join(".claude").join("sessions")
}

/// Claude Code's conversation transcripts, one folder per project.
pub fn claude_projects_dir() -> PathBuf {
    home().join(".claude").join("projects")
}

/// Antigravity's conversation folders, each holding a transcript and optional task list.
pub fn antigravity_brain_dir() -> PathBuf {
    home().join(".gemini").join("antigravity").join("brain")
}

/// This app's own data folder.
pub fn data_dir() -> PathBuf {
    home().join(".cappy-buddy-ai")
}

/// Claude's plan limits, saved by `buddy claude-statusline`.
pub fn claude_limits_file() -> PathBuf {
    data_dir().join("claude-limits.json")
}

/// Where Antigravity hooks write live session status records.
pub fn antigravity_sessions_dir() -> PathBuf {
    data_dir().join("antigravity")
}

/// Where `buddy report` and `buddy run` leave their task files.
pub fn reports_dir() -> PathBuf {
    data_dir().join("reports")
}
