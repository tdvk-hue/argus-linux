use crate::services::validate_unit_name;
use crate::types::StartupItem;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn list_startup_items() -> Vec<StartupItem> {
    let mut items = Vec::new();
    let home = std::env::var("HOME").unwrap_or_default();
    let current_desktops: Vec<String> = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase())
        .collect();

    // 1. User XDG autostart (takes precedence over /etc/xdg/autostart for same filename per XDG spec!)
    let mut user_basenames = HashSet::new();
    let user_autostart = PathBuf::from(&home).join(".config/autostart");
    scan_xdg_dir(
        &user_autostart,
        "XDG Autostart (User)",
        &current_desktops,
        &mut user_basenames,
        true,
        &mut items,
    );

    // 2. System XDG autostart (skip entries overridden by user autostart, honor OnlyShowIn/NotShowIn)
    scan_xdg_dir(
        Path::new("/etc/xdg/autostart"),
        "XDG Autostart (System)",
        &current_desktops,
        &mut user_basenames,
        false,
        &mut items,
    );

    // 3. Hyprland / Omarchy exec-once entries (including upstream Omarchy default autostart!)
    let hypr_files = [
        PathBuf::from(&home).join(".config/hypr/autostart.conf"),
        PathBuf::from(&home).join(".config/hypr/hyprland.conf"),
        PathBuf::from(&home).join(".local/share/omarchy/default/hypr/autostart.conf"),
    ];
    for hf in hypr_files {
        scan_hyprland_autostart(&hf, &mut items);
    }

    // 4. systemd --user services & timers (BOTH enabled and disabled so disabled items can be re-enabled!)
    scan_systemd_user_units(&mut items);

    items.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    items
}

fn scan_xdg_dir(
    dir: &Path,
    location: &str,
    current_desktops: &[String],
    user_basenames: &mut HashSet<String>,
    is_user_dir: bool,
    out: &mut Vec<StartupItem>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().and_then(|s| s.to_str()) != Some("desktop") {
            continue;
        }
        let fname = p
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if is_user_dir {
            user_basenames.insert(fname);
        } else if user_basenames.contains(&fname) {
            continue; // User file overrides system file per XDG Autostart spec
        }

        let Ok(text) = fs::read_to_string(&p) else {
            continue;
        };
        let mut in_entry = false;
        let mut name = String::new();
        let mut exec = String::new();
        let mut comment = String::new();
        let mut hidden = false;
        let mut gnome_enabled = true;
        let mut only_show_in: Vec<String> = Vec::new();
        let mut not_show_in: Vec<String> = Vec::new();

        for raw in text.lines() {
            let line = raw.trim();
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
            } else if let Some(v) = line.strip_prefix("Exec=") {
                exec = v.trim().to_string();
            } else if let Some(v) = line.strip_prefix("Comment=") {
                if comment.is_empty() {
                    comment = v.trim().to_string();
                }
            } else if let Some(v) = line.strip_prefix("Hidden=") {
                hidden = v.trim().eq_ignore_ascii_case("true");
            } else if let Some(v) = line.strip_prefix("X-GNOME-Autostart-enabled=") {
                gnome_enabled = !v.trim().eq_ignore_ascii_case("false");
            } else if let Some(v) = line.strip_prefix("OnlyShowIn=") {
                only_show_in = v
                    .split(';')
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_lowercase())
                    .collect();
            } else if let Some(v) = line.strip_prefix("NotShowIn=") {
                not_show_in = v
                    .split(';')
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_lowercase())
                    .collect();
            }
        }

        // Honor OnlyShowIn / NotShowIn when current desktop is known
        if !current_desktops.is_empty() {
            if !only_show_in.is_empty()
                && !only_show_in.iter().any(|d| current_desktops.contains(d))
            {
                continue;
            }
            if !not_show_in.is_empty() && not_show_in.iter().any(|d| current_desktops.contains(d)) {
                continue;
            }
        }

        if name.is_empty() {
            name = p
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Startup App".to_string());
        }
        out.push(StartupItem {
            id: p.to_string_lossy().into_owned(),
            name,
            command: exec,
            location: location.to_string(),
            path: p.to_string_lossy().into_owned(),
            enabled: !hidden && gnome_enabled,
            description: comment,
        });
    }
}

