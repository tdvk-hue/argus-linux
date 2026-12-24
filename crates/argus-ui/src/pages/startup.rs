use crate::pages::processes::clear_box;
use crate::state::AppState;
use argus_core::startup::{list_startup_items, toggle_startup_item};
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

pub struct StartupWidgets {
    pub root: gtk::Box,
    pub filter_buttons: Vec<(String, gtk::Button)>,
    pub list_box: gtk::Box,
    pub loading: Rc<Cell<bool>>,
    pub initialized: Rc<Cell<bool>>,
}

pub fn build_startup_page(
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) -> StartupWidgets {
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
    let title = gtk::Label::new(Some("Startup Apps & Autostart"));
    title.add_css_class("argus-page-title");
    title.set_hexpand(true);
    title.set_xalign(0.0);
    bar.append(&title);

    let mut filter_buttons = Vec::new();
    for loc in [
        "All",
        "XDG Autostart (User)",
        "XDG Autostart (System)",
        "Systemd User",
        "Hyprland (Omarchy)",
    ] {
        let btn = gtk::Button::with_label(loc);
        btn.add_css_class("argus-btn");
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        btn.connect_clicked(move |_| {
            st_c.borrow_mut().startup_location_filter = loc.to_string();
            ref_c();
        });
        bar.append(&btn);
        filter_buttons.push((loc.to_string(), btn));
    }

    let reload_btn = gtk::Button::with_label("Refresh");
    reload_btn.add_css_class("argus-btn");
    {
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        let load_c = loading.clone();
        let init_c = initialized.clone();
        reload_btn.connect_clicked(move |_| {
            init_c.set(true);
            spawn_load_startup(st_c.clone(), load_c.clone(), ref_c.clone());
        });
    }
    bar.append(&reload_btn);
    root.append(&bar);

    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .hexpand(true)
        .vexpand(true)
        .build();
    scroll.add_css_class("argus-table-panel");
    let list_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    scroll.set_child(Some(&list_box));
    root.append(&scroll);

    StartupWidgets {
        root,
        filter_buttons,
        list_box,
        loading,
        initialized,
    }
}

fn spawn_load_startup(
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
        let items = list_startup_items();
        let _ = tx.send(items);
    });

    glib::timeout_add_local(Duration::from_millis(25), move || match rx.try_recv() {
        Ok(items) => {
            loading.set(false);
            state.borrow_mut().startup_items = items;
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

pub fn refresh_startup_page(
    w: &StartupWidgets,
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) {
    if !w.initialized.get() {
        w.initialized.set(true);
        spawn_load_startup(state.clone(), w.loading.clone(), on_refresh.clone());
    }

    clear_box(&w.list_box);

    let (items, filter, query) = {
        let st = state.borrow();
        (
            st.startup_items.clone(),
            st.startup_location_filter.clone(),
            st.search_query.to_lowercase(),
        )
    };

    for (loc, btn) in &w.filter_buttons {
        btn.remove_css_class("argus-btn");
        btn.remove_css_class("argus-btn-accent");
        btn.add_css_class(if *loc == filter {
            "argus-btn-accent"
        } else {
            "argus-btn"
        });
    }

    if w.loading.get() && items.is_empty() {
        let l = gtk::Label::new(Some("Scanning XDG autostart, systemd user, and Hyprland entries…"));
        l.add_css_class("argus-muted");
        l.set_margin_top(40);
        l.set_halign(gtk::Align::Center);
        w.list_box.append(&l);
        return;
    }

    let filtered: Vec<_> = items
        .iter()
        .filter(|it| {
            (filter == "All" || it.location == filter)
                && (query.is_empty()
                    || it.name.to_lowercase().contains(&query)
                    || it.command.to_lowercase().contains(&query)
                    || it.location.to_lowercase().contains(&query))
        })
        .collect();

    if filtered.is_empty() {
        let l = gtk::Label::new(Some("No startup entries match this filter."));
        l.add_css_class("argus-muted");
        l.set_margin_top(40);
        l.set_halign(gtk::Align::Center);
        w.list_box.append(&l);
        return;
    }

    for item in filtered {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row.add_css_class("argus-proc-row");

        let col = gtk::Box::new(gtk::Orientation::Vertical, 1);
        col.set_hexpand(true);
        let name = gtk::Label::new(Some(&item.name));
        name.add_css_class("argus-proc-name");
        name.set_xalign(0.0);
        let cmd = gtk::Label::new(Some(&item.command));
        cmd.add_css_class("argus-mono");
        cmd.add_css_class("argus-faint");
        cmd.set_xalign(0.0);
        cmd.set_ellipsize(gtk::pango::EllipsizeMode::End);
        col.append(&name);
        col.append(&cmd);

        let loc = gtk::Label::new(Some(&item.location));
        loc.add_css_class("argus-badge");
        loc.set_valign(gtk::Align::Center);

        let btn = gtk::Button::with_label(if item.enabled { "Enabled" } else { "Disabled" });
        btn.add_css_class(if item.enabled {
            "argus-btn"
        } else {
            "argus-btn-danger"
        });
        btn.set_valign(gtk::Align::Center);
        {
            let it = item.clone();
            let next_state = !item.enabled;
            let st_c = state.clone();
            let ref_c = on_refresh.clone();
            btn.connect_clicked(move |_| {
                let (tx, rx) = mpsc::channel();
                let it_bg = it.clone();
                std::thread::spawn(move || {
                    let msg = match toggle_startup_item(&it_bg, next_state) {
                        Ok(m) | Err(m) => m,
                    };
                    let refreshed = list_startup_items();
                    let _ = tx.send((msg, refreshed));
                });
                let st_r = st_c.clone();
                let ref_r = ref_c.clone();
                glib::timeout_add_local(Duration::from_millis(25), move || match rx.try_recv() {
                    Ok((msg, refreshed)) => {
                        let mut st = st_r.borrow_mut();
                        st.startup_items = refreshed;
                        st.status_toast = Some(msg);
                        drop(st);
                        ref_r();
                        glib::ControlFlow::Break
                    }
                    Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                    Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
                });
            });
        }

        row.append(&col);
        row.append(&loc);
        row.append(&btn);
        w.list_box.append(&row);
    }
}
