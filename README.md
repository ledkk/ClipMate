# ClipMate

一款轻量、快速、隐私优先的跨平台剪贴板历史管理工具。基于 **gpui-kit**（GPUI）构建，常驻系统托盘，通过全局快捷键随时唤出。

界面按设计原型重新实现：主面板 + 完整设置页，采用 Catppuccin Mocha / Latte 配色。

---

## 快速开始

```sh
cargo run
```

首次启动会：

1. 创建数据目录（macOS `~/Library/Application Support/ClipMate/`、Windows `%APPDATA%\ClipMate\`、
   Linux `~/.local/share/ClipMate/`）及其中的 `clipmate.db`、`blobs/` 与（首次修改设置后的）`config.json`；
2. **静默常驻托盘**（不抢焦点），后台开始记录剪贴板；
3. 注册全局唤出热键（macOS `⌘⇧V`，Windows / Linux `Win+Shift+V`），按下后弹出面板
   （760 × 560，居中，浮动置顶，毛玻璃背景）。

设置页可通过面板内 `⌘,`（Windows / Linux `Ctrl+,`）或托盘菜单「设置...」打开。

### 平台权限

- **macOS**：合成 `⌘V` 需要「辅助功能（Accessibility）」授权。
  `系统设置 → 隐私与安全性 → 辅助功能` 勾选运行 ClipMate 的终端 / 应用。
  未授权时应用照常运行，只是“粘贴到原窗口”不会生效（复制到剪贴板仍然有效）。
- **Windows**：无需额外授权即可合成 `Ctrl+V`。若目标窗口以更高权限运行（UIPI），
  系统会丢弃合成的按键；此时可让 ClipMate 以相同权限运行。
- **Linux**：目前仅写入剪贴板，不合成粘贴按键。

---

## 界面

### 主面板

- 顶部：搜索框（模糊搜索，命中前缀与子序列）；
- 中部：虚拟列表，按“固定 / 今天 / 昨天 / 更早”分组，用圆点 + 细线分隔；
- 列表项：左侧 3px 类型色条（蓝=文本、绿=图片、紫=代码、橙=链接），
  图片显示缩略图，固定项显示 📌，来源应用以 18×18 彩色首字母徽标在 hover/选中时淡入；
- 底部：仅右侧显示记录计数；
- 右键列表项：固定 / 删除 / 清空历史；
- 可展开预览：图片 / 富文本 / 长文本在**列表内联展开**（行高增长，正文排在该行内部）——
  悬停 180ms 自动展开，键盘 ↑↓ 或右键选中立即展开，光标离开列表区域后收起；
  图片显示棋盘格大图 + 尺寸/大小，富文本按 Markdown 渲染，长文本显示全文。
  短文本、代码、链接保持紧凑不展开；
- 切换条目时对滚动位置做补偿：收起旧行会让下方内容上移，用等量滚动回滚，
  使光标下的行保持不动，避免“收起→目标行被顶走→又悬停回旧行”的反复横跳；
- 预览默认**不捕获鼠标 / 键盘事件**（滚轮仍滚动列表）；
  按住 `⌥` 时展开的正文可交互：滚轮 / `↑` `↓` 逐行滚动、`PageUp` `PageDown` 翻页、
  `Home` `End` 跳到首尾、文本可选择，松开即恢复。

### 设置页

左侧导航六项：

| 分区 | 内容 |
| --- | --- |
| 通用 | 开机自启、启动时隐藏窗口、界面语言 |
| 记录 | 最大条数、保留天数、去重合并、内容类型开关（文本/图片/富文本/文件） |
| 隐私 | 密码管理器过滤、应用黑名单（可增删） |
| 快捷键 | 唤出主面板（可录制）、快速粘贴、清空历史提示 |
| 外观 | 主题（浅色/深色/跟随系统）、面板宽高、列表密度、显示来源应用 |
| 数据 | 存储信息、导入 / 导出 JSON、清空所有历史、重置设置 |

设置修改后即时生效并写入 `config.json`：主题、窗口尺寸、捕获内容类型、
保留策略、去重开关等都会实时应用（捕获开关通过重启捕获线程生效）。

### 托盘菜单

「显示主面板」「设置...」、打开数据目录、检查更新、关于、退出。

「关于」会唤出面板并弹出信息卡片（版本、仓库、许可证，含「检查更新」「打开仓库」入口），
按 `Esc` 或点击遮罩可关闭。

---

## 架构

```
src/
├── main.rs        二进制入口
├── lib.rs         库入口（便于单元测试）
├── app.rs         应用装配：初始化、键位绑定、键位拦截、开窗
├── actions.rs     动作定义（GPUI actions! 宏）
├── models.rs      领域模型：ClipboardEntry / Meta / ContentType / ContentClass / TimeGroup
├── storage.rs     SQLite（rusqlite）+ Blob + LRU 缓存 + 保留清理 + JSON 导入导出
├── search.rs      内存倒排索引 + 前缀 + 子序列模糊搜索
├── capture.rs     独立线程轮询剪贴板：变化检测 / 防抖 / 去重 / 敏感过滤 / 类型开关
├── hotkey.rs      global-hotkey 封装（支持运行时重注册）
├── tray.rs        tray-icon 封装 + 程序化图标 + 菜单
├── update.rs     GitHub Releases 检查 / 下载 / 安装更新
├── paste.rs       粘贴按键合成（macOS Cmd+V / Windows Ctrl+V）+ 前台应用缓存
├── config.rs      config.json 读写（设置数据模型）
├── theme.rs       Catppuccin 调色板 → 主题 token + 领域颜色映射
└── ui/
    ├── mod.rs         布局契约（密度行高、尺寸常量）
    ├── panel.rs       主面板 + 视图调度（主/设置）
    ├── list_item.rs   条目行 / 分组行 / 来源徽标
    └── settings.rs    设置页与全部控件

