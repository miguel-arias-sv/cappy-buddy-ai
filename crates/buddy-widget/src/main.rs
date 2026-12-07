//! The floating capybara. Each operating system gets a thin shell around `buddy-core`.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod windows_shell;

#[cfg(windows)]
fn main() {
    windows_shell::run();
}

#[cfg(target_os = "macos")]
mod macos_shell;

#[cfg(target_os = "macos")]
fn main() {
    macos_shell::run();
}

#[cfg(not(any(windows, target_os = "macos")))]
fn main() {
    eprintln!("The widget runs on Windows and macOS for now.");
}
