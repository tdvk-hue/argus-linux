use crate::types::{CoreSnapshot, CpuSnapshot};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::time::Instant;

#[derive(Clone, Copy, Default)]
pub struct CpuTimes {
    pub user: u64,
    pub nice: u64,
    pub system: u64,
    pub idle: u64,
    pub iowait: u64,
    pub irq: u64,
    pub softirq: u64,
    pub steal: u64,
}

impl CpuTimes {
    /// Linux kernel `/proc/stat`: `guest` (col 9) and `guest_nice` (col 10) are ALREADY included
    /// inside `user` and `nice`. Summing only the first 8 fields avoids double-counting VMs!
    pub fn total(self) -> u64 {
        self.user
            + self.nice
            + self.system
            + self.idle
            + self.iowait
            + self.irq
            + self.softirq
            + self.steal
    }

    pub fn active(self) -> u64 {
        self.total().saturating_sub(self.idle + self.iowait)
    }

    pub fn kernel(self) -> u64 {
        self.system + self.irq + self.softirq
    }
}

/// Shared `/proc/stat` total CPU tick reader using ONLY the first 8 accounting fields.
pub fn read_total_cpu_ticks_accurate() -> u64 {
    let Ok(text) = fs::read_to_string("/proc/stat") else {
        return 1;
    };
    let Some(first) = text.lines().next() else {
        return 1;
    };
    parse_cpu_times(first.split_whitespace().skip(1)).total().max(1)
}

pub struct CpuCollector {
    model: String,
    physical_cores: usize,
    logical_cores: usize,
    base_mhz: Option<f64>,
    max_mhz: Option<f64>,
    prev_total: CpuTimes,
    prev_cores: BTreeMap<usize, CpuTimes>,
    prev_ctxt: u64,
    prev_intr: u64,
    prev_rapl_uj: Option<u64>,
    prev_instant: Instant,
    temp_path: Option<String>,
    rapl_path: Option<String>,
}

impl CpuCollector {
    pub fn new() -> Self {
        let (model, physical_cores, logical_cores, base_mhz, max_mhz) = parse_cpuinfo();
        let temp_path = find_cpu_temp_path();
        let rapl_path = find_rapl_path();
        let (prev_total, prev_cores, prev_ctxt, prev_intr, _, _) = read_proc_stat();
        let prev_rapl_uj = rapl_path.as_deref().and_then(read_u64_file);

        Self {
            model,
            physical_cores,
            logical_cores,
            base_mhz,
            max_mhz,
            prev_total,
            prev_cores,
            prev_ctxt,
            prev_intr,
            prev_rapl_uj,
            prev_instant: Instant::now(),
            temp_path,
            rapl_path,
        }
    }

    pub fn model(&self) -> &str {
        &self.model
    }
    pub fn physical_cores(&self) -> usize {
        self.physical_cores
    }
    pub fn logical_cores(&self) -> usize {
        self.logical_cores
    }
    pub fn base_mhz(&self) -> Option<f64> {
        self.base_mhz
    }
    pub fn max_mhz(&self) -> Option<f64> {
        self.max_mhz
    }

