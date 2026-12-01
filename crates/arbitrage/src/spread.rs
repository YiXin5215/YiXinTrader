//! 跨品种套利模板，含两种价差口径：
//!
//! - [`SpreadStrategy`]：双腿价差 z-score 均值回归（统计口径，需预热窗口）。
//! - [`SpreadFixedStrategy`]：固定价差阈值回归（绝对口径，无统计窗口），
//!   价差 `A - B` 超过固定阈值开仓、回落到平仓阈值以内平仓。
//!
//! 两腿对齐、滚动统计与开平仓决策统一由 [`crate::pair`] 提供，套利监控
//! （`yixin_app::spread_preview`）走的是同一份实现，不会出现两套口径。
//!
//! 交易逻辑：价差 = A腿 - B腿（可按 `price_space` 切到对数口径）。偏离阈值时
//! 反向开仓（卖高买低），回归后平仓；协整关系疑似断裂时由止损/超时兜底。
//!
//! 多品种回测要点（引擎已支持）：
//! - 回测请求 `instruments` 传两个合约，bar 按时间归并、同一时间戳按合约代码
//!   排序先后回调 `on_bar`，共享同一账户；
//! - 策略在 `on_init` 里订阅两腿，`on_bar` 用 `bar.instrument` 区分腿；
//! - 套利必须"两腿数据都到齐"才算信号：由 [`pair::legs_in_sync`] 把关，
//!   单腿缺数据的 bar 自动跳过。

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use yixin_core::{Bar, InstrumentId, OrderType};

use crate::pair::{
    PairAction, PairCore, PairDecision, PairMode, PairRisk, PriceSpace, apply_risk, close_pair,
    open_pair,
};
use yixin_strategy::{MAX_POINTS, StrategyCtx};
use yixin_strategy::{Result, Strategy, StrategyError};

/// 窗口上限：引擎单合约只保留 [`MAX_POINTS`] 根，再大永远预热不足。
pub(crate) const MAX_WINDOW: usize = MAX_POINTS - 1;

/// 校验两腿合约：不能相同，且都要能解析成合约 ID。
pub(crate) fn parse_legs(leg_a: &str, leg_b: &str) -> Result<(InstrumentId, InstrumentId)> {
    if leg_a == leg_b {
        return Err(StrategyError::InvalidParam("两腿合约不能相同".into()));
    }
    let a = leg_a
        .parse()
        .map_err(|e| StrategyError::InvalidParam(format!("A 腿合约非法: {e}")))?;
    let b = leg_b
        .parse()
        .map_err(|e| StrategyError::InvalidParam(format!("B 腿合约非法: {e}")))?;
    Ok((a, b))
}

pub(crate) fn check_window(window: usize) -> Result<()> {
    if window < 2 {
        return Err(StrategyError::InvalidParam("window 至少为 2".into()));
    }
    if window > MAX_WINDOW {
        return Err(StrategyError::InvalidParam(format!(
            "window 不能超过 {MAX_WINDOW}（行情序列上限 {MAX_POINTS} 根）"
        )));
    }
    Ok(())
}

pub(crate) fn check_lots(lots: i64) -> Result<()> {
    if lots <= 0 {
        return Err(StrategyError::InvalidParam("lots 必须大于 0".into()));
    }
    Ok(())
}

/// 开平仓阈值：`unit` 用于报错文案（"z" 或 "价差"）。
pub(crate) fn check_thresholds(entry: f64, exit: f64, unit: &str) -> Result<()> {
    if !entry.is_finite() || !exit.is_finite() {
        return Err(StrategyError::InvalidParam(format!(
            "{unit} 阈值必须是有限数值"
        )));
    }
    if exit < 0.0 || entry <= exit {
        return Err(StrategyError::InvalidParam(format!(
            "必须满足 0 <= 平仓{unit} < 开仓{unit}"
        )));
    }
    Ok(())
}

