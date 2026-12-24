use crate::actions::get_io_class;
use crate::cpu::read_total_cpu_ticks_accurate;
use crate::leaks::LeakDetector;
use crate::types::{ProcId, ProcessCategory, ProcessDetailExtra, ProcessInfo};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::Instant;

#[derive(Clone, Copy, Default)]
struct PrevProc {
    cpu_ticks: u64,
    io_read: u64,
    io_write: u64,
}

#[derive(Clone, Debug)]
struct PrevDrmSample {
    at: Instant,
    /// `(pdev, client_id)` -> summed engine nanoseconds across gfx/compute/render/enc/dec/vcn/jpeg
    client_ns: HashMap<(String, String), u64>,
    last_gpu_pct: f64,
    last_vram_bytes: u64,
}

#[derive(Clone, Debug)]
struct DesktopAppMeta {
    display_name: String,
    icon_name: String,
}

/// Thread-safe username lookup using `libc::getpwuid_r` (safe under concurrent background + UI threads).
pub fn uid_to_username(uid: u32) -> String {
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    let mut buf = vec![0u8; 4096];
    let rc = unsafe {
        libc::getpwuid_r(
            uid,
            &mut pwd,
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            &mut result,
        )
    };
    if rc == 0 && !result.is_null() && !pwd.pw_name.is_null() {
        unsafe { std::ffi::CStr::from_ptr(pwd.pw_name) }
            .to_string_lossy()
            .into_owned()
    } else {
        uid.to_string()
    }
}

pub struct ProcessCollector {
    prev: HashMap<ProcId, PrevProc>,
    prev_total_cpu_ticks: u64,
    prev_instant: Instant,
    uid_cache: HashMap<u32, String>,
    desktop_apps: HashMap<String, DesktopAppMeta>,
    leaks: LeakDetector,
    clk_tck: u64,
    page_size: u64,
    tick_counter: u64,
    drm_cache: HashMap<ProcId, PrevDrmSample>,
}

impl ProcessCollector {
    pub fn new(_logical_cores: usize) -> Self {
        let clk_tck = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64;
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as u64;
        let desktop_apps = scan_desktop_entries();
        Self {
            prev: HashMap::new(),
            prev_total_cpu_ticks: read_total_cpu_ticks_accurate(),
            prev_instant: Instant::now(),
            uid_cache: HashMap::new(),
            desktop_apps,
            leaks: LeakDetector::new(),
            clk_tck,
            page_size,
            tick_counter: 0,
            drm_cache: HashMap::new(),
        }
    }

