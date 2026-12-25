use crate::charts::{begin_chart_draw, queue_chart_if_moved, draw_kpi_card, draw_mini_sparkline, draw_treemap};
use crate::state::{points_vec, vals_vec, AppState, PageId, PerfDevice, TreemapMetric};
use crate::theme::heat_class;
use argus_core::actions::{
    save_rules, set_cpu_affinity, set_efficiency_mode, set_nice, suspend_or_resume,
    terminate_process, terminate_process_tree,
};
use argus_core::procfs::inspect_process_extra;
use argus_core::types::{ProcId, ProcessCategory, ProcessInfo, ProcessRule};
use argus_view_logic::format::{
    format_bytes, format_pct, format_rate, format_rate_nonzero, format_temp,
};
use argus_view_logic::heat::{memory_heat_alpha, percent_heat_alpha, rate_heat_alpha};
use argus_view_logic::rate_scale::choose_rate_ceiling;
use argus_view_logic::rows::{
    build_process_rows, row_stable_key, ProcessRow, ProcessViewMode, RowBuildOptions, SortColumn,
    SortStability,
};
use argus_view_logic::treemap::{layout_treemap, TreemapInput};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq, Eq)]
enum InspectorKey {
    None,
    ThisPc(usize, usize, bool), // (disk_count, gpu_count, show_tips)
    Single(ProcId),
    Multi(Vec<ProcId>),
}

struct LiveProcInspectorLabels {
    sub: gtk::Label,
    mini: gtk::DrawingArea,
    freeze_btn: gtk::Button,
    eff_btn: gtk::Button,
    cpu: gtk::Label,
    mem: gtk::Label,
    shared_swap: gtk::Label,
    gpu_vram: gtk::Label,
    threads_fds: gtk::Label,
    prio_lbl: gtk::Label,
}

struct RowHolder {
    row: RefCell<ProcessRow>,
}

/// Tracks a currently visible realized ListView row widget so live telemetry updates
/// can refresh numbers & selection IN PLACE without destroying the ListStore via `splice()`!
struct BoundSlot {
    root_weak: glib::WeakRef<gtk::Box>,
    item_weak: glib::WeakRef<gtk::ListItem>,
    widgets: Rc<RowViewWidgets>,
}

/// Holds ONLY non-cyclic widget handles (`root` is owned by the ListItem, NOT stored strongly here!).
struct RowViewWidgets {
    left: gtk::Box,
    chev_btn: gtk::Button,
    dot_lbl: gtk::Label,
    icon_img: gtk::Image,
    name_lbl: gtk::Label,
    count_lbl: gtk::Label,
    sub_lbl: gtk::Label,
    shield_lbl: gtk::Image,
    star_lbl: gtk::Image,
    badges_box: gtk::Box,
    pid_lbl: gtk::Label,
    cpu_lbl: gtk::Label,
    mem_lbl: gtk::Label,
    dr_lbl: gtk::Label,
    dw_lbl: gtk::Label,
    gpu_lbl: gtk::Label,
    bound_row: Rc<RefCell<Option<ProcessRow>>>,
}

pub struct ProcessesWidgets {
    pub root: gtk::Box,
    pub vitals_box: gtk::Box,
    pub kpi_cpu: gtk::DrawingArea,
    pub kpi_mem: gtk::DrawingArea,
    pub kpi_disk: gtk::DrawingArea,
    pub kpi_net: gtk::DrawingArea,
    pub kpi_gpu: gtk::DrawingArea,
    pub total_procs_lbl: gtk::Label,
    pub total_cpu_lbl: gtk::Label,
    pub total_mem_lbl: gtk::Label,
    pub total_dr_lbl: gtk::Label,
    pub total_dw_lbl: gtk::Label,
    pub total_gpu_lbl: gtk::Label,
    pub col_buttons: Vec<(SortColumn, &'static str, gtk::Button)>,
    pub list_scroll: gtk::ScrolledWindow,
    pub list_view: gtk::ListView,
    pub list_store: gio::ListStore,
    bound_slots: Rc<RefCell<HashMap<usize, BoundSlot>>>,
    pub treemap_wrap: gtk::Box,
    pub treemap_area: gtk::DrawingArea,
    pub inspector_scroll: gtk::ScrolledWindow,
    pub inspector_box: gtk::Box,
    inspector_key: RefCell<InspectorKey>,
    live_proc_labels: RefCell<Option<LiveProcInspectorLabels>>,
}

pub fn build_processes_page(
    state: Rc<RefCell<AppState>>,
    on_navigate: Rc<dyn Fn(PageId, Option<PerfDevice>)>,
    on_refresh: Rc<dyn Fn()>,
) -> ProcessesWidgets {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 10);
    root.set_margin_start(12);
    root.set_margin_end(12);
    root.set_margin_top(10);
    root.set_margin_bottom(8);
    root.set_hexpand(true);
    root.set_vexpand(true);

    // 1. Top 5 KPI Sparkline Cards (CPU, Memory, Disk, Network, GPU)
    let vitals_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    vitals_box.set_homogeneous(true);
    vitals_box.set_hexpand(true);

    let kpi_cpu = make_kpi_card(
        state.clone(),
        on_navigate.clone(),
        PerfDevice::Cpu,
        |st, cr, w, h| {
            let s = &st.snapshot;
            let fig = format!("{:.0}", s.cpu.usage_pct);
            let mut sub = format!("{:.2} GHz", s.cpu.freq_ghz);
            if let Some(t) = s.cpu.temp_c {
                sub.push_str(&format!("  {}", format_temp(t, st.prefs.fahrenheit)));
            }
            if let Some(pw) = s.cpu.power_w {
                sub.push_str(&format!("  {:.0} W", pw));
            }
            let hist = points_vec(&st.cpu_hist);
            draw_kpi_card(
                cr,
                w,
                h,
                "CPU",
                &fig,
                "%",
                &sub,
                "100%",
                &hist,
                100.0,
                st.chart_time_window(),
                st.palette.cpu,
                &st.palette,
            );
        },
    );

    let kpi_mem = make_kpi_card(
        state.clone(),
        on_navigate.clone(),
        PerfDevice::Memory,
        |st, cr, w, h| {
            let m = &st.snapshot.memory;
            let used_gib = m.used_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
            let tot_gib = m.total_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
            let fig = format!("{:.1}", used_gib);
            let suffix = format!("/ {:.1} GiB", tot_gib);
            let sub = format!("{:.0}%", m.usage_pct);
            let scale = format!("{:.1} GiB", tot_gib);
            let hist = points_vec(&st.mem_hist);
            draw_kpi_card(
                cr,
                w,
                h,
                "Memory",
                &fig,
                &suffix,
                &sub,
                &scale,
                &hist,
                100.0,
                st.chart_time_window(),
                st.palette.mem,
                &st.palette,
            );
        },
    );

    let kpi_disk = make_kpi_card(
        state.clone(),
        on_navigate.clone(),
        PerfDevice::Disk(String::new()),
        |st, cr, w, h| {
            let total = st.snapshot.total_disk_read_bps + st.snapshot.total_disk_write_bps;
            let (fig, suf) = split_rate(total);
            let sub = format!("Active {:.0}%", st.snapshot.max_disk_active_pct);
            let hist = points_vec(&st.disk_total_hist);
            let peak = vals_vec(&st.disk_total_hist)
                .into_iter()
                .fold(0.0f64, f64::max);
            let ceil = choose_rate_ceiling(peak, 52_428_800.0);
            draw_kpi_card(
                cr,
                w,
                h,
                "Disk",
                &fig,
                &suf,
                &sub,
                &format_rate_nonzero(ceil),
                &hist,
                ceil,
                st.chart_time_window(),
                st.palette.disk,
                &st.palette,
            );
        },
    );

    let kpi_net = make_kpi_card(
        state.clone(),
        on_navigate.clone(),
        PerfDevice::Network(String::new()),
        |st, cr, w, h| {
            let total = st.snapshot.total_net_rx_bps + st.snapshot.total_net_tx_bps;
            let (fig, suf) = split_rate(total);
            let sub = format!(
                "R: {}  S: {}",
                format_rate_nonzero(st.snapshot.total_net_rx_bps),
                format_rate_nonzero(st.snapshot.total_net_tx_bps)
            );
            let hist = points_vec(&st.net_total_hist);
            let peak = vals_vec(&st.net_total_hist)
                .into_iter()
                .fold(0.0f64, f64::max);
            let ceil = choose_rate_ceiling(peak, 10_485_760.0);
            draw_kpi_card(
                cr,
                w,
                h,
                "Network",
                &fig,
                &suf,
                &sub,
                &format_rate_nonzero(ceil),
                &hist,
                ceil,
                st.chart_time_window(),
                st.palette.net,
                &st.palette,
            );
        },
    );

    let kpi_gpu = make_kpi_card(
        state.clone(),
        on_navigate.clone(),
        PerfDevice::Gpu(String::new()),
        |st, cr, w, h| {
            let g = st.snapshot.gpus.first();
            let (fig, suf) = match g.and_then(|x| x.usage_pct) {
                Some(pct) => (format!("{:.0}", pct), "%"),
                None if g.is_some() => ("N/A".to_string(), ""),
                None => ("—".to_string(), ""),
            };
            let mut sub = String::new();
            if let Some(gpu) = g {
                if let Some(t) = gpu.temp_edge_c {
                    sub.push_str(&format_temp(t, st.prefs.fahrenheit));
                }
                if let Some(pw) = gpu.power_w {
                    if !sub.is_empty() {
                        sub.push_str("  ");
                    }
                    sub.push_str(&format!("{:.0} W", pw));
                }
                if sub.is_empty() && gpu.vram_total_bytes > 0 {
                    sub = format!("VRAM {}", format_bytes(gpu.vram_used_bytes));
                }
                if sub.is_empty() {
                    sub = gpu.driver.clone();
                }
            } else {
                sub = "No DRM GPU".to_string();
            }
            let hist = g
                .and_then(|gpu| st.gpu_hist.get(&gpu.id))
                .map(points_vec)
                .unwrap_or_default();
            draw_kpi_card(
                cr,
                w,
                h,
                "GPU",
                &fig,
                suf,
                &sub,
                "100%",
                &hist,
                100.0,
                st.chart_time_window(),
                st.palette.gpu,
                &st.palette,
            );
        },
    );

    vitals_box.append(&kpi_cpu);
    vitals_box.append(&kpi_mem);
    vitals_box.append(&kpi_disk);
    vitals_box.append(&kpi_net);
    vitals_box.append(&kpi_gpu);
    root.append(&vitals_box);

    // 2. Main Split Body
    let body = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    body.set_hexpand(true);
    body.set_vexpand(true);

    let left_panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
    left_panel.add_css_class("argus-table-panel");
    left_panel.set_hexpand(true);
    left_panel.set_vexpand(true);

    // Sticky Aggregate Header Row
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    header.add_css_class("argus-table-header");

