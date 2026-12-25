use crate::charts::{begin_chart_draw, queue_chart_if_moved, draw_mini_sparkline, draw_perf_chart};
use crate::pages::processes::clear_box;
use crate::state::{points_vec, span_label, AppState, PerfDevice};
use argus_core::types::SensorCategory;
use argus_view_logic::format::{
    format_bytes, format_count, format_rate_nonzero, format_temp, format_uptime,
};
use argus_view_logic::rate_scale::choose_rate_ceiling;
use gtk::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq, Eq)]
struct PerfViewKey {
    device: PerfDevice,
    cpu_per_core: bool,
    core_ids: Vec<usize>,
    sensor_keys: Vec<String>,
}

struct RailRowHandle {
    device: PerfDevice,
    row: gtk::Box,
    sub_lbl: gtk::Label,
    spark: gtk::DrawingArea,
}

struct LiveDetailHandles {
    main_chart: Option<gtk::DrawingArea>,
    extra_charts: Vec<gtk::DrawingArea>,
    core_labels: Vec<(usize, gtk::Label)>,
    top_summary_labels: Vec<gtk::Label>,
    metric_labels: Vec<gtk::Label>,
}

pub struct PerformanceWidgets {
    pub root: gtk::Box,
    pub rail_box: gtk::Box,
    pub detail_box: gtk::Box,
    rail_sig: RefCell<Vec<String>>,
    rail_handles: RefCell<Vec<RailRowHandle>>,
    detail_key: RefCell<Option<PerfViewKey>>,
    detail_handles: RefCell<Option<LiveDetailHandles>>,
}

pub fn build_performance_page() -> PerformanceWidgets {
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    root.set_margin_start(12);
    root.set_margin_end(12);
    root.set_margin_top(10);
    root.set_margin_bottom(10);
    root.set_hexpand(true);
    root.set_vexpand(true);

    // Fixed-width 248px device rail stays identical across CPU, Memory, Disk, Net, GPU, and Sensors
    let rail_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .width_request(248)
        .max_content_width(248)
        .hexpand(false)
        .vexpand(true)
        .build();
    rail_scroll.add_css_class("argus-card");

    let rail_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
    rail_box.set_margin_start(6);
    rail_box.set_margin_end(6);
    rail_box.set_margin_top(6);
    rail_box.set_margin_bottom(6);
    rail_scroll.set_child(Some(&rail_box));

    let detail_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .hexpand(true)
        .vexpand(true)
        .build();
    detail_scroll.add_css_class("argus-card");

    let detail_box = gtk::Box::new(gtk::Orientation::Vertical, 10);
    detail_box.set_margin_start(16);
    detail_box.set_margin_end(16);
    detail_box.set_margin_top(12);
    detail_box.set_margin_bottom(14);
    detail_scroll.set_child(Some(&detail_box));

    root.append(&rail_scroll);
    root.append(&detail_scroll);

    PerformanceWidgets {
        root,
        rail_box,
        detail_box,
        rail_sig: RefCell::new(Vec::new()),
        rail_handles: RefCell::new(Vec::new()),
        detail_key: RefCell::new(None),
        detail_handles: RefCell::new(None),
    }
}

pub fn refresh_performance_page(
    w: &PerformanceWidgets,
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) {
    {
        let mut st = state.borrow_mut();
        match &st.perf_device {
            PerfDevice::Disk(d) if d.is_empty() => {
                if let Some(first) = st.snapshot.disks.first() {
                    st.perf_device = PerfDevice::Disk(first.name.clone());
                }
            }
            PerfDevice::Network(n) if n.is_empty() => {
                if let Some(first) = st
                    .snapshot
                    .networks
                    .iter()
                    .find(|x| x.is_up)
                    .or_else(|| st.snapshot.networks.first())
                {
                    st.perf_device = PerfDevice::Network(first.name.clone());
                }
            }
            PerfDevice::Gpu(g) if g.is_empty() => {
                if let Some(first) = st.snapshot.gpus.first() {
                    st.perf_device = PerfDevice::Gpu(first.id.clone());
                }
            }
            _ => {}
        }
    }

    // Use stable device & sensor identity keys (never just counts!)
    let (rail_sig, selected, key) = {
        let st = state.borrow();
        let mut sig: Vec<String> = Vec::new();
        for d in &st.snapshot.disks {
            sig.push(format!("d:{}", d.name));
        }
        for n in st
            .snapshot
            .networks
            .iter()
            .filter(|n| n.is_up || n.rx_total_bytes > 0)
        {
            sig.push(format!("n:{}", n.name));
        }
        for g in &st.snapshot.gpus {
            sig.push(format!("g:{}", g.id));
        }

        let core_ids: Vec<usize> = st.snapshot.cpu.per_core.iter().map(|c| c.id).collect();
        let sensor_keys: Vec<String> = st.snapshot.sensors.iter().map(|s| s.key.clone()).collect();
        let key = PerfViewKey {
            device: st.perf_device.clone(),
            cpu_per_core: st.cpu_per_core_view,
            core_ids,
            sensor_keys,
        };
        (sig, st.perf_device.clone(), key)
    };

    if *w.rail_sig.borrow() != rail_sig {
        *w.rail_sig.borrow_mut() = rail_sig;
        rebuild_rail(w, state.clone(), on_refresh.clone());
    }
    update_rail_in_place(w, &state.borrow(), &selected);

    if w.detail_key.borrow().as_ref() != Some(&key) {
        *w.detail_key.borrow_mut() = Some(key.clone());
        state.borrow_mut().perf_hover_x = None;
        clear_box(&w.detail_box);
        let handles = match &key.device {
            PerfDevice::Cpu => build_cpu_detail(&w.detail_box, state.clone(), on_refresh),
            PerfDevice::Memory => build_memory_detail(&w.detail_box, state.clone()),
            PerfDevice::Disk(name) => build_disk_detail(&w.detail_box, name, state.clone()),
            PerfDevice::Network(name) => build_network_detail(&w.detail_box, name, state.clone()),
            PerfDevice::Gpu(id) => build_gpu_detail(&w.detail_box, id, state.clone()),
            PerfDevice::Sensors => build_sensors_detail(&w.detail_box, state.clone()),
        };
        *w.detail_handles.borrow_mut() = Some(handles);
    }

    update_detail_in_place(w, &state.borrow(), &key.device);
}

