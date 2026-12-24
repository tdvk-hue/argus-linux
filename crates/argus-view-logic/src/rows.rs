use argus_core::types::{ProcId, ProcessCategory, ProcessInfo};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessViewMode {
    Apps,
    Tree,
    List,
    Distribution,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortColumn {
    Name,
    Pid,
    Cpu,
    Memory,
    DiskRead,
    DiskWrite,
    Gpu,
}

#[derive(Clone, Debug)]
pub enum ProcessRow {
    SectionHeader {
        category: ProcessCategory,
        title: String,
        count: usize,
        expanded: bool,
        cpu_pct: f64,
        mem_bytes: u64,
        disk_read_bps: f64,
        disk_write_bps: f64,
        gpu_pct: f64,
    },
    AppGroup {
        key: String,
        name: String,
        subtitle: String,
        icon_name: Option<String>,
        child_count: usize,
        expanded: bool,
        lead_proc: ProcId,
        member_ids: Vec<ProcId>,
        cpu_pct: f64,
        mem_bytes: u64,
        disk_read_bps: f64,
        disk_write_bps: f64,
        gpu_pct: f64,
        badges: Vec<String>,
        is_favorite: bool,
    },
    Process {
        info: ProcessInfo,
        depth: usize,
        has_children: bool,
        expanded: bool,
        is_favorite: bool,
    },
}

/// Optional anti-jitter sorting context: combines EMA-smoothed dynamic metrics, deadzone floors,
/// hysteresis swap margins, and hover/cooldown order freezing so apps don't jump around constantly.
pub struct SortStability<'a> {
    pub smoothed_cpu: &'a HashMap<ProcId, f64>,
    pub smoothed_disk_read: &'a HashMap<ProcId, f64>,
    pub smoothed_disk_write: &'a HashMap<ProcId, f64>,
    pub smoothed_gpu: &'a HashMap<ProcId, f64>,
    pub prev_order: &'a HashMap<String, usize>,
    pub freeze_order: bool,
}

pub struct RowBuildOptions<'a> {
    pub mode: ProcessViewMode,
    pub sort_col: SortColumn,
    pub sort_desc: bool,
    pub query: &'a str,
    pub hide_system: bool,
    pub only_favorites: bool,
    pub favorites: &'a HashSet<String>,
    pub collapsed_sections: &'a HashSet<ProcessCategory>,
    pub expanded_groups: &'a HashSet<String>,
    pub collapsed_tree_pids: &'a HashSet<i32>,
    pub stability: Option<SortStability<'a>>,
}

/// Stable identity key for a displayed process row, used for sticky anti-jitter ordering.
/// In `Apps` mode, top-level 1-process rows share the same `grp:` key as multi-process groups so
/// an app spawning or closing a helper process never changes identity or jumps!
pub fn row_stable_key(row: &ProcessRow, mode: ProcessViewMode) -> String {
    match row {
        ProcessRow::SectionHeader { category, .. } => format!("sec:{category:?}"),
        ProcessRow::AppGroup { key, .. } => format!("grp:{key}"),
        ProcessRow::Process { info, depth, .. } => {
            if mode == ProcessViewMode::Apps && *depth == 0 {
                format!("grp:{:?}:{}", info.category, info.app_group.to_lowercase())
            } else {
                format!("proc:{}:{}", info.pid, info.start_time_ticks)
            }
        }
    }
}

/// Returns the primary `ProcId` represented by a selectable row (`None` for section headers).
pub fn row_select_id(row: &ProcessRow) -> Option<ProcId> {
    match row {
        ProcessRow::SectionHeader { .. } => None,
        ProcessRow::AppGroup { lead_proc, .. } => Some(*lead_proc),
        ProcessRow::Process { info, .. } => Some(info.proc_id()),
    }
}

