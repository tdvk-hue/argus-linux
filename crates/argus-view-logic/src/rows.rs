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

        // Pre-sort each group's members deterministically by (pid) first so group tie-breaking is 100% stable!
        let mut group_vec: Vec<(String, Vec<&ProcessInfo>)> = groups
            .into_iter()
            .map(|(k, mut members)| {
                members.sort_by(|a, b| compare_procs(a, b, opts.sort_col, opts.sort_desc));
                (k, members)
            })
            .collect();
        group_vec.sort_by(|(ka, a), (kb, b)| {
            compare_groups(ka, a, kb, b, opts.sort_col, opts.sort_desc)
        });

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

    roots.sort_by(|a, b| compare_procs(a, b, opts.sort_col, opts.sort_desc));
    for list in children.values_mut() {
        list.sort_by(|a, b| compare_procs(a, b, opts.sort_col, opts.sort_desc));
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
    list.sort_by(|a, b| compare_procs(a, b, opts.sort_col, opts.sort_desc));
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
