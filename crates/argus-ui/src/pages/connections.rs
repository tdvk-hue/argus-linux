use crate::pages::processes::{clear_box, show_confirm_dialog};
use crate::state::{AppState, PageId, PerfDevice};
use argus_core::actions::terminate_process;
use argus_core::connections::{format_endpoint, sample_connections};
use argus_core::types::ProcId;
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

pub struct ConnectionsWidgets {
    pub root: gtk::Box,
    pub count_lbl: gtk::Label,
    pub list_box: gtk::Box,
    pub scanning: Rc<Cell<bool>>,
    pub initialized: Rc<Cell<bool>>,
}

pub fn build_connections_page(
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) -> ConnectionsWidgets {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 10);
    root.set_margin_start(12);
    root.set_margin_end(12);
    root.set_margin_top(10);
    root.set_margin_bottom(10);
    root.set_hexpand(true);
    root.set_vexpand(true);

    let scanning = Rc::new(Cell::new(false));
    let initialized = Rc::new(Cell::new(false));

    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let title = gtk::Label::new(Some("Connections & Listening Ports"));
    title.add_css_class("argus-page-title");
    title.set_hexpand(true);
    title.set_xalign(0.0);
    bar.append(&title);

    let count_lbl = gtk::Label::new(Some("0 sockets"));
    count_lbl.add_css_class("argus-muted");
    bar.append(&count_lbl);

    let refresh_btn = gtk::Button::with_label("Scan Now");
    refresh_btn.add_css_class("argus-btn");
    {
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        let scan_c = scanning.clone();
        let init_c = initialized.clone();
        refresh_btn.connect_clicked(move |_| {
            init_c.set(true);
            spawn_scan_connections(st_c.clone(), scan_c.clone(), ref_c.clone());
        });
    }
    bar.append(&refresh_btn);
    root.append(&bar);

    let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
    panel.add_css_class("argus-table-panel");
    panel.set_hexpand(true);
    panel.set_vexpand(true);

    let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    head.add_css_class("argus-table-header");
    for (lbl, width, expand) in [
        ("Process", 0, true),
        ("PID", 68, false),
        ("Proto", 64, false),
        ("Local Endpoint", 220, false),
        ("Remote Endpoint", 220, false),
        ("State", 104, false),
        ("Action", 136, false),
    ] {
        let l = gtk::Label::new(Some(lbl));
        l.add_css_class("argus-faint");
        l.set_xalign(0.0);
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
    let list_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    scroll.set_child(Some(&list_box));
    panel.append(&scroll);
    root.append(&panel);

    ConnectionsWidgets {
        root,
        count_lbl,
        list_box,
        scanning,
        initialized,
    }
}

pub fn spawn_scan_connections(
    state: Rc<RefCell<AppState>>,
    scanning: Rc<Cell<bool>>,
    on_refresh: Rc<dyn Fn()>,
) {
    if scanning.get() {
        return;
    }
    scanning.set(true);
    on_refresh();

    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let conns = sample_connections();
        let _ = tx.send(conns);
    });

    glib::timeout_add_local(Duration::from_millis(25), move || match rx.try_recv() {
        Ok(conns) => {
            scanning.set(false);
            state.borrow_mut().connections = conns;
            on_refresh();
            glib::ControlFlow::Break
        }
        Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(mpsc::TryRecvError::Disconnected) => {
            scanning.set(false);
            on_refresh();
            glib::ControlFlow::Break
        }
    });
}

