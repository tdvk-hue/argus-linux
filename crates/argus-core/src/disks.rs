use crate::types::{DiskSnapshot, StorageSpec};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Default)]
struct RawDiskStat {
    reads_completed: u64,
    sectors_read: u64,
    writes_completed: u64,
    sectors_written: u64,
    io_ms: u64,
}

pub struct DiskCollector {
    prev: HashMap<String, RawDiskStat>,
    prev_instant: Instant,
    last_topology_scan: Instant,
    static_info: HashMap<String, (String, String, u64)>, // name -> (model, transport, size_bytes)
}

impl DiskCollector {
    pub fn new() -> Self {
        let now = Instant::now();
        let prev = read_diskstats();
        let static_info = discover_physical_disks();
        Self {
            prev,
            prev_instant: now,
            last_topology_scan: now,
            static_info,
        }
    }

    pub fn storage_specs(&self) -> Vec<StorageSpec> {
        let mounts = read_mount_map();
        let mut names: Vec<_> = self.static_info.keys().cloned().collect();
        names.sort();
        names
            .into_iter()
            .map(|name| {
                let (model, transport, size_bytes) = self.static_info[&name].clone();
                let mp = mounts.get(&name).map(|v| v.join(", ")).unwrap_or_default();
                StorageSpec {
                    device: name,
                    model,
                    size_bytes,
                    transport,
                    mount_points: mp,
                }
            })
            .collect()
    }

    pub fn sample(&mut self) -> (Vec<DiskSnapshot>, f64, f64, f64) {
        let now = Instant::now();
        // Periodically rescan block topology so hotplugged USB/NVMe drives appear and removed drives vanish
        if now.duration_since(self.last_topology_scan) >= Duration::from_secs(10) {
            self.static_info = discover_physical_disks();
            self.last_topology_scan = now;
        }

        let dt = now.duration_since(self.prev_instant).as_secs_f64().max(0.05);
        self.prev_instant = now;

        let cur = read_diskstats();
        let mounts = read_mount_map();
        let nvme_temps = read_nvme_temps();

        let mut names: Vec<_> = self.static_info.keys().cloned().collect();
        names.sort();

        let mut out = Vec::with_capacity(names.len());
        let mut total_read = 0.0;
        let mut total_write = 0.0;
        let mut max_active = 0.0f64;

        for name in names {
            let (model, transport, size_bytes) = self.static_info[&name].clone();
            let c = cur.get(&name).copied().unwrap_or_default();
            let p = self.prev.get(&name).copied().unwrap_or(c);

            let read_bps = c.sectors_read.saturating_sub(p.sectors_read) as f64 * 512.0 / dt;
            let write_bps = c.sectors_written.saturating_sub(p.sectors_written) as f64 * 512.0 / dt;
            let read_iops = c.reads_completed.saturating_sub(p.reads_completed) as f64 / dt;
            let write_iops = c.writes_completed.saturating_sub(p.writes_completed) as f64 / dt;
            let active_pct = ((c.io_ms.saturating_sub(p.io_ms) as f64 / (dt * 1000.0)) * 100.0)
                .clamp(0.0, 100.0);

            total_read += read_bps;
            total_write += write_bps;
            max_active = max_active.max(active_pct);

            let mount_points = mounts.get(&name).cloned().unwrap_or_default();
            let (fs_used_bytes, fs_total_bytes) = mount_points
                .first()
                .and_then(|mp| statvfs_usage(mp))
                .unwrap_or((0, 0));

            let temp_c = nvme_temps
                .get(&name)
                .copied()
                .or_else(|| read_block_hwmon_temp(&name));

            let controller_state = read_controller_state(&name);

            out.push(DiskSnapshot {
                name,
                model,
                transport,
                size_bytes,
                read_bps,
                write_bps,
                read_iops,
                write_iops,
                active_pct,
                temp_c,
                wear_pct: None,
                controller_state,
                mount_points,
                fs_used_bytes,
                fs_total_bytes,
            });
        }

        self.prev = cur;
        (out, total_read, total_write, max_active)
    }
}

fn discover_physical_disks() -> HashMap<String, (String, String, u64)> {
    let mut map = HashMap::new();
    let Ok(entries) = fs::read_dir("/sys/block") else {
        return map;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with("loop")
            || name.starts_with("ram")
            || name.starts_with("zram")
            || name.starts_with("dm-")
            || name.starts_with("sr")
        {
            continue;
        }
        let p = e.path();
        let sectors = fs::read_to_string(p.join("size"))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0);
        if sectors == 0 {
            continue;
        }
        let size_bytes = sectors * 512;
        let model = fs::read_to_string(p.join("device/model"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| name.clone());
        let transport = if name.starts_with("nvme") {
            "NVMe".to_string()
        } else {
            let rot = fs::read_to_string(p.join("queue/rotational"))
                .unwrap_or_default()
                .trim()
                .to_string();
            if rot == "0" {
                "SSD (SATA/USB)".to_string()
            } else {
                "HDD (SATA)".to_string()
            }
        };
        map.insert(name, (model, transport, size_bytes));
    }
    map
}

