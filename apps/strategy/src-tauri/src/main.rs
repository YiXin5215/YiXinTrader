//! 策略交易桌面端：共享壳 + 策略交易模块。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Arc;

use tauri::Manager;
use yixin_app::modules::StrategyFactoryRegistry;
use yixintrader::{AppState, Product};

fn main() {
    let mut registry = StrategyFactoryRegistry::new();
    registry.install(yixin_mod_strategy_trading::StrategyTradingModule);
    let state = AppState::new(Arc::new(registry), Product::STRATEGY);
    yixintrader::init(&state);

    tauri::Builder::default()
        .manage(state)
        .setup(|app| {
            let state = app.state::<AppState>();
            yixintrader::setup(app.handle(), &state);
            Ok(())
        })
        .invoke_handler(yixintrader::handler())
        .run(tauri::generate_context!())
        .expect("Tauri 启动失败");
}