    pub fn sample(&mut self, current_uid: u32) -> (Vec<ProcessInfo>, u64, u64) {
        let now = Instant::now();
        let dt = now.duration_since(self.prev_instant).as_secs_f64().max(0.05);
        self.prev_instant = now;
        self.tick_counter += 1;

        let total_cpu_ticks = read_total_cpu_ticks_accurate();
        let d_total_ticks = total_cpu_ticks
            .saturating_sub(self.prev_total_cpu_ticks)
            .max(1);
        self.prev_total_cpu_ticks = total_cpu_ticks;

        // Refresh per-process DRM GPU/VRAM fdinfo every 2nd tick using ACTUAL elapsed timestamp per process
        let sample_drm = self.tick_counter % 2 == 1;

        let mut procs = Vec::with_capacity(320);
        let mut active_ids = HashSet::with_capacity(320);
        let mut total_threads = 0u64;
        let mut total_fds = 0u64;

        let Ok(entries) = fs::read_dir("/proc") else {
            return (procs, 0, 0);
        };

        for entry in entries.flatten() {
            let fname = entry.file_name();
            let Some(s) = fname.to_str() else { continue };
            let Ok(pid) = s.parse::<i32>() else { continue };

            let pdir = entry.path();
            let Some(parsed) = parse_proc_stat(&pdir) else {
                continue;
            };
            let proc_id = ProcId {
                pid,
                start_ticks: parsed.starttime,
            };
            active_ids.insert(proc_id);

            let status = parse_proc_status(&pdir);
            let uid = status.uid;
            let user = self.resolve_username(uid);
            let cmdline = read_cmdline(&pdir);
            let exe_path = fs::read_link(pdir.join("exe"))
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();

            let (io_read, io_write) = read_proc_io(&pdir);
            let prev = self.prev.get(&proc_id).copied();

            let cpu_ticks = parsed.utime + parsed.stime;
            let cpu_pct = if let Some(prev) = prev {
                let d_proc = cpu_ticks.saturating_sub(prev.cpu_ticks);
                (d_proc as f64 / d_total_ticks as f64 * 100.0).clamp(0.0, 100.0)
            } else {
                0.0
            };

            let (disk_read_bps, disk_write_bps) = if let Some(prev) = prev {
                (
                    io_read.saturating_sub(prev.io_read) as f64 / dt,
                    io_write.saturating_sub(prev.io_write) as f64 / dt,
                )
            } else {
                (0.0, 0.0)
            };

            // Scan /proc/<pid>/fd ONCE for both fd_count AND targeted /dev/dri/* DRM fd discovery
            // (NO 96-fd or 2048-fd cap — captures 100% of GPU processes including Chrome/Steam!)
            let (fd_count, drm_fds) = scan_proc_fds(&pdir, sample_drm && (uid == current_uid || current_uid == 0));

            let (gpu_pct, gpu_vram_bytes) = if sample_drm {
                if drm_fds.is_empty() {
                    // Process closed its last DRM descriptor (or never had one) — clear stale cache!
                    self.drm_cache.remove(&proc_id);
                    (0.0, 0)
                } else {
                    let (vram, cur_clients) = read_proc_drm_fdinfo(&pdir, &drm_fds);
                    let pct = if let Some(prev_drm) = self.drm_cache.get(&proc_id) {
                        let drm_dt = now.duration_since(prev_drm.at).as_secs_f64().max(0.05);
                        let mut delta_ns = 0u64;
                        // Per-client delta prevents disappearing clients from corrupting totals!
                        for (key, &ns) in &cur_clients {
                            if let Some(&prev_ns) = prev_drm.client_ns.get(key) {
                                delta_ns = delta_ns.saturating_add(ns.saturating_sub(prev_ns));
                            }
                        }
                        (delta_ns as f64 / (drm_dt * 1_000_000_000.0) * 100.0).clamp(0.0, 100.0)
                    } else {
                        0.0
                    };
                    self.drm_cache.insert(
                        proc_id,
                        PrevDrmSample {
                            at: now,
                            client_ns: cur_clients,
                            last_gpu_pct: pct,
                            last_vram_bytes: vram,
                        },
                    );
                    (pct, vram)
                }
            } else if let Some(cached) = self.drm_cache.get(&proc_id) {
                (cached.last_gpu_pct, cached.last_vram_bytes)
            } else {
                (0.0, 0)
            };

            self.prev.insert(
                proc_id,
                PrevProc {
                    cpu_ticks,
                    io_read,
                    io_write,
                },
            );

            let mem_rss_bytes = if status.rss_bytes > 0 {
                status.rss_bytes
            } else {
                parsed.rss_pages * self.page_size
            };

            let cgroup_unit = read_cgroup_unit(&pdir);
            let is_root = uid == 0;
            let is_flatpak = cgroup_unit.contains("flatpak") || exe_path.starts_with("/app/");
            let is_wine = parsed.comm.ends_with(".exe")
                || cmdline.to_lowercase().contains("wine")
                || cmdline.to_lowercase().contains("proton");
            let is_zombie = parsed.state == 'Z';
            let is_stopped = parsed.state == 'T' || parsed.state == 't';
            let io_class = if parsed.nice >= 10 {
                get_io_class(pid)
            } else {
                None
            };
            // Only mark Efficiency when BOTH nice >= 10 AND idle I/O class (3), avoiding false badges!
            let is_efficiency = parsed.nice >= 10 && io_class == Some(3);
            let is_low_prio = parsed.nice >= 10 && !is_efficiency;
            let is_leak_suspect = self.leaks.update_at(proc_id, mem_rss_bytes, now);

            let exe_base = Path::new(&exe_path)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| parsed.comm.clone());

            let (display_name, icon_name, has_desktop_entry) =
                self.resolve_app_identity(&parsed.comm, &exe_base, &cmdline, &cgroup_unit);

            let category = classify_process(
                uid,
                current_uid,
                parsed.ppid,
                &parsed.comm,
                &cmdline,
                &cgroup_unit,
                has_desktop_entry,
                is_flatpak,
                is_wine,
            );

            let mut badges = Vec::new();
            if is_zombie {
                badges.push("Zombie".to_string());
            }
            if is_stopped {
                badges.push("Suspended".to_string());
            }
            if is_leak_suspect {
                badges.push("Mem Growth".to_string());
            }
            if is_flatpak {
                badges.push("Flatpak".to_string());
            }
            if is_wine {
                badges.push("Wine/Proton".to_string());
            }
            if is_efficiency {
                badges.push("Efficiency".to_string());
            } else if is_low_prio {
                badges.push("Low Prio".to_string());
            }

            let state_label = match parsed.state {
                'R' => "Running",
                'S' => "Sleeping",
                'D' => "Disk Sleep",
                'Z' => "Zombie",
                'T' | 't' => "Suspended",
                'I' => "Idle",
                _ => "Active",
            }
            .to_string();

            total_threads += parsed.num_threads as u64;
            total_fds += fd_count as u64;

            procs.push(ProcessInfo {
                pid,
                ppid: parsed.ppid,
                start_time_ticks: parsed.starttime,
                name: parsed.comm,
                display_name: display_name.clone(),
                app_group: display_name,
                icon_name,
                exe_path,
                cmdline,
                user,
                uid,
                state: parsed.state,
                state_label,
                category,
                cpu_pct,
                mem_rss_bytes,
                mem_shared_bytes: status.shared_bytes,
                mem_swap_bytes: status.swap_bytes,
                disk_read_bps,
                disk_write_bps,
                net_bps: None,
                gpu_pct,
                gpu_vram_bytes,
                threads: parsed.num_threads,
                fd_count,
                nice: parsed.nice,
                io_class,
                cgroup_unit,
                start_time_secs: parsed.starttime / self.clk_tck,
                is_root,
                is_flatpak,
                is_wine,
                is_efficiency,
                is_leak_suspect,
                is_zombie,
                is_stopped,
                badges,
            });
        }