/// 风控开关校验：0 表示关闭；止损必须比开仓阈值更宽，否则一开仓就被打掉。
pub(crate) fn check_risk(risk: &PairRisk, entry: f64) -> Result<()> {
    if risk.stop < 0.0 || !risk.stop.is_finite() {
        return Err(StrategyError::InvalidParam("止损阈值不能为负".into()));
    }
    if risk.stop > 0.0 && risk.stop <= entry {
        return Err(StrategyError::InvalidParam(format!(
            "止损阈值 {stop} 必须大于开仓阈值 {entry}，否则开仓即触发",
            stop = risk.stop
        )));
    }
    if risk.min_edge < 0.0 || !risk.min_edge.is_finite() {
        return Err(StrategyError::InvalidParam("最小回归空间不能为负".into()));
    }
    if risk.fee_per_lot < 0.0 || !risk.fee_per_lot.is_finite() {
        return Err(StrategyError::InvalidParam("每手手续费不能为负".into()));
    }
    if risk.slippage_ticks < 0 {
        return Err(StrategyError::InvalidParam("滑点 tick 数不能为负".into()));
    }
    if risk.beta_drift < 0.0 || !risk.beta_drift.is_finite() {
        return Err(StrategyError::InvalidParam("β 漂移上限不能为负".into()));
    }
    if risk.coint_t > 0.0 || !risk.coint_t.is_finite() {
        return Err(StrategyError::InvalidParam(
            "协整门禁应填 0（关闭）或负的 ADF t 值（如 -2.86）".into(),
        ));
    }
    if risk.max_hold == 1 {
        return Err(StrategyError::InvalidParam(
            "max_hold=1 会在建仓当根就超时平仓，请用 0（不限）或 >= 2".into(),
        ));
    }
    if risk.max_loss < 0.0 || !risk.max_loss.is_finite() {
        return Err(StrategyError::InvalidParam("单组合熔断金额不能为负".into()));
    }
    Ok(())
}

/// 组装风控开关。
///
/// 断腿补单默认 1 次：一腿未成交时先按建仓意图补一次，下一根还没补齐就强平。
/// 允许配到 0（不补直接强平）——拒单率高的柜台上，反复追单只是多刷手续费。
#[allow(clippy::too_many_arguments)]
pub(crate) fn risk_of(
    stop: f64,
    max_hold: usize,
    min_edge: f64,
    max_half_life: usize,
    cooldown: usize,
    repair_bars: usize,
    slippage_ticks: i64,
    fee_per_lot: f64,
    beta_drift: f64,
    coint_t: f64,
    max_loss: f64,
) -> PairRisk {
    PairRisk {
        stop,
        max_hold,
        min_edge,
        max_half_life,
        cooldown,
        repair_bars,
        slippage_ticks,
        fee_per_lot,
        beta_drift,
        coint_t,
        max_loss,
    }
}

/// 把风控开关摊平成 `params()` 快照，0（关闭）也要上报，便于扫参结果对齐。
pub(crate) fn risk_params(risk: &PairRisk, stop_key: &str) -> Vec<(String, f64)> {
    vec![
        (stop_key.to_string(), risk.stop),
        ("max_hold".to_string(), risk.max_hold as f64),
        ("min_edge".to_string(), risk.min_edge),
        ("max_half_life".to_string(), risk.max_half_life as f64),
        ("cooldown".to_string(), risk.cooldown as f64),
        ("repair_bars".to_string(), risk.repair_bars as f64),
        ("slippage_ticks".to_string(), risk.slippage_ticks as f64),
        ("fee_per_lot".to_string(), risk.fee_per_lot),
        ("beta_drift".to_string(), risk.beta_drift),
        ("coint_t".to_string(), risk.coint_t),
        ("max_loss".to_string(), risk.max_loss),
    ]
}

