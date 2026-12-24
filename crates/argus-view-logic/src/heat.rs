/// Exact Argus heat-mapping intensity formulas from Argus's `resources/theme.json`:
/// `"heat": { "opacity": 0.34, "percent": { "minimum": 1, "full": 40 },
///            "memory": { "minimum": 209715200, "full": 2147483648 },
///            "rate": { "minimum": 1048576, "logScale": 2 } }`
pub const MAX_HEAT_OPACITY: f64 = 0.34;

pub fn percent_heat_alpha(pct: f64) -> f64 {
    if pct < 1.0 {
        return 0.0;
    }
    let t = ((pct - 1.0) / (40.0 - 1.0)).clamp(0.0, 1.0);
    t * MAX_HEAT_OPACITY
}

pub fn memory_heat_alpha(bytes: u64) -> f64 {
    const MIN: f64 = 209_715_200.0; // 200 MiB
    const FULL: f64 = 2_147_483_648.0; // 2 GiB
    let b = bytes as f64;
    if b < MIN {
        return 0.0;
    }
    let t = ((b - MIN) / (FULL - MIN)).clamp(0.0, 1.0);
    t * MAX_HEAT_OPACITY
}

pub fn rate_heat_alpha(bps: f64) -> f64 {
    const MIN: f64 = 1_048_576.0; // 1 MiB/s
    if bps < MIN {
        return 0.0;
    }
    let log_ratio = (bps / MIN).log10() / 2.0; // full around 100 MiB/s
    log_ratio.clamp(0.0, 1.0) * MAX_HEAT_OPACITY
}

/// Returns CSS rgba(...) background string for an Argus warm amber heat cell,
/// or None when the value is below the heat threshold.
pub fn heat_css_bg(alpha: f64, rgb: (u8, u8, u8)) -> Option<String> {
    if alpha <= 0.01 {
        return None;
    }
    Some(format!("rgba({}, {}, {}, {:.3})", rgb.0, rgb.1, rgb.2, alpha))
}
