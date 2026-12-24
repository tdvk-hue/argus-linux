use crate::types::{HistoryRecord, HistoryTopProcess, SystemSnapshot};
use chrono::{TimeZone, Utc};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

pub fn history_base_dir() -> PathBuf {
    let base = std::env::var("XDG_DATA_HOME").unwrap_or_else(|_| {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        format!("{home}/.local/share")
    });
    PathBuf::from(base).join("argus-linux")
}

pub fn history_days_dir() -> PathBuf {
    history_base_dir().join("history")
}

pub fn legacy_history_file_path() -> PathBuf {
    history_base_dir().join("history.jsonl")
}

/// Holds an exclusive `flock` for the background history daemon so the GUI never double-writes!
pub struct DaemonLock {
    _file: File,
}

impl DaemonLock {
    pub fn try_acquire() -> Option<Self> {
        let dir = history_base_dir();
        let _ = fs::create_dir_all(&dir);
        set_dir_private(&dir);
        let lock_path = dir.join("daemon.lock");
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .mode(0o600)
            .open(lock_path)
            .ok()?;
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            Some(Self { _file: file })
        } else {
            None
        }
    }
}

pub fn is_daemon_recording() -> bool {
    let lock_path = history_base_dir().join("daemon.lock");
    let Ok(file) = OpenOptions::new().read(true).open(lock_path) else {
        return false;
    };
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) };
    if rc == 0 {
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
        false
    } else {
        true
    }
}

/// Acquires a non-blocking shared lock on `daemon.lock` held for the duration of a GUI write.
/// If the background daemon holds `LOCK_EX`, returns `None` immediately (zero TOCTOU race!).
fn try_gui_writer_guard() -> Option<OwnedFlockGuard> {
    let dir = history_base_dir();
    let _ = fs::create_dir_all(&dir);
    set_dir_private(&dir);
    let lock_path = dir.join("daemon.lock");
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(lock_path)
        .ok()?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) };
    if rc == 0 {
        Some(OwnedFlockGuard { file })
    } else {
        None
    }
}

struct OwnedFlockGuard {
    file: File,
}

impl Drop for OwnedFlockGuard {
    fn drop(&mut self) {
        unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_UN) };
    }
}

pub struct HistoryRecorder {
    days_dir: PathBuf,
    last_written_ts: i64,
    interval_secs: i64,
    retention_days: i64,
    is_daemon: bool,
}

impl HistoryRecorder {
    pub fn new(interval_secs: i64, retention_days: i64) -> Self {
        Self::with_mode(interval_secs, retention_days, false)
    }

    pub fn new_daemon(interval_secs: i64, retention_days: i64) -> Self {
        Self::with_mode(interval_secs, retention_days, true)
    }

    fn with_mode(interval_secs: i64, retention_days: i64, is_daemon: bool) -> Self {
        Self {
            days_dir: history_days_dir(),
            last_written_ts: 0,
            interval_secs: interval_secs.max(5),
            retention_days: retention_days.clamp(1, 90),
            is_daemon,
        }
    }

    pub fn maybe_record(&mut self, snap: &SystemSnapshot) {
        // Hold shared lock on daemon.lock across the entire write so GUI and daemon can NEVER race!
        let _gui_guard = if !self.is_daemon {
            match try_gui_writer_guard() {
                Some(g) => Some(g),
                None => return, // Background daemon owns LOCK_EX -> GUI stays read-only
            }
        } else {
            None
        };
        let now_s = snap.timestamp_ms / 1000;
        if now_s - self.last_written_ts < self.interval_secs {
            return;
        }
        self.last_written_ts = now_s;
        let rec = snapshot_to_record(snap);
        let _ = self.append(&rec);
    }

    /// Appends to today's rotating private `0600` daily file under an exclusive advisory `flock`.
    pub fn append(&self, rec: &HistoryRecord) -> std::io::Result<()> {
        fs::create_dir_all(&self.days_dir)?;
        set_dir_private(&history_base_dir());
        set_dir_private(&self.days_dir);

        let lock_file = OpenOptions::new()
            .create(true)
            .write(true)
            .mode(0o600)
            .open(self.days_dir.join(".write.lock"))?;
        let _guard = FlockGuard::lock_exclusive(&lock_file)?;

        let day = Utc
            .timestamp_opt(rec.ts, 0)
            .single()
            .unwrap_or_else(Utc::now)
            .format("%Y-%m-%d")
            .to_string();
        let file_path = self.days_dir.join(format!("{day}.jsonl"));

        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&file_path)?;
        let _ = fs::set_permissions(&file_path, fs::Permissions::from_mode(0o600));
        let line = serde_json::to_string(rec).unwrap_or_default();
        if !line.is_empty() {
            writeln!(f, "{line}")?;
            f.flush()?;
        }
        Ok(())
    }

    /// Safe retention pruning: ONLY removes whole daily files whose stem parses as a valid
    /// `YYYY-MM-DD` calendar date strictly older than `retention_days`.
    /// Never truncates or rewrites active, non-date, or unreadable files!
    pub fn prune_old(&self) {
        let cutoff_date = (Utc::now() - chrono::Duration::days(self.retention_days)).date_naive();
        let Ok(entries) = fs::read_dir(&self.days_dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("jsonl") {
                continue;
            }
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                if let Ok(file_date) = chrono::NaiveDate::parse_from_str(stem, "%Y-%m-%d") {
                    if file_date < cutoff_date {
                        let _ = fs::remove_file(&p);
                    }
                }
            }
        }
        // Harden permissions on legacy history file if present (never delete/overwrite it!)
        let legacy = legacy_history_file_path();
        if legacy.exists() {
            let _ = fs::set_permissions(&legacy, fs::Permissions::from_mode(0o600));
        }
    }
}

