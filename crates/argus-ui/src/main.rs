mod charts;
mod pages;
mod state;
mod theme;
mod window;

use argus_core::actions::execute_verified_signal_cli;
use argus_core::history::{DaemonLock, HistoryRecorder};
use argus_core::mcp::run_mcp_stdio;
use argus_core::TelemetryEngine;
use gtk::prelude::*;
use gtk::{glib, gsk};
use state::{PageId, PerfDevice};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;
use theme::ThemeMode;
use window::build_argus_window;

const APP_ID: &str = "io.argus.linux";

fn main() -> glib::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("argus-linux {}", env!("CARGO_PKG_VERSION"));
        return glib::ExitCode::SUCCESS;
    }

    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "Argus Linux {} — Fast, modern Linux task manager for Fedora & Omarchy\n\n\
            USAGE:\n  \
              argus-linux [OPTIONS]\n\n\
            OPTIONS:\n  \
              --dark                     Start with Argus Dark theme\n  \
              --light                    Start with Argus Light theme\n  \
              --omarchy-theme <DIR>      Load Omarchy colors.toml from a custom theme folder\n  \
              --mcp                      Run built-in read-only MCP stdio server for AI assistants\n  \
              --daemon                   Run lightweight 30-day background history recorder\n  \
              --render-preview <PNG>     Render headless screenshot (--page <name> [--select-top])\n  \
              -V, --version              Print version\n  \
              -h, --help                 Print help",
            env!("CARGO_PKG_VERSION")
        );
        return glib::ExitCode::SUCCESS;
    }

    if let Some(pos) = args.iter().position(|a| a == "--omarchy-theme") {
        if let Some(dir) = args.get(pos + 1) {
            unsafe {
                std::env::set_var("ARGUS_OMARCHY_THEME_DIR", dir);
            }
        }
    }

    if args.iter().any(|a| a == "--mcp") {
        run_mcp_stdio();
        return glib::ExitCode::SUCCESS;
    }

    if args.iter().any(|a| a == "--daemon") {
        run_history_daemon();
        return glib::ExitCode::SUCCESS;
    }

    if let Some(pos) = args.iter().position(|a| a == "--signal-verified") {
        let rest = &args[pos + 1..];
        return match execute_verified_signal_cli(rest) {
            Ok(n) => {
                println!("OK:{n}");
                glib::ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                glib::ExitCode::FAILURE
            }
        };
    }

    if let Some(pos) = args.iter().position(|a| a == "--render-preview") {
        let Some(out_path) = args.get(pos + 1).cloned() else {
            eprintln!("Usage: argus-linux --render-preview <png-path> [--page processes|performance|sensors|services|startup|connections|history|filelocks|settings|about] [--light|--omarchy-theme <dir>] [--select-top]");
            return glib::ExitCode::FAILURE;
        };
        let page_name = args
            .iter()
            .position(|a| a == "--page")
            .and_then(|i| args.get(i + 1))
            .map(|s| s.as_str())
            .unwrap_or("processes");
        let is_light = args.iter().any(|a| a == "--light");
        let has_omarchy = args.iter().any(|a| a == "--omarchy-theme");
        let select_top = args.iter().any(|a| a == "--select-top");
        return render_preview_png(&out_path, page_name, is_light, has_omarchy, select_top);
    }

    let theme_override = if args.iter().any(|a| a == "--dark") {
        Some(ThemeMode::ArgusDark)
    } else if args.iter().any(|a| a == "--light") {
        Some(ThemeMode::ArgusLight)
    } else {
        None
    };

    let app = gtk::Application::builder().application_id(APP_ID).build();
    app.connect_activate(move |app| {
        if let Some(win) = app.active_window() {
            win.present();
            return;
        }
        let mut engine = TelemetryEngine::new();
        let _ = engine.sample();
        std::thread::sleep(Duration::from_millis(120));
        let initial_snap = engine.sample();
        // Move the single engine directly into the background thread — no second engine created!
        let argus = build_argus_window(Some(app), initial_snap, Some(engine), theme_override);
        argus.window.present();
    });
    app.run_with_args::<&str>(&[])
}

fn run_history_daemon() {
    let Some(_daemon_lock) = DaemonLock::try_acquire() else {
        eprintln!("argus-linux history daemon is already running; exiting.");
        return;
    };
    let mut engine = TelemetryEngine::new();
    let mut recorder = HistoryRecorder::new_daemon(15, 30);
    let _ = engine.sample();
    let mut prune_counter = 0u64;
    loop {
        std::thread::sleep(Duration::from_secs(15));
        let snap = engine.sample();
        recorder.maybe_record(&snap);
        prune_counter += 1;
        if prune_counter % 240 == 0 {
            recorder.prune_old();
        }
    }
}

