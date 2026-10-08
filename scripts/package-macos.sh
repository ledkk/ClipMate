#!/usr/bin/env bash
#
# 打包 ClipMate 为 macOS .app（可选生成 .dmg / .zip）。
#
# 用法：
#   scripts/package-macos.sh            # 生成 dist/ClipMate.app
#   scripts/package-macos.sh --dmg      # 额外生成 dist/ClipMate-<版本>.dmg
#   scripts/package-macos.sh --zip      # 额外生成 dist/ClipMate-<版本>.zip
#   scripts/package-macos.sh --dmg --zip
#
# 环境变量：
#   BUNDLE_ID    应用标识（默认 com.clipmate.app）
#   SIGN_ID      代码签名证书；默认 "-"（ad-hoc）。正式分发请填 Developer ID。
#   TARGET       可选，rustup 目标三元组（等价于 CARGO_BUILD_TARGET）。
#                设置后产物会追加 "-<TARGET>" 后缀，便于同一机型交叉编译
#                出多个架构，例如在 Apple Silicon 上构建 Intel 版：
#                  TARGET=x86_64-apple-darwin scripts/package-macos.sh --zip
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

BUNDLE_ID="${BUNDLE_ID:-com.clipmate.app}"
SIGN_ID="${SIGN_ID:--}"
# 是否作为“纯菜单栏 / 后台应用”运行（不显示 Dock 图标、不进入 Cmd+Tab）。
# 默认 true：常驻后台，仅通过全局热键与托盘菜单唤出。设为 false 则显示 Dock 图标。
LSUI_ELEMENT="${LSUI_ELEMENT:-true}"
MAKE_DMG=0
MAKE_ZIP=0
for arg in "$@"; do
  case "$arg" in
    --dmg) MAKE_DMG=1 ;;
    --zip) MAKE_ZIP=1 ;;
    *) echo "未知参数: $arg" >&2; exit 2 ;;
  esac
done

VERSION="$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"(.*)".*/\1/')"
APP_NAME="ClipMate"
BIN_NAME="clipmate"
DIST="$ROOT/dist"
APP="$DIST/$APP_NAME.app"

# 可选交叉编译目标：TARGET 或 CARGO_BUILD_TARGET（后者是 cargo 原生变量）。
TARGET="${TARGET:-${CARGO_BUILD_TARGET:-}}"
if [[ -n "$TARGET" ]]; then
  RELEASE_DIR="target/$TARGET/release"
  ARTIFACT_SUFFIX="-$TARGET"
else
  RELEASE_DIR="target/release"
  ARTIFACT_SUFFIX=""
fi

echo "==> 编译 release (v$VERSION${TARGET:+ / $TARGET})"
if [[ -n "$TARGET" ]]; then
  cargo build --release --locked --target "$TARGET" 2>/dev/null \
    || cargo build --release --target "$TARGET"
else
  cargo build --release --locked 2>/dev/null || cargo build --release
fi

if [[ ! -f assets/icon.icns ]]; then
  echo "==> 生成图标资源"
  scripts/gen-icons.sh
fi

echo "==> 组装 $APP"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$RELEASE_DIR/$BIN_NAME" "$APP/Contents/MacOS/$BIN_NAME"
cp assets/icon.icns "$APP/Contents/Resources/AppIcon.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>$APP_NAME</string>
    <key>CFBundleDisplayName</key>
    <string>$APP_NAME</string>
    <key>CFBundleIdentifier</key>
    <string>$BUNDLE_ID</string>
    <key>CFBundleVersion</key>
    <string>$VERSION</string>
    <key>CFBundleShortVersionString</key>
    <string>$VERSION</string>
    <key>CFBundleExecutable</key>
    <string>$BIN_NAME</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>LSMinimumSystemVersion</key>
    <string>11.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>LSUIElement</key>
    <$LSUI_ELEMENT/>
    <key>NSHumanReadableCopyright</key>
    <string>ClipMate</string>
</dict>
</plist>
PLIST

# 校验 plist 合法。
plutil -lint "$APP/Contents/Info.plist" >/dev/null

echo "==> 代码签名 (identity: $SIGN_ID)"
codesign --force --deep --sign "$SIGN_ID" "$APP"
codesign --verify --verbose=2 "$APP" || true

if [[ "$MAKE_DMG" -eq 1 ]]; then
  echo "==> 生成 DMG"
  hdiutil create -volname "$APP_NAME" -srcfolder "$APP" -ov -format UDZO \
    "$DIST/$APP_NAME-$VERSION$ARTIFACT_SUFFIX.dmg" >/dev/null
fi

if [[ "$MAKE_ZIP" -eq 1 ]]; then
  echo "==> 生成 ZIP"
  (cd "$DIST" && ditto -c -k --keepParent "$APP_NAME.app" \
    "$APP_NAME-$VERSION$ARTIFACT_SUFFIX.zip")
fi

echo "==> 完成"
echo "    应用: $APP"
[[ "$MAKE_DMG" -eq 1 ]] && echo "    DMG : $DIST/$APP_NAME-$VERSION$ARTIFACT_SUFFIX.dmg"
[[ "$MAKE_ZIP" -eq 1 ]] && echo "    ZIP : $DIST/$APP_NAME-$VERSION$ARTIFACT_SUFFIX.zip"
