use crate::pages::processes::{clear_box, show_confirm_dialog};
use crate::state::AppState;
use argus_core::services::{list_services, service_action, service_logs};
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

pub struct ServicesWidgets {
    pub root: gtk::Box,
    pub scope_buttons: Vec<(String, gtk::Button)>,
    pub count_lbl: gtk::Label,
    pub list_box: gtk::Box,
    pub detail_box: gtk::Box,
    pub loading: Rc<Cell<bool>>,
    pub load_gen: Rc<Cell<u64>>,
    pub initialized: Rc<Cell<bool>>,
}

pub fn build_services_page(
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) -> ServicesWidgets {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 10);
    root.set_margin_start(12);
    root.set_margin_end(12);
    root.set_margin_top(10);
    root.set_margin_bottom(10);
    root.set_hexpand(true);
    root.set_vexpand(true);

    let loading = Rc::new(Cell::new(false));
    let load_gen = Rc::new(Cell::new(0u64));
    let initialized = Rc::new(Cell::new(false));

    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let title = gtk::Label::new(Some("Systemd Services"));
    title.add_css_class("argus-page-title");
    title.set_hexpand(true);
    title.set_xalign(0.0);
    bar.append(&title);

    let count_lbl = gtk::Label::new(Some(""));
    count_lbl.add_css_class("argus-muted");
    bar.append(&count_lbl);

    let mut scope_buttons = Vec::new();
    for (lbl, scope) in [("System Services", "system"), ("User Services", "user")] {
        let btn = gtk::Button::with_label(lbl);
        btn.add_css_class("argus-btn");
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        let load_c = loading.clone();
        let gen_c = load_gen.clone();
        let init_c = initialized.clone();
        btn.connect_clicked(move |_| {
            {
                let mut st = st_c.borrow_mut();
                st.services_scope = scope.to_string();
                // Immediately clear stale rows from the previous scope so actions can never target the wrong scope!
                st.services.clear();
                st.selected_service = None;
                st.selected_service_logs.clear();
            }
            init_c.set(true);
            spawn_load_services(
                scope.to_string(),
                st_c.clone(),
                load_c.clone(),
                gen_c.clone(),
                ref_c.clone(),
            );
        });
        bar.append(&btn);
        scope_buttons.push((scope.to_string(), btn));
    }

    let reload_btn = gtk::Button::with_label("Refresh");
    reload_btn.add_css_class("argus-btn");
    {
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        let load_c = loading.clone();
        let gen_c = load_gen.clone();
        let init_c = initialized.clone();
        reload_btn.connect_clicked(move |_| {
            let scope = st_c.borrow().services_scope.clone();
            init_c.set(true);
            spawn_load_services(scope, st_c.clone(), load_c.clone(), gen_c.clone(), ref_c.clone());
        });
    }
    bar.append(&reload_btn);
    root.append(&bar);

    let split = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    split.set_hexpand(true);
    split.set_vexpand(true);

    let list_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .hexpand(true)
        .vexpand(true)
        .build();
    list_scroll.add_css_class("argus-table-panel");
    let list_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    list_scroll.set_child(Some(&list_box));

    let detail_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .width_request(400)
        .vexpand(true)
        .build();
    detail_scroll.add_css_class("argus-inspector");
    let detail_box = gtk::Box::new(gtk::Orientation::Vertical, 10);
    detail_scroll.set_child(Some(&detail_box));

    split.append(&list_scroll);
    split.append(&detail_scroll);
    root.append(&split);

    ServicesWidgets {
        root,
        scope_buttons,
        count_lbl,
        list_box,
        detail_box,
        loading,
        load_gen,
        initialized,
    }
}