    let (col_name, total_procs_lbl, btn_name) = make_header_col(
        "Name",
        "0 processes",
        SortColumn::Name,
        true,
        0,
        state.clone(),
        on_refresh.clone(),
    );
    let (col_pid, _, btn_pid) = make_header_col(
        "PID",
        "",
        SortColumn::Pid,
        false,
        64,
        state.clone(),
        on_refresh.clone(),
    );
    let (col_cpu, total_cpu_lbl, btn_cpu) = make_header_col(
        "CPU",
        "0%",
        SortColumn::Cpu,
        false,
        74,
        state.clone(),
        on_refresh.clone(),
    );
    let (col_mem, total_mem_lbl, btn_mem) = make_header_col(
        "Memory",
        "0%",
        SortColumn::Memory,
        false,
        92,
        state.clone(),
        on_refresh.clone(),
    );
    let (col_dr, total_dr_lbl, btn_dr) = make_header_col(
        "Disk read",
        "0",
        SortColumn::DiskRead,
        false,
        90,
        state.clone(),
        on_refresh.clone(),
    );
    let (col_dw, total_dw_lbl, btn_dw) = make_header_col(
        "Disk write",
        "0",
        SortColumn::DiskWrite,
        false,
        90,
        state.clone(),
        on_refresh.clone(),
    );
    let (col_gpu, total_gpu_lbl, btn_gpu) = make_header_col(
        "GPU",
        "0%",
        SortColumn::Gpu,
        false,
        68,
        state.clone(),
        on_refresh.clone(),
    );

    header.append(&col_name);
    header.append(&col_pid);
    header.append(&col_cpu);
    header.append(&col_mem);
    header.append(&col_dr);
    header.append(&col_dw);
    header.append(&col_gpu);
    left_panel.append(&header);

    let col_buttons = vec![
        (SortColumn::Name, "Name", btn_name),
        (SortColumn::Pid, "PID", btn_pid),
        (SortColumn::Cpu, "CPU", btn_cpu),
        (SortColumn::Memory, "Memory", btn_mem),
        (SortColumn::DiskRead, "Disk read", btn_dr),
        (SortColumn::DiskWrite, "Disk write", btn_dw),
        (SortColumn::Gpu, "GPU", btn_gpu),
    ];

    // True Virtualized gtk::ListView with ZERO reference cycles (WeakRef + connect_teardown!)
    let list_store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let selection = gtk::NoSelection::new(Some(list_store.clone()));
    let factory = gtk::SignalListItemFactory::new();
    let bound_slots: Rc<RefCell<HashMap<usize, BoundSlot>>> = Rc::new(RefCell::new(HashMap::new()));

    {
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        factory.connect_setup(move |_, list_item| {
            let Some(item) = list_item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let (row_box, widgets) = build_reusable_row_widgets(st_c.clone(), ref_c.clone());
            unsafe {
                row_box.set_data("argus-row-widgets", Rc::new(widgets));
            }
            item.set_child(Some(&row_box));
        });
    }

    {
        let st_c = state.clone();
        let slots_c = bound_slots.clone();
        factory.connect_bind(move |_, list_item| {
            let Some(item) = list_item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>() else {
                return;
            };
            let Some(child) = item.child().and_downcast::<gtk::Box>() else {
                return;
            };
            let widgets_opt: Option<Rc<RowViewWidgets>> = unsafe {
                child
                    .data::<Rc<RowViewWidgets>>("argus-row-widgets")
                    .map(|p| p.as_ref().clone())
            };
            let Some(w) = widgets_opt else { return };
            let holder = obj.borrow::<RowHolder>();
            let row_snap = holder.row.borrow().clone();
            let st = st_c.borrow();
            bind_row_widgets(&child, &w, &row_snap, st.selected_proc, &st.selected_procs);
            let key = child.as_ptr() as usize;
            slots_c.borrow_mut().insert(
                key,
                BoundSlot {
                    root_weak: child.downgrade(),
                    item_weak: item.downgrade(),
                    widgets: w,
                },
            );
        });
    }

    // Cleanly release bound row state on unbind & teardown (prevents GTK memory retention!)
    {
        let slots_c = bound_slots.clone();
        factory.connect_unbind(move |_, list_item| {
            let Some(item) = list_item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            if let Some(child) = item.child() {
                slots_c.borrow_mut().remove(&(child.as_ptr() as usize));
                let widgets_opt: Option<Rc<RowViewWidgets>> = unsafe {
                    child
                        .data::<Rc<RowViewWidgets>>("argus-row-widgets")
                        .map(|p| p.as_ref().clone())
                };
                if let Some(w) = widgets_opt {
                    *w.bound_row.borrow_mut() = None;
                }
            }
        });
    }

    let list_view = gtk::ListView::new(Some(selection), Some(factory));
    list_view.add_css_class("argus-listview");
    list_view.set_single_click_activate(false);
    list_view.set_can_focus(false);
    list_view.set_tab_behavior(gtk::ListTabBehavior::Item);

    let list_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .hexpand(true)
        .vexpand(true)
        .child(&list_view)
        .build();
    // Freeze row reordering automatically while the mouse pointer is over the process list
    // so rows never dodge your click or right-click (live numbers still update smoothly in place!)
    {
        let motion = gtk::EventControllerMotion::new();
        let st_enter = state.clone();
        motion.connect_enter(move |_, _, _| {
            st_enter.borrow_mut().proc_list_hovered = true;
        });
        let st_leave = state.clone();
        motion.connect_leave(move |_| {
            st_leave.borrow_mut().proc_list_hovered = false;
        });
        list_scroll.add_controller(motion);
    }
    left_panel.append(&list_scroll);

    // Distribution Treemap View (honors search, favorites, hide-system + deterministic stable colors!)
    let treemap_wrap = gtk::Box::new(gtk::Orientation::Vertical, 6);
    treemap_wrap.set_margin_start(10);
    treemap_wrap.set_margin_end(10);
    treemap_wrap.set_margin_top(8);
    treemap_wrap.set_margin_bottom(10);
    treemap_wrap.set_hexpand(true);
    treemap_wrap.set_vexpand(true);
    treemap_wrap.set_visible(false);

    let tm_bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let tm_lbl = gtk::Label::new(Some("Resource Distribution Treemap"));
    tm_lbl.add_css_class("argus-section-title");
    tm_lbl.set_hexpand(true);
    tm_lbl.set_xalign(0.0);
    tm_bar.append(&tm_lbl);

    for (label, metric) in [
        ("Memory", TreemapMetric::Memory),
        ("CPU", TreemapMetric::Cpu),
        ("GPU VRAM", TreemapMetric::Vram),
    ] {
        let btn = gtk::Button::with_label(label);
        btn.add_css_class("argus-btn");
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        btn.connect_clicked(move |_| {
            st_c.borrow_mut().treemap_metric = metric;
            ref_c();
        });
        tm_bar.append(&btn);
    }
    treemap_wrap.append(&tm_bar);

    let treemap_area = gtk::DrawingArea::new();
    treemap_area.set_hexpand(true);
    treemap_area.set_vexpand(true);
    {
        let st_c = state.clone();
        treemap_area.set_draw_func(move |_, cr, w, h| {
            let mut st = st_c.borrow_mut();
            let metric = st.treemap_metric;
            let q = st.search_query.trim().to_lowercase();
            let mut grouped: HashMap<String, (String, f64, Option<i32>)> = HashMap::new();
            for p in &st.snapshot.processes {
                if st.prefs.hide_system_procs && p.category == ProcessCategory::System {
                    continue;
                }
                if st.only_favorites
                    && !st.favorites.contains(&p.app_group.to_lowercase())
                    && !st.favorites.contains(&p.name.to_lowercase())
                {
                    continue;
                }
                if !q.is_empty()
                    && !p.display_name.to_lowercase().contains(&q)
                    && !p.name.to_lowercase().contains(&q)
                    && !p.pid.to_string().contains(&q)
                {
                    continue;
                }
                let v = match metric {
                    TreemapMetric::Memory => p.mem_rss_bytes as f64,
                    TreemapMetric::Cpu => p.cpu_pct,
                    TreemapMetric::Vram => p.gpu_vram_bytes as f64,
                };
                if v <= 0.0 {
                    continue;
                }
                let entry = grouped
                    .entry(p.app_group.clone())
                    .or_insert_with(|| (p.display_name.clone(), 0.0, Some(p.pid)));
                entry.1 += v;
            }
            let inputs: Vec<TreemapInput> = grouped
                .into_iter()
                .map(|(k, (label, val, pid))| {
                    let sublabel = match metric {
                        TreemapMetric::Memory | TreemapMetric::Vram => format_bytes(val as u64),
                        TreemapMetric::Cpu => format_pct(val),
                    };
                    // Deterministic FNV-1a color index so treemap colors NEVER flicker across ticks!
                    let color_index = stable_hash(&k) as usize;
                    TreemapInput {
                        id: k,
                        label,
                        sublabel,
                        value: val,
                        color_index,
                        pid,
                    }
                })
                .collect();
            let rects = layout_treemap(inputs, 0.0, 0.0, w as f64, h as f64);
            let sel_pid = st.selected_proc.map(|p| p.pid);
            draw_treemap(cr, &rects, sel_pid, &st.palette);
            st.last_treemap_rects = rects;
        });
    }
    {
        let click = gtk::GestureClick::new();
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        click.connect_pressed(move |_, _, x, y| {
            let hit = {
                let st = st_c.borrow();
                st.last_treemap_rects
                    .iter()
                    .find(|r| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h)
                    .and_then(|r| r.pid)
                    .and_then(|pid| {
                        st.snapshot
                            .processes
                            .iter()
                            .find(|p| p.pid == pid)
                            .map(|p| p.proc_id())
                    })
            };
            if let Some(proc_id) = hit {
                let mut st = st_c.borrow_mut();
                st.selected_proc = Some(proc_id);
                st.selected_procs.clear();
                st.selected_procs.insert(proc_id);
                drop(st);
                ref_c();
            }
        });
        treemap_area.add_controller(click);
    }
    treemap_wrap.append(&treemap_area);
    left_panel.append(&treemap_wrap);
    body.append(&left_panel);

    // Right Collapsible Inspector
    let inspector_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .width_request(348)
        .vexpand(true)
        .build();
    inspector_scroll.add_css_class("argus-inspector");
    let inspector_box = gtk::Box::new(gtk::Orientation::Vertical, 10);
    inspector_scroll.set_child(Some(&inspector_box));
    body.append(&inspector_scroll);

    root.append(&body);

    ProcessesWidgets {
        root,
        vitals_box,
        kpi_cpu,
        kpi_mem,
        kpi_disk,
        kpi_net,
        kpi_gpu,
        total_procs_lbl,
        total_cpu_lbl,
        total_mem_lbl,
        total_dr_lbl,
        total_dw_lbl,
        total_gpu_lbl,
        col_buttons,
        list_scroll,
        list_view,
        list_store,
        bound_slots,
        treemap_wrap,
        treemap_area,
        inspector_scroll,
        inspector_box,
        inspector_key: RefCell::new(InspectorKey::None),
        live_proc_labels: RefCell::new(None),
    }
}

