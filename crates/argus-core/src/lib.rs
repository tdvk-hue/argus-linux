pub mod actions;
pub mod connections;
pub mod cpu;
pub mod disks;
pub mod filelocks;
pub mod gpu;
pub mod history;
pub mod leaks;
pub mod mcp;
pub mod memory;
pub mod network;
pub mod omarchy;
pub mod procfs;
pub mod sensors;
pub mod services;
pub mod startup;
pub mod types;

use std::fs;
use types::{HardwareOverview, SystemSnapshot};

pub struct TelemetryEngine {
    cpu: cpu::CpuCollector,
    disks: disks::DiskCollector,
    net: network::NetworkCollector,
    gpu: gpu::GpuCollector,
    procs: procfs::ProcessCollector,
    hostname: String,
    os_name: String,
    kernel_version: String,
    desktop_env: String,
    is_omarchy: bool,
    is_root: bool,
    current_uid: u32,
    username: String,
    motherboard: String,
}

impl TelemetryEngine {
    pub fn new() -> Self {
        let cpu = cpu::CpuCollector::new();
        let logical = cpu.logical_cores();
        let disks = disks::DiskCollector::new();
        let net = network::NetworkCollector::new();
        let gpu = gpu::GpuCollector::new();
        let procs = procfs::ProcessCollector::new(logical);

        let current_uid = unsafe { libc::geteuid() };
        let is_root = current_uid == 0;
        let username = std::env::var("USER").unwrap_or_else(|_| procfs::uid_to_username(current_uid));
        let hostname = fs::read_to_string("/etc/hostname")
            .or_else(|_| fs::read_to_string("/proc/sys/kernel/hostname"))
            .unwrap_or_else(|_| "Linux PC".to_string())
            .trim()
            .to_string();
        let os_name = read_os_pretty_name();
        let kernel_version = fs::read_to_string("/proc/sys/kernel/osrelease")
            .unwrap_or_default()
            .trim()
            .to_string();
        let is_omarchy = omarchy::is_omarchy_environment();
        let desktop_env = detect_desktop(is_omarchy);
        let motherboard = read_motherboard_name();

        Self {
            cpu,
            disks,
            net,
            gpu,
            procs,
            hostname,
            os_name,
            kernel_version,
            desktop_env,
            is_omarchy,
            is_root,
            current_uid,
            username,
            motherboard,
        }
    }

    pub fn sample(&mut self) -> SystemSnapshot {
        let timestamp_ms = chrono::Utc::now().timestamp_millis();
        let uptime_secs = read_uptime_secs();
        let cpu = self.cpu.sample();
        let memory = memory::sample_memory();
        let (disks, total_disk_read_bps, total_disk_write_bps, max_disk_active_pct) =
            self.disks.sample();
        let (networks, total_net_rx_bps, total_net_tx_bps) = self.net.sample();
        let gpus = self.gpu.sample();
        let sensors = sensors::sample_sensors();
        let (processes, total_threads, total_fds) = self.procs.sample(self.current_uid);

        let memory_summary = format!(
            "{:.0} GiB RAM · {:.0} GiB Swap/Zram",
            memory.total_bytes as f64 / (1024.0 * 1024.0 * 1024.0),
            memory.swap_total_bytes as f64 / (1024.0 * 1024.0 * 1024.0)
        );
        let gpu_summary = gpus
            .iter()
            .map(|g| {
                if g.vram_total_bytes > 0 {
                    format!(
                        "{} ({:.0} GiB VRAM)",
                        g.name,
                        g.vram_total_bytes as f64 / (1024.0 * 1024.0 * 1024.0)
                    )
                } else {
                    g.name.clone()
                }
            })
            .collect();

        let hardware = HardwareOverview {
            cpu_model: self.cpu.model().to_string(),
            physical_cores: self.cpu.physical_cores(),
            logical_cores: self.cpu.logical_cores(),
            cpu_base_mhz: self.cpu.base_mhz(),
            cpu_max_mhz: self.cpu.max_mhz(),
            memory_total_bytes: memory.total_bytes,
            memory_summary,
            motherboard: self.motherboard.clone(),
            storage_summary: self.disks.storage_specs(),
            gpu_summary,
            network_summary: self.net.summary(),
        };

        SystemSnapshot {
            timestamp_ms,
            uptime_secs,
            hostname: self.hostname.clone(),
            os_name: self.os_name.clone(),
            kernel_version: self.kernel_version.clone(),
            desktop_env: self.desktop_env.clone(),
            is_omarchy: self.is_omarchy,
            is_root: self.is_root,
            username: self.username.clone(),
            cpu,
            memory,
            disks,
            total_disk_read_bps,
            total_disk_write_bps,
            max_disk_active_pct,
            networks,
            total_net_rx_bps,
            total_net_tx_bps,
            gpus,
            sensors,
            processes,
            total_threads,
            total_fds,
            hardware,
        }
    }
}