fn spawn_load_services(
    scope: String,
    state: Rc<RefCell<AppState>>,
    loading: Rc<Cell<bool>>,
    load_gen: Rc<Cell<u64>>,
    on_refresh: Rc<dyn Fn()>,
) {
    // Generation counter supersedes older in-flight scope loads cleanly — rapid clicks are NEVER dropped!
    let my_gen = load_gen.get().wrapping_add(1);
    load_gen.set(my_gen);
    loading.set(true);
    on_refresh();

    let (tx, rx) = mpsc::channel();
    let scope_bg = scope.clone();
    std::thread::spawn(move || {
        let items = list_services(&scope_bg);
        let _ = tx.send((scope_bg, items));
    });

    glib::timeout_add_local(Duration::from_millis(25), move || match rx.try_recv() {
        Ok((done_scope, items)) => {
            if load_gen.get() == my_gen {
                loading.set(false);
                let mut st = state.borrow_mut();
                if st.services_scope == done_scope {
                    st.services = items;
                }
                drop(st);
                on_refresh();
            }
            glib::ControlFlow::Break
        }
        Err(mpsc::TryRecvError::Empty) => {
            if load_gen.get() != my_gen {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        }
        Err(mpsc::TryRecvError::Disconnected) => {
            if load_gen.get() == my_gen {
                loading.set(false);
                on_refresh();
            }
            glib::ControlFlow::Break
        }
    });
}

fn spawn_load_logs(
    unit: String,
    scope: String,
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) {
    {
        let mut st = state.borrow_mut();
        st.selected_service = Some(unit.clone());
        st.selected_service_logs = "Loading recent journalctl logs…".to_string();
    }
    on_refresh();

    let (tx, rx) = mpsc::channel();
    let unit_bg = unit.clone();
    let scope_bg = scope.clone();
    std::thread::spawn(move || {
        let text = service_logs(&unit_bg, &scope_bg, 60);
        let _ = tx.send((unit_bg, scope_bg, text));
    });

    glib::timeout_add_local(Duration::from_millis(25), move || match rx.try_recv() {
        Ok((u, sc, text)) => {
            let mut st = state.borrow_mut();
            if st.selected_service.as_deref() == Some(u.as_str()) && st.services_scope == sc {
                st.selected_service_logs = text;
            }
            drop(st);
            on_refresh();
            glib::ControlFlow::Break
        }
        Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
    });
}

fn spawn_service_action(
    unit: String,
    scope: String,
    action: String,
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) {
    {
        let mut st = state.borrow_mut();
        st.status_toast = Some(format!("Running systemctl {action} on {unit}…"));
    }
    on_refresh();

    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let msg = match service_action(&unit, &scope, &action) {
            Ok(m) | Err(m) => m,
        };
        let refreshed = list_services(&scope);
        let new_logs = service_logs(&unit, &scope, 60);
        let _ = tx.send((unit, scope, msg, refreshed, new_logs));
    });

    glib::timeout_add_local(Duration::from_millis(35), move || match rx.try_recv() {
        Ok((u, sc, msg, refreshed, new_logs)) => {
            let mut st = state.borrow_mut();
            if st.services_scope == sc {
                st.services = refreshed;
                if st.selected_service.as_deref() == Some(u.as_str()) {
                    st.selected_service_logs = new_logs;
                }
            }
            st.status_toast = Some(msg);
            drop(st);
            on_refresh();
            glib::ControlFlow::Break
        }
        Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
    });
}

