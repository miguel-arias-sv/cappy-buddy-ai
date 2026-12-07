//! `buddy`: lets any script, agent or long job talk to the capybara.

use buddy_core::model::eta_text;
use buddy_core::settings::Settings;
use buddy_core::sources::claude_transcript::Insights;
use buddy_core::sources::reports::{self, Report, DEFAULT_TTL_SECS, FINISHED_TTL_SECS};
use buddy_core::{collect, now_ms, paths, NativeProbe, ProcessProbe};
use std::process::{exit, Command, ExitCode};

const HELP: &str = "\
buddy: tell the capybara what is going on

  buddy run [--name NAME] [--eta 25m] [--progress 40] -- COMMAND [ARGS...]
      Run a command and track it until it exits. Keeps its output and exit code.

  buddy report NAME [--status STATUS] [--eta 25m] [--progress 40] [--id ID] [--ttl 6h]
      Report a task by hand or from a hook.
      STATUS: working (default), background, waiting, done, error

  buddy clear ID
      Remove a reported task.

  buddy status
      List everything being tracked, and say so if the widget isn't running.

  buddy start
      Start the widget if it isn't already running. Safe to call any number of times.

  buddy agy-hook EVENT
      Handle an Antigravity lifecycle hook payload from stdin.

  buddy claude-statusline
      Save Claude's plan limits from a Claude Code status line payload on stdin.
";

fn fail(msg: &str) -> ! {
    eprintln!("buddy: {msg}");
    exit(2)
}

/// Accepts 90s, 25m or 2h.
fn parse_duration(s: &str) -> Option<u64> {
    let (n, unit) = s.split_at(s.len().checked_sub(1)?);
    let n: u64 = n.parse().ok()?;
    match unit {
        "s" => Some(n),
        "m" => Some(n * 60),
        "h" => Some(n * 3600),
        _ => None,
    }
}

fn duration_arg(s: &str) -> u64 {
    parse_duration(s).unwrap_or_else(|| fail(&format!("can't read duration '{s}', use 90s, 25m or 2h")))
}

struct Flags {
    positional: Vec<String>,
    status: String,
    eta: Option<u64>,
    progress: Option<u8>,
    id: Option<String>,
    ttl: u64,
    name: Option<String>,
}

fn parse_flags(args: &[String]) -> Flags {
    let mut f = Flags {
        positional: Vec::new(),
        status: "working".into(),
        eta: None,
        progress: None,
        id: None,
        ttl: DEFAULT_TTL_SECS,
        name: None,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().unwrap_or_else(|| fail(&format!("{a} needs a value")));
        match a.as_str() {
            "--status" => f.status = value(),
            "--eta" => f.eta = Some(duration_arg(&value())),
            "--progress" => {
                let v = value();
                let p = v.parse::<u8>().ok().filter(|p| *p <= 100);
                f.progress = Some(p.unwrap_or_else(|| fail(&format!("progress must be 0 to 100, not '{v}'"))));
            }
            "--id" => f.id = Some(value()),
            "--ttl" => f.ttl = duration_arg(&value()),
            "--name" => f.name = Some(value()),
            s if s.starts_with("--") => fail(&format!("unknown option {s}")),
            _ => f.positional.push(a.clone()),
        }
    }
    f
}

fn report(args: &[String]) -> ExitCode {
    let f = parse_flags(args);
    let Some(name) = f.positional.first() else { fail("report needs a name") };
    if !reports::valid_status(&f.status) {
        fail(&format!("unknown status '{}'", f.status));
    }
    let now = now_ms();
    let r = Report {
        id: f.id.unwrap_or_else(|| name.clone()),
        name: name.clone(),
        status: f.status,
        pid: None,
        proc_start: None,
        eta_ms: f.eta.map(|s| now + s * 1000),
        progress: f.progress,
        updated_ms: now,
        ttl_secs: f.ttl,
    };
    if let Err(e) = reports::write(&paths::reports_dir(), &r) {
        fail(&format!("couldn't save the report: {e}"));
    }
    ExitCode::SUCCESS
}

fn run(args: &[String]) -> ExitCode {
    let split = args.iter().position(|a| a == "--").unwrap_or_else(|| fail("run needs -- before the command"));
    let f = parse_flags(&args[..split]);
    let cmd = &args[split + 1..];
    let Some(program) = cmd.first() else { fail("run needs a command after --") };
    let name = f.name.unwrap_or_else(|| cmd.join(" ").chars().take(40).collect());

    let mut child = Command::new(program)
        .args(&cmd[1..])
        .spawn()
        .unwrap_or_else(|e| fail(&format!("couldn't start {program}: {e}")));
    let pid = child.id();
    let dir = paths::reports_dir();
    let now = now_ms();
    let mut r = Report {
        id: format!("run-{pid}"),
        name,
        status: "working".into(),
        pid: Some(pid),
        proc_start: NativeProbe::new().start_time(pid),
        eta_ms: f.eta.map(|s| now + s * 1000),
        progress: f.progress,
        updated_ms: now,
        ttl_secs: 7 * 24 * 3600, // Ends with the process, not with a timer.
    };
    let _ = reports::write(&dir, &r);

    let code = match child.wait() {
        Ok(status) => status.code().unwrap_or(1),
        Err(e) => fail(&format!("lost the command: {e}")),
    };
    r.status = if code == 0 { "done".into() } else { "error".into() };
    r.pid = None;
    r.proc_start = None;
    r.eta_ms = None;
    r.progress = None;
    r.updated_ms = now_ms();
    r.ttl_secs = FINISHED_TTL_SECS;
    let _ = reports::write(&dir, &r);
    ExitCode::from(code.clamp(0, 255) as u8)
}

