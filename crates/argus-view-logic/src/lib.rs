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
}
