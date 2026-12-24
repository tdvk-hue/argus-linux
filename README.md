# Argus Linux

**A fast, modern, information-rich Linux task manager — inspired by and building upon [Ray-lea/Argus](https://github.com/Ray-lea/Argus), engineered natively in Rust + GTK4 for Fedora Workstation and Omarchy (Arch Linux + Hyprland).**

## Highlights

- **Exact Argus visual design**: dark (`#202020`) & light (`#f3f3f3`) themes, live top KPI sparkline cards with fading monotone cubic Bézier curves, heat-mapped CPU/Memory/Disk/GPU cells, grouped Apps / Process Tree / Flat List / Squarified Treemap views, and collapsible `This PC` / Process Inspector pane.
- **Native Omarchy support**: automatically detects and live-watches `~/.config/omarchy/current/theme/colors.toml`, adapts all surfaces & charts when you switch themes, ships with Hyprland floating/shortcut rules and an Arch `PKGBUILD`, and requires zero GNOME-only libraries.
- **Zero-sudo deep Linux telemetry**:
  - Per-core CPU usage, kernel-time dashed overlay, live frequencies, `k10temp`/`coretemp` temperature, RAPL power
  - Memory + Zram + PSI pressure
  - Per-drive NVMe/SSD read/write speeds, IOPS, active %, temperatures, mountpoints
  - AMD (`amdgpu`), Intel, and NVIDIA (`nvidia-smi`) GPU utilization, VRAM, edge/junction/memory temps, power, clocks, fans + per-process GPU/VRAM via `/proc/<pid>/fdinfo`
  - Complete **Sensors & Fans** tab reading every `hwmon` chip and wireless battery
- **Troubleshooting & control**:
  - **Systemd Services** (system + user) with Start/Stop/Restart/Enable/Disable (`pkexec`) and live `journalctl` log tail
  - **Startup Apps** (XDG User/System, `systemd --user`, and Omarchy/Hyprland `exec-once`)
  - **Connections & Ports** mapped to owning PIDs
  - **30-day Resource History** with click-to-inspect busiest processes (plus a lightweight background recorder service)
  - **File & Folder Locks**: drop any file/folder onto the window to find every process holding it open
  - **Automatic Process Rules** (Efficiency Mode: `nice +15` + idle I/O) & sustained memory-leak detection
  - **Built-in Read-Only MCP Server**: run `argus-linux --mcp` for Claude / Codex / Antigravity / T3 Code

## Install on Fedora or Omarchy

```bash
git clone https://github.com/tdvk-hue/argus-linux.git
cd argus-linux
./install.sh
```

Or on Arch / Omarchy as a native pacman package:

```bash
git clone https://github.com/tdvk-hue/argus-linux.git
cd argus-linux
makepkg -si
```

> **Note:** On this fork of [Ray-lea/Argus](https://github.com/Ray-lea/Argus), the Linux Rust + GTK4 port lives on the default `linux` branch while upstream's Windows `main` history remains untouched.

## License

GNU Affero General Public License v3.0 or later (`AGPL-3.0-or-later`), crediting [Ray-lea/Argus](https://github.com/Ray-lea/Argus) for the original Windows task manager design and inspiration.
