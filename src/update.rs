//! 检查更新：从 GitHub Releases 检索当前平台的新版本，下载并安装。
//!
//! 设计取舍：
//! - **仅用户主动触发**（托盘菜单「检查更新」），不做后台轮询，最大限度减少网络。
//! - 网络通过内置 HTTP 客户端（`ureq` + rustls）完成，不依赖系统 `curl`；
//!   会遵循 `HTTPS_PROXY` 等代理环境变量。
//! - 安装按平台处理：macOS 覆盖 `.app`、Linux 覆盖可执行文件、Windows 释放
//!   延迟脚本替换 `.exe`，随后重启。

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::Sender;

use anyhow::{Context, Result, anyhow};
use serde_json::Value;

/// 对应 GitHub 仓库（owner/repo）。
pub const REPO: &str = "ledkk/ClipMate";

/// 当前版本（取自 `Cargo.toml`）。
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// 当前平台的资产标识（与打包脚本中的目标三元组后缀一致）。
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const PLATFORM_KEY: &str = "aarch64-apple-darwin";
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
pub const PLATFORM_KEY: &str = "x86_64-apple-darwin";
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub const PLATFORM_KEY: &str = "linux-x86_64";
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
pub const PLATFORM_KEY: &str = "linux-aarch64";
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub const PLATFORM_KEY: &str = "windows-x86_64";
#[cfg(not(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(target_os = "macos", target_arch = "x86_64"),
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "linux", target_arch = "aarch64"),
    all(target_os = "windows", target_arch = "x86_64"),
)))]
pub const PLATFORM_KEY: &str = "";

/// 后台更新流程向前台发送的事件。
#[derive(Debug, Clone)]
pub enum UpdateEvent {
    /// 用户可见的进度信息。
    Info(String),
    /// 下载进度：(当前版本 tag, 已下载字节, 总字节 Optional)。
    Progress {
        tag: String,
        downloaded: u64,
        total: Option<u64>,
    },
    /// 当前已是最新版本（或无需安装）的完成提示。
    UpToDate(String),
    /// 已安装新版本，调用方应退出以便重启。
    Installed,
    /// 失败信息。
    Failed(String),
    /// 流程结束（无论成功与否）。
    Finished,
}

/// 一个 release 资产。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
}

/// 一个 release。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub assets: Vec<Asset>,
}

/// 解析版本号（去掉可选的 `v` 前缀，忽略 `-pre`/`+build` 后缀）。
fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let core = v.trim().trim_start_matches('v');
    let core = core.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

/// 远端版本是否比当前版本更新。
pub fn is_newer(remote: &str, current: &str) -> bool {
    match (parse_version(remote), parse_version(current)) {
        (Some(r), Some(c)) => r > c,
        _ => false,
    }
}

/// 从资产列表中挑选当前平台**可自动安装**的安装包。
///
/// 只返回与各平台安装逻辑真正匹配的扩展名，避免选中 `.dmg` / `setup.exe`
/// 等无法静默替换的包后误报“已更新”并退出应用。
pub fn select_asset(assets: &[Asset]) -> Option<&Asset> {
    if PLATFORM_KEY.is_empty() {
        return None;
    }
    let supported: &[&str] = if cfg!(target_os = "linux") {
        &[".tar.gz"]
    } else {
        &[".zip"]
    };
    for ext in supported {
        if let Some(asset) = assets
            .iter()
            .find(|a| a.name.contains(PLATFORM_KEY) && a.name.ends_with(ext))
        {
            return Some(asset);
        }
    }
    None
}

/// 在后台线程执行「检查 → 下载 → 安装」，并通过 `tx` 汇报进度。
pub fn spawn(tx: Sender<UpdateEvent>) {
    std::thread::spawn(move || {
        if let Err(err) = run(&tx) {
            let msg = format!("{err:#}");
            notify("ClipMate 更新失败", &msg);
            let _ = tx.send(UpdateEvent::Failed(msg));
        }
        let _ = tx.send(UpdateEvent::Finished);
    });
}

