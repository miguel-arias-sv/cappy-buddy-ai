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

/// Claude Code's own settings and cached figures.
pub fn claude_config_file() -> PathBuf {
    home().join(".claude.json")
}

/// The Claude desktop app's own usage history, wherever this install keeps it.
pub fn claude_usage_history_files() -> Vec<PathBuf> {
    const NAME: &str = "plan-usage-history.json";
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let children = |dir: PathBuf| std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    let mut found = Vec::new();
    if let Some(local) = env("LOCALAPPDATA") {
        found.extend(children(local.join("Claude-Data")).map(|d| d.join(NAME)));
        let store = children(local.join("Packages"))
            .filter(|d| d.file_name().is_some_and(|n| n.to_string_lossy().starts_with("Claude_")));
        found.extend(store.map(|d| d.join("LocalCache").join("Roaming").join("Claude").join(NAME)));
    }
    if let Some(roaming) = env("APPDATA") {
        found.push(roaming.join("Claude").join(NAME));
    }
    found.push(home().join("Library").join("Application Support").join("Claude").join(NAME));
    found.retain(|f| f.is_file());
    found
}

/// Where Antigravity hooks write live session status records.
pub fn antigravity_sessions_dir() -> PathBuf {
    data_dir().join("antigravity")
}

/// Where `buddy report` and `buddy run` leave their task files.
pub fn reports_dir() -> PathBuf {
    data_dir().join("reports")
}
