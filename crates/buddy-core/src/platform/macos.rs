use super::ProcessProbe;
use std::collections::HashMap;
use std::mem::{size_of, zeroed};

const SHELLS: [&str; 6] = ["bash", "sh", "zsh", "dash", "fish", "pwsh"];
/// Two seconds, in the microseconds that `start_time` uses here.
const START_TOLERANCE: u64 = 2_000_000;
const SZOMB: u32 = 5;

struct Info {
    parent: u32,
    name: String,
    /// Microseconds since the Unix epoch.
    start: u64,
    zombie: bool,
}

fn info(pid: u32) -> Option<Info> {
    unsafe {
        let mut b: libc::proc_bsdinfo = zeroed();
        let size = size_of::<libc::proc_bsdinfo>() as i32;
        let got = libc::proc_pidinfo(pid as i32, libc::PROC_PIDTBSDINFO, 0, &mut b as *mut _ as *mut _, size);
        if got != size {
            return None;
        }
        let comm: Vec<u8> = b.pbi_comm.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
        Some(Info {
            parent: b.pbi_ppid,
            name: String::from_utf8_lossy(&comm).to_lowercase(),
            start: b.pbi_start_tvsec * 1_000_000 + b.pbi_start_tvusec,
            zombie: b.pbi_status == SZOMB,
        })
    }
}

fn all_pids() -> Vec<u32> {
    unsafe {
        let n = libc::proc_listallpids(std::ptr::null_mut(), 0);
        if n <= 0 {
            return Vec::new();
        }
        let mut pids = vec![0i32; n as usize + 64];
        let bytes = (pids.len() * size_of::<i32>()) as i32;
        let n = libc::proc_listallpids(pids.as_mut_ptr() as *mut _, bytes);
        pids.truncate(n.max(0) as usize);
        pids.into_iter().filter(|&p| p > 0).map(|p| p as u32).collect()
    }
}

/// Takes one process snapshot when built, so a single scan stays cheap however many sessions exist.
pub struct NativeProbe {
    children: HashMap<u32, Vec<(u32, String)>>,
}

impl NativeProbe {
    pub fn new() -> Self {
        let mut children: HashMap<u32, Vec<(u32, String)>> = HashMap::new();
        for pid in all_pids() {
            if let Some(i) = info(pid) {
                children.entry(i.parent).or_default().push((pid, i.name));
            }
        }
        NativeProbe { children }
    }

    /// True when a process with this name, such as `buddy-widget`, is running.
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

impl ProcessProbe for NativeProbe {
    fn alive(&self, pid: u32, start: Option<u64>) -> bool {
        match info(pid) {
            Some(i) if !i.zombie => start.is_none_or(|want| want.abs_diff(i.start) <= START_TOLERANCE),
            _ => false,
        }
    }

    fn start_time(&self, pid: u32) -> Option<u64> {
        info(pid).map(|i| i.start)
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
                if SHELLS.contains(&name.trim_start_matches('-')) {
                    return true;
                }
                stack.push(*child);
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sees_this_process_and_its_start() {
        let me = std::process::id();
        let probe = NativeProbe::new();
        let start = probe.start_time(me);
        assert!(start.is_some());
        assert!(probe.alive(me, start));
        assert!(!probe.alive(me, start.map(|s| s + 60_000_000)));
    }
}