fn rebuild_rail(
    w: &PerformanceWidgets,
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) {
    clear_box(&w.rail_box);
    let mut handles = Vec::new();
    let st = state.borrow();
    let s = &st.snapshot;

    handles.push(make_rail_row(
        "CPU",
        PerfDevice::Cpu,
        state.clone(),
        on_refresh.clone(),
        |st, cr, w, h| {
            let hist = points_vec(&st.cpu_hist);
            draw_mini_sparkline(cr, w, h, &hist, 100.0, st.chart_time_window(), st.palette.cpu, &st.palette);
        },
    ));

    handles.push(make_rail_row(
        "Memory",
        PerfDevice::Memory,
        state.clone(),
        on_refresh.clone(),
        |st, cr, w, h| {
            let hist = points_vec(&st.mem_hist);
            draw_mini_sparkline(cr, w, h, &hist, 100.0, st.chart_time_window(), st.palette.mem, &st.palette);
        },
    ));

    for (i, d) in s.disks.iter().enumerate() {
        let dname = d.name.clone();
        let dname_draw = dname.clone();
        handles.push(make_rail_row(
            &format!("Disk {i} ({dname})"),
            PerfDevice::Disk(dname),
            state.clone(),
            on_refresh.clone(),
            move |st, cr, w, h| {
                let hist = st
                    .disk_read_hist
                    .get(&dname_draw)
                    .map(points_vec)
                    .unwrap_or_default();
                let peak = hist.iter().map(|p| p.val).fold(0.0f64, f64::max);
                let ceil = choose_rate_ceiling(peak, 10_485_760.0);
                draw_mini_sparkline(cr, w, h, &hist, ceil, st.chart_time_window(), st.palette.disk, &st.palette);
            },
        ));
    }

    for n in s.networks.iter().filter(|n| n.is_up || n.rx_total_bytes > 0) {
        let nname = n.name.clone();
        let nname_draw = nname.clone();
        handles.push(make_rail_row(
            &format!("{} ({nname})", n.kind),
            PerfDevice::Network(nname),
            state.clone(),
            on_refresh.clone(),
            move |st, cr, w, h| {
                let hist = st
                    .net_rx_hist
                    .get(&nname_draw)
                    .map(points_vec)
                    .unwrap_or_default();
                let peak = hist.iter().map(|p| p.val).fold(0.0f64, f64::max);
                let ceil = choose_rate_ceiling(peak, 5_242_880.0);
                draw_mini_sparkline(cr, w, h, &hist, ceil, st.chart_time_window(), st.palette.net, &st.palette);
            },
        ));
    }

    for (i, g) in s.gpus.iter().enumerate() {
        let gid = g.id.clone();
        let gid_draw = gid.clone();
        handles.push(make_rail_row(
            &format!("GPU {i} ({})", g.vendor),
            PerfDevice::Gpu(gid),
            state.clone(),
            on_refresh.clone(),
            move |st, cr, w, h| {
                let hist = st
                    .gpu_hist
                    .get(&gid_draw)
                    .map(points_vec)
                    .unwrap_or_default();
                draw_mini_sparkline(cr, w, h, &hist, 100.0, st.chart_time_window(), st.palette.gpu, &st.palette);
            },
        ));
    }

    // Real max-temperature trend on the Sensors & Fans rail sparkline (NOT fake flat 50.0!)
    handles.push(make_rail_row(
        "Sensors & Fans",
        PerfDevice::Sensors,
        state.clone(),
        on_refresh,
        |st, cr, w, h| {
            let hist = points_vec(&st.sensor_max_temp_hist);
            draw_mini_sparkline(cr, w, h, &hist, 110.0, st.chart_time_window(), st.palette.temp, &st.palette);
        },
    ));

    for h in &handles {
        w.rail_box.append(&h.row);
    }
    *w.rail_handles.borrow_mut() = handles;
}

