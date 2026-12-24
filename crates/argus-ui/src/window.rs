use crate::charts::draw_argus_logo;
use crate::pages::about::build_about_page;
use crate::pages::connections::{build_connections_page, refresh_connections_page};
use crate::pages::filelocks::{
    build_filelocks_page, refresh_filelocks_page, trigger_file_lock_scan,
};
use crate::pages::history::{build_history_page, refresh_history_page};
use crate::pages::performance::{
    build_performance_page, queue_performance_charts, refresh_performance_page,
};
use crate::pages::processes::{
    build_processes_page, queue_processes_charts, refresh_processes_page,
    scroll_process_row_into_view, show_confirm_dialog,
};
use crate::pages::services::{build_services_page, refresh_services_page};
use crate::pages::settings::{build_settings_page, refresh_settings_page};
use crate::pages::startup::{build_startup_page, refresh_startup_page};
use crate::state::{AppState, PageId, PerfDevice};
use crate::theme::{generate_css, Palette, ThemeMode};
use argus_core::actions::{run_new_task, terminate_process};
use argus_core::omarchy::{load_omarchy_colors, omarchy_theme_fingerprint};
use argus_core::types::SystemSnapshot;
use argus_core::TelemetryEngine;
use argus_view_logic::format::{format_bytes, format_count, format_uptime};
use argus_view_logic::rows::{find_selected_row_index, step_selection, ProcessRow, ProcessViewMode};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub struct ArgusWindow {
    pub window: gtk::Window,
    pub state: Rc<RefCell<AppState>>,
    pub refresh_fn: Rc<dyn Fn()>,
    pub navigate_fn: Rc<dyn Fn(PageId, Option<PerfDevice>)>,
}

