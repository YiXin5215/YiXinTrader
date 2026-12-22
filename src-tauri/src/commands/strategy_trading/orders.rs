//! 下单、撤改单、平仓、算法单、风控急停与持仓快照查询。

use tauri::State;
use yixin_desktop::commands::strategy_trading as st;
use yixin_engine::{BatchCancelReport, CancelScope};

pub(crate) use yixin_desktop::commands::strategy_trading::{CloseReport, ManualOrder};

use crate::state::AppState;

#[tauri::command]
pub(crate) fn place_order(
    state: State<'_, AppState>,
    order: ManualOrder,
) -> Result<Option<u64>, String> {
    st::place_order(state.core(), state.core(), order, None)
}

#[tauri::command]
pub(crate) fn spawn_algo(
    state: State<'_, AppState>,
    req: yixin_engine::AlgoRequest,
) -> Result<u64, String> {
    st::spawn_algo(state.core(), req, None)
}

#[tauri::command]
pub(crate) fn cancel_algo(state: State<'_, AppState>, algo_id: u64) -> Result<(), String> {
    st::cancel_algo(state.core(), algo_id, None)
}

#[tauri::command]
pub(crate) fn resume_algo(state: State<'_, AppState>, algo_id: u64) -> Result<(), String> {
    st::resume_algo(state.core(), algo_id, None)
}

#[tauri::command]
pub(crate) fn portfolio_var(state: State<'_, AppState>) -> Result<yixin_risk::PortfolioVar, String> {
    st::portfolio_var(state.core(), state.core(), None)
}

#[tauri::command]
pub(crate) fn cancel_order(state: State<'_, AppState>, order_id: u64) -> Result<(), String> {
    st::cancel_order(state.core(), order_id, None)
}

#[tauri::command]
pub(crate) fn modify_order(
    state: State<'_, AppState>,
    order_id: u64,
    instrument: String,
    price: f64,
) -> Result<Option<u64>, String> {
    st::modify_order(state.core(), state.core(), order_id, instrument, price, None)
}

#[tauri::command]
pub(crate) fn emergency_stop(
    state: State<'_, AppState>,
    reason: Option<String>,
) -> Result<String, String> {
    st::emergency_stop(state.core(), reason, None)
}

#[tauri::command]
pub(crate) fn resume_trading(state: State<'_, AppState>) -> Result<bool, String> {
    st::resume_trading(state.core(), None)
}

#[tauri::command]
pub(crate) fn cancel_batch(
    state: State<'_, AppState>,
    scope: CancelScope,
) -> Result<BatchCancelReport, String> {
    st::cancel_batch(state.core(), scope, None)
}

#[tauri::command]
pub(crate) fn close_position(
    state: State<'_, AppState>,
    instrument: Option<String>,
    side: Option<String>,
    qty: Option<i64>,
    offset: Option<String>,
    combo: Option<String>,
) -> Result<CloseReport, String> {
    st::close_position(state.core(), instrument, side, qty, offset, combo, None)
}

#[tauri::command]
pub(crate) fn set_position_stop(
    state: State<'_, AppState>,
    instrument: String,
    side: String,
    stop_loss_ticks: i64,
    take_profit_ticks: i64,
    trailing_ticks: i64,
) -> Result<(), String> {
    st::set_position_stop(
        state.core(),
        instrument,
        side,
        stop_loss_ticks,
        take_profit_ticks,
        trailing_ticks,
        None,
    )
}

#[tauri::command]
pub(crate) fn latest_position_snapshot(
    state: State<'_, AppState>,
    account: String,
) -> Result<Option<yixin_trader_mod_strategy_trading::StoredPositionSnapshot>, String> {
    st::latest_position_snapshot(state.core(), account)
}

#[tauri::command]
pub(crate) fn list_position_snapshots(
    state: State<'_, AppState>,
    account: String,
    limit: Option<usize>,
) -> Result<Vec<yixin_trader_mod_strategy_trading::StoredPositionSnapshot>, String> {
    st::list_position_snapshots(state.core(), account, limit)
}
