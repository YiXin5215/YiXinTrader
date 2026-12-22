//! 交易会话：共享核心的 `#[tauri::command]` 包装（模拟盘、CTP 实盘与会话轮询）。

use tauri::State;
use yixin_desktop::commands::strategy_trading as st;
use yixin_engine::LiveSnapshot;
use yixin_trader_app::SessionRequest;
use yixin_trader_mod_strategy_trading::ReconcileReport;

pub(crate) use yixin_desktop::commands::strategy_trading::{TradingPoll, TradingSnapshot};

use crate::startup::Host;
use crate::state::AppState;

#[tauri::command]
pub(crate) fn start_paper(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    req: SessionRequest,
    interval_ms: Option<u64>,
) -> Result<LiveSnapshot, String> {
    st::start_paper(
        state.core(),
        &Host(app),
        req,
        interval_ms,
        cfg!(feature = "strategy"),
    )
}

#[tauri::command]
pub(crate) fn stop_trading(state: State<'_, AppState>) -> Result<(), String> {
    st::stop_trading(&state.trading, &state.trading_stop)
}

#[tauri::command]
pub(crate) fn start_ctp_trading(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    req: SessionRequest,
    account: Option<String>,
) -> Result<LiveSnapshot, String> {
    st::start_ctp_trading(
        state.core(),
        &Host(app),
        req,
        account,
        cfg!(feature = "strategy"),
    )
}

#[tauri::command]
pub(crate) fn reconcile_now(state: State<'_, AppState>) -> Result<ReconcileReport, String> {
    st::reconcile_now(&state.trading)
}

#[tauri::command]
pub(crate) fn trading_snapshot(state: State<'_, AppState>) -> TradingSnapshot {
    st::trading_snapshot(&state.trading)
}

#[tauri::command]
pub(crate) fn trading_poll(state: State<'_, AppState>) -> TradingPoll {
    st::trading_poll(&state.trading)
}
