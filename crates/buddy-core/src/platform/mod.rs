//! Questions about running processes, answered per operating system.

/// `start` is the process creation time, in the operating system's own units, used to spot a
/// recycled process id.
pub trait ProcessProbe {
    fn alive(&self, pid: u32, start: Option<u64>) -> bool;
    /// Creation time of a process, for storing alongside its id.
    fn start_time(&self, pid: u32) -> Option<u64>;
    /// True when a shell runs anywhere under `pid`. Agents run commands in shells, while their
    /// permanent helpers do not use these shells, so this reveals work left running.
    fn has_shell_descendant(&self, pid: u32) -> bool;
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::NativeProbe;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::NativeProbe;

#[cfg(not(any(windows, target_os = "macos")))]
mod other;
#[cfg(not(any(windows, target_os = "macos")))]
pub use other::NativeProbe;