fn stable_hash(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn build_reusable_row_widgets(
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) -> (gtk::Box, RowViewWidgets) {
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let left = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    left.set_hexpand(true);

    let chev_btn = gtk::Button::with_label("▸");
    chev_btn.add_css_class("argus-chev-btn");

    let dot_lbl = gtk::Label::new(Some("●"));
    let icon_img = gtk::Image::from_icon_name("application-x-executable-symbolic");
    icon_img.set_pixel_size(16);

    let name_lbl = gtk::Label::new(None);
    let count_lbl = gtk::Label::new(None);
    count_lbl.set_valign(gtk::Align::Center);

    let sub_lbl = gtk::Label::new(None);
    sub_lbl.add_css_class("argus-proc-sub");
    sub_lbl.set_hexpand(true);
    sub_lbl.set_xalign(0.0);
    sub_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);

    let shield_lbl = gtk::Image::from_icon_name("security-high-symbolic");
    shield_lbl.set_pixel_size(13);
    shield_lbl.add_css_class("argus-faint");
    shield_lbl.set_tooltip_text(Some("Running as root"));

    let star_lbl = gtk::Image::from_icon_name("starred-symbolic");
    star_lbl.set_pixel_size(13);
    star_lbl.add_css_class("argus-dot-disk");

    let badges_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    badges_box.set_valign(gtk::Align::Center);

    left.append(&chev_btn);
    left.append(&dot_lbl);
    left.append(&icon_img);
    left.append(&name_lbl);
    left.append(&count_lbl);
    left.append(&sub_lbl);
    left.append(&shield_lbl);
    left.append(&star_lbl);
    left.append(&badges_box);
    root.append(&left);

    let pid_lbl = make_num_label(64);
    let cpu_lbl = make_num_label(74);
    let mem_lbl = make_num_label(92);
    let dr_lbl = make_num_label(90);
    let dw_lbl = make_num_label(90);
    let gpu_lbl = make_num_label(68);

    root.append(&pid_lbl);
    root.append(&cpu_lbl);
    root.append(&mem_lbl);
    root.append(&dr_lbl);
    root.append(&dw_lbl);
    root.append(&gpu_lbl);

    let bound_row: Rc<RefCell<Option<ProcessRow>>> = Rc::new(RefCell::new(None));

    // Chevron expand/collapse click
    {
        let br = bound_row.clone();
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        chev_btn.connect_clicked(move |_| {
            let row_opt = br.borrow().clone();
            let Some(row) = row_opt else { return };
            let mut st = st_c.borrow_mut();
            match row {
                ProcessRow::SectionHeader { category, .. } => {
                    if !st.collapsed_sections.remove(&category) {
                        st.collapsed_sections.insert(category);
                    }
                }
                ProcessRow::AppGroup { key, .. } => {
                    if !st.expanded_groups.remove(&key) {
                        st.expanded_groups.insert(key);
                    }
                }
                ProcessRow::Process {
                    info, has_children, ..
                } if has_children => {
                    if !st.collapsed_tree_pids.remove(&info.pid) {
                        st.collapsed_tree_pids.insert(info.pid);
                    }
                }
                _ => {}
            }
            drop(st);
            ref_c();
        });
    }

    // Left-click: select cleanly (never deselect on click #1 so double-click & arrow keys feel rock-solid!),
    // Ctrl+Click multi-select, double-click expands/collapses AppGroup, and clear focus from Search entry!
    {
        let click = gtk::GestureClick::new();
        click.set_button(1);
        let br = bound_row.clone();
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        let root_w = root.downgrade();
        click.connect_pressed(move |gesture, n_press, _, _| {
            if let Some(win) = root_w
                .upgrade()
                .and_then(|r| r.root())
                .and_downcast::<gtk::Window>()
            {
                // Move keyboard focus out of the Search box so Up/Down/Delete/Space immediately work!
                gtk::prelude::GtkWindowExt::set_focus(&win, gtk::Widget::NONE);
            }
            let row_opt = br.borrow().clone();
            let Some(row) = row_opt else { return };
            let mods = gesture.current_event_state();
            let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);

            let mut st = st_c.borrow_mut();
            match row {
                ProcessRow::SectionHeader { category, .. } => {
                    if !st.collapsed_sections.remove(&category) {
                        st.collapsed_sections.insert(category);
                    }
                }
                ProcessRow::AppGroup {
                    key, lead_proc, ..
                } => {
                    if n_press == 2 {
                        if !st.expanded_groups.remove(&key) {
                            st.expanded_groups.insert(key);
                        }
                        st.selected_proc = Some(lead_proc);
                        st.selected_procs.clear();
                        st.selected_procs.insert(lead_proc);
                    } else if ctrl {
                        if !st.selected_procs.remove(&lead_proc) {
                            st.selected_procs.insert(lead_proc);
                        }
                        st.selected_proc = st.selected_procs.iter().next().copied();
                    } else {
                        st.selected_proc = Some(lead_proc);
                        st.selected_procs.clear();
                        st.selected_procs.insert(lead_proc);
                    }
                }
                ProcessRow::Process { info, .. } => {
                    let id = info.proc_id();
                    if ctrl {
                        if !st.selected_procs.remove(&id) {
                            st.selected_procs.insert(id);
                        }
                        st.selected_proc = st.selected_procs.iter().next().copied();
                    } else {
                        st.selected_proc = Some(id);
                        st.selected_procs.clear();
                        st.selected_procs.insert(id);
                    }
                }
            }
            drop(st);
            ref_c();
        });
        root.add_controller(click);
    }

    // Right-click Context Menu using WeakRef to `root` (breaks GTK reference cycle!)
    {
        let rclick = gtk::GestureClick::new();
        rclick.set_button(3);
        let br = bound_row.clone();
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        let root_weak = root.downgrade();
        rclick.connect_pressed(move |_, _, x, y| {
            let Some(anchor) = root_weak.upgrade() else {
                return;
            };
            let row_opt = br.borrow().clone();
            let Some(row) = row_opt else { return };
            match row {
                ProcessRow::Process { info, .. } => {
                    let id = info.proc_id();
                    {
                        let mut st = st_c.borrow_mut();
                        if !st.selected_procs.contains(&id) {
                            st.selected_proc = Some(id);
                            st.selected_procs.clear();
                            st.selected_procs.insert(id);
                        }
                    }
                    show_process_context_menu(
                        &anchor,
                        x,
                        y,
                        info,
                        None,
                        st_c.clone(),
                        ref_c.clone(),
                    );
                }
                ProcessRow::AppGroup {
                    name,
                    lead_proc,
                    member_ids,
                    ..
                } => {
                    let info_opt = {
                        let mut st = st_c.borrow_mut();
                        st.selected_proc = Some(lead_proc);
                        st.selected_procs.clear();
                        st.selected_procs.insert(lead_proc);
                        st.snapshot
                            .processes
                            .iter()
                            .find(|p| p.proc_id() == lead_proc)
                            .cloned()
                    };
                    if let Some(info) = info_opt {
                        show_process_context_menu(
                            &anchor,
                            x,
                            y,
                            info,
                            Some((name, member_ids)),
                            st_c.clone(),
                            ref_c.clone(),
                        );
                    }
                }
                ProcessRow::SectionHeader { .. } => {}
            }
        });
        root.add_controller(rclick);
    }

    let widgets = RowViewWidgets {
        left,
        chev_btn,
        dot_lbl,
        icon_img,
        name_lbl,
        count_lbl,
        sub_lbl,
        shield_lbl,
        star_lbl,
        badges_box,
        pid_lbl,
        cpu_lbl,
        mem_lbl,
        dr_lbl,
        dw_lbl,
        gpu_lbl,
        bound_row,
    };
    (root, widgets)
}

fn bind_row_widgets(
    root: &gtk::Box,
    w: &RowViewWidgets,
    row: &ProcessRow,
    selected_proc: Option<ProcId>,
    selected_procs: &HashSet<ProcId>,
) {
    *w.bound_row.borrow_mut() = Some(row.clone());

    root.remove_css_class("argus-section-row");
    root.remove_css_class("argus-proc-row");
    root.remove_css_class("selected");
    w.dot_lbl.remove_css_class("argus-dot-apps");
    w.dot_lbl.remove_css_class("argus-dot-bg");
    w.dot_lbl.remove_css_class("argus-dot-sys");
    w.name_lbl.remove_css_class("argus-section-title");
    w.name_lbl.remove_css_class("argus-proc-name");
    w.count_lbl.remove_css_class("argus-section-count");
    w.count_lbl.remove_css_class("argus-child-count");
    clear_box(&w.badges_box);

    match row {
        ProcessRow::SectionHeader {
            category,
            title,
            count,
            expanded,
            cpu_pct,
            mem_bytes,
            disk_read_bps,
            disk_write_bps,
            gpu_pct,
        } => {
            root.add_css_class("argus-section-row");
            w.left.set_margin_start(0);
            w.chev_btn.set_visible(true);
            w.chev_btn.set_label(if *expanded { "▾" } else { "▸" });
            w.dot_lbl.set_visible(true);
            w.dot_lbl.add_css_class(match category {
                ProcessCategory::App => "argus-dot-apps",
                ProcessCategory::Background => "argus-dot-bg",
                ProcessCategory::System => "argus-dot-sys",
            });
            w.icon_img.set_visible(false);
            w.name_lbl.add_css_class("argus-section-title");
            w.name_lbl.set_text(title);
            w.count_lbl.set_visible(true);
            w.count_lbl.add_css_class("argus-section-count");
            w.count_lbl.set_text(&count.to_string());
            w.sub_lbl.set_visible(false);
            w.shield_lbl.set_visible(false);
            w.star_lbl.set_visible(false);

            set_num_label(&w.pid_lbl, "", 0.0, true);
            set_num_label(&w.cpu_lbl, &format_pct(*cpu_pct), 0.0, true);
            set_num_label(&w.mem_lbl, &format_bytes(*mem_bytes), 0.0, true);
            set_num_label(&w.dr_lbl, &format_rate(*disk_read_bps), 0.0, true);
            set_num_label(&w.dw_lbl, &format_rate(*disk_write_bps), 0.0, true);
            set_num_label(&w.gpu_lbl, &format_pct(*gpu_pct), 0.0, true);
        }
        ProcessRow::AppGroup {
            name,
            subtitle,
            icon_name,
            child_count,
            expanded,
            lead_proc,
            cpu_pct,
            mem_bytes,
            disk_read_bps,
            disk_write_bps,
            gpu_pct,
            badges,
            is_favorite,
            ..
        } => {
            root.add_css_class("argus-proc-row");
            if selected_proc == Some(*lead_proc) || selected_procs.contains(lead_proc) {
                root.add_css_class("selected");
            }
            w.left.set_margin_start(0);
            w.chev_btn.set_visible(true);
            w.chev_btn.set_label(if *expanded { "▾" } else { "▸" });
            w.dot_lbl.set_visible(false);
            w.icon_img.set_visible(true);
            set_icon(&w.icon_img, icon_name.as_deref());
            w.name_lbl.add_css_class("argus-proc-name");
            w.name_lbl.set_text(name);
            w.count_lbl.set_visible(true);
            w.count_lbl.add_css_class("argus-child-count");
            w.count_lbl.set_text(&child_count.to_string());

            let show_sub = subtitle.to_lowercase() != name.to_lowercase();
            w.sub_lbl.set_visible(show_sub);
            if show_sub {
                w.sub_lbl.set_text(subtitle);
            }
            w.shield_lbl.set_visible(false);
            w.star_lbl.set_visible(*is_favorite);
            for b in badges {
                w.badges_box.append(&make_badge(b));
            }

            set_num_label(&w.pid_lbl, "", 0.0, true);
            set_num_label(&w.cpu_lbl, &format_pct(*cpu_pct), percent_heat_alpha(*cpu_pct), false);
            set_num_label(&w.mem_lbl, &format_bytes(*mem_bytes), memory_heat_alpha(*mem_bytes), false);
            set_num_label(&w.dr_lbl, &format_rate(*disk_read_bps), rate_heat_alpha(*disk_read_bps), false);
            set_num_label(&w.dw_lbl, &format_rate(*disk_write_bps), rate_heat_alpha(*disk_write_bps), false);
            set_num_label(&w.gpu_lbl, &format_pct(*gpu_pct), percent_heat_alpha(*gpu_pct), false);
        }
        ProcessRow::Process {
            info,
            depth,
            has_children,
            expanded,
            is_favorite,
        } => {
            root.add_css_class("argus-proc-row");
            let id = info.proc_id();
            if selected_proc == Some(id) || selected_procs.contains(&id) {
                root.add_css_class("selected");
            }
            w.chev_btn.set_visible(*has_children);
            if *has_children {
                w.left.set_margin_start((*depth as i32) * 18);
                w.chev_btn.set_label(if *expanded { "▾" } else { "▸" });
            } else {
                w.left.set_margin_start((*depth as i32) * 18 + 20);
            }
            w.dot_lbl.set_visible(false);
            w.icon_img.set_visible(true);
            set_icon(&w.icon_img, info.icon_name.as_deref());
            w.name_lbl.add_css_class("argus-proc-name");
            let title_text = if *depth > 0 {
                &info.name
            } else {
                &info.display_name
            };
            w.name_lbl.set_text(title_text);
            w.count_lbl.set_visible(false);

            let show_sub =
                *depth == 0 && info.name.to_lowercase() != info.display_name.to_lowercase();
            w.sub_lbl.set_visible(show_sub);
            if show_sub {
                w.sub_lbl.set_text(&info.name);
            }
            w.shield_lbl.set_visible(info.is_root);
            w.star_lbl.set_visible(*is_favorite);
            for b in &info.badges {
                w.badges_box.append(&make_badge(b));
            }

            set_num_label(&w.pid_lbl, &info.pid.to_string(), 0.0, true);
            set_num_label(&w.cpu_lbl, &format_pct(info.cpu_pct), percent_heat_alpha(info.cpu_pct), false);
            set_num_label(
                &w.mem_lbl,
                &format_bytes(info.mem_rss_bytes),
                memory_heat_alpha(info.mem_rss_bytes),
                false,
            );
            set_num_label(
                &w.dr_lbl,
                &format_rate(info.disk_read_bps),
                rate_heat_alpha(info.disk_read_bps),
                false,
            );
            set_num_label(
                &w.dw_lbl,
                &format_rate(info.disk_write_bps),
                rate_heat_alpha(info.disk_write_bps),
                false,
            );
            set_num_label(&w.gpu_lbl, &format_pct(info.gpu_pct), percent_heat_alpha(info.gpu_pct), false);
        }
    }
}

