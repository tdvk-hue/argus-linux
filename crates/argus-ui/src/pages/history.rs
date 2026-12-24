use crate::charts::draw_history_timeline;
use crate::pages::processes::clear_box;
use crate::state::AppState;
use argus_core::history::{downsample_history, load_history_range_hours};
use argus_view_logic::format::{format_bytes, format_pct, format_rate};
use chrono::{Local, TimeZone};
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

pub struct HistoryWidgets {
    pub root: gtk::Box,
    pub range_buttons: Vec<(i64, gtk::Button)>,
    pub chart: gtk::DrawingArea,
    pub moment_lbl: gtk::Label,
    pub top_list: gtk::Box,
    pub loading: Rc<Cell<bool>>,
    pub initialized: Rc<Cell<bool>>,
}

pub fn build_history_page(
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) -> HistoryWidgets {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 10);
    root.set_margin_start(12);
    root.set_margin_end(12);
    root.set_margin_top(10);
    root.set_margin_bottom(10);
    root.set_hexpand(true);
    root.set_vexpand(true);

    let loading = Rc::new(Cell::new(false));
    let initialized = Rc::new(Cell::new(false));

    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let title = gtk::Label::new(Some("Resource Usage History"));
    title.add_css_class("argus-page-title");
    title.set_hexpand(true);
    title.set_xalign(0.0);
    bar.append(&title);

    let mut range_buttons = Vec::new();
    for (lbl, hrs) in [
        ("1h", 1i64),
        ("6h", 6),
        ("24h", 24),
        ("3d", 72),
        ("7d", 168),
        ("30d", 720),
    ] {
        let btn = gtk::Button::with_label(lbl);
        btn.add_css_class("argus-btn");
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        let load_c = loading.clone();
        let init_c = initialized.clone();
        btn.connect_clicked(move |_| {
            {
                let mut st = st_c.borrow_mut();
                st.history_hours = hrs;
                st.history_selected_ts = None;
            }
            init_c.set(true);
            spawn_load_history(hrs, st_c.clone(), load_c.clone(), ref_c.clone());
        });
        bar.append(&btn);
        range_buttons.push((hrs, btn));
    }

    let reload_btn = gtk::Button::with_label("Refresh");
    reload_btn.add_css_class("argus-btn");
    {
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        let load_c = loading.clone();
        let init_c = initialized.clone();
        reload_btn.connect_clicked(move |_| {
            let hrs = st_c.borrow().history_hours;
            init_c.set(true);
            spawn_load_history(hrs, st_c.clone(), load_c.clone(), ref_c.clone());
        });
    }
    bar.append(&reload_btn);
    root.append(&bar);

    let chart = gtk::DrawingArea::new();
    chart.set_content_height(275);
    chart.set_hexpand(true);
    {
        let st_c = state.clone();
        chart.set_draw_func(move |_, cr, w, h| {
            let st = st_c.borrow();
            draw_history_timeline(
                cr,
                w as f64,
                h as f64,
                &st.history_records,
                st.history_selected_ts,
                st.history_hover_x,
                &st.palette,
            );
        });
    }
    {
        let motion = gtk::EventControllerMotion::new();
        let st_c = state.clone();
        let area_w = chart.downgrade();
        motion.connect_motion(move |_, x, _| {
            st_c.borrow_mut().history_hover_x = Some(x);
            if let Some(a) = area_w.upgrade() {
                a.queue_draw();
            }
        });
        let st_c2 = state.clone();
        let area_w2 = chart.downgrade();
        motion.connect_leave(move |_| {
            st_c2.borrow_mut().history_hover_x = None;
            if let Some(a) = area_w2.upgrade() {
                a.queue_draw();
            }
        });
        chart.add_controller(motion);
    }
    {
        let click = gtk::GestureClick::new();
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        let area_w = chart.downgrade();
        click.connect_pressed(move |_, _, x, _| {
            let Some(area) = area_w.upgrade() else {
                return;
            };
            let w = area.width() as f64;
            let mut st = st_c.borrow_mut();
            if st.history_records.len() >= 2 && w > 28.0 {
                let min_ts = st.history_records.first().unwrap().ts;
                let max_ts = st.history_records.last().unwrap().ts.max(min_ts + 1);
                let frac = ((x - 14.0) / (w - 28.0)).clamp(0.0, 1.0);
                let target_ts = min_ts + ((max_ts - min_ts) as f64 * frac).round() as i64;
                if let Some(nearest) = st
                    .history_records
                    .iter()
                    .min_by_key(|r| (r.ts - target_ts).abs())
                {
                    st.history_selected_ts = Some(nearest.ts);
                }
            }
            drop(st);
            ref_c();
        });
        chart.add_controller(click);
    }
    root.append(&chart);

    let moment_lbl = gtk::Label::new(Some(
        "Click anywhere on the timeline above to inspect the busiest processes at that moment.",
    ));
    moment_lbl.add_css_class("argus-section-title");
    moment_lbl.set_xalign(0.0);
    root.append(&moment_lbl);

    let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
    panel.add_css_class("argus-table-panel");
    panel.set_hexpand(true);
    panel.set_vexpand(true);

    let head = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    head.add_css_class("argus-table-header");
    for (lbl, width, expand, align) in [
        ("Busiest Process", 0, true, 0.0),
        ("PID", 90, false, 1.0),
        ("CPU", 100, false, 1.0),
        ("Memory", 110, false, 1.0),
    ] {
        let l = gtk::Label::new(Some(lbl));
        l.add_css_class("argus-faint");
        l.set_xalign(align);
        if expand {
            l.set_hexpand(true);
        } else {
            l.set_width_request(width);
        }
        head.append(&l);
    }
    panel.append(&head);

    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .hexpand(true)
        .vexpand(true)
        .build();
    let top_list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    scroll.set_child(Some(&top_list));
    panel.append(&scroll);
    root.append(&panel);

    HistoryWidgets {
        root,
        range_buttons,
        chart,
        moment_lbl,
        top_list,
        loading,
        initialized,
    }
}

