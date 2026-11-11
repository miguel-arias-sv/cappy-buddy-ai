use super::ProcessProbe;
use std::collections::HashMap;
use std::mem::{size_of, zeroed};
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};

const STILL_ACTIVE: u32 = 259;
/// Two seconds, in the 100 ns units of a FILETIME.
const START_TOLERANCE: u64 = 20_000_000;
const SHELLS: [&str; 5] = ["bash.exe", "sh.exe", "zsh.exe", "powershell.exe", "pwsh.exe"];

/// Takes one process snapshot when built, so a single scan stays cheap however many sessions exist.
pub struct NativeProbe {
    children: HashMap<u32, Vec<(u32, String)>>,
}

impl NativeProbe {
    pub fn new() -> Self {
        NativeProbe { children: process_tree() }
    }

    /// True when a process with this executable name, such as `buddy-widget.exe`, is running.
    pub fn running(&self, exe: &str) -> bool {
        let exe = exe.to_lowercase();
        self.children.values().flatten().any(|(_, name)| *name == exe)
    }
}

impl Default for NativeProbe {
    fn default() -> Self {
        Self::new()
    }
}

fn process_tree() -> HashMap<u32, Vec<(u32, String)>> {
    let mut tree: HashMap<u32, Vec<(u32, String)>> = HashMap::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return tree;
        }
        let mut e: PROCESSENTRY32W = zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e);
        while ok != 0 {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase();
            tree.entry(e.th32ParentProcessID).or_default().push((e.th32ProcessID, name));
            ok = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    tree
}

fn process_info(pid: u32) -> Option<(bool, Option<u64>)> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut code = 0u32;
        let got_code = GetExitCodeProcess(h, &mut code);
        let (mut created, mut b, mut c, mut d): (FILETIME, FILETIME, FILETIME, FILETIME) =
            (zeroed(), zeroed(), zeroed(), zeroed());
        let got_times = GetProcessTimes(h, &mut created, &mut b, &mut c, &mut d);
        CloseHandle(h);
        let start = (got_times != 0)
            .then(|| ((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64);
        Some((got_code != 0 && code == STILL_ACTIVE, start))
    }
}

impl ProcessProbe for NativeProbe {
    fn alive(&self, pid: u32, start: Option<u64>) -> bool {
        match process_info(pid) {
            Some((true, have)) => match (start, have) {
                (Some(want), Some(have)) => want.abs_diff(have) <= START_TOLERANCE,
                _ => true,
            },
            _ => false,
        }
    }

    fn start_time(&self, pid: u32) -> Option<u64> {
        process_info(pid).and_then(|(_, start)| start)
    }

    fn has_shell_descendant(&self, pid: u32) -> bool {
        let mut stack = vec![pid];
        let mut steps = 0;
        while let Some(p) = stack.pop() {
            steps += 1;
            if steps > 512 {
                return false; // A parent-id cycle from a recycled id.
            }
            for (child, name) in self.children.get(&p).into_iter().flatten() {
                if SHELLS.contains(&name.as_str()) {
                    return true;
                }
                stack.push(*child);
            }
        }
        false
    }
}
