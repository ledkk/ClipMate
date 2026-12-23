//! 剪贴板捕获引擎。
//!
//! 运行在独立的 OS 线程中，完全脱离 GPUI 的 async executor，避免阻塞 UI：
//! 1. 轮询系统剪贴板的变化（macOS 用 `NSPasteboard.changeCount`，Windows 用
//!    `GetClipboardSequenceNumber`，其余平台回退到轮询内容哈希）；
//! 2. 检测到变化后做 200ms 防抖，确保一次复制只落库一条；
//! 3. 计算 SHA-256 用于 O(1) 去重（去重发生在存储层，这里只负责产出事件）；
//! 4. 若前台应用命中敏感名单（密码管理器等），直接跳过；
//! 5. 通过 `std::sync::mpsc` 把事件交给 UI 线程处理。
//!
//! GPU/UI 线程只需要在每次渲染前 `try_recv` 排空 channel 即可。

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};

/// 捕获到的一次剪贴板变化。
#[derive(Debug, Clone)]
pub enum CapturedPayload {
    /// 纯文本。
    Text(String),
    /// 已编码为 PNG 的图片字节。
    ImagePng(Vec<u8>),
}

/// 交给 UI 线程的事件。
#[derive(Debug, Clone)]
pub struct CaptureEvent {
    pub payload: CapturedPayload,
    /// 复制发生时（近似）的前台应用名，用于敏感过滤与徽标。
    pub source_app: Option<String>,
}

/// 捕获线程配置。
#[derive(Debug, Clone)]
pub struct CaptureConfig {
    /// 轮询间隔。350ms 在响应速度与 CPU 占用间取平衡。
    pub poll_interval: Duration,
    /// 变化后的防抖窗口。
    pub debounce: Duration,
    /// 敏感应用名（小写子串匹配）。
    pub sensitive_apps: Vec<String>,
    /// 用户配置的应用黑名单（大小写不敏感子串匹配）。
    pub blacklist_apps: Vec<String>,
    /// 是否启用密码管理器过滤。
    pub password_filter: bool,
    /// 是否记录纯文本。
    pub capture_text: bool,
    /// 是否记录图片。
    pub capture_image: bool,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_millis(350),
            debounce: Duration::from_millis(200),
            sensitive_apps: default_sensitive_apps(),
            blacklist_apps: Vec::new(),
            password_filter: true,
            capture_text: true,
            capture_image: true,
        }
    }
}

impl CaptureConfig {
    /// 从应用配置构造捕获配置（设置变更后重启捕获线程即可生效）。
    pub fn from_app_config(config: &crate::config::Config) -> Self {
        Self {
            sensitive_apps: config.sensitive_apps.clone(),
            blacklist_apps: config.blacklist_apps.clone(),
            password_filter: config.password_filter,
            capture_text: config.capture_text,
            capture_image: config.capture_image,
            ..Default::default()
        }
    }
}

/// 默认密码管理器 / 安全工具名单。
pub fn default_sensitive_apps() -> Vec<String> {
    [
        "1password",
        "bitwarden",
        "keychain",
        "lastpass",
        "dashlane",
        "keepass",
        "keeper",
        "nordpass",
        "enpass",
        "proton pass",
        "roboform",
        "keeper security",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// 判断前台应用是否命中敏感名单（大小写不敏感的子串匹配）。
pub fn is_sensitive_app(app: Option<&str>, list: &[String]) -> bool {
    let Some(app) = app else { return false };
    let lower = app.to_lowercase();
    list.iter().any(|s| lower.contains(&s.to_lowercase()))
}

/// 捕获线程的控制句柄。
pub struct CaptureHandle {
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    /// 由主线程维护的“当前前台应用名”。
    ///
    /// AppKit 的 `NSWorkspace` 只能在主线程安全调用，因此捕获线程不直接查询，
    /// 而是读取这里由 UI 线程写入的缓存。
    frontmost: Arc<Mutex<Option<String>>>,
    /// 由本应用写回剪贴板的内容哈希；捕获线程读到相同哈希时忽略一次，
    /// 避免「粘贴后又被当作新复制」反复刷新时间戳或改错来源应用。
    ignore_hash: Arc<Mutex<Option<String>>>,
    join: Option<JoinHandle<()>>,
}

impl CaptureHandle {
    /// 启动捕获线程，事件通过 `tx` 送出。
    pub fn spawn(config: CaptureConfig, tx: Sender<CaptureEvent>) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));
        let frontmost: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let ignore_hash: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

        let thread_stop = stop.clone();
        let thread_paused = paused.clone();
        let thread_frontmost = frontmost.clone();
        let thread_ignore_hash = ignore_hash.clone();
        let handle = thread::Builder::new()
            .name("clipmate-capture".into())
            .spawn(move || {
                if let Err(err) = capture_loop(
                    config,
                    tx,
                    thread_stop,
                    thread_paused,
                    thread_frontmost,
                    thread_ignore_hash,
                ) {
                    log_line(&format!("捕获线程退出: {err:#}"));
                }
            })
            .context("启动剪贴板捕获线程失败")?;

        Ok(Self {
            stop,
            paused,
            frontmost,
            ignore_hash,
            join: Some(handle),
        })
    }

    /// 由 UI 线程更新前台应用名（用于敏感过滤与来源徽标）。
    pub fn set_frontmost(&self, name: Option<String>) {
        if let Ok(mut slot) = self.frontmost.lock() {
            *slot = name;
        }
    }

    /// 忽略下一次捕获到指定哈希的内容（由本应用主动写入剪贴板时调用）。
    pub fn ignore_next_hash(&self, hash: String) {
        if let Ok(mut slot) = self.ignore_hash.lock() {
            *slot = Some(hash);
        }
    }

    /// 暂停 / 恢复记录。
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    /// 当前是否暂停。
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }
}