/// Finds the displayed row index matching `target` (checking `lead_proc` and `member_ids` on groups).
pub fn find_selected_row_index(rows: &[ProcessRow], target: ProcId) -> Option<usize> {
    // Prefer exact primary match first (important when an AppGroup is expanded and a child is selected!)
    if let Some(idx) = rows.iter().position(|r| match r {
        ProcessRow::Process { info, .. } => info.proc_id() == target,
        ProcessRow::AppGroup { lead_proc, expanded, .. } if !*expanded => *lead_proc == target,
        _ => false,
    }) {
        return Some(idx);
    }
    rows.iter().position(|r| match r {
        ProcessRow::AppGroup {
            lead_proc,
            member_ids,
            ..
        } => *lead_proc == target || member_ids.contains(&target),
        ProcessRow::Process { info, .. } => info.proc_id() == target,
        ProcessRow::SectionHeader { .. } => false,
    })
}

/// Moves selection up (`delta < 0`) or down (`delta > 0`) starting strictly from `current`,
/// skipping section headers and clamping cleanly to the first/last selectable row.
pub fn step_selection(
    rows: &[ProcessRow],
    current: Option<ProcId>,
    delta: isize,
) -> Option<(usize, ProcId)> {
    let selectable: Vec<(usize, ProcId)> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, r)| row_select_id(r).map(|id| (i, id)))
        .collect();
    if selectable.is_empty() {
        return None;
    }
    let cur_pos = current
        .and_then(|id| find_selected_row_index(rows, id))
        .and_then(|row_idx| selectable.iter().position(|(i, _)| *i == row_idx));

    let next_pos = match cur_pos {
        Some(pos) => {
            let target = pos as isize + delta;
            target.clamp(0, (selectable.len() - 1) as isize) as usize
        }
        None => {
            if delta < 0 {
                selectable.len() - 1
            } else {
                0
            }
        }
    };
    Some(selectable[next_pos])
}

pub fn build_process_rows(procs: &[ProcessInfo], opts: &RowBuildOptions<'_>) -> Vec<ProcessRow> {
    let q = opts.query.trim().to_lowercase();
    let filtered: Vec<&ProcessInfo> = procs
        .iter()
        .filter(|p| {
            if opts.hide_system && p.category == ProcessCategory::System {
                return false;
            }
            if opts.only_favorites
                && !opts.favorites.contains(&p.app_group.to_lowercase())
                && !opts.favorites.contains(&p.name.to_lowercase())
            {
                return false;
            }
            if !q.is_empty() {
                let hit = p.display_name.to_lowercase().contains(&q)
                    || p.name.to_lowercase().contains(&q)
                    || p.cmdline.to_lowercase().contains(&q)
                    || p.exe_path.to_lowercase().contains(&q)
                    || p.cgroup_unit.to_lowercase().contains(&q)
                    || p.pid.to_string().contains(&q);
                if !hit {
                    return false;
                }
            }
            true
        })
        .collect();

    match opts.mode {
        ProcessViewMode::Apps => build_apps_rows(&filtered, opts),
        ProcessViewMode::Tree => build_tree_rows(&filtered, opts),
        ProcessViewMode::List | ProcessViewMode::Distribution => build_flat_rows(&filtered, opts),
    }
}