fn show_process_context_menu(
    anchor: &gtk::Box,
    x: f64,
    y: f64,
    p: ProcessInfo,
    group_info: Option<(String, Vec<ProcId>)>,
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) {
    state.borrow_mut().context_menu_open = true;

    let pop = gtk::Popover::new();
    pop.add_css_class("argus-popover");
    pop.set_has_arrow(false);
    pop.set_parent(anchor);
    pop.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));

    let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);
    menu.set_width_request(235);

    let header_text = match &group_info {
        Some((gname, members)) => format!("{gname} ({} processes · Lead PID {})", members.len(), p.pid),
        None => format!("{} (PID {})", p.display_name, p.pid),
    };
    let header = gtk::Label::new(Some(&header_text));
    header.add_css_class("argus-faint");
    header.set_xalign(0.0);
    header.set_margin_start(8);
    header.set_margin_bottom(4);
    header.set_ellipsize(gtk::pango::EllipsizeMode::End);
    menu.append(&header);

    // Use WeakRef to `pop` in every button closure so popover is NEVER leaked in a cycle!
    let pop_weak = pop.downgrade();
    let add_item = |label: &str, danger: bool, cb: Box<dyn Fn()>| {
        let b = gtk::Button::with_label(label);
        b.add_css_class("argus-menu-item");
        if danger {
            b.add_css_class("argus-menu-item-danger");
        }
        if let Some(lbl) = b.child().and_downcast::<gtk::Label>() {
            lbl.set_xalign(0.0);
        }
        let pw = pop_weak.clone();
        b.connect_clicked(move |_| {
            if let Some(p_ref) = pw.upgrade() {
                p_ref.popdown();
            }
            cb();
        });
        menu.append(&b);
    };

    let target = p.proc_id();
    let anchor_weak = anchor.downgrade();

    // If right-clicked an App Group, offer explicit "End Entire App (N processes)"!
    if let Some((gname, members)) = group_info {
        let aw = anchor_weak.clone();
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        let count = members.len();
        add_item(
            &format!("End All {gname} ({count} processes)…"),
            true,
            Box::new(move || {
                let Some(a) = aw.upgrade() else { return };
                let mems = members.clone();
                let gname_c = gname.clone();
                let st_r = st_c.clone();
                let ref_r = ref_c.clone();
                show_confirm_dialog(
                    &a,
                    "End Application Group",
                    &format!("Gracefully close all {count} processes belonging to {gname_c}?"),
                    "End All",
                    move || {
                        let ok = mems
                            .iter()
                            .filter(|&&id| terminate_process(id, false).is_ok())
                            .count();
                        st_r.borrow_mut().status_toast =
                            Some(format!("Sent SIGTERM to {ok}/{count} processes of {gname_c}"));
                        ref_r();
                    },
                );
            }),
        );
    }

    // End single process
    {
        let aw = anchor_weak.clone();
        let name = p.display_name.clone();
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        add_item(
            &format!("End Process (PID {})…", target.pid),
            true,
            Box::new(move || {
                let Some(a) = aw.upgrade() else { return };
                let st_r = st_c.clone();
                let ref_r = ref_c.clone();
                show_confirm_dialog(
                    &a,
                    "End Process",
                    &format!("Gracefully close {name} (PID {})?", target.pid),
                    "End Process",
                    move || {
                        let msg = match terminate_process(target, false) {
                            Ok(m) | Err(m) => m,
                        };
                        st_r.borrow_mut().status_toast = Some(msg);
                        ref_r();
                    },
                );
            }),
        );
    }

    // Force Kill
    {
        let aw = anchor_weak.clone();
        let name = p.display_name.clone();
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        add_item(
            "Force Kill (SIGKILL)…",
            true,
            Box::new(move || {
                let Some(a) = aw.upgrade() else { return };
                let st_r = st_c.clone();
                let ref_r = ref_c.clone();
                show_confirm_dialog(
                    &a,
                    "Force Kill Process",
                    &format!(
                        "Immediately kill {name} (PID {})? Unsaved work will be lost.",
                        target.pid
                    ),
                    "Force Kill",
                    move || {
                        let msg = match terminate_process(target, true) {
                            Ok(m) | Err(m) => m,
                        };
                        st_r.borrow_mut().status_toast = Some(msg);
                        ref_r();
                    },
                );
            }),
        );
    }

    // End Process Tree
    {
        let aw = anchor_weak.clone();
        let name = p.display_name.clone();
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        add_item(
            "End Process Tree…",
            true,
            Box::new(move || {
                let Some(a) = aw.upgrade() else { return };
                let st_r = st_c.clone();
                let ref_r = ref_c.clone();
                show_confirm_dialog(
                    &a,
                    "End Process Tree",
                    &format!(
                        "End {name} (PID {}) and all of its child processes?",
                        target.pid
                    ),
                    "End Tree",
                    move || {
                        let procs = st_r.borrow().snapshot.processes.clone();
                        let msg = match terminate_process_tree(target, &procs, false) {
                            Ok(m) | Err(m) => m,
                        };
                        st_r.borrow_mut().status_toast = Some(msg);
                        ref_r();
                    },
                );
            }),
        );
    }

    menu.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    // Suspend / Resume
    {
        let want_suspend = !p.is_stopped;
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        add_item(
            if want_suspend { "Suspend Process" } else { "Resume Process" },
            false,
            Box::new(move || {
                let msg = match suspend_or_resume(target, want_suspend) {
                    Ok(m) | Err(m) => m,
                };
                st_c.borrow_mut().status_toast = Some(msg);
                ref_c();
            }),
        );
    }

    // Efficiency Mode
    {
        let want_eff = !p.is_efficiency;
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        add_item(
            if want_eff {
                "Turn On Efficiency Mode"
            } else {
                "Turn Off Efficiency Mode"
            },
            false,
            Box::new(move || {
                let msg = match set_efficiency_mode(target, want_eff) {
                    Ok(m) | Err(m) => m,
                };
                st_c.borrow_mut().status_toast = Some(msg);
                ref_c();
            }),
        );
    }

    for (lbl, nice_val) in [
        ("Priority: Normal (nice 0)", 0),
        ("Priority: Low (nice +10)", 10),
        ("Priority: Idle (nice +19)", 19),
    ] {
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        add_item(
            lbl,
            false,
            Box::new(move || {
                let msg = match set_nice(target, nice_val) {
                    Ok(m) | Err(m) => m,
                };
                st_c.borrow_mut().status_toast = Some(msg);
                ref_c();
            }),
        );
    }

    {
        let name = p.name.clone();
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        add_item(
            "Save Auto-Efficiency Rule",
            false,
            Box::new(move || {
                let mut st = st_c.borrow_mut();
                if !st.rules.iter().any(|r| r.match_name.eq_ignore_ascii_case(&name)) {
                    st.rules.push(ProcessRule {
                        match_name: name.clone(),
                        nice: Some(15),
                        efficiency_mode: true,
                        cpu_affinity: None,
                        enabled: true,
                    });
                    let _ = save_rules(&st.rules);
                    st.status_toast = Some(format!("Saved auto-Efficiency rule for {name}"));
                } else {
                    st.status_toast = Some(format!("Rule already exists for {name}"));
                }
                drop(st);
                ref_c();
            }),
        );
    }

    {
        let grp = p.app_group.clone();
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        add_item(
            "Toggle Favorite",
            false,
            Box::new(move || {
                st_c.borrow_mut().toggle_favorite(&grp);
                ref_c();
            }),
        );
    }

    menu.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    if !p.exe_path.is_empty() {
        let exe = p.exe_path.clone();
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        add_item(
            "Open Executable Folder",
            false,
            Box::new(move || {
                if let Some(dir) = Path::new(&exe).parent() {
                    if let Ok(mut child) = std::process::Command::new("xdg-open").arg(dir).spawn() {
                        std::thread::spawn(move || {
                            let _ = child.wait();
                        });
                    }
                    st_c.borrow_mut().status_toast = Some(format!("Opened {}", dir.display()));
                    ref_c();
                }
            }),
        );
    }

    {
        let aw = anchor_weak;
        let cmd = if p.cmdline.is_empty() {
            p.exe_path.clone()
        } else {
            p.cmdline.clone()
        };
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        add_item(
            "Copy Command Line",
            false,
            Box::new(move || {
                if let Some(a) = aw.upgrade() {
                    a.clipboard().set_text(&cmd);
                    st_c.borrow_mut().status_toast = Some("Copied command line".to_string());
                    ref_c();
                }
            }),
        );
    }

    pop.set_child(Some(&menu));
    let st_close = state;
    pop.connect_closed(move |p_ref| {
        st_close.borrow_mut().context_menu_open = false;
        p_ref.unparent();
    });
    pop.popup();
}