assets/            图标资源
├── icon.svg           应用图标源文件（蓝色圆角底 + 白色剪贴板）
├── icon-mono.svg      单色图标源文件（菜单栏模板）
├── icon.icns          macOS 应用图标（由脚本生成）
├── icon.ico           Windows 应用图标（由脚本生成）
├── icon-1024.png      通用 PNG（Linux / Windows）
├── tray-icon.png      macOS 菜单栏模板图标（单色）
└── tray-icon-color.png 其它平台托盘图标（彩色）

build.rs           构建脚本：Windows 目标下嵌入图标与版本信息

scripts/
├── gen-icons.sh       从 SVG 生成各平台图标资源（含 Windows .ico）
├── pngs-to-ico.py     由 PNG 合成 Windows .ico（仅用标准库）
├── package.sh         跨平台打包入口（按系统分发）
├── package-macos.sh   打包 macOS .app（可选 .dmg / .zip，支持多架构）
├── package-linux.sh   打包 Linux tar.gz + .desktop
└── package-windows.sh 打包 Windows 便携 zip（可选 NSIS 安装程序）

.github/
└── workflows/
    ├── ci.yml         格式 / Clippy / 测试 + Linux release 编译
    └── release.yml    推送 v* 标签时跨平台打包并发布 GitHub Release
