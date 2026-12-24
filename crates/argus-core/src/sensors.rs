use crate::types::{SensorCategory, SensorReading};
use std::fs;
use std::path::Path;

pub fn sample_sensors() -> Vec<SensorReading> {
    let mut readings = Vec::new();
    let Ok(entries) = fs::read_dir("/sys/class/hwmon") else {
        return readings;
    };

    let mut hwmon_dirs: Vec<_> = entries.flatten().collect();
    hwmon_dirs.sort_by_key(|e| e.file_name());

    for e in hwmon_dirs {
        let dir = e.path();
        let hwmon_id = e.file_name().to_string_lossy().into_owned();
        let chip = fs::read_to_string(dir.join("name"))
            .unwrap_or_else(|_| hwmon_id.clone())
            .trim()
            .to_string();

        let Ok(files) = fs::read_dir(&dir) else {
            continue;
        };
        let mut names: Vec<String> = files
            .flatten()
            .map(|f| f.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();

        for fname in &names {
            if let Some(prefix) = fname.strip_suffix("_input") {
                let Some(raw) = read_f64(&dir.join(fname)) else {
                    continue;
                };
                let label = fs::read_to_string(dir.join(format!("{prefix}_label")))
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| prefix.to_string());
                let key = format!("{hwmon_id}:{chip}:{prefix}");

                if prefix.starts_with("temp") {
                    let val = raw / 1000.0;
                    if !(-40.0..=150.0).contains(&val) {
                        continue;
                    }
                    let max_val = read_f64(&dir.join(format!("{prefix}_max")))
                        .map(|v| v / 1000.0)
                        .filter(|v| *v > 0.0 && *v < 150.0);
                    let crit_val = read_f64(&dir.join(format!("{prefix}_crit")))
                        .map(|v| v / 1000.0)
                        .filter(|v| *v > 0.0 && *v < 160.0);
                    readings.push(SensorReading {
                        key,
                        chip: chip.clone(),
                        label,
                        category: SensorCategory::Temperature,
                        value: val,
                        unit: "°C".to_string(),
                        max_val,
                        crit_val,
                    });
                } else if prefix.starts_with("fan") {
                    let max_val = read_f64(&dir.join(format!("{prefix}_max")));
                    readings.push(SensorReading {
                        key,
                        chip: chip.clone(),
                        label,
                        category: SensorCategory::Fan,
                        value: raw,
                        unit: "RPM".to_string(),
                        max_val,
                        crit_val: None,
                    });
                } else if prefix.starts_with("power") {
                    let val = raw / 1_000_000.0;
                    let max_val =
                        read_f64(&dir.join(format!("{prefix}_cap"))).map(|v| v / 1_000_000.0);
                    readings.push(SensorReading {
                        key,
                        chip: chip.clone(),
                        label,
                        category: SensorCategory::Power,
                        value: val,
                        unit: "W".to_string(),
                        max_val,
                        crit_val: None,
                    });
                } else if prefix.starts_with("in") {
                    let val = raw / 1000.0;
                    readings.push(SensorReading {
                        key,
                        chip: chip.clone(),
                        label,
                        category: SensorCategory::Voltage,
                        value: val,
                        unit: "V".to_string(),
                        max_val: None,
                        crit_val: None,
                    });
                } else if prefix.starts_with("freq") {
                    let val = raw / 1_000_000.0;
                    readings.push(SensorReading {
                        key,
                        chip: chip.clone(),
                        label,
                        category: SensorCategory::Frequency,
                        value: val,
                        unit: "MHz".to_string(),
                        max_val: None,
                        crit_val: None,
                    });
                }
            } else if let Some(prefix) = fname.strip_suffix("_average") {
                if prefix.starts_with("power")
                    && !names.iter().any(|n| n == &format!("{prefix}_input"))
                {
                    if let Some(raw) = read_f64(&dir.join(fname)) {
                        let label = fs::read_to_string(dir.join(format!("{prefix}_label")))
                            .ok()
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| prefix.to_string());
                        let max_val = read_f64(&dir.join(format!("{prefix}_cap")))
                            .map(|v| v / 1_000_000.0);
                        readings.push(SensorReading {
                            key: format!("{hwmon_id}:{chip}:{prefix}_avg"),
                            chip: chip.clone(),
                            label,
                            category: SensorCategory::Power,
                            value: raw / 1_000_000.0,
                            unit: "W".to_string(),
                            max_val,
                            crit_val: None,
                        });
                    }
                }
            }
        }
    }

    if let Ok(entries) = fs::read_dir("/sys/class/power_supply") {
        let mut ps: Vec<_> = entries.flatten().collect();
        ps.sort_by_key(|e| e.file_name());
        for e in ps {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(cap) = read_f64(&p.join("capacity")) {
                let model = fs::read_to_string(p.join("model_name"))
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| name.clone());
                let status = fs::read_to_string(p.join("status"))
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default();
                let label = if status.is_empty() {
                    model
                } else {
                    format!("{model} ({status})")
                };
                readings.push(SensorReading {
                    key: format!("power_supply:{name}"),
                    chip: "power_supply".to_string(),
                    label,
                    category: SensorCategory::Battery,
                    value: cap,
                    unit: "%".to_string(),
                    max_val: Some(100.0),
                    crit_val: None,
                });
            }
        }
    }

    readings
}

fn read_f64(path: &Path) -> Option<f64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}