/// 价差 z-score 套利参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpreadParams {
    /// A 腿合约（价差低估时买入的一腿），如 "rb2601"。
    pub leg_a: String,
    /// B 腿合约，如 "hc2601"。
    pub leg_b: String,
    /// 价差均值/标准差的回看窗口（对齐后的样本数）。
    pub window: usize,
    /// 开仓阈值：|z| >= entry_z 开仓（z = (价差 - 均值) / 样本标准差）。
    pub entry_z: f64,
    /// 平仓阈值：|z| 回落到 exit_z 以内平仓，需小于 entry_z。
    pub exit_z: f64,
    /// B 腿基准手数；A 腿按两腿乘数归一（`hedge_pair`），名义敞口自动对齐。
    pub lots: i64,
    /// 价格空间：`Linear` 用 A-B，`Log` 用 ln A - ln B（比值口径）。
    #[serde(default)]
    pub price_space: PriceSpace,
    /// 反向止损 |z|：超过即平仓，0 表示关闭。
    #[serde(default)]
    pub stop_z: f64,
    /// 最大持仓 bar 数，0 表示不限制。
    #[serde(default)]
    pub max_hold: usize,
    /// 最小回归空间（价格单位）：|价差 - 均值| 不足则放弃开仓，0 表示不检查。
    #[serde(default)]
    pub min_edge: f64,
    /// 均值回归半衰期上限（bar 数），0 表示不检查。
    #[serde(default)]
    pub max_half_life: usize,
    /// 止损后冷却（bar 数），0 表示不冷却。
    #[serde(default)]
    pub cooldown: usize,
    /// 单腿手数上限：超出时两腿同比缩放，比率尽量保留；0 表示不设上限。
    #[serde(default)]
    pub max_lots: i64,
    /// 单边滑点（tick/腿），与手续费一起折算成最小回归空间；0 表示不计入。
    #[serde(default)]
    pub slippage_ticks: i64,
    /// 每手单边手续费（元），0 表示不计入。
    #[serde(default)]
    pub fee_per_lot: f64,
    /// 断腿补单次数（bar）：一腿未成交时按建仓意图补单的根数，0 表示不补直接强平。
    #[serde(default = "one_bar")]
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
}

/// 补单次数的缺省值：1 根 bar 内补一次，仍是实盘最稳的口径。
pub(crate) fn one_bar() -> usize {
    1
}

/// Diff 口径 B 腿对冲比例的默认值（1 = 经典 A−B）。
pub(crate) fn one_ratio() -> f64 {
    1.0
}

impl Default for SpreadParams {
    fn default() -> Self {
        SpreadParams {
            leg_a: "rb".to_string(),
            leg_b: "hc".to_string(),
            window: 60,
            entry_z: 2.0,
            exit_z: 0.5,
            lots: 1,
            price_space: PriceSpace::Linear,
            // 默认必须有硬止损：均值回归最怕协整断裂，无止损会一路扛单。
            stop_z: 4.0,
            max_hold: 0,
            min_edge: 0.0,
            max_half_life: 0,
            cooldown: 5,
            max_lots: 0,
            slippage_ticks: 1,
            fee_per_lot: 0.0,
            repair_bars: 1,
            beta_drift: 0.0,
            // 协整门禁默认关闭：短窗口下的 ADF 检验不稳定，先让用户按配对显式开启。
            coint_t: 0.0,
            // 组合熔断默认关闭：金额口径与账户规模强相关，回测里按需开启。
            max_loss: 0.0,
        }
    }
}

/// 一次评估的变量快照（实例面板只读展示，按插入顺序渲染）。
pub(crate) fn decision_vars(d: &PairDecision, label: &str) -> Vec<(String, String)> {
    let mut vars = Vec::new();
    if d.mean.is_some() && d.std.is_some() {
        vars.push(("z".to_string(), yixin_strategy::fmt_num(d.signal)));
        vars.push(("σ".to_string(), yixin_strategy::fmt_opt(d.std)));
    }
    vars.push((label.to_string(), yixin_strategy::fmt_num(d.value)));
    vars.push(("β".to_string(), yixin_strategy::fmt_num(d.beta)));
    if let Some(hl) = d.half_life {
        vars.push(("半衰期".to_string(), yixin_strategy::fmt_num(hl)));
    }
    vars.push(("A腿".to_string(), d.pos_a.net().to_string()));
    vars.push(("B腿".to_string(), d.pos_b.net().to_string()));
    if d.bars_held > 0 {
        vars.push(("持仓K线".to_string(), d.bars_held.to_string()));
    }
    if let Some(pnl) = d.pair_pnl {
        vars.push(("组合浮盈".to_string(), format!("{pnl:.0}")));
    }
    vars
}

/// 两腿失步/统计不足时的变量：覆盖上一根的残留值，避免面板误导。
pub(crate) fn stale_vars() -> Vec<(String, String)> {
    vec![("状态".to_string(), "两腿数据未对齐".to_string())]
}

pub struct SpreadStrategy {
    core: PairCore,
    window: usize,
    entry_z: f64,
    exit_z: f64,
    lots: i64,
    max_lots: i64,
    name: String,
    /// 最近一次评估的运行期变量（实例面板只读展示）。
    vars: Vec<(String, String)>,
}