struct FlockGuard<'a> {
    file: &'a File,
}

impl<'a> FlockGuard<'a> {
    fn lock_exclusive(file: &'a File) -> std::io::Result<Self> {
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
        if rc == 0 {
            Ok(Self { file })
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
}

impl Drop for FlockGuard<'_> {
    fn drop(&mut self) {
        unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_UN) };
    }
}

fn set_dir_private(dir: &Path) {
    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
}

pub fn snapshot_to_record(snap: &SystemSnapshot) -> HistoryRecord {
    let mut sorted: Vec<_> = snap.processes.iter().collect();
    sorted.sort_by(|a, b| {
        b.cpu_pct
            .partial_cmp(&a.cpu_pct)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.mem_rss_bytes.cmp(&a.mem_rss_bytes))
    });
    let top_processes = sorted
        .into_iter()
        .take(8)
        .map(|p| HistoryTopProcess {
            name: p.display_name.clone(),
            pid: p.pid,
            cpu_pct: p.cpu_pct as f32,
            mem_bytes: p.mem_rss_bytes,
            gpu_pct: p.gpu_pct as f32,
        })
        .collect();

    let gpu_pct = snap
        .gpus
        .first()
        .and_then(|g| g.usage_pct.map(|v| v as f32));
    let gpu_temp_c = snap
        .gpus
        .first()
        .and_then(|g| g.temp_edge_c.map(|t| t as f32));

    HistoryRecord {
        ts: snap.timestamp_ms / 1000,
        cpu_pct: snap.cpu.usage_pct as f32,
        mem_pct: snap.memory.usage_pct as f32,
        disk_bps: snap.total_disk_read_bps + snap.total_disk_write_bps,
        net_bps: snap.total_net_rx_bps + snap.total_net_tx_bps,
        gpu_pct,
        cpu_temp_c: snap.cpu.temp_c.map(|t| t as f32),
        gpu_temp_c,
        top_processes,
    }
}

pub fn load_history_since(since_unix_ts: i64) -> Vec<HistoryRecord> {
    let mut out = Vec::new();
    let since_day = Utc
        .timestamp_opt(since_unix_ts, 0)
        .single()
        .unwrap_or_else(Utc::now)
        .format("%Y-%m-%d")
        .to_string();

    // 1. Read legacy single file if present (for seamless upgrade from v0.1)
    let legacy = legacy_history_file_path();
    if legacy.exists() {
        read_records_from_file(&legacy, since_unix_ts, &mut out);
    }

    // 2. Read only daily files whose YYYY-MM-DD >= since_day
    let dir = history_days_dir();
    if let Ok(entries) = fs::read_dir(dir) {
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension().and_then(|x| x.to_str()) == Some("jsonl")
                    && p.file_stem()
                        .and_then(|s| s.to_str())
                        .is_some_and(|stem| stem >= since_day.as_str())
            })
            .collect();
        files.sort();
        for f in files {
            read_records_from_file(&f, since_unix_ts, &mut out);
        }
    }

    out.sort_by_key(|r| r.ts);
    out.dedup_by_key(|r| r.ts);
    out
}

fn read_records_from_file(path: &Path, since_unix_ts: i64, out: &mut Vec<HistoryRecord>) {
    let Ok(file) = File::open(path) else {
        return;
    };
    let reader = BufReader::new(file);
    for line in reader.lines().map_while(Result::ok) {
        if let Ok(rec) = serde_json::from_str::<HistoryRecord>(&line) {
            if rec.ts >= since_unix_ts {
                out.push(rec);
            }
        }
    }
}

pub fn load_history_range_hours(hours: i64) -> Vec<HistoryRecord> {
    let now = Utc::now().timestamp();
    load_history_since(now - hours * 3600)
}

/// Multi-metric peak-preserving downsampler that emits ONLY real, unmodified recorded snapshots
/// (never synthesizes mixed-timestamp records!). Preserves peak CPU, peak Memory, and peak GPU
/// snapshots within each time bucket while staying within `max_points` and chronological order.
pub fn downsample_history(records: Vec<HistoryRecord>, max_points: usize) -> Vec<HistoryRecord> {
    if records.len() <= max_points || max_points < 3 {
        return records;
    }
    // Each bucket can emit up to 3 real distinct snapshots (CPU peak, Mem peak, GPU peak)
    let buckets = (max_points / 3).max(1);
    let bucket_size = (records.len() as f64 / buckets as f64).ceil() as usize;
    let mut out = Vec::with_capacity(max_points);

    for chunk in records.chunks(bucket_size.max(1)) {
        if chunk.is_empty() {
            continue;
        }
        let cpu_idx = chunk
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| {
                a.cpu_pct
                    .partial_cmp(&b.cpu_pct)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(i, _)| i);
        let mem_idx = chunk
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| {
                a.mem_pct
                    .partial_cmp(&b.mem_pct)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(i, _)| i);
        let gpu_idx = chunk
            .iter()
            .enumerate()
            .filter_map(|(i, r)| r.gpu_pct.map(|g| (i, g)))
            .max_by(|(_, a), (_, b)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(i, _)| i);

        let mut picked: Vec<usize> = [cpu_idx, mem_idx, gpu_idx].into_iter().flatten().collect();
        picked.sort_unstable();
        picked.dedup();
        for idx in picked {
            out.push(chunk[idx].clone());
        }
    }
    out
}
