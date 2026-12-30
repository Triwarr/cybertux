# Build and install locally on Arch / CachyOS:
#   makepkg -si
pkgname=cybertux
pkgver=0.10.2
pkgrel=1
pkgdesc="Native Linux file transfer client (SFTP, FTP/FTPS, WebDAV, S3, Azure, GCS, B2)"
arch=('x86_64' 'aarch64')
url="https://github.com/Triwarr/cybertux"
license=('GPL-3.0-or-later')
depends=('gtk3' 'dbus' 'libxkbcommon' 'libx11' 'libgl' 'xdg-utils')
makedepends=('cargo' 'pkgconf')
optdepends=('kwallet: save passwords on KDE' 'gnome-keyring: save passwords on GNOME')
# makepkg's own LTO flags break the C code in ring; Cargo.toml already does LTO for the Rust code.
options=('!lto')
source=()

build() {
  cd "$startdir"
  cargo build --release --locked
}

package() {
  cd "$startdir"
  install -Dm755 target/release/cybertux "$pkgdir/usr/bin/cybertux"
  install -Dm644 LICENSE "$pkgdir/usr/share/licenses/$pkgname/LICENSE"
  install -Dm644 assets/io.cybertux.CyberTux.desktop "$pkgdir/usr/share/applications/io.cybertux.CyberTux.desktop"
  for s in 16 24 32 48 64 128 256 512; do
    install -Dm644 "assets/icons/cybertux-$s.png" "$pkgdir/usr/share/icons/hicolor/${s}x${s}/apps/cybertux.png"
  done
}