fn update_rail_in_place(w: &PerformanceWidgets, st: &AppState, selected: &PerfDevice) {
    let s = &st.snapshot;
    for h in w.rail_handles.borrow().iter() {
        if &h.device == selected {
            h.row.add_css_class("selected");
        } else {
            h.row.remove_css_class("selected");
        }
        let text = match &h.device {
            PerfDevice::Cpu => format!("{:.0}% · {:.2} GHz", s.cpu.usage_pct, s.cpu.freq_ghz),
            PerfDevice::Memory => format!(
                "{} / {} ({:.0}%)",
                format_bytes(s.memory.used_bytes),
                format_bytes(s.memory.total_bytes),
                s.memory.usage_pct
            ),
            PerfDevice::Disk(name) => s
                .disks
                .iter()
                .find(|d| &d.name == name)
                .map(|d| {
                    format!(
                        "{:.0}% · {}",
                        d.active_pct,
                        format_rate_nonzero(d.read_bps + d.write_bps)
                    )
                })
                .unwrap_or_default(),
            PerfDevice::Network(name) => s
                .networks
                .iter()
                .find(|n| &n.name == name)
                .map(|n| {
                    format!(
                        "R: {} · S: {}",
                        format_rate_nonzero(n.rx_bps),
                        format_rate_nonzero(n.tx_bps)
                    )
                })
                .unwrap_or_default(),
            PerfDevice::Gpu(id) => s
                .gpus
                .iter()
                .find(|g| &g.id == id)
                .map(|g| {
                    let pct = g
                        .usage_pct
                        .map(|v| format!("{:.0}%", v))
                        .unwrap_or_else(|| "N/A".to_string());
                    let temp = g
                        .temp_edge_c
                        .map(|t| format!(" · {}", format_temp(t, st.prefs.fahrenheit)))
                        .unwrap_or_default();
                    format!("{pct}{temp}")
                })
                .unwrap_or_default(),
            PerfDevice::Sensors => {
                let max_t = st
                    .sensor_max_temp_hist
                    .back()
                    .map(|p| format!(" · Peak {}", format_temp(p.val, st.prefs.fahrenheit)))
                    .unwrap_or_default();
                format!("{} sensors{max_t}", s.sensors.len())
            }
        };
        h.sub_lbl.set_text(&text);
        h.spark.queue_draw();
    }
}

fn update_detail_in_place(w: &PerformanceWidgets, st: &AppState, device: &PerfDevice) {
    let handles_ref = w.detail_handles.borrow();
    let Some(h) = handles_ref.as_ref() else {
        return;
    };

    if let Some(ref c) = h.main_chart {
        c.queue_draw();
    }
    for ec in &h.extra_charts {
        ec.queue_draw();
    }

    match device {
        PerfDevice::Cpu => {
            let cpu = &st.snapshot.cpu;
            let top_vals = cpu_top_summary_values(st);
            for (lbl, (_, v)) in h.top_summary_labels.iter().zip(top_vals.iter()) {
                lbl.set_text(v);
            }
            for (cid, lbl) in &h.core_labels {
                if let Some(core) = cpu.per_core.iter().find(|c| c.id == *cid) {
                    lbl.set_text(&format!("{:.0}% · {:.2} GHz", core.usage_pct, core.freq_ghz));
                }
            }
            let vals = cpu_metric_values(st);
            for (lbl, (_, v)) in h.metric_labels.iter().zip(vals.iter()) {
                lbl.set_text(v);
            }
        }
        PerfDevice::Memory => {
            let vals = memory_metric_values(st);
            for (lbl, (_, v)) in h.metric_labels.iter().zip(vals.iter()) {
                lbl.set_text(v);
            }
        }
        PerfDevice::Disk(name) => {
            if let Some(d) = st.snapshot.disks.iter().find(|x| &x.name == name) {
                let vals = disk_metric_values(d, st.prefs.fahrenheit);
                for (lbl, (_, v)) in h.metric_labels.iter().zip(vals.iter()) {
                    lbl.set_text(v);
                }
            }
        }
        PerfDevice::Network(name) => {
            if let Some(n) = st.snapshot.networks.iter().find(|x| &x.name == name) {
                let vals = network_metric_values(n);
                for (lbl, (_, v)) in h.metric_labels.iter().zip(vals.iter()) {
                    lbl.set_text(v);
                }
            }
        }
        PerfDevice::Gpu(id) => {
            if let Some(g) = st.snapshot.gpus.iter().find(|x| &x.id == id) {
                let vals = gpu_metric_values(g, st.prefs.fahrenheit);
                for (lbl, (_, v)) in h.metric_labels.iter().zip(vals.iter()) {
                    lbl.set_text(v);
                }
            }
        }
        PerfDevice::Sensors => {
            let vals = sensor_metric_values(st);
            for (lbl, (_, v)) in h.metric_labels.iter().zip(vals.iter()) {
                lbl.set_text(v);
            }
        }
    }
}

/// Uses WeakRef to `area` so motion controllers NEVER form a strong reference cycle!
fn attach_chart_hover(area: &gtk::DrawingArea, state: Rc<RefCell<AppState>>) {
    let motion = gtk::EventControllerMotion::new();
    {
        let st_c = state.clone();
        let aw = area.downgrade();
        motion.connect_motion(move |_, x, _| {
            st_c.borrow_mut().perf_hover_x = Some(x);
            if let Some(a) = aw.upgrade() {
                a.queue_draw();
            }
        });
    }
    {
        let st_c = state;
        let aw = area.downgrade();
        motion.connect_leave(move |_| {
            st_c.borrow_mut().perf_hover_x = None;
            if let Some(a) = aw.upgrade() {
                a.queue_draw();
            }
        });
    }
    area.add_controller(motion);
}

