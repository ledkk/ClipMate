#!/usr/bin/env bash
#
# 打包 ClipMate 为 Linux 发行压缩包（二进制 + 图标 + .desktop）。
# 用法：scripts/package-linux.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

VERSION="$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"(.*)".*/\1/')"
ARCH="$(uname -m)"
NAME="ClipMate-$VERSION-linux-$ARCH"
DIST="$ROOT/dist"
PKG="$DIST/$NAME"

echo "==> 编译 release (v$VERSION)"
cargo build --release

echo "==> 组装 $PKG"
rm -rf "$PKG"
mkdir -p "$PKG/bin" "$PKG/share/applications" "$PKG/share/icons/hicolor/512x512/apps"
cp target/release/clipmate "$PKG/bin/clipmate"

if [[ -f assets/icon-1024.png ]]; then
  cp assets/icon-1024.png "$PKG/share/icons/hicolor/512x512/apps/clipmate.png"
else
  echo "提示：缺少 assets/icon-1024.png，请在 macOS 上运行 scripts/gen-icons.sh 生成后再打包。"
fi

cat > "$PKG/share/applications/clipmate.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=ClipMate
Comment=Lightweight clipboard history manager
Exec=clipmate
Icon=clipmate
Terminal=false
Categories=Utility;Accessories;
DESKTOP

cat > "$PKG/install.sh" <<'INSTALL'
#!/usr/bin/env sh
# 将 ClipMate 安装到 /usr/local
set -e
PREFIX="${PREFIX:-/usr/local}"
DIR="$(cd "$(dirname "$0")" && pwd)"
install -Dm755 "$DIR/bin/clipmate" "$PREFIX/bin/clipmate"
install -Dm644 "$DIR/share/applications/clipmate.desktop" \
  "$PREFIX/share/applications/clipmate.desktop"
if [ -f "$DIR/share/icons/hicolor/512x512/apps/clipmate.png" ]; then
  install -Dm644 "$DIR/share/icons/hicolor/512x512/apps/clipmate.png" \
    "$PREFIX/share/icons/hicolor/512x512/apps/clipmate.png"
fi
echo "已安装到 $PREFIX"
INSTALL
chmod +x "$PKG/install.sh"

echo "==> 生成压缩包"
tar -czf "$DIST/$NAME.tar.gz" -C "$DIST" "$NAME"

echo "==> 完成: $DIST/$NAME.tar.gz"
