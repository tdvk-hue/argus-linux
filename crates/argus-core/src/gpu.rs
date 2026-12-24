use crate::types::GpuSnapshot;
use std::fs;
use std::path::Path;
use std::process::Command;

pub struct GpuCollector {
    cached_names: Vec<(String, String)>, // pci_slot -> friendly name
}

impl GpuCollector {
    pub fn new() -> Self {
        let cached_names = probe_lspci_gpu_names();
        Self { cached_names }
    }

    pub fn sample(&self) -> Vec<GpuSnapshot> {
        let mut gpus = Vec::new();
        let Ok(entries) = fs::read_dir("/sys/class/drm") else {
            return gpus;
        };

        let mut cards: Vec<_> = entries
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                if n.starts_with("card") && n[4..].chars().all(|c| c.is_ascii_digit()) {
                    Some((n, e.path()))
                } else {
                    None
                }
            })
            .collect();
        cards.sort_by(|a, b| a.0.cmp(&b.0));

        let mut has_nvidia = false;

        for (card_id, card_path) in cards {
            let dev = card_path.join("device");
            let vendor_hex = read_trim(&dev.join("vendor")).unwrap_or_default();
            let device_hex = read_trim(&dev.join("device")).unwrap_or_default();
            if vendor_hex.is_empty() {
                continue;
            }

            let driver = fs::read_link(dev.join("driver"))
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_else(|| "drm".to_string());

            let vendor = match vendor_hex.as_str() {
                "0x1002" => "AMD",
                "0x10de" => {
                    has_nvidia = true;
                    "NVIDIA"
                }
                "0x8086" => "Intel",
                _ => "GPU",
            }
            .to_string();

            let pci_slot = fs::read_link(&dev)
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_default();

            let name = self
                .find_friendly_name(&pci_slot, &vendor, &device_hex, &dev)
                .unwrap_or_else(|| format!("{vendor} GPU ({card_id})"));

            if vendor == "AMD" {
                let usage_pct = read_f64(&dev.join("gpu_busy_percent"));
                let vram_used = read_u64(&dev.join("mem_info_vram_used")).unwrap_or(0);
                let vram_total = read_u64(&dev.join("mem_info_vram_total")).unwrap_or(0);
                let is_discrete = vram_total >= 2 * 1024 * 1024 * 1024;
                let pcie_gen = read_pcie_summary(&dev);
                let hw = read_gpu_hwmon(&dev);

                gpus.push(GpuSnapshot {
                    id: card_id,
                    name,
                    vendor,
                    driver,
                    is_discrete,
                    usage_pct,
                    vram_used_bytes: vram_used,
                    vram_total_bytes: vram_total,
                    temp_edge_c: hw.temp_edge_c,
                    temp_junction_c: hw.temp_junction_c,
                    temp_mem_c: hw.temp_mem_c,
                    power_w: hw.power_w,
                    power_cap_w: hw.power_cap_w,
                    sclk_mhz: hw.sclk_mhz,
                    mclk_mhz: hw.mclk_mhz,
                    fan_rpm: hw.fan_rpm,
                    pcie_gen,
                });
            } else if vendor == "Intel" {
                let hw = read_gpu_hwmon(&dev);
                let sclk_mhz = read_f64(&card_path.join("gt_cur_freq_mhz")).or(hw.sclk_mhz);
                let vram_total = read_u64(&dev.join("mem_info_vram_total")).unwrap_or(0);
                let is_discrete = vram_total >= 2 * 1024 * 1024 * 1024;
                // Do NOT fabricate 0% utilization when Intel sysfs does not report gpu_busy_percent!
                gpus.push(GpuSnapshot {
                    id: card_id,
                    name,
                    vendor,
                    driver,
                    is_discrete,
                    usage_pct: None,
                    vram_used_bytes: 0,
                    vram_total_bytes: vram_total,
                    temp_edge_c: hw.temp_edge_c,
                    temp_junction_c: None,
                    temp_mem_c: None,
                    power_w: hw.power_w,
                    power_cap_w: hw.power_cap_w,
                    sclk_mhz,
                    mclk_mhz: None,
                    fan_rpm: hw.fan_rpm,
                    pcie_gen: read_pcie_summary(&dev),
                });
            }
        }

        if has_nvidia {
            gpus.extend(query_nvidia_smi());
        }

        // Prefer discrete GPUs with telemetry first so hybrid laptops show the active dGPU by default
        gpus.sort_by(|a, b| {
            b.is_discrete
                .cmp(&a.is_discrete)
                .then_with(|| b.usage_pct.is_some().cmp(&a.usage_pct.is_some()))
                .then_with(|| b.vram_total_bytes.cmp(&a.vram_total_bytes))
                .then_with(|| a.id.cmp(&b.id))
        });

        gpus
    }

    fn find_friendly_name(
        &self,
        pci_slot: &str,
        vendor: &str,
        device_hex: &str,
        dev_path: &Path,
    ) -> Option<String> {
        let short_slot = pci_slot.strip_prefix("0000:").unwrap_or(pci_slot);
        for (slot, desc) in &self.cached_names {
            if !short_slot.is_empty() && (slot == short_slot || slot == pci_slot) {
                return Some(clean_gpu_name(desc));
            }
        }
        if let Some(pn) = read_trim(&dev_path.join("product_name")) {
            if !pn.is_empty() {
                return Some(pn);
            }
        }
        if vendor == "AMD" && device_hex == "0x7550" {
            return Some("AMD Radeon RX 9070 / 9070 XT".to_string());
        }
        None
    }
}