impl Drop for CaptureHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

/// 防抖状态机：内容需保持稳定 `debounce` 后才会提交。
struct Pending {
    hash: String,
    payload: CapturedPayload,
    source_app: Option<String>,
    first_seen: Instant,
}

fn capture_loop(
    config: CaptureConfig,
    tx: Sender<CaptureEvent>,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    frontmost: Arc<Mutex<Option<String>>>,
    ignore_hash: Arc<Mutex<Option<String>>>,
) -> Result<()> {
    let mut clipboard = arboard::Clipboard::new().context("初始化系统剪贴板失败")?;

    // 最近一次忽略/提交内容的哈希：仅在无法获取变更序号的平台用于去重。
    let mut committed_hash: Option<String> = None;
    // 待防抖的内容。
    let mut pending: Option<Pending> = None;
    // macOS / Windows: 上次看到的 changeCount / sequence number。
    let mut last_change = current_change_token();

    while !stop.load(Ordering::Relaxed) {
        // 1) 变化检测。
        let token = current_change_token();
        let has_change_token = token.is_some();
        let changed = match (token, last_change) {
            (Some(now), Some(prev)) => now != prev,
            // 无法获取 changeCount 的平台：每次都尝试读取，靠哈希去重。
            _ => true,
        };
        last_change = token.or(last_change);

        if paused.load(Ordering::Relaxed) {
            // 暂停期间产生的待提交内容不应在恢复后补录。
            pending = None;
        } else if changed {
            match read_clipboard(&mut clipboard, config.capture_text, config.capture_image) {
                Ok(Some((hash, payload))) => {
                    // 敏感/黑名单过滤：复制来源命中名单则完全忽略。
                    let app = frontmost.lock().ok().and_then(|slot| slot.clone());
                    let sensitive = config.password_filter
                        && is_sensitive_app(app.as_deref(), &config.sensitive_apps);
                    let blocked = sensitive
                        || is_sensitive_app(app.as_deref(), &config.blacklist_apps)
                        || app
                            .as_deref()
                            .is_some_and(|name| name.eq_ignore_ascii_case("ClipMate"));
                    let self_written = take_ignored_hash(&ignore_hash, &hash);
                    if blocked || self_written {
                        // 记录该哈希，避免无变更序号平台下一轮再次读取到同一内容。
                        committed_hash = Some(hash);
                        pending = None;
                    } else if !has_change_token && committed_hash.as_deref() == Some(hash.as_str())
                    {
                        // 平台无法感知变化序号：同一内容不重复上报，但必须清掉旧 pending，
                        // 否则剪贴板已回到旧内容时仍会提交过期事件。
                        pending = None;
                    } else {
                        // 2) 防抖：新内容重置计时；相同内容累计稳定时间。
                        match &pending {
                            Some(p) if p.hash == hash => {}
                            _ => {
                                pending = Some(Pending {
                                    hash,
                                    payload,
                                    source_app: app,
                                    first_seen: Instant::now(),
                                });
                            }
                        }
                    }
                }
                Ok(None) => {
                    // 剪贴板已变为空/不支持的格式，丢弃待提交的旧内容。
                    pending = None;
                }
                Err(err) => log_line(&format!("读取剪贴板失败: {err:#}")),
            }
        }

        // 3) 防抖窗口到期则提交。
        if let Some(p) = &pending
            && p.first_seen.elapsed() >= config.debounce
        {
            let p = pending.take().expect("pending 存在");
            committed_hash = Some(p.hash);
            let event = CaptureEvent {
                payload: p.payload,
                source_app: p.source_app,
            };
            if tx.send(event).is_err() {
                // UI 端已退出，结束线程。
                break;
            }
        }

        thread::sleep(config.poll_interval);
    }

    Ok(())
}