fn build_cpu_detail(
    container: &gtk::Box,
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) -> LiveDetailHandles {
    let st = state.borrow();
    let cpu = &st.snapshot.cpu;

    let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let titles = gtk::Box::new(gtk::Orientation::Vertical, 2);
    titles.set_hexpand(true);
    let t = gtk::Label::new(Some("CPU"));
    t.add_css_class("argus-page-title");
    t.set_xalign(0.0);
    let sub = gtk::Label::new(Some(&cpu.model));
    sub.add_css_class("argus-muted");
    sub.set_xalign(0.0);
    titles.append(&t);
    titles.append(&sub);
    head.append(&titles);

    let toggle = gtk::Button::with_label(if st.cpu_per_core_view {
        "Overall Chart"
    } else {
        "Logical Processors Grid"
    });
    toggle.add_css_class("argus-btn");
    {
        let st_c = state.clone();
        let ref_c = on_refresh;
        toggle.connect_clicked(move |_| {
            let mut s = st_c.borrow_mut();
            s.cpu_per_core_view = !s.cpu_per_core_view;
            drop(s);
            ref_c();
        });
    }
    head.append(&toggle);
    container.append(&head);

    // Compact live summary KPI strip ABOVE the chart (visible immediately without scrolling!)
    let summary_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    summary_bar.set_homogeneous(true);
    let mut top_summary_labels = Vec::new();
    for (k, v) in cpu_top_summary_values(&st) {
        let card = gtk::Box::new(gtk::Orientation::Vertical, 1);
        card.add_css_class("argus-tip-card");
        let kl = gtk::Label::new(Some(&k));
        kl.add_css_class("argus-faint");
        kl.set_xalign(0.0);
        let vl = gtk::Label::new(Some(&v));
        vl.add_css_class("argus-col-total");
        vl.set_xalign(0.0);
        card.append(&kl);
        card.append(&vl);
        summary_bar.append(&card);
        top_summary_labels.push(vl);
    }
    container.append(&summary_bar);

    let chart = gtk::DrawingArea::new();
    chart.set_content_height(if st.cpu_per_core_view { 150 } else { 240 });
    chart.set_hexpand(true);
    {
        let st_c = state.clone();
        chart.set_draw_func(move |area, cr, w, h| {
            begin_chart_draw(area);
            let st = st_c.borrow();
            let primary = points_vec(&st.cpu_hist);
            let kernel = if st.prefs.show_kernel_time {
                Some(points_vec(&st.cpu_kern_hist))
            } else {
                None
            };
            let span = span_label(&primary);
            let bottom_lbl = format!("{span} · Dashed = Kernel · Hover to inspect");
            let fmt = |v: f64| format!("{:.1}%", v);
            draw_perf_chart(
                cr,
                w as f64,
                h as f64,
                &primary,
                kernel.as_deref(),
                "Kernel",
                100.0,
                st.chart_time_window(),
                st.palette.cpu,
                Some(st.palette.cpu),
                true,
                "100%",
                &bottom_lbl,
                st.perf_hover_x,
                Some(&fmt),
                &st.palette,
            );
        });
    }
    attach_chart_hover(&chart, state.clone());
    container.append(&chart);

    let mut extra_charts = Vec::new();
    let mut core_labels = Vec::new();

    if st.cpu_per_core_view && !cpu.per_core.is_empty() {
        let cols = if cpu.per_core.len() >= 16 {
            6
        } else if cpu.per_core.len() >= 8 {
            4
        } else {
            2
        };
        let grid = gtk::Grid::new();
        grid.set_row_spacing(5);
        grid.set_column_spacing(5);
        grid.set_column_homogeneous(true);

        for (idx, core) in cpu.per_core.iter().enumerate() {
            let cid = core.id;
            let tile = gtk::Box::new(gtk::Orientation::Vertical, 2);
            tile.add_css_class("argus-tip-card");
            let th = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            let cl = gtk::Label::new(Some(&format!("CPU {cid}")));
            cl.add_css_class("argus-muted");
            cl.set_hexpand(true);
            cl.set_xalign(0.0);
            let vl = gtk::Label::new(Some(&format!(
                "{:.0}% · {:.2} GHz",
                core.usage_pct, core.freq_ghz
            )));
            vl.add_css_class("argus-faint");
            th.append(&cl);
            th.append(&vl);
            tile.append(&th);

            let area = gtk::DrawingArea::new();
            area.set_content_height(36);
            area.set_hexpand(true);
            let st_c = state.clone();
            area.set_draw_func(move |area, cr, w, h| {
                begin_chart_draw(area);
                let st = st_c.borrow();
                let hist = st
                    .core_hist
                    .get(&cid)
                    .map(points_vec)
                    .unwrap_or_default();
                draw_mini_sparkline(cr, w as f64, h as f64, &hist, 100.0, st.chart_time_window(), st.palette.cpu, &st.palette);
            });
            tile.append(&area);
            grid.attach(&tile, (idx % cols) as i32, (idx / cols) as i32, 1, 1);
            core_labels.push((cid, vl));
            extra_charts.push(area);
        }
        container.append(&grid);
    }

    let (grid, metric_labels) = build_metrics_grid(&cpu_metric_values(&st));
    container.append(&grid);

    LiveDetailHandles {
        main_chart: Some(chart),
        extra_charts,
        core_labels,
        top_summary_labels,
        metric_labels,
    }
}