pub fn spawn_load_history(
    hours: i64,
    state: Rc<RefCell<AppState>>,
    loading: Rc<Cell<bool>>,
    on_refresh: Rc<dyn Fn()>,
) {
    if loading.get() {
        return;
    }
    loading.set(true);
    on_refresh();

    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let raw = load_history_range_hours(hours);
        let records = downsample_history(raw, 360);
        let _ = tx.send((hours, records));
    });

    glib::timeout_add_local(Duration::from_millis(25), move || match rx.try_recv() {
        Ok((done_hrs, records)) => {
            loading.set(false);
            let mut st = state.borrow_mut();
            if st.history_hours == done_hrs {
                let keep_ts = st.history_selected_ts.filter(|ts| {
                    records.iter().any(|r| r.ts == *ts)
                });
                st.history_selected_ts = keep_ts.or_else(|| records.last().map(|r| r.ts));
                st.history_records = records;
            }
            drop(st);
            on_refresh();
            glib::ControlFlow::Break
        }
        Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(mpsc::TryRecvError::Disconnected) => {
            loading.set(false);
            on_refresh();
            glib::ControlFlow::Break
        }
    });
}

pub fn refresh_history_page(
    w: &HistoryWidgets,
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) {
    if !w.initialized.get() {
        w.initialized.set(true);
        let hrs = state.borrow().history_hours;
        spawn_load_history(hrs, state.clone(), w.loading.clone(), on_refresh);
    }

    let cur_hrs = state.borrow().history_hours;
    for (hrs, btn) in &w.range_buttons {
        btn.remove_css_class("argus-btn");
        btn.remove_css_class("argus-btn-accent");
        btn.add_css_class(if *hrs == cur_hrs {
            "argus-btn-accent"
        } else {
            "argus-btn"
        });
    }

    w.chart.queue_draw();
    clear_box(&w.top_list);

    let st = state.borrow();
    if w.loading.get() && st.history_records.is_empty() {
        w.moment_lbl.set_text("Loading recorded history…");
        return;
    }

    let selected_rec = st
        .history_selected_ts
        .and_then(|ts| st.history_records.iter().min_by_key(|r| (r.ts - ts).abs()))
        .or_else(|| st.history_records.last());

    if let Some(rec) = selected_rec {
        let dt_str = Local
            .timestamp_opt(rec.ts, 0)
            .single()
            .map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_else(|| rec.ts.to_string());
        let gpu_txt = rec
            .gpu_pct
            .map(|g| format!("{g:.0}%"))
            .unwrap_or_else(|| "N/A".to_string());
        w.moment_lbl.set_text(&format!(
            "Snapshot at {dt_str}  ·  CPU {:.0}%  ·  Mem {:.0}%  ·  GPU {gpu_txt}  ·  Disk {}  ·  Net {}  ({} points)",
            rec.cpu_pct,
            rec.mem_pct,
            format_rate(rec.disk_bps as f64),
            format_rate(rec.net_bps as f64),
            st.history_records.len()
        ));
        for p in &rec.top_processes {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            row.add_css_class("argus-proc-row");
            let name = gtk::Label::new(Some(&p.name));
            name.add_css_class("argus-proc-name");
            name.set_hexpand(true);
            name.set_xalign(0.0);
            name.set_ellipsize(gtk::pango::EllipsizeMode::End);

            let pid = gtk::Label::new(Some(&p.pid.to_string()));
            pid.add_css_class("argus-num-dim");
            pid.set_width_request(90);
            pid.set_xalign(1.0);

            let cpu = gtk::Label::new(Some(&format_pct(p.cpu_pct as f64)));
            cpu.add_css_class("argus-num");
            cpu.set_width_request(100);
            cpu.set_xalign(1.0);

            let mem = gtk::Label::new(Some(&format_bytes(p.mem_bytes)));
            mem.add_css_class("argus-num");
            mem.set_width_request(110);
            mem.set_xalign(1.0);

            row.append(&name);
            row.append(&pid);
            row.append(&cpu);
            row.append(&mem);
            w.top_list.append(&row);
        }
        return;
    }

    w.moment_lbl.set_text(
        "No history recorded yet — samples are saved automatically every 15 seconds.",
    );
}