        self.prev.retain(|id, _| active_ids.contains(id));
        self.drm_cache.retain(|id, _| active_ids.contains(id));
        self.leaks.retain_ids(&active_ids);

        (procs, total_threads, total_fds)
    }

    fn resolve_username(&mut self, uid: u32) -> String {
        if let Some(name) = self.uid_cache.get(&uid) {
            return name.clone();
        }
        let name = uid_to_username(uid);
        self.uid_cache.insert(uid, name.clone());
        name
    }

    fn resolve_app_identity(
        &self,
        comm: &str,
        exe_base: &str,
        cmdline: &str,
        cgroup: &str,
    ) -> (String, Option<String>, bool) {
        let keys = [
            exe_base.to_lowercase(),
            comm.to_lowercase(),
            extract_app_key_from_cgroup(cgroup),
        ];
        for key in keys {
            if !key.is_empty() {
                if let Some(meta) = self.desktop_apps.get(&key) {
                    return (
                        meta.display_name.clone(),
                        Some(meta.icon_name.clone()),
                        true,
                    );
                }
            }
        }
        let lower_cmd = cmdline.to_lowercase();
        let lower_comm = comm.to_lowercase();
        let known = [
            ("chrome", ("Google Chrome", "google-chrome")),
            ("chromium", ("Chromium", "chromium")),
            ("firefox", ("Firefox", "firefox")),
            ("brave", ("Brave Browser", "brave-browser")),
            ("code", ("Visual Studio Code", "visual-studio-code")),
            ("cursor", ("Cursor", "cursor")),
            ("steam", ("Steam", "steam")),
            ("kodi", ("Kodi", "kodi")),
            ("discord", ("Discord", "discord")),
            ("spotify", ("Spotify", "spotify")),
            ("kitty", ("Kitty Terminal", "kitty")),
            ("alacritty", ("Alacritty", "Alacritty")),
            ("ghostty", ("Ghostty", "com.mitchellh.ghostty")),
            ("ptyxis", ("Ptyxis Terminal", "org.gnome.Ptyxis")),
            ("nautilus", ("Files", "org.gnome.Nautilus")),
            ("argus-linux", ("Argus Linux", "argus-linux")),
            ("snipv", ("Snippit", "snipv")),
            ("clipv", ("ClipV", "clipv")),
        ];
        for (needle, (friendly, icon)) in known {
            if lower_comm == needle
                || exe_base.eq_ignore_ascii_case(needle)
                || (needle.len() >= 5 && lower_cmd.contains(&format!("/{needle}")))
            {
                return (friendly.to_string(), Some(icon.to_string()), true);
            }
        }
        (comm.to_string(), None, false)
    }
}

