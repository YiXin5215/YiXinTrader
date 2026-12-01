//! 应用基础层：配置、DTO 契约、路径、数据服务与模块注册框架。
//!
//! 这一层不含 Tauri/HTTP 依赖，也不含具体业务模块；策略交易、套利等能力由
//! 各自的 `yixin-mod-*` crate 以 [`modules::Module`] 形式注册进来。

pub mod config;
pub mod dto;
pub mod error;
pub mod fetch;
pub mod modules;
pub mod notify;
pub mod paths;
pub mod services;
pub mod strategy_params;

pub use config::{AccountConfig, AppConfig, NotifyConfig, live_config, load_calendar};
pub use dto::{
    BacktestRequest, BacktestSummary, ClearReport, ContractRow, DataResponse, DatasetDetail,
    DatasetQualitySummary, DatasetReadiness, DeleteReport, ExportReport, OptimizeRequest,
    OptimizeResponse, SessionRequest, SinaUpdate, SpreadLatest, SpreadPoint, SpreadPreview,
    SpreadPreviewRequest, StoreQualityReport, StrategyInfo, StrategyInstanceSpec, StrategyRef,
    StrategyVersion, TickDayInfo,
};
pub use error::{AppError, AppResult};
pub use modules::{Module, StrategyFactory, StrategyFactoryRegistry};
pub use notify::WebhookNotifier;
pub use paths::AppPaths;
pub use services::{DataHub, DataService};
