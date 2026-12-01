//! 套利模块命令：价差预览；仅套利端编译与注册。

#[cfg(feature = "arbitrage")]
mod spread;

#[cfg(feature = "arbitrage")]
pub(crate) use spread::*;

/// 本组命令名。
#[cfg(feature = "arbitrage")]
pub(crate) fn names() -> &'static [&'static str] {
    &["spread_preview"]
}

/// 套利端专用命令处理器；策略端不编译这些命令。
#[cfg(feature = "arbitrage")]
pub(crate) fn handler() -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static {
    tauri::generate_handler![spread_preview]
}
