use crate::types::{ProcId, ProcessInfo, ProcessRule};
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

/// Reads field 22 (`starttime` in clock ticks) of `/proc/<pid>/stat` to verify process identity.
pub fn read_proc_start_ticks(pid: i32) -> Option<u64> {
    if pid <= 0 {
        return None;
    }
    let text = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let close = text.rfind(')')?;
    let rest: Vec<&str> = text[close + 2..].split_whitespace().collect();
    rest.get(19)?.parse::<u64>().ok()
}

/// Validates target PID is > 1, not Argus itself, and ALWAYS has a verified non-zero `start_ticks`
/// matching `/proc/<pid>/stat` (never accepts unverified bare PIDs).
pub fn validate_target(target: ProcId) -> Result<(), String> {
    if target.pid <= 1 {
        return Err("Refused: cannot target PID 1 or non-positive process group IDs.".to_string());
    }
    if target.pid == std::process::id() as i32 {
        return Err("Refused: Argus Linux will not terminate or suspend itself.".to_string());
    }
    if target.start_ticks == 0 {
        return Err(format!(
            "Refused: missing verified start time for PID {} (cannot guarantee identity).",
            target.pid
        ));
    }
    match read_proc_start_ticks(target.pid) {
        Some(actual) if actual == target.start_ticks => Ok(()),
        Some(_) => Err(format!(
            "Aborted: PID {} was reused by a different process.",
            target.pid
        )),
        None => Err(format!("Process PID {} has already exited.", target.pid)),
    }
}

/// Uses Linux `pidfd_open` + verified `start_ticks` + `pidfd_send_signal` to eliminate PID-reuse races.
/// NEVER falls back to bare `kill()` on `ESRCH`/`EPERM`/`EINVAL` — only if the kernel returns `ENOSYS`.
pub fn send_signal_safe(target: ProcId, sig: i32) -> Result<(), std::io::Error> {
    if target.pid <= 1 || target.start_ticks == 0 || target.pid == std::process::id() as i32 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Invalid or unverified process target",
        ));
    }
    let pidfd = unsafe { libc::syscall(libc::SYS_pidfd_open, target.pid as libc::pid_t, 0u32) };
    if pidfd >= 0 {
        let fd = pidfd as i32;
        // Re-verify start ticks while holding the pidfd open (locks process identity in kernel!)
        let still_same = read_proc_start_ticks(target.pid) == Some(target.start_ticks);
        if !still_same {
            unsafe { libc::close(fd) };
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "PID was reused before signal delivery",
            ));
        }
        let rc = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                fd,
                sig,
                std::ptr::null::<libc::siginfo_t>(),
                0u32,
            )
        };
        let err = std::io::Error::last_os_error();
        unsafe { libc::close(fd) };
        if rc == 0 {
            return Ok(());
        }
        return Err(err);
    }

    let open_err = std::io::Error::last_os_error();
    if open_err.raw_os_error() == Some(libc::ENOSYS) {
        // Legacy pre-5.3 kernel without pidfd_open: re-verify immediately before kill()
        if read_proc_start_ticks(target.pid) != Some(target.start_ticks) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "PID was reused before signal delivery",
            ));
        }
        let rc = unsafe { libc::kill(target.pid, sig) };
        if rc == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    } else {
        Err(open_err)
    }
}

/// Runs verified elevated signaling through our own executable (`pkexec <self> --signal-verified ...`)
/// so start_ticks identity is STILL verified AFTER the user completes the polkit prompt!
fn run_elevated_verified_signal(targets: &[ProcId], sig: i32) -> Result<usize, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("Could not resolve Argus executable for elevated signal: {e}"))?;
    let mut cmd = Command::new("/usr/bin/pkexec");
    cmd.arg(&exe).arg("--signal-verified").arg(sig.to_string());
    let mut sent = 0usize;
    for t in targets {
        if validate_target(*t).is_ok() {
            cmd.arg(format!("{}:{}", t.pid, t.start_ticks));
            sent += 1;
        }
    }
    if sent == 0 {
        return Err("No valid targets remained before elevation.".to_string());
    }
    let out = cmd
        .output()
        .map_err(|e| format!("Failed to invoke pkexec: {e}"))?;
    if out.status.success() {
        let stdout = String::from_utf8_lossy(&out.stdout);
        let ok_n = stdout
            .trim()
            .strip_prefix("OK:")
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(sent);
        Ok(ok_n)
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            "Elevated signal canceled or failed".to_string()
        } else {
            stderr
        })
    }
}

