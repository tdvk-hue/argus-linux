use crate::pages::processes::clear_box;
use crate::state::AppState;
use crate::theme::ThemeMode;
use argus_core::actions::save_rules;
use argus_core::history::is_daemon_recording;
use gtk::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

pub struct SettingsWidgets {
    pub root: gtk::Box,
    pub content: gtk::Box,
}

pub fn build_settings_page() -> SettingsWidgets {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.set_margin_start(12);
    root.set_margin_end(12);
    root.set_margin_top(10);
    root.set_margin_bottom(10);
    root.set_hexpand(true);
    root.set_vexpand(true);

    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .hexpand(true)
        .vexpand(true)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 14);
    content.set_margin_end(8);
    scroll.set_child(Some(&content));
    root.append(&scroll);

    SettingsWidgets { root, content }
}

pub fn refresh_settings_page(
    w: &SettingsWidgets,
    state: Rc<RefCell<AppState>>,
    on_theme_change: Rc<dyn Fn()>,
    on_refresh: Rc<dyn Fn()>,
) {
    clear_box(&w.content);

    let title = gtk::Label::new(Some("Settings & Omarchy Integration"));
    title.add_css_class("argus-page-title");
    title.set_xalign(0.0);
    w.content.append(&title);

    // 1. Appearance & Omarchy Live Theme Sync
    let theme_card = section_card("Appearance & Omarchy Theme Sync");
    let (cur_mode, active_theme_name, omarchy_detected) = {
        let st = state.borrow();
        (
            st.prefs.theme_mode,
            st.palette.name.clone(),
            st.snapshot.is_omarchy,
        )
    };

    let info = gtk::Label::new(Some(&format!(
        "Active theme: {active_theme_name}  ·  Omarchy environment: {}",
        if omarchy_detected {
            "Detected (live-syncs ~/.config/omarchy/current/theme/colors.toml with automatic WCAG contrast checks)"
        } else {
            "Not detected on this PC (uses Argus Dark in Auto mode; automatically live-syncs on Omarchy)"
        }
    )));
    info.add_css_class("argus-muted");
    info.set_wrap(true);
    info.set_xalign(0.0);
    theme_card.append(&info);

    let mode_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    for (lbl, mode) in [
        ("Auto (Omarchy / Argus Dark)", ThemeMode::AutoOmarchy),
        ("Argus Dark", ThemeMode::ArgusDark),
        ("Argus Light", ThemeMode::ArgusLight),
    ] {
        let btn = gtk::Button::with_label(lbl);
        btn.add_css_class(if cur_mode == mode {
            "argus-btn-accent"
        } else {
            "argus-btn"
        });
        let st_c = state.clone();
        let th_c = on_theme_change.clone();
        btn.connect_clicked(move |_| {
            {
                let mut st = st_c.borrow_mut();
                st.prefs.theme_mode = mode;
                st.prefs.save();
            }
            th_c();
        });
        mode_row.append(&btn);
    }
    theme_card.append(&mode_row);
    w.content.append(&theme_card);

    // 2. Monitoring & Display Options
    let mon_card = section_card("Monitoring & Charts");
    let (cur_ms, fahr, kern, vitals, tips) = {
        let st = state.borrow();
        (
            st.prefs.update_interval_ms,
            st.prefs.fahrenheit,
            st.prefs.show_kernel_time,
            st.prefs.show_vitals_band,
            st.prefs.show_tips,
        )
    };

    let spd_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let spd_lbl = gtk::Label::new(Some("Update speed:"));
    spd_lbl.add_css_class("argus-muted");
    spd_row.append(&spd_lbl);
    for (lbl, ms) in [
        ("0.25 s", 250),
        ("0.5 s", 500),
        ("1 s", 1000),
        ("2 s", 2000),
        ("5 s", 5000),
    ] {
        let btn = gtk::Button::with_label(lbl);
        btn.add_css_class(if cur_ms == ms {
            "argus-btn-accent"
        } else {
            "argus-btn"
        });
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        btn.connect_clicked(move |_| {
            let mut st = st_c.borrow_mut();
            st.prefs.update_interval_ms = ms;
            st.prefs.save();
            st.status_toast = Some(format!("Update interval set to {lbl}"));
            drop(st);
            ref_c();
        });
        spd_row.append(&btn);
    }
    mon_card.append(&spd_row);

    let toggles_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let temp_btn = gtk::Button::with_label(if fahr {
        "Temperature: °F"
    } else {
        "Temperature: °C"
    });
    temp_btn.add_css_class("argus-btn");
    {
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        temp_btn.connect_clicked(move |_| {
            let mut st = st_c.borrow_mut();
            st.prefs.fahrenheit = !st.prefs.fahrenheit;
            st.prefs.save();
            drop(st);
            ref_c();
        });
    }

    let kern_btn = gtk::Button::with_label(if kern {
        "CPU Kernel Overlay: On"
    } else {
        "CPU Kernel Overlay: Off"
    });
    kern_btn.add_css_class("argus-btn");
    {
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        kern_btn.connect_clicked(move |_| {
            let mut st = st_c.borrow_mut();
            st.prefs.show_kernel_time = !st.prefs.show_kernel_time;
            st.prefs.save();
            drop(st);
            ref_c();
        });
    }

    let vitals_btn = gtk::Button::with_label(if vitals {
        "Top Sparkline Ribbon: Shown"
    } else {
        "Top Sparkline Ribbon: Hidden"
    });
    vitals_btn.add_css_class("argus-btn");
    {
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        vitals_btn.connect_clicked(move |_| {
            let mut st = st_c.borrow_mut();
            st.prefs.show_vitals_band = !st.prefs.show_vitals_band;
            st.prefs.save();
            drop(st);
            ref_c();
        });
    }

    let tips_btn = gtk::Button::with_label(if tips {
        "Quick Tips: Shown"
    } else {
        "Quick Tips: Hidden"
    });
    tips_btn.add_css_class("argus-btn");
    {
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        tips_btn.connect_clicked(move |_| {
            let mut st = st_c.borrow_mut();
            st.prefs.show_tips = !st.prefs.show_tips;
            st.prefs.save();
            drop(st);
            ref_c();
        });
    }

    toggles_row.append(&temp_btn);
    toggles_row.append(&kern_btn);
    toggles_row.append(&vitals_btn);
    toggles_row.append(&tips_btn);
    mon_card.append(&toggles_row);

    let daemon_status = if is_daemon_recording() {
        "Background history daemon: Active (recording daily private 0600 logs in ~/.local/share/argus-linux/history/)"
    } else {
        "Background history daemon: Not running (Argus records while this window is open)"
    };
    let d_lbl = gtk::Label::new(Some(daemon_status));
    d_lbl.add_css_class("argus-faint");
    d_lbl.set_xalign(0.0);
    d_lbl.set_wrap(true);
    mon_card.append(&d_lbl);

    w.content.append(&mon_card);

    // 3. Persistent Auto-Rules
    let rules_card = section_card("Automatic Process Rules");
    let rules = state.borrow().rules.clone();
    if rules.is_empty() {
        let l = gtk::Label::new(Some(
            "No automatic rules yet. Select any process on the Processes page and click 'Save Rule' to automatically put it into Efficiency Mode whenever it starts.",
        ));
        l.add_css_class("argus-muted");
        l.set_wrap(true);
        l.set_xalign(0.0);
        rules_card.append(&l);
    } else {
        for (idx, r) in rules.iter().enumerate() {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let lbl = gtk::Label::new(Some(&format!(
                "{}  →  {}{}",
                r.match_name,
                if r.efficiency_mode {
                    "Efficiency Mode (nice +15, idle I/O)"
                } else {
                    "Custom priority"
                },
                r.nice.map(|n| format!(" [nice {n}]")).unwrap_or_default()
            )));
            lbl.set_hexpand(true);
            lbl.set_xalign(0.0);
            let del = gtk::Button::with_label("Remove");
            del.add_css_class("argus-btn-danger");
            let st_c = state.clone();
            let ref_c = on_refresh.clone();
            del.connect_clicked(move |_| {
                let mut st = st_c.borrow_mut();
                if idx < st.rules.len() {
                    st.rules.remove(idx);
                    let _ = save_rules(&st.rules);
                }
                drop(st);
                ref_c();
            });
            row.append(&lbl);
            row.append(&del);
            rules_card.append(&row);
        }
    }
    w.content.append(&rules_card);

    // 4. Built-in Read-Only AI Access (MCP Server)
    let mcp_card = section_card("AI Access (Read-Only MCP Server)");
    let mcp_info = gtk::Label::new(Some(
        "Connect Claude, Antigravity, Codex, or T3 Code to inspect live processes, sensors, ports, file locks, and 30-day history directly over stdio MCP (command lines are redacted by default unless requested):",
    ));
    mcp_info.add_css_class("argus-muted");
    mcp_info.set_wrap(true);
    mcp_info.set_xalign(0.0);
    mcp_card.append(&mcp_info);

    let snippet = r#"{ "mcpServers": { "argus-linux": { "command": "argus-linux", "args": ["--mcp"] } } }"#;
    let code = gtk::Label::new(Some(snippet));
    code.add_css_class("argus-mono");
    code.set_selectable(true);
    code.set_xalign(0.0);
    mcp_card.append(&code);

    let copy_mcp = gtk::Button::with_label("Copy MCP Config");
    copy_mcp.add_css_class("argus-btn");
    copy_mcp.set_halign(gtk::Align::Start);
    {
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        copy_mcp.connect_clicked(move |b| {
            b.clipboard().set_text(snippet);
            st_c.borrow_mut().status_toast = Some("Copied MCP server config".to_string());
            ref_c();
        });
    }
    mcp_card.append(&copy_mcp);
    w.content.append(&mcp_card);
}

fn section_card(title: &str) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 8);
    b.add_css_class("argus-inspector");
    let t = gtk::Label::new(Some(title));
    t.add_css_class("argus-section-title");
    t.set_xalign(0.0);
    b.append(&t);
    b
}
