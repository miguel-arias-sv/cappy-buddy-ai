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

/// This app's own data folder.
pub fn data_dir() -> PathBuf {
    home().join(".cappy-buddy-ai")
}

/// Where `buddy report` and `buddy run` leave their task files.
pub fn reports_dir() -> PathBuf {
    data_dir().join("reports")
}
