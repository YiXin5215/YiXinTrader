//! 套利模块的工厂登记：认领 `spread` / `spread_ols` / `spread_fixed` 三类策略。

use std::collections::HashMap;

use yixin_app::dto::StrategyRef;
use yixin_app::error::{AppError, AppResult};
use yixin_app::modules::{Module, StrategyFactory, StrategyFactoryRegistry};
use yixin_app::paths::AppPaths;
use yixin_app::strategy_params::{over, over_count, over_i64, over_lots, over_min};
use yixin_arbitrage::{
    PriceSpace, SpreadFixedParams, SpreadFixedStrategy, SpreadOlsParams, SpreadOlsStrategy,
    SpreadParams, SpreadStrategy,
};
use yixin_strategy::Strategy;

/// 套利模块。
pub struct ArbitrageModule;

impl Module for ArbitrageModule {
    fn name(&self) -> &'static str {
        "arbitrage"
    }

    fn register(&self, reg: &mut StrategyFactoryRegistry) {
        reg.register(ArbitrageFactory);
    }
}

/// 套利模块的工厂：只认领三条内置价差策略。
struct ArbitrageFactory;

impl StrategyFactory for ArbitrageFactory {
    fn kinds(&self) -> &'static [&'static str] {
        &["spread", "spread_ols", "spread_fixed"]
    }

    fn build(
        &self,
        spec: &StrategyRef,
        _instrument: &str,
        params: &HashMap<String, f64>,
        _paths: &AppPaths,
    ) -> AppResult<Option<Box<dyn Strategy>>> {
        match spec {
            StrategyRef::Spread {
                leg_a,
                leg_b,
                window,
                entry_z,
                exit_z,
                lots,
                price_space,
                stop_z,
                max_hold,
                min_edge,
                max_half_life,
                cooldown,
                repair_bars,
                beta_drift,
                coint_t,
                max_loss,
            } => {
                let strategy = SpreadStrategy::new(SpreadParams {
                    leg_a: leg_a.clone(),
                    leg_b: leg_b.clone(),
                    window: over_count(params, "window", *window),
                    entry_z: over_min(params, "entry_z", *entry_z, f64::EPSILON),
                    exit_z: over_min(params, "exit_z", *exit_z, 0.0),
                    lots: over_lots(params, "lots", *lots),
                    price_space: space_of(price_space.as_deref())?,
                    stop_z: over_min(params, "stop_z", *stop_z, 0.0),
                    max_hold: over_count(params, "max_hold", *max_hold),
                    min_edge: over_min(params, "min_edge", *min_edge, 0.0),
                    max_half_life: over_count(params, "max_half_life", *max_half_life),
                    cooldown: over_count(params, "cooldown", *cooldown),
                    max_lots: over_i64(params, "max_lots", 0),
                    slippage_ticks: over_i64(params, "slippage_ticks", 1),
                    fee_per_lot: over_min(params, "fee_per_lot", 0.0, 0.0),
                    repair_bars: over_count(params, "repair_bars", *repair_bars),
                    beta_drift: over_min(params, "beta_drift", *beta_drift, 0.0),
                    // 协整门禁是负数阈值，不能走 over_min（会把 -2.86 夹成 0）。
                    coint_t: over(params, "coint_t", *coint_t, |v| v <= 0.0),
                    max_loss: over_min(params, "max_loss", *max_loss, 0.0),
                })?;
                Ok(Some(Box::new(strategy)))
            }
            StrategyRef::SpreadOls {
                leg_a,
                leg_b,
                window,
                entry_z,
                exit_z,
                lots,
                max_lots,
                price_space,
                stop_z,
                max_hold,
                min_edge,
                max_half_life,
                cooldown,
                repair_bars,
                beta_drift,
                coint_t,
                max_loss,
                kalman_q,
            } => {
                let strategy = SpreadOlsStrategy::new(SpreadOlsParams {
                    leg_a: leg_a.clone(),
                    leg_b: leg_b.clone(),
                    window: over_count(params, "window", *window),
                    entry_z: over_min(params, "entry_z", *entry_z, f64::EPSILON),
                    exit_z: over_min(params, "exit_z", *exit_z, 0.0),
                    lots: over_lots(params, "lots", *lots),
                    max_lots: over_lots(params, "max_lots", *max_lots),
                    price_space: space_of(price_space.as_deref())?,
                    stop_z: over_min(params, "stop_z", *stop_z, 0.0),
                    max_hold: over_count(params, "max_hold", *max_hold),
                    min_edge: over_min(params, "min_edge", *min_edge, 0.0),
                    max_half_life: over_count(params, "max_half_life", *max_half_life),
                    cooldown: over_count(params, "cooldown", *cooldown),
                    slippage_ticks: over_i64(params, "slippage_ticks", 1),
                    fee_per_lot: over_min(params, "fee_per_lot", 0.0, 0.0),
                    repair_bars: over_count(params, "repair_bars", *repair_bars),
                    beta_drift: over_min(params, "beta_drift", *beta_drift, 0.0),
                    // 协整门禁是负数阈值，不能走 over_min（会把 -2.86 夹成 0）。
                    coint_t: over(params, "coint_t", *coint_t, |v| v <= 0.0),
                    max_loss: over_min(params, "max_loss", *max_loss, 0.0),
                    kalman_q: over_min(params, "kalman_q", *kalman_q, 0.0),
                })?;
                Ok(Some(Box::new(strategy)))
            }
            StrategyRef::SpreadFixed {
                leg_a,
                leg_b,
                entry_spread,
                exit_spread,
                lots,
                hedge_ratio,
                stop_spread,
                max_hold,
                cooldown,
                repair_bars,
                max_loss,
            } => {
                let strategy = SpreadFixedStrategy::new(SpreadFixedParams {
                    leg_a: leg_a.clone(),
                    leg_b: leg_b.clone(),
                    entry_spread: over_min(params, "entry_spread", *entry_spread, f64::EPSILON),
                    exit_spread: over_min(params, "exit_spread", *exit_spread, 0.0),
                    lots: over_lots(params, "lots", *lots),
                    hedge_ratio: over_min(params, "hedge_ratio", *hedge_ratio, f64::EPSILON),
                    stop_spread: over_min(params, "stop_spread", *stop_spread, 0.0),
                    max_hold: over_count(params, "max_hold", *max_hold),
                    cooldown: over_count(params, "cooldown", *cooldown),
                    max_lots: over_i64(params, "max_lots", 0),
                    slippage_ticks: over_i64(params, "slippage_ticks", 1),
                    fee_per_lot: over_min(params, "fee_per_lot", 0.0, 0.0),
                    repair_bars: over_count(params, "repair_bars", *repair_bars),
                    max_loss: over_min(params, "max_loss", *max_loss, 0.0),
                })?;
                Ok(Some(Box::new(strategy)))
            }
            _ => Ok(None),
        }
    }

    fn describe(&self, spec: &StrategyRef) -> Option<String> {
        match spec {
            StrategyRef::Spread { .. } => Some("Spread".into()),
            StrategyRef::SpreadOls { .. } => Some("SpreadOls".into()),
            StrategyRef::SpreadFixed { .. } => Some("SpreadFixed".into()),
            _ => None,
        }
    }
}

/// 价格空间：留空按 `linear`，非法值直接报错而不是悄悄换口径。
fn space_of(raw: Option<&str>) -> AppResult<PriceSpace> {
    raw.unwrap_or("linear")
        .parse::<PriceSpace>()
        .map_err(AppError::Config)
}
