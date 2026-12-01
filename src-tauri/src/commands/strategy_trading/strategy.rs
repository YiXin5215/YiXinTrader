//! 策略管理：源码、版本管理与数据质量检查。

use tauri::State;

use crate::state::{err, AppState};

#[cfg(feature = "strategy")]
#[tauri::command]
pub(crate) fn list_strategies(
    state: State<'_, AppState>,
) -> Result<Vec<yixin_app::StrategyInfo>, String> {
    state.strategies().list().map_err(err)
}

#[cfg(feature = "strategy")]
#[tauri::command]
pub(crate) fn read_strategy(state: State<'_, AppState>, name: String) -> Result<String, String> {
    state.strategies().source(&name).map_err(err)
}

#[cfg(feature = "strategy")]
#[tauri::command]
pub(crate) fn save_strategy(
    state: State<'_, AppState>,
    name: String,
    source: String,
) -> Result<yixin_app::StrategyVersion, String> {
    state.strategies().save(&name, &source).map_err(err)
}

#[tauri::command(async)]
pub(crate) fn check_quality(
    state: State<'_, AppState>,
    instrument: String,
    period: String,
) -> Result<yixin_data::QualityReport, String> {
    state.data().quality(&instrument, &period).map_err(err)
}