    pub fn sample(&mut self) -> CpuSnapshot {
        let now = Instant::now();
        let dt = now.duration_since(self.prev_instant).as_secs_f64().max(0.05);
        self.prev_instant = now;

        let (cur_total, cur_cores, ctxt, intr, running, total_procs) = read_proc_stat();
        let d_tot = cur_total.total().saturating_sub(self.prev_total.total());
        let (usage_pct, kernel_pct, iowait_pct) = if d_tot > 0 {
            let d_act = cur_total.active().saturating_sub(self.prev_total.active());
            let d_kern = cur_total.kernel().saturating_sub(self.prev_total.kernel());
            let d_io = cur_total.iowait.saturating_sub(self.prev_total.iowait);
            (
                (d_act as f64 / d_tot as f64 * 100.0).clamp(0.0, 100.0),
                (d_kern as f64 / d_tot as f64 * 100.0).clamp(0.0, 100.0),
                (d_io as f64 / d_tot as f64 * 100.0).clamp(0.0, 100.0),
            )
        } else {
            (0.0, 0.0, 0.0)
        };

        let mut per_core = Vec::with_capacity(cur_cores.len());
        let mut online_cpu_ids = Vec::with_capacity(cur_cores.len());
        let mut freq_sum = 0.0;
        let mut freq_count = 0usize;

        for (&cpu_id, &cur) in &cur_cores {
            online_cpu_ids.push(cpu_id);
            let prev = self.prev_cores.get(&cpu_id).copied().unwrap_or(cur);
            let dtot = cur.total().saturating_sub(prev.total());
            let (u, k) = if dtot > 0 {
                (
                    (cur.active().saturating_sub(prev.active()) as f64 / dtot as f64 * 100.0)
                        .clamp(0.0, 100.0),
                    (cur.kernel().saturating_sub(prev.kernel()) as f64 / dtot as f64 * 100.0)
                        .clamp(0.0, 100.0),
                )
            } else {
                (0.0, 0.0)
            };
            let freq_ghz = read_core_freq_ghz(cpu_id)
                .unwrap_or_else(|| self.base_mhz.or(self.max_mhz).unwrap_or(0.0) / 1000.0);
            if freq_ghz > 0.0 {
                freq_sum += freq_ghz;
                freq_count += 1;
            }
            per_core.push(CoreSnapshot {
                id: cpu_id,
                usage_pct: u,
                kernel_pct: k,
                freq_ghz,
            });
        }

        let freq_ghz = if freq_count > 0 {
            freq_sum / freq_count as f64
        } else {
            self.base_mhz.or(self.max_mhz).unwrap_or(0.0) / 1000.0
        };

        let temp_c = self
            .temp_path
            .as_deref()
            .and_then(read_u64_file)
            .map(|m| m as f64 / 1000.0)
            .or_else(read_fallback_cpu_temp);

        let power_w = if let Some(path) = self.rapl_path.as_deref() {
            if let Some(cur_uj) = read_u64_file(path) {
                let w = self.prev_rapl_uj.and_then(|prev_uj| {
                    if cur_uj >= prev_uj {
                        Some((cur_uj - prev_uj) as f64 / 1_000_000.0 / dt)
                    } else {
                        None
                    }
                });
                self.prev_rapl_uj = Some(cur_uj);
                w
            } else {
                read_hwmon_cpu_power()
            }
        } else {
            read_hwmon_cpu_power()
        };

        let ctxt_ps = ctxt.saturating_sub(self.prev_ctxt) as f64 / dt;
        let intr_ps = intr.saturating_sub(self.prev_intr) as f64 / dt;

        self.prev_total = cur_total;
        self.prev_cores = cur_cores;
        self.prev_ctxt = ctxt;
        self.prev_intr = intr;

        CpuSnapshot {
            model: self.model.clone(),
            usage_pct,
            kernel_pct,
            iowait_pct,
            freq_ghz,
            temp_c,
            power_w,
            physical_cores: self.physical_cores,
            logical_cores: self.logical_cores,
            online_cpu_ids,
            per_core,
            load_avg: read_loadavg(),
            context_switches_per_sec: ctxt_ps,
            interrupts_per_sec: intr_ps,
            running_procs: running,
            total_procs,
        }
    }
}

fn read_u64_file(path: &str) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse::<u64>().ok()
}

fn read_core_freq_ghz(core_id: usize) -> Option<f64> {
    let p = format!("/sys/devices/system/cpu/cpu{core_id}/cpufreq/scaling_cur_freq");
    read_u64_file(&p).map(|khz| khz as f64 / 1_000_000.0)
}

fn parse_cpuinfo() -> (String, usize, usize, Option<f64>, Option<f64>) {
    let text = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let mut model = String::from("Linux CPU");
    let mut logical = 0usize;
    let mut cur_phys: Option<u32> = None;
    let mut cur_core: Option<u32> = None;
    let mut unique_cores: HashSet<(u32, u32)> = HashSet::new();

    for line in text.lines() {
        if line.trim().is_empty() {
            if let (Some(p), Some(c)) = (cur_phys, cur_core) {
                unique_cores.insert((p, c));
            }
            cur_phys = None;
            cur_core = None;
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim();
            let v = v.trim();
            match k {
                "processor" => logical += 1,
                "model name" if model == "Linux CPU" => model = v.to_string(),
                "physical id" => cur_phys = v.parse().ok(),
                "core id" => cur_core = v.parse().ok(),
                _ => {}
            }
        }
    }
    if let (Some(p), Some(c)) = (cur_phys, cur_core) {
        unique_cores.insert((p, c));
    }

    if logical == 0 {
        logical = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
    }
    let physical = if !unique_cores.is_empty() {
        unique_cores.len()
    } else {
        (logical / 2).max(1)
    };

    let base_mhz = read_u64_file("/sys/devices/system/cpu/cpu0/cpufreq/base_frequency")
        .map(|khz| khz as f64 / 1000.0);
    let max_mhz = read_u64_file("/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq")
        .map(|khz| khz as f64 / 1000.0);

    (model, physical, logical, base_mhz, max_mhz)
}