fn read_diskstats() -> HashMap<String, RawDiskStat> {
    let mut map = HashMap::new();
    let text = fs::read_to_string("/proc/diskstats").unwrap_or_default();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 14 {
            continue;
        }
        let name = cols[2].to_string();
        let reads_completed = cols[3].parse().unwrap_or(0);
        let sectors_read = cols[5].parse().unwrap_or(0);
        let writes_completed = cols[7].parse().unwrap_or(0);
        let sectors_written = cols[9].parse().unwrap_or(0);
        let io_ms = cols[12].parse().unwrap_or(0);
        map.insert(
            name,
            RawDiskStat {
                reads_completed,
                sectors_read,
                writes_completed,
                sectors_written,
                io_ms,
            },
        );
    }
    map
}

fn read_mount_map() -> HashMap<String, Vec<String>> {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    let text = fs::read_to_string("/proc/mounts").unwrap_or_default();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(dev) = parts.next() else { continue };
        let Some(raw_mp) = parts.next() else { continue };
        if !dev.starts_with("/dev/") {
            continue;
        }
        let mp = unescape_mount_path(raw_mp);
        let dev_name = dev.trim_start_matches("/dev/");
        let base = base_block_name(dev_name);
        let list = map.entry(base).or_default();
        if !list.iter().any(|m| m == &mp) && list.len() < 4 {
            list.push(mp);
        }
    }
    map
}

/// Unescapes `/proc/mounts` octal escapes such as `\040` (space), `\011` (tab), `\134` (backslash).
pub fn unescape_mount_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() {
            let d1 = bytes[i + 1];
            let d2 = bytes[i + 2];
            let d3 = bytes[i + 3];
            if (b'0'..=b'7').contains(&d1)
                && (b'0'..=b'7').contains(&d2)
                && (b'0'..=b'7').contains(&d3)
            {
                let val = ((d1 - b'0') << 6) | ((d2 - b'0') << 3) | (d3 - b'0');
                out.push(val);
                i += 4;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn base_block_name(dev: &str) -> String {
    if dev.starts_with("nvme") {
        if let Some(pos) = dev.rfind('p') {
            if dev[pos + 1..].chars().all(|c| c.is_ascii_digit()) {
                return dev[..pos].to_string();
            }
        }
        return dev.to_string();
    }
    dev.trim_end_matches(|c: char| c.is_ascii_digit())
        .to_string()
}

fn read_nvme_temps() -> HashMap<String, f64> {
    let mut map = HashMap::new();
    let Ok(entries) = fs::read_dir("/sys/class/nvme") else {
        return map;
    };
    for e in entries.flatten() {
        let ctrl = e.file_name().to_string_lossy().into_owned();
        let block_name = format!("{ctrl}n1");
        let p = e.path();
        if let Ok(hwmons) = fs::read_dir(p.join("hwmon")).or_else(|_| fs::read_dir(&p)) {
            for h in hwmons.flatten() {
                let hp = h.path();
                let hname = h.file_name().to_string_lossy().into_owned();
                if !hname.starts_with("hwmon") {
                    continue;
                }
                if let Ok(t) = fs::read_to_string(hp.join("temp1_input")) {
                    if let Ok(milli) = t.trim().parse::<f64>() {
                        map.insert(block_name.clone(), milli / 1000.0);
                    }
                }
            }
        }
    }
    map
}

fn read_block_hwmon_temp(block_name: &str) -> Option<f64> {
    let hwmon_dir = Path::new("/sys/block").join(block_name).join("device/hwmon");
    let entries = fs::read_dir(hwmon_dir).ok()?;
    for e in entries.flatten() {
        if let Ok(t) = fs::read_to_string(e.path().join("temp1_input")) {
            if let Ok(milli) = t.trim().parse::<f64>() {
                return Some(milli / 1000.0);
            }
        }
    }
    None
}

/// Reports honest controller state ("Online" / "Unknown") — never claims SMART "Healthy" without reading SMART.
fn read_controller_state(block_name: &str) -> String {
    let state_path = Path::new("/sys/block").join(block_name).join("device/state");
    match fs::read_to_string(state_path) {
        Ok(s) => match s.trim() {
            "live" | "running" => "Online (SMART N/A)".to_string(),
            "" => "Unknown".to_string(),
            other => other.to_string(),
        },
        Err(_) => "Unknown".to_string(),
    }
}

fn statvfs_usage(mount_point: &str) -> Option<(u64, u64)> {
    use std::ffi::CString;
    let cpath = CString::new(mount_point).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(cpath.as_ptr(), &mut st) };
    if rc != 0 {
        return None;
    }
    let frsize = st.f_frsize as u64;
    let total = st.f_blocks as u64 * frsize;
    let free = st.f_bavail as u64 * frsize;
    Some((total.saturating_sub(free), total))
}