fn run(tx: &Sender<UpdateEvent>) -> Result<()> {
    let _ = tx.send(UpdateEvent::Info("正在检查更新…".to_string()));
    let agent = http_agent();
    let release = fetch_latest(&agent)?;

    if !is_newer(&release.tag, CURRENT_VERSION) {
        let msg = format!("当前已是最新版本（v{CURRENT_VERSION}）");
        notify("ClipMate", &msg);
        let _ = tx.send(UpdateEvent::UpToDate(msg));
        return Ok(());
    }

    let asset = select_asset(&release.assets)
        .ok_or_else(|| {
            anyhow!(
                "release {} 未提供当前平台（{PLATFORM_KEY}）的安装包",
                release.tag
            )
        })?
        .clone();
    let _ = tx.send(UpdateEvent::Info(format!(
        "发现新版本 {}，准备下载 {}…",
        release.tag, asset.name
    )));

    let dir = temp_dir()?;
    let file = dir.join(&asset.name);
    download(&agent, &asset.url, &file, &release.tag, tx)?;

    let _ = tx.send(UpdateEvent::Info("下载完成，正在解压并安装…".to_string()));
    install(&file, &asset.name)?;

    notify(
        "ClipMate 已更新",
        &format!("已安装 {}，正在重启…", release.tag),
    );
    let _ = tx.send(UpdateEvent::Installed);
    Ok(())
}

/// 构建 HTTP 客户端：遵循 `HTTPS_PROXY` 等代理环境变量，并设置 UA 与超时。
fn http_agent() -> ureq::Agent {
    let mut builder = ureq::AgentBuilder::new()
        .user_agent("ClipMate")
        .timeout(std::time::Duration::from_secs(120));
    if let Some(proxy) = proxy_from_env()
        && let Ok(proxy) = ureq::Proxy::new(&proxy)
    {
        builder = builder.proxy(proxy);
    }
    builder.build()
}

/// 从常见的代理环境变量中取一个（GitHub 在部分网络下需要代理）。
fn proxy_from_env() -> Option<String> {
    const KEYS: [&str; 6] = [
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ];
    KEYS.iter()
        .find_map(|k| std::env::var(k).ok())
        .filter(|v| !v.trim().is_empty())
}

/// 私有仓库需要的 GitHub token（可选，取自环境变量）。
fn auth_header() -> Option<String> {
    std::env::var("CLIPMATE_GITHUB_TOKEN")
        .or_else(|_| std::env::var("GITHUB_TOKEN"))
        .ok()
        .filter(|t| !t.trim().is_empty())
        .map(|t| format!("Bearer {}", t.trim()))
}

/// 请求 GitHub 的 latest release。
///
/// 优先请求 GitHub REST API；若未配置 Token 且命中公共 IP 的未认证速率限制（403/429），
/// 自动回退到公开网页 `releases/latest` 的 302 重定向解析版本号并按命名规则拼装下载链接。
fn fetch_latest(agent: &ureq::Agent) -> Result<Release> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let auth = auth_header();
    let mut request = agent.get(&url).set("Accept", "application/vnd.github+json");
    if let Some(ref auth) = auth {
        request = request.set("Authorization", auth);
    }
    let response = match request.call() {
        Ok(resp) => resp,
        Err(ureq::Error::Status(403 | 429, _)) if auth.is_none() => {
            return fetch_latest_via_web_redirect();
        }
        Err(ureq::Error::Status(404, _)) => {
            return Err(anyhow!(
                "未找到 release（尚未发布版本，或私有仓库未配置 CLIPMATE_GITHUB_TOKEN）"
            ));
        }
        Err(ureq::Error::Status(code, _)) => {
            return Err(anyhow!("GitHub API 返回状态码 {code}"));
        }
        Err(other) => return Err(anyhow!("网络请求失败: {other}")),
    };

    let value: Value = response.into_json().context("解析 release JSON 失败")?;

    let tag = value
        .get("tag_name")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("release 缺少 tag_name 字段"))?
        .to_string();

    let use_api_asset_url = auth.is_some();
    let assets = value
        .get("assets")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|a| {
                    let name = a.get("name")?.as_str()?.to_string();
                    // 公开仓库优先用 browser_download_url（直连 CDN，不消耗 API 配额）；
                    // 配置了 Token 时用 API 资产地址以兼容私有仓库。
                    let url = if use_api_asset_url {
                        a.get("url").or_else(|| a.get("browser_download_url"))
                    } else {
                        a.get("browser_download_url").or_else(|| a.get("url"))
                    }?
                    .as_str()?
                    .to_string();
                    Some(Asset { name, url })
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(Release { tag, assets })
}

