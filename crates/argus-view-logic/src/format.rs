pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const TIB: f64 = 1024.0 * 1024.0 * 1024.0 * 1024.0;

    let b = bytes as f64;
    if b >= TIB {
        format!("{:.2} TiB", b / TIB)
    } else if b >= GIB {
        if b >= 100.0 * GIB {
            format!("{:.0} GiB", b / GIB)
        } else if b >= 10.0 * GIB {
            format!("{:.1} GiB", b / GIB)
        } else {
            format!("{:.2} GiB", b / GIB)
        }
    } else if b >= MIB {
        if b >= 100.0 * MIB {
            format!("{:.0} MiB", b / MIB)
        } else {
            format!("{:.1} MiB", b / MIB)
        }
    } else if b >= KIB {
        format!("{:.0} KiB", b / KIB)
    } else if bytes == 0 {
        "0".to_string()
    } else {
        format!("{bytes} B")
    }
}

pub fn format_rate(bps: f64) -> String {
    if bps < 1.0 {
        return "0".to_string();
    }
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    if bps >= GIB {
        format!("{:.2} GiB/s", bps / GIB)
    } else if bps >= MIB {
        if bps >= 100.0 * MIB {
            format!("{:.0} MiB/s", bps / MIB)
        } else {
            format!("{:.1} MiB/s", bps / MIB)
        }
    } else if bps >= KIB {
        format!("{:.0} KiB/s", bps / KIB)
    } else {
        format!("{:.0} B/s", bps)
    }
}

pub fn format_rate_nonzero(bps: f64) -> String {
    if bps < 1.0 {
        "0 B/s".to_string()
    } else {
        format_rate(bps)
    }
}

pub fn format_pct(pct: f64) -> String {
    if pct <= 0.04 {
        "0%".to_string()
    } else if pct < 10.0 {
        format!("{:.1}%", pct)
    } else {
        format!("{:.0}%", pct)
    }
}

pub fn format_temp(temp_c: f64, fahrenheit: bool) -> String {
    if fahrenheit {
        format!("{:.0} °F", temp_c * 9.0 / 5.0 + 32.0)
    } else {
        format!("{:.0} °C", temp_c)
    }
}

pub fn format_uptime(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3600;
    let mins = (secs % 3600) / 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    }
}

pub fn format_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}