#[cfg(windows)]
const WIDGET: &str = "buddy-widget.exe";
#[cfg(not(windows))]
const WIDGET: &str = "buddy-widget";

/// Start the widget that sits next to this program, detached so it outlives the caller.
#[cfg(windows)]
fn start() -> ExitCode {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const DETACHED_PROCESS: u32 = 0x8;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

    if NativeProbe::new().running(WIDGET) {
        println!("The widget is already running.");
        return ExitCode::SUCCESS;
    }
    let exe = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join(WIDGET)));
    let Some(exe) = exe.filter(|p| p.exists()) else {
        fail(&format!("can't find {WIDGET} next to buddy, build it with cargo build --release"))
    };
    let spawn = |flags: u32| {
        Command::new(&exe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(flags)
            .spawn()
    };
    // Agents often run commands inside a job that is killed with them. Leave it when allowed.
    let base = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    match spawn(base | CREATE_BREAKAWAY_FROM_JOB).or_else(|_| spawn(base)) {
        Ok(_) => {
            println!("Started the widget.");
            ExitCode::SUCCESS
        }
        Err(e) => fail(&format!("couldn't start the widget: {e}")),
    }
}

/// Start the widget in its own process group, so it outlives the terminal or agent that ran this.
#[cfg(target_os = "macos")]
fn start() -> ExitCode {
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;

    if NativeProbe::new().running(WIDGET) {
        println!("The widget is already running.");
        return ExitCode::SUCCESS;
    }
    let exe = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join(WIDGET)));
    let Some(exe) = exe.filter(|p| p.exists()) else {
        fail(&format!("can't find {WIDGET} next to buddy, build it with cargo build --release"))
    };
    let spawned = Command::new(&exe)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
    match spawned {
        Ok(_) => {
            println!("Started the widget.");
            ExitCode::SUCCESS
        }
        Err(e) => fail(&format!("couldn't start the widget: {e}")),
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn start() -> ExitCode {
    fail("the widget runs on Windows and macOS for now")
}

fn status() -> ExitCode {
    if cfg!(any(windows, target_os = "macos")) && !NativeProbe::new().running(WIDGET) {
        eprintln!("buddy: the widget isn't running, so none of this is on screen. Start it with: buddy start");
    }
    let now = now_ms();
    let details = Settings::load().session_details;
    let mut entries = collect(&NativeProbe::new(), &[], now, details);
    if details {
        Insights::new().enrich(&mut entries, &paths::claude_projects_dir());
    }
    if entries.is_empty() {
        println!("Nothing is being tracked.");
    }
    for e in &entries {
        let eta = e.eta_ms.map(|t| format!(", {}", eta_text(t, now))).unwrap_or_default();
        let pct = e.progress.map(|p| format!(", about {p}%")).unwrap_or_default();
        println!("{:<14} {:<14} {}{}{}", e.activity.label(), e.source, e.name, pct, eta);
    }
    if Settings::load().plan_limits {
        use buddy_core::sources::claude_limits;
        let history = paths::claude_usage_history_files();
        let projects = paths::claude_projects_dir();
        let mut limits = claude_limits::latest(&paths::claude_limits_file(), &history, now);
        if details {
            let model =
                claude_limits::learn_weekly(&paths::claude_limits_file(), &paths::claude_config_file(), &history, &projects);
            if let Some(model) = model {
                limits = limits.map(|l| l.with_estimate(&model, &history, &projects, now));
            }
        }
        for line in limits.iter().flat_map(|l| l.lines(now)) {
            println!("{line}");
        }
    }
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args.get(1..).unwrap_or(&[]);
    match args.first().map(String::as_str) {
        Some("run") => run(rest),
        Some("report") => report(rest),
        Some("status") => status(),
        Some("start") => start(),
        Some("clear") => {
            let Some(id) = rest.first() else { fail("clear needs an id") };
            match reports::remove(&paths::reports_dir(), id) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => fail(&format!("couldn't clear {id}: {e}")),
            }
        }
        Some("agy-hook") => {
            let event = rest.first().map(String::as_str).unwrap_or("");
            let mut input = String::new();
            let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut input);
            let out = buddy_core::sources::antigravity::handle_hook_stdin(
                &paths::antigravity_sessions_dir(),
                event,
                &input,
                now_ms(),
            );
            println!("{out}");
            ExitCode::SUCCESS
        }
        Some("claude-statusline") => {
            let mut input = String::new();
            let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut input);
            let _ = buddy_core::sources::claude_limits::save(&paths::claude_limits_file(), &input, now_ms());
            ExitCode::SUCCESS // Prints nothing, so Claude Code's own status line stays empty.
        }
        Some("help" | "--help" | "-h") | None => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        Some(other) => fail(&format!("unknown command {other}, try buddy help")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration("90s"), Some(90));
        assert_eq!(parse_duration("25m"), Some(1500));
        assert_eq!(parse_duration("2h"), Some(7200));
        assert_eq!(parse_duration("soon"), None);
        assert_eq!(parse_duration(""), None);
    }
}
