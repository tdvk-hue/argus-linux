pub mod format;
pub mod heat;
pub mod rate_scale;
pub mod rows;
pub mod treemap;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heat_thresholds_match_argus_theme() {
        assert_eq!(heat::percent_heat_alpha(0.5), 0.0);
        assert!(heat::percent_heat_alpha(20.0) > 0.1);
        assert!((heat::percent_heat_alpha(80.0) - heat::MAX_HEAT_OPACITY).abs() < 1e-6);
        assert_eq!(heat::memory_heat_alpha(100 * 1024 * 1024), 0.0);
        assert!((heat::memory_heat_alpha(3 * 1024 * 1024 * 1024) - heat::MAX_HEAT_OPACITY).abs() < 1e-6);
    }

    #[test]
    fn treemap_tiles_fill_viewport() {
        let items = vec![
            treemap::TreemapInput {
                id: "a".into(),
                label: "Chrome".into(),
                sublabel: "4.2 GB".into(),
                value: 4.2,
                color_index: 0,
                pid: Some(100),
            },
            treemap::TreemapInput {
                id: "b".into(),
                label: "Code".into(),
                sublabel: "2.1 GB".into(),
                value: 2.1,
                color_index: 1,
                pid: Some(200),
            },
            treemap::TreemapInput {
                id: "c".into(),
                label: "Steam".into(),
                sublabel: "1.0 GB".into(),
                value: 1.0,
                color_index: 2,
                pid: Some(300),
            },
        ];
        let rects = treemap::layout_treemap(items, 0.0, 0.0, 600.0, 400.0);
        assert_eq!(rects.len(), 3);
        let total_area: f64 = rects.iter().map(|r| r.w * r.h).sum();
        assert!((total_area - 240_000.0).abs() < 5.0);
    }

    #[test]
    fn rows_grouping_tree_and_search_work() {
        use argus_core::types::{ProcessCategory, ProcessInfo};
        use rows::{build_process_rows, ProcessRow, ProcessViewMode, RowBuildOptions, SortColumn};
        use std::collections::HashSet;

        let make = |pid: i32, ppid: i32, name: &str, group: &str, cat: ProcessCategory, cpu: f64| ProcessInfo {
            pid,
            ppid,
            name: name.into(),
            display_name: group.into(),
            app_group: group.into(),
            category: cat,
            cpu_pct: cpu,
            mem_rss_bytes: 500 * 1024 * 1024,
            ..Default::default()
        };

        let procs = vec![
            make(10, 1, "chrome", "Google Chrome", ProcessCategory::App, 12.0),
            make(11, 10, "chrome", "Google Chrome", ProcessCategory::App, 8.0),
            make(20, 1, "systemd", "systemd", ProcessCategory::System, 0.5),
        ];

        let empty_fav = HashSet::new();
        let empty_sec = HashSet::new();
        let empty_grp = HashSet::new();
        let empty_tree = HashSet::new();

        // Apps mode collapses 2 chrome processes into 1 AppGroup
        let apps_rows = build_process_rows(
            &procs,
            &RowBuildOptions {
                mode: ProcessViewMode::Apps,
                sort_col: SortColumn::Cpu,
                sort_desc: true,
                query: "",
                hide_system: true,
                only_favorites: false,
                favorites: &empty_fav,
                collapsed_sections: &empty_sec,
                expanded_groups: &empty_grp,
                collapsed_tree_pids: &empty_tree,
                stability: None,
            },
        );
        assert_eq!(apps_rows.len(), 2); // SectionHeader(Apps) + AppGroup(Chrome)
        assert!(matches!(&apps_rows[1], ProcessRow::AppGroup { child_count: 2, .. }));

        // Tree mode nests PID 11 under PID 10
        let tree_rows = build_process_rows(
            &procs,
            &RowBuildOptions {
                mode: ProcessViewMode::Tree,
                sort_col: SortColumn::Cpu,
                sort_desc: true,
                query: "chrome",
                hide_system: false,
                only_favorites: false,
                favorites: &empty_fav,
                collapsed_sections: &empty_sec,
                expanded_groups: &empty_grp,
                collapsed_tree_pids: &empty_tree,
                stability: None,
            },
        );
        assert_eq!(tree_rows.len(), 2);
        assert!(matches!(&tree_rows[1], ProcessRow::Process { depth: 1, .. }));
    }

    #[test]
    fn rate_ceiling_and_formatters_produce_clean_labels() {
        assert_eq!(rate_scale::choose_rate_ceiling(0.0, 10_485_760.0), 10_485_760.0);
        assert_eq!(rate_scale::choose_rate_ceiling(60_000_000.0, 10_485_760.0), 104_857_600.0);
        assert_eq!(format::format_uptime(90_000), "1d 1h");
        assert_eq!(format::format_count(12_345), "12,345");
    }

    #[test]
    fn anti_jitter_sort_prevents_micro_blips_and_ping_pong() {
        use argus_core::types::{ProcId, ProcessCategory, ProcessInfo};
        use rows::{
            build_process_rows, row_stable_key, ProcessRow, ProcessViewMode, RowBuildOptions,
            SortColumn, SortStability,
        };
        use std::collections::{HashMap, HashSet};

        let make = |pid: i32, name: &str, cpu: f64, mem_mb: u64| ProcessInfo {
            pid,
            ppid: 1,
            start_time_ticks: pid as u64 * 100,
            name: name.into(),
            display_name: name.into(),
            app_group: name.into(),
            category: ProcessCategory::App,
            cpu_pct: cpu,
            mem_rss_bytes: mem_mb * 1024 * 1024,
            ..Default::default()
        };

        let empty_fav = HashSet::new();
        let empty_sec = HashSet::new();
        let empty_grp = HashSet::new();
        let empty_tree = HashSet::new();
        let empty_f64: HashMap<ProcId, f64> = HashMap::new();

        // 1. Small CPU blip (0.8%) MUST NOT jump a tiny app above Chrome (8000 MiB)
        let p_chrome = make(10, "Chrome", 0.0, 8000);
        let p_blip = make(20, "SmallApp", 0.8, 50);
        let mut scpu = HashMap::new();
        scpu.insert(p_chrome.proc_id(), 0.0);
        scpu.insert(p_blip.proc_id(), 0.8);
        let prev = HashMap::new();

        let rows1 = build_process_rows(
            &[p_chrome.clone(), p_blip.clone()],
            &RowBuildOptions {
                mode: ProcessViewMode::Apps,
                sort_col: SortColumn::Cpu,
                sort_desc: true,
                query: "",
                hide_system: false,
                only_favorites: false,
                favorites: &empty_fav,
                collapsed_sections: &empty_sec,
                expanded_groups: &empty_grp,
                collapsed_tree_pids: &empty_tree,
                stability: Some(SortStability {
                    smoothed_cpu: &scpu,
                    smoothed_disk_read: &empty_f64,
                    smoothed_disk_write: &empty_f64,
                    smoothed_gpu: &empty_f64,
                    prev_order: &prev,
                    freeze_order: false,
                }),
            },
        );
        let first_pid = match &rows1[1] {
            ProcessRow::Process { info, .. } => info.pid,
            _ => -1,
        };
        assert_eq!(first_pid, 10, "Small 0.8% blip must NOT jump above Chrome");

        // 2. Two active apps within hysteresis margin (45% vs 47%) MUST NOT ping-pong
        let a = make(30, "Alpha", 45.0, 400);
        let b = make(40, "Beta", 47.0, 400);
        scpu.insert(a.proc_id(), 45.0);
        scpu.insert(b.proc_id(), 47.0);
        let mut prev2 = HashMap::new();
        prev2.insert(row_stable_key(&ProcessRow::Process {
            info: a.clone(),
            depth: 0,
            has_children: false,
            expanded: false,
            is_favorite: false,
        }, ProcessViewMode::List), 1);
        prev2.insert(row_stable_key(&ProcessRow::Process {
            info: b.clone(),
            depth: 0,
            has_children: false,
            expanded: false,
            is_favorite: false,
        }, ProcessViewMode::List), 2);

        let rows2 = build_process_rows(
            &[a.clone(), b.clone()],
            &RowBuildOptions {
                mode: ProcessViewMode::List,
                sort_col: SortColumn::Cpu,
                sort_desc: true,
                query: "",
                hide_system: false,
                only_favorites: false,
                favorites: &empty_fav,
                collapsed_sections: &empty_sec,
                expanded_groups: &empty_grp,
                collapsed_tree_pids: &empty_tree,
                stability: Some(SortStability {
                    smoothed_cpu: &scpu,
                    smoothed_disk_read: &empty_f64,
                    smoothed_disk_write: &empty_f64,
                    smoothed_gpu: &empty_f64,
                    prev_order: &prev2,
                    freeze_order: false,
                }),
            },
        );
        assert_eq!(match &rows2[0] { ProcessRow::Process { info, .. } => info.pid, _ => -1 }, 30);

        // 3. Once Beta clearly surges ahead (55% >= 45% * 1.15), it cleanly overtakes Alpha!
        scpu.insert(b.proc_id(), 55.0);
        let rows3 = build_process_rows(
            &[a.clone(), b.clone()],
            &RowBuildOptions {
                mode: ProcessViewMode::List,
                sort_col: SortColumn::Cpu,
                sort_desc: true,
                query: "",
                hide_system: false,
                only_favorites: false,
                favorites: &empty_fav,
                collapsed_sections: &empty_sec,
                expanded_groups: &empty_grp,
                collapsed_tree_pids: &empty_tree,
                stability: Some(SortStability {
                    smoothed_cpu: &scpu,
                    smoothed_disk_read: &empty_f64,
                    smoothed_disk_write: &empty_f64,
                    smoothed_gpu: &empty_f64,
                    prev_order: &prev2,
                    freeze_order: false,
                }),
            },
        );
        assert_eq!(match &rows3[0] { ProcessRow::Process { info, .. } => info.pid, _ => -1 }, 40);

        // 4. When freeze_order is true (row highlighted blue), Alpha stays pinned at row 0 even if Beta hits 99%!
        scpu.insert(b.proc_id(), 99.0);
        let rows_frozen = build_process_rows(
            &[a.clone(), b.clone()],
            &RowBuildOptions {
                mode: ProcessViewMode::List,
                sort_col: SortColumn::Cpu,
                sort_desc: true,
                query: "",
                hide_system: false,
                only_favorites: false,
                favorites: &empty_fav,
                collapsed_sections: &empty_sec,
                expanded_groups: &empty_grp,
                collapsed_tree_pids: &empty_tree,
                stability: Some(SortStability {
                    smoothed_cpu: &scpu,
                    smoothed_disk_read: &empty_f64,
                    smoothed_disk_write: &empty_f64,
                    smoothed_gpu: &empty_f64,
                    prev_order: &prev2,
                    freeze_order: true,
                }),
            },
        );
        assert_eq!(match &rows_frozen[0] { ProcessRow::Process { info, .. } => info.pid, _ => -1 }, 30);

        // 5. Arrow key step_selection starts strictly from the currently selected row and skips section headers!
        let c = make(50, "Gamma", 5.0, 200);
        let rows_with_headers = vec![
            ProcessRow::SectionHeader {
                category: ProcessCategory::App,
                title: "Apps".into(),
                count: 2,
                expanded: true,
                cpu_pct: 50.0,
                mem_bytes: 800,
                disk_read_bps: 0.0,
                disk_write_bps: 0.0,
                gpu_pct: 0.0,
            },
            ProcessRow::Process { info: a.clone(), depth: 0, has_children: false, expanded: false, is_favorite: false },
            ProcessRow::Process { info: b.clone(), depth: 0, has_children: false, expanded: false, is_favorite: false },
            ProcessRow::SectionHeader {
                category: ProcessCategory::Background,
                title: "Background".into(),
                count: 1,
                expanded: true,
                cpu_pct: 5.0,
                mem_bytes: 200,
                disk_read_bps: 0.0,
                disk_write_bps: 0.0,
                gpu_pct: 0.0,
            },
            ProcessRow::Process { info: c.clone(), depth: 0, has_children: false, expanded: false, is_favorite: false },
        ];
        // Down from Beta (index 2) skips Background header (index 3) and lands on Gamma (index 4)!
        assert_eq!(rows::step_selection(&rows_with_headers, Some(b.proc_id()), 1), Some((4, c.proc_id())));
        // Up from Beta (index 2) lands on Alpha (index 1)!
        assert_eq!(rows::step_selection(&rows_with_headers, Some(b.proc_id()), -1), Some((1, a.proc_id())));
        // Up from Alpha (index 1) stays clamped on Alpha (index 1), never jumping to header!
        assert_eq!(rows::step_selection(&rows_with_headers, Some(a.proc_id()), -1), Some((1, a.proc_id())));
    }
}
