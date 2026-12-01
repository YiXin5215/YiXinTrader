//! 套利模块：价差预览服务与 `spread` / `spread_ols` / `spread_fixed` 策略工厂。

mod service;
mod strategy_factory;

pub use service::ArbitrageService;
pub use strategy_factory::ArbitrageModule;
