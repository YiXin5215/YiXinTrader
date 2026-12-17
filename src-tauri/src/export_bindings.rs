//! P2-7：把全部 wire 类型导出为 `ui/src/types/<Name>.ts`（ts-rs 生成）。
//!
//! 运行方式（MSVC 工具链由 rust-toolchain.toml 保证）：
//! `cargo test --manifest-path src-tauri/Cargo.toml export_bindings`
//!
//! 新增/删除 wire 类型时同步本清单与 `ui/src/types/index.ts` barrel。

#[cfg(test)]
mod tests {
    use ts_rs::{Config, TS};

    /// 62 个 wire 类型，按 crate 分组；每个类型调用 `export()` 生成同名 .ts。
    macro_rules! export_all {
        ($cfg:expr; $($ty:ty),+ $(,)?) => {
            $(
                <$ty>::export(&$cfg).unwrap_or_else(|e| {
                    panic!("导出 {} 失败: {e}", stringify!($ty))
                });
            )+
        };
    }

    #[test]
    fn export_bindings() {
        let cfg = Config::new()
            .with_large_int("number") // i64/u64 → number（Money 单位为分）
            .with_out_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../ui/src/types"));

        // yixin-core（16）
        export_all! { cfg;
            yixin_core::Money,
            yixin_core::Price,
            yixin_core::CommissionRate,
            yixin_core::OptionType,
            yixin_core::OptionSpec,
            yixin_core::InstrumentSpec,
            yixin_core::Side,
            yixin_core::Direction,
            yixin_core::Offset,
            yixin_core::OrderType,
            yixin_core::OrderStatus,
            yixin_core::OrderRequest,
            yixin_core::Order,
            yixin_core::Trade,
            yixin_core::Account,
            yixin_core::Position,
            yixin_core::HealthLevel,
            yixin_core::HealthCheck,
            yixin_core::SystemHealth,
            yixin_core::RuntimeMetrics,
            yixin_core::DepthLevel,
            yixin_core::Tick,
        }

        // yixin-trader-risk（5）
        export_all! { cfg;
            yixin_trader_risk::limits::RiskLimits,
            yixin_trader_risk::monitor::AlertLevel,
            yixin_trader_risk::monitor::AlertCode,
            yixin_trader_risk::monitor::RiskAlert,
            yixin_trader_risk::monitor::MonitorLimits,
            yixin_trader_risk::monitor::GroupBudget,
            yixin_trader_risk::stats::RiskStats,
            yixin_trader_risk::stats::InstrumentStats,
            yixin_trader_risk::PortfolioVar,
        }

        // yixin-data（4）
        export_all! { cfg;
            yixin_data::store::Gap,
            yixin_data::quality::Severity,
            yixin_data::quality::QualityIssue,
            yixin_data::quality::QualityReport,
        }

        // yixin-trader-engine（15）
        export_all! { cfg;
            yixin_trader_engine::EquityPoint,
            yixin_trader_engine::DailyEquity,
            yixin_trader_engine::LogEntry,
            yixin_trader_engine::RiskRejectRecord,
            yixin_trader_engine::BacktestResult,
            yixin_trader_engine::Metrics,
            yixin_trader_engine::MonthlyReturn,
            yixin_trader_engine::InstrumentAttribution,
            yixin_trader_engine::live::EquitySample,
            yixin_trader_engine::ProductContribution,
            yixin_trader_engine::CostBreakdown,
            yixin_trader_engine::PositionStopView,
            yixin_trader_engine::LiveSnapshot,
            yixin_trader_engine::PortfolioGreeks,
            yixin_trader_engine::StrategyInstanceView,
            yixin_trader_engine::CancelScope,
            yixin_trader_engine::BatchCancelReport,
            yixin_trader_engine::StopLevels,
            yixin_trader_engine::StopRules,
            yixin_trader_engine::OptResult,
            yixin_trader_engine::ParamGrid,
            yixin_trader_engine::AxisSensitivity,
            yixin_trader_engine::SensitivityPoint,
            yixin_trader_engine::AlgoKind,
            yixin_trader_engine::AlgoRequest,
            yixin_trader_engine::AlgoView,
            yixin_trader_engine::AlgoStatus,
            yixin_trader_engine::BootstrapCI,
            yixin_trader_engine::MonteCarloConfig,
            yixin_trader_engine::MonteCarloStats,
        }

        // yixin-trader-app（21）
        export_all! { cfg;
            yixin_trader_app::BacktestRequest,
            yixin_trader_app::SessionRequest,
            yixin_trader_app::StrategyRef,
            yixin_trader_app::StrategyInstanceSpec,
            yixin_trader_app::ScriptParamSpec,
            yixin_trader_app::OptimizeRequest,
            yixin_trader_app::OptimizeResponse,
            yixin_trader_app::DataResponse,
            yixin_trader_app::SinaUpdate,
            yixin_trader_app::ContractRow,
            yixin_trader_app::DatasetDetail,
            yixin_trader_app::DatasetQualitySummary,
            yixin_trader_app::StoreQualityReport,
            yixin_trader_app::DatasetReadiness,
            yixin_trader_app::TickDayInfo,
            yixin_trader_app::DeleteReport,
            yixin_trader_app::ClearReport,
            yixin_trader_app::ExportReport,
            yixin_trader_app::StrategyInfo,
            yixin_trader_app::AppConfig,
            yixin_trader_app::AccountConfig,
            yixin_trader_app::NotifyConfig,
        }

        // yixin-trader-mod-strategy-trading（9）
        export_all! { cfg;
            yixin_trader_mod_strategy_trading::StoredPositionSnapshot,
            yixin_trader_mod_strategy_trading::DiffKind,
            yixin_trader_mod_strategy_trading::PositionDiff,
            yixin_trader_mod_strategy_trading::OrderDiff,
            yixin_trader_mod_strategy_trading::ReconcileReport,
            yixin_trader_mod_strategy_trading::OrderEvent,
            yixin_trader_mod_strategy_trading::JournalArchive,
            yixin_trader_mod_strategy_trading::ComplianceKind,
            yixin_trader_mod_strategy_trading::ComplianceEntry,
        }

        // gateway-ctp（3）
        export_all! { cfg;
            yixin_trader_gateway_ctp::GatewaySessionState,
            yixin_trader_gateway_ctp::ConnEvent,
            yixin_trader_gateway_ctp::GatewayHealth,
            yixin_trader_gateway_ctp::TdSnapshot,
        }

        // src-tauri（15，commands 子模块私有但条目在 commands 根 re-export）
        export_all! { cfg;
            crate::commands::AppInfo,
            crate::commands::OptionGreeks,
            crate::commands::ProductView,
            crate::commands::MarketBar,
            crate::commands::MarketView,
            crate::commands::MarketQuote,
            crate::commands::MdTick,
            crate::commands::PriceLevel,
            crate::commands::MdBar,
            crate::commands::MdStatus,
            crate::commands::AccountInfo,
            crate::commands::TradingSnapshot,
            crate::commands::TradingPoll,
            crate::commands::CloseReport,
            crate::commands::ManualOrder,
            crate::commands::DataChanged,
        }
    }
}
