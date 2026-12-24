use crate::pages::processes::{clear_box, show_confirm_dialog};
use crate::state::AppState;
use argus_core::actions::terminate_process;
use argus_core::filelocks::find_file_locks;
use argus_core::types::ProcId;
use gtk::{gio, glib, prelude::*};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

pub struct FileLocksWidgets {
    pub root: gtk::Box,
    pub path_entry: gtk::Entry,
    pub status_lbl: gtk::Label,
    pub list_box: gtk::Box,
}

pub fn trigger_file_lock_scan(
    target: String,
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) {
    let clean = target.trim().to_string();
    if clean.is_empty() {
        {
            let mut st = state.borrow_mut();
            st.file_lock_target.clear();
            st.file_lock_hits.clear();
            st.file_lock_scanning = false;
        }
        on_refresh();
        return;
    }

    {
        let mut st = state.borrow_mut();
        st.file_lock_target = clean.clone();
        st.file_lock_scanning = true;
    }
    on_refresh();

    let (tx, rx) = mpsc::channel();
    let target_bg = clean.clone();
    std::thread::spawn(move || {
        let hits = find_file_locks(&target_bg);
        let _ = tx.send((target_bg, hits));
    });

    glib::timeout_add_local(Duration::from_millis(25), move || match rx.try_recv() {
        Ok((done_target, hits)) => {
            let mut st = state.borrow_mut();
            if st.file_lock_target == done_target {
                st.file_lock_hits = hits;
                st.file_lock_scanning = false;
            }
            drop(st);
            on_refresh();
            glib::ControlFlow::Break
        }
        Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(mpsc::TryRecvError::Disconnected) => {
            state.borrow_mut().file_lock_scanning = false;
            on_refresh();
            glib::ControlFlow::Break
        }
    });
}

pub fn build_filelocks_page(
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) -> FileLocksWidgets {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 10);
    root.set_margin_start(12);
    root.set_margin_end(12);
    root.set_margin_top(10);
    root.set_margin_bottom(10);
    root.set_hexpand(true);
    root.set_vexpand(true);

    let title = gtk::Label::new(Some("File & Folder Locks"));
    title.add_css_class("argus-page-title");
    title.set_xalign(0.0);
    root.append(&title);

    // Compact dropzone card with native File/Folder pickers + manual path input
    let drop_card = gtk::Box::new(gtk::Orientation::Vertical, 10);
    drop_card.add_css_class("argus-dropzone");

    let top_row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let ico = gtk::Image::from_icon_name("folder-open-symbolic");
    ico.set_pixel_size(24);
    ico.add_css_class("argus-muted");
    let sub = gtk::Label::new(Some(
        "Drop any file or folder onto this window, pick one below, or enter a path to find open handles and kernel locks.",
    ));
    sub.add_css_class("argus-muted");
    sub.set_wrap(true);
    sub.set_xalign(0.0);
    sub.set_hexpand(true);
    top_row.append(&ico);
    top_row.append(&sub);
    drop_card.append(&top_row);

    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let path_entry = gtk::Entry::new();
    path_entry.set_placeholder_text(Some("/path/to/locked/file-or-folder"));
    path_entry.set_hexpand(true);

    let pick_file_btn = gtk::Button::with_label("Choose File…");
    pick_file_btn.add_css_class("argus-btn");
    {
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        pick_file_btn.connect_clicked(move |btn| {
            let dialog = gtk::FileDialog::builder()
                .title("Select File to Inspect")
                .build();
            let win = btn.root().and_downcast::<gtk::Window>();
            let st_r = st_c.clone();
            let ref_r = ref_c.clone();
            dialog.open(win.as_ref(), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res {
                    if let Some(p) = file.path() {
                        trigger_file_lock_scan(
                            p.to_string_lossy().into_owned(),
                            st_r.clone(),
                            ref_r.clone(),
                        );
                    }
                }
            });
        });
    }

    let pick_dir_btn = gtk::Button::with_label("Choose Folder…");
    pick_dir_btn.add_css_class("argus-btn");
    {
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        pick_dir_btn.connect_clicked(move |btn| {
            let dialog = gtk::FileDialog::builder()
                .title("Select Folder to Inspect")
                .build();
            let win = btn.root().and_downcast::<gtk::Window>();
            let st_r = st_c.clone();
            let ref_r = ref_c.clone();
            dialog.select_folder(win.as_ref(), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res {
                    if let Some(p) = file.path() {
                        trigger_file_lock_scan(
                            p.to_string_lossy().into_owned(),
                            st_r.clone(),
                            ref_r.clone(),
                        );
                    }
                }
            });
        });
    }

    let scan_btn = gtk::Button::with_label("Find Locks");
    scan_btn.add_css_class("argus-btn-accent");
    {
        let entry_c = path_entry.clone();
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        scan_btn.connect_clicked(move |_| {
            trigger_file_lock_scan(entry_c.text().to_string(), st_c.clone(), ref_c.clone());
        });
    }
    {
        let st_c = state.clone();
        let ref_c = on_refresh.clone();
        path_entry.connect_activate(move |e| {
            trigger_file_lock_scan(e.text().to_string(), st_c.clone(), ref_c.clone());
        });
    }

    bar.append(&path_entry);
    bar.append(&pick_file_btn);
    bar.append(&pick_dir_btn);
    bar.append(&scan_btn);
    drop_card.append(&bar);
    root.append(&drop_card);

    let status_lbl = gtk::Label::new(Some("Ready — drop a file, pick one, or enter a path."));
    status_lbl.add_css_class("argus-muted");
    status_lbl.set_xalign(0.0);
    root.append(&status_lbl);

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

    FileLocksWidgets {
        root,
        path_entry,
        status_lbl,
        list_box,
    }
}