fn scan_hyprland_autostart(path: &Path, out: &mut Vec<StartupItem>) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        let (enabled, body) = if let Some(rest) = trimmed.strip_prefix("# exec-once") {
            (false, rest.trim_start_matches('=').trim())
        } else if let Some(rest) = trimmed.strip_prefix("exec-once") {
            (true, rest.trim_start_matches('=').trim())
        } else {
            continue;
        };
        if body.is_empty() {
            continue;
        }
        let name = body
            .split_whitespace()
            .find(|t| !t.contains('=') && *t != "uwsm-app" && *t != "uwsm" && *t != "app" && *t != "--")
            .unwrap_or(body)
            .to_string();
        out.push(StartupItem {
            id: format!("hypr:{}:{}", path.display(), idx + 1),
            name,
            command: body.to_string(),
            location: "Hyprland (Omarchy)".to_string(),
            path: path.to_string_lossy().into_owned(),
            enabled,
            description: format!("Line {} in {}", idx + 1, path.display()),
        });
    }
}

fn scan_systemd_user_units(out: &mut Vec<StartupItem>) {
    let Ok(output) = Command::new("/usr/bin/systemctl")
        .args([
            "--user",
            "list-unit-files",
            "--type=service,timer",
            "--no-pager",
            "--no-legend",
        ])
        .output()
    else {
        return;
    };
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let mut cols = line.split_whitespace();
        let Some(unit) = cols.next() else { continue };
        let Some(state) = cols.next() else { continue };
        if unit.contains('@') || !matches!(state, "enabled" | "disabled") {
            continue;
        }
        out.push(StartupItem {
            id: format!("systemd-user:{unit}"),
            name: unit.to_string(),
            command: format!("systemctl --user start {unit}"),
            location: "Systemd User".to_string(),
            path: unit.to_string(),
            enabled: state == "enabled",
            description: format!("Systemd user unit ({state})"),
        });
    }
}

/// Safely edits `[Desktop Entry]` section ONLY (never corrupting secondary `[Desktop Action]` sections!)
/// and writes atomically via a temporary file.
pub fn update_desktop_entry_autostart(content: &str, enable: bool) -> String {
    let mut out = Vec::new();
    let mut in_entry = false;
    let mut inserted = false;

    for raw in content.lines() {
        let trimmed = raw.trim();
        if trimmed == "[Desktop Entry]" {
            in_entry = true;
            out.push(raw.to_string());
            continue;
        }
        if trimmed.starts_with('[') && in_entry {
            if !inserted {
                out.push(format!("Hidden={}", if enable { "false" } else { "true" }));
                out.push(format!(
                    "X-GNOME-Autostart-enabled={}",
                    if enable { "true" } else { "false" }
                ));
                inserted = true;
            }
            in_entry = false;
            out.push(raw.to_string());
            continue;
        }
        if in_entry
            && (trimmed.starts_with("Hidden=")
                || trimmed.starts_with("X-GNOME-Autostart-enabled="))
        {
            continue;
        }
        out.push(raw.to_string());
    }

    if !inserted {
        if !content.contains("[Desktop Entry]") {
            out.push("[Desktop Entry]".to_string());
        }
        out.push(format!("Hidden={}", if enable { "false" } else { "true" }));
        out.push(format!(
            "X-GNOME-Autostart-enabled={}",
            if enable { "true" } else { "false" }
        ));
    }
    out.join("\n") + "\n"
}

pub fn toggle_startup_item(item: &StartupItem, enable: bool) -> Result<String, String> {
    if item.location == "Systemd User" {
        validate_unit_name(&item.path)?;
        let action = if enable { "enable" } else { "disable" };
        let out = Command::new("/usr/bin/systemctl")
            .args(["--user", action, "--", &item.path])
            .output()
            .map_err(|e| e.to_string())?;
        return if out.status.success() {
            Ok(format!("{}d {}", action, item.name))
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        };
    }

    if item.location.starts_with("XDG Autostart") {
        let home = std::env::var("HOME").unwrap_or_default();
        let src = Path::new(&item.path);
        let dst = if item.location.contains("System") {
            let dir = PathBuf::from(&home).join(".config/autostart");
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            dir.join(src.file_name().unwrap_or_default())
        } else {
            src.to_path_buf()
        };
        let content = fs::read_to_string(&dst)
            .or_else(|_| fs::read_to_string(src))
            .map_err(|e| format!("Could not read desktop entry: {e}"))?;

        let updated = update_desktop_entry_autostart(&content, enable);
        let tmp = dst.with_extension("desktop.tmp");
        fs::write(&tmp, updated).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &dst).map_err(|e| e.to_string())?;
        return Ok(format!(
            "{} {}",
            if enable { "Enabled" } else { "Disabled" },
            item.name
        ));
    }

    Err("Edit ~/.config/hypr/autostart.conf directly to toggle Hyprland exec-once entries.".to_string())
}