pub fn show_confirm_dialog<F>(
    widget: &impl IsA<gtk::Widget>,
    title: &str,
    message: &str,
    confirm_label: &str,
    on_confirm: F,
) where
    F: FnOnce() + 'static,
{
    let parent = widget.root().and_downcast::<gtk::Window>();
    let dlg = gtk::Window::builder()
        .title(title)
        .modal(true)
        .resizable(false)
        .decorated(false)
        .default_width(390)
        .build();
    dlg.add_css_class("argus-dialog");
    if let Some(ref p) = parent {
        dlg.set_transient_for(Some(p));
    }

    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 12);
    vbox.set_margin_start(18);
    vbox.set_margin_end(18);
    vbox.set_margin_top(16);
    vbox.set_margin_bottom(16);

    let tl = gtk::Label::new(Some(title));
    tl.add_css_class("argus-inspector-title");
    tl.set_xalign(0.0);
    let ml = gtk::Label::new(Some(message));
    ml.add_css_class("argus-muted");
    ml.set_wrap(true);
    ml.set_xalign(0.0);

    let btns = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    btns.set_halign(gtk::Align::End);

    let cancel = gtk::Button::with_label("Cancel");
    cancel.add_css_class("argus-btn");
    {
        let dw = dlg.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(d) = dw.upgrade() {
                d.close();
            }
        });
    }

    let ok = gtk::Button::with_label(confirm_label);
    ok.add_css_class("argus-btn-danger");
    let cb = RefCell::new(Some(on_confirm));
    {
        let dw = dlg.downgrade();
        ok.connect_clicked(move |_| {
            if let Some(d) = dw.upgrade() {
                d.close();
            }
            if let Some(f) = cb.borrow_mut().take() {
                f();
            }
        });
    }

    btns.append(&cancel);
    btns.append(&ok);
    vbox.append(&tl);
    vbox.append(&ml);
    vbox.append(&btns);
    dlg.set_child(Some(&vbox));
    dlg.present();
}

pub fn refresh_processes_page(
    w: &ProcessesWidgets,
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) {
    let rows_to_bind: Option<(Vec<ProcessRow>, Vec<String>, Vec<String>)> = {
        let st = state.borrow();
        w.vitals_box.set_visible(st.prefs.show_vitals_band);
        w.inspector_scroll.set_visible(st.prefs.show_inspector);

        w.kpi_cpu.queue_draw();
        w.kpi_mem.queue_draw();
        w.kpi_disk.queue_draw();
        w.kpi_net.queue_draw();
        w.kpi_gpu.queue_draw();

        let s = &st.snapshot;
        w.total_procs_lbl
            .set_text(&format!("{} processes", s.processes.len()));
        w.total_cpu_lbl.set_text(&format!("{:.0}%", s.cpu.usage_pct));
        w.total_mem_lbl
            .set_text(&format!("{:.0}%", s.memory.usage_pct));
        w.total_dr_lbl
            .set_text(&format_rate_nonzero(s.total_disk_read_bps));
        w.total_dw_lbl
            .set_text(&format_rate_nonzero(s.total_disk_write_bps));
        let gpu_txt = match s.gpus.first().and_then(|g| g.usage_pct) {
            Some(pct) => format!("{:.0}%", pct),
            None => "—".to_string(),
        };
        w.total_gpu_lbl.set_text(&gpu_txt);

        for (col, base_title, btn) in &w.col_buttons {
            if *col == st.sort_col {
                let arrow = if st.sort_desc { " ▾" } else { " ▴" };
                btn.set_label(&format!("{base_title}{arrow}"));
            } else {
                btn.set_label(base_title);
            }
        }

        let is_tm = st.proc_view_mode == ProcessViewMode::Distribution;
        w.list_scroll.set_visible(!is_tm);
        w.treemap_wrap.set_visible(is_tm);
        if is_tm {
            w.treemap_area.queue_draw();
            None
        } else if st.context_menu_open {
            // Hold list reordering while the user has a right-click menu open!
            None
        } else {
            let cur_sig = (
                st.proc_view_mode,
                st.sort_col,
                st.sort_desc,
                st.search_query.clone(),
                st.prefs.hide_system_procs,
                st.only_favorites,
            );
            let user_changed_sort = cur_sig != st.proc_sort_sig;
            drop(st);

            let mut st = state.borrow_mut();
            if user_changed_sort {
                st.proc_sort_sig = cur_sig;
                st.proc_prev_order.clear();
            }

            // Pin row order whenever:
            // 1. Any row is highlighted/selected (your blue row NEVER jumps up/down!), OR
            // 2. The mouse pointer is hovering over the process list, OR
            // 3. Inside the calm 2-second reorder cooldown
            // (Clicking a column header, searching, or switching modes reorders immediately!)
            let has_selection = st.selected_proc.is_some() || !st.selected_procs.is_empty();
            let freeze_order = !user_changed_sort
                && !st.proc_prev_order.is_empty()
                && (has_selection
                    || st.proc_list_hovered
                    || st.proc_last_reorder.elapsed() < std::time::Duration::from_secs(2));

            let view_mode = st.proc_view_mode;
            let built = {
                let opts = RowBuildOptions {
                    mode: view_mode,
                    sort_col: st.sort_col,
                    sort_desc: st.sort_desc,
                    query: &st.search_query,
                    hide_system: st.prefs.hide_system_procs,
                    only_favorites: st.only_favorites,
                    favorites: &st.favorites,
                    collapsed_sections: &st.collapsed_sections,
                    expanded_groups: &st.expanded_groups,
                    collapsed_tree_pids: &st.collapsed_tree_pids,
                    stability: Some(SortStability {
                        smoothed_cpu: &st.smooth_cpu,
                        smoothed_disk_read: &st.smooth_disk_read,
                        smoothed_disk_write: &st.smooth_disk_write,
                        smoothed_gpu: &st.smooth_gpu,
                        prev_order: &st.proc_prev_order,
                        freeze_order,
                    }),
                };
                build_process_rows(&st.snapshot.processes, &opts)
            };

            let new_keys: Vec<String> = built
                .iter()
                .map(|r| row_stable_key(r, view_mode))
                .collect();
            let old_keys = st.displayed_row_keys.clone();

            if !freeze_order {
                st.proc_prev_order.clear();
                for (idx, k) in new_keys.iter().enumerate() {
                    st.proc_prev_order.insert(k.clone(), idx);
                }
                st.proc_last_reorder = std::time::Instant::now();
            } else {
                // Keep newly appended rows registered in prev_order so subsequent frozen ticks stay pinned
                for (idx, k) in new_keys.iter().enumerate() {
                    st.proc_prev_order.entry(k.clone()).or_insert(idx);
                }
            }
            st.displayed_rows = built.clone();
            st.displayed_row_keys = new_keys.clone();
            Some((built, old_keys, new_keys))
        }
    };

    if let Some((rows, old_keys, new_keys)) = rows_to_bind {
        let store_len = w.list_store.n_items() as usize;
        if old_keys.len() == store_len {
            // Minimal prefix/suffix diff: NEVER wipe the whole ListStore when a background process
            // spawns or exits elsewhere in the list — keeps scroll position & blue highlight rock-steady!
            let mut prefix = 0usize;
            let min_len = old_keys.len().min(new_keys.len());
            while prefix < min_len && old_keys[prefix] == new_keys[prefix] {
                prefix += 1;
            }
            let mut suffix = 0usize;
            while suffix < (min_len - prefix)
                && old_keys[old_keys.len() - 1 - suffix] == new_keys[new_keys.len() - 1 - suffix]
            {
                suffix += 1;
            }

            // 1. Update unchanged prefix rows IN PLACE
            for idx in 0..prefix {
                update_store_row_in_place(&w.list_store, idx as u32, &rows[idx]);
            }
            // 2. Update unchanged suffix rows IN PLACE (still at their old positions before middle splice)
            for s in 0..suffix {
                let old_idx = old_keys.len() - 1 - s;
                let new_idx = new_keys.len() - 1 - s;
                update_store_row_in_place(&w.list_store, old_idx as u32, &rows[new_idx]);
            }
            // 3. Splice ONLY the minimal changed middle slice (0 items when keys are identical!)
            let old_mid = old_keys.len() - prefix - suffix;
            let new_mid_end = new_keys.len() - suffix;
            if old_mid > 0 || new_mid_end > prefix {
                let mid_objs: Vec<glib::BoxedAnyObject> = rows[prefix..new_mid_end]
                    .iter()
                    .map(|row| {
                        glib::BoxedAnyObject::new(RowHolder {
                            row: RefCell::new(row.clone()),
                        })
                    })
                    .collect();
                w.list_store
                    .splice(prefix as u32, old_mid as u32, &mid_objs);
            }
        } else {
            let objs: Vec<glib::BoxedAnyObject> = rows
                .iter()
                .map(|row| {
                    glib::BoxedAnyObject::new(RowHolder {
                        row: RefCell::new(row.clone()),
                    })
                })
                .collect();
            w.list_store.splice(0, store_len as u32, &objs);
        }

        // Refresh all currently visible realized row widgets in place (numbers + blue selection!)
        let (sel_one, sel_many) = {
            let st = state.borrow();
            (st.selected_proc, st.selected_procs.clone())
        };
        w.bound_slots.borrow_mut().retain(|_, slot| {
            let (Some(root_box), Some(item)) = (slot.root_weak.upgrade(), slot.item_weak.upgrade())
            else {
                return false;
            };
            let pos = item.position() as usize;
            if let Some(row) = rows.get(pos) {
                bind_row_widgets(&root_box, &slot.widgets, row, sel_one, &sel_many);
            }
            true
        });
    }

    refresh_inspector_in_place(w, state, on_refresh);
}

fn update_store_row_in_place(store: &gio::ListStore, idx: u32, row: &ProcessRow) {
    if let Some(obj) = store.item(idx).and_downcast::<glib::BoxedAnyObject>() {
        let holder = obj.borrow::<RowHolder>();
        *holder.row.borrow_mut() = row.clone();
    }
}

/// Keeps row `idx` visible ONLY if it is actually outside the viewport — NEVER snaps an already-visible
/// blue highlighted row to the top of the list!
pub fn scroll_process_row_into_view(w: &ProcessesWidgets, idx: u32) {
    let total = w.list_store.n_items();
    if idx >= total || total == 0 {
        return;
    }
    let vadj = w.list_scroll.vadjustment();
    let view_h = vadj.page_size();
    if view_h <= 1.0 {
        return;
    }

    // 1. Check if the target row is currently realized/visible in the viewport!
    let mut found_bounds: Option<(f64, f64)> = None;
    let mut min_bound_pos = u32::MAX;
    let mut max_bound_pos = 0u32;

    for slot in w.bound_slots.borrow().values() {
        let (Some(root_box), Some(item)) = (slot.root_weak.upgrade(), slot.item_weak.upgrade())
        else {
            continue;
        };
        let pos = item.position();
        if pos == gtk::INVALID_LIST_POSITION {
            continue;
        }
        min_bound_pos = min_bound_pos.min(pos);
        max_bound_pos = max_bound_pos.max(pos);
        if pos == idx {
            if let Some(rect) = root_box.compute_bounds(&w.list_scroll) {
                found_bounds = Some((rect.y() as f64, (rect.y() + rect.height()) as f64));
            }
        }
    }

    let max_scroll = (vadj.upper() - view_h).max(0.0);
    if let Some((top, bottom)) = found_bounds {
        // Already completely inside the visible viewport -> DO NOT SCROLL AT ALL!
        if top >= 2.0 && bottom <= view_h - 2.0 {
            return;
        }
        // Partially below bottom edge -> nudge down by JUST enough to show the row at the bottom!
        if bottom > view_h - 2.0 {
            let target = (vadj.value() + (bottom - view_h) + 6.0).clamp(0.0, max_scroll);
            vadj.set_value(target);
            return;
        }
        // Partially above top edge -> nudge up by JUST enough to show the row at the top!
        if top < 2.0 {
            let target = (vadj.value() + top - 6.0).clamp(0.0, max_scroll);
            vadj.set_value(target);
            return;
        }
        return;
    }

    // 2. Row is currently off-screen (e.g. Home / End / PageDown / arrow past edge)
    let est_row_h = (vadj.upper() / total as f64).max(28.0);
    let est_top = idx as f64 * est_row_h;
    let est_bottom = est_top + est_row_h;
    if idx == 0 {
        vadj.set_value(0.0);
    } else if idx + 1 >= total {
        vadj.set_value(max_scroll);
    } else if idx > max_bound_pos {
        // Keep newly revealed row cleanly at the BOTTOM of the viewport (not the top!)
        let target = (est_bottom - view_h + 6.0).clamp(0.0, max_scroll);
        vadj.set_value(target);
    } else if idx < min_bound_pos {
        let target = (est_top - 6.0).clamp(0.0, max_scroll);
        vadj.set_value(target);
    }
}