fn build_memory_detail(container: &gtk::Box, state: Rc<RefCell<AppState>>) -> LiveDetailHandles {
    let st = state.borrow();

    let t = gtk::Label::new(Some("Memory & Zram"));
    t.add_css_class("argus-page-title");
    t.set_xalign(0.0);
    container.append(&t);

    let sub = gtk::Label::new(Some(&st.snapshot.hardware.memory_summary));
    sub.add_css_class("argus-muted");
    sub.set_xalign(0.0);
    container.append(&sub);

    let chart = gtk::DrawingArea::new();
    chart.set_content_height(220);
    chart.set_hexpand(true);
    {
        let st_c = state.clone();
        chart.set_draw_func(move |area, cr, w, h| {
            begin_chart_draw(area);
            let st = st_c.borrow();
            let hist = points_vec(&st.mem_hist);
            let top_lbl = format_bytes(st.snapshot.memory.total_bytes);
            let tot = st.snapshot.memory.total_bytes as f64;
            let span = span_label(&hist);
            let bottom_lbl = format!("{span} · Hover to inspect");
            let fmt = |pct: f64| format!("{} ({:.0}%)", format_bytes((tot * pct / 100.0) as u64), pct);
            draw_perf_chart(
                cr,
                w as f64,
                h as f64,
                &hist,
                None,
                "",
                100.0,
                st.chart_time_window(),
                st.palette.mem,
                None,
                false,
                &top_lbl,
                &bottom_lbl,
                st.perf_hover_x,
                Some(&fmt),
                &st.palette,
            );
        });
    }
    attach_chart_hover(&chart, state.clone());
    container.append(&chart);

    let bar = gtk::DrawingArea::new();
    bar.set_content_height(24);
    bar.set_hexpand(true);
    {
        let st_c = state.clone();
        bar.set_draw_func(move |_, cr, w, h| {
            let st = st_c.borrow();
            let m = &st.snapshot.memory;
            let tot = m.total_bytes.max(1) as f64;
            let used_f = m.used_bytes as f64 / tot;
            let cache_f = m.cached_bytes as f64 / tot;
            let buf_f = m.buffers_bytes as f64 / tot;
            let w = w as f64;
            let h = h as f64;
            crate::charts::rounded_rect(cr, 0.5, 0.5, w - 1.0, h - 1.0, 5.0);
            cr.set_source_rgba(
                st.palette.chart_surface.r,
                st.palette.chart_surface.g,
                st.palette.chart_surface.b,
                1.0,
            );
            let _ = cr.fill();
            let mut x = 1.0;
            for (frac, col) in [
                (used_f, st.palette.mem),
                (cache_f.min((1.0 - used_f).max(0.0)), st.palette.cpu),
                (buf_f.min((1.0 - used_f - cache_f).max(0.0)), st.palette.net),
            ] {
                let sw = (w - 2.0) * frac.clamp(0.0, 1.0);
                if sw > 1.0 {
                    cr.rectangle(x, 2.0, sw, h - 4.0);
                    cr.set_source_rgba(col.r, col.g, col.b, 0.82);
                    let _ = cr.fill();
                    x += sw;
                }
            }
        });
    }
    container.append(&bar);

    let (grid, metric_labels) = build_metrics_grid(&memory_metric_values(&st));
    container.append(&grid);

    LiveDetailHandles {
        main_chart: Some(chart),
        extra_charts: vec![bar],
        core_labels: Vec::new(),
        top_summary_labels: Vec::new(),
        metric_labels,
    }
}

fn build_disk_detail(container: &gtk::Box, name: &str, state: Rc<RefCell<AppState>>) -> LiveDetailHandles {
    let st = state.borrow();
    let Some(d) = st.snapshot.disks.iter().find(|x| x.name == name) else {
        return empty_handles();
    };

    let t = gtk::Label::new(Some(&format!("Disk ({})", d.name)));
    t.add_css_class("argus-page-title");
    t.set_xalign(0.0);
    container.append(&t);

    let sub = gtk::Label::new(Some(&format!(
        "{} · {} · {}",
        d.model,
        d.transport,
        format_bytes(d.size_bytes)
    )));
    sub.add_css_class("argus-muted");
    sub.set_xalign(0.0);
    container.append(&sub);

    let chart = gtk::DrawingArea::new();
    chart.set_content_height(220);
    chart.set_hexpand(true);
    {
        let st_c = state.clone();
        let dname = name.to_string();
        chart.set_draw_func(move |area, cr, w, h| {
            begin_chart_draw(area);
            let st = st_c.borrow();
            let r_hist = st.disk_read_hist.get(&dname).map(points_vec).unwrap_or_default();
            let w_hist = st.disk_write_hist.get(&dname).map(points_vec).unwrap_or_default();
            let peak = r_hist
                .iter()
                .chain(w_hist.iter())
                .map(|p| p.val)
                .fold(0.0f64, f64::max);
            let ceil = choose_rate_ceiling(peak, 52_428_800.0);
            let top = format_rate_nonzero(ceil);
            let span = span_label(&r_hist);
            let bottom = format!("{span} · Solid = Read · Dashed = Write · Hover to inspect");
            let fmt = |v: f64| format_rate_nonzero(v);
            draw_perf_chart(
                cr,
                w as f64,
                h as f64,
                &r_hist,
                Some(&w_hist),
                "Write",
                ceil,
                st.chart_time_window(),
                st.palette.disk,
                Some(st.palette.accent),
                true,
                &top,
                &bottom,
                st.perf_hover_x,
                Some(&fmt),
                &st.palette,
            );
        });
    }
    attach_chart_hover(&chart, state.clone());
    container.append(&chart);

    let (grid, metric_labels) = build_metrics_grid(&disk_metric_values(d, st.prefs.fahrenheit));
    container.append(&grid);

    LiveDetailHandles {
        main_chart: Some(chart),
        extra_charts: Vec::new(),
        core_labels: Vec::new(),
        top_summary_labels: Vec::new(),
        metric_labels,
    }
}