/// 公开仓库的免 API 限流兜底：访问 `https://github.com/<owner>/<repo>/releases/latest`
/// 获取重定向目标 `.../releases/tag/<tag>`，并据此构造标准资产下载地址。
fn fetch_latest_via_web_redirect() -> Result<Release> {
    let mut builder = ureq::AgentBuilder::new()
        .user_agent("ClipMate")
        .redirects(0)
        .timeout(std::time::Duration::from_secs(30));
    if let Some(proxy) = proxy_from_env()
        && let Ok(proxy) = ureq::Proxy::new(&proxy)
    {
        builder = builder.proxy(proxy);
    }
    let no_redirect_agent = builder.build();
    let web_url = format!("https://github.com/{REPO}/releases/latest");
    let location = match no_redirect_agent.get(&web_url).call() {
        Ok(resp) => resp.header("Location").map(str::to_string),
        Err(ureq::Error::Status(301..=308, resp)) => resp.header("Location").map(str::to_string),
        Err(err) => {
            return Err(anyhow!(
                "GitHub API 触发限流，且网页重定向兜底请求失败: {err}"
            ));
        }
    };
    let loc = location.ok_or_else(|| anyhow!("GitHub API 触发限流，且未能解析最新版本号"))?;
    let tag = loc
        .rsplit("/tag/")
        .next()
        .filter(|s| !s.is_empty() && !s.contains('/'))
        .ok_or_else(|| anyhow!("无法从重定向地址解析版本标签: {loc}"))?
        .to_string();
    let ver = tag.trim_start_matches('v');
    let ext = if cfg!(target_os = "linux") {
        "tar.gz"
    } else {
        "zip"
    };
    let assets = if PLATFORM_KEY.is_empty() {
        Vec::new()
    } else {
        let name = format!("ClipMate-{ver}-{PLATFORM_KEY}.{ext}");
        let url = format!("https://github.com/{REPO}/releases/download/{tag}/{name}");
        vec![Asset { name, url }]
    };
    Ok(Release { tag, assets })
}

/// 下载资产到本地文件（流式分块读取并向 UI 汇报实时进度）。
fn download(
    agent: &ureq::Agent,
    url: &str,
    dest: &Path,
    tag: &str,
    tx: &Sender<UpdateEvent>,
) -> Result<()> {
    use std::io::{Read, Write};

    let is_api_url = url.starts_with("https://api.github.com/");
    let mut request = agent.get(url);
    if is_api_url {
        // 仅 GitHub API 资产端点需要该 Accept 触发 302 跳转并携带鉴权头。
        request = request.set("Accept", "application/octet-stream");
        if let Some(auth) = auth_header() {
            request = request.set("Authorization", &auth);
        }
    }
    let response = request.call().map_err(|err| anyhow!("下载失败: {err}"))?;
    let total = response
        .header("Content-Length")
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&n| n > 0);

    let mut reader = response.into_reader();
    let mut file =
        std::fs::File::create(dest).with_context(|| format!("创建文件失败: {}", dest.display()))?;

    let mut downloaded = 0u64;
    let mut last_emit = std::time::Instant::now();
    let _ = tx.send(UpdateEvent::Progress {
        tag: tag.to_string(),
        downloaded: 0,
        total,
    });

    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = reader.read(&mut buf).context("读取下载流失败")?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).context("写入下载内容失败")?;
        downloaded += n as u64;
        if last_emit.elapsed() >= std::time::Duration::from_millis(80) {
            let _ = tx.send(UpdateEvent::Progress {
                tag: tag.to_string(),
                downloaded,
                total,
            });
            last_emit = std::time::Instant::now();
        }
    }
    file.flush().context("刷盘下载文件失败")?;
    let _ = tx.send(UpdateEvent::Progress {
        tag: tag.to_string(),
        downloaded,
        total,
    });
    Ok(())
}

fn temp_dir() -> Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("clipmate-update-{}", std::process::id()));
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("创建临时目录失败: {}", dir.display()))?;
    Ok(dir)
}

/// 按平台安装下载好的包。
fn install(file: &Path, name: &str) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        install_macos(file, name)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = name;
        install_linux(file)
    }
    #[cfg(target_os = "windows")]
    {
        install_windows(file, name)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = (file, name);
        anyhow::bail!("当前平台不支持自动安装，请手动更新")
    }
}