fn build_apps_rows(filtered: &[&ProcessInfo], opts: &RowBuildOptions<'_>) -> Vec<ProcessRow> {
    let mut rows = Vec::new();
    let sections = [
        (ProcessCategory::App, "Apps"),
        (ProcessCategory::Background, "Background processes"),
        (ProcessCategory::System, "System processes"),
    ];

    for (cat, title) in sections {
        let cat_procs: Vec<&ProcessInfo> = filtered
            .iter()
            .copied()
            .filter(|p| p.category == cat)
            .collect();
        if cat_procs.is_empty() {
            continue;
        }

        let mut groups: HashMap<String, Vec<&ProcessInfo>> = HashMap::new();
        for p in &cat_procs {
            let gkey = format!("{:?}:{}", cat, p.app_group.to_lowercase());
            groups.entry(gkey).or_default().push(*p);
        }

        let sec_cpu: f64 = cat_procs.iter().map(|p| p.cpu_pct).sum();
        let sec_mem: u64 = cat_procs.iter().map(|p| p.mem_rss_bytes).sum();
        let sec_dr: f64 = cat_procs.iter().map(|p| p.disk_read_bps).sum();
        let sec_dw: f64 = cat_procs.iter().map(|p| p.disk_write_bps).sum();
        let sec_gpu: f64 = cat_procs.iter().map(|p| p.gpu_pct).sum();
        let expanded = !opts.collapsed_sections.contains(&cat);

        rows.push(ProcessRow::SectionHeader {
            category: cat,
            title: title.to_string(),
            count: groups.len(),
            expanded,
            cpu_pct: sec_cpu,
            mem_bytes: sec_mem,
            disk_read_bps: sec_dr,
            disk_write_bps: sec_dw,
            gpu_pct: sec_gpu,
        });

        if !expanded {
            continue;
        }

        // Pre-sort each group's members deterministically, then apply calm anti-jitter group sorting!
        let mut group_vec: Vec<(String, Vec<&ProcessInfo>)> = groups
            .into_iter()
            .map(|(k, mut members)| {
                sort_procs_smart(&mut members, opts);
                (k, members)
            })
            .collect();
        sort_groups_smart(&mut group_vec, opts);

        for (gkey, members) in group_vec {
            let is_fav = members.iter().any(|p| {
                opts.favorites.contains(&p.app_group.to_lowercase())
                    || opts.favorites.contains(&p.name.to_lowercase())
            });

            if members.len() == 1 {
                rows.push(ProcessRow::Process {
                    info: members[0].clone(),
                    depth: 0,
                    has_children: false,
                    expanded: false,
                    is_favorite: is_fav,
                });
            } else {
                // Pick the logical main/root process of the group (lowest PID / parent inside group),
                // NOT whichever child happens to top the current sort column!
                let member_pids: HashSet<i32> = members.iter().map(|p| p.pid).collect();
                let lead = members
                    .iter()
                    .copied()
                    .filter(|p| !member_pids.contains(&p.ppid))
                    .min_by_key(|p| (p.start_time_ticks, p.pid))
                    .unwrap_or_else(|| {
                        members
                            .iter()
                            .copied()
                            .min_by_key(|p| (p.start_time_ticks, p.pid))
                            .unwrap_or(members[0])
                    });

                let g_expanded = opts.expanded_groups.contains(&gkey);
                let mut badges = Vec::new();
                for m in &members {
                    for b in &m.badges {
                        if !badges.contains(b) && badges.len() < 3 {
                            badges.push(b.clone());
                        }
                    }
                }
                let member_ids: Vec<ProcId> = members.iter().map(|m| m.proc_id()).collect();

                rows.push(ProcessRow::AppGroup {
                    key: gkey.clone(),
                    name: lead.display_name.clone(),
                    subtitle: lead.name.clone(),
                    icon_name: lead.icon_name.clone(),
                    child_count: members.len(),
                    expanded: g_expanded,
                    lead_proc: lead.proc_id(),
                    member_ids,
                    cpu_pct: members.iter().map(|p| p.cpu_pct).sum(),
                    mem_bytes: members.iter().map(|p| p.mem_rss_bytes).sum(),
                    disk_read_bps: members.iter().map(|p| p.disk_read_bps).sum(),
                    disk_write_bps: members.iter().map(|p| p.disk_write_bps).sum(),
                    gpu_pct: members.iter().map(|p| p.gpu_pct).sum(),
                    badges,
                    is_favorite: is_fav,
                });
                if g_expanded {
                    for m in members {
                        rows.push(ProcessRow::Process {
                            info: m.clone(),
                            depth: 1,
                            has_children: false,
                            expanded: false,
                            is_favorite: is_fav,
                        });
                    }
                }
            }
        }
    }

    rows
}

