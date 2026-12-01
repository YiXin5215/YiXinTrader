//! 跨品种协整套利：滚动 OLS 对冲比率 + 残差 z-score 均值回归。
//!
//! 与 [`super::spread::SpreadStrategy`]（固定 1:1 手数）的区别：
//! 每根 bar 用历史窗口对 A 对 B 做普通最小二乘回归得到对冲比率
//! `beta = Cov(A,B) / Var(B)`，交易信号基于协整残差
//! `resid = A - beta * B` 的 z-score，而非 A-B 价差本身。
//! 两腿手数由 [`crate::pair::PairCore::hedge_pair`] 求解：B 腿敞口取 A 腿的 β 倍
//! （`q_b ≈ β·q_a`），并按两腿乘数归一，使组合盈亏复现残差的变动而不是反向对冲。
//!
//! 对齐、统计与开平仓决策复用 [`crate::pair`]，与 [`super::spread`] 及套利监控
//! 同一口径；本文件只负责"β 缩放手数"这一处差异。

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use yixin_core::{Bar, OrderType};

use crate::pair::{PairAction, PairCore, PairMode, PriceSpace, apply_risk, close_pair, open_pair};
use crate::spread::{
    check_lots, check_risk, check_thresholds, check_window, decision_vars, parse_legs, risk_of,
    risk_params, stale_vars,
};
use yixin_strategy::StrategyCtx;
use yixin_strategy::{Result, Strategy, StrategyError};

/// 协整套利策略参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpreadOlsParams {
    /// A 腿合约（回归因变量），如 "rb2601"。
    pub leg_a: String,
    /// B 腿合约（回归自变量），如 "hc2601"。
    pub leg_b: String,
    /// 回归与残差统计共用窗口（对齐后的样本数）。
    pub window: usize,
    /// 开仓阈值：|z| >= entry_z 开仓（z = (残差 - 均值) / 样本标准差）。
    pub entry_z: f64,
    /// 平仓阈值：|z| 回落到 exit_z 以内平仓，需小于 entry_z。
    pub exit_z: f64,
    /// B 腿基准手数；A 腿由 β 与乘数比反算（`q_b ≈ β·q_a`）。
    pub lots: i64,
    /// 单腿手数上限，防止 β 异常导致保证金爆炸（两腿同比缩放）。
    pub max_lots: i64,
    /// 价格空间：`Log` 表示对 ln(价格) 回归，两腿量级差异大时更稳。
    #[serde(default)]
    pub price_space: PriceSpace,
    /// 反向止损 |z|：超过即平仓，0 表示关闭。
    #[serde(default)]
    pub stop_z: f64,
    /// 最大持仓 bar 数，0 表示不限制。
    #[serde(default)]
    pub max_hold: usize,
    /// 最小回归空间（残差单位）：|残差 - 均值| 不足则放弃开仓，0 表示不检查。
    #[serde(default)]
    pub min_edge: f64,
    /// 均值回归半衰期上限（bar 数），0 表示不检查。
    #[serde(default)]
    pub max_half_life: usize,
    /// 止损后冷却（bar 数），0 表示不冷却。
    #[serde(default)]
    pub cooldown: usize,
    /// 单边滑点（tick/腿），与手续费一起折算成最小回归空间；0 表示不计入。
    #[serde(default)]
    pub slippage_ticks: i64,
    /// 每手单边手续费（元），0 表示不计入。
    #[serde(default)]
    pub fee_per_lot: f64,
    /// 断腿补单次数（bar），0 表示不补直接强平。
    #[serde(default = "crate::spread::one_bar")]
    pub repair_bars: usize,
    /// 对冲比率相对漂移上限（0.3 = 30%），超过则暂停开新仓；0 表示不检查。
    #[serde(default)]
    pub beta_drift: f64,
    /// 协整门禁：要求残差 ADF t <= 该值才开仓（负数，5% 临界约 -2.86）；0 关闭。
    #[serde(default)]
    pub coint_t: f64,
    /// 单组合最大浮亏（元）：两腿浮动盈亏合计跌破该值立即熔断平仓；0 关闭。
    #[serde(default)]
    pub max_loss: f64,
    /// Kalman 流式 β 的过程噪声（>0 启用）：替代滚动 OLS 逐根更新对冲比率，
    /// 追踪结构性变化更快且不受窗口边界跳变影响；0 表示关闭（默认滚动 OLS）。
    #[serde(default)]
    pub kalman_q: f64,
}