/// macOS：解压 `.zip` 覆盖当前 `.app`；`.dmg` 则打开让用户安装。
#[cfg(target_os = "macos")]
fn install_macos(file: &Path, name: &str) -> Result<()> {
    if name.ends_with(".dmg") {
        let _ = Command::new("open").arg(file).status();
        anyhow::bail!("DMG 无法自动替换应用，已为你打开，请手动拖入「应用程序」完成更新");
    }

    let exe = std::env::current_exe().context("获取当前可执行文件路径失败")?;
    let bundle = exe
        .ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .ok_or_else(|| anyhow!("当前不是以 .app 方式运行，无法自动覆盖，请手动更新"))?
        .to_path_buf();

    let dir = temp_dir()?;
    extract_zip(file, &dir)?;
    let new_app = find_dir_with_ext(&dir, "app").ok_or_else(|| anyhow!("更新包内未找到 .app"))?;

    // 用「移到备份 → 移入新包」的方式替换当前 bundle（运行中的 bundle 也可替换）。
    replace_bundle(&bundle, &new_app)?;

    // 稍后重启：先让旧实例退出，再打开新版本，避免托盘/热键冲突。
    let cmd = format!(
        "sleep 1; open -n {}",
        shell_quote(&bundle.to_string_lossy())
    );
    let _ = Command::new("sh").args(["-c", &cmd]).spawn();
    Ok(())
}

/// Linux：解压 `.tar.gz`，用新二进制覆盖当前可执行文件。
#[cfg(target_os = "linux")]
fn install_linux(file: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let exe = std::env::current_exe().context("获取当前可执行文件路径失败")?;
    let dir = temp_dir()?;
    extract_tar_gz(file, &dir)?;
    let bin = find_file(&dir, "clipmate").ok_or_else(|| anyhow!("更新包内未找到可执行文件"))?;

    let staged = exe.with_extension("new");
    std::fs::copy(&bin, &staged).context("写入新可执行文件失败")?;
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
    std::fs::rename(&staged, &exe).context("替换可执行文件失败")?;

    let cmd = format!(
        "sleep 1; nohup {} >/dev/null 2>&1 &",
        shell_quote(&exe.to_string_lossy())
    );
    let _ = Command::new("sh").args(["-c", &cmd]).spawn();
    Ok(())
}

/// Windows：解压 `.zip`，通过一个延迟批处理替换正在运行的可执行文件并重启。
///
/// Windows 无法覆盖正在运行的 `.exe`，因此这里释放一个分离的 `.bat`：它等待
/// 当前进程退出后重试 `move`，成功后启动新版本并自删除。
#[cfg(target_os = "windows")]
fn install_windows(file: &Path, name: &str) -> Result<()> {
    use std::os::windows::process::CommandExt;

    // `CREATE_NO_WINDOW`：不弹出控制台窗口。
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    if !name.ends_with(".zip") {
        anyhow::bail!("Windows 仅支持 .zip 更新包，请手动更新");
    }

    let exe = std::env::current_exe().context("获取当前可执行文件路径失败")?;
    let dir = temp_dir()?;
    extract_zip(file, &dir)?;
    let new_exe =
        find_file(&dir, "clipmate.exe").ok_or_else(|| anyhow!("更新包内未找到 clipmate.exe"))?;

    // 批处理：等待本进程退出 → 覆盖 exe（失败则重试）→ 启动新版本 → 自删除。
    let bat = dir.join("clipmate-update.bat");
    let script = format!(
        "@echo off\r\n\
         setlocal\r\n\
         ping -n 2 127.0.0.1 >nul\r\n\
         :retry\r\n\
         move /Y \"{new}\" \"{cur}\" >nul 2>&1\r\n\
         if errorlevel 1 (\r\n\
         \x20 ping -n 2 127.0.0.1 >nul\r\n\
         \x20 goto retry\r\n\
         )\r\n\
         start \"\" \"{cur}\"\r\n\
         del \"%~f0\"\r\n",
        new = new_exe.display(),
        cur = exe.display(),
    );
    std::fs::write(&bat, script).context("写入更新脚本失败")?;

    Command::new("cmd")
        .args(["/C"])
        .arg(&bat)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .context("启动更新脚本失败")?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn find_dir_with_ext(dir: &Path, ext: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && path.extension().is_some_and(|e| e == ext) {
            return Some(path);
        }
    }
    // 有些归档会多一层目录。
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir()
            && let Some(found) = find_dir_with_ext(&path, ext)
        {
            return Some(found);
        }
    }
    None
}

