//! 价差预览：两腿对齐、滚动统计与价差 K 线。

use tauri::State;
use yixin_app::{SpreadPreview, SpreadPreviewRequest};

use crate::state::{err, AppState};

#[tauri::command]
pub(crate) fn spread_preview(
    state: State<'_, AppState>,
    req: SpreadPreviewRequest,
) -> Result<SpreadPreview, String> {
    state.arbitrage().spread_preview(&req).map_err(err)
}