impl SpreadStrategy {
    pub fn new(params: SpreadParams) -> Result<Self> {
        check_window(params.window)?;
        check_thresholds(params.entry_z, params.exit_z, "z")?;
        check_lots(params.lots)?;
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
        let (leg_a, leg_b) = parse_legs(&params.leg_a, &params.leg_b)?;
        Ok(SpreadStrategy {
            core: PairCore::new(
                leg_a,
                leg_b,
                PairMode::Diff,
                params.price_space,
                Some(params.window),
                risk,
            ),
            window: params.window,
            entry_z: params.entry_z,
            exit_z: params.exit_z,
            lots: params.lots,
            max_lots: params.max_lots,
            name: format!("SPREAD({}/{})", params.leg_a, params.leg_b),
            vars: Vec::new(),
        })
    }
}

impl Strategy for SpreadStrategy {
    fn name(&self) -> &str {
        &self.name
    }

    fn on_init(&mut self, ctx: &mut StrategyCtx) -> Result<()> {
        // 套利策略必须两腿都订阅，缺一不可。
        ctx.subscribe(self.core.leg_a.clone());
        ctx.subscribe(self.core.leg_b.clone());
        ctx.log(format!(
            "{} 初始化：{} / {} window={} entry_z={:.1} exit_z={:.1} lots={} 价格空间={:?}{}",
            self.name,
            self.core.leg_a,
            self.core.leg_b,
            self.window,
            self.entry_z,
            self.exit_z,
            self.lots,
            self.core.space,
            self.core.risk.describe()
        ));
        Ok(())
    }

    fn on_bar(&mut self, ctx: &mut StrategyCtx, bar: &Bar) -> Result<()> {
        let _ = bar; // 腿信息由对齐序列给出，bar 参数仅用于区分触发腿
        let Some(d) = self.core.evaluate(ctx, self.entry_z, self.exit_z) else {
            // 两腿失步或统计量无定义：信号不评估，但持仓止损/超时不能跟着停。
            self.vars = stale_vars();
            if let Some(check) = self.core.evaluate_risk(ctx) {
                apply_risk(ctx, &self.core, &check, &self.name, "价差");
            }
            return Ok(());
        };
        self.vars = decision_vars(&d, "价差");
        match d.action {
            PairAction::Idle => {}
            // 一腿成交一腿失败（或平一腿剩一腿）时留下的是方向性裸敞口，
            // 与价差信号无关，必须先抹平再谈回归。
            PairAction::Reconcile => {
                ctx.log(format!(
                    "{} 单腿挂起且补单额度已用完：A={} 手、B={} 手，平掉已有腿（{}）",
                    self.name,
                    d.pos_a.net(),
                    d.pos_b.net(),
                    d.diagnose("价差")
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
                    d.diagnose("价差")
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
                    d.diagnose("价差")
                ));
                close_pair(ctx, &self.core.leg_a, &d.pos_a, &self.core.leg_b, &d.pos_b);
            }
            PairAction::Open { a_long } => {
                let verb = if a_long { "买A卖B" } else { "卖A买B" };
                // 固定 1:1 价差：两腿按乘数归一，名义敞口对齐（β 固定为 1）。
                let (lots_a, lots_b) = self.core.hedge_pair(ctx, 1.0, self.lots, self.max_lots);
                ctx.log(format!(
                    "{} |z|={:.2} >= {:.1}，{}：A {lots_a} 手 / B {lots_b} 手（{}）",
                    self.name,
                    d.signal,
                    self.entry_z,
                    verb,
                    d.diagnose("价差")
                ));
                open_pair(
                    ctx,
                    &self.core.leg_a,
                    lots_a,
                    &self.core.leg_b,
                    lots_b,
                    a_long,
                );
                // 登记意图：一腿被拒时下一根可以按原方向补回来。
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
        ]);
        map.extend(risk_params(&self.core.risk, "stop_z"));
        map
    }

    fn variables(&self) -> Vec<(String, String)> {
        self.vars.clone()
    }
}

