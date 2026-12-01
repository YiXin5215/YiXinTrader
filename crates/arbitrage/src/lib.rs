//! 套利策略模块：两腿对齐、价差统计与三条内置套利策略。
//!
//! 本 crate 只依赖策略基础库 [`yixin_strategy`]（`Strategy` trait、`StrategyCtx`、
//! 参数校验与展示工具），不反向依赖引擎或应用层，便于作为可注册模块独立演进。

pub mod pair;
pub mod spread;
pub mod spread_ols;

pub use pair::{
    CloseReason, KalmanBeta, PairAction, PairCore, PairDecision, PairInputs, PairMode, PairRisk,
    PairRiskCheck, PairStats, PriceSpace, align_points, aligned_pairs, apply_risk, close_pair,
    legs_in_sync, ols_beta, open_pair, pair_action, pair_stats, pair_stats_with_beta,
};
pub use spread::{SpreadFixedParams, SpreadFixedStrategy, SpreadParams, SpreadStrategy};
pub use spread_ols::{SpreadOlsParams, SpreadOlsStrategy};