fn scan_proc_fds(pdir: &Path, find_drm: bool) -> (u32, Vec<String>) {
    let Ok(entries) = fs::read_dir(pdir.join("fd")) else {
        return (0, Vec::new());
    };
    let mut count = 0u32;
    let mut drm_fds = Vec::new();
    for e in entries.flatten() {
        count += 1;
        if find_drm {
            if let Ok(target) = fs::read_link(e.path()) {
                let ts = target.to_string_lossy();
                if ts.starts_with("/dev/dri/render") || ts.starts_with("/dev/dri/card") {
                    drm_fds.push(e.file_name().to_string_lossy().into_owned());
                }
            }
        }
    }
    (count, drm_fds)
}

fn read_proc_drm_fdinfo(
    pdir: &Path,
    drm_fds: &[String],
) -> (u64, HashMap<(String, String), u64>) {
    let mut total_vram = 0u64;
    let mut client_ns: HashMap<(String, String), u64> = HashMap::new();
    let mut seen_clients: HashSet<(String, String)> = HashSet::new();

    for fd_name in drm_fds {
        let Ok(text) = fs::read_to_string(pdir.join("fdinfo").join(fd_name)) else {
            continue;
        };
        if !text.contains("drm-driver:") {
            continue;
        }
        let mut pdev = String::new();
        let mut client_id = String::new();
        let mut vram_resident = 0u64;
        let mut vram_mem = 0u64;
        let mut engine_ns = 0u64;

        for line in text.lines() {
            if let Some(v) = line.strip_prefix("drm-pdev:") {
                pdev = v.trim().to_string();
            } else if let Some(v) = line.strip_prefix("drm-client-id:") {
                client_id = v.trim().to_string();
            } else if let Some(v) = line.strip_prefix("drm-resident-vram:") {
                vram_resident = parse_drm_bytes(v.trim());
            } else if let Some(v) = line.strip_prefix("drm-memory-vram:") {
                vram_mem = parse_drm_bytes(v.trim());
            } else if line.starts_with("drm-engine-") {
                if let Some((_, val)) = line.split_once(':') {
                    engine_ns = engine_ns.saturating_add(parse_drm_ns(val.trim()));
                }
            }
        }
        let key = (pdev, if client_id.is_empty() { fd_name.clone() } else { client_id });
        if !seen_clients.insert(key.clone()) {
            continue;
        }
        total_vram = total_vram.saturating_add(if vram_resident > 0 { vram_resident } else { vram_mem });
        client_ns.insert(key, engine_ns);
    }
    (total_vram, client_ns)
}

pub fn inspect_process_extra(pid: i32) -> ProcessDetailExtra {
    let pdir = Path::new("/proc").join(pid.to_string());
    let cwd = fs::read_link(pdir.join("cwd"))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();

    let environ_count = fs::read(pdir.join("environ"))
        .map(|b| b.split(|&x| x == 0).filter(|s| !s.is_empty()).count())
        .unwrap_or(0);

    let mut open_files = Vec::new();
    if let Ok(entries) = fs::read_dir(pdir.join("fd")) {
        for e in entries.flatten().take(80) {
            if let Ok(target) = fs::read_link(e.path()) {
                let s = target.to_string_lossy().into_owned();
                if s.starts_with('/') {
                    open_files.push(format!("fd {}: {}", e.file_name().to_string_lossy(), s));
                }
            }
        }
    }

    let memory_maps_count = fs::read_to_string(pdir.join("maps"))
        .map(|s| s.lines().count())
        .unwrap_or(0);

    let (io_read_total, io_write_total) = read_proc_io(&pdir);
    let affinity_cores = crate::actions::get_cpu_affinity(pid).unwrap_or_default();

    ProcessDetailExtra {
        pid,
        cwd,
        environ_count,
        open_files,
        listening_ports: Vec::new(),
        affinity_cores,
        memory_maps_count,
        io_read_total,
        io_write_total,
        extra: HashMap::new(),
    }
}