fn read_proc_stat() -> (CpuTimes, BTreeMap<usize, CpuTimes>, u64, u64, u32, u32) {
    let text = fs::read_to_string("/proc/stat").unwrap_or_default();
    let mut total = CpuTimes::default();
    let mut cores = BTreeMap::new();
    let mut ctxt = 0u64;
    let mut intr = 0u64;
    let mut running = 0u32;
    let mut total_procs = 0u32;

    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(tag) = parts.next() else { continue };
        if tag == "cpu" {
            total = parse_cpu_times(parts);
        } else if let Some(rest) = tag.strip_prefix("cpu") {
            if let Ok(cpu_id) = rest.parse::<usize>() {
                cores.insert(cpu_id, parse_cpu_times(parts));
            }
        } else if tag == "ctxt" {
            ctxt = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        } else if tag == "intr" {
            intr = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        } else if tag == "procs_running" {
            running = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        } else if tag == "processes" {
            total_procs = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        }
    }
    (total, cores, ctxt, intr, running, total_procs)
}

pub fn parse_cpu_times<'a>(mut parts: impl Iterator<Item = &'a str>) -> CpuTimes {
    let mut next = || parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    CpuTimes {
        user: next(),
        nice: next(),
        system: next(),
        idle: next(),
        iowait: next(),
        irq: next(),
        softirq: next(),
        steal: next(),
    }
}

fn read_loadavg() -> [f64; 3] {
    let text = fs::read_to_string("/proc/loadavg").unwrap_or_default();
    let mut parts = text.split_whitespace();
    let a = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let b = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let c = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
    [a, b, c]
}

fn find_cpu_temp_path() -> Option<String> {
    let entries = fs::read_dir("/sys/class/hwmon").ok()?;
    let preferred = ["k10temp", "zenpower", "coretemp", "cpu_thermal", "acpitz"];
    let mut candidates: Vec<(usize, String)> = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        let name = fs::read_to_string(p.join("name"))
            .unwrap_or_default()
            .trim()
            .to_string();
        if let Some(rank) = preferred.iter().position(|&k| k == name) {
            for idx in 1..=8 {
                let tp = p.join(format!("temp{idx}_input"));
                if tp.exists() {
                    let label = fs::read_to_string(p.join(format!("temp{idx}_label")))
                        .unwrap_or_default()
                        .to_lowercase();
                    let bonus = if label.contains("tctl")
                        || label.contains("tdie")
                        || label.contains("package")
                    {
                        0
                    } else {
                        10
                    };
                    candidates.push((rank * 20 + bonus + idx, tp.to_string_lossy().into_owned()));
                }
            }
        }
    }
    candidates.sort_by_key(|c| c.0);
    candidates.into_iter().next().map(|c| c.1)
}

fn read_fallback_cpu_temp() -> Option<f64> {
    let p = "/sys/class/thermal/thermal_zone0/temp";
    read_u64_file(p).map(|m| m as f64 / 1000.0)
}

fn find_rapl_path() -> Option<String> {
    let candidates = [
        "/sys/class/powercap/intel-rapl:0/energy_uj",
        "/sys/class/powercap/intel-rapl/intel-rapl:0/energy_uj",
    ];
    for c in candidates {
        if fs::read_to_string(c).is_ok() {
            return Some(c.to_string());
        }
    }
    None
}

fn read_hwmon_cpu_power() -> Option<f64> {
    let entries = fs::read_dir("/sys/class/hwmon").ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        let name = fs::read_to_string(p.join("name"))
            .unwrap_or_default()
            .trim()
            .to_string();
        if matches!(name.as_str(), "zenpower" | "amd_energy" | "k10temp" | "coretemp") {
            for file in ["power1_average", "power1_input"] {
                if let Some(uw) = read_u64_file(&p.join(file).to_string_lossy()) {
                    return Some(uw as f64 / 1_000_000.0);
                }
            }
        }
    }
    None
}
