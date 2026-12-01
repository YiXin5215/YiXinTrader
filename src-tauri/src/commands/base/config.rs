//! 应用配置：读取与保存 `config/app.toml`。

use tauri::State;
use yixin_app::AppConfig;

use crate::state::{err, AppState};

#[tauri::command]
pub(crate) fn load_config(state: State<'_, AppState>) -> AppConfig {
    state.config()
}

#[tauri::command]
pub(crate) fn save_config(state: State<'_, AppState>, config: AppConfig) -> Result<(), String> {
    config
        .save(state.paths.app_config_file())
        .map_err(err)?;
    // 同步内存配置与数据中枢（数据根目录可能变化）。
    state.apply_config(&config);
    Ok(())
}