#[derive(Default)]
struct GpuHwmon {
    temp_edge_c: Option<f64>,
    temp_junction_c: Option<f64>,
    temp_mem_c: Option<f64>,
    power_w: Option<f64>,
    power_cap_w: Option<f64>,
    sclk_mhz: Option<f64>,
    mclk_mhz: Option<f64>,
    fan_rpm: Option<u32>,
}

fn read_gpu_hwmon(dev: &Path) -> GpuHwmon {
    let mut out = GpuHwmon::default();
    let Ok(entries) = fs::read_dir(dev.join("hwmon")) else {
        return out;
    };
    let Some(hw) = entries.flatten().next().map(|e| e.path()) else {
        return out;
    };

    for idx in 1..=6 {
        let tp = hw.join(format!("temp{idx}_input"));
        let Some(milli) = read_f64(&tp) else { continue };
        let c = milli / 1000.0;
        let label = read_trim(&hw.join(format!("temp{idx}_label")))
            .unwrap_or_default()
            .to_lowercase();
        if label.contains("junction") || label.contains("hotspot") {
            out.temp_junction_c = Some(c);
        } else if label.contains("mem") {
            out.temp_mem_c = Some(c);
        } else if out.temp_edge_c.is_none() {
            out.temp_edge_c = Some(c);
        }
    }

    out.power_w = read_f64(&hw.join("power1_average"))
        .or_else(|| read_f64(&hw.join("power1_input")))
        .map(|uw| uw / 1_000_000.0);
    out.power_cap_w = read_f64(&hw.join("power1_cap")).map(|uw| uw / 1_000_000.0);
    out.sclk_mhz = read_f64(&hw.join("freq1_input")).map(|hz| hz / 1_000_000.0);
    out.mclk_mhz = read_f64(&hw.join("freq2_input")).map(|hz| hz / 1_000_000.0);
    out.fan_rpm = read_u64(&hw.join("fan1_input")).map(|v| v as u32);
    out
}

fn read_pcie_summary(dev: &Path) -> Option<String> {
    let speed = read_trim(&dev.join("current_link_speed"))?;
    let width = read_trim(&dev.join("current_link_width"))?;
    Some(format!("PCIe x{width} · {speed}"))
}

fn probe_lspci_gpu_names() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Ok(output) = Command::new("lspci").output() else {
        return out;
    };
    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        let lower = line.to_lowercase();
        if lower.contains("vga compatible")
            || lower.contains("3d controller")
            || lower.contains("display controller")
        {
            if let Some((slot, rest)) = line.split_once(' ') {
                let desc = rest
                    .split_once(':')
                    .map(|(_, d)| d.trim())
                    .unwrap_or(rest.trim());
                out.push((slot.trim().to_string(), desc.to_string()));
            }
        }
    }
    out
}

fn clean_gpu_name(raw: &str) -> String {
    let s = raw
        .replace("Advanced Micro Devices, Inc. [AMD/ATI]", "AMD")
        .replace("NVIDIA Corporation", "NVIDIA")
        .replace("Intel Corporation", "Intel");
    if let Some(pos) = s.rfind("(rev ") {
        s[..pos].trim().to_string()
    } else {
        s.trim().to_string()
    }
}

fn query_nvidia_smi() -> Vec<GpuSnapshot> {
    let Ok(out) = Command::new("nvidia-smi")
        .args([
            "--query-gpu=index,name,utilization.gpu,memory.used,memory.total,temperature.gpu,power.draw,power.limit,clocks.current.graphics,clocks.current.memory",
            "--format=csv,noheader,nounits",
        ])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut gpus = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
        if cols.len() < 10 {
            continue;
        }
        let vram_total = cols[4].parse::<u64>().unwrap_or(0) * 1024 * 1024;
        gpus.push(GpuSnapshot {
            id: format!("nvidia{}", cols[0]),
            name: cols[1].to_string(),
            vendor: "NVIDIA".to_string(),
            driver: "nvidia".to_string(),
            is_discrete: true,
            usage_pct: cols[2].parse().ok(),
            vram_used_bytes: cols[3].parse::<u64>().unwrap_or(0) * 1024 * 1024,
            vram_total_bytes: vram_total,
            temp_edge_c: cols[5].parse().ok(),
            temp_junction_c: None,
            temp_mem_c: None,
            power_w: cols[6].parse().ok(),
            power_cap_w: cols[7].parse().ok(),
            sclk_mhz: cols[8].parse().ok(),
            mclk_mhz: cols[9].parse().ok(),
            fan_rpm: None,
            pcie_gen: None,
        });
    }
    gpus
}

fn read_trim(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn read_u64(path: &Path) -> Option<u64> {
    read_trim(path)?.parse().ok()
}

fn read_f64(path: &Path) -> Option<f64> {
    read_trim(path)?.parse().ok()
}
