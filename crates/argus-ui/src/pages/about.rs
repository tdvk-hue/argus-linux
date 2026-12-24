use gtk::prelude::*;

pub fn build_about_page() -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 14);
    root.set_margin_start(20);
    root.set_margin_end(20);
    root.set_margin_top(16);
    root.set_margin_bottom(16);
    root.set_hexpand(true);
    root.set_vexpand(true);

    let title = gtk::Label::new(Some("Argus Linux"));
    title.add_css_class("argus-page-title");
    title.set_xalign(0.0);
    root.append(&title);

    let desc = gtk::Label::new(Some(
        "A fast, native Rust + GTK4 Linux task manager built for Fedora Workstation (GNOME Wayland) and Omarchy (Arch Linux + Hyprland).\n\n\
        Inspired by and building upon the visual design, heat-mapping, squarified distribution treemap, and telemetry architecture of Ray-lea/Argus (AGPL-3.0-or-later) — expanded with Linux-native /proc + /sys + hwmon + DRM fdinfo GPU/VRAM telemetry, systemd journal logs, live Omarchy theme syncing, and a built-in read-only MCP server.",
    ));
    desc.add_css_class("argus-muted");
    desc.set_wrap(true);
    desc.set_xalign(0.0);
    root.append(&desc);

    let shortcuts = gtk::Box::new(gtk::Orientation::Vertical, 6);
    shortcuts.add_css_class("argus-inspector");
    let sh = gtk::Label::new(Some("Keyboard Shortcuts"));
    sh.add_css_class("argus-section-title");
    sh.set_xalign(0.0);
    shortcuts.append(&sh);

    for (k, v) in [
        ("Ctrl + 1 … 9", "Switch directly between pages"),
        ("Ctrl + F", "Focus live search across processes, services, ports, and startup items"),
        ("Space / Pause", "Pause or resume live telemetry updates"),
        ("Delete", "End selected process (SIGTERM)"),
        ("Shift + Delete", "Force kill selected process (SIGKILL)"),
        ("Ctrl + Shift + Esc", "Launch Argus Linux globally (configured by install.sh)"),
        ("Drag & Drop File", "Drop any file or folder onto the window to inspect File Locks"),
    ] {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let kl = gtk::Label::new(Some(k));
        kl.add_css_class("argus-kbd");
        kl.set_width_request(150);
        kl.set_xalign(0.0);
        let vl = gtk::Label::new(Some(v));
        vl.add_css_class("argus-muted");
        vl.set_xalign(0.0);
        row.append(&kl);
        row.append(&vl);
        shortcuts.append(&row);
    }
    root.append(&shortcuts);

    let lic = gtk::Label::new(Some(
        "License: GNU Affero General Public License v3.0 or later (AGPL-3.0-or-later) · Built in Rust + GTK4 · Zero telemetry.",
    ));
    lic.add_css_class("argus-faint");
    lic.set_xalign(0.0);
    root.append(&lic);

    root
}