pub fn refresh_filelocks_page(
    w: &FileLocksWidgets,
    state: Rc<RefCell<AppState>>,
    on_refresh: Rc<dyn Fn()>,
) {
    clear_box(&w.list_box);
    let (target, hits, scanning, is_root) = {
        let st = state.borrow();
        (
            st.file_lock_target.clone(),
            st.file_lock_hits.clone(),
            st.file_lock_scanning,
            st.snapshot.is_root,
        )
    };
    if !target.is_empty() && w.path_entry.text().as_str() != target {
        w.path_entry.set_text(&target);
    }

    if scanning {
        w.status_lbl.set_text(&format!(
            "Scanning open file descriptors, memory maps, and kernel locks for '{target}'…"
        ));
        let lbl = gtk::Label::new(Some("Scanning running processes…"));
        lbl.add_css_class("argus-muted");
        lbl.set_margin_top(48);
        lbl.set_halign(gtk::Align::Center);
        w.list_box.append(&lbl);
        return;
    }

    if target.is_empty() {
        w.status_lbl.set_text(
            "Ready — drag and drop a file/folder anywhere on Argus Linux, or use Choose File / Choose Folder above.",
        );
        let empty = gtk::Box::new(gtk::Orientation::Vertical, 6);
        empty.set_margin_top(64);
        empty.set_halign(gtk::Align::Center);
        let ico = gtk::Image::from_icon_name("security-medium-symbolic");
        ico.set_pixel_size(32);
        ico.add_css_class("argus-faint");
        let txt = gtk::Label::new(Some(
            "No file selected yet — Argus inspects both kernel FLOCK/POSIX locks and open file handles.",
        ));
        txt.add_css_class("argus-muted");
        empty.append(&ico);
        empty.append(&txt);
        w.list_box.append(&empty);
        return;
    }

    if hits.is_empty() {
        let perm_note = if is_root {
            ""
        } else {
            " (Note: running as a standard user only inspects your own processes' open descriptors; root/system processes are hidden by Linux permissions.)"
        };
        w.status_lbl.set_text(&format!(
            "No accessible processes are holding '{target}' open.{perm_note}"
        ));
        return;
    }

    let kernel_lock_count = hits.iter().filter(|h| h.is_kernel_lock).count();
    let handle_count = hits.len() - kernel_lock_count;
    w.status_lbl.set_text(&format!(
        "Found {} match(es) for '{target}': {} kernel lock(s), {} open handle(s).",
        hits.len(),
        kernel_lock_count,
        handle_count
    ));

    for h in hits {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row.add_css_class("argus-proc-row");

        let col = gtk::Box::new(gtk::Orientation::Vertical, 1);
        col.set_hexpand(true);
        let top = gtk::Label::new(Some(&format!(
            "{}  (PID {} · {})",
            h.process_name, h.pid, h.user
        )));
        top.add_css_class("argus-proc-name");
        top.set_xalign(0.0);
        let sub = gtk::Label::new(Some(&h.matched_path));
        sub.add_css_class("argus-mono");
        sub.add_css_class("argus-faint");
        sub.set_xalign(0.0);
        sub.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        col.append(&top);
        col.append(&sub);

        let badge_txt = if h.is_kernel_lock {
            format!("Kernel Lock · {}", h.mode)
        } else {
            h.mode.clone()
        };
        let mode = gtk::Label::new(Some(&badge_txt));
        mode.add_css_class(if h.is_kernel_lock {
            "argus-badge-danger"
        } else {
            "argus-badge"
        });
        mode.set_valign(gtk::Align::Center);

        let end_btn = gtk::Button::with_label("End Task");
        end_btn.add_css_class("argus-btn-danger");
        end_btn.set_valign(gtk::Align::Center);
        {
            let target_id = ProcId {
                pid: h.pid,
                start_ticks: h.start_ticks,
            };
            let pname = h.process_name.clone();
            let tgt = target.clone();
            let st_c = state.clone();
            let ref_c = on_refresh.clone();
            end_btn.connect_clicked(move |btn| {
                if let Some(win) = btn.root().and_downcast::<gtk::Window>() {
                    let tgt2 = tgt.clone();
                    let st2 = st_c.clone();
                    let ref2 = ref_c.clone();
                    show_confirm_dialog(
                        &win,
                        "End Locking Process",
                        &format!(
                            "Send SIGTERM to {pname} (PID {}) so it releases this file?",
                            target_id.pid
                        ),
                        "End Task",
                        move || {
                            let msg = match terminate_process(target_id, false) {
                                Ok(m) | Err(m) => m,
                            };
                            st2.borrow_mut().status_toast = Some(msg);
                            trigger_file_lock_scan(tgt2.clone(), st2.clone(), ref2.clone());
                        },
                    );
                }
            });
        }

        row.append(&col);
        row.append(&mode);
        row.append(&end_btn);
        w.list_box.append(&row);
    }
}