/// 固定价差套利参数：阈值直接用价格单位，不依赖统计窗口。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpreadFixedParams {
    /// A 腿合约（价差被减项），如 "rb2601"。
    pub leg_a: String,
    /// B 腿合约，如 "hc2601"。
    pub leg_b: String,
    /// 开仓阈值：价差 >= entry_spread 卖A买B，<= -entry_spread 买A卖B。
    pub entry_spread: f64,
    /// 平仓阈值：|价差| 回落到 exit_spread 以内平仓，需小于 entry_spread。
    pub exit_spread: f64,
    /// 手数基准（B 腿口径）：A 腿按对冲比例与乘数归一（`hedge_pair`）。
    pub lots: i64,
    /// B 腿对冲比例：价差 = A − 比例×B。1 即经典 1:1；填 1.5 表示 B 腿
    /// 名义敞口是 A 腿的 1.5 倍（线性回归得到的对冲系数）。
    #[serde(default = "one_ratio")]
    pub hedge_ratio: f64,
    /// 反向止损（价格单位）：|价差| 达到该值说明价差没有回归而是走扩，立即平仓。
    /// 0 表示关闭。
    #[serde(default)]
    pub stop_spread: f64,
    /// 最大持仓 bar 数，0 表示不限制。
    #[serde(default)]
    pub max_hold: usize,
    /// 止损后冷却（bar 数），0 表示不冷却。
    #[serde(default)]
    pub cooldown: usize,
    /// 单腿手数上限：超出时两腿同比缩放，比率尽量保留；0 表示不设上限。
    #[serde(default)]
    pub max_lots: i64,
    /// 单边滑点（tick/腿），0 表示不计入最小回归空间。
    #[serde(default)]
    pub slippage_ticks: i64,
    /// 每手单边手续费（元），0 表示不计入。
    #[serde(default)]
    pub fee_per_lot: f64,
    /// 断腿补单次数（bar），0 表示不补直接强平。
    #[serde(default = "one_bar")]
    pub repair_bars: usize,
    /// 单组合最大浮亏（元）：两腿浮动盈亏合计跌破该值立即熔断平仓；0 关闭。
    #[serde(default)]
    pub max_loss: f64,
}

impl Default for SpreadFixedParams {
    fn default() -> Self {
        SpreadFixedParams {
            leg_a: "rb".to_string(),
            leg_b: "hc".to_string(),
            entry_spread: 100.0,
            exit_spread: 20.0,
            lots: 1,
            hedge_ratio: 1.0,
            // 默认给 2 倍开仓阈值作硬止损，避免价差走扩时无限扛单。
            stop_spread: 200.0,
            max_hold: 0,
            cooldown: 5,
            max_lots: 0,
            slippage_ticks: 1,
            fee_per_lot: 0.0,
            repair_bars: 1,
            max_loss: 0.0,
        }
    }
}

pub struct SpreadFixedStrategy {
    core: PairCore,
    entry_spread: f64,
    exit_spread: f64,
    lots: i64,
    max_lots: i64,
    ratio: f64,
    name: String,
    /// 最近一次评估的运行期变量（实例面板只读展示）。
    vars: Vec<(String, String)>,
}

impl SpreadFixedStrategy {
    pub fn new(params: SpreadFixedParams) -> Result<Self> {
        check_thresholds(params.entry_spread, params.exit_spread, "价差")?;
        check_lots(params.lots)?;
        if !params.hedge_ratio.is_finite() || params.hedge_ratio <= 0.0 {
            return Err(StrategyError::InvalidParam(
                "对冲比例必须是正数（价差 = A − 比例×B）".into(),
            ));
        }
        // 固定阈值模式没有统计窗口，回归空间与半衰期/β 漂移三项无从判断，保持关闭。
        let risk = risk_of(
            params.stop_spread,
            params.max_hold,
            0.0,
            0,
            params.cooldown,
            params.repair_bars,
            params.slippage_ticks,
            params.fee_per_lot,
            0.0,
            0.0,
            params.max_loss,
        );
        check_risk(&risk, params.entry_spread)?;
        let (leg_a, leg_b) = parse_legs(&params.leg_a, &params.leg_b)?;
        Ok(SpreadFixedStrategy {
            core: PairCore::new(leg_a, leg_b, PairMode::Diff, PriceSpace::Linear, None, risk)
                .with_b_weight(params.hedge_ratio),
            entry_spread: params.entry_spread,
            exit_spread: params.exit_spread,
            lots: params.lots,
            max_lots: params.max_lots,
            ratio: params.hedge_ratio,
            name: format!("SPREAD_FIXED({}/{})", params.leg_a, params.leg_b),
            vars: Vec::new(),
        })
    }
}

impl Strategy for SpreadFixedStrategy {
    fn name(&self) -> &str {
        &self.name
    }