```

### 关键设计

- **捕获线程**完全独立于 GPUI 的 async executor。macOS 用
  `NSPasteboard.changeCount` 做 O(1) 变化检测；200ms 防抖后经
  `std::sync::mpsc` 交给主线程。AppKit 只在主线程访问（前台应用名由 UI 线程缓存后共享）。
- **去重**：内容 SHA-256 作为 `hash`，SQLite `UNIQUE` + 先查后写实现 O(1) 去重；
  关闭“去重合并”时为 hash 加随机后缀以允许重复内容共存。
- **主题**：Catppuccin 调色板集中定义在 `theme.rs` 并写入主题 token，UI 只消费语义颜色。
- **虚拟列表**：`v_virtual_list` 预先声明每行高度，行高由“列表密度”决定，只渲染可见范围。
- **键位拦截**：输入组件绑定了 `↑/↓/Esc/Home/End/⌘⌫`，用 `cx.intercept_keystrokes`
  在绑定解析前判定语义：搜索框正在输入时把编辑类按键放行给输入框，其余情况派发面板
  动作，避免被搜索框吞键，也避免输入时误删条目。
- **隐私**：不做任何后台联网；仅在你主动点击「检查更新」时才访问 GitHub；密码管理器来源自动跳过；应用黑名单可配置。

---

## 数据存储

```sql
CREATE TABLE entries (
  id           TEXT PRIMARY KEY,
  content      TEXT NOT NULL,           -- 文本内容；图片为 blob 相对文件名
  content_type TEXT NOT NULL,           -- Text | Image | RichText | File
  timestamp    INTEGER NOT NULL,        -- Unix 毫秒
  pinned       INTEGER DEFAULT 0,
  source_app   TEXT,
  ocr_text     TEXT,
  hash         TEXT UNIQUE
);
CREATE INDEX idx_timestamp ON entries(timestamp DESC);
CREATE INDEX idx_pinned ON entries(pinned);
```

图片 PNG 存于 `blobs/<sha256>.png`，数据库只存文件名。
导入导出使用 `~/Downloads/clipmate-export.json` / `clipmate-import.json`。

---

## 键盘操作（界面上不展示）

> 下表中的 `⌘` 在 Windows / Linux 上为 `Ctrl`（应用内部统一使用 GPUI 的
> `secondary` 修饰键，会自动映射到各平台的主修饰键）。

| 按键 | 行为 |
| --- | --- |
| `↑` / `↓` | 移动选中项 |
| `Enter` | 粘贴选中项并隐藏面板 |
| `Esc` | 搜索框有内容时先清空搜索；否则关闭面板 / 从设置返回 |
| `⌘1` ~ `⌘9` | 快速粘贴最近第 N 条 |
| `⌘P` | 固定 / 取消固定 |
| `⌘⌫` | 搜索框有内容时删除到行首；搜索框为空时删除当前项 |
| `⌘⇧⌫` | 清空历史（保留固定项） |
| `⌘,` | 打开设置 |
| `Home` / `End` | 搜索框内移到行首 / 行尾（按住 `⌥` 时预览首尾） |
| 按住 `⌥` | 预览可交互：滚轮 / `↑` `↓` 滚动、`PageUp` `PageDown` 翻页、`Home` `End` 首尾、文本选择；松开恢复穿透 |

搜索框按系统输入框的习惯工作：`⌘A` 全选，`⌘C` / `⌘V` / `⌘X` 复制 / 粘贴 / 剪切，
`⌘Z` / `⇧⌘Z` 撤销 / 重做，`⌘←` / `⌘→` 移到行首 / 行尾，`⌥←` / `⌥→` 按词移动，
`Shift` + 方向键选择，`⌥⌫` / `⌥⌦` 按词删除，`⌘⌦` 删除到行尾。

---

## 图标

程序图标来自 `assets/icon.svg`（蓝底 + 白色剪贴板/复制图形）。菜单栏使用单色模板
图标 `assets/tray-icon.png`，macOS 会随菜单栏明暗自动反色；Dock / Finder 图标使用
`assets/icon.icns`。

重新生成（macOS，使用系统自带 `sips` / `iconutil`）：

```sh
scripts/gen-icons.sh
```

## 打包

### macOS

```sh
scripts/package-macos.sh            # 生成 dist/ClipMate.app
scripts/package-macos.sh --dmg      # 额外生成 dist/ClipMate-<版本>.dmg
scripts/package-macos.sh --zip      # 额外生成 dist/ClipMate-<版本>.zip
```

可用环境变量：

- `BUNDLE_ID`（默认 `com.clipmate.app`）
- `SIGN_ID`（默认 ad-hoc `-`，正式分发请填 Developer ID）
- `TARGET`（可选，rustup 目标三元组，如 `x86_64-apple-darwin`）：交叉编译指定架构，
  产物名会追加 `-<TARGET>` 后缀；未设置时使用当前主机架构
- `LSUI_ELEMENT`（默认 `true`）：`true` 时作为**后台 / 菜单栏应用**——不显示
  Dock / 程序坞图标，也不出现在 `Cmd+Tab`；设为 `false` 才显示 Dock 图标。

生成的 `.app` 通过 `CFBundleIconFile` 引用 `AppIcon.icns`。应用运行时还会根据
`config.json` 的 `show_in_dock`（默认 `false`）设置 macOS 的 activation policy，
确保常驻后台、不进入 `Cmd+Tab`。隐藏窗口后，按全局热键或托盘菜单「显示主面板」
即可重新唤出（应用层已处理 `NSApp unhide`）。

> ad-hoc 签名下每次重建都会改变二进制签名，macOS 的「辅助功能」授权可能需要重新
> 勾选；使用固定的 Developer ID 签名可避免。

### Linux

```sh
scripts/package-linux.sh            # dist/ClipMate-<版本>-linux-<arch>.tar.gz
```

构建需要 GTK3 / GLib 等系统开发库（Linux 托盘由 `tray-icon` 提供，底层依赖 GTK）：

```sh
sudo apt-get install -y build-essential pkg-config cmake \
  libasound2-dev libfontconfig-dev libwayland-dev libxkbcommon-x11-dev \
  libssl-dev libzstd-dev libvulkan-dev \
  libglib2.0-dev libgtk-3-dev libgdk-pixbuf-2.0-dev \
  libatk1.0-dev libcairo2-dev libpango1.0-dev libxdo-dev