/// Entry point invoked by `argus-linux --signal-verified <sig> <pid>:<start_ticks>...` under `pkexec`.
/// Re-verifies every `(pid, start_ticks)` via `pidfd_open` + `/proc/<pid>/stat` + `pidfd_send_signal`
/// AFTER polkit authorization completes!
pub fn execute_verified_signal_cli(args: &[String]) -> Result<usize, String> {
    if args.len() < 2 {
        return Err("Usage: --signal-verified <sig> <pid>:<start_ticks> [...]".to_string());
    }
    let sig: i32 = args[0]
        .parse()
        .map_err(|_| format!("Invalid signal '{}'", args[0]))?;
    if !matches!(sig, libc::SIGTERM | libc::SIGKILL | libc::SIGSTOP | libc::SIGCONT) {
        return Err(format!("Refused unsupported signal {sig}"));
    }
    let mut ok = 0usize;
    let mut last_err = None;
    for spec in &args[1..] {
        let Some((p_s, t_s)) = spec.split_once(':') else {
            last_err = Some(format!("Invalid target spec '{spec}'"));
            continue;
        };
        let (Ok(pid), Ok(start_ticks)) = (p_s.parse::<i32>(), t_s.parse::<u64>()) else {
            last_err = Some(format!("Invalid target numbers in '{spec}'"));
            continue;
        };
        let target = ProcId { pid, start_ticks };
        match validate_target(target).and_then(|_| {
            send_signal_safe(target, sig).map_err(|e| format!("PID {pid}: {e}"))
        }) {
            Ok(()) => ok += 1,
            Err(e) => last_err = Some(e),
        }
    }
    if ok > 0 {
        Ok(ok)
    } else {
        Err(last_err.unwrap_or_else(|| "No processes signaled".to_string()))
    }
}

pub fn terminate_process(target: ProcId, force: bool) -> Result<String, String> {
    validate_target(target)?;
    let sig = if force { libc::SIGKILL } else { libc::SIGTERM };
    match send_signal_safe(target, sig) {
        Ok(()) => Ok(format!(
            "Sent {} to PID {}",
            if force { "SIGKILL" } else { "SIGTERM" },
            target.pid
        )),
        Err(err) => {
            if err.raw_os_error() == Some(libc::EPERM) {
                validate_target(target)?;
                run_elevated_verified_signal(&[target], sig)?;
                return Ok(format!("Elevated kill succeeded for PID {}", target.pid));
            }
            Err(format!("Failed to signal PID {}: {err}", target.pid))
        }
    }
}

pub fn terminate_process_tree(
    root: ProcId,
    all: &[ProcessInfo],
    force: bool,
) -> Result<String, String> {
    validate_target(root)?;
    let self_pid = std::process::id() as i32;
    let mut to_kill: Vec<ProcId> = Vec::new();
    let mut visited = HashSet::new();
    let mut stack = vec![root];

    while let Some(cur) = stack.pop() {
        if cur.pid <= 1 || cur.pid == self_pid || !visited.insert(cur.pid) {
            continue;
        }
        to_kill.push(cur);
        for p in all {
            if p.ppid == cur.pid && p.pid > 1 && p.pid != self_pid {
                stack.push(p.proc_id());
            }
        }
    }

    // Kill children first, root last
    to_kill.reverse();
    let mut ok_count = 0usize;
    let mut perm_denied: Vec<ProcId> = Vec::new();
    let sig = if force { libc::SIGKILL } else { libc::SIGTERM };

    for target in &to_kill {
        if validate_target(*target).is_err() {
            continue;
        }
        match send_signal_safe(*target, sig) {
            Ok(()) => ok_count += 1,
            Err(e) if e.raw_os_error() == Some(libc::EPERM) => perm_denied.push(*target),
            Err(_) => {}
        }
    }

    // Single batched pkexec prompt with verified (pid, start_ticks) identity!
    if !perm_denied.is_empty() {
        if let Ok(n) = run_elevated_verified_signal(&perm_denied, sig) {
            ok_count += n;
        }
    }

    if ok_count > 0 {
        Ok(format!(
            "Ended {ok_count}/{} processes in tree",
            to_kill.len()
        ))
    } else {
        Err(format!("Could not end process tree for PID {}", root.pid))
    }
}

