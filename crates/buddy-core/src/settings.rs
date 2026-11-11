//! Small preferences, stored as JSON in the data folder.

use crate::paths;
use serde_json::{json, Value};
use std::fs;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Allow reading task lists and latest messages from transcripts.
    pub session_details: bool,
    /// Show Claude's plan limits in the hover panel.
    pub plan_limits: bool,
    /// How long the mouse must rest on the character before the panel appears.
    pub hover_ms: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { session_details: true, plan_limits: true, hover_ms: 3_000 }
    }
}

impl Settings {
    fn from_json(v: &Value) -> Self {
        let d = Settings::default();
        Settings {
            session_details: v["session_details"].as_bool().unwrap_or(d.session_details),
            plan_limits: v["plan_limits"].as_bool().unwrap_or(d.plan_limits),
            hover_ms: v["hover_ms"].as_u64().map_or(d.hover_ms, |m| m.clamp(100, 60_000) as u32),
        }
    }

    pub fn load() -> Self {
        fs::read_to_string(paths::data_dir().join("settings.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .map(|v| Settings::from_json(&v))
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let body = json!({
            "session_details": self.session_details,
            "plan_limits": self.plan_limits,
            "hover_ms": self.hover_ms,
        });
        let _ = fs::create_dir_all(paths::data_dir());
        let _ = fs::write(paths::data_dir().join("settings.json"), body.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_odd_values_fall_back_safely() {
        assert_eq!(Settings::from_json(&Value::Null), Settings::default());
        let s = Settings::from_json(&json!({ "hover_ms": 1, "session_details": false, "plan_limits": false }));
        assert_eq!((s.hover_ms, s.session_details, s.plan_limits), (100, false, false));
    }
}