impl Default for SpreadOlsParams {
    fn default() -> Self {
        SpreadOlsParams {
            leg_a: "rb".to_string(),
            leg_b: "hc".to_string(),
            window: 60,
            entry_z: 2.0,
            exit_z: 0.5,
            lots: 1,
            max_lots: 5,
            price_space: PriceSpace::Linear,
            // 默认给硬止损：协整关系断裂时 OLS 残差会持续走扩。
            stop_z: 4.0,
            max_hold: 0,
            min_edge: 0.0,
            max_half_life: 0,
            cooldown: 5,
            slippage_ticks: 1,
            fee_per_lot: 0.0,
            repair_bars: 1,
            beta_drift: 0.0,
            coint_t: 0.0,
            max_loss: 0.0,
            kalman_q: 0.0,
        }
    }
}

pub struct SpreadOlsStrategy {
    core: PairCore,
    window: usize,
    entry_z: f64,
    exit_z: f64,
    lots: i64,
    max_lots: i64,
    kalman_q: f64,
    name: String,
    /// 最近一次评估的运行期变量（实例面板只读展示）。
    vars: Vec<(String, String)>,
}

impl SpreadOlsStrategy {
    pub fn new(params: SpreadOlsParams) -> Result<Self> {
        check_window(params.window)?;
        check_thresholds(params.entry_z, params.exit_z, "z")?;
        check_lots(params.lots)?;
        if params.max_lots < params.lots {
            return Err(StrategyError::InvalidParam(
                "max_lots 不能小于 lots（B 腿手数不受上限压缩）".into(),
            ));
        }
        let risk = risk_of(
            params.stop_z,
            params.max_hold,
            params.min_edge,
            params.max_half_life,
            params.cooldown,
            params.repair_bars,
            params.slippage_ticks,
            params.fee_per_lot,
            params.beta_drift,
            params.coint_t,
            params.max_loss,
        );
        check_risk(&risk, params.entry_z)?;
        if !params.kalman_q.is_finite() || params.kalman_q < 0.0 {
            return Err(StrategyError::InvalidParam(
                "Kalman 过程噪声不能为负（0 = 关闭，走滚动 OLS）".into(),
            ));
        }
        let (leg_a, leg_b) = parse_legs(&params.leg_a, &params.leg_b)?;
        Ok(SpreadOlsStrategy {
            core: PairCore::new(
                leg_a,
                leg_b,
                PairMode::Ols,
                params.price_space,
                Some(params.window),
                risk,
            )
            .with_kalman(params.kalman_q),
            window: params.window,
            entry_z: params.entry_z,
            exit_z: params.exit_z,
            lots: params.lots,
            max_lots: params.max_lots,
            kalman_q: params.kalman_q,
            name: format!("SPREAD_OLS({}/{})", params.leg_a, params.leg_b),
            vars: Vec::new(),
        })
    }

    /// 两腿手数：`q_b ≈ β · q_a`（B 腿敞口是 A 腿的 β 倍），由 [`PairCore::hedge_pair`] 求解。
    ///
    /// β 放在分子是反向对冲：β=2 时持有 2A-1B，方向性敞口差 β² 倍。
    fn hedge(&self, ctx: &StrategyCtx, beta: f64) -> (i64, i64) {
        self.core.hedge_pair(ctx, beta, self.lots, self.max_lots)
    }
}

impl Strategy for SpreadOlsStrategy {
    fn name(&self) -> &str {
        &self.name
    }

    fn on_init(&mut self, ctx: &mut StrategyCtx) -> Result<()> {
        // 套利策略必须两腿都订阅，缺一不可。
        ctx.subscribe(self.core.leg_a.clone());
        ctx.subscribe(self.core.leg_b.clone());
        ctx.log(format!(
            "{} 初始化：{} / {} window={} entry_z={:.1} exit_z={:.1} lots={} max_lots={} 价格空间={:?} kalman_q={}{}",
            self.name,
            self.core.leg_a,
            self.core.leg_b,
            self.window,
            self.entry_z,
            self.exit_z,
            self.lots,
            self.max_lots,
            self.core.space,
            self.kalman_q,
            self.core.risk.describe()
        ));
        Ok(())
    }