fn build_tree_rows(filtered: &[&ProcessInfo], opts: &RowBuildOptions<'_>) -> Vec<ProcessRow> {
    let pid_set: HashSet<i32> = filtered.iter().map(|p| p.pid).collect();
    let mut children: HashMap<i32, Vec<&ProcessInfo>> = HashMap::new();
    let mut roots: Vec<&ProcessInfo> = Vec::new();

    for &p in filtered {
        if p.ppid != p.pid && pid_set.contains(&p.ppid) {
            children.entry(p.ppid).or_default().push(p);
        } else {
            roots.push(p);
        }
    }

    sort_procs_smart(&mut roots, opts);
    for list in children.values_mut() {
        sort_procs_smart(list, opts);
    }

    let mut out = Vec::with_capacity(filtered.len());
    let mut visited = HashSet::new();

    fn walk(
        p: &ProcessInfo,
        depth: usize,
        children: &HashMap<i32, Vec<&ProcessInfo>>,
        opts: &RowBuildOptions<'_>,
        visited: &mut HashSet<i32>,
        out: &mut Vec<ProcessRow>,
    ) {
        if !visited.insert(p.pid) {
            return;
        }
        let kids = children.get(&p.pid);
        let has_children = kids.is_some_and(|v| !v.is_empty());
        let expanded = !opts.collapsed_tree_pids.contains(&p.pid);
        let is_fav = opts.favorites.contains(&p.app_group.to_lowercase())
            || opts.favorites.contains(&p.name.to_lowercase());
        // Clamp visual indentation at 10 levels while preserving EVERY descendant!
        out.push(ProcessRow::Process {
            info: p.clone(),
            depth: depth.min(10),
            has_children,
            expanded,
            is_favorite: is_fav,
        });
        if has_children && expanded {
            if let Some(list) = kids {
                for &k in list {
                    walk(k, depth + 1, children, opts, visited, out);
                }
            }
        }
    }

    for r in roots {
        walk(r, 0, &children, opts, &mut visited, &mut out);
    }
    out
}

fn build_flat_rows(filtered: &[&ProcessInfo], opts: &RowBuildOptions<'_>) -> Vec<ProcessRow> {
    let mut list = filtered.to_vec();
    sort_procs_smart(&mut list, opts);
    list.into_iter()
        .map(|p| {
            let is_fav = opts.favorites.contains(&p.app_group.to_lowercase())
                || opts.favorites.contains(&p.name.to_lowercase());
            ProcessRow::Process {
                info: p.clone(),
                depth: 0,
                has_children: false,
                expanded: false,
                is_favorite: is_fav,
            }
        })
        .collect()
}

fn compare_procs(a: &ProcessInfo, b: &ProcessInfo, col: SortColumn, desc: bool) -> std::cmp::Ordering {
    let ord = match col {
        SortColumn::Name => a
            .display_name
            .to_lowercase()
            .cmp(&b.display_name.to_lowercase()),
        SortColumn::Pid => a.pid.cmp(&b.pid),
        SortColumn::Cpu => a
            .cpu_pct
            .partial_cmp(&b.cpu_pct)
            .unwrap_or(std::cmp::Ordering::Equal),
        SortColumn::Memory => a.mem_rss_bytes.cmp(&b.mem_rss_bytes),
        SortColumn::DiskRead => a
            .disk_read_bps
            .partial_cmp(&b.disk_read_bps)
            .unwrap_or(std::cmp::Ordering::Equal),
        SortColumn::DiskWrite => a
            .disk_write_bps
            .partial_cmp(&b.disk_write_bps)
            .unwrap_or(std::cmp::Ordering::Equal),
        SortColumn::Gpu => a
            .gpu_pct
            .partial_cmp(&b.gpu_pct)
            .unwrap_or(std::cmp::Ordering::Equal),
    };
    let ord = if desc { ord.reverse() } else { ord };
    // Deterministic tie-breaker: memory desc (when sorting by CPU), then lowercase name, then PID!
    ord.then_with(|| b.mem_rss_bytes.cmp(&a.mem_rss_bytes))
        .then_with(|| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()))
        .then_with(|| a.pid.cmp(&b.pid))
}