/// 在解压目录中递归查找指定文件（Linux / Windows 更新用）。
#[cfg(any(target_os = "linux", target_os = "windows"))]
fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_file() && path.file_name().is_some_and(|n| n == name) {
            return Some(path);
        }
        if path.is_dir()
            && let Some(found) = find_file(&path, name)
        {
            return Some(found);
        }
    }
    None
}

/// 用纯 Rust 解压 zip 到目标目录（macOS `.app` / Windows `.zip` 更新用）。
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn extract_zip(zip_path: &Path, dest: &Path) -> Result<()> {
    let file = std::fs::File::open(zip_path).context("打开更新包失败")?;
    let mut archive = zip::ZipArchive::new(file).context("读取 zip 失败")?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).context("读取 zip 条目失败")?;
        let Some(rel) = entry.enclosed_name() else {
            continue;
        };
        let out = dest.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out)?;
        } else {
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut writer = std::fs::File::create(&out)?;
            std::io::copy(&mut entry, &mut writer)?;
            // 权限位仅在 Unix（macOS）上有意义；Windows 忽略。
            #[cfg(unix)]
            if let Some(mode) = entry.unix_mode() {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode));
            }
        }
    }
    Ok(())
}

/// macOS：替换应用 bundle（先备份旧的，再移入新的；跨卷时回退为递归复制）。
#[cfg(target_os = "macos")]
fn replace_bundle(bundle: &Path, new_app: &Path) -> Result<()> {
    let backup = bundle.with_extension("app.old");
    let _ = std::fs::remove_dir_all(&backup);
    std::fs::rename(bundle, &backup)
        .with_context(|| format!("移动当前应用失败（可能没有写权限）: {}", bundle.display()))?;
    let result = std::fs::rename(new_app, bundle).or_else(|_| copy_dir_all(new_app, bundle));
    match result {
        Ok(()) => {
            let _ = std::fs::remove_dir_all(&backup);
            Ok(())
        }
        Err(err) => {
            // 回滚到旧版本。
            let _ = std::fs::remove_dir_all(bundle);
            let _ = std::fs::rename(&backup, bundle);
            Err(err).context("替换应用失败")
        }
    }
}

/// macOS：递归复制目录（保留权限与符号链接）。
#[cfg(target_os = "macos")]
fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let ty = entry.file_type()?;
        if ty.is_dir() {
            copy_dir_all(&from, &to)?;
        } else if ty.is_symlink() {
            let target = std::fs::read_link(&from)?;
            let _ = std::fs::remove_file(&to);
            std::os::unix::fs::symlink(target, &to)?;
        } else {
            std::fs::copy(&from, &to)?;
            if let Ok(meta) = entry.metadata() {
                let _ = std::fs::set_permissions(
                    &to,
                    std::fs::Permissions::from_mode(meta.permissions().mode()),
                );
            }
        }
    }
    Ok(())
}

/// Linux：用纯 Rust 解压 `.tar.gz` 到目标目录。
#[cfg(target_os = "linux")]
fn extract_tar_gz(tar_path: &Path, dest: &Path) -> Result<()> {
    let file = std::fs::File::open(tar_path).context("打开更新包失败")?;
    let decoder = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);
    archive.unpack(dest).context("解压 tar.gz 失败")?;
    Ok(())
}

/// 发送一条系统通知（尽力而为，失败不影响主流程）。
pub fn notify(title: &str, body: &str) {
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "display notification {} with title {}",
            applescript_string(body),
            applescript_string(title)
        );
        let _ = Command::new("osascript").args(["-e", &script]).status();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = Command::new("notify-send").args([title, body]).status();
    }
    #[cfg(target_os = "windows")]
    {
        // 尽力而为的 Toast 通知：通过 PowerShell 调用 WinRT。
        // 系统未注册对应 AppUserModelID 或 PowerShell 不可用时静默失败。
        let script = format!(
            concat!(
                "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType=WindowsRuntime] > $null;\n",
                "[Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom, ContentType=WindowsRuntime] > $null;\n",
                "$t = @'\n<toast><visual><binding template=\"ToastText02\"><text id=\"1\">{}</text><text id=\"2\">{}</text></binding></visual></toast>\n'@;\n",
                "$x = New-Object Windows.Data.Xml.Dom.XmlDocument;\n",
                "$x.LoadXml($t);\n",
                "$n = [Windows.UI.Notifications.ToastNotification]::new($x);\n",
                "[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('ClipMate').Show($n);\n"
            ),
            xml_escape(title),
            xml_escape(body),
        );
        let _ = Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &script,
            ])
            .status();
    }
    let _ = (title, body);
}

