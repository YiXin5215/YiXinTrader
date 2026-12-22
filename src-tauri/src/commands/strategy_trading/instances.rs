//! 策略实例管理：新增/移除/启停/重载/改参，以及实例配置的持久化与恢复。

#![cfg(feature = "strategy")]

use tauri::State;
use yixin_desktop::commands::strategy_trading as st;
use yixin_engine::StrategyInstanceView;
use yixin_trader_app::{SessionRequest, StrategyInstanceSpec};
use yixin_trader_mod_strategy_trading::TradingService;

use crate::state::AppState;

pub(crate) fn session_instruments(state: &AppState, req: &SessionRequest) -> Vec<String> {
    st::session_instruments(state.core(), req)
}

pub(crate) fn restore_instances(state: &AppState, service: &TradingService) {
    st::restore_instances(state.core(), service)
}

#[tauri::command]
pub(crate) fn strategy_instance_add(
    state: State<'_, AppState>,
    spec: StrategyInstanceSpec,
) -> Result<StrategyInstanceView, String> {
    st::strategy_instance_add(state.core(), state.core(), spec, None)
}

#[tauri::command]
pub(crate) fn strategy_instance_add_source(
    state: State<'_, AppState>,
    spec: StrategyInstanceSpec,
    source: String,
) -> Result<StrategyInstanceView, String> {
    st::strategy_instance_add_source(state.core(), state.core(), spec, source, None)
}

#[tauri::command]
pub(crate) fn strategy_instance_remove(state: State<'_, AppState>, id: u64) -> Result<(), String> {
    st::strategy_instance_remove(state.core(), state.core(), id, None)
}

#[tauri::command]
pub(crate) fn strategy_instance_set_enabled(
    state: State<'_, AppState>,
    id: u64,
    enabled: bool,
) -> Result<(), String> {
    st::strategy_instance_set_enabled(state.core(), state.core(), id, enabled, None)
}

#[tauri::command]
pub(crate) fn strategy_instance_reload(
    state: State<'_, AppState>,
    id: u64,
) -> Result<StrategyInstanceView, String> {
    st::strategy_instance_reload(state.core(), state.core(), id, None)
}

#[tauri::command]
pub(crate) fn strategy_instance_set_params(
    state: State<'_, AppState>,
    id: u64,
    params: std::collections::HashMap<String, yixin_core::ParamValue>,
) -> Result<StrategyInstanceView, String> {
    st::strategy_instance_set_params(state.core(), state.core(), id, params, None)
}

#[tauri::command]
pub(crate) fn saved_instance_specs(state: State<'_, AppState>) -> Vec<StrategyInstanceSpec> {
    st::saved_specs(state.core())
}