impl Default for TelemetryEngine {
    fn default() -> Self {
        Self::new()
    }
}

fn read_uptime_secs() -> u64 {
    fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
        .map(|f| f as u64)
        .unwrap_or(0)
}

fn read_os_pretty_name() -> String {
    let text = fs::read_to_string("/etc/os-release").unwrap_or_default();
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("PRETTY_NAME=") {
            return v.trim().trim_matches('"').to_string();
        }
    }
    "Linux".to_string()
}

fn detect_desktop(is_omarchy: bool) -> String {
    if is_omarchy {
        return "Omarchy (Hyprland)".to_string();
    }
    let desk = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let sess = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
    match (desk.is_empty(), sess.is_empty()) {
        (false, false) => format!("{desk} ({sess})"),
        (false, true) => desk,
        _ => "Linux Wayland".to_string(),
    }
}

fn read_motherboard_name() -> String {
    let vendor = fs::read_to_string("/sys/class/dmi/id/board_vendor")
        .unwrap_or_default()
        .trim()
        .to_string();
    let name = fs::read_to_string("/sys/class/dmi/id/board_name")
        .unwrap_or_default()
        .trim()
        .to_string();
    let product = fs::read_to_string("/sys/class/dmi/id/product_name")
        .unwrap_or_default()
        .trim()
        .to_string();
    if !name.is_empty() && name != "To be filled by O.E.M." {
        if !vendor.is_empty() && !name.to_lowercase().contains(&vendor.to_lowercase()) {
            format!("{vendor} {name}")
        } else {
            name
        }
    } else if !product.is_empty() {
        product
    } else {
        "Linux Workstation".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ProcId;
    use std::time::{Duration, Instant};

    #[test]
    fn telemetry_engine_samples_live_linux_system() {
        let mut engine = TelemetryEngine::new();
        let snap = engine.sample();
        assert!(snap.cpu.logical_cores >= 1);
        assert!(snap.memory.total_bytes > 0);
        assert!(!snap.processes.is_empty());
        assert!(snap.uptime_secs > 0);
        assert!(snap.processes.iter().all(|p| p.net_bps.is_none()));
    }

    #[test]
    fn actions_reject_invalid_self_and_reused_pids() {
        assert!(actions::validate_target(ProcId { pid: 0, start_ticks: 1 }).is_err());
        assert!(actions::validate_target(ProcId { pid: -1, start_ticks: 1 }).is_err());
        assert!(actions::validate_target(ProcId { pid: 1, start_ticks: 1 }).is_err());
        let me = std::process::id() as i32;
        assert!(actions::validate_target(ProcId { pid: me, start_ticks: 1 }).is_err());
        // Missing start_ticks (0) MUST ALWAYS be rejected!
        assert!(actions::validate_target(ProcId { pid: 2, start_ticks: 0 }).is_err());
        assert!(actions::execute_verified_signal_cli(&["999".into(), "2:0".into()]).is_err());
        assert!(actions::execute_verified_signal_cli(&["15".into(), format!("{me}:1")]).is_err());
        assert!(actions::split_command_args("kitty --title \"My Term\" -e htop").unwrap().len() == 5);
        assert!(actions::split_command_args("unclosed \"quote").is_err());
    }

    #[test]
    fn history_downsampler_preserves_cpu_memory_and_gpu_peaks() {
        let recs = vec![
            crate::types::HistoryRecord {
                ts: 100,
                cpu_pct: 90.0,
                mem_pct: 30.0,
                gpu_pct: Some(5.0),
                disk_bps: 10.0,
                net_bps: 10.0,
                cpu_temp_c: Some(72.0),
                gpu_temp_c: Some(40.0),
                top_processes: vec![],
            },
            crate::types::HistoryRecord {
                ts: 115,
                cpu_pct: 10.0,
                mem_pct: 95.0,
                gpu_pct: Some(10.0),
                disk_bps: 10.0,
                net_bps: 10.0,
                cpu_temp_c: Some(60.0),
                gpu_temp_c: Some(42.0),
                top_processes: vec![],
            },
            crate::types::HistoryRecord {
                ts: 130,
                cpu_pct: 12.0,
                mem_pct: 40.0,
                gpu_pct: Some(88.0),
                disk_bps: 10.0,
                net_bps: 10.0,
                cpu_temp_c: Some(65.0),
                gpu_temp_c: Some(78.0),
                top_processes: vec![],
            },
            crate::types::HistoryRecord {
                ts: 145,
                cpu_pct: 5.0,
                mem_pct: 20.0,
                gpu_pct: Some(2.0),
                disk_bps: 10.0,
                net_bps: 10.0,
                cpu_temp_c: Some(55.0),
                gpu_temp_c: Some(38.0),
                top_processes: vec![],
            },
            crate::types::HistoryRecord {
                ts: 160,
                cpu_pct: 6.0,
                mem_pct: 22.0,
                gpu_pct: Some(3.0),
                disk_bps: 10.0,
                net_bps: 10.0,
                cpu_temp_c: Some(55.0),
                gpu_temp_c: Some(38.0),
                top_processes: vec![],
            },
        ];
        let ds = history::downsample_history(recs.clone(), 3);
        assert!(ds.len() <= 3);
        // Every emitted record MUST be an authentic unmodified original record (no mixed timestamps!)
        for r in &ds {
            let orig = recs.iter().find(|o| o.ts == r.ts).expect("authentic timestamp");
            assert_eq!(orig.cpu_pct, r.cpu_pct);
            assert_eq!(orig.mem_pct, r.mem_pct);
            assert_eq!(orig.gpu_pct, r.gpu_pct);
        }
        // All three metric peaks survive in chronological order!
        assert!(ds.iter().any(|r| r.cpu_pct >= 90.0));
        assert!(ds.iter().any(|r| r.mem_pct >= 95.0));
        assert!(ds.iter().any(|r| r.gpu_pct.unwrap_or(0.0) >= 88.0));
        assert!(ds.windows(2).all(|w| w[0].ts < w[1].ts));
    }

    #[test]
    fn services_unit_validation_rejects_flags_and_injection() {
        assert!(services::validate_unit_name("NetworkManager.service").is_ok());
        assert!(services::validate_unit_name("user@1000.service").is_ok());
        assert!(services::validate_unit_name("--root=/tmp").is_err());
        assert!(services::validate_unit_name("foo;rm -rf /").is_err());
    }

    #[test]
    fn cpu_times_excludes_guest_double_counting() {
        // 8 standard cols + 2 guest cols (1000, 2000) that must NOT be added again
        let t = cpu::parse_cpu_times(
            "100 10 50 800 20 5 10 5 1000 2000".split_whitespace(),
        );
        assert_eq!(t.total(), 1000);
        assert_eq!(t.active(), 180);
    }

    #[test]
    fn omarchy_handles_malformed_non_ascii_safely() {
        let broken = "background = \"#🔥bad\"\nforeground = \"nothex\"\naccent = \"#7aa2f7\"\n";
        let parsed = omarchy::parse_omarchy_toml(broken, "broken-test");
        assert_eq!(parsed.background, "#1a1b26");
        assert_eq!(parsed.accent, "#7aa2f7");
        assert!(omarchy::validate_hex("#🔥1234").is_none());
        assert_eq!(omarchy::validate_hex("7AA2F7"), Some("#7aa2f7".into()));
    }

    #[test]
    fn desktop_entry_editor_stays_inside_desktop_entry_section() {
        let src = "[Desktop Entry]\nName=Demo\nExec=demo\n\n[Desktop Action New]\nName=New\nExec=demo --new\n";
        let edited = startup::update_desktop_entry_autostart(src, false);
        let entry_pos = edited.find("[Desktop Entry]").unwrap();
        let hidden_pos = edited.find("Hidden=true").unwrap();
        let action_pos = edited.find("[Desktop Action New]").unwrap();
        assert!(entry_pos < hidden_pos && hidden_pos < action_pos);
    }

    #[test]
    fn mount_path_unescapes_octal_spaces() {
        assert_eq!(
            disks::unescape_mount_path("/run/media/user/My\\040Drive"),
            "/run/media/user/My Drive"
        );
    }

    #[test]
    fn leak_detector_requires_real_elapsed_duration() {
        let mut det = leaks::LeakDetector::with_window(Duration::from_secs(60));
        let id = ProcId { pid: 999, start_ticks: 42 };
        let t0 = Instant::now();
        // Fast burst over 5 seconds should NOT trigger
        for i in 0..20u64 {
            assert!(!det.update_at(id, (100 + i * 5) * 1024 * 1024, t0 + Duration::from_millis(i * 250)));
        }
        // Sustained growth over 70 seconds SHOULD trigger
        let mut flagged = false;
        for i in 0..20u64 {
            if det.update_at(
                ProcId { pid: 1000, start_ticks: 43 },
                (100 + i * 5) * 1024 * 1024,
                t0 + Duration::from_secs(i * 4),
            ) {
                flagged = true;
            }
        }
        assert!(flagged);
    }

    #[test]
    fn mcp_ping_redaction_and_error_handling() {
        let mut eng = TelemetryEngine::new();
        let ping = mcp::handle_rpc_request(&mut eng, serde_json::json!(1), "ping", &serde_json::json!({}));
        assert_eq!(ping["result"], serde_json::json!({}));

        let unknown = mcp::handle_rpc_request(&mut eng, serde_json::json!(2), "nope", &serde_json::json!({}));
        assert_eq!(unknown["error"]["code"], -32601);

        let bad_port = mcp::handle_rpc_request(
            &mut eng,
            serde_json::json!(3),
            "tools/call",
            &serde_json::json!({"name": "list_connections", "arguments": {"port": 99999}}),
        );
        assert_eq!(bad_port["result"]["isError"], true);

        let procs = mcp::handle_rpc_request(
            &mut eng,
            serde_json::json!(4),
            "tools/call",
            &serde_json::json!({"name": "list_processes", "arguments": {"limit": 3}}),
        );
        let text = procs["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!text.contains("\"cmdline\""));
    }

    #[test]
    fn file_locks_detects_open_file_by_dev_ino() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("argus-linux-lock-test-{}.tmp", std::process::id()));
        let path_str = path.to_string_lossy().into_owned();
        let _file = std::fs::File::create(&path).expect("create temp file");
        let hits = filelocks::find_file_locks(&path_str);
        let my_pid = std::process::id() as i32;
        assert!(hits.iter().any(|h| h.pid == my_pid));
        drop(_file);
        let _ = std::fs::remove_file(&path);
    }
}
