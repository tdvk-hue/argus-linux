/// Dynamic chart rate ceiling calculator (like Argus's `rate_scale.rs`),
/// choosing crisp human-readable ceilings like 1 MB/s, 10 MB/s, 50 MB/s, 100 MB/s, 500 MB/s, 1 GB/s.
const NICE_RATE_STEPS: &[f64] = &[
    100_000.0,         // 100 KB/s
    500_000.0,         // 500 KB/s
    1_048_576.0,       // 1 MB/s
    5_242_880.0,       // 5 MB/s
    10_485_760.0,      // 10 MB/s
    26_214_400.0,      // 25 MB/s
    52_428_800.0,      // 50 MB/s
    104_857_600.0,     // 100 MB/s
    262_144_000.0,     // 250 MB/s
    524_288_000.0,     // 500 MB/s
    1_073_741_824.0,   // 1 GB/s
    2_147_483_648.0,   // 2 GB/s
    5_368_709_120.0,   // 5 GB/s
    10_737_418_240.0,  // 10 GB/s
];

pub fn choose_rate_ceiling(peak_bps: f64, floor_bps: f64) -> f64 {
    let target = (peak_bps * 1.15).max(floor_bps);
    for &step in NICE_RATE_STEPS {
        if step >= target {
            return step;
        }
    }
    target
}
