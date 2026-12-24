use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Parsed live color palette from Omarchy's `~/.config/omarchy/current/theme/colors.toml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmarchyColors {
    pub theme_name: String,
    pub is_dark: bool,
    pub background: String,
    pub foreground: String,
    pub accent: String,
    pub red: String,
    pub green: String,
    pub yellow: String,
    pub blue: String,
    pub magenta: String,
    pub cyan: String,
    pub muted: String,
}

pub fn omarchy_theme_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("ARGUS_OMARCHY_THEME_DIR") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom);
        }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    PathBuf::from(home).join(".config/omarchy/current/theme")
}

pub fn is_omarchy_environment() -> bool {
    let dir = omarchy_theme_dir();
    if dir.exists() {
        return true;
    }
    let home = std::env::var("HOME").unwrap_or_default();
    PathBuf::from(&home).join(".local/share/omarchy").exists()
        || Path::new("/etc/omarchy-release").exists()
}

/// Content fingerprint of Omarchy's active theme (combines `theme.name` + `colors.toml` contents)
/// so directory swaps with identical mtimes are reliably detected and mid-swap partial files never flash.
pub fn omarchy_theme_fingerprint() -> Option<u64> {
    let dir = omarchy_theme_dir();
    let colors_text = fs::read_to_string(dir.join("colors.toml")).ok()?;
    if colors_text.trim().is_empty() {
        return None;
    }
    let name = read_omarchy_theme_name(&dir);
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in name.bytes().chain(colors_text.bytes()) {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    Some(hash)
}

fn read_omarchy_theme_name(dir: &Path) -> String {
    // Upstream Omarchy writes `~/.config/omarchy/current/theme.name` on theme switch!
    if let Some(parent) = dir.parent() {
        if let Ok(n) = fs::read_to_string(parent.join("theme.name")) {
            let trimmed = n.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    fs::read_link(dir)
        .ok()
        .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))
        .or_else(|| {
            dir.file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .filter(|s| s != "theme")
        })
        .unwrap_or_else(|| "Omarchy".to_string())
}

/// Reads `~/.config/omarchy/current/theme/colors.toml` (or `ARGUS_OMARCHY_THEME_DIR/colors.toml`).
/// Returns `None` if unreadable or incomplete so callers retain the last valid theme without flashing.
pub fn load_omarchy_colors() -> Option<OmarchyColors> {
    let dir = omarchy_theme_dir();
    let path = dir.join("colors.toml");
    let text = fs::read_to_string(&path).ok()?;
    if text.trim().is_empty() {
        return None;
    }
    let theme_name = read_omarchy_theme_name(&dir);
    parse_omarchy_toml_checked(&text, &theme_name)
}

/// Pure parser for Omarchy `colors.toml` supporting both flat Omarchy keys
/// (`accent = "#7aa2f7"`, `color0..color15`) and sectioned TOML (`[colors]`, `[colors.normal]`).
pub fn parse_omarchy_toml(text: &str, theme_name: &str) -> OmarchyColors {
    parse_omarchy_toml_checked(text, theme_name).unwrap_or_else(|| OmarchyColors {
        theme_name: theme_name.to_string(),
        is_dark: true,
        background: "#1a1b26".into(),
        foreground: "#c0caf5".into(),
        accent: "#7aa2f7".into(),
        red: "#f7768e".into(),
        green: "#9ece6a".into(),
        yellow: "#e0af68".into(),
        blue: "#7aa2f7".into(),
        magenta: "#bb9af7".into(),
        cyan: "#7dcfff".into(),
        muted: "#7c84a6".into(),
    })
}

pub fn parse_omarchy_toml_checked(text: &str, theme_name: &str) -> Option<OmarchyColors> {
    let mut kv = HashMap::new();
    let mut section = String::new();

    for raw in text.lines() {
        let stripped = strip_toml_comment_preserving_hex(raw);
        let line = stripped.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_lowercase();
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let k = k.trim().to_lowercase();
            let v = v.trim().trim_matches('"').trim_matches('\'').to_string();
            if !section.is_empty() {
                kv.insert(format!("{section}.{k}"), v.clone());
            }
            kv.entry(k).or_insert(v);
        }
    }

    if kv.is_empty() {
        return None;
    }

    let get_hex = |keys: &[&str], fallback: &str| -> String {
        for &k in keys {
            if let Some(v) = kv.get(k) {
                if let Some(valid) = validate_hex(v) {
                    return valid;
                }
            }
        }
        fallback.to_string()
    };

    let background = get_hex(&["background", "colors.background", "bg"], "#1a1b26");
    let foreground = get_hex(&["foreground", "colors.foreground", "fg"], "#c0caf5");
    let blue = get_hex(&["blue", "colors.normal.blue", "color4"], "#7aa2f7");
    let accent = get_hex(&["accent", "colors.accent"], &blue);
    let cyan = get_hex(&["cyan", "colors.normal.cyan", "color6"], "#7dcfff");
    let magenta = get_hex(&["magenta", "colors.normal.magenta", "color5"], "#bb9af7");
    let yellow = get_hex(&["yellow", "colors.normal.yellow", "color3"], "#e0af68");
    let green = get_hex(&["green", "colors.normal.green", "color2"], "#9ece6a");
    let red = get_hex(&["red", "colors.normal.red", "color1"], "#f7768e");
    let muted = get_hex(
        &["muted", "dark_foreground", "colors.bright.black", "color8"],
        "#7c84a6",
    );

    let is_dark = match kv.get("mode").map(|s| s.as_str()) {
        Some("light") => false,
        Some("dark") => true,
        _ => is_hex_dark(&background),
    };

    Some(OmarchyColors {
        theme_name: theme_name.to_string(),
        is_dark,
        background,
        foreground,
        accent,
        red,
        green,
        yellow,
        blue,
        magenta,
        cyan,
        muted,
    })
}

fn strip_toml_comment_preserving_hex(line: &str) -> String {
    let mut in_quote = false;
    let mut quote_char = '"';
    let mut out = String::with_capacity(line.len());
    for ch in line.chars() {
        if in_quote {
            if ch == quote_char {
                in_quote = false;
            }
            out.push(ch);
        } else if ch == '"' || ch == '\'' {
            in_quote = true;
            quote_char = ch;
            out.push(ch);
        } else if ch == '#' {
            break;
        } else {
            out.push(ch);
        }
    }
    out
}

/// Strictly validates 6-digit ASCII hex (`#rrggbb` or `rrggbb`) — never slices non-ASCII strings!
pub fn validate_hex(s: &str) -> Option<String> {
    let t = s.trim();
    let body = t.strip_prefix('#').unwrap_or(t);
    if body.is_ascii() && body.len() == 6 && body.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(format!("#{}", body.to_ascii_lowercase()))
    } else {
        None
    }
}

pub fn is_hex_dark(hex: &str) -> bool {
    let Some(valid) = validate_hex(hex) else {
        return true;
    };
    let h = &valid[1..];
    let r = u8::from_str_radix(&h[0..2], 16).unwrap_or(32) as f64;
    let g = u8::from_str_radix(&h[2..4], 16).unwrap_or(32) as f64;
    let b = u8::from_str_radix(&h[4..6], 16).unwrap_or(32) as f64;
    let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    luma < 140.0
}