fn compare_groups(
    ka: &str,
    a: &[&ProcessInfo],
    kb: &str,
    b: &[&ProcessInfo],
    col: SortColumn,
    desc: bool,
) -> std::cmp::Ordering {
    let ord = match col {
        SortColumn::Name => a[0]
            .display_name
            .to_lowercase()
            .cmp(&b[0].display_name.to_lowercase()),
        SortColumn::Pid => a
            .iter()
            .map(|p| p.pid)
            .min()
            .cmp(&b.iter().map(|p| p.pid).min()),
        SortColumn::Cpu => {
            let sa: f64 = a.iter().map(|p| p.cpu_pct).sum();
            let sb: f64 = b.iter().map(|p| p.cpu_pct).sum();
            sa.partial_cmp(&sb).unwrap_or(std::cmp::Ordering::Equal)
        }
        SortColumn::Memory => {
            let sa: u64 = a.iter().map(|p| p.mem_rss_bytes).sum();
            let sb: u64 = b.iter().map(|p| p.mem_rss_bytes).sum();
            sa.cmp(&sb)
        }
        SortColumn::DiskRead => {
            let sa: f64 = a.iter().map(|p| p.disk_read_bps).sum();
            let sb: f64 = b.iter().map(|p| p.disk_read_bps).sum();
            sa.partial_cmp(&sb).unwrap_or(std::cmp::Ordering::Equal)
        }
        SortColumn::DiskWrite => {
            let sa: f64 = a.iter().map(|p| p.disk_write_bps).sum();
            let sb: f64 = b.iter().map(|p| p.disk_write_bps).sum();
            sa.partial_cmp(&sb).unwrap_or(std::cmp::Ordering::Equal)
        }
        SortColumn::Gpu => {
            let sa: f64 = a.iter().map(|p| p.gpu_pct).sum();
            let sb: f64 = b.iter().map(|p| p.gpu_pct).sum();
            sa.partial_cmp(&sb).unwrap_or(std::cmp::Ordering::Equal)
        }
    };
    let ord = if desc { ord.reverse() } else { ord };
    // Stable deterministic tie-breaker so idle rows NEVER reorder randomly!
    let mem_a: u64 = a.iter().map(|p| p.mem_rss_bytes).sum();
    let mem_b: u64 = b.iter().map(|p| p.mem_rss_bytes).sum();
    ord.then_with(|| mem_b.cmp(&mem_a))
        .then_with(|| ka.cmp(kb))
}

fn proc_key(p: &ProcessInfo) -> String {
    format!("proc:{}:{}", p.pid, p.start_time_ticks)
}

fn group_row_key(gkey: &str, _members: &[&ProcessInfo]) -> String {
    format!("grp:{gkey}")
}

fn effective_proc_metric(p: &ProcessInfo, col: SortColumn, stab: Option<&SortStability<'_>>) -> f64 {
    let id = p.proc_id();
    match col {
        SortColumn::Cpu => {
            let v = stab
                .and_then(|s| s.smoothed_cpu.get(&id).copied())
                .unwrap_or(p.cpu_pct);
            if v < 1.0 { 0.0 } else { v }
        }
        SortColumn::DiskRead => {
            let v = stab
                .and_then(|s| s.smoothed_disk_read.get(&id).copied())
                .unwrap_or(p.disk_read_bps);
            if v < 262_144.0 { 0.0 } else { v }
        }
        SortColumn::DiskWrite => {
            let v = stab
                .and_then(|s| s.smoothed_disk_write.get(&id).copied())
                .unwrap_or(p.disk_write_bps);
            if v < 262_144.0 { 0.0 } else { v }
        }
        SortColumn::Gpu => {
            let v = stab
                .and_then(|s| s.smoothed_gpu.get(&id).copied())
                .unwrap_or(p.gpu_pct);
            if v < 1.5 { 0.0 } else { v }
        }
        SortColumn::Memory => p.mem_rss_bytes as f64,
        SortColumn::Name | SortColumn::Pid => 0.0,
    }
}