    fn on_bar(&mut self, ctx: &mut StrategyCtx, bar: &Bar) -> Result<()> {
        let _ = bar; // 腿信息由对齐序列给出
        let Some(d) = self.core.evaluate(ctx, self.entry_z, self.exit_z) else {
            // 双腿失步时信号不可信，但持仓的止损/超时/裸腿仍必须处理。
            self.vars = stale_vars();
            if let Some(check) = self.core.evaluate_risk(ctx) {
                apply_risk(ctx, &self.core, &check, &self.name, "残差");
            }
            return Ok(());
        };
        self.vars = decision_vars(&d, "残差");
        let (lots_a, lots_b) = self.hedge(ctx, d.beta);
        match d.action {
            PairAction::Idle => {}
            PairAction::Reconcile => {
                ctx.log(format!(
                    "{} 单腿挂起且补单额度已用完：A={} 手、B={} 手，平掉已有腿（{}）",
                    self.name,
                    d.pos_a.net(),
                    d.pos_b.net(),
                    d.diagnose("残差")
                ));
                close_pair(ctx, &self.core.leg_a, &d.pos_a, &self.core.leg_b, &d.pos_b);
            }
            PairAction::Repair {
                missing_a,
                long,
                qty,
            } => {
                let (leg, label) = if missing_a {
                    (&self.core.leg_a, "A")
                } else {
                    (&self.core.leg_b, "B")
                };
                ctx.log(format!(
                    "{} 补腿：{}腿{} {} 手（A={} 手、B={} 手，{}）",
                    self.name,
                    label,
                    if long { "买" } else { "卖" },
                    qty,
                    d.pos_a.net(),
                    d.pos_b.net(),
                    d.diagnose("残差")
                ));
                if long {
                    ctx.buy(leg, qty, OrderType::Market, None);
                } else {
                    ctx.sell(leg, qty, OrderType::Market, None);
                }
            }
            PairAction::Close(reason) => {
                ctx.log(format!(
                    "{} {}：{}，平仓两腿",
                    self.name,
                    reason.label(),
                    d.diagnose("残差")
                ));
                close_pair(ctx, &self.core.leg_a, &d.pos_a, &self.core.leg_b, &d.pos_b);
            }
            PairAction::Open { a_long } => {
                let verb = if a_long { "买A卖B" } else { "卖A买B" };
                ctx.log(format!(
                    "{} |z|={:.2} >= {:.1}，{}：A {} 手 / B {} 手（{}）",
                    self.name,
                    d.signal,
                    self.entry_z,
                    verb,
                    lots_a,
                    lots_b,
                    d.diagnose("残差")
                ));
                open_pair(
                    ctx,
                    &self.core.leg_a,
                    lots_a,
                    &self.core.leg_b,
                    lots_b,
                    a_long,
                );
                // 登记意图：补腿按 β 派生后的实际手数补，避免只补成 1:1。
                self.core.record_open(a_long, lots_a, lots_b);
            }
        }
        Ok(())
    }

    fn on_stop(&mut self, ctx: &mut StrategyCtx) -> Result<()> {
        ctx.log(format!("{} 停止", self.name));
        Ok(())
    }

    fn params(&self) -> HashMap<String, f64> {
        let mut map = HashMap::from([
            ("window".to_string(), self.window as f64),
            ("entry_z".to_string(), self.entry_z),
            ("exit_z".to_string(), self.exit_z),
            ("lots".to_string(), self.lots as f64),
            ("max_lots".to_string(), self.max_lots as f64),
            ("kalman_q".to_string(), self.kalman_q),
        ]);
        map.extend(risk_params(&self.core.risk, "stop_z"));
        map
    }

