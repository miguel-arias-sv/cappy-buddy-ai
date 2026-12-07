//! Placeholder for systems without a shell yet, such as Linux.

use super::ProcessProbe;

#[derive(Default)]
pub struct NativeProbe;

impl NativeProbe {
    pub fn new() -> Self {
        NativeProbe
    }

    pub fn running(&self, _exe: &str) -> bool {
        false
    }
}

impl ProcessProbe for NativeProbe {
    fn alive(&self, _pid: u32, _start: Option<u64>) -> bool {
        true
    }
    fn start_time(&self, _pid: u32) -> Option<u64> {
        None
    }
    fn has_shell_descendant(&self, _pid: u32) -> bool {
        false
    }
}