fn effective_group_metric(
    members: &[&ProcessInfo],
    col: SortColumn,
    stab: Option<&SortStability<'_>>,
) -> f64 {
    match col {
        SortColumn::Cpu => {
            let sum: f64 = members
                .iter()
                .map(|p| {
                    stab.and_then(|s| s.smoothed_cpu.get(&p.proc_id()).copied())
                        .unwrap_or(p.cpu_pct)
                })
                .sum();
            if sum < 1.5 { 0.0 } else { sum }
        }
        SortColumn::DiskRead => {
            let sum: f64 = members
                .iter()
                .map(|p| {
                    stab.and_then(|s| s.smoothed_disk_read.get(&p.proc_id()).copied())
                        .unwrap_or(p.disk_read_bps)
                })
                .sum();
            if sum < 262_144.0 { 0.0 } else { sum }
        }
        SortColumn::DiskWrite => {
            let sum: f64 = members
                .iter()
                .map(|p| {
                    stab.and_then(|s| s.smoothed_disk_write.get(&p.proc_id()).copied())
                        .unwrap_or(p.disk_write_bps)
                })
                .sum();
            if sum < 262_144.0 { 0.0 } else { sum }
        }
        SortColumn::Gpu => {
            let sum: f64 = members
                .iter()
                .map(|p| {
                    stab.and_then(|s| s.smoothed_gpu.get(&p.proc_id()).copied())
                        .unwrap_or(p.gpu_pct)
                })
                .sum();
            if sum < 1.5 { 0.0 } else { sum }
        }
        SortColumn::Memory => members.iter().map(|p| p.mem_rss_bytes).sum::<u64>() as f64,
        SortColumn::Name | SortColumn::Pid => 0.0,
    }
}

fn hysteresis_margins(col: SortColumn) -> (f64, f64) {
    match col {
        SortColumn::Cpu | SortColumn::Gpu => (1.5, 0.15),
        SortColumn::DiskRead | SortColumn::DiskWrite => (524_288.0, 0.20),
        SortColumn::Memory => (33_554_432.0, 0.05), // 32 MiB & 5%
        SortColumn::Name | SortColumn::Pid => (0.0, 0.0),
    }
}

/// Calmly stabilizes descending dynamic lists (CPU / Memory / Disk / GPU):
/// - If `freeze_order` is true (mouse hovering or within reorder cooldown), preserves `prev_order` exactly.
/// - Otherwise, active items rise above idle items, idle items stay anchored by Memory/Name, and
///   two previously ordered active items only swap when the challenger beats the incumbent by both
///   absolute and relative hysteresis margins!
fn stabilize_by_score<T, FKey, FScore, FTie>(
    items: &mut Vec<T>,
    col: SortColumn,
    desc: bool,
    stab: Option<&SortStability<'_>>,
    key_fn: FKey,
    score_fn: FScore,
    tie_fn: FTie,
) where
    FKey: Fn(&T) -> String,
    FScore: Fn(&T) -> f64,
    FTie: Fn(&T, &T) -> std::cmp::Ordering,
{
    let Some(stab) = stab else {
        items.sort_by(|a, b| {
            let sa = score_fn(a);
            let sb = score_fn(b);
            let ord = sa.partial_cmp(&sb).unwrap_or(std::cmp::Ordering::Equal);
            let ord = if desc { ord.reverse() } else { ord };
            ord.then_with(|| tie_fn(a, b))
        });
        return;
    };

    // Frozen order (mouse hover or inside 2s reorder cooldown): keep existing ranks pinned in place!
    if stab.freeze_order && !stab.prev_order.is_empty() {
        items.sort_by(|a, b| {
            let ra = stab.prev_order.get(&key_fn(a));
            let rb = stab.prev_order.get(&key_fn(b));
            match (ra, rb) {
                (Some(pa), Some(pb)) => pa.cmp(pb),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => {
                    let ord = score_fn(a)
                        .partial_cmp(&score_fn(b))
                        .unwrap_or(std::cmp::Ordering::Equal);
                    let ord = if desc { ord.reverse() } else { ord };
                    ord.then_with(|| tie_fn(a, b))
                }
            }
        });
        return;
    }

    if !desc || matches!(col, SortColumn::Name | SortColumn::Pid) {
        items.sort_by(|a, b| {
            let ord = score_fn(a)
                .partial_cmp(&score_fn(b))
                .unwrap_or(std::cmp::Ordering::Equal);
            let ord = if desc { ord.reverse() } else { ord };
            ord.then_with(|| tie_fn(a, b))
        });
        return;
    }

    let (abs_margin, rel_margin) = hysteresis_margins(col);

    // Split active vs idle (for Memory, all non-zero rows are active)
    let mut active = Vec::new();
    let mut idle = Vec::new();
    for it in items.drain(..) {
        if score_fn(&it) > 0.0 {
            active.push(it);
        } else {
            idle.push(it);
        }
    }

    // Idle tier: calm deterministic order (Memory desc -> Name -> PID), NEVER jittered by micro-CPU blips!
    idle.sort_by(&tie_fn);

    // Active tier: start with previously ranked items in their prior order (so close ties stay put),
    // then bubble-promote only when a challenger clearly clears the hysteresis margin!
    let mut known_active = Vec::new();
    let mut new_active = Vec::new();
    for it in active {
        if stab.prev_order.contains_key(&key_fn(&it)) {
            known_active.push(it);
        } else {
            new_active.push(it);
        }
    }
    known_active.sort_by_key(|it| *stab.prev_order.get(&key_fn(it)).unwrap_or(&usize::MAX));

    // Hysteresis insertion pass over known active items
    let mut ordered: Vec<T> = Vec::with_capacity(known_active.len() + new_active.len());
    for item in known_active {
        let s_new = score_fn(&item);
        let mut insert_at = ordered.len();
        for idx in (0..ordered.len()).rev() {
            let s_inc = score_fn(&ordered[idx]);
            if s_new >= s_inc + abs_margin && s_new >= s_inc * (1.0 + rel_margin) {
                insert_at = idx;
            } else {
                break;
            }
        }
        ordered.insert(insert_at, item);
    }

    // Insert brand-new active items cleanly at their natural score position
    new_active.sort_by(|a, b| {
        score_fn(b)
            .partial_cmp(&score_fn(a))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| tie_fn(a, b))
    });
    for item in new_active {
        let s_new = score_fn(&item);
        let pos = ordered
            .iter()
            .position(|inc| s_new > score_fn(inc))
            .unwrap_or(ordered.len());
        ordered.insert(pos, item);
    }

    items.extend(ordered);
    items.extend(idle);
}

