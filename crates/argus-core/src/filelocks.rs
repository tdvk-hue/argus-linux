use crate::actions::read_proc_start_ticks;
use crate::procfs::uid_to_username;
use crate::types::FileLockHit;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// Finds every accessible process holding verified kernel locks (`/proc/locks`),
/// open file descriptors, memory maps, or working directory on `target_path`.
/// Uses device+inode matching for regular files (catching hard links and avoiding deleted/recreated confusion).
pub fn find_file_locks(target_path: &str) -> Vec<FileLockHit> {
    let trimmed = target_path.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let canonical = fs::canonicalize(trimmed)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| trimmed.to_string());

    let meta = fs::metadata(&canonical).ok();
    let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
    let target_dev_ino = meta.as_ref().map(|m| (m.dev(), m.ino()));

    let dir_prefix = if canonical.ends_with('/') {
        canonical.clone()
    } else {
        format!("{canonical}/")
    };

    let kernel_locks = parse_proc_locks();
    let mut hits = Vec::new();
    let mut seen = HashSet::new();

    // 1. Verified kernel file locks (/proc/locks) matching exact (major, minor, inode)
    if let Some((dev, ino)) = target_dev_ino {
        let maj = libc::major(dev) as u32;
        let min = libc::minor(dev) as u32;
        if let Some(lock_holders) = kernel_locks.get(&(maj, min, ino)) {
            for (pid, lock_kind) in lock_holders {
                let pdir = Path::new("/proc").join(pid.to_string());
                let comm = fs::read_to_string(pdir.join("comm"))
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                let start_ticks = read_proc_start_ticks(*pid).unwrap_or(0);
                let user = read_proc_user(&pdir);
                if seen.insert((*pid, canonical.clone(), format!("lock:{lock_kind}"))) {
                    hits.push(FileLockHit {
                        pid: *pid,
                        start_ticks,
                        process_name: if comm.is_empty() {
                            format!("PID {pid}")
                        } else {
                            comm
                        },
                        user,
                        fd_label: "kernel lock".to_string(),
                        matched_path: canonical.clone(),
                        mode: format!("Kernel Lock ({lock_kind})"),
                        is_kernel_lock: true,
                    });
                }
            }
        }
    }

    let Ok(entries) = fs::read_dir("/proc") else {
        return hits;
    };

    for e in entries.flatten() {
        let fname = e.file_name();
        let Some(s) = fname.to_str() else { continue };
        let Ok(pid) = s.parse::<i32>() else { continue };
        let pdir = e.path();

        let mut comm_cache: Option<String> = None;
        let mut user_cache: Option<String> = None;
        let mut ticks_cache: Option<u64> = None;
        let get_meta = |comm_c: &mut Option<String>,
                        user_c: &mut Option<String>,
                        ticks_c: &mut Option<u64>| {
            let c = comm_c
                .get_or_insert_with(|| {
                    fs::read_to_string(pdir.join("comm"))
                        .unwrap_or_default()
                        .trim()
                        .to_string()
                })
                .clone();
            let u = user_c
                .get_or_insert_with(|| read_proc_user(&pdir))
                .clone();
            let t = *ticks_c.get_or_insert_with(|| read_proc_start_ticks(pid).unwrap_or(0));
            (c, u, t)
        };

        // 2. Working directory
        if let Ok(cwd) = fs::read_link(pdir.join("cwd")) {
            let cs = cwd.to_string_lossy().into_owned();
            if path_matches(&cs, &canonical, is_dir, &dir_prefix)
                && seen.insert((pid, cs.clone(), "cwd".to_string()))
            {
                let (comm, user, start_ticks) = get_meta(&mut comm_cache, &mut user_cache, &mut ticks_cache);
                hits.push(FileLockHit {
                    pid,
                    start_ticks,
                    process_name: comm,
                    user,
                    fd_label: "cwd".to_string(),
                    matched_path: cs,
                    mode: "Working Dir".to_string(),
                    is_kernel_lock: false,
                });
            }
        }

        // 3. Open file descriptors (checks exact (dev, ino) via stat on /proc/<pid>/fd/<n> for files!)
        if let Ok(fds) = fs::read_dir(pdir.join("fd")) {
            for fd in fds.flatten() {
                let fd_path = fd.path();
                let Ok(target) = fs::read_link(&fd_path) else {
                    continue;
                };
                let ts = target.to_string_lossy().into_owned();
                let matched = if !is_dir {
                    if let Some((t_dev, t_ino)) = target_dev_ino {
                        fs::metadata(&fd_path)
                            .map(|m| m.dev() == t_dev && m.ino() == t_ino)
                            .unwrap_or(false)
                    } else {
                        ts == canonical
                    }
                } else {
                    path_matches(&ts, &canonical, true, &dir_prefix)
                };
                if matched {
                    let fd_num = fd.file_name().to_string_lossy().into_owned();
                    if seen.insert((pid, ts.clone(), format!("fd:{fd_num}"))) {
                        let (comm, user, start_ticks) =
                            get_meta(&mut comm_cache, &mut user_cache, &mut ticks_cache);
                        hits.push(FileLockHit {
                            pid,
                            start_ticks,
                            process_name: comm,
                            user,
                            fd_label: format!("fd {fd_num}"),
                            matched_path: ts,
                            mode: "Open File".to_string(),
                            is_kernel_lock: false,
                        });
                    }
                }
            }
        }

        // 4. Memory-mapped files
        if let Ok(maps) = fs::read_to_string(pdir.join("maps")) {
            for line in maps.lines() {
                if let Some(pos) = line.find('/') {
                    let path_part = line[pos..].trim();
                    // Do not match "(deleted)" entries against a newly recreated file at the same path
                    if path_part.ends_with(" (deleted)") {
                        continue;
                    }
                    let matched = if !is_dir {
                        if let Some((t_dev, t_ino)) = target_dev_ino {
                            parse_maps_dev_ino(line) == Some((t_dev, t_ino))
                                || path_part == canonical
                        } else {
                            path_part == canonical
                        }
                    } else {
                        path_matches(path_part, &canonical, true, &dir_prefix)
                    };
                    if matched && seen.insert((pid, path_part.to_string(), "mmap".to_string())) {
                        let (comm, user, start_ticks) =
                            get_meta(&mut comm_cache, &mut user_cache, &mut ticks_cache);
                        hits.push(FileLockHit {
                            pid,
                            start_ticks,
                            process_name: comm,
                            user,
                            fd_label: "mmap".to_string(),
                            matched_path: path_part.to_string(),
                            mode: "Memory Map".to_string(),
                            is_kernel_lock: false,
                        });
                    }
                }
            }
        }
    }

    hits.sort_by(|a, b| {
        b.is_kernel_lock
            .cmp(&a.is_kernel_lock)
            .then_with(|| a.process_name.cmp(&b.process_name))
            .then_with(|| a.pid.cmp(&b.pid))
    });
    hits
}

