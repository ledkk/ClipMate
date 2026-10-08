#!/usr/bin/env bash
#
# 跨平台打包入口：根据当前系统分发到对应脚本。
#   macOS  -> scripts/package-macos.sh
#   Linux  -> scripts/package-linux.sh
#   Windows-> 请在 Windows 上使用 cargo build --release，或用 pack-macos 生成
#             的产物在 macOS 上交叉验证（GPUI 暂不支持真正的交叉编译）。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

case "$(uname -s)" in
  Darwin) exec "$ROOT/scripts/package-macos.sh" "$@" ;;
  Linux)  exec "$ROOT/scripts/package-linux.sh" "$@" ;;
  *)      echo "当前系统暂未提供自动打包脚本，请运行: cargo build --release" >&2; exit 1 ;;
esac