pub fn suspend_or_resume(target: ProcId, suspend: bool) -> Result<String, String> {
    validate_target(target)?;
    let sig = if suspend { libc::SIGSTOP } else { libc::SIGCONT };
    match send_signal_safe(target, sig) {
        Ok(()) => Ok(format!(
            "{} PID {}",
            if suspend { "Suspended" } else { "Resumed" },
            target.pid
        )),
        Err(e) => Err(format!(
            "Failed to {} PID {}: {e}",
            if suspend { "suspend" } else { "resume" },
            target.pid
        )),
    }
}

fn list_task_tids(pid: i32) -> Vec<i32> {
    let mut tids = Vec::new();
    if let Ok(entries) = fs::read_dir(format!("/proc/{pid}/task")) {
        for e in entries.flatten() {
            if let Some(tid) = e.file_name().to_str().and_then(|s| s.parse::<i32>().ok()) {
                if tid > 0 {
                    tids.push(tid);
                }
            }
        }
    }
    if tids.is_empty() && pid > 0 {
        tids.push(pid);
    }
    tids
}

/// Sets priority (`nice`) across ALL threads in the process and verifies actual readback.
pub fn set_nice(target: ProcId, nice: i32) -> Result<String, String> {
    validate_target(target)?;
    let clamped = nice.clamp(-20, 19);
    let tids = list_task_tids(target.pid);
    let mut ok = 0usize;
    let mut failed = 0usize;

    for tid in &tids {
        let rc = unsafe { libc::setpriority(libc::PRIO_PROCESS, *tid as libc::id_t, clamped) };
        if rc == 0 {
            ok += 1;
        } else {
            failed += 1;
        }
    }

    // Read back actual nice value on main thread
    let actual = get_nice(target.pid);
    if ok > 0 && failed == 0 {
        Ok(format!(
            "Set priority to nice {} across {} thread(s) for PID {}",
            actual.unwrap_or(clamped),
            ok,
            target.pid
        ))
    } else if ok > 0 {
        Err(format!(
            "Partial priority change for PID {} ({ok}/{} threads updated; raising priority requires root)",
            target.pid,
            tids.len()
        ))
    } else {
        Err(format!(
            "Could not set nice {clamped} for PID {} (raising priority above current nice requires root)",
            target.pid
        ))
    }
}

pub fn get_nice(pid: i32) -> Option<i32> {
    if pid <= 0 {
        return None;
    }
    let text = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let close = text.rfind(')')?;
    let rest: Vec<&str> = text[close + 2..].split_whitespace().collect();
    rest.get(16)?.parse::<i32>().ok()
}

/// Reads Linux I/O scheduling class (1=RT, 2=Best-Effort, 3=Idle) via `ioprio_get`.
pub fn get_io_class(pid: i32) -> Option<u8> {
    const IOPRIO_WHO_PROCESS: libc::c_int = 1;
    let rc = unsafe { libc::syscall(libc::SYS_ioprio_get, IOPRIO_WHO_PROCESS, pid) };
    if rc < 0 {
        None
    } else {
        Some(((rc as u32) >> 13) as u8)
    }
}

