#!/usr/bin/env bash
#
# 跨平台打包入口：根据当前系统分发到对应脚本。
#   macOS  -> scripts/package-macos.sh
#   Linux  -> scripts/package-linux.sh
#   Windows-> scripts/package-windows.sh（在 Git Bash / MSYS2 中运行）
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

case "$(uname -s)" in
  Darwin) exec "$ROOT/scripts/package-macos.sh" "$@" ;;
  Linux)  exec "$ROOT/scripts/package-linux.sh" "$@" ;;
  MINGW* | MSYS* | CYGWIN* | Windows_NT*) exec "$ROOT/scripts/package-windows.sh" "$@" ;;
  *)      echo "当前系统暂未提供自动打包脚本，请运行: cargo build --release" >&2; exit 1 ;;
esac