fn build_network_detail(
    container: &gtk::Box,
    name: &str,
    state: Rc<RefCell<AppState>>,
) -> LiveDetailHandles {
    let st = state.borrow();
    let Some(n) = st.snapshot.networks.iter().find(|x| x.name == name) else {
        return empty_handles();
    };

    let t = gtk::Label::new(Some(&format!("{} ({})", n.kind, n.name)));
    t.add_css_class("argus-page-title");
    t.set_xalign(0.0);
    container.append(&t);

    let chart = gtk::DrawingArea::new();
    chart.set_content_height(220);
    chart.set_hexpand(true);
    {
        let st_c = state.clone();
        let nname = name.to_string();
        chart.set_draw_func(move |area, cr, w, h| {
            begin_chart_draw(area);
            let st = st_c.borrow();
            let rx = st.net_rx_hist.get(&nname).map(points_vec).unwrap_or_default();
            let tx = st.net_tx_hist.get(&nname).map(points_vec).unwrap_or_default();
            let peak = rx
                .iter()
                .chain(tx.iter())
                .map(|p| p.val)
                .fold(0.0f64, f64::max);
            let ceil = choose_rate_ceiling(peak, 10_485_760.0);
            let top = format_rate_nonzero(ceil);
            let span = span_label(&rx);
            let bottom = format!("{span} · Solid = RX · Dashed = TX · Hover to inspect");
            let fmt = |v: f64| format_rate_nonzero(v);
            draw_perf_chart(
                cr,
                w as f64,
                h as f64,
                &rx,
                Some(&tx),
                "TX",
                ceil,
                st.chart_time_window(),
                st.palette.net,
                Some(st.palette.cpu),
                true,
                &top,
                &bottom,
                st.perf_hover_x,
                Some(&fmt),
                &st.palette,
            );
        });
    }
    attach_chart_hover(&chart, state.clone());
    container.append(&chart);

    let (grid, metric_labels) = build_metrics_grid(&network_metric_values(n));
    container.append(&grid);

    LiveDetailHandles {
        main_chart: Some(chart),
        extra_charts: Vec::new(),
        core_labels: Vec::new(),
        top_summary_labels: Vec::new(),
        metric_labels,
    }
}

fn build_gpu_detail(container: &gtk::Box, id: &str, state: Rc<RefCell<AppState>>) -> LiveDetailHandles {
    let st = state.borrow();
    let Some(g) = st.snapshot.gpus.iter().find(|x| x.id == id) else {
        return empty_handles();
    };

    let t = gtk::Label::new(Some(&g.name));
    t.add_css_class("argus-page-title");
    t.set_xalign(0.0);
    container.append(&t);

    let sub = gtk::Label::new(Some(&format!(
        "{} · Driver: {} · {}",
        g.vendor,
        g.driver,
        g.pcie_gen.as_deref().unwrap_or("PCIe")
    )));
    sub.add_css_class("argus-muted");
    sub.set_xalign(0.0);
    container.append(&sub);

    let chart = gtk::DrawingArea::new();
    chart.set_content_height(220);
    chart.set_hexpand(true);
    {
        let st_c = state.clone();
        let gid = id.to_string();
        chart.set_draw_func(move |area, cr, w, h| {
            begin_chart_draw(area);
            let st = st_c.borrow();
            let hist = st.gpu_hist.get(&gid).map(points_vec).unwrap_or_default();
            let span = span_label(&hist);
            let bottom = if hist.is_empty() {
                "GPU busy percentage not exposed by this driver".to_string()
            } else {
                format!("{span} · GPU Utilization · Hover to inspect")
            };
            let fmt = |v: f64| format!("{:.0}%", v);
            draw_perf_chart(
                cr,
                w as f64,
                h as f64,
                &hist,
                None,
                "",
                100.0,
                st.chart_time_window(),
                st.palette.gpu,
                None,
                false,
                "100%",
                &bottom,
                st.perf_hover_x,
                Some(&fmt),
                &st.palette,
            );
        });
    }
    attach_chart_hover(&chart, state.clone());
    container.append(&chart);

    let (grid, metric_labels) = build_metrics_grid(&gpu_metric_values(g, st.prefs.fahrenheit));
    container.append(&grid);

    LiveDetailHandles {
        main_chart: Some(chart),
        extra_charts: Vec::new(),
        core_labels: Vec::new(),
        top_summary_labels: Vec::new(),
        metric_labels,
    }
}

fn build_sensors_detail(container: &gtk::Box, state: Rc<RefCell<AppState>>) -> LiveDetailHandles {
    let st = state.borrow();
    let t = gtk::Label::new(Some("Hardware Sensors & Fans"));
    t.add_css_class("argus-page-title");
    t.set_xalign(0.0);
    container.append(&t);

    let sub = gtk::Label::new(Some(
        "Direct live Linux /sys/class/hwmon & power_supply telemetry — zero kernel drivers needed.",
    ));
    sub.add_css_class("argus-muted");
    sub.set_xalign(0.0);
    container.append(&sub);

    let (grid, metric_labels) = build_metrics_grid(&sensor_metric_values(&st));
    container.append(&grid);

    LiveDetailHandles {
        main_chart: None,
        extra_charts: Vec::new(),
        core_labels: Vec::new(),
        top_summary_labels: Vec::new(),
        metric_labels,
    }
}

fn cpu_top_summary_values(st: &AppState) -> Vec<(String, String)> {
    let cpu = &st.snapshot.cpu;
    let temp_str = cpu
        .temp_c
        .map(|t| format_temp(t, st.prefs.fahrenheit))
        .unwrap_or_else(|| "—".to_string());
    let power_str = cpu
        .power_w
        .map(|w| format!("{:.1} W", w))
        .unwrap_or_else(|| "—".to_string());
    vec![
        ("Utilization".into(), format!("{:.1}%", cpu.usage_pct)),
        ("Speed".into(), format!("{:.2} GHz", cpu.freq_ghz)),
        ("Temperature".into(), temp_str),
        ("Package Power".into(), power_str),
    ]
}