fn sort_procs_smart(procs: &mut Vec<&ProcessInfo>, opts: &RowBuildOptions<'_>) {
    if matches!(opts.sort_col, SortColumn::Name | SortColumn::Pid) {
        procs.sort_by(|a, b| compare_procs(a, b, opts.sort_col, opts.sort_desc));
        return;
    }
    let stab = opts.stability.as_ref();
    stabilize_by_score(
        procs,
        opts.sort_col,
        opts.sort_desc,
        stab,
        |p| proc_key(p),
        |p| effective_proc_metric(p, opts.sort_col, stab),
        |a, b| {
            // Quantize tie-break memory into 8 MiB bands so tiny KB swings don't shuffle idle rows
            let ma = a.mem_rss_bytes / (8 * 1024 * 1024);
            let mb = b.mem_rss_bytes / (8 * 1024 * 1024);
            mb.cmp(&ma)
                .then_with(|| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()))
                .then_with(|| a.pid.cmp(&b.pid))
        },
    );
}

fn sort_groups_smart(groups: &mut Vec<(String, Vec<&ProcessInfo>)>, opts: &RowBuildOptions<'_>) {
    if matches!(opts.sort_col, SortColumn::Name | SortColumn::Pid) {
        groups.sort_by(|(ka, a), (kb, b)| {
            compare_groups(ka, a, kb, b, opts.sort_col, opts.sort_desc)
        });
        return;
    }
    let stab = opts.stability.as_ref();
    stabilize_by_score(
        groups,
        opts.sort_col,
        opts.sort_desc,
        stab,
        |(k, m)| group_row_key(k, m),
        |(_, m)| effective_group_metric(m, opts.sort_col, stab),
        |(ka, a), (kb, b)| {
            let ma = a.iter().map(|p| p.mem_rss_bytes).sum::<u64>() / (8 * 1024 * 1024);
            let mb = b.iter().map(|p| p.mem_rss_bytes).sum::<u64>() / (8 * 1024 * 1024);
            mb.cmp(&ma).then_with(|| ka.cmp(kb))
        },
    );
}
