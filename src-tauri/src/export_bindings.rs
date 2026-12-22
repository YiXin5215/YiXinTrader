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
            yixin_risk::limits::RiskLimits,
            yixin_risk::monitor::AlertLevel,
            yixin_risk::monitor::AlertCode,
            yixin_risk::monitor::RiskAlert,
            yixin_risk::monitor::MonitorLimits,
            yixin_risk::monitor::GroupBudget,
            yixin_risk::stats::RiskStats,
            yixin_risk::stats::InstrumentStats,
            yixin_risk::PortfolioVar,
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
            yixin_engine::EquityPoint,
            yixin_engine::DailyEquity,
            yixin_engine::LogEntry,
            yixin_engine::RiskRejectRecord,
            yixin_engine::BacktestResult,
            yixin_engine::IndicatorPoint,
            yixin_engine::FoldResult,
            yixin_engine::Metrics,
            yixin_engine::MonthlyReturn,
            yixin_engine::InstrumentAttribution,
            yixin_engine::live::EquitySample,
            yixin_engine::ProductContribution,
            yixin_engine::CostBreakdown,
            yixin_engine::PositionStopView,
            yixin_engine::LiveSnapshot,
            yixin_engine::PortfolioGreeks,
            yixin_engine::StrategyInstanceView,
            yixin_engine::CancelScope,
            yixin_engine::BatchCancelReport,
            yixin_engine::StopLevels,
            yixin_engine::StopRules,
            yixin_engine::OptResult,
            yixin_engine::ParamGrid,
            yixin_engine::AxisSensitivity,
            yixin_engine::SensitivityPoint,
            yixin_engine::AlgoKind,
            yixin_engine::AlgoRequest,
            yixin_engine::AlgoView,
            yixin_engine::AlgoStatus,
            yixin_engine::BootstrapCI,
            yixin_engine::MonteCarloConfig,
            yixin_engine::MonteCarloStats,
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
            yixin_trader_app::NodeConfig,
            yixin_trader_app::MultiAccountConfig,
            yixin_trader_app::GlobalRiskConfig,
            yixin_trader_app::RiskOverride,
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
            yixin_gateway_ctp::GatewaySessionState,
            yixin_gateway_ctp::ConnEvent,
            yixin_gateway_ctp::GatewayHealth,
            yixin_gateway_ctp::TdSnapshot,
        }

        // src-tauri（15，commands 子模块私有但条目在 commands 根 re-export）
        export_all! { cfg;
            yixin_desktop::commands::base::AppInfo,
            yixin_desktop::commands::base::OptionGreeks,
            yixin_desktop::commands::base::ProductView,
            yixin_desktop::commands::base::MarketBar,
            yixin_desktop::commands::base::MarketView,
            yixin_desktop::commands::base::MarketQuote,
            yixin_desktop::commands::base::MdTick,
            yixin_desktop::commands::base::PriceLevel,
            yixin_desktop::commands::base::MdBar,
            yixin_desktop::commands::base::MdStatus,
            yixin_desktop::commands::base::AccountInfo,
            crate::commands::TradingSnapshot,
            crate::commands::TradingPoll,
            crate::commands::CloseReport,
            crate::commands::ManualOrder,
            yixin_desktop::DataChanged,
        }
    }
}