fn render_preview_png(
    out_path: &str,
    page_name: &str,
    is_light: bool,
    use_omarchy: bool,
    select_top: bool,
) -> glib::ExitCode {
    if let Err(e) = gtk::init() {
        eprintln!("gtk::init failed: {e}");
        return glib::ExitCode::FAILURE;
    }

    let mut engine = TelemetryEngine::new();
    let _ = engine.sample();
    std::thread::sleep(Duration::from_millis(120));
    let initial_snap = engine.sample();

    let theme = if use_omarchy {
        Some(ThemeMode::AutoOmarchy)
    } else if is_light {
        Some(ThemeMode::ArgusLight)
    } else {
        Some(ThemeMode::ArgusDark)
    };
    let argus = build_argus_window(None, initial_snap, None, theme);

    if select_top {
        // Select the lead process of the highest-memory Apps group (or top process) so the row itself
        // is visibly highlighted right beside the open process inspector!
        let top_id = {
            let st = argus.state.borrow();
            let rows = argus_view_logic::rows::build_process_rows(
                &st.snapshot.processes,
                &argus_view_logic::rows::RowBuildOptions {
                    mode: st.proc_view_mode,
                    sort_col: st.sort_col,
                    sort_desc: st.sort_desc,
                    query: "",
                    only_favorites: false,
                    favorites: &st.favorites,
                    hide_system: false,
                    collapsed_sections: &st.collapsed_sections,
                    expanded_groups: &st.expanded_groups,
                    collapsed_tree_pids: &st.collapsed_tree_pids,
                    stability: None,
                },
            );
            rows.iter()
                .find_map(|r| match r {
                    argus_view_logic::rows::ProcessRow::AppGroup { lead_proc, name, .. }
                        if name.to_lowercase().contains("chrome") =>
                    {
                        Some(*lead_proc)
                    }
                    _ => None,
                })
                .or_else(|| {
                    rows.iter().find_map(|r| match r {
                        argus_view_logic::rows::ProcessRow::AppGroup { lead_proc, .. } => {
                            Some(*lead_proc)
                        }
                        argus_view_logic::rows::ProcessRow::Process { info, .. } => {
                            Some(info.proc_id())
                        }
                        _ => None,
                    })
                })
        };
        if let Some(id) = top_id {
            let mut st = argus.state.borrow_mut();
            st.selected_proc = Some(id);
            st.selected_procs.insert(id);
        }
    }

    // Seed 24 lively sparkline samples strictly WITHOUT side effects (no history write, no rule renice!)
    for _ in 0..24 {
        std::thread::sleep(Duration::from_millis(20));
        let snap = engine.sample();
        argus.state.borrow_mut().push_snapshot(snap, false);
    }

    let (target_page, perf_dev) = match page_name {
        "performance" => (PageId::Performance, Some(PerfDevice::Cpu)),
        "sensors" => (PageId::Performance, Some(PerfDevice::Sensors)),
        "services" => (PageId::Services, None),
        "startup" => (PageId::Startup, None),
        "connections" => (PageId::Connections, None),
        "history" => (PageId::History, None),
        "filelocks" => (PageId::FileLocks, None),
        "settings" => (PageId::Settings, None),
        "about" => (PageId::About, None),
        _ => (PageId::Processes, None),
    };
    (argus.navigate_fn)(target_page, perf_dev);
    (argus.refresh_fn)();

    let win = argus.window.clone();
    win.present();

    let out = out_path.to_string();
    let main_loop = glib::MainLoop::new(None, false);
    let ml_c = main_loop.clone();
    let ok = Rc::new(Cell::new(false));
    let ok_c = ok.clone();
    let st_c = argus.state.clone();
    let attempts = Rc::new(Cell::new(0u32));

    glib::timeout_add_local(Duration::from_millis(120), move || {
        let n = attempts.get() + 1;
        attempts.set(n);

        // Wait briefly for async page loaders (Services / Startup / Connections / History) to finish
        let async_ready = {
            let st = st_c.borrow();
            match target_page {
                PageId::Services => !st.services.is_empty(),
                PageId::Startup => !st.startup_items.is_empty(),
                PageId::Connections => !st.connections.is_empty(),
                PageId::History => !st.history_records.is_empty(),
                _ => true,
            }
        };
        if n < 3 || (!async_ready && n < 25) {
            return glib::ControlFlow::Continue;
        }

        let w = win.width().max(1360) as f32;
        let h = win.height().max(840) as f32;
        let paintable = gtk::WidgetPaintable::new(Some(&win));
        let snapshot = gtk::Snapshot::new();
        paintable.snapshot(&snapshot, w as f64, h as f64);

        let Some(node) = snapshot.to_node() else {
            if n < 30 {
                return glib::ControlFlow::Continue;
            }
            eprintln!("Snapshot produced no render node after {n} attempts");
            win.close();
            ml_c.quit();
            return glib::ControlFlow::Break;
        };

        let renderer = gsk::CairoRenderer::new();
        if renderer.realize(None::<&gtk::gdk::Surface>).is_ok() {
            let rect = gtk::graphene::Rect::new(0.0, 0.0, w, h);
            let tex = renderer.render_texture(&node, Some(&rect));
            if let Err(e) = tex.save_to_png(&out) {
                eprintln!("save_to_png failed: {e}");
            } else {
                println!("Saved preview screenshot to {out}");
                ok_c.set(true);
            }
            renderer.unrealize();
        } else {
            eprintln!("CairoRenderer realize failed");
        }
        win.close();
        ml_c.quit();
        glib::ControlFlow::Break
    });

    main_loop.run();
    if ok.get() {
        glib::ExitCode::SUCCESS
    } else {
        glib::ExitCode::FAILURE
    }
}