/// 转义 XML 文本节点中的特殊字符（Windows Toast 用）。
#[cfg(target_os = "windows")]
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(target_os = "macos")]
fn applescript_string(s: &str) -> String {
    let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// 简单的 shell 单引号转义（macOS / Linux 重启脚本用）。
#[cfg(unix)]
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_versions() {
        assert_eq!(parse_version("v0.1.2"), Some((0, 1, 2)));
        assert_eq!(parse_version("1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("v1.2"), Some((1, 2, 0)));
        assert_eq!(parse_version("v2.0.0-beta.1"), Some((2, 0, 0)));
        assert_eq!(parse_version("not-a-version"), None);
    }

    #[test]
    fn compares_versions() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("v0.1.1", "0.1.0"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("v0.0.9", "0.1.0"));
    }

    #[test]
    fn selects_platform_asset() {
        let assets = vec![
            Asset {
                name: "ClipMate-0.2.0-aarch64-apple-darwin.dmg".into(),
                url: "a".into(),
            },
            Asset {
                name: "ClipMate-0.2.0-aarch64-apple-darwin.zip".into(),
                url: "b".into(),
            },
            Asset {
                name: "ClipMate-0.2.0-x86_64-apple-darwin.zip".into(),
                url: "c".into(),
            },
            Asset {
                name: "ClipMate-0.2.0-linux-x86_64.tar.gz".into(),
                url: "d".into(),
            },
            Asset {
                name: "ClipMate-0.2.0-windows-x86_64.zip".into(),
                url: "e".into(),
            },
        ];
        let picked = select_asset(&assets).expect("应在当前平台选出资产");
        // 选中的资产必须包含当前平台标识。
        assert!(picked.name.contains(PLATFORM_KEY));
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        assert!(picked.name.ends_with(".zip"));
    }

    #[test]
    fn ignores_assets_that_cannot_be_installed_automatically() {
        let assets = vec![Asset {
            name: format!("ClipMate-0.2.0-{PLATFORM_KEY}.dmg"),
            url: "a".into(),
        }];
        if cfg!(target_os = "macos") {
            assert!(select_asset(&assets).is_none());
        }
    }

    /// 手动网络验证（默认忽略）。
    ///
    /// GITHUB_TOKEN=... HTTPS_PROXY=... cargo test -- --ignored fetch_latest_network --nocapture
    #[test]
    #[ignore = "需要网络与凭据；手动运行"]
    fn fetch_latest_network() {
        let release = fetch_latest(&http_agent()).expect("请求 release 失败");
        assert!(!release.tag.is_empty());
        assert!(!release.assets.is_empty());
    }

    /// 手动验证纯 Rust 解压：`CLIPMATE_TEST_ZIP=<更新包> cargo test -- --ignored extracts_zip_manually`
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "需要本地更新包；手动运行"]
    fn extracts_zip_manually() {
        let Some(path) = std::env::var_os("CLIPMATE_TEST_ZIP") else {
            return;
        };
        let out = std::env::temp_dir().join("clipmate-zip-extract-test");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        extract_zip(Path::new(&path), &out).expect("解压失败");
        assert!(find_dir_with_ext(&out, "app").is_some(), "应解出 .app");
    }

    /// 手动验证 ureq 下载：GITHUB_TOKEN=... HTTPS_PROXY=... cargo test -- --ignored downloads_asset_network
    #[test]
    #[ignore = "需要网络与凭据；手动运行"]
    fn downloads_asset_network() {
        let agent = http_agent();
        let release = fetch_latest(&agent).expect("请求 release 失败");
        let asset = select_asset(&release.assets)
            .expect("未找到平台资产")
            .clone();
        let dir = temp_dir().unwrap();
        let file = dir.join(&asset.name);
        let (tx, _rx) = std::sync::mpsc::channel();
        download(&agent, &asset.url, &file, &release.tag, &tx).expect("下载失败");
        assert!(std::fs::metadata(&file).unwrap().len() > 1024);
    }
}
