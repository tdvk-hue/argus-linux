use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Stable process identity combining PID with kernel start-time ticks (field 22 of `/proc/<pid>/stat`)
/// to prevent PID-reuse races when targeting signals, priority, or affinity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ProcId {
    pub pid: i32,
    pub start_ticks: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SystemSnapshot {
    pub timestamp_ms: i64,
    pub uptime_secs: u64,
    pub hostname: String,
    pub os_name: String,
    pub kernel_version: String,
    pub desktop_env: String,
    pub is_omarchy: bool,
    pub is_root: bool,
    pub username: String,
    pub cpu: CpuSnapshot,
    pub memory: MemorySnapshot,
    pub disks: Vec<DiskSnapshot>,
    pub total_disk_read_bps: f64,
    pub total_disk_write_bps: f64,
    pub max_disk_active_pct: f64,
    pub networks: Vec<NetworkSnapshot>,
    pub total_net_rx_bps: f64,
    pub total_net_tx_bps: f64,
    pub gpus: Vec<GpuSnapshot>,
    pub sensors: Vec<SensorReading>,
    pub processes: Vec<ProcessInfo>,
    pub total_threads: u64,
    pub total_fds: u64,
    pub hardware: HardwareOverview,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HardwareOverview {
    pub cpu_model: String,
    pub physical_cores: usize,
    pub logical_cores: usize,
    pub cpu_base_mhz: Option<f64>,
    pub cpu_max_mhz: Option<f64>,
    pub memory_total_bytes: u64,
    pub memory_summary: String,
    pub motherboard: String,
    pub storage_summary: Vec<StorageSpec>,
    pub gpu_summary: Vec<String>,
    pub network_summary: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StorageSpec {
    pub device: String,
    pub model: String,
    pub size_bytes: u64,
    pub transport: String,
    pub mount_points: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CpuSnapshot {
    pub model: String,
    pub usage_pct: f64,
    pub kernel_pct: f64,
    pub iowait_pct: f64,
    pub freq_ghz: f64,
    pub temp_c: Option<f64>,
    pub power_w: Option<f64>,
    pub physical_cores: usize,
    pub logical_cores: usize,
    pub online_cpu_ids: Vec<usize>,
    pub per_core: Vec<CoreSnapshot>,
    pub load_avg: [f64; 3],
    pub context_switches_per_sec: f64,
    pub interrupts_per_sec: f64,
    pub running_procs: u32,
    pub total_procs: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CoreSnapshot {
    pub id: usize,
    pub usage_pct: f64,
    pub kernel_pct: f64,
    pub freq_ghz: f64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MemorySnapshot {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub cached_bytes: u64,
    pub buffers_bytes: u64,
    pub shared_bytes: u64,
    pub slab_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_used_bytes: u64,
    pub zram_orig_bytes: u64,
    pub zram_compr_bytes: u64,
    pub zram_mem_used_bytes: u64,
    pub usage_pct: f64,
    pub pressure_some_avg10: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DiskSnapshot {
    pub name: String,
    pub model: String,
    pub transport: String,
    pub size_bytes: u64,
    pub read_bps: f64,
    pub write_bps: f64,
    pub read_iops: f64,
    pub write_iops: f64,
    pub active_pct: f64,
    pub temp_c: Option<f64>,
    pub wear_pct: Option<u8>,
    pub controller_state: String,
    pub mount_points: Vec<String>,
    pub fs_used_bytes: u64,
    pub fs_total_bytes: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum NetworkKind {
    Wifi,
    Ethernet,
    Vpn,
    Bridge,
    Loopback,
    #[default]
    Other,
}

impl NetworkKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Wifi => "Wi-Fi",
            Self::Ethernet => "Ethernet",
            Self::Vpn => "VPN / Tailscale",
            Self::Bridge => "Bridge",
            Self::Loopback => "Loopback",
            Self::Other => "Network",
        }
    }

    pub fn is_physical(self) -> bool {
        matches!(self, Self::Wifi | Self::Ethernet)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct NetworkSnapshot {
    pub name: String,
    pub kind_enum: NetworkKind,
    pub kind: String,
    pub is_up: bool,
    pub rx_bps: f64,
    pub tx_bps: f64,
    pub rx_total_bytes: u64,
    pub tx_total_bytes: u64,
    pub link_speed_mbps: Option<u64>,
    pub ipv4: Vec<String>,
    pub ipv6: Vec<String>,
    pub mac: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GpuSnapshot {
    pub id: String,
    pub name: String,
    pub vendor: String, // AMD, NVIDIA, Intel
    pub driver: String,
    pub is_discrete: bool,
    /// `None` when the hardware/driver does not expose GPU busy percentage (e.g. basic Intel sysfs).
    pub usage_pct: Option<f64>,
    pub vram_used_bytes: u64,
    pub vram_total_bytes: u64,
    pub temp_edge_c: Option<f64>,
    pub temp_junction_c: Option<f64>,
    pub temp_mem_c: Option<f64>,
    pub power_w: Option<f64>,
    pub power_cap_w: Option<f64>,
    pub sclk_mhz: Option<f64>,
    pub mclk_mhz: Option<f64>,
    pub fan_rpm: Option<u32>,
    pub pcie_gen: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SensorReading {
    pub key: String,
    pub chip: String,
    pub label: String,
    pub category: SensorCategory,
    pub value: f64,
    pub unit: String,
    pub max_val: Option<f64>,
    pub crit_val: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SensorCategory {
    Temperature,
    Fan,
    Power,
    Voltage,
    Battery,
    Frequency,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProcessCategory {
    App,
    #[default]
    Background,
    System,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProcessInfo {
    pub pid: i32,
    pub ppid: i32,
    pub start_time_ticks: u64,
    pub name: String,
    pub display_name: String,
    pub app_group: String,
    pub icon_name: Option<String>,
    pub exe_path: String,
    pub cmdline: String,
    pub user: String,
    pub uid: u32,
    pub state: char,
    pub state_label: String,
    pub category: ProcessCategory,
    pub cpu_pct: f64,
    pub mem_rss_bytes: u64,
    pub mem_shared_bytes: u64,
    pub mem_swap_bytes: u64,
    pub disk_read_bps: f64,
    pub disk_write_bps: f64,
    /// `None` unless a privileged per-process network counter is available.
    pub net_bps: Option<f64>,
    pub gpu_pct: f64,
    pub gpu_vram_bytes: u64,
    pub threads: u32,
    pub fd_count: u32,
    pub nice: i32,
    pub io_class: Option<u8>,
    pub cgroup_unit: String,
    pub start_time_secs: u64,
    pub is_root: bool,
    pub is_flatpak: bool,
    pub is_wine: bool,
    pub is_efficiency: bool,
    pub is_leak_suspect: bool,
    pub is_zombie: bool,
    pub is_stopped: bool,
    pub badges: Vec<String>,
}

impl ProcessInfo {
    pub fn proc_id(&self) -> ProcId {
        ProcId {
            pid: self.pid,
            start_ticks: self.start_time_ticks,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConnectionInfo {
    pub protocol: String, // TCP, TCP6, UDP, UDP6
    pub local_addr: String,
    pub local_port: u16,
    pub remote_addr: String,
    pub remote_port: u16,
    pub is_ipv6: bool,
    pub state: String,
    pub pid: Option<i32>,
    pub start_ticks: Option<u64>,
    pub process_name: String,
    pub extra_owners: usize,
    pub inode: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServiceInfo {
    pub unit: String,
    pub scope: String, // system or user
    pub load_state: String,
    pub active_state: String,
    pub sub_state: String,
    pub enabled_state: String,
    pub description: String,
    pub main_pid: Option<i32>,
    pub memory_bytes: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StartupItem {
    pub id: String,
    pub name: String,
    pub command: String,
    pub location: String,
    pub path: String,
    pub enabled: bool,
    pub description: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FileLockHit {
    pub pid: i32,
    pub start_ticks: u64,
    pub process_name: String,
    pub user: String,
    pub fd_label: String,
    pub matched_path: String,
    pub mode: String, // Kernel Lock (FLOCK/POSIX), Open File, Memory Map, Working Dir
    pub is_kernel_lock: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProcessRule {
    pub match_name: String,
    pub nice: Option<i32>,
    pub efficiency_mode: bool,
    pub cpu_affinity: Option<Vec<usize>>,
    pub enabled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryRecord {
    pub ts: i64, // unix seconds
    pub cpu_pct: f32,
    pub mem_pct: f32,
    pub disk_bps: f64,
    pub net_bps: f64,
    pub gpu_pct: Option<f32>,
    pub cpu_temp_c: Option<f32>,
    pub gpu_temp_c: Option<f32>,
    pub top_processes: Vec<HistoryTopProcess>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryTopProcess {
    pub name: String,
    pub pid: i32,
    pub cpu_pct: f32,
    pub mem_bytes: u64,
    pub gpu_pct: f32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProcessDetailExtra {
    pub pid: i32,
    pub cwd: String,
    pub environ_count: usize,
    pub open_files: Vec<String>,
    pub listening_ports: Vec<String>,
    pub affinity_cores: Vec<usize>,
    pub memory_maps_count: usize,
    pub io_read_total: u64,
    pub io_write_total: u64,
    pub extra: HashMap<String, String>,
}