fn set_io_class_all_threads(pid: i32, class: u8, data: u8) -> (usize, usize) {
    const IOPRIO_WHO_PROCESS: libc::c_int = 1;
    let prio = (((class as u32) << 13) | (data as u32 & 0x1fff)) as libc::c_int;
    let mut ok = 0usize;
    let mut failed = 0usize;
    for tid in list_task_tids(pid) {
        let rc = unsafe { libc::syscall(libc::SYS_ioprio_set, IOPRIO_WHO_PROCESS, tid, prio) };
        if rc == 0 {
            ok += 1;
        } else {
            failed += 1;
        }
    }
    (ok, failed)
}

/// Efficiency Mode on Linux: nice +15 + Idle I/O scheduling class (`IOPRIO_CLASS_IDLE`) across all threads.
/// Verifies both CPU nice and actual kernel I/O class via readback — never claims success when denied!
pub fn set_efficiency_mode(target: ProcId, enabled: bool) -> Result<String, String> {
    validate_target(target)?;
    let desired_nice = if enabled { 15 } else { 0 };
    let desired_io_class: u8 = if enabled { 3 } else { 2 };
    let nice_res = set_nice(target, desired_nice);
    let (io_ok, io_fail) = if enabled {
        set_io_class_all_threads(target.pid, 3, 0) // Idle I/O
    } else {
        set_io_class_all_threads(target.pid, 2, 4) // Best-effort normal
    };
    let readback_io = get_io_class(target.pid);
    // Note: kernel returns class 0 (NONE, behaves as best-effort) or 2 (BE) when disabling Idle I/O
    let io_verified = if enabled {
        readback_io == Some(3)
    } else {
        matches!(readback_io, Some(0) | Some(2))
    };

    match (nice_res, io_ok > 0 && io_fail == 0 && io_verified) {
        (Ok(_), true) => Ok(format!(
            "{} Efficiency Mode (nice {} + {} I/O) for PID {}",
            if enabled { "Enabled" } else { "Disabled" },
            desired_nice,
            if enabled { "idle" } else { "normal" },
            target.pid
        )),
        (Ok(_), false) => Err(format!(
            "Changed CPU nice to {desired_nice} for PID {}, but I/O class update was denied or did not stick (kernel class {:?}, desired {desired_io_class})",
            target.pid, readback_io
        )),
        (Err(e), true) => Err(format!(
            "Updated I/O class for PID {}, but CPU priority failed: {e}",
            target.pid
        )),
        (Err(e), false) => Err(format!(
            "Efficiency Mode change failed for PID {}: {e}",
            target.pid
        )),
    }
}

pub fn get_cpu_affinity(pid: i32) -> Option<Vec<usize>> {
    if pid <= 0 {
        return None;
    }
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        let rc = libc::sched_getaffinity(pid, std::mem::size_of::<libc::cpu_set_t>(), &mut set);
        if rc != 0 {
            return None;
        }
        let mut cores = Vec::new();
        for c in 0..1024 {
            if libc::CPU_ISSET(c, &set) {
                cores.push(c);
            }
        }
        Some(cores)
    }
}

#[derive(Clone, Debug)]
pub struct AffinityOutcome {
    pub actual_cores: Vec<usize>,
    pub updated_threads: usize,
    pub total_threads: usize,
}

/// Sets CPU affinity across ALL threads in the process, verifies readback, and reports exact thread coverage.
pub fn set_cpu_affinity(target: ProcId, cores: &[usize]) -> Result<AffinityOutcome, String> {
    validate_target(target)?;
    if cores.is_empty() {
        return Err("Select at least one CPU core.".to_string());
    }
    let tids = list_task_tids(target.pid);
    let total_threads = tids.len().max(1);
    let mut set: libc::cpu_set_t = unsafe { std::mem::zeroed() };
    unsafe {
        libc::CPU_ZERO(&mut set);
        for &c in cores {
            if c < 1024 {
                libc::CPU_SET(c, &mut set);
            }
        }
    }

    let mut ok = 0usize;
    let mut last_err = None;
    for tid in &tids {
        let rc = unsafe {
            libc::sched_setaffinity(*tid, std::mem::size_of::<libc::cpu_set_t>(), &set)
        };
        if rc == 0 {
            ok += 1;
        } else {
            last_err = Some(std::io::Error::last_os_error());
        }
    }

    let actual_cores = get_cpu_affinity(target.pid).unwrap_or_default();
    if ok == 0 {
        let e = last_err
            .map(|x| x.to_string())
            .unwrap_or_else(|| "permission denied".to_string());
        return Err(format!("Failed to set CPU affinity for PID {}: {e}", target.pid));
    }
    Ok(AffinityOutcome {
        actual_cores,
        updated_threads: ok,
        total_threads,
    })
}

