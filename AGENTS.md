# Argus Linux — Agent Instructions

## What this project is
**Argus Linux** (`argus-linux`) is a fast, native Rust + GTK4 Linux task manager and system monitor built for **Fedora Workstation (GNOME Wayland)** and **Omarchy (Arch Linux + Hyprland)**.

It reproduces and exceeds the visual craft, speed, and feature set of [Ray-lea/Argus](https://github.com/Ray-lea/Argus) (AGPL-3.0-or-later), adding native Linux capabilities:
- `/proc` + `/sys` + `hwmon` + DRM (`amdgpu`, Intel, NVIDIA) telemetry with zero sudo required for everyday use
- Live per-process GPU/VRAM metrics via `/proc/<pid>/fdinfo`
- Exact Argus aesthetic (dark `#202020`, light `#f3f3f3`, live KPI sparkline ribbon with fading curves, heat-mapped cells, collapsible `This PC` / Process Inspector pane)
- **Live Omarchy theme sync**: watches `~/.config/omarchy/current/theme/colors.toml` and seamlessly adapts all colors and charts when the user switches Omarchy themes
- Process views: Apps, Process Tree, Flat List, Squarified Treemap Distribution
- Performance views: CPU (overall + per-core live grid + kernel time overlay), Memory & Zram, Disks (per drive + NVMe temps/SMART), Network, GPU, and Sensors & Fans
- `systemd` services (user + system, with live `journalctl` viewer)
- Startup apps (XDG autostart + `systemd --user` + Hyprland `exec-once`)
- Connections & Ports (`/proc/net/*` mapped to PIDs)
- 30-day persistent History timeline with click-to-inspect busiest processes
- File Locks (drag-and-drop any file/folder onto the window to find locking processes)
- Per-process rules (nice/priority, ionice/Efficiency mode, CPU affinity) + memory-leak & zombie detection
- Built-in read-only MCP server (`argus-linux --mcp`) for AI assistants

## Workspace layout
- `crates/argus-core`: Zero-UI Linux telemetry, process actions, systemd/startup/connections/filelocks, 30-day history store, Omarchy theme parser, and MCP stdio server.
- `crates/argus-view-logic`: Pure-Rust UI logic (heat-mapping, squarified treemap, dynamic rate scaling, formatting, process grouping/tree/sorting).
- `crates/argus-ui`: Native Rust + GTK4 (`gtk4` 0.11, `v4_14`) + Cairo custom charts and pages.
- `install.sh` / `uninstall.sh` / `PKGBUILD`: Fedora + Arch/Omarchy installation and packaging.

## Build & verify
```bash
cargo test --workspace
cargo build --release
./target/release/argus-linux --render-preview /tmp/argus-preview.png
```

## Rules
- Keep GTK4 dependency compatible with `v4_14` so both Fedora and Arch/Omarchy compile cleanly.
- Never require GNOME-only libraries (no `libadwaita` hard dependency) so Omarchy / Hyprland stays lightweight and theme-pure.
- Approved GitHub remote: `https://github.com/tdvk-hue/argus-linux` (fork of `Ray-lea/Argus`, default branch `linux`). Never commit secrets, personal names, hostnames, or `HANDOVER.md`.
- Explain changes in plain, friendly language.