fn cpu_metric_values(st: &AppState) -> Vec<(String, String)> {
    let cpu = &st.snapshot.cpu;
    vec![
        ("Kernel Time".into(), format!("{:.1}%", cpu.kernel_pct)),
        ("I/O Wait".into(), format!("{:.1}%", cpu.iowait_pct)),
        (
            "Load Average".into(),
            format!(
                "{:.2}, {:.2}, {:.2}",
                cpu.load_avg[0], cpu.load_avg[1], cpu.load_avg[2]
            ),
        ),
        (
            "Cores / Threads".into(),
            format!("{} / {}", cpu.physical_cores, cpu.logical_cores),
        ),
        ("Processes".into(), st.snapshot.processes.len().to_string()),
        ("Threads".into(), format_count(st.snapshot.total_threads)),
        ("Uptime".into(), format_uptime(st.snapshot.uptime_secs)),
        (
            "Context Sw/s".into(),
            format_count(cpu.context_switches_per_sec as u64),
        ),
        ("Interrupts/s".into(), format_count(cpu.interrupts_per_sec as u64)),
    ]
}

fn memory_metric_values(st: &AppState) -> Vec<(String, String)> {
    let m = &st.snapshot.memory;
    let psi = m
        .pressure_some_avg10
        .map(|v| format!("{:.2}%", v))
        .unwrap_or_else(|| "Unavailable".to_string());
    vec![
        (
            "In Use".into(),
            format!("{} ({:.1}%)", format_bytes(m.used_bytes), m.usage_pct),
        ),
        ("Available".into(), format_bytes(m.available_bytes)),
        ("Cached".into(), format_bytes(m.cached_bytes)),
        ("Buffers".into(), format_bytes(m.buffers_bytes)),
        ("Shared (Shmem)".into(), format_bytes(m.shared_bytes)),
        ("Kernel Slab".into(), format_bytes(m.slab_bytes)),
        (
            "Swap Used".into(),
            format!(
                "{} / {}",
                format_bytes(m.swap_used_bytes),
                format_bytes(m.swap_total_bytes)
            ),
        ),
        (
            "Zram (Data / Alloc)".into(),
            format!(
                "{} / {}",
                format_bytes(m.zram_compr_bytes),
                format_bytes(m.zram_mem_used_bytes)
            ),
        ),
        ("Memory PSI (10s)".into(), psi),
    ]
}

fn disk_metric_values(d: &argus_core::types::DiskSnapshot, fahr: bool) -> Vec<(String, String)> {
    let temp = d
        .temp_c
        .map(|t| format_temp(t, fahr))
        .unwrap_or_else(|| "—".to_string());
    let fs_info = if d.fs_total_bytes > 0 {
        format!(
            "{} / {}",
            format_bytes(d.fs_used_bytes),
            format_bytes(d.fs_total_bytes)
        )
    } else {
        "—".to_string()
    };
    vec![
        ("Active Time".into(), format!("{:.0}%", d.active_pct)),
        ("Read Speed".into(), format_rate_nonzero(d.read_bps)),
        ("Write Speed".into(), format_rate_nonzero(d.write_bps)),
        (
            "Read / Write IOPS".into(),
            format!("{:.0} / {:.0}", d.read_iops, d.write_iops),
        ),
        ("Temperature".into(), temp),
        ("Controller State".into(), d.controller_state.clone()),
        (
            "Mountpoints".into(),
            if d.mount_points.is_empty() {
                "Unmounted".into()
            } else {
                d.mount_points.join(", ")
            },
        ),
        ("Filesystem Used".into(), fs_info),
    ]
}

fn network_metric_values(n: &argus_core::types::NetworkSnapshot) -> Vec<(String, String)> {
    let speed = n
        .link_speed_mbps
        .map(|s| format!("{s} Mbps"))
        .unwrap_or_else(|| "—".to_string());
    vec![
        ("Receive (RX)".into(), format_rate_nonzero(n.rx_bps)),
        ("Send (TX)".into(), format_rate_nonzero(n.tx_bps)),
        ("Link Speed".into(), speed),
        (
            "Status".into(),
            if n.is_up { "Connected".into() } else { "Down".into() },
        ),
        (
            "IPv4".into(),
            if n.ipv4.is_empty() { "—".into() } else { n.ipv4.join(", ") },
        ),
        (
            "IPv6".into(),
            n.ipv6.first().cloned().unwrap_or_else(|| "—".into()),
        ),
        ("MAC Address".into(), n.mac.clone()),
        (
            "Session RX / TX".into(),
            format!("{} / {}", format_bytes(n.rx_total_bytes), format_bytes(n.tx_total_bytes)),
        ),
    ]
}

