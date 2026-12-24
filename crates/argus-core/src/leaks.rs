use crate::types::ProcId;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// Sustained memory-growth detector keyed by `(pid, start_ticks)` and elapsed real duration.
/// Flags a process when its RSS rises steadily by >= 64 MiB across at least `min_window` seconds.
pub struct LeakDetector {
    samples: HashMap<ProcId, Vec<(Instant, u64)>>,
    min_window: Duration,
}

impl LeakDetector {
    pub fn new() -> Self {
        Self::with_window(Duration::from_secs(60))
    }

    pub fn with_window(min_window: Duration) -> Self {
        Self {
            samples: HashMap::new(),
            min_window,
        }
    }

    pub fn update_at(&mut self, id: ProcId, rss_bytes: u64, now: Instant) -> bool {
        let hist = self.samples.entry(id).or_default();
        hist.push((now, rss_bytes));
        // Keep at most 3x window (capped at 120 samples)
        let keep_span = self.min_window.saturating_mul(3);
        while hist.len() > 120
            || (hist.len() > 2 && now.saturating_duration_since(hist[0].0) > keep_span)
        {
            hist.remove(0);
        }
        if hist.len() < 12 {
            return false;
        }
        let elapsed = now.saturating_duration_since(hist[0].0);
        if elapsed < self.min_window {
            return false;
        }
        let first = hist[0].1;
        let last = hist.last().map(|x| x.1).unwrap_or(0);
        let growth = last.saturating_sub(first);
        if growth < 64 * 1024 * 1024 {
            return false;
        }
        // Check 5 evenly spaced intervals across the window; at least 4 of 5 must increase
        let mut rising = 0usize;
        let steps = 5usize;
        let stride = (hist.len() - 1) / steps;
        if stride == 0 {
            return false;
        }
        for s in 1..=steps {
            let prev_idx = (s - 1) * stride;
            let cur_idx = (s * stride).min(hist.len() - 1);
            if hist[cur_idx].1 > hist[prev_idx].1 {
                rising += 1;
            }
        }
        rising >= 4
    }

    pub fn update(&mut self, id: ProcId, rss_bytes: u64) -> bool {
        self.update_at(id, rss_bytes, Instant::now())
    }

    pub fn retain_ids(&mut self, active: &HashSet<ProcId>) {
        self.samples.retain(|id, _| active.contains(id));
    }
}