/// 若 `hash` 命中本应用主动写入的待忽略哈希，则消费它并返回 `true`。
fn take_ignored_hash(slot: &Mutex<Option<String>>, hash: &str) -> bool {
    if let Ok(mut guard) = slot.lock() {
        // 一次剪贴板变化只消费一次忽略标记，避免旧标记误伤之后的正常复制。
        return guard.take().as_deref() == Some(hash);
    }
    false
}

/// 读取当前剪贴板，返回 (hash, payload)。空内容返回 `Ok(None)`。
fn read_clipboard(
    clipboard: &mut arboard::Clipboard,
    capture_text: bool,
    capture_image: bool,
) -> Result<Option<(String, CapturedPayload)>> {
    // 优先文本；文本为空再尝试图片。
    if capture_text
        && let Ok(text) = clipboard.get_text()
        && !text.is_empty()
    {
        let hash = crate::storage::hash_content(&text);
        return Ok(Some((hash, CapturedPayload::Text(text))));
    }

    if capture_image
        && let Ok(image) = clipboard.get_image()
        && image.width > 0
        && image.height > 0
        && let Some(png) = encode_png(image.width, image.height, &image.bytes)
    {
        let hash = crate::storage::hash_bytes(&png);
        return Ok(Some((hash, CapturedPayload::ImagePng(png))));
    }

    Ok(None)
}

/// 把 RGBA 像素编码为 PNG 字节。
fn encode_png(width: usize, height: usize, rgba: &[u8]) -> Option<Vec<u8>> {
    let expected = width.checked_mul(height)?.checked_mul(4)?;
    if rgba.len() < expected {
        return None;
    }
    let img = image::RgbaImage::from_raw(width as u32, height as u32, rgba[..expected].to_vec())?;
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut out, image::ImageFormat::Png)
        .ok()?;
    Some(out.into_inner())
}

/// macOS: 读取 `NSPasteboard.changeCount`；其他平台返回 `None`。
#[cfg(target_os = "macos")]
fn current_change_token() -> Option<i64> {
    use objc2_app_kit::NSPasteboard;
    let pb = NSPasteboard::generalPasteboard();
    Some(pb.changeCount() as i64)
}

/// Windows: 读取剪贴板变更序号（`GetClipboardSequenceNumber`），O(1) 变化检测。
#[cfg(target_os = "windows")]
fn current_change_token() -> Option<i64> {
    use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;
    let seq = unsafe { GetClipboardSequenceNumber() };
    (seq != 0).then_some(seq as i64)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn current_change_token() -> Option<i64> {
    None
}

/// 极简日志：不引入额外依赖，直接写标准错误。
fn log_line(msg: &str) {
    eprintln!("[clipmate/capture] {msg}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_filter_matches_case_insensitively() {
        let list = default_sensitive_apps();
        assert!(is_sensitive_app(Some("1Password"), &list));
        assert!(is_sensitive_app(Some("Bitwarden"), &list));
        assert!(is_sensitive_app(Some("KeePassXC"), &list));
        assert!(!is_sensitive_app(Some("Safari"), &list));
        assert!(!is_sensitive_app(None, &list));
        // Unicode 非 ASCII 大小写不敏感匹配。
        assert!(is_sensitive_app(
            Some("Секретный Менеджер"),
            &["секретный".to_string()]
        ));
    }

    #[test]
    fn ignored_hash_is_consumed_once() {
        let slot = Mutex::new(Some("abc".to_string()));
        assert!(take_ignored_hash(&slot, "abc"));
        assert!(!take_ignored_hash(&slot, "abc"));
    }

    #[test]
    fn encodes_png_from_rgba() {
        let rgba = vec![
            255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
        ];
        let png = encode_png(2, 2, &rgba).expect("png");
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    }
}