    fn variables(&self) -> Vec<(String, String)> {
        self.vars.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spread::MAX_WINDOW;

    #[test]
    fn rejects_invalid_params() {
        let p = SpreadOlsParams {
            leg_b: "rb".to_string(), // 与 leg_a 相同
            ..SpreadOlsParams::default()
        };
        assert!(SpreadOlsStrategy::new(p).is_err());

        let p = SpreadOlsParams {
            entry_z: 0.5, // 不大于 exit_z
            ..SpreadOlsParams::default()
        };
        assert!(SpreadOlsStrategy::new(p).is_err());

        let p = SpreadOlsParams {
            lots: 3,
            max_lots: 2, // 上限小于 B 腿手数
            ..SpreadOlsParams::default()
        };
        assert!(SpreadOlsStrategy::new(p).is_err());

        let p = SpreadOlsParams {
            window: MAX_WINDOW + 1,
            ..SpreadOlsParams::default()
        };
        assert!(SpreadOlsStrategy::new(p).is_err());

        let p = SpreadOlsParams {
            stop_z: 1.5, // 小于 entry_z=2.0
            ..SpreadOlsParams::default()
        };
        assert!(SpreadOlsStrategy::new(p).is_err());
    }

    #[test]
    fn builds_with_defaults() {
        let s = SpreadOlsStrategy::new(SpreadOlsParams::default()).unwrap();
        assert_eq!(s.name(), "SPREAD_OLS(rb/hc)");
        assert_eq!(s.params()["max_lots"], 5.0);
        assert_eq!(s.params()["min_edge"], 0.0);
        assert_eq!(s.core.mode, PairMode::Ols);
    }

    #[test]
    fn log_space_is_optional() {
        let s = SpreadOlsStrategy::new(SpreadOlsParams {
            price_space: PriceSpace::Log,
            ..SpreadOlsParams::default()
        })
        .unwrap();
        assert_eq!(s.core.space, PriceSpace::Log);
        assert_eq!(
            SpreadOlsStrategy::new(SpreadOlsParams::default())
                .unwrap()
                .core
                .space,
            PriceSpace::Linear,
            "默认仍是原始价格口径"
        );
    }

    #[test]
    fn hedge_scales_the_leg_that_reproduces_the_spread() {
        // 价差是 A - βB：B 腿敞口必须是 A 腿的 β 倍（q_b = β·q_a）。
        // 旧实现把 β 乘在 A 腿上是反向对冲，β=2 时实际持有 2A-B。
        let s = SpreadOlsStrategy::new(SpreadOlsParams {
            lots: 2,
            max_lots: 10,
            ..SpreadOlsParams::default()
        })
        .unwrap();
        let ctx = StrategyCtx::new(); // 无 spec：乘数按 1 处理，只看 β 方向
        assert_eq!(s.hedge(&ctx, 2.0), (1, 2), "β=2 → 1A:2B");
        assert_eq!(
            s.hedge(&ctx, 0.3),
            (7, 2),
            "β=0.3 → 7A:2B（整数化后比率≈0.29）"
        );
        assert_eq!(s.hedge(&ctx, 9.0), (1, 9), "β=9 → 1A:9B");

        // 上限同时约束两腿：β=9 压到 5 手后仍保持 B 腿更重，不会反转成 5A:1B。
        let capped = SpreadOlsStrategy::new(SpreadOlsParams {
            lots: 2,
            max_lots: 5,
            ..SpreadOlsParams::default()
        })
        .unwrap();
        let (lots_a, lots_b) = capped.hedge(&ctx, 9.0);
        assert!(lots_a <= 5 && lots_b <= 5, "单腿上限两腿都要遵守");
        assert_eq!((lots_a, lots_b), (1, 5));
    }

    #[test]
    fn kalman_q_enables_streaming_beta() {
        let plain = SpreadOlsStrategy::new(SpreadOlsParams::default()).unwrap();
        assert!(!plain.core.kalman_active(), "默认关闭：走滚动 OLS");
        assert_eq!(plain.params()["kalman_q"], 0.0);

        let kalman = SpreadOlsStrategy::new(SpreadOlsParams {
            kalman_q: 0.01,
            ..SpreadOlsParams::default()
        })
        .unwrap();
        assert!(kalman.core.kalman_active(), "q>0 应启用流式 β");
        assert_eq!(kalman.params()["kalman_q"], 0.01);

        let p = SpreadOlsParams {
            kalman_q: -0.1,
            ..SpreadOlsParams::default()
        };
        assert!(SpreadOlsStrategy::new(p).is_err(), "负 q 要拒绝");
    }
}