/// Builds the main Argus Linux window.
/// Pass `bg_engine = Some(engine)` for normal interactive use (moves the single engine cleanly
/// into the background telemetry thread with zero duplicate construction), or `None` for
/// headless preview rendering.
pub fn build_argus_window(
    app: Option<&gtk::Application>,
    initial_snap: SystemSnapshot,
    bg_engine: Option<TelemetryEngine>,
    initial_theme_override: Option<ThemeMode>,
) -> ArgusWindow {
    let state = Rc::new(RefCell::new(AppState::new(initial_snap, bg_engine.is_some())));
    if let Some(ov) = initial_theme_override {
        let mut st = state.borrow_mut();
        st.prefs.theme_mode = ov;
        st.palette = Palette::resolve(ov);
    }

    let css_provider = gtk::CssProvider::new();
    apply_palette_css(&css_provider, &state.borrow().palette);
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &css_provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }

    let window = if let Some(a) = app {
        gtk::ApplicationWindow::builder()
            .application(a)
            .title("Argus Linux")
            .default_width(1360)
            .default_height(840)
            .decorated(false)
            .build()
            .upcast::<gtk::Window>()
    } else {
        gtk::Window::builder()
            .title("Argus Linux")
            .default_width(1360)
            .default_height(840)
            .decorated(false)
            .build()
    };
    window.add_css_class("argus-window");

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.set_hexpand(true);
    root.set_vexpand(true);
    window.set_child(Some(&root));

    // Late-bound refresh & navigation dispatchers
    let refresh_slot: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let nav_slot: Rc<RefCell<Option<Rc<dyn Fn(PageId, Option<PerfDevice>)>>>> =
        Rc::new(RefCell::new(None));

    let call_refresh: Rc<dyn Fn()> = {
        let slot = refresh_slot.clone();
        Rc::new(move || {
            if let Some(ref f) = *slot.borrow() {
                f();
            }
        })
    };
    let call_nav: Rc<dyn Fn(PageId, Option<PerfDevice>)> = {
        let slot = nav_slot.clone();
        Rc::new(move |page, dev| {
            if let Some(ref f) = *slot.borrow() {
                f(page, dev);
            }
        })
    };

    // === 1. TOP TITLE BAR ===
    let handle = gtk::WindowHandle::new();
    let topbar = gtk::CenterBox::new();
    topbar.add_css_class("argus-topbar");
    handle.set_child(Some(&topbar));

    // Left: Dot-matrix Argus Logo + Title
    let brand_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    brand_box.set_valign(gtk::Align::Center);
    let logo_area = gtk::DrawingArea::new();
    logo_area.set_content_width(24);
    logo_area.set_content_height(24);
    {
        let st_c = state.clone();
        logo_area.set_draw_func(move |_, cr, w, _| {
            let st = st_c.borrow();
            draw_argus_logo(cr, w as f64, st.palette.accent, st.palette.ink);
        });
    }
    let brand_lbl = gtk::Label::new(Some("Argus"));
    brand_lbl.add_css_class("argus-brand");
    brand_box.append(&logo_area);
    brand_box.append(&brand_lbl);
    if state.borrow().snapshot.is_omarchy {
        let om_badge = gtk::Label::new(Some("Omarchy"));
        om_badge.add_css_class("argus-badge");
        brand_box.append(&om_badge);
    }
    topbar.set_start_widget(Some(&brand_box));

    // Center: Sleek compact Argus Pill Search Box (360px so narrower windows never crowd)
    let search_wrap = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    search_wrap.add_css_class("argus-search-wrap");
    search_wrap.set_width_request(360);
    search_wrap.set_valign(gtk::Align::Center);

    let search_ico = gtk::Image::from_icon_name("system-search-symbolic");
    search_ico.add_css_class("argus-faint");
    let search_entry = gtk::Entry::new();
    search_entry.add_css_class("argus-search");
    search_entry.set_placeholder_text(Some("Search name, PID, path, port or service"));
    search_entry.set_hexpand(true);
    let kbd_hint = gtk::Label::new(Some("Ctrl+F"));
    kbd_hint.add_css_class("argus-kbd");

    {
        let st_c = state.clone();
        let ref_c = call_refresh.clone();
        search_entry.connect_changed(move |e| {
            st_c.borrow_mut().search_query = e.text().to_string();
            ref_c();
        });
    }

    search_wrap.append(&search_ico);
    search_wrap.append(&search_entry);
    search_wrap.append(&kbd_hint);
    topbar.set_center_widget(Some(&search_wrap));

    // Right: Run Task (+), Theme Toggle, Min/Max/Close
    let win_ctrl = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    win_ctrl.set_valign(gtk::Align::Center);

    let run_btn = gtk::MenuButton::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Run new task")
        .build();
    run_btn.add_css_class("argus-icon-btn");
    {
        let pop = gtk::Popover::new();
        pop.add_css_class("argus-popover");
        let pb = gtk::Box::new(gtk::Orientation::Vertical, 8);
        pb.set_margin_start(10);
        pb.set_margin_end(10);
        pb.set_margin_top(10);
        pb.set_margin_bottom(10);
        pb.set_width_request(320);

        let pt = gtk::Label::new(Some("Run New Task"));
        pt.add_css_class("argus-section-title");
        pt.set_xalign(0.0);
        let cmd_entry = gtk::Entry::new();
        cmd_entry.set_placeholder_text(Some("e.g. kitty, nautilus, htop, steam..."));
        let shell_chk = gtk::CheckButton::with_label("Run through shell (/bin/sh -c)");
        let root_chk = gtk::CheckButton::with_label("Run with elevated privileges (pkexec)");
        let go_btn = gtk::Button::with_label("Launch");
        go_btn.add_css_class("argus-btn-accent");

        let do_launch: Rc<dyn Fn()> = {
            let st_c = state.clone();
            let ref_c = call_refresh.clone();
            let pop_w = pop.downgrade();
            let entry_w = cmd_entry.downgrade();
            let root_w = root_chk.downgrade();
            let shell_w = shell_chk.downgrade();
            Rc::new(move || {
                let (Some(entry), Some(root_c), Some(shell_c), Some(pop_c)) = (
                    entry_w.upgrade(),
                    root_w.upgrade(),
                    shell_w.upgrade(),
                    pop_w.upgrade(),
                ) else {
                    return;
                };
                let cmd = entry.text().to_string();
                let as_root = root_c.is_active();
                let use_shell = shell_c.is_active();
                let msg = match run_new_task(&cmd, as_root, use_shell) {
                    Ok(m) | Err(m) => m,
                };
                // Always reset sensitive checkboxes after launch so next launch is safe!
                entry.set_text("");
                root_c.set_active(false);
                shell_c.set_active(false);
                pop_c.popdown();
                st_c.borrow_mut().status_toast = Some(msg);
                ref_c();
            })
        };

        {
            let l = do_launch.clone();
            go_btn.connect_clicked(move |_| l());
        }
        {
            let l = do_launch.clone();
            cmd_entry.connect_activate(move |_| l());
        }

        pb.append(&pt);
        pb.append(&cmd_entry);
        pb.append(&shell_chk);
        pb.append(&root_chk);
        pb.append(&go_btn);
        pop.set_child(Some(&pb));
        run_btn.set_popover(Some(&pop));
    }

    let theme_cycle_btn = gtk::Button::from_icon_name("weather-clear-night-symbolic");
    theme_cycle_btn.add_css_class("argus-icon-btn");
    theme_cycle_btn
        .set_tooltip_text(Some("Cycle Theme (Auto/Omarchy · Argus Dark · Argus Light)"));

    let min_btn = gtk::Button::from_icon_name("window-minimize-symbolic");
    min_btn.add_css_class("argus-icon-btn");
    {
        let w_w = window.downgrade();
        min_btn.connect_clicked(move |_| {
            if let Some(w) = w_w.upgrade() {
                w.minimize();
            }
        });
    }

    let max_btn = gtk::Button::from_icon_name("window-maximize-symbolic");
    max_btn.add_css_class("argus-icon-btn");
    {
        let w_w = window.downgrade();
        max_btn.connect_clicked(move |_| {
            if let Some(w) = w_w.upgrade() {
                if w.is_maximized() {
                    w.unmaximize();
                } else {
                    w.maximize();
                }
            }
        });
    }

    let close_btn = gtk::Button::from_icon_name("window-close-symbolic");
    close_btn.add_css_class("argus-icon-btn");
    close_btn.add_css_class("argus-win-close");
    {
        let w_w = window.downgrade();
        close_btn.connect_clicked(move |_| {
            if let Some(w) = w_w.upgrade() {
                w.close();
            }
        });
    }

    win_ctrl.append(&run_btn);
    win_ctrl.append(&theme_cycle_btn);
    win_ctrl.append(&min_btn);
    win_ctrl.append(&max_btn);
    win_ctrl.append(&close_btn);
    topbar.set_end_widget(Some(&win_ctrl));
    root.append(&handle);

    // === 2. HORIZONTAL NAVIGATION BAR + COMPACT VIEW TOOLBAR ===
    let nav_bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    nav_bar.add_css_class("argus-nav-bar");

    let tabs_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    tabs_box.set_hexpand(true);

    let tab_specs = [
        (PageId::Processes, "Processes"),
        (PageId::Performance, "Performance"),
        (PageId::Services, "Services"),
        (PageId::Startup, "Startup"),
        (PageId::Connections, "Connections"),
        (PageId::History, "History"),
        (PageId::FileLocks, "File Locks"),
        (PageId::Settings, "Settings"),
        (PageId::About, "About"),
    ];
    let mut tab_buttons: Vec<(PageId, gtk::Button)> = Vec::new();
    for (pid, label) in tab_specs {
        let btn = gtk::Button::with_label(label);
        btn.add_css_class("argus-nav-tab");
        if pid == PageId::Processes {
            btn.add_css_class("active");
        }
        let nav_c = call_nav.clone();
        btn.connect_clicked(move |_| nav_c(pid, None));
        tabs_box.append(&btn);
        tab_buttons.push((pid, btn));
    }
    nav_bar.append(&tabs_box);

    let proc_tools = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let view_seg = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    view_seg.add_css_class("argus-segmented");

    let view_specs = [
        (ProcessViewMode::Apps, "view-grid-symbolic", "Apps view (grouped)"),
        (
            ProcessViewMode::Tree,
            "view-list-bullet-symbolic",
            "Process tree view",
        ),
        (
            ProcessViewMode::List,
            "view-list-symbolic",
            "Flat process list",
        ),
        (
            ProcessViewMode::Distribution,
            "view-paged-symbolic",
            "Distribution treemap",
        ),
    ];
    let mut view_buttons: Vec<(ProcessViewMode, gtk::Button)> = Vec::new();
    for (mode, icon, tip) in view_specs {
        let b = gtk::Button::from_icon_name(icon);
        b.add_css_class("argus-icon-btn");
        b.set_tooltip_text(Some(tip));
        if mode == ProcessViewMode::Apps {
            b.add_css_class("active");
        }
        let st_c = state.clone();
        let ref_c = call_refresh.clone();
        b.connect_clicked(move |_| {
            st_c.borrow_mut().proc_view_mode = mode;
            ref_c();
        });
        view_seg.append(&b);
        view_buttons.push((mode, b));
    }
    proc_tools.append(&view_seg);

    let fav_filter_btn = gtk::Button::from_icon_name("non-starred-symbolic");
    fav_filter_btn.add_css_class("argus-icon-btn");
    fav_filter_btn.set_tooltip_text(Some("Show favorite processes only"));
    {
        let st_c = state.clone();
        let ref_c = call_refresh.clone();
        fav_filter_btn.connect_clicked(move |_| {
            let mut st = st_c.borrow_mut();
            st.only_favorites = !st.only_favorites;
            drop(st);
            ref_c();
        });
    }

    let hide_sys_btn = gtk::Button::from_icon_name("view-conceal-symbolic");
    hide_sys_btn.add_css_class("argus-icon-btn");
    hide_sys_btn.set_tooltip_text(Some("Hide system / root processes"));
    {
        let st_c = state.clone();
        let ref_c = call_refresh.clone();
        hide_sys_btn.connect_clicked(move |_| {
            let mut st = st_c.borrow_mut();
            st.prefs.hide_system_procs = !st.prefs.hide_system_procs;
            st.prefs.save();
            drop(st);
            ref_c();
        });
    }

    let inspector_btn = gtk::Button::from_icon_name("sidebar-show-right-symbolic");
    inspector_btn.add_css_class("argus-icon-btn");
    inspector_btn.add_css_class("active");
    inspector_btn.set_tooltip_text(Some("Toggle right inspector pane"));
    {
        let st_c = state.clone();
        let ref_c = call_refresh.clone();
        inspector_btn.connect_clicked(move |_| {
            let mut st = st_c.borrow_mut();
            st.prefs.show_inspector = !st.prefs.show_inspector;
            st.prefs.save();
            drop(st);
            ref_c();
        });
    }

    proc_tools.append(&fav_filter_btn);
    proc_tools.append(&hide_sys_btn);
    proc_tools.append(&inspector_btn);
    nav_bar.append(&proc_tools);
    root.append(&nav_bar);

    // === 3. PAGE STACK ===
    let stack = gtk::Stack::new();
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.set_transition_duration(110);
    stack.set_hexpand(true);
    stack.set_vexpand(true);

    let proc_page = Rc::new(build_processes_page(
        state.clone(),
        call_nav.clone(),
        call_refresh.clone(),
    ));
    let perf_page = Rc::new(build_performance_page());
    let svc_page = Rc::new(build_services_page(state.clone(), call_refresh.clone()));
    let startup_page = Rc::new(build_startup_page(state.clone(), call_refresh.clone()));
    let conn_page = Rc::new(build_connections_page(state.clone(), call_refresh.clone()));
    let hist_page = Rc::new(build_history_page(state.clone(), call_refresh.clone()));
    let locks_page = Rc::new(build_filelocks_page(state.clone(), call_refresh.clone()));
    let settings_page = Rc::new(build_settings_page());
    let about_page = build_about_page();

    stack.add_named(&proc_page.root, Some("processes"));
    stack.add_named(&perf_page.root, Some("performance"));
    stack.add_named(&svc_page.root, Some("services"));
    stack.add_named(&startup_page.root, Some("startup"));
    stack.add_named(&conn_page.root, Some("connections"));
    stack.add_named(&hist_page.root, Some("history"));
    stack.add_named(&locks_page.root, Some("filelocks"));
    stack.add_named(&settings_page.root, Some("settings"));
    stack.add_named(&about_page, Some("about"));
    root.append(&stack);

    // === 4. BOTTOM STATUS BAR ===
    let statusbar = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    statusbar.add_css_class("argus-statusbar");

    let sb_left = gtk::Label::new(Some(concat!("v", env!("CARGO_PKG_VERSION"))));
    sb_left.set_hexpand(true);
    sb_left.set_xalign(0.0);

    let toast_lbl = gtk::Label::new(None);
    toast_lbl.add_css_class("argus-toast");
    toast_lbl.set_visible(false);

    let live_dot = gtk::Label::new(Some("●"));
    live_dot.add_css_class("argus-dot-cpu");

    let pause_btn = gtk::Button::with_label("Updates every 1 s");
    pause_btn.add_css_class("argus-col-btn");
    pause_btn.set_tooltip_text(Some("Click or press Space to pause/resume live updates"));
    {
        let st_c = state.clone();
        let ref_c = call_refresh.clone();
        pause_btn.connect_clicked(move |_| {
            let mut st = st_c.borrow_mut();
            st.paused = !st.paused;
            drop(st);
            ref_c();
        });
    }

    let user_badge = gtk::Label::new(Some("🛡 Standard user"));
    user_badge.add_css_class("argus-faint");

    statusbar.append(&sb_left);
    statusbar.append(&toast_lbl);
    statusbar.append(&live_dot);
    statusbar.append(&pause_btn);
    statusbar.append(&user_badge);
    root.append(&statusbar);

    // Theme reload callback (gracefully retains last valid palette if Omarchy is mid-swap)
    let on_theme_change: Rc<dyn Fn()> = {
        let st_c = state.clone();
        let css_c = css_provider.clone();
        let logo_c = logo_area.clone();
        let ref_c = call_refresh.clone();
        Rc::new(move || {
            let pal = {
                let mut st = st_c.borrow_mut();
                let mode = st.prefs.theme_mode;
                let fp = omarchy_theme_fingerprint();
                let next_pal = match mode {
                    ThemeMode::AutoOmarchy => {
                        if let Some(om) = load_omarchy_colors() {
                            Palette::from_omarchy(&om)
                        } else if st.snapshot.is_omarchy
                            && st.palette.name != "Argus Dark"
                            && st.palette.name != "Argus Light"
                        {
                            // Mid-swap write in progress: keep last valid palette until swap finishes
                            st.palette.clone()
                        } else {
                            Palette::argus_dark()
                        }
                    }
                    other => Palette::resolve(other),
                };
                st.palette = next_pal.clone();
                st.omarchy_fingerprint = fp;
                next_pal
            };
            apply_palette_css(&css_c, &pal);
            logo_c.queue_draw();
            ref_c();
        })
    };

    {
        let st_c = state.clone();
        let th_c = on_theme_change.clone();
        theme_cycle_btn.connect_clicked(move |_| {
            {
                let mut st = st_c.borrow_mut();
                st.prefs.theme_mode = match st.prefs.theme_mode {
                    ThemeMode::AutoOmarchy => ThemeMode::ArgusDark,
                    ThemeMode::ArgusDark => ThemeMode::ArgusLight,
                    ThemeMode::ArgusLight => ThemeMode::AutoOmarchy,
                };
                st.prefs.save();
            }
            th_c();
        });
    }

    // Master Refresh Function
    let refresh_fn: Rc<dyn Fn()> = {
        let st_c = state.clone();
        let proc_p = proc_page.clone();
        let perf_p = perf_page.clone();
        let svc_p = svc_page.clone();
        let start_p = startup_page.clone();
        let conn_p = conn_page.clone();
        let hist_p = hist_page.clone();
        let locks_p = locks_page.clone();
        let set_p = settings_page.clone();
        let sb_left_c = sb_left.clone();
        let toast_c = toast_lbl.clone();
        let pause_c = pause_btn.clone();
        let user_c = user_badge.clone();
        let fav_b = fav_filter_btn.clone();
        let sys_b = hide_sys_btn.clone();
        let insp_b = inspector_btn.clone();
        let proc_tools_c = proc_tools.clone();
        let nav_c = call_nav.clone();
        let ref_c = call_refresh.clone();
        let th_c = on_theme_change.clone();
        let v_btns = view_buttons.clone();

        Rc::new(move || {
            let page = {
                let st = st_c.borrow();
                let s = &st.snapshot;
                sb_left_c.set_text(&format!(
                    "v{}   Threads {}   Handles {}   Cached {}   Swap {}   Uptime {}",
                    env!("CARGO_PKG_VERSION"),
                    format_count(s.total_threads),
                    format_count(s.total_fds),
                    format_bytes(s.memory.cached_bytes),
                    format_bytes(s.memory.swap_used_bytes),
                    format_uptime(s.uptime_secs),
                ));

                if st.paused {
                    pause_c.set_label("Paused (Space to resume)");
                } else {
                    let ms = st.prefs.update_interval_ms;
                    if ms % 1000 == 0 {
                        pause_c.set_label(&format!("Updates every {} s", ms / 1000));
                    } else if ms % 100 == 0 {
                        pause_c.set_label(&format!("Updates every {:.1} s", ms as f64 / 1000.0));
                    } else {
                        pause_c.set_label(&format!("Updates every {:.2} s", ms as f64 / 1000.0));
                    }
                }

                user_c.set_text(if s.is_root {
                    "🛡 Root"
                } else if s.is_omarchy {
                    "⚡ Omarchy · Standard user"
                } else {
                    "🛡 Standard user"
                });

                if let Some(ref t) = st.status_toast {
                    toast_c.set_text(t);
                    toast_c.set_visible(true);
                } else {
                    toast_c.set_visible(false);
                }

                set_active_class(&fav_b, st.only_favorites);
                set_active_class(&sys_b, st.prefs.hide_system_procs);
                set_active_class(&insp_b, st.prefs.show_inspector);
                proc_tools_c.set_visible(st.active_page == PageId::Processes);
                for (m, b) in &v_btns {
                    set_active_class(b, *m == st.proc_view_mode);
                }
                st.active_page
            };

            match page {
                PageId::Processes => refresh_processes_page(&proc_p, st_c.clone(), ref_c.clone()),
                PageId::Performance => {
                    refresh_performance_page(&perf_p, st_c.clone(), ref_c.clone())
                }
                PageId::Services => refresh_services_page(&svc_p, st_c.clone(), ref_c.clone()),
                PageId::Startup => refresh_startup_page(&start_p, st_c.clone(), ref_c.clone()),
                PageId::Connections => {
                    refresh_connections_page(&conn_p, st_c.clone(), nav_c.clone(), ref_c.clone())
                }
                PageId::History => refresh_history_page(&hist_p, st_c.clone(), ref_c.clone()),
                PageId::FileLocks => refresh_filelocks_page(&locks_p, st_c.clone(), ref_c.clone()),
                PageId::Settings => {
                    refresh_settings_page(&set_p, st_c.clone(), th_c.clone(), ref_c.clone())
                }
                PageId::About => {}
            }
        })
    };

    // Master Navigation Function
    let navigate_fn: Rc<dyn Fn(PageId, Option<PerfDevice>)> = {
        let st_c = state.clone();
        let stack_c = stack.clone();
        let tabs = tab_buttons.clone();
        let ref_c = refresh_fn.clone();
        Rc::new(move |page, perf_dev| {
            {
                let mut st = st_c.borrow_mut();
                st.active_page = page;
                if let Some(dev) = perf_dev {
                    st.perf_device = dev;
                }
            }
            let name = match page {
                PageId::Processes => "processes",
                PageId::Performance => "performance",
                PageId::Services => "services",
                PageId::Startup => "startup",
                PageId::Connections => "connections",
                PageId::History => "history",
                PageId::FileLocks => "filelocks",
                PageId::Settings => "settings",
                PageId::About => "about",
            };
            stack_c.set_visible_child_name(name);
            for (pid, btn) in &tabs {
                set_active_class(btn, *pid == page);
            }
            ref_c();
        })
    };

    *refresh_slot.borrow_mut() = Some(refresh_fn.clone());
    *nav_slot.borrow_mut() = Some(navigate_fn.clone());

    // === 5. GLOBAL KEYBOARD SHORTCUTS (Capture phase so Up/Down/Left/Right work cleanly on the blue selection!) ===
    let key_ctrl = gtk::EventControllerKey::new();
    key_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let st_c = state.clone();
        let nav_c = navigate_fn.clone();
        let ref_c = refresh_fn.clone();
        let search_c = search_entry.clone();
        let proc_p_key = proc_page.clone();
        let win_w = window.downgrade();
        key_ctrl.connect_key_pressed(move |_, key, _, mods| {
            let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
            let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
            if ctrl {
                match key {
                    gdk::Key::f | gdk::Key::F => {
                        search_c.grab_focus();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::_1 => {
                        nav_c(PageId::Processes, None);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::_2 => {
                        nav_c(PageId::Performance, None);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::_3 => {
                        nav_c(PageId::Services, None);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::_4 => {
                        nav_c(PageId::Startup, None);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::_5 => {
                        nav_c(PageId::Connections, None);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::_6 => {
                        nav_c(PageId::History, None);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::_7 => {
                        nav_c(PageId::FileLocks, None);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::_8 => {
                        nav_c(PageId::Settings, None);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::_9 => {
                        nav_c(PageId::About, None);
                        return glib::Propagation::Stop;
                    }
                    _ => {}
                }
            }

            let editing_text = win_w
                .upgrade()
                .and_then(|w| gtk::prelude::GtkWindowExt::focus(&w))
                .is_some_and(|f| {
                    f.is::<gtk::Entry>() || f.is::<gtk::Text>() || f.is::<gtk::TextView>()
                });

            // Space / Pause toggles live pause when not typing in an input field
            if !editing_text && (key == gdk::Key::Pause || (!ctrl && !shift && key == gdk::Key::space))
            {
                let mut st = st_c.borrow_mut();
                st.paused = !st.paused;
                drop(st);
                ref_c();
                return glib::Propagation::Stop;
            }

            // Pressing Down or Return inside Search on Processes jumps straight into the filtered list!
            if editing_text
                && st_c.borrow().active_page == PageId::Processes
                && (key == gdk::Key::Down || key == gdk::Key::Return || key == gdk::Key::KP_Enter)
                && search_c.has_focus()
            {
                if let Some(win) = win_w.upgrade() {
                    gtk::prelude::GtkWindowExt::set_focus(&win, gtk::Widget::NONE);
                }
                let hit = {
                    let mut st = st_c.borrow_mut();
                    let next = step_selection(&st.displayed_rows, st.selected_proc, 1);
                    if let Some((idx, id)) = next {
                        st.selected_proc = Some(id);
                        st.selected_procs.clear();
                        st.selected_procs.insert(id);
                        Some(idx)
                    } else {
                        None
                    }
                };
                if let Some(idx) = hit {
                    ref_c();
                    scroll_process_row_into_view(&proc_p_key, idx as u32);
                }
                return glib::Propagation::Stop;
            }

            // Full arrow-key navigation starting strictly from the blue highlighted row on Processes!
            if !editing_text && st_c.borrow().active_page == PageId::Processes {
                let nav_delta: Option<isize> = match key {
                    gdk::Key::Down => Some(1),
                    gdk::Key::Up => Some(-1),
                    gdk::Key::Page_Down => Some(12),
                    gdk::Key::Page_Up => Some(-12),
                    gdk::Key::Home => Some(isize::MIN / 2),
                    gdk::Key::End => Some(isize::MAX / 2),
                    _ => None,
                };
                if let Some(delta) = nav_delta {
                    let target_hit = {
                        let mut st = st_c.borrow_mut();
                        let next = if delta == isize::MIN / 2 {
                            step_selection(&st.displayed_rows, None, 1)
                        } else if delta == isize::MAX / 2 {
                            step_selection(&st.displayed_rows, None, -1)
                        } else {
                            step_selection(&st.displayed_rows, st.selected_proc, delta)
                        };
                        if let Some((row_idx, id)) = next {
                            st.selected_proc = Some(id);
                            if shift {
                                st.selected_procs.insert(id);
                            } else {
                                st.selected_procs.clear();
                                st.selected_procs.insert(id);
                            }
                            Some(row_idx)
                        } else {
                            None
                        }
                    };
                    if let Some(row_idx) = target_hit {
                        ref_c();
                        scroll_process_row_into_view(&proc_p_key, row_idx as u32);
                    }
                    return glib::Propagation::Stop;
                }

                // Right / Left arrows expand or collapse the currently highlighted AppGroup / Tree row!
                if key == gdk::Key::Right || key == gdk::Key::Left {
                    let expand_want = key == gdk::Key::Right;
                    let changed = {
                        let mut st = st_c.borrow_mut();
                        if let Some(sel) = st.selected_proc {
                            if let Some(idx) = find_selected_row_index(&st.displayed_rows, sel) {
                                match st.displayed_rows.get(idx).cloned() {
                                    Some(ProcessRow::AppGroup { key: gkey, .. }) => {
                                        if expand_want {
                                            st.expanded_groups.insert(gkey)
                                        } else {
                                            st.expanded_groups.remove(&gkey)
                                        }
                                    }
                                    Some(ProcessRow::Process {
                                        info, has_children: true, ..
                                    }) => {
                                        if expand_want {
                                            st.collapsed_tree_pids.remove(&info.pid)
                                        } else {
                                            st.collapsed_tree_pids.insert(info.pid)
                                        }
                                    }
                                    _ => false,
                                }
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    };
                    if changed {
                        ref_c();
                    }
                    return glib::Propagation::Stop;
                }
            }

            // Delete / Shift+Delete ONLY operates when on the Processes page and not editing text!
            if !editing_text && key == gdk::Key::Delete {
                let (page, sel) = {
                    let st = st_c.borrow();
                    (st.active_page, st.selected_proc)
                };
                if page == PageId::Processes {
                    if let Some(proc_id) = sel {
                        if shift {
                            let msg = match terminate_process(proc_id, true) {
                                Ok(m) | Err(m) => m,
                            };
                            st_c.borrow_mut().status_toast = Some(msg);
                            ref_c();
                        } else if let Some(win) = win_w.upgrade() {
                            let name = st_c
                                .borrow()
                                .snapshot
                                .processes
                                .iter()
                                .find(|p| p.proc_id() == proc_id)
                                .map(|p| p.display_name.clone())
                                .unwrap_or_else(|| format!("PID {}", proc_id.pid));
                            let st_r = st_c.clone();
                            let ref_r = ref_c.clone();
                            show_confirm_dialog(
                                &win,
                                "End Task",
                                &format!(
                                    "Gracefully close {name} (PID {})? (Tip: Shift+Delete force-kills immediately)",
                                    proc_id.pid
                                ),
                                "End Task",
                                move || {
                                    let msg = match terminate_process(proc_id, false) {
                                        Ok(m) | Err(m) => m,
                                    };
                                    st_r.borrow_mut().status_toast = Some(msg);
                                    ref_r();
                                },
                            );
                        }
                        return glib::Propagation::Stop;
                    }
                }
            }

            if key == gdk::Key::Escape {
                if !search_c.text().is_empty() {
                    search_c.set_text("");
                } else {
                    let mut st = st_c.borrow_mut();
                    st.selected_proc = None;
                    st.selected_procs.clear();
                    drop(st);
                    ref_c();
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    window.add_controller(key_ctrl);

    // === 6. GLOBAL DRAG-AND-DROP FOR FILE LOCKS (ASYNC!) ===
    let drop_target = gtk::DropTarget::new(gio::File::static_type(), gdk::DragAction::COPY);
    {
        let st_c = state.clone();
        let nav_c = navigate_fn.clone();
        let ref_c = refresh_fn.clone();
        drop_target.connect_drop(move |_, value, _, _| {
            if let Ok(file) = value.get::<gio::File>() {
                if let Some(path) = file.path() {
                    let p_str = path.to_string_lossy().into_owned();
                    nav_c(PageId::FileLocks, None);
                    trigger_file_lock_scan(p_str, st_c.clone(), ref_c.clone());
                    return true;
                }
            }
            false
        });
    }
    window.add_controller(drop_target);

    // Initial render
    refresh_fn();

    // === 7. NON-BLOCKING SINGLE-ENGINE BACKGROUND TELEMETRY + OMARCHY WATCHER ===
    if let Some(mut engine) = bg_engine {
        let interval_atomic = Arc::new(AtomicU64::new(state.borrow().prefs.update_interval_ms));
        let paused_atomic = Arc::new(AtomicBool::new(false));
        let stop_atomic = Arc::new(AtomicBool::new(false));
        let latest_slot: Arc<Mutex<Option<SystemSnapshot>>> = Arc::new(Mutex::new(None));

        let worker_handle: Rc<RefCell<Option<JoinHandle<()>>>> = Rc::new(RefCell::new(None));
        {
            let iv = interval_atomic.clone();
            let pa = paused_atomic.clone();
            let stp = stop_atomic.clone();
            let slot = latest_slot.clone();
            let jh = std::thread::spawn(move || {
                let mut next_deadline = Instant::now()
                    + Duration::from_millis(iv.load(Ordering::Relaxed).clamp(250, 10_000));
                while !stp.load(Ordering::Relaxed) {
                    let wait_ms = iv.load(Ordering::Relaxed).clamp(250, 10_000);
                    let now = Instant::now();
                    if next_deadline > now {
                        let rem = next_deadline - now;
                        let step = rem.min(Duration::from_millis(40));
                        std::thread::sleep(step);
                        continue;
                    }
                    // Advance deadline cleanly without drifting by sample_time
                    next_deadline = now + Duration::from_millis(wait_ms);
                    if pa.load(Ordering::Relaxed) {
                        continue;
                    }
                    let snap = engine.sample();
                    if let Ok(mut guard) = slot.lock() {
                        *guard = Some(snap);
                    }
                }
            });
            *worker_handle.borrow_mut() = Some(jh);
        }

        // Stop & join background sampler cleanly when window closes
        {
            let stp = stop_atomic.clone();
            let jh_c = worker_handle.clone();
            let ref_slot_c = refresh_slot.clone();
            let nav_slot_c = nav_slot.clone();
            window.connect_close_request(move |_| {
                stp.store(true, Ordering::Relaxed);
                if let Some(jh) = jh_c.borrow_mut().take() {
                    let _ = jh.join();
                }
                // Break late-bound Rc closure cycles on shutdown
                *ref_slot_c.borrow_mut() = None;
                *nav_slot_c.borrow_mut() = None;
                glib::Propagation::Proceed
            });
        }

        // VSync-synced frame clock (60–144 FPS): sub-frame snapshot intake + silky continuous chart glide!
        let st_c = state.clone();
        let ref_c = refresh_fn.clone();
        let th_c = on_theme_change.clone();
        let proc_p = proc_page.clone();
        let perf_p = perf_page.clone();
        let last_omarchy_check = Rc::new(RefCell::new(Instant::now()));
        let toast_started = Rc::new(RefCell::new(None::<Instant>));

        window.add_tick_callback(move |_, _| {
            if stop_atomic.load(Ordering::Relaxed) {
                return glib::ControlFlow::Break;
            }

            let (page, paused, theme_mode) = {
                let st = st_c.borrow();
                paused_atomic.store(st.paused, Ordering::Relaxed);
                interval_atomic.store(st.prefs.update_interval_ms, Ordering::Relaxed);
                (st.active_page, st.paused, st.prefs.theme_mode)
            };

            // Check Omarchy theme changes at most twice per second (zero disk I/O at 60 FPS)
            if theme_mode == ThemeMode::AutoOmarchy
                && last_omarchy_check.borrow().elapsed() >= Duration::from_millis(500)
            {
                *last_omarchy_check.borrow_mut() = Instant::now();
                let need_theme_reload =
                    omarchy_theme_fingerprint() != st_c.borrow().omarchy_fingerprint;
                if need_theme_reload {
                    th_c();
                }
            }

            // Auto-clear status toast after ~3.5 seconds
            if st_c.borrow().status_toast.is_some() {
                let mut ts = toast_started.borrow_mut();
                let start = *ts.get_or_insert_with(Instant::now);
                if start.elapsed() >= Duration::from_millis(3500) {
                    *ts = None;
                    drop(ts);
                    st_c.borrow_mut().status_toast = None;
                    ref_c();
                }
            } else {
                *toast_started.borrow_mut() = None;
            }

            // Bounded single-slot latest snapshot intake (sub-frame latency — zero 160ms polling lag!)
            let latest = latest_slot.lock().ok().and_then(|mut g| g.take());
            if let Some(snap) = latest {
                st_c.borrow_mut().push_snapshot(snap, true);
                if matches!(page, PageId::Processes | PageId::Performance) {
                    ref_c();
                }
            } else if !paused {
                // Smooth VSync chart glide between telemetry ticks (zero process-table/layout work!)
                match page {
                    PageId::Processes => queue_processes_charts(&proc_p),
                    PageId::Performance => queue_performance_charts(&perf_p),
                    _ => {}
                }
            }
            glib::ControlFlow::Continue
        });
    } else {
        // Headless preview cleanup
        let ref_slot_c = refresh_slot.clone();
        let nav_slot_c = nav_slot.clone();
        window.connect_close_request(move |_| {
            *ref_slot_c.borrow_mut() = None;
            *nav_slot_c.borrow_mut() = None;
            glib::Propagation::Proceed
        });
    }

    ArgusWindow {
        window,
        state,
        refresh_fn,
        navigate_fn,
    }
}

fn apply_palette_css(provider: &gtk::CssProvider, palette: &Palette) {
    let css = generate_css(palette);
    provider.load_from_string(&css);
}

fn set_active_class(w: &impl IsA<gtk::Widget>, active: bool) {
    if active {
        w.add_css_class("active");
    } else {
        w.remove_css_class("active");
    }
}
