use crate::theme::{Palette, ThemeMode};
use argus_core::actions::load_rules;
use argus_core::history::HistoryRecorder;
use argus_core::omarchy::omarchy_theme_fingerprint;
use argus_core::types::{
    ConnectionInfo, FileLockHit, HistoryRecord, ProcId, ProcessCategory, ProcessRule,
    SensorCategory, ServiceInfo, StartupItem, SystemSnapshot,
};
use argus_view_logic::rows::{ProcessRow, ProcessViewMode, SortColumn};
use argus_view_logic::treemap::TreemapRect;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

pub const SPARKLINE_LEN: usize = 120;

#[derive(Clone, Copy, Debug)]
pub struct ChartTimeWindow {
    pub cursor_ms: Option<f64>,
    pub window_ms: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct TimePoint {
    pub ts_ms: i64,
    pub val: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageId {
    Processes,
    Performance,
    Services,
    Startup,
    Connections,
    History,
    FileLocks,
    Settings,
    About,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PerfDevice {
    Cpu,
    Memory,
    Disk(String),
    Network(String),
    Gpu(String),
    Sensors,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreemapMetric {
    Memory,
    Cpu,
    Vram,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UserPrefs {
    pub theme_mode: ThemeMode,
    pub update_interval_ms: u64,
    pub fahrenheit: bool,
    pub show_kernel_time: bool,
    pub show_vitals_band: bool,
    pub show_inspector: bool,
    pub hide_system_procs: bool,
    pub show_tips: bool,
    pub history_retention_days: i64,
    pub favorites: Vec<String>,
}

impl Default for UserPrefs {
    fn default() -> Self {
        Self {
            theme_mode: ThemeMode::AutoOmarchy,
            update_interval_ms: 500,
            fahrenheit: false,
            show_kernel_time: true,
            show_vitals_band: true,
            show_inspector: true,
            hide_system_procs: false,
            show_tips: true,
            history_retention_days: 30,
            favorites: Vec::new(),
        }
    }
}

impl UserPrefs {
    fn path() -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        PathBuf::from(home).join(".config/argus-linux/prefs.json")
    }

    /// Loads preferences safely: if an existing file is unreadable/corrupted and `allow_writes`
    /// is true, preserves a `.bak` copy instead of silently overwriting user data.
    pub fn load(allow_writes: bool) -> Self {
        let p = Self::path();
        let Ok(raw) = fs::read_to_string(&p) else {
            return Self::default();
        };
        match serde_json::from_str(&raw) {
            Ok(prefs) => prefs,
            Err(_) => {
                if allow_writes {
                    let bak = p.with_extension("json.corrupt.bak");
                    let _ = fs::copy(&p, &bak);
                }
                Self::default()
            }
        }
    }

    pub fn save(&self) {
        let p = Self::path();
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let tmp = p.with_extension("json.tmp");
            if fs::write(&tmp, json).is_ok() {
                let _ = fs::rename(&tmp, &p);
            }
        }
    }
}

pub struct AppState {
    pub prefs: UserPrefs,
    pub palette: Palette,
    pub omarchy_fingerprint: Option<u64>,
    pub active_page: PageId,
    pub search_query: String,
    pub paused: bool,
    pub context_menu_open: bool,

    // Processes view state (keyed by ProcId = (pid, start_ticks) to prevent PID reuse bugs!)
    pub proc_view_mode: ProcessViewMode,
    pub sort_col: SortColumn,
    pub sort_desc: bool,
    pub only_favorites: bool,
    pub favorites: HashSet<String>,
    pub collapsed_sections: HashSet<ProcessCategory>,
    pub expanded_groups: HashSet<String>,
    pub collapsed_tree_pids: HashSet<i32>,
    pub selected_proc: Option<ProcId>,
    pub selected_procs: HashSet<ProcId>,
    pub treemap_metric: TreemapMetric,
    pub last_treemap_rects: Vec<TreemapRect>,

    // Anti-jitter sort stabilization (EMA smoothed sort scores + hover/cooldown sticky order!)
    pub smooth_cpu: HashMap<ProcId, f64>,
    pub smooth_disk_read: HashMap<ProcId, f64>,
    pub smooth_disk_write: HashMap<ProcId, f64>,
    pub smooth_gpu: HashMap<ProcId, f64>,
    pub proc_prev_order: HashMap<String, usize>,
    pub proc_last_reorder: Instant,
    pub proc_list_hovered: bool,
    pub proc_sort_sig: (ProcessViewMode, SortColumn, bool, String, bool, bool),
    pub displayed_rows: Vec<ProcessRow>,
    pub displayed_row_keys: Vec<String>,

    // Performance state
    pub perf_device: PerfDevice,
    pub cpu_per_core_view: bool,
    pub perf_hover_x: Option<f64>,
    pub history_hover_x: Option<f64>,

    // Real timestamped live ring buffers (NO fabricated initial zeros!)
    pub snapshot: SystemSnapshot,
    pub prev_sample_ts_ms: i64,
    pub last_sample_instant: Instant,
    pub animate_charts: bool,
    pub cpu_hist: VecDeque<TimePoint>,
    pub cpu_kern_hist: VecDeque<TimePoint>,
    pub core_hist: BTreeMap<usize, VecDeque<TimePoint>>,
    pub mem_hist: VecDeque<TimePoint>,
    pub disk_total_hist: VecDeque<TimePoint>,
    pub disk_read_hist: HashMap<String, VecDeque<TimePoint>>,
    pub disk_write_hist: HashMap<String, VecDeque<TimePoint>>,
    pub net_total_hist: VecDeque<TimePoint>,
    pub net_rx_hist: HashMap<String, VecDeque<TimePoint>>,
    pub net_tx_hist: HashMap<String, VecDeque<TimePoint>>,
    pub gpu_hist: HashMap<String, VecDeque<TimePoint>>,
    pub sensor_max_temp_hist: VecDeque<TimePoint>,
    pub proc_cpu_hist: HashMap<ProcId, VecDeque<TimePoint>>,

    // Sub-page data
    pub services_scope: String, // "user" | "system"
    pub services: Vec<ServiceInfo>,
    pub selected_service: Option<String>,
    pub selected_service_logs: String,
    pub startup_items: Vec<StartupItem>,
    pub startup_location_filter: String,
    pub connections: Vec<ConnectionInfo>,
    pub history_hours: i64,
    pub history_records: Vec<HistoryRecord>,
    pub history_selected_ts: Option<i64>,
    pub file_lock_target: String,
    pub file_lock_hits: Vec<FileLockHit>,
    pub file_lock_scanning: bool,
    pub rules: Vec<ProcessRule>,
    pub status_toast: Option<String>,

    // Recorder (only invoked when apply_side_effects == true!)
    pub recorder: HistoryRecorder,
}

impl AppState {
    pub fn new(initial: SystemSnapshot, allow_writes: bool) -> Self {
        let prefs = UserPrefs::load(allow_writes);
        let palette = Palette::resolve(prefs.theme_mode);
        let favorites: HashSet<String> = prefs.favorites.iter().cloned().collect();
        let rules = load_rules();
        let recorder = HistoryRecorder::new(15, prefs.history_retention_days);

        let mut st = Self {
            prefs,
            palette,
            omarchy_fingerprint: omarchy_theme_fingerprint(),
            active_page: PageId::Processes,
            search_query: String::new(),
            paused: false,
            context_menu_open: false,
            proc_view_mode: ProcessViewMode::Apps,
            sort_col: SortColumn::Cpu,
            sort_desc: true,
            only_favorites: false,
            favorites,
            collapsed_sections: HashSet::new(),
            expanded_groups: HashSet::new(),
            collapsed_tree_pids: HashSet::new(),
            selected_proc: None,
            selected_procs: HashSet::new(),
            treemap_metric: TreemapMetric::Memory,
            last_treemap_rects: Vec::new(),
            smooth_cpu: HashMap::new(),
            smooth_disk_read: HashMap::new(),
            smooth_disk_write: HashMap::new(),
            smooth_gpu: HashMap::new(),
            proc_prev_order: HashMap::new(),
            proc_last_reorder: Instant::now(),
            proc_list_hovered: false,
            proc_sort_sig: (
                ProcessViewMode::Apps,
                SortColumn::Cpu,
                true,
                String::new(),
                false,
                false,
            ),
            displayed_rows: Vec::new(),
            displayed_row_keys: Vec::new(),
            perf_device: PerfDevice::Cpu,
            cpu_per_core_view: true,
            perf_hover_x: None,
            history_hover_x: None,
            snapshot: initial.clone(),
            prev_sample_ts_ms: 0,
            last_sample_instant: Instant::now(),
            animate_charts: allow_writes,
            cpu_hist: VecDeque::with_capacity(SPARKLINE_LEN),
            cpu_kern_hist: VecDeque::with_capacity(SPARKLINE_LEN),
            core_hist: BTreeMap::new(),
            mem_hist: VecDeque::with_capacity(SPARKLINE_LEN),
            disk_total_hist: VecDeque::with_capacity(SPARKLINE_LEN),
            disk_read_hist: HashMap::new(),
            disk_write_hist: HashMap::new(),
            net_total_hist: VecDeque::with_capacity(SPARKLINE_LEN),
            net_rx_hist: HashMap::new(),
            net_tx_hist: HashMap::new(),
            gpu_hist: HashMap::new(),
            sensor_max_temp_hist: VecDeque::with_capacity(SPARKLINE_LEN),
            proc_cpu_hist: HashMap::new(),
            services_scope: "system".to_string(),
            services: Vec::new(),
            selected_service: None,
            selected_service_logs: String::new(),
            startup_items: Vec::new(),
            startup_location_filter: "All".to_string(),
            connections: Vec::new(),
            history_hours: 24,
            history_records: Vec::new(),
            history_selected_ts: None,
            file_lock_target: String::new(),
            file_lock_hits: Vec::new(),
            file_lock_scanning: false,
            rules,
            status_toast: None,
            recorder,
        };
        st.push_snapshot(initial, false);
        st
    }

    /// Ingests a new telemetry snapshot.
    /// `apply_side_effects` MUST be `false` during preview/QA rendering so screenshots NEVER write
    /// history or alter running process priorities!
    pub fn push_snapshot(&mut self, snap: SystemSnapshot, apply_side_effects: bool) {
        let ts = snap.timestamp_ms;
        push_pt(&mut self.cpu_hist, ts, snap.cpu.usage_pct);
        push_pt(&mut self.cpu_kern_hist, ts, snap.cpu.kernel_pct);

        for c in &snap.cpu.per_core {
            let ring = self
                .core_hist
                .entry(c.id)
                .or_insert_with(|| VecDeque::with_capacity(SPARKLINE_LEN));
            push_pt(ring, ts, c.usage_pct);
        }

        push_pt(&mut self.mem_hist, ts, snap.memory.usage_pct);
        push_pt(
            &mut self.disk_total_hist,
            ts,
            snap.total_disk_read_bps + snap.total_disk_write_bps,
        );
        for d in &snap.disks {
            let r = self
                .disk_read_hist
                .entry(d.name.clone())
                .or_insert_with(|| VecDeque::with_capacity(SPARKLINE_LEN));
            push_pt(r, ts, d.read_bps);
            let w = self
                .disk_write_hist
                .entry(d.name.clone())
                .or_insert_with(|| VecDeque::with_capacity(SPARKLINE_LEN));
            push_pt(w, ts, d.write_bps);
        }

        push_pt(
            &mut self.net_total_hist,
            ts,
            snap.total_net_rx_bps + snap.total_net_tx_bps,
        );
        for n in &snap.networks {
            let rx = self
                .net_rx_hist
                .entry(n.name.clone())
                .or_insert_with(|| VecDeque::with_capacity(SPARKLINE_LEN));
            push_pt(rx, ts, n.rx_bps);
            let tx = self
                .net_tx_hist
                .entry(n.name.clone())
                .or_insert_with(|| VecDeque::with_capacity(SPARKLINE_LEN));
            push_pt(tx, ts, n.tx_bps);
        }

        for g in &snap.gpus {
            if let Some(u) = g.usage_pct {
                let gh = self
                    .gpu_hist
                    .entry(g.id.clone())
                    .or_insert_with(|| VecDeque::with_capacity(SPARKLINE_LEN));
                push_pt(gh, ts, u);
            }
        }

        // Track real hottest temperature sensor for the Sensors & Fans rail sparkline!
        if let Some(max_t) = snap
            .sensors
            .iter()
            .filter(|s| s.category == SensorCategory::Temperature)
            .map(|s| s.value)
            .reduce(f64::max)
        {
            push_pt(&mut self.sensor_max_temp_hist, ts, max_t);
        }

        // Discard expired/reused process selections & update EMA-smoothed sort scores!
        let live_ids: HashSet<ProcId> = snap.processes.iter().map(|p| p.proc_id()).collect();
        self.selected_procs.retain(|id| live_ids.contains(id));
        if let Some(sel) = self.selected_proc {
            if !live_ids.contains(&sel) {
                self.selected_proc = self.selected_procs.iter().next().copied();
            }
        }
        self.proc_cpu_hist.retain(|id, _| live_ids.contains(id));
        self.smooth_cpu.retain(|id, _| live_ids.contains(id));
        self.smooth_disk_read.retain(|id, _| live_ids.contains(id));
        self.smooth_disk_write.retain(|id, _| live_ids.contains(id));
        self.smooth_gpu.retain(|id, _| live_ids.contains(id));

        const EMA_ALPHA: f64 = 0.28;
        for p in &snap.processes {
            let id = p.proc_id();
            update_ema(&mut self.smooth_cpu, id, p.cpu_pct, EMA_ALPHA);
            update_ema(&mut self.smooth_disk_read, id, p.disk_read_bps, EMA_ALPHA);
            update_ema(&mut self.smooth_disk_write, id, p.disk_write_bps, EMA_ALPHA);
            update_ema(&mut self.smooth_gpu, id, p.gpu_pct, EMA_ALPHA);
        }

        if let Some(sel) = self.selected_proc {
            if let Some(p) = snap.processes.iter().find(|p| p.proc_id() == sel) {
                let ph = self
                    .proc_cpu_hist
                    .entry(sel)
                    .or_insert_with(|| VecDeque::with_capacity(SPARKLINE_LEN));
                push_pt(ph, ts, p.cpu_pct);
            }
        }

        if apply_side_effects {
            self.recorder.maybe_record(&snap);
            if !self.rules.is_empty() {
                argus_core::actions::apply_rules(&self.rules, &snap.processes);
            }
        }
        if snap.timestamp_ms > self.snapshot.timestamp_ms {
            self.prev_sample_ts_ms = self.snapshot.timestamp_ms;
            self.last_sample_instant = Instant::now();
        }
        self.snapshot = snap;
    }

    /// Returns the continuous VSync-interpolated chart time window for 60+ FPS smooth scrolling.
    pub fn chart_time_window(&self) -> ChartTimeWindow {
        let interval = self.prefs.update_interval_ms.clamp(250, 10_000) as f64;
        let visible_slots = if interval <= 500.0 { 116.0 } else { 58.0 };
        let window_ms = visible_slots * interval;

        if !self.animate_charts {
            return ChartTimeWindow {
                cursor_ms: None,
                window_ms,
            };
        }
        let latest = self.snapshot.timestamp_ms as f64;
        if self.paused
            || self.prev_sample_ts_ms <= 0
            || self.prev_sample_ts_ms >= self.snapshot.timestamp_ms
        {
            return ChartTimeWindow {
                cursor_ms: Some(latest),
                window_ms,
            };
        }
        let prev = self.prev_sample_ts_ms as f64;
        let span = (latest - prev).clamp(120.0, 10_000.0);
        let elapsed_ms = self.last_sample_instant.elapsed().as_secs_f64() * 1000.0;
        let t = (elapsed_ms / span).clamp(0.0, 1.0);
        ChartTimeWindow {
            cursor_ms: Some(prev + span * t),
            window_ms,
        }
    }

    pub fn toggle_favorite(&mut self, key: &str) {
        let k = key.to_lowercase();
        if !self.favorites.remove(&k) {
            self.favorites.insert(k);
        }
        self.prefs.favorites = self.favorites.iter().cloned().collect();
        self.prefs.save();
    }
}

fn update_ema(map: &mut HashMap<ProcId, f64>, id: ProcId, sample: f64, alpha: f64) {
    map.entry(id)
        .and_modify(|v| *v = alpha * sample + (1.0 - alpha) * (*v))
        .or_insert(sample);
}

fn push_pt(ring: &mut VecDeque<TimePoint>, ts_ms: i64, val: f64) {
    if ring.len() >= SPARKLINE_LEN {
        ring.pop_front();
    }
    ring.push_back(TimePoint { ts_ms, val });
}

pub fn points_vec(ring: &VecDeque<TimePoint>) -> Vec<TimePoint> {
    ring.iter().copied().collect()
}

pub fn vals_vec(ring: &VecDeque<TimePoint>) -> Vec<f64> {
    ring.iter().map(|p| p.val).collect()
}

pub fn span_label(pts: &[TimePoint]) -> String {
    if pts.len() < 2 {
        return "Live".to_string();
    }
    let dt_s = ((pts.last().unwrap().ts_ms - pts.first().unwrap().ts_ms).max(1000) / 1000) as u64;
    if dt_s < 120 {
        format!("{dt_s} seconds")
    } else {
        format!("{:.1} minutes", dt_s as f64 / 60.0)
    }
}