fn refresh_inspector_in_place(
    w: &ProcessesWidgets,
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) {
    let desired_key = {
        let st = state.borrow();
        if st.selected_procs.len() > 1 {
            let mut sorted: Vec<ProcId> = st.selected_procs.iter().copied().collect();
            sorted.sort();
            InspectorKey::Multi(sorted)
        } else if let Some(sel) = st.selected_proc {
            if st.snapshot.processes.iter().any(|p| p.proc_id() == sel) {
                InspectorKey::Single(sel)
            } else {
                InspectorKey::ThisPc(
                    st.snapshot.disks.len(),
                    st.snapshot.gpus.len(),
                    st.prefs.show_tips,
                )
            }
        } else {
            InspectorKey::ThisPc(
                st.snapshot.disks.len(),
                st.snapshot.gpus.len(),
                st.prefs.show_tips,
            )
        }
    };

    let same_key = *w.inspector_key.borrow() == desired_key;

    if same_key {
        if let InspectorKey::Single(sel) = desired_key {
            let st = state.borrow();
            if let (Some(live), Some(p)) = (
                w.live_proc_labels.borrow().as_ref(),
                st.snapshot.processes.iter().find(|x| x.proc_id() == sel),
            ) {
                live.sub.set_text(&format!(
                    "PID {}  ·  PPID {}  ·  {}  ·  {}",
                    p.pid, p.ppid, p.user, p.state_label
                ));
                live.mini.queue_draw();
                live.freeze_btn
                    .set_label(if p.is_stopped { "Resume" } else { "Suspend" });
                live.eff_btn.set_label(if p.is_efficiency {
                    "Normal Mode"
                } else {
                    "Efficiency Mode"
                });
                live.cpu.set_text(&format_pct(p.cpu_pct));
                live.mem.set_text(&format_bytes(p.mem_rss_bytes));
                live.shared_swap.set_text(&format!(
                    "{} / {}",
                    format_bytes(p.mem_shared_bytes),
                    format_bytes(p.mem_swap_bytes)
                ));
                live.gpu_vram.set_text(&format!(
                    "{} / {}",
                    format_pct(p.gpu_pct),
                    format_bytes(p.gpu_vram_bytes)
                ));
                live.threads_fds
                    .set_text(&format!("{} / {}", p.threads, p.fd_count));
                live.prio_lbl.set_text(&format!("Priority (nice {}):", p.nice));
                return;
            }
        } else if matches!(desired_key, InspectorKey::ThisPc(..)) {
            return;
        }
    }

    *w.inspector_key.borrow_mut() = desired_key.clone();
    *w.live_proc_labels.borrow_mut() = None;
    clear_box(&w.inspector_box);

    match desired_key {
        InspectorKey::Multi(ids) => {
            build_multi_select_inspector(&w.inspector_box, ids, state, on_refresh);
        }
        InspectorKey::Single(sel) => {
            let proc_opt = state
                .borrow()
                .snapshot
                .processes
                .iter()
                .find(|p| p.proc_id() == sel)
                .cloned();
            if let Some(p) = proc_opt {
                let live = build_process_inspector(&w.inspector_box, p, state, on_refresh);
                *w.live_proc_labels.borrow_mut() = Some(live);
            }
        }
        InspectorKey::ThisPc(..) | InspectorKey::None => {
            build_this_pc_inspector(&w.inspector_box, state, on_refresh);
        }
    }
}

fn build_multi_select_inspector(
    container: &gtk::Box,
    ids: Vec<ProcId>,
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) {
    let (count, total_cpu, total_mem) = {
        let st = state.borrow();
        let mut cpu = 0.0;
        let mut mem = 0u64;
        for p in st.snapshot.processes.iter().filter(|p| ids.contains(&p.proc_id())) {
            cpu += p.cpu_pct;
            mem += p.mem_rss_bytes;
        }
        (ids.len(), cpu, mem)
    };

    let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let title = gtk::Label::new(Some(&format!("{count} Processes Selected")));
    title.add_css_class("argus-inspector-title");
    title.set_hexpand(true);
    title.set_xalign(0.0);
    let clr = gtk::Button::with_label("Clear");
    clr.add_css_class("argus-btn");
    {
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        clr.connect_clicked(move |_| {
            let mut st = st_c.borrow_mut();
            st.selected_proc = None;
            st.selected_procs.clear();
            drop(st);
            ref_c();
        });
    }
    head.append(&title);
    head.append(&clr);
    container.append(&head);

    let sub = gtk::Label::new(Some(&format!(
        "Combined: CPU {}  ·  Memory {}  (Ctrl+Click rows to adjust)",
        format_pct(total_cpu),
        format_bytes(total_mem)
    )));
    sub.add_css_class("argus-muted");
    sub.set_wrap(true);
    sub.set_xalign(0.0);
    container.append(&sub);

    let act = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let end_all = gtk::Button::with_label("End All Selected…");
    end_all.add_css_class("argus-btn-danger");
    {
        let cw = container.downgrade();
        let ids_c = ids.clone();
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        end_all.connect_clicked(move |_| {
            let Some(c) = cw.upgrade() else { return };
            let ids_run = ids_c.clone();
            let st_r = st_c.clone();
            let ref_r = ref_c.clone();
            show_confirm_dialog(
                &c,
                "End Multiple Processes",
                &format!("Send SIGTERM to all {} selected processes?", ids_c.len()),
                "End All",
                move || {
                    let ok = ids_run
                        .iter()
                        .filter(|&&id| terminate_process(id, false).is_ok())
                        .count();
                    let mut st = st_r.borrow_mut();
                    st.selected_proc = None;
                    st.selected_procs.clear();
                    st.status_toast = Some(format!("Ended {ok}/{} processes", ids_run.len()));
                    drop(st);
                    ref_r();
                },
            );
        });
    }

    let eff_all = gtk::Button::with_label("Efficiency Mode (All)");
    eff_all.add_css_class("argus-btn");
    {
        let ids_c = ids;
        let st_c = state;
        let ref_c = on_refresh;
        eff_all.connect_clicked(move |_| {
            let ok = ids_c
                .iter()
                .filter(|&&id| set_efficiency_mode(id, true).is_ok())
                .count();
            st_c.borrow_mut().status_toast =
                Some(format!("Enabled Efficiency Mode on {ok} processes"));
            ref_c();
        });
    }
    act.append(&end_all);
    act.append(&eff_all);
    container.append(&act);
}

fn build_this_pc_inspector(
    container: &gtk::Box,
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) {
    let st = state.borrow();
    let hw = &st.snapshot.hardware;

    let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let ico = gtk::Image::from_icon_name("computer-symbolic");
    ico.set_pixel_size(20);
    let title = gtk::Label::new(Some("This PC"));
    title.add_css_class("argus-inspector-title");
    title.set_hexpand(true);
    title.set_xalign(0.0);

    let copy_btn = gtk::Button::from_icon_name("edit-copy-symbolic");
    copy_btn.add_css_class("argus-icon-btn");
    copy_btn.set_tooltip_text(Some("Copy hardware summary"));
    let summary_text = format!(
        "{} ({})\nKernel: {}\nCPU: {} ({}C/{}T)\nRAM: {}\nGPU: {}\nBoard: {}",
        st.snapshot.hostname,
        st.snapshot.os_name,
        st.snapshot.kernel_version,
        hw.cpu_model,
        hw.physical_cores,
        hw.logical_cores,
        hw.memory_summary,
        hw.gpu_summary.join(", "),
        hw.motherboard
    );
    {
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        copy_btn.connect_clicked(move |btn| {
            btn.clipboard().set_text(&summary_text);
            st_c.borrow_mut().status_toast = Some("Copied hardware summary to clipboard".to_string());
            ref_c();
        });
    }

    head.append(&ico);
    head.append(&title);
    head.append(&copy_btn);
    container.append(&head);

    // Compact 1-line dismissible tip so ALL hardware cards sit above the fold!
    if st.prefs.show_tips {
        let tip = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        tip.add_css_class("argus-tip-card");
        let ti = gtk::Image::from_icon_name("dialog-information-symbolic");
        ti.set_pixel_size(14);
        ti.add_css_class("argus-dot-apps");
        let tl = gtk::Label::new(Some(
            "Right-click rows for actions · Ctrl+Click multi-select · Drop a file to check locks",
        ));
        tl.add_css_class("argus-faint");
        tl.set_wrap(true);
        tl.set_hexpand(true);
        tl.set_xalign(0.0);
        let dismiss = gtk::Button::from_icon_name("window-close-symbolic");
        dismiss.add_css_class("argus-chev-btn");
        dismiss.set_tooltip_text(Some("Dismiss tip"));
        {
            let st_c = state.clone();
            let ref_c = on_refresh;
            dismiss.connect_clicked(move |_| {
                let mut s = st_c.borrow_mut();
                s.prefs.show_tips = false;
                s.prefs.save();
                drop(s);
                ref_c();
            });
        }
        tip.append(&ti);
        tip.append(&tl);
        tip.append(&dismiss);
        container.append(&tip);
    }

    let freq_spec = match (hw.cpu_base_mhz, hw.cpu_max_mhz) {
        (Some(base), _) => format!("Base {:.2} GHz", base / 1000.0),
        (None, Some(max)) => format!("Max {:.2} GHz", max / 1000.0),
        (None, None) => "Dynamic frequency".to_string(),
    };
    container.append(&hw_item(
        "emblem-system-symbolic",
        "Processor",
        &hw.cpu_model,
        &format!(
            "{} cores · {} threads · {freq_spec}",
            hw.physical_cores, hw.logical_cores
        ),
        "argus-dot-cpu",
        "argus-hw-icon-cpu",
    ));

    container.append(&hw_item(
        "media-flash-symbolic",
        "Memory",
        &format_bytes(hw.memory_total_bytes),
        &hw.memory_summary,
        "argus-dot-mem",
        "argus-hw-icon-mem",
    ));

    for disk in &st.snapshot.disks {
        let temp_str = disk
            .temp_c
            .map(|t| format!(" · {}", format_temp(t, st.prefs.fahrenheit)))
            .unwrap_or_default();
        let mounts = if disk.mount_points.is_empty() {
            disk.name.clone()
        } else if disk.mount_points.len() <= 2 {
            disk.mount_points.join(", ")
        } else {
            format!(
                "{} (+{})",
                disk.mount_points[0],
                disk.mount_points.len() - 1
            )
        };
        container.append(&hw_item(
            "drive-harddisk-symbolic",
            "Storage",
            &disk.model,
            &format!(
                "{} · {} · {}{}",
                format_bytes(disk.size_bytes),
                disk.transport,
                mounts,
                temp_str
            ),
            "argus-dot-disk",
            "argus-hw-icon-disk",
        ));
    }

    for gpu in &st.snapshot.gpus {
        let sub = if gpu.vram_total_bytes > 0 {
            format!(
                "{} / {} VRAM · {}",
                format_bytes(gpu.vram_used_bytes),
                format_bytes(gpu.vram_total_bytes),
                gpu.driver
            )
        } else {
            format!("Driver: {}", gpu.driver)
        };
        container.append(&hw_item(
            "video-display-symbolic",
            "Graphics",
            &gpu.name,
            &sub,
            "argus-dot-gpu",
            "argus-hw-icon-gpu",
        ));
    }

    if let Some(net) = hw.network_summary.first() {
        container.append(&hw_item(
            "network-wireless-symbolic",
            "Network",
            net,
            &hw.network_summary
                .iter()
                .skip(1)
                .cloned()
                .collect::<Vec<_>>()
                .join(" · "),
            "argus-dot-net",
            "argus-hw-icon-net",
        ));
    }

    container.append(&hw_item(
        "preferences-system-symbolic",
        "System",
        &st.snapshot.os_name,
        &format!(
            "{} · Kernel {} · {}",
            st.snapshot.desktop_env, st.snapshot.kernel_version, hw.motherboard
        ),
        "argus-dot-apps",
        "argus-hw-icon-sys",
    ));
}

