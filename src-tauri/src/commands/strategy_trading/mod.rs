//! 策略交易模块命令：实时交易两端共用，策略研究与实例管理仅策略端启用。

mod backtest;
mod compliance;
#[cfg(feature = "strategy")]
mod instances;
mod orders;
mod session;
mod strategy;

pub(crate) use backtest::*;
pub(crate) use compliance::*;
#[cfg(feature = "strategy")]
pub(crate) use instances::*;
pub(crate) use orders::*;
pub(crate) use session::*;
pub(crate) use strategy::*;

/// 两端共用命令：数据质检、回测与实时交易。
pub(crate) fn names() -> &'static [&'static str] {
    &[
        // strategy（数据质检两端共用）
        "check_quality",
        // backtest
        "run_backtest",
        "cancel_backtest",
        "export_report",
        // trading
        "start_paper",
        "stop_trading",
        "start_ctp_trading",
        "trading_snapshot",
        "trading_poll",
        "reconcile_now",
        "place_order",
        "spawn_algo",
        "cancel_algo",
        "resume_algo",
        "portfolio_var",
        "cancel_order",
        "cancel_batch",
        "modify_order",
        "emergency_stop",
        "resume_trading",
        "close_position",
        "set_position_stop",
        "journal_index",
        "order_journal",
        "trade_journal",
        "order_journal_export",
        "trade_journal_export",
        "compliance_index",
        "compliance_day",
        "compliance_export",
        "latest_position_snapshot",
        "list_position_snapshots",
    ]
}

/// 仅策略端启用：策略源码、参数优化与策略实例管理。
#[cfg(feature = "strategy")]
pub(crate) const CTA_NAMES: &[&str] = &[
    "list_strategies",
    "strategy_param_defaults",
    "strategy_param_schema",
    "read_strategy",
    "save_strategy",
    "run_backtest_source",
    "run_optimize",
    "strategy_instance_add",
    "strategy_instance_add_source",
    "strategy_instance_remove",
    "strategy_instance_set_enabled",
    "strategy_instance_reload",
    "strategy_instance_set_params",
    "saved_instance_specs",
];

/// 策略交易专用命令处理器。
#[cfg(feature = "strategy")]
pub(crate) fn cta_handler(
) -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        list_strategies,
        strategy_param_defaults,
        strategy_param_schema,
        read_strategy,
        save_strategy,
        run_backtest_source,
        run_optimize,
        strategy_instance_add,
        strategy_instance_add_source,
        strategy_instance_remove,
        strategy_instance_set_enabled,
        strategy_instance_reload,
        strategy_instance_set_params,
        saved_instance_specs,
    ]
}
