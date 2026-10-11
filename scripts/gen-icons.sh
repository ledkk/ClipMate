#!/usr/bin/env bash
#
# 从 assets/icon.svg 与 assets/icon-mono.svg 生成各平台图标资源：
#   assets/icon-1024.png        通用 PNG（Linux / Windows / 源图）
#   assets/icon.icns            macOS 应用图标
#   assets/icon.ico             Windows 应用图标（由 scripts/pngs-to-ico.py 合成）
#   assets/tray-icon.png        macOS 菜单栏模板图标（单色，随明暗自动反色）
#   assets/tray-icon-color.png  其它平台的托盘图标（彩色）
#
# 依赖 macOS 自带的 sips / iconutil（以及 python3 生成 .ico）；其它平台请安装
# librsvg 等工具后自行转换，或直接使用仓库内已生成的资源。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ASSETS="$ROOT/assets"

if ! command -v sips >/dev/null 2>&1 || ! command -v iconutil >/dev/null 2>&1; then
  echo "错误：需要 macOS 的 sips 与 iconutil 才能生成图标。" >&2
  echo "仓库内已包含生成好的 assets/icon.icns 等文件，可直接使用。" >&2
  exit 1
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

echo "==> 栅格化 SVG"
sips -s format png "$ASSETS/icon.svg" --out "$WORK/icon-1024.png" >/dev/null
sips -s format png "$ASSETS/icon-mono.svg" --out "$WORK/icon-mono-1024.png" >/dev/null

cp "$WORK/icon-1024.png" "$ASSETS/icon-1024.png"

echo "==> 生成托盘图标"
sips -z 88 88 "$WORK/icon-mono-1024.png" --out "$ASSETS/tray-icon.png" >/dev/null
sips -z 64 64 "$WORK/icon-1024.png" --out "$ASSETS/tray-icon-color.png" >/dev/null

echo "==> 生成 AppIcon.iconset / AppIcon.icns"
ICONSET="$WORK/AppIcon.iconset"
mkdir -p "$ICONSET"
resize() { sips -z "$2" "$2" "$WORK/icon-1024.png" --out "$ICONSET/$1" >/dev/null; }
resize icon_16x16.png 16
resize icon_16x16@2x.png 32
resize icon_32x32.png 32
resize icon_32x32@2x.png 64
resize icon_128x128.png 128
resize icon_128x128@2x.png 256
resize icon_256x256.png 256
resize icon_256x256@2x.png 512
resize icon_512x512.png 512
resize icon_512x512@2x.png 1024
iconutil -c icns "$ICONSET" -o "$ASSETS/icon.icns"

echo "==> 生成 Windows icon.ico"
if command -v python3 >/dev/null 2>&1; then
  ICO_WORK="$WORK/ico"
  mkdir -p "$ICO_WORK"
  for s in 16 32 48 64 128 256; do
    sips -z "$s" "$s" "$WORK/icon-1024.png" --out "$ICO_WORK/icon-$s.png" >/dev/null
  done
  python3 "$ROOT/scripts/pngs-to-ico.py" "$ASSETS/icon.ico" \
    "$ICO_WORK/icon-16.png" "$ICO_WORK/icon-32.png" "$ICO_WORK/icon-48.png" \
    "$ICO_WORK/icon-64.png" "$ICO_WORK/icon-128.png" "$ICO_WORK/icon-256.png"
else
  echo "提示：未找到 python3，跳过 icon.ico（仓库内已包含生成好的文件）。"
fi

echo "==> 完成，输出位于 $ASSETS"
ls -1 "$ASSETS"