fn build_process_inspector(
    container: &gtk::Box,
    p: ProcessInfo,
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) -> LiveProcInspectorLabels {
    let target = p.proc_id();
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    head.append(&make_app_icon(p.icon_name.as_deref()));
    let title = gtk::Label::new(Some(&p.display_name));
    title.add_css_class("argus-inspector-title");
    title.set_hexpand(true);
    title.set_xalign(0.0);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);

    let close_btn = gtk::Button::from_icon_name("window-close-symbolic");
    close_btn.add_css_class("argus-icon-btn");
    close_btn.set_tooltip_text(Some("Back to This PC"));
    {
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        close_btn.connect_clicked(move |_| {
            let mut st = st_c.borrow_mut();
            st.selected_proc = None;
            st.selected_procs.clear();
            drop(st);
            ref_c();
        });
    }
    head.append(&title);
    head.append(&close_btn);
    container.append(&head);

    let sub = gtk::Label::new(Some(&format!(
        "PID {}  ·  PPID {}  ·  {}  ·  {}",
        p.pid, p.ppid, p.user, p.state_label
    )));
    sub.add_css_class("argus-muted");
    sub.set_xalign(0.0);
    container.append(&sub);

    let mini = gtk::DrawingArea::new();
    mini.set_content_height(56);
    mini.set_hexpand(true);
    {
        let st_c = state.clone();
        mini.set_draw_func(move |area, cr, w, h| {
            begin_chart_draw(area);
            let st = st_c.borrow();
            let hist = st
                .proc_cpu_hist
                .get(&target)
                .map(points_vec)
                .unwrap_or_default();
            draw_mini_sparkline(
                cr,
                w as f64,
                h as f64,
                &hist,
                100.0,
                st.chart_time_window(),
                st.palette.cpu,
                &st.palette,
            );
        });
    }
    container.append(&mini);

    let act1 = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let end_btn = gtk::Button::with_label("End Task");
    end_btn.add_css_class("argus-btn-danger");
    {
        let cw = container.downgrade();
        let name = p.display_name.clone();
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        end_btn.connect_clicked(move |_| {
            let Some(c) = cw.upgrade() else { return };
            let st_r = st_c.clone();
            let ref_r = ref_c.clone();
            show_confirm_dialog(
                &c,
                "End Task",
                &format!("Gracefully close {name} (PID {})?", target.pid),
                "End Task",
                move || {
                    let msg = match terminate_process(target, false) {
                        Ok(m) | Err(m) => m,
                    };
                    st_r.borrow_mut().status_toast = Some(msg);
                    ref_r();
                },
            );
        });
    }

    let kill_tree_btn = gtk::Button::with_label("End Tree");
    kill_tree_btn.add_css_class("argus-btn");
    {
        let cw = container.downgrade();
        let name = p.display_name.clone();
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        kill_tree_btn.connect_clicked(move |_| {
            let Some(c) = cw.upgrade() else { return };
            let st_r = st_c.clone();
            let ref_r = ref_c.clone();
            show_confirm_dialog(
                &c,
                "End Process Tree",
                &format!("End {name} (PID {}) and all child processes?", target.pid),
                "End Tree",
                move || {
                    let procs = st_r.borrow().snapshot.processes.clone();
                    let msg = match terminate_process_tree(target, &procs, false) {
                        Ok(m) | Err(m) => m,
                    };
                    st_r.borrow_mut().status_toast = Some(msg);
                    ref_r();
                },
            );
        });
    }

    // Dynamically checks LIVE state on click (never stale captured `is_stopped`!)
    let freeze_btn = gtk::Button::with_label(if p.is_stopped { "Resume" } else { "Suspend" });
    freeze_btn.add_css_class("argus-btn");
    {
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        freeze_btn.connect_clicked(move |_| {
            let currently_stopped = st_c
                .borrow()
                .snapshot
                .processes
                .iter()
                .find(|x| x.proc_id() == target)
                .is_some_and(|x| x.is_stopped);
            let msg = match suspend_or_resume(target, !currently_stopped) {
                Ok(m) | Err(m) => m,
            };
            st_c.borrow_mut().status_toast = Some(msg);
            ref_c();
        });
    }
    act1.append(&end_btn);
    act1.append(&kill_tree_btn);
    act1.append(&freeze_btn);
    container.append(&act1);

    let act2 = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let eff_btn = gtk::Button::with_label(if p.is_efficiency {
        "Normal Mode"
    } else {
        "Efficiency Mode"
    });
    eff_btn.add_css_class("argus-btn");
    {
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        eff_btn.connect_clicked(move |_| {
            let currently_eff = st_c
                .borrow()
                .snapshot
                .processes
                .iter()
                .find(|x| x.proc_id() == target)
                .is_some_and(|x| x.is_efficiency);
            let msg = match set_efficiency_mode(target, !currently_eff) {
                Ok(m) | Err(m) => m,
            };
            st_c.borrow_mut().status_toast = Some(msg);
            ref_c();
        });
    }

    let rule_btn = gtk::Button::with_label("Save Rule");
    rule_btn.add_css_class("argus-btn");
    rule_btn.set_tooltip_text(Some("Automatically apply Efficiency Mode whenever this app starts"));
    {
        let name = p.name.clone();
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        rule_btn.connect_clicked(move |_| {
            let mut st = st_c.borrow_mut();
            if !st.rules.iter().any(|r| r.match_name.eq_ignore_ascii_case(&name)) {
                st.rules.push(ProcessRule {
                    match_name: name.clone(),
                    nice: Some(15),
                    efficiency_mode: true,
                    cpu_affinity: None,
                    enabled: true,
                });
                let _ = save_rules(&st.rules);
                st.status_toast = Some(format!("Saved auto-Efficiency rule for {name}"));
            } else {
                st.status_toast = Some(format!("Rule already exists for {name}"));
            }
            drop(st);
            ref_c();
        });
    }

    let fav_btn = gtk::Button::from_icon_name("starred-symbolic");
    fav_btn.add_css_class("argus-btn");
    fav_btn.set_tooltip_text(Some("Toggle favorite"));
    {
        let key = p.app_group.clone();
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        fav_btn.connect_clicked(move |_| {
            st_c.borrow_mut().toggle_favorite(&key);
            ref_c();
        });
    }
    act2.append(&eff_btn);
    act2.append(&rule_btn);
    act2.append(&fav_btn);
    container.append(&act2);

    // Priority Quick Row
    let prio_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let prio_lbl = gtk::Label::new(Some(&format!("Priority (nice {}):", p.nice)));
    prio_lbl.add_css_class("argus-muted");
    prio_lbl.set_hexpand(true);
    prio_lbl.set_xalign(0.0);
    prio_row.append(&prio_lbl);
    for (lbl, nice_v) in [("Normal", 0), ("Low", 10), ("Idle", 19)] {
        let b = gtk::Button::with_label(lbl);
        b.add_css_class("argus-btn");
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        b.connect_clicked(move |_| {
            let msg = match set_nice(target, nice_v) {
                Ok(m) | Err(m) => m,
            };
            st_c.borrow_mut().status_toast = Some(msg);
            ref_c();
        });
        prio_row.append(&b);
    }
    container.append(&prio_row);

    let grid = gtk::Grid::new();
    grid.set_row_spacing(5);
    grid.set_column_spacing(10);
    let extra = inspect_process_extra(p.pid);

    let add_pair = |row_idx: i32, k: &str, v: &str| -> gtk::Label {
        let kl = gtk::Label::new(Some(k));
        kl.add_css_class("argus-faint");
        kl.set_xalign(0.0);
        let vl = gtk::Label::new(Some(v));
        vl.add_css_class("argus-num");
        vl.set_xalign(0.0);
        vl.set_ellipsize(gtk::pango::EllipsizeMode::End);
        grid.attach(&kl, 0, row_idx, 1, 1);
        grid.attach(&vl, 1, row_idx, 1, 1);
        vl
    };

    let cpu_lbl = add_pair(0, "CPU", &format_pct(p.cpu_pct));
    let mem_lbl = add_pair(1, "Memory (RSS)", &format_bytes(p.mem_rss_bytes));
    let shared_swap_lbl = add_pair(
        2,
        "Shared / Swap",
        &format!(
            "{} / {}",
            format_bytes(p.mem_shared_bytes),
            format_bytes(p.mem_swap_bytes)
        ),
    );
    let gpu_vram_lbl = add_pair(
        3,
        "GPU / VRAM",
        &format!("{} / {}", format_pct(p.gpu_pct), format_bytes(p.gpu_vram_bytes)),
    );
    let threads_fds_lbl = add_pair(4, "Threads / FDs", &format!("{} / {}", p.threads, p.fd_count));
    let _maps_lbl = add_pair(5, "Memory Maps", &extra.memory_maps_count.to_string());
    let _io_total_lbl = add_pair(
        6,
        "Total Disk I/O",
        &format!(
            "R {} · W {}",
            format_bytes(extra.io_read_total),
            format_bytes(extra.io_write_total)
        ),
    );
    let _unit_lbl = add_pair(
        7,
        "Systemd Unit",
        if p.cgroup_unit.is_empty() {
            "—"
        } else {
            &p.cgroup_unit
        },
    );
    container.append(&grid);

    // Interactive CPU Core Affinity Picker using REAL online CPU IDs + WeakRef chips + actual readback!
    let online_cpus = {
        let ids = state.borrow().snapshot.cpu.online_cpu_ids.clone();
        if ids.is_empty() {
            (0..state.borrow().snapshot.cpu.logical_cores).collect()
        } else {
            ids
        }
    };
    if !online_cpus.is_empty() {
        let aff_card = gtk::Box::new(gtk::Orientation::Vertical, 6);
        aff_card.add_css_class("argus-tip-card");
        let aff_head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let aff_lbl = gtk::Label::new(Some("CPU Core Affinity"));
        aff_lbl.add_css_class("argus-faint");
        aff_lbl.set_hexpand(true);
        aff_lbl.set_xalign(0.0);
        aff_head.append(&aff_lbl);

        let selected_cores: Rc<RefCell<HashSet<usize>>> = Rc::new(RefCell::new(
            if extra.affinity_cores.is_empty() {
                online_cpus.iter().copied().collect()
            } else {
                extra.affinity_cores.iter().copied().collect()
            },
        ));

        // Store WeakRef<gtk::Button> so chips and callbacks NEVER create a strong cycle!
        let chip_weaks: Rc<RefCell<Vec<(usize, glib::WeakRef<gtk::Button>)>>> =
            Rc::new(RefCell::new(Vec::new()));

        let apply_affinity = {
            let sel_c = selected_cores.clone();
            let chips_c = chip_weaks.clone();
            let st_c = state.clone();
            let ref_c = on_refresh.clone();
            Rc::new(move |desired: Vec<usize>| {
                match set_cpu_affinity(target, &desired) {
                    Ok(outcome) => {
                        let actual_set: HashSet<usize> =
                            outcome.actual_cores.iter().copied().collect();
                        *sel_c.borrow_mut() = actual_set.clone();
                        for (cid, wbtn) in chips_c.borrow().iter() {
                            if let Some(btn) = wbtn.upgrade() {
                                if actual_set.contains(cid) {
                                    btn.add_css_class("active");
                                } else {
                                    btn.remove_css_class("active");
                                }
                            }
                        }
                        let msg = if outcome.updated_threads == outcome.total_threads {
                            format!(
                                "Updated CPU affinity ({} cores) across all {} threads of PID {}",
                                outcome.actual_cores.len(),
                                outcome.total_threads,
                                target.pid
                            )
                        } else {
                            format!(
                                "Partially updated CPU affinity ({} cores) on {}/{} threads of PID {} ({} denied)",
                                outcome.actual_cores.len(),
                                outcome.updated_threads,
                                outcome.total_threads,
                                target.pid,
                                outcome.total_threads.saturating_sub(outcome.updated_threads)
                            )
                        };
                        st_c.borrow_mut().status_toast = Some(msg);
                    }
                    Err(err) => {
                        // Keep chips reflecting actual OS affinity on failure!
                        st_c.borrow_mut().status_toast = Some(err);
                    }
                }
                ref_c();
            })
        };

        for (preset_lbl, mode) in [("All", 0), ("Even", 1), ("Odd", 2)] {
            let pb = gtk::Button::with_label(preset_lbl);
            pb.add_css_class("argus-core-chip");
            let cpus = online_cpus.clone();
            let app_c = apply_affinity.clone();
            pb.connect_clicked(move |_| {
                let desired: Vec<usize> = cpus
                    .iter()
                    .copied()
                    .filter(|c| mode == 0 || (mode == 1 && c % 2 == 0) || (mode == 2 && c % 2 == 1))
                    .collect();
                app_c(desired);
            });
            aff_head.append(&pb);
        }
        aff_card.append(&aff_head);

        let core_grid = gtk::Grid::new();
        core_grid.set_row_spacing(3);
        core_grid.set_column_spacing(3);
        let cols = if online_cpus.len() >= 12 { 8 } else { 6 };
        for (idx, &cid) in online_cpus.iter().enumerate() {
            let cb = gtk::Button::with_label(&cid.to_string());
            cb.add_css_class("argus-core-chip");
            if selected_cores.borrow().contains(&cid) {
                cb.add_css_class("active");
            }
            let sel_c = selected_cores.clone();
            let app_c = apply_affinity.clone();
            cb.connect_clicked(move |_| {
                let mut next: Vec<usize> = sel_c.borrow().iter().copied().collect();
                if next.contains(&cid) && next.len() > 1 {
                    next.retain(|&x| x != cid);
                } else if !next.contains(&cid) {
                    next.push(cid);
                }
                next.sort();
                app_c(next);
            });
            core_grid.attach(&cb, (idx % cols) as i32, (idx / cols) as i32, 1, 1);
            chip_weaks.borrow_mut().push((cid, cb.downgrade()));
        }
        aff_card.append(&core_grid);
        container.append(&aff_card);
    }

    if !p.exe_path.is_empty() {
        container.append(&mono_section("Executable", &p.exe_path));
    }
    if !p.cmdline.is_empty() {
        container.append(&mono_section("Command Line", &p.cmdline));
    }
    if !extra.open_files.is_empty() {
        let preview = extra
            .open_files
            .iter()
            .take(10)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        container.append(&mono_section(
            &format!("Open Files ({})", extra.open_files.len()),
            &preview,
        ));
    }

    LiveProcInspectorLabels {
        sub,
        mini,
        freeze_btn,
        eff_btn,
        cpu: cpu_lbl,
        mem: mem_lbl,
        shared_swap: shared_swap_lbl,
        gpu_vram: gpu_vram_lbl,
        threads_fds: threads_fds_lbl,
        prio_lbl,
    }
}