```

运行时还需要 `libayatana-appindicator3-1`（或 `libappindicator3-1`）才能显示托盘图标。

### Windows

在 Windows 上使用 Git Bash / MSYS2 运行（依赖 `cargo` 与 PowerShell 的 `Compress-Archive`）：

```sh
scripts/package-windows.sh               # dist/ClipMate-<版本>-windows-<arch>.zip
scripts/package-windows.sh --installer   # 额外生成 ...-setup.exe（需要 NSIS 的 makensis）
```

- 可用 `TARGET`（rustup 目标三元组，如 `x86_64-pc-windows-msvc`）交叉/指定架构；
  设置后产物名追加 `-<TARGET>` 后缀。
- 便携包内含 `clipmate.exe`、`clipmate.ico`、`README.md` 与 `README-Windows.txt`；
  解压后直接运行即可（首次运行常驻托盘，默认热键 `Win+Shift+V`）。
- `build.rs` 会在 Windows 目标下把 `assets/icon.ico` 与版本信息嵌入 `clipmate.exe`，
  使资源管理器/任务栏显示应用图标（缺少资源编译器时自动跳过，不影响构建）。

### 跨平台入口

```sh
scripts/package.sh                  # 按当前系统分发到上面的脚本
```

### GitHub Actions 自动打包

仓库内置两条工作流（`.github/workflows/`）：

- **CI**（`ci.yml`）：push / PR 时在 macOS 上执行 `cargo fmt --check`、
  `cargo clippy --all-targets -- -D warnings` 与 `cargo test`，并在 Ubuntu 与
  Windows 上验证 Linux / Windows release 能否编译。
- **Release**（`release.yml`）：推送 `v*` 标签时自动打包各平台产物并发布
  GitHub Release。

发布一个版本：

```sh
git tag v0.2.0
git push origin v0.2.0
```

自动生成的产物：

| 平台 | 文件 |
| --- | --- |
| macOS（Apple Silicon） | `ClipMate-<版本>-aarch64-apple-darwin.dmg` / `.zip` |
| macOS（Intel） | `ClipMate-<版本>-x86_64-apple-darwin.dmg` / `.zip` |
| Linux（x86_64） | `ClipMate-<版本>-linux-x86_64.tar.gz` |
| Windows（x86_64） | `ClipMate-<版本>-windows-x86_64.zip` / `...-setup.exe` |

也可在 GitHub 的 Actions 页面手动触发 Release 工作流：此时仅构建并上传产物
（下载为 workflow artifact），不会创建 Release。

> macOS 产物默认使用 ad-hoc 签名；如需 Developer ID 正式签名，可在工作流中通过
> `SIGN_ID` 环境变量接入证书与 notarization。

## 检查更新

托盘菜单「检查更新」会从本仓库的 GitHub Releases 检索最新版本：

- 用内置 HTTP 客户端（`ureq` + rustls）请求
  `https://api.github.com/repos/ledkk/ClipMate/releases/latest`，与本机版本（`Cargo.toml`）比较；
- 若更新，按当前平台挑选资产（macOS `*-<arch>-apple-darwin.zip`、Linux `*-linux-<arch>.tar.gz`、
  Windows `*-windows-<arch>.zip`）流式下载；用**纯 Rust 解压**后替换应用
  （macOS 替换 `.app`、Linux 覆盖可执行文件、Windows 释放延迟脚本替换 `.exe`）并重启；
- 全程在后台线程执行，结果通过系统通知 + 日志反馈。

> - 仅**用户主动触发**，不做后台轮询；客户端会遵循 `HTTPS_PROXY` 等代理环境变量。
> - 仓库为私有（或需要鉴权）时，可设置环境变量 `CLIPMATE_GITHUB_TOKEN`（或 `GITHUB_TOKEN`）
>   以供 API 与资产下载使用；公开仓库无需设置。

## 开发

```sh
cargo fmt
cargo clippy --all-targets   # 无警告
cargo test                   # 42 个单元测试
```

### 阶段状态

- **阶段 1 项目脚手架** ✅
- **阶段 2 数据层** ✅ models / storage（去重、LRU、容量裁剪、保留清理、导入导出）
- **阶段 3 捕获引擎** ✅ changeCount / 防抖 / 哈希 / 敏感过滤 / 黑名单 / 类型开关
- **阶段 4 主面板 UI** ✅ 搜索 + 虚拟列表 + 分组圆点 + 悬停徽标 + 状态栏
- **阶段 5 交互与热键** ✅ 全局热键、显示/隐藏、Enter 粘贴 + Cmd+V、⌘1~9、右键菜单
- **阶段 6 系统集成** ✅ 托盘 + 菜单、主题切换、设置持久化
- **阶段 7 P1 功能** ✅ 图片捕获、固定/删除/清空、导入导出、完整设置页
- **阶段 8 打磨** ⛔️ OCR、开机自启落地、多语言文案、运行时深浅色跟随窗口外观待完善

### 已知限制 / 待办

- 图片 OCR（macOS Vision / Windows.Media.Ocr）尚未接入；
- 「开机自启」开关目前只持久化配置，尚未真正注册登录项（Windows 上可手动把
  快捷方式放入 `shell:startup`）；
- 「界面语言」开关只保存选择，界面文案暂未做多语言切换；
- 捕获类型开关中的「富文本」「文件路径」已建模，但当前捕获引擎只产出文本/图片；
- Linux 尚不合成粘贴按键（仅写入剪贴板）；Windows 在目标窗口权限更高时会丢弃
  合成的 `Ctrl+V`（UIPI 限制）；
- 时间分组使用本地日历近似（纯 std，未引入 chrono）。
