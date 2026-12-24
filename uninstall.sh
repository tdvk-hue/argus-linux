#!/usr/bin/env bash
set -euo pipefail

systemctl --user disable --now argus-linux-history.service 2>/dev/null || true
rm -f "$HOME/.config/systemd/user/argus-linux-history.service"
systemctl --user daemon-reload 2>/dev/null || true

rm -f "$HOME/.local/bin/argus-linux"
rm -f "$HOME/.local/share/applications/io.argus.linux.desktop"
rm -f "$HOME/.local/share/applications/argus-linux.desktop"
rm -f "$HOME/.local/share/icons/hicolor/scalable/apps/argus-linux.svg"
rm -f "$HOME/.config/hypr/conf.d/argus-linux.conf"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true
fi

# Cleanly remove ONLY Argus-owned lines from ~/.config/hypr/hyprland.conf if present
HYPR_CONF="$HOME/.config/hypr/hyprland.conf"
if [[ -f "$HYPR_CONF" ]] && grep -q "argus-linux.conf" "$HYPR_CONF"; then
    python3 - "$HYPR_CONF" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
lines = p.read_text(encoding="utf-8", errors="ignore").splitlines(keepends=True)
out = []
i = 0
legacy_sources = {
    "source = ~/.config/hypr/conf.d/argus-linux.conf",
    "source=~/.config/hypr/conf.d/argus-linux.conf",
}
while i < len(lines):
    line = lines[i]
    # Remove marked block ONLY when a matching closing marker exists AND every inner line is Argus-owned!
    if line.strip() == "# >>> argus-linux >>>":
        end_idx = None
        for j in range(i + 1, len(lines)):
            s = lines[j].strip()
            if s == "# <<< argus-linux <<<":
                end_idx = j
                break
            # Stop immediately if another opening marker or any non-Argus line appears before closing
            if s == "# >>> argus-linux >>>" or (s != "" and s not in legacy_sources):
                break
        if end_idx is not None:
            i = end_idx + 1
            continue
    # Remove exact legacy un-marked lines from v0.1 install.sh only
    if (
        line.strip() == "# Argus Linux Task Manager"
        and i + 1 < len(lines)
        and lines[i + 1].strip() in legacy_sources
    ):
        i += 2
        continue
    if line.strip() in legacy_sources:
        i += 1
        continue
    out.append(line)
    i += 1
tmp = p.with_suffix(".conf.argus-tmp")
tmp.write_text("".join(out), encoding="utf-8")
tmp.replace(p)
PY
fi

# Cleanly remove GNOME custom shortcut if registered
if command -v gsettings >/dev/null 2>&1; then
    python3 - <<'PY'
import subprocess, ast
base = "org.gnome.settings-daemon.plugins.media-keys"
key_path = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/argus-linux/"
schema = f"{base}.custom-keybinding:{key_path}"
try:
    cur_raw = subprocess.check_output(["gsettings", "get", base, "custom-keybindings"], text=True).strip()
    if cur_raw.startswith("@as "):
        cur_raw = cur_raw[4:]
    bindings = ast.literal_eval(cur_raw)
    if isinstance(bindings, list) and key_path in bindings:
        bindings = [b for b in bindings if b != key_path]
        subprocess.run(["gsettings", "set", base, "custom-keybindings", str(bindings)], check=False)
        subprocess.run(["gsettings", "reset-recursively", schema], check=False)
except Exception:
    pass
PY
fi

echo "Argus Linux uninstalled (saved preferences and history remain in ~/.config/argus-linux and ~/.local/share/argus-linux)."
