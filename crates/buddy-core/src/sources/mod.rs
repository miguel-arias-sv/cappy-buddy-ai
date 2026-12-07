//! Adapters. Each one translates a tool's own signals into [`crate::Entry`] values.

pub mod antigravity;
pub mod claude_code;
pub mod claude_limits;
pub mod claude_transcript;
pub mod claude_usage;
pub mod reports;