fn classify_process(
    uid: u32,
    current_uid: u32,
    ppid: i32,
    comm: &str,
    cmdline: &str,
    cgroup: &str,
    has_desktop_entry: bool,
    is_flatpak: bool,
    is_wine: bool,
) -> ProcessCategory {
    if uid == 0 || ppid == 2 || cmdline.is_empty() || (uid < 1000 && uid != current_uid) {
        return ProcessCategory::System;
    }
    if has_desktop_entry
        || is_flatpak
        || is_wine
        || cgroup.contains("app-")
        || cgroup.contains("app.slice")
    {
        return ProcessCategory::App;
    }
    let lower = comm.to_lowercase();
    if lower.contains("daemon")
        || lower.contains("dbus")
        || lower.contains("pipewire")
        || lower.contains("wireplumber")
        || lower.contains("systemd")
        || lower.contains("gvfs")
        || lower.contains("xdg-")
        || lower.contains("portal")
        || lower.contains("agent")
    {
        return ProcessCategory::Background;
    }
    ProcessCategory::Background
}

struct ParsedStat {
    comm: String,
    state: char,
    ppid: i32,
    utime: u64,
    stime: u64,
    nice: i32,
    num_threads: u32,
    starttime: u64,
    rss_pages: u64,
}

fn parse_proc_stat(pdir: &Path) -> Option<ParsedStat> {
    let text = fs::read_to_string(pdir.join("stat")).ok()?;
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let comm = text[open + 1..close].to_string();
    let rest: Vec<&str> = text[close + 2..].split_whitespace().collect();
    if rest.len() < 22 {
        return None;
    }
    Some(ParsedStat {
        comm,
        state: rest[0].chars().next().unwrap_or('S'),
        ppid: rest[1].parse().unwrap_or(0),
        utime: rest[11].parse().unwrap_or(0),
        stime: rest[12].parse().unwrap_or(0),
        nice: rest[16].parse().unwrap_or(0),
        num_threads: rest[17].parse().unwrap_or(1),
        starttime: rest[19].parse().unwrap_or(0),
        rss_pages: rest[21].parse().unwrap_or(0),
    })
}

#[derive(Default)]
struct ParsedStatus {
    uid: u32,
    rss_bytes: u64,
    shared_bytes: u64,
    swap_bytes: u64,
}

fn parse_proc_status(pdir: &Path) -> ParsedStatus {
    let mut out = ParsedStatus::default();
    let Ok(text) = fs::read_to_string(pdir.join("status")) else {
        return out;
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            out.uid = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("VmRSS:") {
            out.rss_bytes = parse_kb(rest);
        } else if let Some(rest) = line.strip_prefix("RssShmem:") {
            out.shared_bytes = parse_kb(rest);
        } else if let Some(rest) = line.strip_prefix("VmSwap:") {
            out.swap_bytes = parse_kb(rest);
        }
    }
    out
}

fn parse_kb(rest: &str) -> u64 {
    rest.split_whitespace()
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0)
        * 1024
}

fn read_cmdline(pdir: &Path) -> String {
    let Ok(bytes) = fs::read(pdir.join("cmdline")) else {
        return String::new();
    };
    if bytes.is_empty() {
        return String::new();
    }
    bytes
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s))
        .collect::<Vec<_>>()
        .join(" ")
}