fn gpu_metric_values(g: &argus_core::types::GpuSnapshot, fahr: bool) -> Vec<(String, String)> {
    let fmt_opt_temp = |o: Option<f64>| {
        o.map(|v| format_temp(v, fahr))
            .unwrap_or_else(|| "—".to_string())
    };
    let power = match (g.power_w, g.power_cap_w) {
        (Some(w), Some(cap)) => format!("{:.1} W / {:.0} W", w, cap),
        (Some(w), None) => format!("{:.1} W", w),
        _ => "—".to_string(),
    };
    let vram = if g.vram_total_bytes > 0 {
        format!(
            "{} / {}",
            format_bytes(g.vram_used_bytes),
            format_bytes(g.vram_total_bytes)
        )
    } else {
        "Shared".to_string()
    };
    let util = g
        .usage_pct
        .map(|v| format!("{:.0}%", v))
        .unwrap_or_else(|| "Unsupported".to_string());
    vec![
        ("Utilization".into(), util),
        ("Dedicated VRAM".into(), vram),
        ("Power Draw".into(), power),
        ("Edge Temp".into(), fmt_opt_temp(g.temp_edge_c)),
        ("Hotspot / Junction".into(), fmt_opt_temp(g.temp_junction_c)),
        ("VRAM Temp".into(), fmt_opt_temp(g.temp_mem_c)),
        (
            "Core Clock".into(),
            g.sclk_mhz
                .map(|m| format!("{:.0} MHz", m))
                .unwrap_or_else(|| "—".into()),
        ),
        (
            "Memory Clock".into(),
            g.mclk_mhz
                .map(|m| format!("{:.0} MHz", m))
                .unwrap_or_else(|| "—".into()),
        ),
        (
            "Fan Speed".into(),
            g.fan_rpm
                .map(|r| format!("{r} RPM"))
                .unwrap_or_else(|| "—".into()),
        ),
    ]
}

fn sensor_metric_values(st: &AppState) -> Vec<(String, String)> {
    let order = [
        SensorCategory::Temperature,
        SensorCategory::Fan,
        SensorCategory::Power,
        SensorCategory::Battery,
        SensorCategory::Frequency,
        SensorCategory::Voltage,
    ];
    let mut out = Vec::new();
    for cat in order {
        for r in st.snapshot.sensors.iter().filter(|s| s.category == cat) {
            let val = if r.category == SensorCategory::Temperature {
                format_temp(r.value, st.prefs.fahrenheit)
            } else if r.category == SensorCategory::Fan || r.category == SensorCategory::Battery {
                format!("{:.0} {}", r.value, r.unit)
            } else {
                format!("{:.2} {}", r.value, r.unit)
            };
            out.push((format!("{} · {}", r.chip, r.label), val));
        }
    }
    out
}

fn build_metrics_grid(items: &[(String, String)]) -> (gtk::Grid, Vec<gtk::Label>) {
    let grid = gtk::Grid::new();
    grid.set_row_spacing(7);
    grid.set_column_spacing(9);
    grid.set_column_homogeneous(true);
    let mut labels = Vec::with_capacity(items.len());
    for (i, (k, v)) in items.iter().enumerate() {
        let card = gtk::Box::new(gtk::Orientation::Vertical, 2);
        card.add_css_class("argus-tip-card");
        let kl = gtk::Label::new(Some(k));
        kl.add_css_class("argus-faint");
        kl.set_xalign(0.0);
        kl.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let vl = gtk::Label::new(Some(v));
        vl.add_css_class("argus-col-total");
        vl.set_xalign(0.0);
        vl.set_ellipsize(gtk::pango::EllipsizeMode::End);
        card.append(&kl);
        card.append(&vl);
        grid.attach(&card, (i % 3) as i32, (i / 3) as i32, 1, 1);
        labels.push(vl);
    }
    (grid, labels)
}

fn make_rail_row<F>(
    title: &str,
    target: PerfDevice,
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
    draw_fn: F,
) -> RailRowHandle
where
    F: Fn(&AppState, &gtk::cairo::Context, f64, f64) + 'static,
{
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.add_css_class("argus-rail-item");

    let spark = gtk::DrawingArea::new();
    spark.set_content_width(48);
    spark.set_content_height(32);
    {
        let st_c = state.clone();
        spark.set_draw_func(move |area, cr, w, h| {
            begin_chart_draw(area);
            let st = st_c.borrow();
            draw_fn(&st, cr, w as f64, h as f64);
        });
    }

    let col = gtk::Box::new(gtk::Orientation::Vertical, 1);
    col.set_hexpand(true);
    let l1 = gtk::Label::new(Some(title));
    l1.add_css_class("argus-proc-name");
    l1.set_xalign(0.0);
    l1.set_ellipsize(gtk::pango::EllipsizeMode::End);
    l1.set_max_width_chars(21);
    let sub_lbl = gtk::Label::new(Some("—"));
    sub_lbl.add_css_class("argus-faint");
    sub_lbl.set_xalign(0.0);
    sub_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    sub_lbl.set_max_width_chars(24);
    col.append(&l1);
    col.append(&sub_lbl);

    row.append(&spark);
    row.append(&col);

    let click = gtk::GestureClick::new();
    let dev_c = target.clone();
    click.connect_pressed(move |_, _, _, _| {
        state.borrow_mut().perf_device = dev_c.clone();
        on_refresh();
    });
    row.add_controller(click);

    RailRowHandle {
        device: target,
        row,
        sub_lbl,
        spark,
    }
}

fn empty_handles() -> LiveDetailHandles {
    LiveDetailHandles {
        main_chart: None,
        extra_charts: Vec::new(),
        core_labels: Vec::new(),
        top_summary_labels: Vec::new(),
        metric_labels: Vec::new(),
    }
}

/// Lightweight 60+ FPS VSync chart redraw for Performance page (zero layout/widget churn!).
pub fn queue_performance_charts(w: &PerformanceWidgets) {
    for h in w.rail_handles.borrow().iter() {
        queue_chart_if_moved(&h.spark);
    }
    if let Some(ref det) = *w.detail_handles.borrow() {
        if let Some(ref c) = det.main_chart {
            queue_chart_if_moved(&c);
        }
        for ec in &det.extra_charts {
            queue_chart_if_moved(&ec);
        }
    }
}