pub fn refresh_connections_page(
    w: &ConnectionsWidgets,
    state: Rc<RefCell<AppState>>,
    on_navigate: Rc<dyn Fn(PageId, Option<PerfDevice>)>,
    on_refresh: Rc<dyn Fn()>,
) {
    if !w.initialized.get() {
        w.initialized.set(true);
        spawn_scan_connections(state.clone(), w.scanning.clone(), on_refresh.clone());
    }

    let (conns, query) = {
        let st = state.borrow();
        (st.connections.clone(), st.search_query.to_lowercase())
    };
    clear_box(&w.list_box);

    if w.scanning.get() && conns.is_empty() {
        w.count_lbl.set_text("Scanning…");
        let l = gtk::Label::new(Some("Scanning TCP & UDP sockets…"));
        l.add_css_class("argus-muted");
        l.set_margin_top(40);
        l.set_halign(gtk::Align::Center);
        w.list_box.append(&l);
        return;
    }

    let filtered: Vec<_> = conns
        .iter()
        .filter(|c| {
            query.is_empty()
                || c.process_name.to_lowercase().contains(&query)
                || c.local_port.to_string().contains(&query)
                || c.remote_port.to_string().contains(&query)
                || c.local_addr.to_lowercase().contains(&query)
                || c.remote_addr.to_lowercase().contains(&query)
                || c.protocol.to_lowercase().contains(&query)
                || c.state.to_lowercase().contains(&query)
                || c.pid.is_some_and(|p| p.to_string().contains(&query))
        })
        .collect();

    if w.scanning.get() {
        w.count_lbl
            .set_text(&format!("{} sockets (refreshing…)", filtered.len()));
    } else if query.is_empty() {
        w.count_lbl.set_text(&format!("{} sockets", filtered.len()));
    } else {
        w.count_lbl.set_text(&format!(
            "{} of {} sockets",
            filtered.len(),
            conns.len()
        ));
    }

    for c in filtered {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.add_css_class("argus-proc-row");

        let name_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        name_box.set_hexpand(true);
        let pname = gtk::Label::new(Some(&c.process_name));
        pname.add_css_class("argus-proc-name");
        pname.set_xalign(0.0);
        pname.set_ellipsize(gtk::pango::EllipsizeMode::End);
        name_box.append(&pname);

        if c.extra_owners > 0 {
            let shared = gtk::Label::new(Some(&format!("+{}", c.extra_owners)));
            shared.add_css_class("argus-badge");
            shared.set_valign(gtk::Align::Center);
            shared.set_tooltip_text(Some(&format!(
                "Shared socket held by {} additional process(es)",
                c.extra_owners
            )));
            name_box.append(&shared);
        }

        let pid_lbl = gtk::Label::new(Some(
            &c.pid.map(|p| p.to_string()).unwrap_or_else(|| "—".into()),
        ));
        pid_lbl.add_css_class("argus-num-dim");
        pid_lbl.set_width_request(68);
        pid_lbl.set_xalign(0.0);

        let proto = gtk::Label::new(Some(&c.protocol));
        proto.add_css_class("argus-badge");
        proto.set_width_request(64);
        proto.set_valign(gtk::Align::Center);

        let local_str = format_endpoint(&c.local_addr, c.local_port, c.is_ipv6);
        let local = gtk::Label::new(Some(&local_str));
        local.add_css_class("argus-mono");
        local.set_width_request(220);
        local.set_xalign(0.0);
        local.set_ellipsize(gtk::pango::EllipsizeMode::End);

        let remote_str = if c.remote_port == 0 {
            "*".to_string()
        } else {
            format_endpoint(&c.remote_addr, c.remote_port, c.is_ipv6)
        };
        let remote = gtk::Label::new(Some(&remote_str));
        remote.add_css_class("argus-mono");
        remote.add_css_class("argus-muted");
        remote.set_width_request(220);
        remote.set_xalign(0.0);
        remote.set_ellipsize(gtk::pango::EllipsizeMode::End);

        let st_badge = gtk::Label::new(Some(&c.state));
        if c.state == "LISTEN" || c.state == "BOUND" {
            st_badge.add_css_class("argus-badge-ok");
        } else {
            st_badge.add_css_class("argus-badge");
        }
        st_badge.set_width_request(104);
        st_badge.set_valign(gtk::Align::Center);

        let act_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        act_box.set_width_request(136);
        if let (Some(pid), Some(start_ticks)) = (c.pid, c.start_ticks.filter(|&t| t > 0)) {
            let target_id = ProcId { pid, start_ticks };

            let jump = gtk::Button::with_label("Inspect");
            jump.add_css_class("argus-btn");
            let st_c = state.clone();
            let nav_c = on_navigate.clone();
            jump.connect_clicked(move |_| {
                {
                    let mut st = st_c.borrow_mut();
                    let resolved = st
                        .snapshot
                        .processes
                        .iter()
                        .find(|p| p.pid == pid && p.start_time_ticks == start_ticks)
                        .map(|p| p.proc_id())
                        .unwrap_or(target_id);
                    st.selected_proc = Some(resolved);
                    st.selected_procs.clear();
                    st.selected_procs.insert(resolved);
                }
                nav_c(PageId::Processes, None);
            });

            let kill = gtk::Button::with_label("End");
            kill.add_css_class("argus-btn-danger");
            let pname_s = c.process_name.clone();
            let st_c2 = state.clone();
            let ref_c = on_refresh.clone();
            let scan_c = w.scanning.clone();
            kill.connect_clicked(move |btn| {
                if let Some(win) = btn.root().and_downcast::<gtk::Window>() {
                    let st_r = st_c2.clone();
                    let ref_r = ref_c.clone();
                    let sc_r = scan_c.clone();
                    show_confirm_dialog(
                        &win,
                        "End Process",
                        &format!("Send SIGTERM to {pname_s} (PID {pid})?"),
                        "End Process",
                        move || {
                            let msg = match terminate_process(target_id, false) {
                                Ok(m) | Err(m) => m,
                            };
                            st_r.borrow_mut().status_toast = Some(msg);
                            spawn_scan_connections(st_r.clone(), sc_r.clone(), ref_r.clone());
                        },
                    );
                }
            });
            act_box.append(&jump);
            act_box.append(&kill);
        }

        row.append(&name_box);
        row.append(&pid_lbl);
        row.append(&proto);
        row.append(&local);
        row.append(&remote);
        row.append(&st_badge);
        row.append(&act_box);
        w.list_box.append(&row);
    }
}
