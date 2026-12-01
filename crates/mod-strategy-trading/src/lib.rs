//! 策略交易模块：策略管理、回测、优化、回放，以及实盘交易与其配套日志/对账。
//!
//! 模块通过 [`StrategyTradingModule`] 向框架登记自己拥有的策略工厂
//! （`sma_cross` / `breakout` / `script`）；套利策略由套利模块登记。

pub mod close;
pub mod compliance;
pub mod instance_store;
pub mod journal;
pub mod order_journal;
pub mod position_store;
pub mod reconcile;
pub mod services;
pub mod session;
pub mod strategy_factory;
pub mod trading;

pub use close::close_legs;
pub use compliance::{ComplianceEntry, ComplianceJournal, ComplianceKind};
pub use instance_store::{load_instance_specs, save_instance_specs};
pub use journal::TradeJournal;
pub use order_journal::{JournalArchive, OrderEvent, OrderJournal, journal_index};
pub use position_store::{PositionStore, StoredPositionSnapshot};
pub use reconcile::{DiffKind, OrderDiff, PositionDiff, ReconcileReport, reconcile};
pub use services::{
    BacktestService, OptimizationService, ReplayPlan, ReplayService, StrategyService, metrics_of,
};
pub use session::{SessionEvents, SessionSlot, spawn_replay, stop_and_wait};
pub use strategy_factory::StrategyTradingModule;
pub use trading::{TradingMode, TradingService, fetch_ctp_instruments};