    fn on_init(&mut self, ctx: &mut StrategyCtx) -> Result<()> {
        ctx.subscribe(self.core.leg_a.clone());
        ctx.subscribe(self.core.leg_b.clone());
        ctx.log(format!(
            "{} 初始化：{} / {} entry_spread={:.1} exit_spread={:.1} lots={} ratio={:.2}{}",
            self.name,
            self.core.leg_a,
            self.core.leg_b,
            self.entry_spread,
            self.exit_spread,
            self.lots,
            self.ratio,
            self.core.risk.describe()
        ));
        Ok(())
    }

    fn on_bar(&mut self, ctx: &mut StrategyCtx, bar: &Bar) -> Result<()> {
        let _ = bar;
        let Some(d) = self.core.evaluate(ctx, self.entry_spread, self.exit_spread) else {
            // 失步/统计不可用时仍要跑持仓风控，否则止损与超时会一起失效。
            self.vars = stale_vars();
            if let Some(check) = self.core.evaluate_risk(ctx) {
                apply_risk(ctx, &self.core, &check, &self.name, "价差");
            }
            return Ok(());
        };
        self.vars = decision_vars(&d, "价差");
        // 价差已是"实际价格"口径：SeriesPoint.close 按各腿 tick 换算过。
        match d.action {
            PairAction::Idle => {}
            PairAction::Reconcile => {
                ctx.log(format!(
                    "{} 单腿挂起且补单额度已用完：A={} 手、B={} 手，平掉已有腿（价差={:.2}）",
                    self.name,
                    d.pos_a.net(),
                    d.pos_b.net(),
                    d.value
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
                    "{} 补腿：{}腿{} {} 手（A={} 手、B={} 手，价差={:.2}）",
                    self.name,
                    label,
                    if long { "买" } else { "卖" },
                    qty,
                    d.pos_a.net(),
                    d.pos_b.net(),
                    d.value
                ));
                if long {
                    ctx.buy(leg, qty, OrderType::Market, None);
                } else {
                    ctx.sell(leg, qty, OrderType::Market, None);
                }
            }
            PairAction::Close(reason) => {
                ctx.log(format!(
                    "{} {}：价差 {:.2}，平仓两腿",
                    self.name,
                    reason.label(),
                    d.value
                ));
                close_pair(ctx, &self.core.leg_a, &d.pos_a, &self.core.leg_b, &d.pos_b);
            }
            PairAction::Open { a_long } => {
                let verb = if a_long { "买A卖B" } else { "卖A买B" };
                // 价差 = A − ratio·B：B 腿名义敞口是 A 腿的 ratio 倍（乘数归一后）。
                let (lots_a, lots_b) =
                    self.core
                        .hedge_pair(ctx, self.ratio, self.lots, self.max_lots);
                ctx.log(format!(
                    "{} 价差 {:+.2} 越过 ±{:.1}，{}：A {lots_a} 手 / B {lots_b} 手",
                    self.name, d.value, self.entry_spread, verb
                ));
                open_pair(
                    ctx,
                    &self.core.leg_a,
                    lots_a,
                    &self.core.leg_b,
                    lots_b,
                    a_long,
                );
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
            ("entry_spread".to_string(), self.entry_spread),
            ("exit_spread".to_string(), self.exit_spread),
            ("lots".to_string(), self.lots as f64),
            ("hedge_ratio".to_string(), self.ratio),
            ("max_lots".to_string(), self.max_lots as f64),
        ]);
        map.extend(risk_params(&self.core.risk, "stop_spread"));
        map
    }

