#!/usr/bin/env bash
#
# 打包 ClipMate 为 Windows 发行包（便携 zip；若环境中有 makensis 则另出安装程序）。
#
# 需在 Windows 上的 Git Bash / MSYS2 中运行（依赖 cargo 与 powershell）。
#
# 用法：
#   scripts/package-windows.sh            # dist/ClipMate-<版本>-windows-<arch>.zip
#   scripts/package-windows.sh --installer  # 额外生成 ...-setup.exe（需要 NSIS 的 makensis）
#
# 环境变量：
#   TARGET   可选，rustup 目标三元组（如 x86_64-pc-windows-msvc）。
#            设置后产物名会追加 "-<TARGET>" 后缀。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

MAKE_INSTALLER=0
for arg in "$@"; do
  case "$arg" in
    --installer) MAKE_INSTALLER=1 ;;
    *) echo "未知参数: $arg" >&2; exit 2 ;;
  esac
done

VERSION="$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"(.*)".*/\1/')"
# 统一为 update.rs 使用的平台标识（windows-x86_64 / windows-aarch64）。
UNAME_M="$(uname -m)"
case "$UNAME_M" in
  x86_64 | amd64) ARCH="x86_64" ;;
  aarch64 | arm64) ARCH="aarch64" ;;
  *) ARCH="$UNAME_M" ;;
esac

TARGET="${TARGET:-${CARGO_BUILD_TARGET:-}}"
if [[ -n "$TARGET" ]]; then
  RELEASE_DIR="target/$TARGET/release"
  ARTIFACT_SUFFIX="-$TARGET"
else
  RELEASE_DIR="target/release"
  ARTIFACT_SUFFIX=""
fi

NAME="ClipMate-$VERSION-windows-$ARCH$ARTIFACT_SUFFIX"
DIST="$ROOT/dist"
PKG="$DIST/$NAME"

echo "==> 编译 release (v$VERSION${TARGET:+ / $TARGET})"
if [[ -n "$TARGET" ]]; then
  cargo build --release --locked --target "$TARGET" 2>/dev/null \
    || cargo build --release --target "$TARGET"
else
  cargo build --release --locked 2>/dev/null || cargo build --release
fi

EXE="$RELEASE_DIR/clipmate.exe"
if [[ ! -f "$EXE" ]]; then
  echo "错误：未找到 $EXE（请确认在 Windows 目标上构建）。" >&2
  exit 1
fi

echo "==> 组装 $PKG"
rm -rf "$PKG"
mkdir -p "$PKG"
cp "$EXE" "$PKG/clipmate.exe"
[[ -f assets/icon.ico ]] && cp assets/icon.ico "$PKG/clipmate.ico"
[[ -f README.md ]] && cp README.md "$PKG/README.md"

# 便携包内的使用说明。
cat > "$PKG/README-Windows.txt" <<TXT
ClipMate v$VERSION — Windows 便携版
===========================================
1. 直接运行 clipmate.exe 即可（无需安装）。
2. 首次启动后常驻系统托盘，按全局热键（默认 Win+Shift+V）唤出面板。
3. 建议将 clipmate.exe 放到固定目录后自行创建快捷方式；
   若需开机自启，可把快捷方式放入 shell:startup 目录。

数据目录：%APPDATA%\ClipMate（clipmate.db / blobs / config.json）
TXT

# 用 PowerShell 压缩（Git Bash 通常不带 zip 命令）。
to_win() { cygpath -w "$1" 2>/dev/null || printf '%s' "$1"; }
ZIP="$DIST/$NAME.zip"
rm -f "$ZIP"
echo "==> 生成压缩包 $ZIP"
powershell -NoProfile -NonInteractive -Command \
  "Compress-Archive -Path '$(to_win "$PKG")' -DestinationPath '$(to_win "$ZIP")' -Force"

if [[ "$MAKE_INSTALLER" -eq 1 ]]; then
  if command -v makensis >/dev/null 2>&1; then
    echo "==> 生成 NSIS 安装程序"
    NSI="$DIST/$NAME.nsi"
    SETUP="$DIST/$NAME-setup.exe"
    cat > "$NSI" <<NSIS
!define APP_NAME "ClipMate"
!define APP_VERSION "$VERSION"
!define APP_EXE "clipmate.exe"
Name "\${APP_NAME} \${APP_VERSION}"
OutFile "$(to_win "$SETUP")"
InstallDir "\$LOCALAPPDATA\\ClipMate"
RequestExecutionLevel user
Page directory
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Section "ClipMate"
  SetOutPath "\$INSTDIR"
  File "$(to_win "$PKG/clipmate.exe")"
  File "$(to_win "$PKG/clipmate.ico")"
  CreateDirectory "\$SMPROGRAMS\\\${APP_NAME}"
  CreateShortcut "\$SMPROGRAMS\\\${APP_NAME}\\\${APP_NAME}.lnk" "\$INSTDIR\\\${APP_EXE}" "" "\$INSTDIR\\clipmate.ico"
  WriteUninstaller "\$INSTDIR\\uninstall.exe"
  WriteRegStr HKCU "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\\${APP_NAME}" "DisplayName" "\${APP_NAME}"
  WriteRegStr HKCU "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\\${APP_NAME}" "DisplayVersion" "\${APP_VERSION}"
  WriteRegStr HKCU "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\\${APP_NAME}" "UninstallString" "\$INSTDIR\\uninstall.exe"
SectionEnd

Section "Uninstall"
  Delete "\$INSTDIR\\\${APP_EXE}"
  Delete "\$INSTDIR\\clipmate.ico"
  Delete "\$INSTDIR\\uninstall.exe"
  RMDir "\$INSTDIR"
  Delete "\$SMPROGRAMS\\\${APP_NAME}\\\${APP_NAME}.lnk"
  RMDir "\$SMPROGRAMS\\\${APP_NAME}"
  DeleteRegKey HKCU "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\\${APP_NAME}"
SectionEnd
NSIS
    makensis "$(to_win "$NSI")" >/dev/null
    rm -f "$NSI"
  else
    echo "提示：未找到 makensis，跳过安装程序（可安装 NSIS 后加 --installer 重试）。"
  fi
fi

echo "==> 完成"
echo "    目录: $PKG"
echo "    压缩包: $ZIP"
[[ "$MAKE_INSTALLER" -eq 1 ]] && echo "    安装程序: $DIST/$NAME-setup.exe"
