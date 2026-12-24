# Maintainer: tdvk-hue
# Arch Linux / Omarchy PKGBUILD for Argus Linux
pkgname=argus-linux
pkgver=1.0.0
pkgrel=2
pkgdesc="Fast, modern, information-rich Linux task manager inspired by Argus, with native Omarchy theme sync"
arch=('x86_64' 'aarch64')
url="https://github.com/tdvk-hue/argus-linux"
license=('AGPL-3.0-or-later')
depends=('gtk4' 'polkit')
makedepends=('rust' 'cargo' 'pkgconf')
optdepends=(
    'hyprland: Omarchy floating window rules & shortcuts'
    'systemd: service management, journalctl logs, and background history daemon'
)

build() {
    cd "$startdir"
    export CARGO_TARGET_DIR="$startdir/target"
    cargo build --release --locked
}

check() {
    cd "$startdir"
    export CARGO_TARGET_DIR="$startdir/target"
    cargo test --workspace --locked
}

package() {
    cd "$startdir"
    install -Dm755 "target/release/argus-linux" "$pkgdir/usr/bin/argus-linux"
    install -Dm644 "assets/argus-linux.desktop" "$pkgdir/usr/share/applications/io.argus.linux.desktop"
    install -Dm644 "assets/argus-linux.svg" "$pkgdir/usr/share/icons/hicolor/scalable/apps/argus-linux.svg"
    install -Dm644 "assets/omarchy/hyprland-rules.conf" "$pkgdir/usr/share/argus-linux/omarchy-hyprland-rules.conf"
    install -Dm644 "LICENSE" "$pkgdir/usr/share/licenses/$pkgname/LICENSE"

    install -dm755 "$pkgdir/usr/lib/systemd/user"
    sed 's|%h/.local/bin/argus-linux|/usr/bin/argus-linux|g' \
        "assets/argus-linux-history.service" \
        > "$pkgdir/usr/lib/systemd/user/argus-linux-history.service"
    chmod 644 "$pkgdir/usr/lib/systemd/user/argus-linux-history.service"
}
