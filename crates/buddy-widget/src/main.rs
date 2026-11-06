//! The floating capybara. Each operating system gets a thin shell around `buddy-core`.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod windows_shell;

#[cfg(windows)]
fn main() {
    windows_shell::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The widget runs on Windows for now. The macOS shell is on the roadmap.");
}