    fn variables(&self) -> Vec<(String, String)> {
        self.vars.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use yixin_core::{Account, Direction, Money, Offset, Position, Price, Side};

    fn day() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 13).unwrap()
    }

    fn bar(id: &InstrumentId, minute: u32, close: i64) -> Bar {
        let px = Price(close);
        Bar::new(
            id.clone(),
            day(),
            day().and_hms_opt(9, 0, 0).unwrap() + chrono::Duration::minutes(minute as i64),
            px,
            px,
            px,
            px,
            1,
            1,
        )
    }

    #[test]
    fn orphan_leg_is_reconciled_before_a_new_signal() {
        // 一腿成交、另一腿被拒时留下的是方向性裸敞口：先抹平，再谈回归。
        let rb: InstrumentId = "SHFE.rb".parse().unwrap();
        let hc: InstrumentId = "SHFE.hc".parse().unwrap();
        let mut s = SpreadStrategy::new(SpreadParams {
            window: 4,
            entry_z: 1.0,
            exit_z: 0.5,
            ..SpreadParams::default()
        })
        .unwrap();

        let mut ctx = StrategyCtx::new();
        let mut positions = Vec::new();
        for m in 0..4u32 {
            let a = if m % 2 == 0 { 3000 } else { 3010 };
            ctx.begin_bar(&bar(&rb, m, a), &positions, Account::new(Money::ZERO));
            ctx.begin_bar(&bar(&hc, m, 3000), &positions, Account::new(Money::ZERO));
        }
        // 最后一根：价差拉到 200，本应开仓；此时 A 腿带着 2 手多仓。
        let mut orphan = Position::new(rb.clone(), Side::Long);
        orphan.today_qty = 2;
        positions.push(orphan);
        ctx.begin_bar(&bar(&rb, 4, 3200), &positions, Account::new(Money::ZERO));
        ctx.begin_bar(&bar(&hc, 4, 3000), &positions, Account::new(Money::ZERO));
        ctx.drain_orders(); // 清掉灌数据期间的残留

        s.on_bar(&mut ctx, &bar(&rb, 4, 3200)).unwrap();
        let orders = ctx.drain_orders();
        assert_eq!(orders.len(), 1, "只应平掉挂起的 A 腿，实际 {orders:?}");
        assert_eq!(orders[0].instrument, rb);
        assert_eq!(orders[0].direction, Direction::Sell);
        assert_eq!(orders[0].offset, Offset::Close);
        assert_eq!(orders[0].qty, 2, "按实际持仓手数平仓");
        assert!(
            ctx.take_logs().iter().any(|l| l.contains("单腿挂起")),
            "应记录裸腿修复原因"
        );

        // 两腿都平掉后，同一份行情就恢复正常开仓判定。
        ctx.begin_bar(&bar(&rb, 5, 3200), &[], Account::new(Money::ZERO));
        ctx.begin_bar(&bar(&hc, 5, 3000), &[], Account::new(Money::ZERO));
        s.on_bar(&mut ctx, &bar(&rb, 5, 3200)).unwrap();
        let orders = ctx.drain_orders();
        assert_eq!(orders.len(), 2, "z 超阈值应两腿同时开仓，实际 {orders:?}");
        assert!(orders.iter().all(|o| o.offset == Offset::Open));
    }

    #[test]
    fn rejects_invalid_params() {
        let p = SpreadParams {
            leg_b: "rb".to_string(), // 与 leg_a 相同
            ..SpreadParams::default()
        };
        assert!(SpreadStrategy::new(p).is_err());

        let p = SpreadParams {
            entry_z: 0.5, // 不大于 exit_z
            ..SpreadParams::default()
        };
        assert!(SpreadStrategy::new(p).is_err());

        let p = SpreadParams {
            window: MAX_WINDOW + 1,
            ..SpreadParams::default()
        };
        assert!(SpreadStrategy::new(p).is_err(), "窗口超过序列上限要拒绝");

        let p = SpreadParams {
            stop_z: 1.0, // 小于 entry_z=2.0，开仓即触发
            ..SpreadParams::default()
        };
        assert!(SpreadStrategy::new(p).is_err());

        let p = SpreadParams {
            max_hold: 1,
            ..SpreadParams::default()
        };
        assert!(SpreadStrategy::new(p).is_err());
    }

    #[test]
    fn builds_with_defaults() {
        let s = SpreadStrategy::new(SpreadParams::default()).unwrap();
        assert_eq!(s.name(), "SPREAD(rb/hc)");
        assert_eq!(s.params()["entry_z"], 2.0);
        // 默认必须带硬止损与成本口径，且要在参数快照里看得见。
        assert_eq!(s.params()["stop_z"], 4.0);
        assert_eq!(s.params()["cooldown"], 5.0);
        assert_eq!(s.params()["slippage_ticks"], 1.0);
        assert_eq!(s.params()["max_half_life"], 0.0);
        assert_eq!(s.core.window, Some(60));
    }

    #[test]
    fn fixed_rejects_invalid_params() {
        let p = SpreadFixedParams {
            leg_b: "rb".to_string(),
            ..SpreadFixedParams::default()
        };
        assert!(SpreadFixedStrategy::new(p).is_err());

        let p = SpreadFixedParams {
            exit_spread: 150.0, // 大于 entry
            ..SpreadFixedParams::default()
        };
        assert!(SpreadFixedStrategy::new(p).is_err());

        let p = SpreadFixedParams {
            lots: 0,
            ..SpreadFixedParams::default()
        };
        assert!(SpreadFixedStrategy::new(p).is_err());

        let p = SpreadFixedParams {
            stop_spread: 80.0, // 小于 entry_spread=100
            ..SpreadFixedParams::default()
        };
        assert!(SpreadFixedStrategy::new(p).is_err());
    }

    #[test]
    fn fixed_builds_with_defaults() {
        let s = SpreadFixedStrategy::new(SpreadFixedParams {
            leg_a: "rb".into(),
            leg_b: "hc".into(),
            entry_spread: 100.0,
            exit_spread: 20.0,
            lots: 2,
            hedge_ratio: 1.0,
            stop_spread: 300.0,
            max_hold: 0,
            cooldown: 0,
            max_lots: 0,
            slippage_ticks: 0,
            fee_per_lot: 0.0,
            repair_bars: 0,
            max_loss: 0.0,
        })
        .unwrap();
        assert_eq!(s.name(), "SPREAD_FIXED(rb/hc)");
        assert_eq!(s.params()["entry_spread"], 100.0);
        assert_eq!(s.params()["lots"], 2.0);
        assert_eq!(s.params()["hedge_ratio"], 1.0);
        assert_eq!(s.params()["stop_spread"], 300.0);
        assert_eq!(s.core.window, None, "固定阈值模式不依赖统计窗口");
    }

    #[test]
    fn fixed_ratio_hedges_and_specs() {
        // 价差 = A − 1.5B：4560−1.5×3000=60 不开仓；拉到 4700（价差 200）触发
        // 卖A买B；无规格时乘数归一退回 1，B 腿手数 = round(1.5×1) = 2。
        let rb: InstrumentId = "SHFE.rb".parse().unwrap();
        let hc: InstrumentId = "SHFE.hc".parse().unwrap();
        let mut s = SpreadFixedStrategy::new(SpreadFixedParams {
            leg_a: "rb".into(),
            leg_b: "hc".into(),
            entry_spread: 100.0,
            exit_spread: 20.0,
            lots: 1,
            hedge_ratio: 1.5,
            stop_spread: 0.0,
            max_hold: 0,
            cooldown: 0,
            max_lots: 0,
            slippage_ticks: 0,
            fee_per_lot: 0.0,
            repair_bars: 0,
            max_loss: 0.0,
        })
        .unwrap();
        assert_eq!(s.params()["hedge_ratio"], 1.5);

        let p = SpreadFixedParams {
            hedge_ratio: 0.0,
            ..SpreadFixedParams::default()
        };
        assert!(SpreadFixedStrategy::new(p).is_err(), "非正比例要拒绝");

        let mut ctx = StrategyCtx::new();
        let positions: Vec<Position> = Vec::new();
        ctx.begin_bar(&bar(&rb, 0, 4560), &positions, Account::new(Money::ZERO));
        ctx.begin_bar(&bar(&hc, 0, 3000), &positions, Account::new(Money::ZERO));
        s.on_bar(&mut ctx, &bar(&rb, 0, 4560)).unwrap();
        assert!(ctx.drain_orders().is_empty(), "价差 60 未达阈值不应开仓");

        ctx.begin_bar(&bar(&rb, 1, 4700), &positions, Account::new(Money::ZERO));
        ctx.begin_bar(&bar(&hc, 1, 3000), &positions, Account::new(Money::ZERO));
        s.on_bar(&mut ctx, &bar(&rb, 1, 4700)).unwrap();
        let orders = ctx.drain_orders();
        assert_eq!(orders.len(), 2, "价差 200 越过阈值应两腿开仓");
        let sell_a = orders.iter().find(|o| o.instrument == rb).unwrap();
        let buy_b = orders.iter().find(|o| o.instrument == hc).unwrap();
        assert_eq!(sell_a.direction, Direction::Sell);
        assert_eq!(sell_a.qty, 1, "A 腿基准 1 手");
        assert_eq!(buy_b.direction, Direction::Buy);
        assert_eq!(buy_b.qty, 2, "B 腿手数 = round(1.5×1) = 2");
    }
}
