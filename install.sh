#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_DIR="$HOME/.local/bin"
APP_DIR="$HOME/.local/share/applications"
ICON_DIR="$HOME/.local/share/icons/hicolor/scalable/apps"
SYSTEMD_USER_DIR="$HOME/.config/systemd/user"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT_DIR/target}"

for cmd in cargo rustc pkg-config; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
        echo "Error: required build tool '$cmd' not found in PATH." >&2
        exit 1
    fi
done
if ! pkg-config --exists gtk4; then
    echo "Error: GTK4 development headers (gtk4) not found via pkg-config." >&2
    exit 1
fi

echo "==> Building Argus Linux (release)..."
cd "$ROOT_DIR"
cargo build --release --locked

echo "==> Installing binary, desktop entry (io.argus.linux.desktop), and icon..."
mkdir -p "$BIN_DIR" "$APP_DIR" "$ICON_DIR" "$SYSTEMD_USER_DIR"
install -m 755 "$TARGET_DIR/release/argus-linux" "$BIN_DIR/argus-linux"
install -m 644 "$ROOT_DIR/assets/argus-linux.svg" "$ICON_DIR/argus-linux.svg"

# Remove legacy desktop filename if present so launchers don't show a duplicate
rm -f "$APP_DIR/argus-linux.desktop"
sed "s|^Exec=argus-linux|Exec=$BIN_DIR/argus-linux|" \
    "$ROOT_DIR/assets/argus-linux.desktop" > "$APP_DIR/io.argus.linux.desktop"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APP_DIR" 2>/dev/null || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
fi

# Install, enable, and restart the lightweight 30-day history recorder user service
sed "s|%h/.local/bin/argus-linux|$BIN_DIR/argus-linux|g" \
    "$ROOT_DIR/assets/argus-linux-history.service" > "$SYSTEMD_USER_DIR/argus-linux-history.service"
chmod 644 "$SYSTEMD_USER_DIR/argus-linux-history.service"
systemctl --user daemon-reload 2>/dev/null || true
systemctl --user enable argus-linux-history.service 2>/dev/null || true
systemctl --user restart argus-linux-history.service 2>/dev/null || true

# Omarchy / Hyprland integration (uses clearly marked Argus block so uninstall is 100% clean)
if [[ -d "$HOME/.config/hypr" || -d "$HOME/.config/omarchy" ]]; then
    echo "==> Detected Hyprland / Omarchy — installing window rules & shortcuts..."
    mkdir -p "$HOME/.config/hypr/conf.d"
    sed "s|exec, argus-linux|exec, $BIN_DIR/argus-linux|g" \
        "$ROOT_DIR/assets/omarchy/hyprland-rules.conf" > "$HOME/.config/hypr/conf.d/argus-linux.conf"
    if [[ -f "$HOME/.config/hypr/hyprland.conf" ]] && ! grep -q "argus-linux.conf" "$HOME/.config/hypr/hyprland.conf"; then
        printf '\n# >>> argus-linux >>>\nsource = ~/.config/hypr/conf.d/argus-linux.conf\n# <<< argus-linux <<<\n' >> "$HOME/.config/hypr/hyprland.conf"
    fi
    echo "    Omarchy theme sync is automatic (~/.config/omarchy/current/theme/colors.toml)."
fi

# GNOME Ctrl+Shift+Esc shortcut (safe: aborts if existing bindings cannot be read — never wipes user shortcuts!)
if command -v gsettings >/dev/null 2>&1 && [[ "${XDG_CURRENT_DESKTOP:-}" == *GNOME* || -n "$(pgrep -x gnome-shell || true)" ]]; then
    echo "==> Registering Ctrl+Shift+Esc shortcut in GNOME..."
    python3 - "$BIN_DIR/argus-linux" <<'PY'
import subprocess, sys, ast

bin_path = sys.argv[1]
base = "org.gnome.settings-daemon.plugins.media-keys"
key_path = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/argus-linux/"
schema = f"{base}.custom-keybinding:{key_path}"

try:
    cur_raw = subprocess.check_output(["gsettings", "get", base, "custom-keybindings"], text=True).strip()
    if cur_raw.startswith("@as "):
        cur_raw = cur_raw[4:]
    bindings = ast.literal_eval(cur_raw)
    if not isinstance(bindings, list):
        raise ValueError("unexpected gsettings format")
except Exception as exc:
    print(f"    Skipping GNOME shortcut registration (could not safely read existing shortcuts: {exc})", file=sys.stderr)
    sys.exit(0)

if key_path not in bindings:
    bindings.append(key_path)
    subprocess.run(["gsettings", "set", base, "custom-keybindings", str(bindings)], check=True)

subprocess.run(["gsettings", "set", schema, "name", "Argus Linux Task Manager"], check=True)
subprocess.run(["gsettings", "set", schema, "command", bin_path], check=True)
subprocess.run(["gsettings", "set", schema, "binding", "<Primary><Shift>Escape"], check=True)
PY
fi

echo "==> Done! Launch 'Argus Linux' from your app launcher, run 'argus-linux', or press Ctrl+Shift+Esc."