fn read_proc_io(pdir: &Path) -> (u64, u64) {
    let Ok(text) = fs::read_to_string(pdir.join("io")) else {
        return (0, 0);
    };
    let mut r = 0u64;
    let mut w = 0u64;
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("read_bytes:") {
            r = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("write_bytes:") {
            w = v.trim().parse().unwrap_or(0);
        }
    }
    (r, w)
}

fn read_cgroup_unit(pdir: &Path) -> String {
    let Ok(text) = fs::read_to_string(pdir.join("cgroup")) else {
        return String::new();
    };
    for line in text.lines() {
        if let Some(path) = line.split(':').nth(2) {
            if let Some(last) = path.rsplit('/').next() {
                if !last.is_empty() {
                    return last.to_string();
                }
            }
        }
    }
    String::new()
}

fn extract_app_key_from_cgroup(cgroup: &str) -> String {
    if let Some(rest) = cgroup.strip_prefix("app-gnome-") {
        return rest.split('-').next().unwrap_or("").to_lowercase();
    }
    if let Some(rest) = cgroup.strip_prefix("app-flatpak-") {
        return rest.split('-').next().unwrap_or("").to_lowercase();
    }
    String::new()
}

fn parse_drm_bytes(s: &str) -> u64 {
    let mut parts = s.split_whitespace();
    let num = parts.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let unit = parts.next().unwrap_or("");
    match unit {
        "KiB" | "KB" => num * 1024,
        "MiB" | "MB" => num * 1024 * 1024,
        "GiB" | "GB" => num * 1024 * 1024 * 1024,
        _ => num,
    }
}

fn parse_drm_ns(s: &str) -> u64 {
    s.split_whitespace()
        .next()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0)
}

fn scan_desktop_entries() -> HashMap<String, DesktopAppMeta> {
    let mut map = HashMap::new();
    let home = std::env::var("HOME").unwrap_or_default();
    let dirs = [
        "/usr/share/applications".to_string(),
        "/usr/local/share/applications".to_string(),
        "/var/lib/flatpak/exports/share/applications".to_string(),
        format!("{home}/.local/share/applications"),
        format!("{home}/.local/share/flatpak/exports/share/applications"),
    ];
    for dir in dirs {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("desktop") {
                continue;
            }
            let Ok(text) = fs::read_to_string(&p) else {
                continue;
            };
            let mut in_entry = false;
            let mut name = String::new();
            let mut icon = String::new();
            let mut exec = String::new();
            for line in text.lines() {
                let line = line.trim();
                if line == "[Desktop Entry]" {
                    in_entry = true;
                    continue;
                }
                if line.starts_with('[') && in_entry {
                    break;
                }
                if !in_entry {
                    continue;
                }
                if let Some(v) = line.strip_prefix("Name=") {
                    if name.is_empty() {
                        name = v.trim().to_string();
                    }
                } else if let Some(v) = line.strip_prefix("Icon=") {
                    icon = v.trim().to_string();
                } else if let Some(v) = line.strip_prefix("Exec=") {
                    exec = v.trim().to_string();
                }
            }
            if name.is_empty() || exec.is_empty() {
                continue;
            }
            let bin = exec
                .split_whitespace()
                .find(|tok| {
                    !tok.contains('=') && *tok != "env" && *tok != "flatpak" && *tok != "run"
                })
                .unwrap_or("")
                .trim_matches('"');
            let base = Path::new(bin)
                .file_name()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let is_generic_wrapper = matches!(
                base.as_str(),
                "" | "sh"
                    | "bash"
                    | "zsh"
                    | "fish"
                    | "dash"
                    | "python"
                    | "python3"
                    | "perl"
                    | "ruby"
                    | "node"
                    | "java"
                    | "env"
                    | "flatpak"
                    | "xdg-open"
                    | "pkexec"
                    | "sudo"
                    | "gnome-control-center"
            );
            if !is_generic_wrapper {
                map.entry(base).or_insert(DesktopAppMeta {
                    display_name: name.clone(),
                    icon_name: icon.clone(),
                });
            }
            if let Some(stem) = p.file_stem().map(|s| s.to_string_lossy().to_lowercase()) {
                map.entry(stem).or_insert(DesktopAppMeta {
                    display_name: name,
                    icon_name: icon,
                });
            }
        }
    }
    map
}