/// Splits a command string into executable + arguments without invoking a shell.
pub fn split_command_args(input: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                } else if ch == '\\' && q == '"' {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                } else {
                    cur.push(ch);
                }
            }
            None => match ch {
                '\'' | '"' => quote = Some(ch),
                '\\' => {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                }
                c if c.is_whitespace() => {
                    if !cur.is_empty() {
                        args.push(std::mem::take(&mut cur));
                    }
                }
                c => cur.push(c),
            },
        }
    }
    if quote.is_some() {
        return Err("Unclosed quote in command.".to_string());
    }
    if !cur.is_empty() {
        args.push(cur);
    }
    if args.is_empty() {
        return Err("Command is empty.".to_string());
    }
    Ok(args)
}

/// Launches a new task safely: parses executable + args directly by default (no shell injection),
/// with optional explicit shell mode, and reaps the child asynchronously so zero zombies remain.
pub fn run_new_task(command_line: &str, as_root: bool, use_shell: bool) -> Result<String, String> {
    let trimmed = command_line.trim();
    if trimmed.is_empty() {
        return Err("Command is empty.".to_string());
    }

    let mut cmd = if use_shell {
        if as_root {
            let mut c = Command::new("/usr/bin/pkexec");
            c.args(["/bin/sh", "-c", trimmed]);
            c
        } else {
            let mut c = Command::new("/bin/sh");
            c.args(["-c", trimmed]);
            c
        }
    } else {
        let parts = split_command_args(trimmed)?;
        let prog = &parts[0];
        let rest = &parts[1..];
        if as_root {
            let mut c = Command::new("/usr/bin/pkexec");
            c.arg(prog).args(rest);
            c
        } else {
            let mut c = Command::new(prog);
            c.args(rest);
            c
        }
    };

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to launch '{trimmed}': {e}"))?;
    let pid = child.id();
    // Reap asynchronously so launched apps never linger as zombies until Argus exits
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(format!("Launched PID {pid}: {trimmed}"))
}

pub fn rules_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home).join(".config/argus-linux/rules.json")
}

pub fn load_rules() -> Vec<ProcessRule> {
    let p = rules_path();
    fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_rules(rules: &[ProcessRule]) -> Result<(), String> {
    let p = rules_path();
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(rules).map_err(|e| e.to_string())?;
    let tmp = p.with_extension("json.tmp");
    fs::write(&tmp, json).map_err(|e| e.to_string())?;
    fs::rename(&tmp, &p).map_err(|e| e.to_string())
}

pub fn apply_rules(rules: &[ProcessRule], procs: &[ProcessInfo]) {
    let self_pid = std::process::id() as i32;
    for rule in rules.iter().filter(|r| r.enabled) {
        let needle = rule.match_name.to_lowercase();
        for p in procs {
            if p.pid <= 1 || p.pid == self_pid {
                continue;
            }
            if p.name.to_lowercase() == needle || p.display_name.to_lowercase() == needle {
                let target = p.proc_id();
                if rule.efficiency_mode && !p.is_efficiency {
                    let _ = set_efficiency_mode(target, true);
                } else if let Some(n) = rule.nice {
                    if p.nice != n {
                        let _ = set_nice(target, n);
                    }
                }
                if let Some(ref cores) = rule.cpu_affinity {
                    let _ = set_cpu_affinity(target, cores);
                }
            }
        }
    }
}