pub fn refresh_services_page(
    w: &ServicesWidgets,
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) {
    if !w.initialized.get() {
        w.initialized.set(true);
        let scope = state.borrow().services_scope.clone();
        spawn_load_services(
            scope,
            state.clone(),
            w.loading.clone(),
            w.load_gen.clone(),
            on_refresh.clone(),
        );
    }

    let (services, query, selected, scope, logs) = {
        let st = state.borrow();
        (
            st.services.clone(),
            st.search_query.to_lowercase(),
            st.selected_service.clone(),
            st.services_scope.clone(),
            st.selected_service_logs.clone(),
        )
    };

    for (btn_scope, btn) in &w.scope_buttons {
        btn.remove_css_class("argus-btn");
        btn.remove_css_class("argus-btn-accent");
        btn.add_css_class(if *btn_scope == scope {
            "argus-btn-accent"
        } else {
            "argus-btn"
        });
    }

    clear_box(&w.list_box);
    clear_box(&w.detail_box);

    if w.loading.get() && services.is_empty() {
        w.count_lbl.set_text("Loading…");
        let lbl = gtk::Label::new(Some("Loading systemd units…"));
        lbl.add_css_class("argus-muted");
        lbl.set_margin_top(40);
        lbl.set_halign(gtk::Align::Center);
        w.list_box.append(&lbl);
        return;
    }

    let filtered: Vec<_> = services
        .iter()
        .filter(|s| {
            query.is_empty()
                || s.unit.to_lowercase().contains(&query)
                || s.description.to_lowercase().contains(&query)
                || s.active_state.to_lowercase().contains(&query)
                || s.enabled_state.to_lowercase().contains(&query)
        })
        .collect();

    if query.is_empty() {
        w.count_lbl.set_text(&format!("{} units", filtered.len()));
    } else {
        w.count_lbl.set_text(&format!(
            "{} of {} units",
            filtered.len(),
            services.len()
        ));
    }

    for svc in filtered {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.add_css_class("argus-proc-row");
        if selected.as_deref() == Some(&svc.unit) {
            row.add_css_class("selected");
        }

        let col = gtk::Box::new(gtk::Orientation::Vertical, 1);
        col.set_hexpand(true);
        let name = gtk::Label::new(Some(&svc.unit));
        name.add_css_class("argus-proc-name");
        name.set_xalign(0.0);
        let desc = gtk::Label::new(Some(&svc.description));
        desc.add_css_class("argus-faint");
        desc.set_xalign(0.0);
        desc.set_ellipsize(gtk::pango::EllipsizeMode::End);
        col.append(&name);
        col.append(&desc);

        let st_badge = gtk::Label::new(Some(&format!("{}/{}", svc.active_state, svc.sub_state)));
        match svc.active_state.as_str() {
            "active" => st_badge.add_css_class("argus-badge-ok"),
            "failed" => st_badge.add_css_class("argus-badge-danger"),
            _ => st_badge.add_css_class("argus-badge"),
        }
        st_badge.set_valign(gtk::Align::Center);

        let en_badge = gtk::Label::new(Some(&svc.enabled_state));
        en_badge.add_css_class("argus-badge");
        en_badge.set_valign(gtk::Align::Center);

        row.append(&col);
        row.append(&en_badge);
        row.append(&st_badge);

        let unit = svc.unit.clone();
        let sc = scope.clone();
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        let click = gtk::GestureClick::new();
        click.connect_pressed(move |_, _, _, _| {
            spawn_load_logs(unit.clone(), sc.clone(), st_c.clone(), ref_c.clone());
        });
        row.add_controller(click);
        w.list_box.append(&row);
    }

    // Detail inspector + recent journalctl logs
    if let Some(unit) = selected {
        let title = gtk::Label::new(Some(&unit));
        title.add_css_class("argus-inspector-title");
        title.set_xalign(0.0);
        title.set_wrap(true);
        w.detail_box.append(&title);

        let sub = gtk::Label::new(Some(&format!(
            "Scope: {scope} · Managed via systemd{}",
            if scope == "system" {
                " (changes prompt via pkexec)"
            } else {
                ""
            }
        )));
        sub.add_css_class("argus-muted");
        sub.set_xalign(0.0);
        sub.set_wrap(true);
        w.detail_box.append(&sub);

        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        for (lbl, act, danger) in [
            ("Start", "start", false),
            ("Restart", "restart", false),
            ("Stop", "stop", true),
            ("Enable", "enable", false),
            ("Disable", "disable", false),
        ] {
            let b = gtk::Button::with_label(lbl);
            b.add_css_class(if danger {
                "argus-btn-danger"
            } else {
                "argus-btn"
            });
            let u = unit.clone();
            let sc = scope.clone();
            let act_s = act.to_string();
            let st_c = state.clone();
            let ref_c = on_refresh.clone();
            b.connect_clicked(move |btn| {
                if danger {
                    if let Some(win) = btn.root().and_downcast::<gtk::Window>() {
                        let u2 = u.clone();
                        let sc2 = sc.clone();
                        let act2 = act_s.clone();
                        let st2 = st_c.clone();
                        let ref2 = ref_c.clone();
                        show_confirm_dialog(
                            &win,
                            "Stop Service",
                            &format!("Stop systemd service '{u}' ({sc} scope)?"),
                            "Stop Service",
                            move || {
                                spawn_service_action(
                                    u2.clone(),
                                    sc2.clone(),
                                    act2.clone(),
                                    st2.clone(),
                                    ref2.clone(),
                                );
                            },
                        );
                        return;
                    }
                }
                spawn_service_action(
                    u.clone(),
                    sc.clone(),
                    act_s.clone(),
                    st_c.clone(),
                    ref_c.clone(),
                );
            });
            actions.append(&b);
        }
        w.detail_box.append(&actions);

        let log_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let lh = gtk::Label::new(Some("Recent Journal Logs (journalctl)"));
        lh.add_css_class("argus-section-title");
        lh.set_hexpand(true);
        lh.set_xalign(0.0);
        let ref_logs_btn = gtk::Button::with_label("Refresh Logs");
        ref_logs_btn.add_css_class("argus-btn");
        {
            let u = unit.clone();
            let sc = scope.clone();
            let st_c = state.clone();
            let ref_c = on_refresh.clone();
            ref_logs_btn.connect_clicked(move |_| {
                spawn_load_logs(u.clone(), sc.clone(), st_c.clone(), ref_c.clone());
            });
        }
        log_bar.append(&lh);
        log_bar.append(&ref_logs_btn);
        w.detail_box.append(&log_bar);

        let tv = gtk::TextView::new();
        tv.add_css_class("argus-logview");
        tv.set_editable(false);
        tv.set_monospace(true);
        tv.set_wrap_mode(gtk::WrapMode::WordChar);
        tv.buffer().set_text(&logs);
        tv.set_vexpand(true);
        w.detail_box.append(&tv);
    } else {
        let hint = gtk::Label::new(Some(
            "Select any systemd service on the left to start, stop, restart, enable/disable, or read its recent journalctl logs.",
        ));
        hint.add_css_class("argus-muted");
        hint.set_wrap(true);
        hint.set_xalign(0.0);
        w.detail_box.append(&hint);
    }
}