fn path_matches(candidate: &str, canonical: &str, is_dir: bool, dir_prefix: &str) -> bool {
    if candidate.ends_with(" (deleted)") {
        return false;
    }
    if candidate == canonical {
        return true;
    }
    is_dir && candidate.starts_with(dir_prefix)
}

/// Parses `/proc/locks` into `(major, minor, inode) -> Vec<(pid, lock_kind)>`.
fn parse_proc_locks() -> HashMap<(u32, u32, u64), Vec<(i32, String)>> {
    let mut map: HashMap<(u32, u32, u64), Vec<(i32, String)>> = HashMap::new();
    let Ok(text) = fs::read_to_string("/proc/locks") else {
        return map;
    };
    for line in text.lines() {
        // Format: `1: FLOCK  ADVISORY  WRITE 12345 103:02:123456 0 EOF`
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 6 {
            continue;
        }
        let kind = cols[1].to_string();
        let Ok(pid) = cols[4].parse::<i32>() else {
            continue;
        };
        if pid <= 0 {
            continue;
        }
        let dev_ino_parts: Vec<&str> = cols[5].split(':').collect();
        if dev_ino_parts.len() != 3 {
            continue;
        }
        let Ok(maj) = u32::from_str_radix(dev_ino_parts[0], 16) else {
            continue;
        };
        let Ok(min) = u32::from_str_radix(dev_ino_parts[1], 16) else {
            continue;
        };
        let Ok(ino) = dev_ino_parts[2].parse::<u64>() else {
            continue;
        };
        map.entry((maj, min, ino)).or_default().push((pid, kind));
    }
    map
}

fn parse_maps_dev_ino(line: &str) -> Option<(u64, u64)> {
    let cols: Vec<&str> = line.split_whitespace().collect();
    if cols.len() < 5 {
        return None;
    }
    let (maj_s, min_s) = cols[3].split_once(':')?;
    let maj = u32::from_str_radix(maj_s, 16).ok()?;
    let min = u32::from_str_radix(min_s, 16).ok()?;
    let ino = cols[4].parse::<u64>().ok()?;
    if ino == 0 {
        return None;
    }
    Some((libc::makedev(maj, min), ino))
}

fn read_proc_user(pdir: &Path) -> String {
    let Ok(status) = fs::read_to_string(pdir.join("status")) else {
        return String::new();
    };
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            if let Some(uid) = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u32>().ok())
            {
                return uid_to_username(uid);
            }
        }
    }
    String::new()
}
