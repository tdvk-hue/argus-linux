use crate::types::ServiceInfo;
use std::collections::HashMap;
use std::process::Command;

pub fn validate_unit_name(unit: &str) -> Result<(), String> {
    if unit.is_empty() || unit.starts_with('-') || unit.len() > 256 {
        return Err("Invalid systemd unit name.".to_string());
    }
    if !unit
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@' | ':'))
    {
        return Err(format!("Unsupported characters in unit name: {unit}"));
    }
    if !(unit.ends_with(".service")
        || unit.ends_with(".timer")
        || unit.ends_with(".socket")
        || unit.ends_with(".path"))
    {
        return Err(format!("Refused non-unit name: {unit}"));
    }
    Ok(())
}

/// Lists BOTH loaded service units AND installed inactive unit files so nothing is hidden.
pub fn list_services(scope: &str) -> Vec<ServiceInfo> {
    let is_user = scope == "user";
    let enabled_map = list_unit_file_states(is_user);
    let mut by_unit: HashMap<String, ServiceInfo> = HashMap::new();

    let mut cmd = Command::new("/usr/bin/systemctl");
    if is_user {
        cmd.arg("--user");
    }
    cmd.args([
        "list-units",
        "--type=service",
        "--all",
        "--no-pager",
        "--no-legend",
        "--plain",
    ]);

    if let Ok(output) = cmd.output() {
        let text = String::from_utf8_lossy(&output.stdout);
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let unit = trimmed
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_string();
            if !unit.ends_with(".service") {
                continue;
            }
            let rest = trimmed[unit.len()..].trim();
            let cols: Vec<&str> = rest.split_whitespace().collect();
            if cols.len() < 3 {
                continue;
            }
            let load_state = cols[0].to_string();
            let active_state = cols[1].to_string();
            let sub_state = cols[2].to_string();
            let description = if cols.len() > 3 {
                cols[3..].join(" ")
            } else {
                String::new()
            };
            let enabled_state = enabled_map
                .get(&unit)
                .cloned()
                .unwrap_or_else(|| "static".to_string());

            by_unit.insert(
                unit.clone(),
                ServiceInfo {
                    unit,
                    scope: scope.to_string(),
                    load_state,
                    active_state,
                    sub_state,
                    enabled_state,
                    description,
                    main_pid: None,
                    memory_bytes: None,
                },
            );
        }
    }

    // Merge installed inactive unit files that weren't in `list-units`
    for (unit, enabled_state) in enabled_map {
        if unit.contains('@') {
            continue; // skip uninstantiated template units
        }
        by_unit.entry(unit.clone()).or_insert(ServiceInfo {
            unit,
            scope: scope.to_string(),
            load_state: "loaded".to_string(),
            active_state: "inactive".to_string(),
            sub_state: "dead".to_string(),
            enabled_state,
            description: "Installed unit (not currently running)".to_string(),
            main_pid: None,
            memory_bytes: None,
        });
    }

    let mut out: Vec<ServiceInfo> = by_unit.into_values().collect();
    out.sort_by(|a, b| {
        let rank = |s: &str| match s {
            "active" => 0,
            "failed" => 1,
            "activating" | "reloading" => 2,
            _ => 3,
        };
        rank(&a.active_state)
            .cmp(&rank(&b.active_state))
            .then_with(|| a.unit.cmp(&b.unit))
    });
    out
}

fn list_unit_file_states(is_user: bool) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut cmd = Command::new("/usr/bin/systemctl");
    if is_user {
        cmd.arg("--user");
    }
    cmd.args([
        "list-unit-files",
        "--type=service",
        "--no-pager",
        "--no-legend",
    ]);
    let Ok(output) = cmd.output() else {
        return map;
    };
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let mut cols = line.split_whitespace();
        if let (Some(u), Some(st)) = (cols.next(), cols.next()) {
            if u.ends_with(".service") {
                map.insert(u.to_string(), st.to_string());
            }
        }
    }
    map
}

pub fn service_action(unit: &str, scope: &str, action: &str) -> Result<String, String> {
    validate_unit_name(unit)?;
    if !matches!(action, "start" | "stop" | "restart" | "enable" | "disable") {
        return Err(format!("Unsupported service action: {action}"));
    }
    let output = if scope == "user" {
        Command::new("/usr/bin/systemctl")
            .args(["--user", action, "--", unit])
            .output()
    } else if unsafe { libc::geteuid() } == 0 {
        Command::new("/usr/bin/systemctl")
            .args([action, "--", unit])
            .output()
    } else {
        Command::new("/usr/bin/pkexec")
            .args(["/usr/bin/systemctl", action, "--", unit])
            .output()
    };

    match output {
        Ok(o) if o.status.success() => Ok(format!("{action} {unit} succeeded")),
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            Err(if err.is_empty() {
                format!("systemctl {action} {unit} failed")
            } else {
                err
            })
        }
        Err(e) => Err(format!("Failed to run systemctl: {e}")),
    }
}

pub fn service_logs(unit: &str, scope: &str, lines: usize) -> String {
    if let Err(e) = validate_unit_name(unit) {
        return e;
    }
    let mut cmd = Command::new("/usr/bin/journalctl");
    if scope == "user" {
        cmd.arg("--user");
    }
    cmd.args([
        "-u",
        unit,
        "-n",
        &lines.min(200).to_string(),
        "--no-pager",
        "-o",
        "short-iso",
    ]);
    match cmd.output() {
        Ok(o) => {
            let s = String::from_utf8_lossy(&o.stdout).to_string();
            if s.trim().is_empty() {
                "No recent journal entries for this service.".to_string()
            } else {
                s
            }
        }
        Err(e) => format!("Unable to read journalctl: {e}"),
    }
}
