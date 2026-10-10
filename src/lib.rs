//! ClipMate 核心库。
//!
//! 二进制入口 `main.rs` 只负责 GPUI 应用生命周期；所有可测试、可复用的
//! 逻辑都放在这里，方便单元测试与后续做无 UI 的集成测试。

pub mod actions;
pub mod app;
pub mod capture;
pub mod config;
pub mod hotkey;
pub mod models;
pub mod paste;
pub mod platform;
pub mod search;
pub mod storage;
pub mod theme;
pub mod tray;
pub mod ui;
pub mod update;