fn mono_section(title: &str, body: &str) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 3);
    b.add_css_class("argus-tip-card");
    let tl = gtk::Label::new(Some(title));
    tl.add_css_class("argus-faint");
    tl.set_xalign(0.0);
    let bl = gtk::Label::new(Some(body));
    bl.add_css_class("argus-mono");
    bl.set_wrap(true);
    bl.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    bl.set_selectable(true);
    bl.set_xalign(0.0);
    b.append(&tl);
    b.append(&bl);
    b
}

fn hw_item(
    icon: &str,
    label: &str,
    value: &str,
    sub: &str,
    dot_class: &str,
    bg_class: &str,
) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    row.add_css_class("argus-hw-row");
    row.set_hexpand(true);
    row.set_halign(gtk::Align::Fill);

    // Fixed-size non-expanding tile locked to left edge so ALL icons align in one straight column!
    let ico_box = gtk::CenterBox::new();
    ico_box.add_css_class("argus-hw-icon");
    ico_box.add_css_class(bg_class);
    ico_box.set_size_request(34, 34);
    ico_box.set_hexpand(false);
    ico_box.set_vexpand(false);
    ico_box.set_halign(gtk::Align::Start);
    ico_box.set_valign(gtk::Align::Start);
    ico_box.set_margin_top(2);

    let img = gtk::Image::from_icon_name(icon);
    img.add_css_class(dot_class);
    img.set_pixel_size(16);
    img.set_hexpand(false);
    img.set_vexpand(false);
    img.set_halign(gtk::Align::Center);
    img.set_valign(gtk::Align::Center);
    ico_box.set_center_widget(Some(&img));

    let col = gtk::Box::new(gtk::Orientation::Vertical, 1);
    col.set_hexpand(true);
    col.set_halign(gtk::Align::Fill);
    let l1 = gtk::Label::new(Some(label));
    l1.add_css_class("argus-faint");
    l1.set_xalign(0.0);
    let l2 = gtk::Label::new(Some(value));
    l2.add_css_class("argus-proc-name");
    l2.set_xalign(0.0);
    l2.set_ellipsize(gtk::pango::EllipsizeMode::End);
    col.append(&l1);
    col.append(&l2);
    if !sub.is_empty() {
        let l3 = gtk::Label::new(Some(sub));
        l3.add_css_class("argus-muted");
        l3.set_xalign(0.0);
        l3.set_wrap(true);
        col.append(&l3);
    }

    row.append(&ico_box);
    row.append(&col);
    row
}

/// Lightweight 60+ FPS VSync chart redraw for Processes page (zero list/layout churn!).
pub fn queue_processes_charts(w: &ProcessesWidgets) {
    if w.vitals_box.is_visible() {
        queue_chart_if_moved(&w.kpi_cpu);
        queue_chart_if_moved(&w.kpi_mem);
        queue_chart_if_moved(&w.kpi_disk);
        queue_chart_if_moved(&w.kpi_net);
        queue_chart_if_moved(&w.kpi_gpu);
    }
    if let Some(ref live) = *w.live_proc_labels.borrow() {
        queue_chart_if_moved(&live.mini);
    }
}

fn make_kpi_card<F>(
    state: Rc<RefCell<AppState>>,
    on_navigate: Rc<dyn Fn(PageId, Option<PerfDevice>)>,
    target: PerfDevice,
    draw_fn: F,
) -> gtk::DrawingArea
where
    F: Fn(&AppState, &gtk::cairo::Context, f64, f64) + 'static,
{
    let area = gtk::DrawingArea::new();
    area.add_css_class("argus-kpi-card");
    area.set_content_height(114);
    area.set_hexpand(true);

    let st_c = state;
    area.set_draw_func(move |area, cr, w, h| {
        begin_chart_draw(area);
        let st = st_c.borrow();
        draw_fn(&st, cr, w as f64, h as f64);
    });

    let click = gtk::GestureClick::new();
    click.connect_pressed(move |_, _, _, _| {
        on_navigate(PageId::Performance, Some(target.clone()));
    });
    area.add_controller(click);
    area
}

fn make_header_col(
    title: &str,
    initial_total: &str,
    col: SortColumn,
    expand: bool,
    width: i32,
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) -> (gtk::Box, gtk::Label, gtk::Button) {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 1);
    if expand {
        b.set_hexpand(true);
    } else {
        b.set_width_request(width);
    }

    let total_lbl = gtk::Label::new(Some(initial_total));
    total_lbl.add_css_class("argus-col-total");
    total_lbl.set_xalign(if expand { 0.0 } else { 1.0 });

    let btn = gtk::Button::with_label(title);
    btn.add_css_class("argus-col-btn");
    btn.set_halign(if expand { gtk::Align::Start } else { gtk::Align::End });
    btn.connect_clicked(move |_| {
        let mut st = state.borrow_mut();
        if st.sort_col == col {
            st.sort_desc = !st.sort_desc;
        } else {
            st.sort_col = col;
            st.sort_desc = col != SortColumn::Name;
        }
        drop(st);
        on_refresh();
    });

    b.append(&total_lbl);
    b.append(&btn);
    (b, total_lbl, btn)
}

fn make_app_icon(icon_name: Option<&str>) -> gtk::Image {
    let img = gtk::Image::new();
    set_icon(&img, icon_name);
    img.set_pixel_size(16);
    img
}

fn set_icon(img: &gtk::Image, icon_name: Option<&str>) {
    match icon_name {
        Some(name) if !name.is_empty() => img.set_icon_name(Some(name)),
        _ => img.set_icon_name(Some("application-x-executable-symbolic")),
    }
}

fn make_badge(text: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    match text {
        "Zombie" | "Mem Growth" => l.add_css_class("argus-badge-danger"),
        "Suspended" | "Low Prio" => l.add_css_class("argus-badge-warn"),
        "Efficiency" => l.add_css_class("argus-badge-ok"),
        _ => l.add_css_class("argus-badge"),
    }
    l
}

fn make_num_label(width: i32) -> gtk::Label {
    let l = gtk::Label::new(None);
    l.set_width_request(width);
    l.set_xalign(1.0);
    l
}

fn set_num_label(l: &gtk::Label, text: &str, heat_alpha: f64, force_dim: bool) {
    l.set_text(text);
    l.remove_css_class("argus-num");
    l.remove_css_class("argus-num-dim");
    for cls in ["heat-1", "heat-2", "heat-3", "heat-4", "heat-5"] {
        l.remove_css_class(cls);
    }
    if force_dim || text.is_empty() || text == "0" || text == "0%" {
        l.add_css_class("argus-num-dim");
    } else {
        l.add_css_class("argus-num");
    }
    if !force_dim {
        if let Some(cls) = heat_class(heat_alpha) {
            l.add_css_class(cls);
        }
    }
}

fn split_rate(bps: f64) -> (String, String) {
    if bps < 1.0 {
        return ("0".to_string(), "B/s".to_string());
    }
    let formatted = format_rate_nonzero(bps);
    if let Some((num, unit)) = formatted.split_once(' ') {
        (num.to_string(), unit.to_string())
    } else {
        (formatted, String::new())
    }
}

pub fn clear_box(b: &gtk::Box) {
    while let Some(child) = b.first_child() {
        b.remove(&child);
    }
}
