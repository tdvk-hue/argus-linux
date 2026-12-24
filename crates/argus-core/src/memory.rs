use crate::types::MemorySnapshot;
use std::fs;

pub fn sample_memory() -> MemorySnapshot {
    let text = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let mut mem_total = 0u64;
    let mut mem_free = 0u64;
    let mut mem_available = 0u64;
    let mut buffers = 0u64;
    let mut cached = 0u64;
    let mut sreclaimable = 0u64;
    let mut slab = 0u64;
    let mut shmem = 0u64;
    let mut swap_total = 0u64;
    let mut swap_free = 0u64;

    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else { continue };
        let val_kb = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        let val = val_kb * 1024;
        match key {
            "MemTotal:" => mem_total = val,
            "MemFree:" => mem_free = val,
            "MemAvailable:" => mem_available = val,
            "Buffers:" => buffers = val,
            "Cached:" => cached = val,
            "SReclaimable:" => sreclaimable = val,
            "Slab:" => slab = val,
            "Shmem:" => shmem = val,
            "SwapTotal:" => swap_total = val,
            "SwapFree:" => swap_free = val,
            _ => {}
        }
    }

    let available = if mem_available > 0 {
        mem_available
    } else {
        mem_free + buffers + cached
    };
    let used = mem_total.saturating_sub(available);
    let swap_used = swap_total.saturating_sub(swap_free);
    let (zram_orig, zram_compr, zram_mem_used) = read_zram_mm_stat();
    let usage_pct = if mem_total > 0 {
        (used as f64 / mem_total as f64 * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };

    MemorySnapshot {
        total_bytes: mem_total,
        used_bytes: used,
        available_bytes: available,
        cached_bytes: cached + sreclaimable,
        buffers_bytes: buffers,
        shared_bytes: shmem,
        slab_bytes: slab,
        swap_total_bytes: swap_total,
        swap_used_bytes: swap_used,
        zram_orig_bytes: zram_orig,
        zram_compr_bytes: zram_compr,
        zram_mem_used_bytes: zram_mem_used,
        usage_pct,
        pressure_some_avg10: read_memory_psi(),
    }
}

/// Reads `/sys/block/zram*/mm_stat`: `(orig_data_size, compr_data_size, mem_used_total)`.
fn read_zram_mm_stat() -> (u64, u64, u64) {
    let mut orig_sum = 0u64;
    let mut compr_sum = 0u64;
    let mut used_sum = 0u64;
    if let Ok(entries) = fs::read_dir("/sys/block") {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("zram") {
                if let Ok(stat) = fs::read_to_string(e.path().join("mm_stat")) {
                    let mut parts = stat.split_whitespace();
                    let orig = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
                    let compr = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
                    let used = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
                    orig_sum += orig;
                    compr_sum += compr;
                    used_sum += used;
                }
            }
        }
    }
    (orig_sum, compr_sum, used_sum)
}

fn read_memory_psi() -> Option<f64> {
    let text = fs::read_to_string("/proc/pressure/memory").ok()?;
    for line in text.lines() {
        if line.starts_with("some ") {
            for tok in line.split_whitespace() {
                if let Some(v) = tok.strip_prefix("avg10=") {
                    return v.parse::<f64>().ok();
                }
            }
        }
    }
    None
}
