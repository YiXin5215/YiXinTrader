//! 配对交易的公共内核：两腿对齐、价差统计与开平仓决策。
//!
//! 内置的三条套利策略（`spread` / `spread_ols` / `spread_fixed`）与套利监控
//! （`yixin_app` 的 `spread_preview`）都走本模块，避免"回测算一套口径、监控画
//! 另一套口径"的静默漂移：同一份数据在两边算出的价差、均值、标准差和 z 必须一致。
//!
//! 三条策略的差异只留在信号单位（z 或绝对价差）、手数缩放与日志文案上，
//! 决策顺序统一由 [`pair_action`] 给出。

use std::cmp::Ordering;
use std::str::FromStr;

use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use yixin_core::{InstrumentId, OrderType};

use yixin_strategy::{MAX_POINTS, PositionView, SeriesPoint, StrategyCtx};

/// 方差为零的判定阈值：价差/残差恒定说明数据异常或合约已死。
const EPS: f64 = 1e-12;

/* ------------------------------ 价格与口径 ------------------------------ */

/// 价差所在的价格空间。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PriceSpace {
    /// 原始收盘价：价差 = A - B。
    #[default]
    Linear,
    /// 对数价：价差 = ln A - ln B，即"比值"口径。
    ///
    /// 两腿价格量级不同（如螺纹 vs 热卷 vs 股指期货）时，比值价差的均值
    /// 比绝对价差更稳定，回归参数也更少随指数点位漂移。
    Log,
}

impl PriceSpace {
    /// 序列化/展示用的稳定名称。
    pub fn as_str(self) -> &'static str {
        match self {
            PriceSpace::Linear => "linear",
            PriceSpace::Log => "log",
        }
    }

    /// 换算单个价格；对数空间遇到非正价格返回 None（数据异常，该样本作废）。
    fn apply(self, v: f64) -> Option<f64> {
        match self {
            PriceSpace::Linear => Some(v),
            PriceSpace::Log if v > 0.0 => Some(v.ln()),
            PriceSpace::Log => None,
        }
    }
}

impl FromStr for PriceSpace {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "linear" | "price" => Ok(PriceSpace::Linear),
            "log" | "ln" | "ratio" => Ok(PriceSpace::Log),
            other => Err(format!("价格空间只支持 linear / log，收到 {other}")),
        }
    }
}

/// 价差口径。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairMode {
    /// 价差 = A - B，固定 1:1 对冲。
    #[default]
    Diff,
    /// 残差 = A - β·B，β 由窗口内 OLS 滚动估计。
    Ols,
}

/* ------------------------------ 两腿对齐 ------------------------------ */

/// 对齐输入的统一点位口径：策略用 [`SeriesPoint`]，监控用 `(dt, 收盘价)`。
pub trait LegPoint {
    fn dt(&self) -> NaiveDateTime;
    fn close(&self) -> f64;
}

impl LegPoint for SeriesPoint {
    fn dt(&self) -> NaiveDateTime {
        self.dt
    }

    fn close(&self) -> f64 {
        self.close
    }
}

impl LegPoint for (NaiveDateTime, f64) {
    fn dt(&self) -> NaiveDateTime {
        self.0
    }

    fn close(&self) -> f64 {
        self.1
    }
}

/// 按时间戳归并两条正序序列，产出正序 `(dt, A, B)`；任一腿有缺口都不会错位。
///
/// 对数口径下非正价格的样本直接跳过（`ln` 无定义），而不是配到隔壁时间戳上。
pub fn align_points<T: LegPoint>(
    a: &[T],
    b: &[T],
    space: PriceSpace,
) -> Vec<(NaiveDateTime, f64, f64)> {
    let mut out = Vec::with_capacity(a.len().min(b.len()));
    let (mut i, mut j) = (0usize, 0usize);
    while i < a.len() && j < b.len() {
        match a[i].dt().cmp(&b[j].dt()) {
            Ordering::Equal => {
                if let (Some(x), Some(y)) = (space.apply(a[i].close()), space.apply(b[j].close())) {
                    out.push((a[i].dt(), x, y));
                }
                i += 1;
                j += 1;
            }
            Ordering::Less => i += 1,
            Ordering::Greater => j += 1,
        }
    }
    out
}

/// 从两腿序列尾部按时间戳对齐出 (A, B) 价格对，**最新在前**。
///
/// 直接 zip 两条序列在"某腿缺 bar"时会错位对齐，必须按 `dt` 归并。
/// 每腿一次 [`StrategyCtx::bar_series`] 批量取数（各加锁一次）；只有对齐样本
/// 不够且更早仍有数据时才翻倍重取，无缺口的常见路径就是两次加锁。
pub fn aligned_pairs(
    ctx: &StrategyCtx,
    leg_a: &InstrumentId,
    leg_b: &InstrumentId,
    space: PriceSpace,
    max_pairs: usize,
) -> Vec<(f64, f64)> {
    if max_pairs == 0 {
        return Vec::new();
    }
    let mut want = max_pairs;
    loop {
        let a = ctx.bar_series(leg_a, want);
        let b = ctx.bar_series(leg_b, want);
        let pairs = take_latest(&align_points(&a, &b, space), max_pairs);
        // 任一腿已取到序列头，再往更早也凑不出新的对齐样本。
        let exhausted = a.len() < want || b.len() < want || want >= MAX_POINTS;
        if pairs.len() >= max_pairs || exhausted {
            return pairs;
        }
        want = (want * 2).min(MAX_POINTS);
    }
}

/// 取最近 `max_pairs` 个对齐样本并转成最新在前的价格对。
fn take_latest(merged: &[(NaiveDateTime, f64, f64)], max_pairs: usize) -> Vec<(f64, f64)> {
    merged
        .iter()
        .rev()
        .take(max_pairs)
        .map(|(_, a, b)| (*a, *b))
        .collect()
}

/// 套利同步闸门：两腿最新 bar 时间戳一致才允许评估。
///
/// 引擎把同一时间戳的两根 bar 分两次回调（按合约代码排序），先到的那次
/// 另一腿还停在上一时间戳，此时算信号会拿新腿的价格配旧腿的价格。
pub fn legs_in_sync(ctx: &StrategyCtx, leg_a: &InstrumentId, leg_b: &InstrumentId) -> bool {
    match (ctx.bar_at(leg_a, 0), ctx.bar_at(leg_b, 0)) {
        (Some(a), Some(b)) => a.dt == b.dt,
        _ => false,
    }
}

/* ------------------------------ 统计 ------------------------------ */

/// 一根 bar 上的价差统计口径。
#[derive(Debug, Clone, Copy)]
pub struct PairStats {
    /// 当前样本的价差（Diff）或残差（Ols），单位同 [`PairStats::space`] 的价格口径。
    pub value: f64,
    /// 历史窗口均值（不含当前样本，避免自污染）。
    pub mean: f64,
    /// 历史窗口样本标准差，分母 n-1。
    pub std: f64,
    /// 当前样本的 z-score；窗口标准差为 0 时无定义，为 None。
    pub z: Option<f64>,
    /// 对冲比率；Diff 口径固定 1。
    pub beta: f64,
    /// 均值回归半衰期（bar 数），无法估计时为 None。
    pub half_life: Option<f64>,
    /// 残差单位根检验（ADF）的 t 值：越负越像均值回归。
    ///
    /// 参考临界值（含常数项、无滞后）：5% ≈ -2.86，1% ≈ -3.43。
    /// 协整关系断裂时该值会向 0 靠拢，可作为"开仓门禁"而不是只靠止损事后发现。
    pub coint_t: Option<f64>,
}

/// 普通 OLS 斜率：拟合 `a = h·b + e`，返回 h = Cov(a,b) / Var(b)。
///
/// 长度不一致、样本不足或 b 在窗口内无波动时返回 None（无法估计对冲比率）。
pub fn ols_beta(a: &[f64], b: &[f64]) -> Option<f64> {
    if a.len() != b.len() || a.len() < 2 {
        return None;
    }
    let n = a.len() as f64;
    let (mut sa, mut sb) = (0.0, 0.0);
    for i in 0..a.len() {
        sa += a[i];
        sb += b[i];
    }
    let (ma, mb) = (sa / n, sb / n);
    let (mut cov, mut var) = (0.0, 0.0);
    for i in 0..a.len() {
        let (da, db) = (a[i] - ma, b[i] - mb);
        cov += da * db;
        var += db * db;
    }
    beta_from_moments(cov / n, var / n)
}

fn beta_from_moments(cov: f64, var_b: f64) -> Option<f64> {
    if var_b < EPS || !cov.is_finite() {
        return None;
    }
    let beta = cov / var_b;
    beta.is_finite().then_some(beta)
}

/// 标量 Kalman 滤波的对冲比率流式估计器。
///
/// 状态即 β 本身（随机游走），观测方程 `a = β·b + ε`；过程噪声 q 控制 β 的
/// 追踪速度，观测噪声 r 用新息平方的 EMA 自适应——波动放大时自动放宽信任，
/// 避免单根异常把 β 拉飞；数值发散时整体重置回先验。
#[derive(Debug, Clone)]
pub struct KalmanBeta {
    beta: f64,
    /// 估计方差。
    p: f64,
    /// 过程噪声（q>0 生效，越大追踪越快）。
    q: f64,
    /// 观测噪声（新息平方的 EMA，自适应）。
    r: f64,
}

impl KalmanBeta {
    pub fn new(q: f64) -> Self {
        KalmanBeta {
            beta: 1.0,
            p: 1.0,
            q: if q.is_finite() && q > 0.0 { q } else { EPS },
            r: 1.0,
        }
    }

    pub fn beta(&self) -> f64 {
        self.beta
    }

    /// 喂入一对最新值 (A, B) 更新 β。B 无效或接近 0 的样本直接跳过。
    pub fn update(&mut self, a: f64, b: f64) {
        if !a.is_finite() || !b.is_finite() || b.abs() < EPS {
            return;
        }
        let p_pred = self.p + self.q;
        let denom = b * b * p_pred + self.r;
        if !denom.is_finite() || denom <= EPS {
            return;
        }
        let gain = b * p_pred / denom;
        let innov = a - self.beta * b;
        self.beta += gain * innov;
        self.p = (1.0 - gain * b) * p_pred;
        self.r = 0.9 * self.r + 0.1 * (innov * innov).max(EPS);
        if !self.beta.is_finite() || !self.p.is_finite() || self.p < 0.0 {
            *self = KalmanBeta::new(self.q);
        }
    }
}

/// 用 `pairs[0]` 作当前样本、`pairs[1..=window]` 作历史窗口估计价差统计。
///
/// 返回 None 的情形：预热不足、β 不可用（B 无波动）或 β 非正
/// （相关性翻转，残差不具对冲意义，按 OLS 口径应观望）。
pub fn pair_stats(pairs: &[(f64, f64)], mode: PairMode, window: usize) -> Option<PairStats> {
    pair_stats_with_beta(pairs, mode, window, None)
}

/// [`pair_stats`] 的 β 覆盖入口：`beta_override` 优先于模式自带的估计
/// （Diff 口径 1 / OLS 口径滚动回归）。Kalman 流式 β 与自定义对冲比例
/// 都从这里接入，策略/监控/回测共用同一口径；覆盖值非法时返回 None。
pub fn pair_stats_with_beta(
    pairs: &[(f64, f64)],
    mode: PairMode,
    window: usize,
    beta_override: Option<f64>,
) -> Option<PairStats> {
    if window < 2 || pairs.len() < window + 1 {
        return None;
    }
    let hist = &pairs[1..=window];
    let n = window as f64;

    // 两趟法：先均值、再中心二阶矩。不用"平方和减均值平方"，因为期货价格在
    // 3000 量级上二阶矩与均值平方几乎抵消，单趟法会吃掉有效位。
    let (mut sa, mut sb) = (0.0, 0.0);
    for (a, b) in hist {
        sa += a;
        sb += b;
    }
    let (ma, mb) = (sa / n, sb / n);
    let (mut va, mut vb, mut cov) = (0.0, 0.0, 0.0);
    for (a, b) in hist {
        let (da, db) = (a - ma, b - mb);
        va += da * da;
        vb += db * db;
        cov += da * db;
    }
    let (va, vb, cov) = (va / n, vb / n, cov / n);

    let beta = match beta_override {
        Some(b) if b.is_finite() && b > 0.0 => b,
        Some(_) => return None,
        None => match mode {
            PairMode::Diff => 1.0,
            PairMode::Ols => beta_from_moments(cov, vb).filter(|b| *b > 0.0)?,
        },
    };

    // resid = a - β·b 的期望与方差直接由二阶矩组合得出，无需再扫一遍窗口。
    let mean = ma - beta * mb;
    let pop_var = (va - 2.0 * beta * cov + beta * beta * vb).max(0.0);
    // 样本标准差（n-1）：窗口本身就是估计，用总体标准差会系统性低估波动、
    // 高估 |z|，短窗口下尤其明显。
    let std = (pop_var * n / (n - 1.0)).sqrt();

    let (a_now, b_now) = pairs[0];
    let value = a_now - beta * b_now;
    let z = if std > EPS {
        Some((value - mean) / std)
    } else {
        None
    };
    let half_life = half_life(hist, beta);
    let coint_t = adf_tstat_hist(hist, beta);
    Some(PairStats {
        value,
        mean,
        std,
        z,
        beta,
        half_life,
        coint_t,
    })
}

/// 均值回归半衰期：对 `r_t - r_{t-1} = γ·r_{t-1} + ε` 回归，`-ln2 / γ`。
///
/// `hist` 是最新在前的 (A, B) 序列，相邻两项天然构成 AR(1) 的
/// （滞后项 = 更早的 `hist[i+1]`，当期项 = `hist[i]`），无需另建缓冲。
/// γ >= 0（不回归或发散）时返回 None。
fn half_life(hist: &[(f64, f64)], beta: f64) -> Option<f64> {
    let (gamma, _) = ar1(hist, beta)?;
    if gamma >= -EPS {
        return None;
    }
    Some(-(2.0_f64).ln() / gamma)
}

/// 残差的 ADF t 值（含常数项、无滞后项）：检验"残差是否有单位根"。
///
/// γ 越负越拒绝单位根；协整断裂时 t 会向 0 靠拢，所以它比半衰期更适合
/// 做开仓门禁（半衰期只回答"多快回归"，不回答"是否还在回归"）。
fn adf_tstat_hist(hist: &[(f64, f64)], beta: f64) -> Option<f64> {
    let (gamma, t) = ar1(hist, beta)?;
    // γ >= 0 时 t 值没有"拒绝单位根"的含义，直接不给（按不通过处理）。
    if !gamma.is_finite() || gamma >= -EPS {
        return None;
    }
    Some(t)
}

/// 残差 AR(1) 回归：`Δr_t = α + γ·r_{t-1} + ε`，返回 `(γ, t(γ))`。
///
/// `hist` 最新在前。中心化后做一元回归，等价于含常数项；t 值分母用
/// 残差标准误，自由度扣掉常数项与斜率两项。
fn ar1(hist: &[(f64, f64)], beta: f64) -> Option<(f64, f64)> {
    if hist.len() < 6 {
        return None;
    }
    let resid = |p: &(f64, f64)| p.0 - beta * p.1;
    let mut sum_lag = 0.0;
    let mut sum_delta = 0.0;
    for w in hist.windows(2) {
        let lag = resid(&w[1]);
        sum_lag += lag;
        sum_delta += resid(&w[0]) - lag;
    }
    let n = (hist.len() - 1) as f64;
    let (m_lag, m_delta) = (sum_lag / n, sum_delta / n);
    let (mut s_ll, mut s_ld) = (0.0, 0.0);
    for w in hist.windows(2) {
        let dl = resid(&w[1]) - m_lag;
        s_ll += dl * dl;
        s_ld += dl * (resid(&w[0]) - resid(&w[1]) - m_delta);
    }
    if s_ll < EPS {
        return None;
    }
    let gamma = s_ld / s_ll;
    if !gamma.is_finite() {
        return None;
    }
    let mut sse = 0.0;
    for w in hist.windows(2) {
        let lag = resid(&w[1]) - m_lag;
        let delta = resid(&w[0]) - resid(&w[1]) - m_delta;
        let e = delta - gamma * lag;
        sse += e * e;
    }
    let dof = n - 2.0;
    if dof <= 0.0 {
        return None;
    }
    let se = (sse / dof / s_ll).sqrt();
    if !se.is_finite() {
        return None;
    }
    // 完美拟合（残差为 0，例如确定性构造的序列）时标准误为 0：
    // t 在数学上是正负无穷，这里截断到 ±1e6，避免 inf 进入统计与日志。
    let t = if se <= 0.0 {
        gamma.signum() * 1e6
    } else {
        gamma / se
    };
    Some((gamma, t))
}

/* ------------------------------ 风控与决策 ------------------------------ */

/// 套利风控开关。字段为 0 表示该项关闭，关闭时不改变纯阈值回归的行为。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct PairRisk {
    /// 反向止损（信号单位）：|z| 或 |价差| 达到该值立即平仓。
    ///
    /// 均值回归最怕协整关系断裂，没有止损时会一路加仓式浮亏扛单。
    pub stop: f64,
    /// 最大持仓 bar 数：超时平仓，避免资金被长期占用。
    pub max_hold: usize,
    /// 最小回归空间（价格单位）：开仓前要求 |价差 - 均值| 不小于该值。
    ///
    /// 只看 z 会在标准差极小时放行"z 很大但毛利盖不住手续费滑点"的机会。
    pub min_edge: f64,
    /// 半衰期上限（bar 数）：回归太慢说明资金占用不划算，直接放弃开仓。
    pub max_half_life: usize,
    /// 止损后冷却（bar 数）：止损离场后至少空仓这么多根才允许再开。
    ///
    /// 没有冷却时，止损后只要 |z| 仍高于开仓阈值就会立刻重新开仓，
    /// 在关系断裂的行情里会形成"开仓→止损→再开仓"的连续打损。
    /// 0 表示不冷却。
    pub cooldown: usize,
    /// 断腿补单次数（bar 数）：两腿只成交一腿时，先按建仓意图重发缺腿，
    /// 连续这么多根仍未补齐才强平已有腿。0 表示不补单，发现断腿即强平。
    pub repair_bars: usize,
    /// 单边滑点（tick，每腿每次成交），用于自动折算最小回归空间。
    ///
    /// 0 表示不计入。只靠 `min_edge` 手填时，行情波动率一变，成本占比就变了。
    pub slippage_ticks: i64,
    /// 每手单边手续费（元），与滑点一起折算成最小回归空间；0 表示计入。
    ///
    /// 两条腿按同一费率估计，实际费率差异由 `min_edge` 兜底。
    pub fee_per_lot: f64,
    /// 对冲比率漂移上限（相对变化比例，如 0.3 = 30%）：β 相对上一根变动超过
    /// 该值即视为协整关系正在重构，暂停开新仓（已有仓位仍按止损/超时管理）。
    ///
    /// 0 表示不检查。β 跳变时残差会整体平移，此时开仓等于把"结构变化"当成
    /// "价差偏离"，随后的回归并不存在。
    pub beta_drift: f64,
    /// 协整检验门禁（ADF t 值上限，负数）：要求残差 ADF t <= 该值才允许开仓。
    ///
    /// 含常数项、无滞后项的 5% 临界值约 -2.86，1% 约 -3.43；0 表示不检查。
    /// 估不出 t 值（样本不足/残差无波动）时按"不通过"处理，避免在未验证的
    /// 关系上开仓。已有仓位不受影响。
    pub coint_t: f64,
    /// 单组合最大浮亏（元）：持仓中两腿浮动盈亏合计跌破该值立即熔断平仓。
    ///
    /// z/价差止损监控的是"关系断裂"，这一档监控的是"钱亏到不能忍"——
    /// 对冲比率失真或极端行情下两条腿可能同时逆向，信号还没到止损线但
    /// 账户已经在放大失血。0 表示关闭。
    pub max_loss: f64,
}

impl PairRisk {
    /// 全关时返回空串，否则返回可直接拼进初始化日志的中文说明。
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if self.stop > 0.0 {
            parts.push(format!("止损>={:.2}", self.stop));
        }
        if self.max_hold > 0 {
            parts.push(format!("最长持仓{}根", self.max_hold));
        }
        if self.min_edge > 0.0 {
            parts.push(format!("最小回归空间{:.2}", self.min_edge));
        }
        if self.max_half_life > 0 {
            parts.push(format!("半衰期上限{}根", self.max_half_life));
        }
        if self.cooldown > 0 {
            parts.push(format!("止损冷却{}根", self.cooldown));
        }
        if self.repair_bars > 0 {
            parts.push(format!("断腿补单{}根", self.repair_bars));
        }
        if self.beta_drift > 0.0 {
            parts.push(format!("β漂移上限{:.0}%", self.beta_drift * 100.0));
        }
        if self.coint_t < 0.0 {
            parts.push(format!("协整门禁ADF<={:.2}", self.coint_t));
        }
        if self.max_loss > 0.0 {
            parts.push(format!("组合熔断{:.0}元", self.max_loss));
        }
        if self.slippage_ticks > 0 || self.fee_per_lot > 0.0 {
            parts.push(format!(
                "成本计入({}tick+{:.1}元/手)",
                self.slippage_ticks, self.fee_per_lot
            ));
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!(" 风控[{}]", parts.join(" "))
        }
    }
}

/// 平仓原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    /// 价差回归到平仓阈值以内（止盈）。
    Revert,
    /// 触发反向止损（协整关系疑似断裂）。
    Stop,
    /// 组合熔断：两腿浮动亏损合计触及 [`PairRisk::max_loss`]。
    KillSwitch,
    /// 持仓超过最大 bar 数。
    Timeout,
}

impl CloseReason {
    pub fn label(self) -> &'static str {
        match self {
            CloseReason::Revert => "价差回归",
            CloseReason::Stop => "触发止损",
            CloseReason::KillSwitch => "组合熔断",
            CloseReason::Timeout => "持仓超时",
        }
    }
}

/// 本轮 `on_bar` 应执行的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairAction {
    /// 观望。
    Idle,
    /// 断腿且已无补单额度：平掉已有腿，消除单腿裸敞口。
    Reconcile,
    /// 断腿补单：按建仓意图重发缺失的那条腿。`long` 为 true 表示买。
    Repair {
        /// true 表示缺的是 A 腿。
        missing_a: bool,
        long: bool,
        qty: i64,
    },
    /// 平仓两腿。
    Close(CloseReason),
    /// 开仓：`a_long` 为 true 表示买 A 卖 B（价差偏低），false 表示卖 A 买 B。
    Open { a_long: bool },
}

/// [`pair_action`] 的输入。
pub struct PairInputs<'a> {
    /// 与 `entry` / `exit` / `risk.stop` 同单位的信号：z 模式下是 z，固定阈值下是绝对价差。
    pub signal: f64,
    /// |价差 - 均值|，价格单位，供 [`PairRisk::min_edge`] 过滤。
    pub edge: f64,
    pub half_life: Option<f64>,
    pub entry: f64,
    pub exit: f64,
    /// 两腿都非零（或方向待定）视为在仓。
    pub holding: bool,
    /// 恰好一腿为空、另一腿有仓。
    pub orphan: bool,
    pub bars_held: usize,
    /// 止损后剩余冷却 bar 数，> 0 时禁止开仓。
    pub cooldown_left: usize,
    /// 本根的对冲比率相对漂移（相对变化），无统计口径时为 None。
    pub beta_drift: Option<f64>,
    /// 残差 ADF t 值；无统计口径或估不出时为 None（按不通过门禁处理）。
    pub coint_t: Option<f64>,
    /// 两腿浮动盈亏合计（元，负数=亏损）；缺行情/规格时为 None。
    ///
    /// 供 [`PairRisk::max_loss`] 组合熔断判断，与信号单位解耦。
    pub pair_pnl: Option<f64>,
    pub risk: &'a PairRisk,
}

/// 统一决策。优先级：单腿挂起 > 组合熔断 > 持仓中的止盈/止损/超时 > 空仓开仓过滤。
///
/// 单腿挂起排第一：套利仓位一腿成交一腿失败时留下的是方向性裸敞口，
/// 与策略假设无关，必须先抹平再谈信号。组合熔断排第二：浮亏打到上限
/// 说明对冲本身已经失效，再等"价差回归"只是放大失血。
pub fn pair_action(i: &PairInputs) -> PairAction {
    if i.orphan {
        return PairAction::Reconcile;
    }
    if i.holding {
        // 组合熔断优先于一切信号口径的退出条件。
        if i.risk.max_loss > 0.0 && i.pair_pnl.is_some_and(|pnl| pnl <= -i.risk.max_loss) {
            return PairAction::Close(CloseReason::KillSwitch);
        }
        // 平仓阈值保持严格小于：exit=0 表示"只靠止损/超时出场"，不应在 z==0 时误平。
        if i.signal.abs() < i.exit {
            return PairAction::Close(CloseReason::Revert);
        }
        if i.risk.stop > 0.0 && i.signal.abs() >= i.risk.stop {
            return PairAction::Close(CloseReason::Stop);
        }
        if i.risk.max_hold > 0 && i.bars_held >= i.risk.max_hold {
            return PairAction::Close(CloseReason::Timeout);
        }
        return PairAction::Idle;
    }
    // 止损冷却未走完：刚被打掉的行情里重开，等于在断裂区间连续交学费。
    if i.cooldown_left > 0 {
        return PairAction::Idle;
    }
    // 止损区禁入：|signal| 已经越过止损线时开仓，等于主动开在必损区间
    // （原实现只在持仓时检查 stop，空仓会照开，下一根随即被打掉）。
    if i.risk.stop > 0.0 && i.signal.abs() >= i.risk.stop {
        return PairAction::Idle;
    }
    if i.risk.max_half_life > 0
        && !i
            .half_life
            .is_some_and(|hl| hl <= i.risk.max_half_life as f64)
    {
        return PairAction::Idle;
    }
    // β 跳变说明回归关系正在重构：此时残差整体平移，不是可回归的偏离。
    // 只拦开仓，已有仓位照常由止损/超时管理（否则会把正常持仓也冻住）。
    if i.risk.beta_drift > 0.0 && i.beta_drift.is_some_and(|d| d > i.risk.beta_drift) {
        return PairAction::Idle;
    }
    // 协整门禁：残差 ADF t 未显著为负（或估不出）说明"还在回归"本身没被验证，
    // 此时的高 z 更可能是关系断裂后的新中枢。
    if i.risk.coint_t < 0.0 && !i.coint_t.is_some_and(|t| t <= i.risk.coint_t) {
        return PairAction::Idle;
    }
    if i.risk.min_edge > 0.0 && i.edge < i.risk.min_edge {
        return PairAction::Idle;
    }
    if i.signal.abs() < i.entry {
        return PairAction::Idle;
    }
    PairAction::Open {
        a_long: i.signal < 0.0,
    }
}

/// 持仓计时：只在通过同步闸门、真正评估过信号的那根 bar 上累加。
#[derive(Debug, Clone, Copy, Default)]
pub struct PairLedger {
    bars_held: usize,
    was_holding: bool,
    cooldown_left: usize,
    /// 上一次推进计时的 bar 时间戳：同一时间戳的两条腿只算一次。
    last_dt: Option<NaiveDateTime>,
}

impl PairLedger {
    /// 返回本次评估可用的"已持仓 bar 数"：刚建仓的那根记 0。
    ///
    /// 同一时间戳重复调用（引擎把两腿 bar 分两次回调、或同步路径与失步风控路径
    /// 落在同一根上）不重复计数，否则持仓计时会被翻倍。
    pub fn on_evaluate(&mut self, dt: NaiveDateTime, holding: bool) -> usize {
        if self.last_dt == Some(dt) {
            return self.bars_held;
        }
        self.last_dt = Some(dt);
        self.bars_held = if holding {
            if self.was_holding {
                self.bars_held + 1
            } else {
                0
            }
        } else {
            0
        };
        self.was_holding = holding;
        self.bars_held
    }

    /// 止损后才开始计的冷却剩余 bar 数；0 表示可以正常开仓。
    pub fn cooldown_left(&self) -> usize {
        self.cooldown_left
    }

    /// 评估结束后推进冷却：止损/熔断当根上闸，空仓逐根递减，持仓中清零。
    ///
    /// 止损当根仍然持有仓位（平仓单要下一根才成交），因此必须放在持仓判断之前，
    /// 否则冷却会被"当前还在仓"直接抹掉。
    pub fn after_action(&mut self, holding: bool, action: &PairAction, cooldown: usize) {
        if matches!(
            action,
            PairAction::Close(CloseReason::Stop) | PairAction::Close(CloseReason::KillSwitch)
        ) {
            self.cooldown_left = cooldown;
        } else if holding {
            self.cooldown_left = 0;
        } else {
            self.cooldown_left = self.cooldown_left.saturating_sub(1);
        }
    }
}

/* ------------------------------ 评估核心与下单 ------------------------------ */

/// 一次评估的完整快照，供策略写日志与下手。
#[derive(Debug, Clone)]
pub struct PairDecision {
    pub action: PairAction,
    /// 阈值比较用的信号（z 或绝对价差）。
    pub signal: f64,
    /// 价差 / 残差当前值（价格单位）。
    pub value: f64,
    /// 滚动均值；固定阈值模式不依赖统计，为 None。
    pub mean: Option<f64>,
    pub std: Option<f64>,
    pub beta: f64,
    /// 本根 β 相对上一根的相对漂移；无统计口径或首根为 None。
    pub beta_drift: Option<f64>,
    /// 残差 ADF t 值（协整检验），估不出时为 None。
    pub coint_t: Option<f64>,
    pub half_life: Option<f64>,
    pub bars_held: usize,
    /// 组合浮动盈亏（元），无持仓或缺规格/行情时为 None。
    pub pair_pnl: Option<f64>,
    /// 组合保证金占用估算（元），无持仓或缺规格/行情时为 None。
    pub pair_margin: Option<f64>,
    pub pos_a: PositionView,
    pub pos_b: PositionView,
}

impl PairDecision {
    /// 单行统计诊断，三条策略共用。`label` 区分口径名（"价差" / "残差"）。
    pub fn diagnose(&self, label: &str) -> String {
        let mut out = format!("{label}={:.2}", self.value);
        if self.mean.is_some() && self.std.is_some() {
            out += &format!(
                " 均值={:.2} σ={:.3} z={:.2}",
                self.mean.unwrap_or_default(),
                self.std.unwrap_or_default(),
                self.signal
            );
        }
        if (self.beta - 1.0).abs() > 1e-9 {
            out += &format!(" β={:.3}", self.beta);
        }
        if let Some(d) = self.beta_drift.filter(|d| *d > 0.01) {
            out += &format!(" β漂移={:.0}%", d * 100.0);
        }
        if let Some(t) = self.coint_t {
            out += &format!(" ADF={t:.2}");
        }
        if let Some(hl) = self.half_life {
            out += &format!(" 半衰期={hl:.1}");
        }
        if let Some(pnl) = self.pair_pnl {
            out += &format!(" 浮盈={pnl:.0}元");
        }
        if let Some(m) = self.pair_margin.filter(|m| *m > 0.0) {
            out += &format!(" 占用保证金={m:.0}元");
        }
        out
    }
}

/// 脱离统计评估的持仓风控结果。
///
/// 两腿不同步（停牌/断流）、预热不足或统计量无定义时，信号评估会整段跳过；
/// 风控不能再跟着跳过，否则持仓就彻底无人看管。这里只做保护性动作：
/// 平掉裸腿、按止损/超时平仓，**不开新仓**。
#[derive(Debug, Clone)]
pub struct PairRiskCheck {
    pub action: PairAction,
    pub pos_a: PositionView,
    pub pos_b: PositionView,
    /// 两腿最新可得价差（失步时其中一腿是旧价，仅供止损判断）。
    pub value: Option<f64>,
    /// 同单位的信号（z 或绝对价差），无法估计时为 None。
    pub signal: Option<f64>,
    /// 组合浮动盈亏（元），缺行情/规格时为 None。
    pub pair_pnl: Option<f64>,
    /// 组合保证金占用估算（元），缺行情/规格时为 None。
    pub pair_margin: Option<f64>,
    /// 已连续失步的 bar 数。
    pub stale_bars: usize,
}

/// 执行失步风控动作并写日志：三条策略共用同一份行为，避免各自实现出偏差。
pub fn apply_risk(
    ctx: &StrategyCtx,
    core: &PairCore,
    check: &PairRiskCheck,
    name: &str,
    label: &str,
) {
    let pos_desc = format!(
        "A={} 手、B={} 手，{}（失步 {} 根）",
        check.pos_a.net(),
        check.pos_b.net(),
        check.signal.map_or_else(
            || "信号不可用".to_string(),
            |s| format!("{label}信号={s:.2}")
        ),
        check.stale_bars
    );
    match check.action {
        PairAction::Idle => {}
        PairAction::Reconcile => {
            ctx.log(format!(
                "{name} 失步期间单腿挂起，补单额度已用完：{pos_desc}，平掉已有腿"
            ));
            close_pair(ctx, &core.leg_a, &check.pos_a, &core.leg_b, &check.pos_b);
        }
        PairAction::Repair {
            missing_a,
            long,
            qty,
        } => {
            let (leg, leg_label) = if missing_a {
                (&core.leg_a, "A")
            } else {
                (&core.leg_b, "B")
            };
            ctx.log(format!(
                "{name} 失步期间补腿：{leg_label}腿{} {qty} 手（{pos_desc}）",
                if long { "买" } else { "卖" }
            ));
            if long {
                ctx.buy(leg, qty, OrderType::Market, None);
            } else {
                ctx.sell(leg, qty, OrderType::Market, None);
            }
        }
        PairAction::Close(reason) => {
            ctx.log(format!(
                "{name} {}（失步风控）：{pos_desc}，平仓两腿",
                reason.label()
            ));
            close_pair(ctx, &core.leg_a, &check.pos_a, &core.leg_b, &check.pos_b);
        }
        // 失步路径不主动开仓：信号本身不可信。
        PairAction::Open { .. } => {}
    }
}

/// 建仓意图：断腿后按它把缺的那条腿补回来，而不是直接强平。
#[derive(Debug, Clone, Copy)]
struct PairIntent {
    a_long: bool,
    lots_a: i64,
    lots_b: i64,
    /// 已发出的补单次数，达到 `PairRisk::repair_bars` 后放弃补单转强平。
    waited: usize,
}

/// 组合维度的资金视图：两腿按当前持仓与最新价折算的浮盈与保证金占用。
///
/// 这是"组合级风控"的账本口径：单腿盈亏之和 ≠ 价差盈亏（手数与乘数不同），
/// 保证金占用决定组合还能不能开下一仓，kill switch 看的是这两个数而不是 z。
#[derive(Debug, Clone, Copy)]
pub struct PairMoney {
    /// 两腿浮动盈亏合计（元，负数=亏损）。
    pub pnl: f64,
    /// 两腿按最新价估算的保证金占用合计（元）。
    pub margin: f64,
}

/// 一条价差对的评估核心。三条内置套利策略各持有一个，差异只剩手数与文案。
pub struct PairCore {
    pub leg_a: InstrumentId,
    pub leg_b: InstrumentId,
    pub mode: PairMode,
    pub space: PriceSpace,
    /// 统计窗口；固定阈值模式为 None，表示只用绝对价差。
    pub window: Option<usize>,
    pub risk: PairRisk,
    /// Diff 口径下 B 腿系数：价差 = A − b_weight·B。默认 1（经典 1:1），
    /// 固定价差策略用它承接自定义对冲比例。
    pub b_weight: f64,
    ledger: PairLedger,
    /// 最近一次开仓意图；建仓、补腿、平仓都围绕它推进。
    intent: Option<PairIntent>,
    /// 上一根已经下过单的时间戳：两腿分两次回调时，避免同一根重复下单。
    last_action_dt: Option<NaiveDateTime>,
    /// 连续失步的 bar 数（停牌/断流诊断）。
    stale_bars: usize,
    /// 上一根估计出的对冲比率，用于 β 漂移保护。
    last_beta: Option<f64>,
    /// 可选的 Kalman 流式 β 估计器（OLS 口径经 with_kalman 启用）。
    kalman: Option<KalmanBeta>,
}

impl PairCore {
    pub fn new(
        leg_a: InstrumentId,
        leg_b: InstrumentId,
        mode: PairMode,
        space: PriceSpace,
        window: Option<usize>,
        risk: PairRisk,
    ) -> Self {
        PairCore {
            leg_a,
            leg_b,
            mode,
            space,
            window,
            risk,
            b_weight: 1.0,
            ledger: PairLedger::default(),
            intent: None,
            last_action_dt: None,
            stale_bars: 0,
            last_beta: None,
            kalman: None,
        }
    }

    /// 设置 Diff 口径的 B 腿对冲比例（价差 = A − 比例×B）。非法值忽略。
    pub fn with_b_weight(mut self, ratio: f64) -> Self {
        if ratio.is_finite() && ratio > 0.0 {
            self.b_weight = ratio;
        }
        self
    }

    /// 启用 Kalman 流式 β 估计（q 为过程噪声，>0 生效）。
    pub fn with_kalman(mut self, q: f64) -> Self {
        if q.is_finite() && q > 0.0 {
            self.kalman = Some(KalmanBeta::new(q));
        }
        self
    }

    /// 是否启用了 Kalman 流式 β。
    pub fn kalman_active(&self) -> bool {
        self.kalman.is_some()
    }

    /// β 覆盖值：Kalman 当前估计优先；Diff 口径用自定义比例；
    /// OLS 口径未启用 Kalman 时返回 None（走滚动回归）。
    fn beta_override(&self) -> Option<f64> {
        match (&self.kalman, self.mode) {
            (Some(k), _) => Some(k.beta()),
            (None, PairMode::Diff) => Some(self.b_weight),
            (None, PairMode::Ols) => None,
        }
    }

    /// 登记本次开仓意图：断腿时按"买/卖 + 两腿手数"把缺的腿补回来。
    ///
    /// 策略在发出 [`open_pair`] 之后立刻调用；不登记的话断腿只能强平，
    /// 一腿滑点/被拒就要把另一腿也平掉，成本翻倍。
    pub fn record_open(&mut self, a_long: bool, lots_a: i64, lots_b: i64) {
        self.intent = Some(PairIntent {
            a_long,
            lots_a,
            lots_b,
            waited: 0,
        });
    }

    /// 断腿补单计划：按建仓意图算出缺失腿应该补多少手。
    ///
    /// 返回 None 的情形：没有建仓意图（不是开仓造成的断腿，如平仓只成交一腿）、
    /// 补单额度已用完，或两腿都不是"一空一有仓"的单腿状态。
    fn repair_plan(&mut self, na: i64, nb: i64) -> Option<PairAction> {
        if self.risk.repair_bars == 0 {
            return None;
        }
        let intent = self.intent.as_mut()?;
        if intent.waited >= self.risk.repair_bars {
            return None;
        }
        // 目标持仓：a_long 时 A 多 B 空，否则 A 空 B 多。
        let (target_a, target_b) = if intent.a_long {
            (intent.lots_a, -intent.lots_b)
        } else {
            (-intent.lots_a, intent.lots_b)
        };
        let (missing_a, target) = if na == 0 {
            (true, target_a)
        } else if nb == 0 {
            (false, target_b)
        } else {
            return None;
        };
        if target == 0 {
            return None;
        }
        intent.waited += 1;
        Some(PairAction::Repair {
            missing_a,
            long: target > 0,
            qty: target.abs(),
        })
    }

    /// 组合资金视图：两腿浮动盈亏与保证金占用（元）。
    ///
    /// 盈亏按 `净手数 × 乘数 × (最新价 - 均价)` 逐腿折算，方向由净持仓符号给出；
    /// 保证金按 `|净手数| × 乘数 × 最新价 × 保证金率` 近似。任一**有仓**的腿
    /// 缺规格或最新价时返回 None——金额口径残缺时宁可不给 kill switch 提供
    /// 数据（默认不触发），也不能用半个账本去判熔断。
    pub fn pair_money(&self, ctx: &StrategyCtx) -> Option<PairMoney> {
        let mut pnl = 0.0;
        let mut margin = 0.0;
        let mut any_position = false;
        for leg in [&self.leg_a, &self.leg_b] {
            let pos = ctx.position(leg);
            let net = pos.net();
            if net == 0 {
                continue;
            }
            let spec = ctx.spec(leg)?;
            let last = ctx.bar_at(leg, 0)?.close;
            any_position = true;
            let qty = net as f64 * spec.multiplier.max(1) as f64;
            pnl += (last - pos.avg_price()) * qty;
            margin += net.abs() as f64 * spec.multiplier.max(1) as f64 * last * spec.margin_rate;
        }
        if !any_position {
            return None;
        }
        (pnl.is_finite() && margin.is_finite()).then_some(PairMoney { pnl, margin })
    }

    /// 一次往返的估计成本，折算成**信号单位**（线性=价格点，对数=对数比率）。
    ///
    /// 两腿各成交两次（开、平），每手手续费按同一费率估；
    /// 滑点按各腿自己的 tick 与乘数换算成金额，再除以 A 腿乘数回到价格单位。
    ///
    /// 对数口径下价差是 `lnA - β·lnB`（无量纲），成本必须同样除以 A 腿名义价值
    /// 才是同量纲的"对数收益率"。直接拿价格点去比，会把所有机会都判成不划算，
    /// 表现为 Log 模式下的策略一单不发（默认 slippage_ticks=1 时必然发生）。
    pub fn cost_edge(&self, ctx: &StrategyCtx) -> f64 {
        let slip = self.risk.slippage_ticks.max(0) as f64;
        let fee = self.risk.fee_per_lot.max(0.0);
        if slip <= 0.0 && fee <= 0.0 {
            return 0.0;
        }
        let mut cost = 4.0 * fee;
        let mut mult_a = 1.0;
        for (i, leg) in [&self.leg_a, &self.leg_b].into_iter().enumerate() {
            if let Some(s) = ctx.spec(leg) {
                let m = s.multiplier.max(1) as f64;
                cost += 2.0 * slip * s.tick_size * m;
                if i == 0 {
                    mult_a = m;
                }
            }
        }
        if !cost.is_finite() || mult_a <= 0.0 {
            return 0.0;
        }
        let price_edge = cost / mult_a;
        match self.space {
            PriceSpace::Linear => price_edge,
            PriceSpace::Log => {
                // 拿不到 A 腿价格时放弃归一（返回 0 = 不启用成本过滤），
                // 而不是用价格点数去卡对数价差——那会把机会全卡死。
                match ctx.bar_at(&self.leg_a, 0).map(|b| b.close) {
                    Some(p) if p.is_finite() && p > 0.0 => price_edge / p,
                    _ => 0.0,
                }
            }
        }
    }

    /// 两腿手数：按对冲比率 β 与合约乘数求解，使 `q_b ≈ β · q_a`。
    ///
    /// `q = 手数 × 乘数`，价差是 `S = A - β·B`，要让组合盈亏复现 `ΔS`，必须让
    /// B 腿敞口是 A 腿的 β 倍。**把 β 写成乘法是反向对冲**：β=2 时持有的是
    /// `2A - B` 这个头寸而不是残差，方向性敞口差 β² 倍（经典错误，β=1 的
    /// 同量级配对如 rb/hc 恰好看不出来）。
    ///
    /// 乘数归一不可省：1 手 10 吨的螺纹与 1 手 300 克的沪金"1:1"根本不是对冲。
    ///
    /// 整数化：先按基准手数算 A 腿，再由 A 腿反算 B 腿，避免四舍五入把比率拉偏；
    /// 任一侧不足 1 手时放大另一侧，而不是硬钳到 1 手（硬钳等于过度对冲）。
    /// `max_lots <= 0` 表示单腿手数不设上限；设了上限则两腿同步缩、
    /// 比率尽量保留（整数化后仍可能有残差，日志里会带实际手数）。
    pub fn hedge_pair(&self, ctx: &StrategyCtx, beta: f64, lots: i64, max_lots: i64) -> (i64, i64) {
        let mult = |id: &InstrumentId| {
            ctx.spec(id)
                .map(|s| s.multiplier.max(1) as f64)
                .unwrap_or(1.0)
        };
        let (ma, mb) = (mult(&self.leg_a), mult(&self.leg_b));
        let base = lots.max(1) as f64;
        // β 不可用（预热不足/相关性翻转）时退回 1:1 名义对齐，与固定价差口径一致。
        let beta = if beta.is_finite() && beta > 0.0 {
            beta
        } else {
            1.0
        };
        // 基准手数按 B 腿理解（与参数文档一致）：先定 A 腿，再由 A 腿定 B 腿。
        let mut lots_a = (base * mb / (beta * ma)).round().max(1.0) as i64;
        let mut lots_b = (beta * ma * lots_a as f64 / mb).round().max(1.0) as i64;
        if max_lots > 0 {
            let cap = max_lots.max(1);
            let peak = lots_a.max(lots_b);
            if peak > cap {
                // 两腿同比缩放：比率大致保留，且不会把某一腿压到 0。
                let scale = cap as f64 / peak as f64;
                lots_a = ((lots_a as f64 * scale).round() as i64).clamp(1, cap);
                lots_b = ((lots_b as f64 * scale).round() as i64).clamp(1, cap);
            }
        }
        (lots_a, lots_b)
    }

    /// 两腿最新价构成的现货价差及其同单位信号（z 或绝对价差）。
    ///
    /// 失步时其中一腿可能是旧价，这是拿不到新行情时唯一可用的近似；
    /// 只用于止损判断，不用于开仓。
    fn live_signal(&self, ctx: &StrategyCtx) -> Option<(f64, f64)> {
        let a = ctx.bar_at(&self.leg_a, 0)?.close;
        let b = ctx.bar_at(&self.leg_b, 0)?.close;
        let x = self.space.apply(a)?;
        let y = self.space.apply(b)?;
        match self.window {
            None => {
                let v = x - self.b_weight * y;
                Some((v, v))
            }
            Some(w) => {
                // 均值/标准差取对齐窗口（历史），当前样本用两腿最新价重算。
                let pairs = aligned_pairs(ctx, &self.leg_a, &self.leg_b, self.space, w + 1);
                let s = pair_stats_with_beta(&pairs, self.mode, w, self.beta_override())?;
                let value = x - s.beta * y;
                if s.std <= EPS {
                    return None;
                }
                Some((value, (value - s.mean) / s.std))
            }
        }
    }

    /// 失步/预热不足时的持仓风控：只做保护动作，不开新仓。
    ///
    /// 信号评估依赖两条腿都到齐；一旦某腿停牌或断流，`evaluate` 会一直返回 None，
    /// 止损与持仓超时也就跟着失效——这条路径专门用来兜住这个缺口。
    pub fn evaluate_risk(&mut self, ctx: &StrategyCtx) -> Option<PairRiskCheck> {
        if self.last_action_dt == Some(ctx.now()) {
            return None;
        }
        let pos_a = ctx.position(&self.leg_a);
        let pos_b = ctx.position(&self.leg_b);
        let (na, nb) = (pos_a.net(), pos_b.net());
        if na == 0 && nb == 0 {
            // 空仓没有可保护的东西。
            return None;
        }
        self.stale_bars = self.stale_bars.saturating_add(1);
        let one_sided = (na == 0) != (nb == 0);
        let same_side = na != 0 && nb != 0 && na.signum() == nb.signum();
        let bars_held = self.ledger.on_evaluate(ctx.now(), true);
        let (value, signal) = match self.live_signal(ctx) {
            Some((v, s)) => (Some(v), Some(s)),
            None => (None, None),
        };
        let money = self.pair_money(ctx);
        let waiting = if one_sided {
            let missing = if na == 0 { &self.leg_a } else { &self.leg_b };
            ctx.has_active_order(missing)
        } else {
            false
        };

        let action = if one_sided {
            if waiting {
                PairAction::Idle
            } else {
                self.repair_plan(na, nb).unwrap_or(PairAction::Reconcile)
            }
        } else if same_side {
            PairAction::Reconcile
        } else if money.is_some_and(|m| self.risk.max_loss > 0.0 && m.pnl <= -self.risk.max_loss) {
            PairAction::Close(CloseReason::KillSwitch)
        } else if signal.is_some_and(|s| self.risk.stop > 0.0 && s.abs() >= self.risk.stop) {
            PairAction::Close(CloseReason::Stop)
        } else if self.risk.max_hold > 0 && bars_held >= self.risk.max_hold {
            PairAction::Close(CloseReason::Timeout)
        } else {
            PairAction::Idle
        };

        self.ledger.after_action(true, &action, self.risk.cooldown);
        if !waiting && !matches!(action, PairAction::Repair { .. }) {
            self.intent = None;
        }
        if action != PairAction::Idle {
            self.last_action_dt = Some(ctx.now());
        }
        Some(PairRiskCheck {
            action,
            pos_a,
            pos_b,
            value,
            signal,
            pair_pnl: money.map(|m| m.pnl),
            pair_margin: money.map(|m| m.margin),
            stale_bars: self.stale_bars,
        })
    }

    /// 评估本轮信号。返回 None 表示不评估：两腿时间戳未对齐、预热不足，
    /// 或统计量无定义（β 不可用、窗口标准差为 0）。
    pub fn evaluate(&mut self, ctx: &StrategyCtx, entry: f64, exit: f64) -> Option<PairDecision> {
        if !legs_in_sync(ctx, &self.leg_a, &self.leg_b) {
            return None;
        }
        self.stale_bars = 0;
        // 同一根 bar 已经下过单：两腿分两次回调，第二次不再重复动作。
        if self.last_action_dt == Some(ctx.now()) {
            return None;
        }
        let need = self.window.map_or(1, |w| w + 1);
        let pairs = aligned_pairs(ctx, &self.leg_a, &self.leg_b, self.space, need);
        // Kalman 先吃当前样本再出统计，与监控/回测的口径保持一致。
        if let (Some(k), Some(&(a_now, b_now))) = (self.kalman.as_mut(), pairs.first()) {
            k.update(a_now, b_now);
        }
        let (value, mean, std, signal, beta, hl, coint_t) = match self.window {
            Some(w) => {
                let s = pair_stats_with_beta(&pairs, self.mode, w, self.beta_override())?;
                (
                    s.value,
                    Some(s.mean),
                    Some(s.std),
                    s.z?,
                    s.beta,
                    s.half_life,
                    s.coint_t,
                )
            }
            None => {
                let (a, b) = *pairs.first()?;
                let v = a - self.b_weight * b;
                (v, None, None, v, self.b_weight, None, None)
            }
        };
        let edge = mean.map_or(0.0, |m| (value - m).abs());
        // β 漂移：本根相对上一根的相对变化。首根没有参照，记为 None。
        // β 跳变时残差整体平移，此时的开仓信号是"结构变化"而不是"价差偏离"。
        let beta_drift = self
            .last_beta
            .map(|prev| (beta - prev).abs() / prev.abs().max(EPS));
        self.last_beta = Some(beta);

        let pos_a = ctx.position(&self.leg_a);
        let pos_b = ctx.position(&self.leg_b);
        let (na, nb) = (pos_a.net(), pos_b.net());
        // 对冲完整性：一腿空一腿有仓，或两腿同向（双多/双空）都是断腿，
        // 后者原实现会当成正常持仓，价差信号实际已失效。
        let one_sided = (na == 0) != (nb == 0);
        let same_side = na != 0 && nb != 0 && na.signum() == nb.signum();
        let holding = na != 0 || nb != 0;
        let bars_held = self.ledger.on_evaluate(ctx.now(), holding);
        let cooldown_left = self.ledger.cooldown_left();

        // 缺的那条腿还在路上时，不能算"断腿"：那不是被拒，只是没成交。
        // 否则补腿/强平会与随后到达的成交叠加，凭空多出一条反向裸腿。
        let waiting = if one_sided {
            let missing = if na == 0 { &self.leg_a } else { &self.leg_b };
            ctx.has_active_order(missing)
        } else {
            false
        };

        let action = if one_sided {
            if waiting {
                PairAction::Idle
            } else {
                // 补腿优先于强平：先按建仓意图重发缺腿，额度用完才认输平掉另一腿。
                self.repair_plan(na, nb).unwrap_or(PairAction::Reconcile)
            }
        } else if same_side {
            PairAction::Reconcile
        } else {
            // 成本折算出的最小回归空间会顶掉手填值，且只抬高不放宽。
            let mut risk = self.risk;
            risk.min_edge = risk.min_edge.max(self.cost_edge(ctx));
            pair_action(&PairInputs {
                signal,
                edge,
                half_life: hl,
                entry,
                exit,
                holding,
                orphan: false,
                bars_held,
                cooldown_left,
                beta_drift,
                coint_t,
                pair_pnl: self.pair_money(ctx).map(|m| m.pnl),
                risk: &risk,
            })
        };

        self.ledger
            .after_action(holding, &action, self.risk.cooldown);
        // 意图只在"刚建仓、还在补腿"这段时间有意义：一旦平仓/强平/回到空仓
        // 就清掉，否则会把已经平掉的腿当成未成交重新开回来。
        // 等回执（waiting）期间必须保留，否则补腿资格被误清。
        if !waiting && !matches!(action, PairAction::Open { .. } | PairAction::Repair { .. }) {
            self.intent = None;
        }
        if action != PairAction::Idle {
            self.last_action_dt = Some(ctx.now());
        }

        let money = self.pair_money(ctx);
        Some(PairDecision {
            action,
            signal,
            value,
            mean,
            std,
            beta,
            beta_drift,
            coint_t,
            half_life: hl,
            bars_held,
            pair_pnl: money.map(|m| m.pnl),
            pair_margin: money.map(|m| m.margin),
            pos_a,
            pos_b,
        })
    }
}

/// 两腿反向开仓：`a_long` 为 true 时买 A、卖 B。
pub fn open_pair(
    ctx: &StrategyCtx,
    leg_a: &InstrumentId,
    lots_a: i64,
    leg_b: &InstrumentId,
    lots_b: i64,
    a_long: bool,
) {
    if a_long {
        ctx.buy(leg_a, lots_a, OrderType::Market, None);
        ctx.sell(leg_b, lots_b, OrderType::Market, None);
    } else {
        ctx.sell(leg_a, lots_a, OrderType::Market, None);
        ctx.buy(leg_b, lots_b, OrderType::Market, None);
    }
}

/// 平掉两腿现有持仓：各腿按自身方向与数量下平仓单，数量为零的腿跳过。
///
/// 单腿挂起修复复用本函数——此时只有那一腿会产生订单。
pub fn close_pair(
    ctx: &StrategyCtx,
    leg_a: &InstrumentId,
    pos_a: &PositionView,
    leg_b: &InstrumentId,
    pos_b: &PositionView,
) {
    if pos_a.long > 0 {
        ctx.close_long(leg_a, pos_a.long, OrderType::Market, None);
    }
    if pos_a.short > 0 {
        ctx.close_short(leg_a, pos_a.short, OrderType::Market, None);
    }
    if pos_b.long > 0 {
        ctx.close_long(leg_b, pos_b.long, OrderType::Market, None);
    }
    if pos_b.short > 0 {
        ctx.close_short(leg_b, pos_b.short, OrderType::Market, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{NaiveDate, NaiveDateTime};
    use yixin_core::{Account, Bar, Direction, Money, Offset, OrderStatus, Position, Price, Side};

    use yixin_strategy::OrderView;

    fn dt(minute: u32) -> NaiveDateTime {
        let d = NaiveDate::from_ymd_opt(2026, 11, 13).unwrap();
        d.and_hms_opt(9, 0, 0).unwrap() + chrono::Duration::minutes(minute as i64)
    }

    /// 往 ctx 灌一根 bar，只关心 dt 与收盘价。
    fn feed(ctx: &StrategyCtx, id: &InstrumentId, minute: u32, close: f64) {
        let px = Price::from_f64(close, 1.0);
        let bar = Bar::new(
            id.clone(),
            NaiveDate::from_ymd_opt(2026, 11, 13).unwrap(),
            dt(minute),
            px,
            px,
            px,
            px,
            1,
            1,
        );
        ctx.begin_bar(&bar, &[], Account::new(Money::ZERO));
    }

    fn ctx_with(legs: &[(&InstrumentId, &[(u32, f64)])]) -> StrategyCtx {
        let ctx = StrategyCtx::new();
        for (id, samples) in legs {
            for (m, close) in *samples {
                feed(&ctx, id, *m, *close);
            }
        }
        ctx
    }

    #[test]
    fn ols_beta_recovers_known_slope() {
        let b = [1.0, 2.0, 3.0, 4.0];
        let a = [2.0, 4.0, 6.0, 8.0]; // a = 2b
        assert!((ols_beta(&a, &b).unwrap() - 2.0).abs() < 1e-12);

        let a = [3.0, 6.0, 9.0, 12.0]; // a = 3b
        assert!((ols_beta(&a, &b).unwrap() - 3.0).abs() < 1e-12);

        let a = [1.0, 2.0, 3.0, 4.0]; // 与 b 完全共线但斜率 1
        assert!((ols_beta(&a, &b).unwrap() - 1.0).abs() < 1e-12);

        let a = [4.0, 3.0, 2.0, 1.0]; // 反向：斜率 -1（正负筛选由 pair_stats 负责）
        assert!((ols_beta(&a, &b).unwrap() + 1.0).abs() < 1e-12);

        let b_const = [5.0, 5.0, 5.0, 5.0]; // b 无波动
        assert!(ols_beta(&a, &b_const).is_none());

        assert!(ols_beta(&[1.0, 2.0], &[1.0]).is_none()); // 长度不一致
        assert!(ols_beta(&[1.0], &[1.0]).is_none()); // 单点无法回归
    }

    #[test]
    fn price_space_parses_and_converts() {
        assert_eq!("".parse::<PriceSpace>().unwrap(), PriceSpace::Linear);
        assert_eq!("LOG".parse::<PriceSpace>().unwrap(), PriceSpace::Log);
        assert!("sqrt".parse::<PriceSpace>().is_err());
        assert_eq!(PriceSpace::Log.apply(1.0), Some(0.0));
        assert_eq!(PriceSpace::Log.apply(0.0), None);
        assert_eq!(PriceSpace::Linear.apply(-5.0), Some(-5.0));
    }

    #[test]
    fn aligned_pairs_matches_by_dt_and_skips_gaps() {
        let a: InstrumentId = "SHFE.rb".parse().unwrap();
        let b: InstrumentId = "SHFE.hc".parse().unwrap();
        // A 价差随时间变化（100 + 9·m），B 缺第 1 分钟、A 缺第 2 分钟：
        // 只有 0 和 3 两个时间戳能配上。
        let ctx = ctx_with(&[
            (&a, &[(0, 3100.0), (3, 3130.0), (4, 3140.0)]),
            (&b, &[(0, 3000.0), (2, 3002.0), (3, 3003.0)]),
        ]);
        let pairs = aligned_pairs(&ctx, &a, &b, PriceSpace::Linear, 10);
        assert_eq!(pairs.len(), 2, "缺口两端不能错位凑对");
        // 最新在前。
        assert_eq!(pairs[0], (3130.0, 3003.0));
        assert_eq!(pairs[1], (3100.0, 3000.0));
    }

    #[test]
    fn aligned_pairs_respects_max_and_log_space() {
        let a: InstrumentId = "SHFE.rb".parse().unwrap();
        let b: InstrumentId = "SHFE.hc".parse().unwrap();
        let ctx = ctx_with(&[
            (&a, &[(0, 3000.0), (1, 3000.0), (2, 3000.0)]),
            (&b, &[(0, 3000.0), (1, 3000.0), (2, 3000.0)]),
        ]);
        assert_eq!(
            aligned_pairs(&ctx, &a, &b, PriceSpace::Linear, 2).len(),
            2,
            "只要两根"
        );
        let log = aligned_pairs(&ctx, &a, &b, PriceSpace::Log, 3);
        assert!(log.iter().all(|(x, y)| (x - y).abs() < 1e-12));
        // 非正价格在 log 空间无定义，该时间戳整体作废而不是错位。
        let bad = ctx_with(&[(&a, &[(0, -1.0)]), (&b, &[(0, 3000.0)])]);
        assert!(aligned_pairs(&bad, &a, &b, PriceSpace::Log, 3).is_empty());
    }

    #[test]
    fn pair_stats_needs_warmup_and_uses_sample_stddev() {
        // 价差交替 0/10：均值 5，总体标准差 5，样本标准差 5*sqrt(n/(n-1))。
        let mut pairs = Vec::new();
        for i in 0..11u32 {
            let v = if i % 2 == 0 { 0.0 } else { 10.0 };
            pairs.push((3000.0 + v, 3000.0));
        }
        pairs.reverse(); // 最新在前
        assert!(
            pair_stats(&pairs[..3], PairMode::Diff, 10).is_none(),
            "预热不足"
        );
        let s = pair_stats(&pairs, PairMode::Diff, 10).unwrap();
        assert_eq!(s.beta, 1.0);
        assert!((s.mean - 5.0).abs() < 1e-9);
        let sample = (25.0_f64 * 10.0 / 9.0).sqrt();
        assert!((s.std - sample).abs() < 1e-9, "应为样本标准差");
        assert!((s.z.unwrap() - (0.0 - 5.0) / sample).abs() < 1e-9);
        assert!(s.half_life.is_none() || s.half_life.unwrap() > 0.0);
    }

    #[test]
    fn pair_stats_rejects_flat_window_and_bad_beta() {
        let flat: Vec<(f64, f64)> = (0..12).map(|_| (3000.0, 3000.0)).collect();
        let s = pair_stats(&flat, PairMode::Diff, 10).unwrap();
        assert_eq!(s.z, None, "标准差为 0 时 z 无定义");

        // B 恒定 → β 无从估计；A 恒定 → 残差无波动，OLS 给出 β=0 被剔除。
        let b_const: Vec<(f64, f64)> = (0..12).map(|i| (3000.0 + i as f64, 3000.0)).collect();
        assert!(pair_stats(&b_const, PairMode::Ols, 10).is_none());
        let a_const: Vec<(f64, f64)> = (0..12).map(|i| (3000.0, 3000.0 + i as f64)).collect();
        assert!(
            pair_stats(&a_const, PairMode::Ols, 10).is_none(),
            "β<=0 应观望"
        );
        assert!(
            pair_stats(&a_const, PairMode::Diff, 10).is_some(),
            "Diff 不受 β 影响"
        );
    }

    #[test]
    fn pair_stats_ols_recovers_beta_and_residual() {
        // A = 2B + e：B 在 3000/3010 交替，e 以 4 根为周期取 0/+10/0/-10。
        // 20 根连续窗口恰好覆盖每个残差类 5 次，e 与 B 严格正交，β 应精确回到 2。
        let pairs: Vec<(f64, f64)> = (0..24u32)
            .map(|i| {
                let b = 3000.0 + (i % 2) as f64 * 10.0;
                let e = match i % 4 {
                    1 => 10.0,
                    3 => -10.0,
                    _ => 0.0,
                };
                (2.0 * b + e, b)
            })
            .rev() // 最新在前
            .collect();
        let s = pair_stats(&pairs, PairMode::Ols, 20).unwrap();
        assert!((s.beta - 2.0).abs() < 1e-9, "β 应为 2，实际 {}", s.beta);
        // 当前样本是 i=23：e = -10，残差即 e。
        assert!(
            (s.value + 10.0).abs() < 1e-9,
            "残差应为 -10，实际 {}",
            s.value
        );
        assert_eq!(s.z.unwrap().signum(), -1.0);

        // Diff 口径在同一份数据上 β 固定 1，价差随 B 一起走。
        let d = pair_stats(&pairs, PairMode::Diff, 20).unwrap();
        assert_eq!(d.beta, 1.0);
        assert!((d.value - (pairs[0].0 - pairs[0].1)).abs() < 1e-12);
    }

    #[test]
    fn half_life_detects_mean_reversion() {
        // 严格一阶自回归 r_t = 0.5 r_{t-1}，回归斜率 γ = -0.5，
        // 按 -ln2/γ 的指数衰减口径半衰期 = ln2/0.5 ≈ 1.386 根。
        let mut series = vec![100.0f64];
        for _ in 0..60 {
            let next = 0.5 * *series.last().unwrap();
            series.push(next);
        }
        let hist: Vec<(f64, f64)> = series.iter().rev().map(|v| (*v, 0.0)).collect();
        let hl = half_life(&hist, 1.0).unwrap();
        assert!(
            (hl - (2.0f64).ln() / 0.5).abs() < 0.05,
            "半衰期应约 ln2/0.5，实际 {hl}"
        );

        // 随机游走式单调发散：γ >= 0，估不出半衰期。
        let trend: Vec<(f64, f64)> = (0..40u32).map(|i| (3000.0 + i as f64, 0.0)).rev().collect();
        assert!(half_life(&trend, 1.0).is_none());
        assert!(half_life(&hist[..2], 1.0).is_none(), "样本太少");
    }

    #[test]
    fn ledger_counts_synced_bars_from_zero() {
        let mut l = PairLedger::default();
        assert_eq!(l.on_evaluate(dt(0), false), 0, "空仓不计数");
        assert_eq!(l.on_evaluate(dt(1), true), 0, "建仓当根算 0");
        assert_eq!(l.on_evaluate(dt(2), true), 1);
        assert_eq!(l.on_evaluate(dt(3), true), 2);
        assert_eq!(
            l.on_evaluate(dt(3), true),
            2,
            "同一时间戳的第二条腿不重复计数"
        );
        assert_eq!(l.on_evaluate(dt(4), false), 0, "平仓后清零");
        assert_eq!(l.on_evaluate(dt(5), true), 0, "再开仓重新计时");
    }

    fn inputs<'a>(signal: f64, holding: bool, risk: &'a PairRisk) -> PairInputs<'a> {
        PairInputs {
            signal,
            edge: signal.abs(),
            half_life: Some(5.0),
            entry: 2.0,
            exit: 0.5,
            holding,
            orphan: false,
            bars_held: 0,
            cooldown_left: 0,
            beta_drift: None,
            coint_t: None,
            pair_pnl: None,
            risk,
        }
    }

    #[test]
    fn action_thresholds_and_direction() {
        let risk = PairRisk::default();
        assert_eq!(
            pair_action(&inputs(2.0, false, &risk)),
            PairAction::Open { a_long: false },
            "价差偏高 → 卖 A 买 B"
        );
        assert_eq!(
            pair_action(&inputs(-2.5, false, &risk)),
            PairAction::Open { a_long: true }
        );
        assert_eq!(pair_action(&inputs(1.9, false, &risk)), PairAction::Idle);
        assert_eq!(
            pair_action(&inputs(0.4, true, &risk)),
            PairAction::Close(CloseReason::Revert)
        );
        assert_eq!(pair_action(&inputs(0.6, true, &risk)), PairAction::Idle);
        assert_eq!(
            pair_action(&inputs(5.0, true, &risk)),
            PairAction::Idle,
            "持仓中不因信号继续放大而重复开仓"
        );
    }

    #[test]
    fn action_orphan_beats_everything() {
        let risk = PairRisk::default();
        let mut i = inputs(0.0, true, &risk);
        i.orphan = true;
        assert_eq!(pair_action(&i), PairAction::Reconcile, "单腿挂起优先处理");
    }

    #[test]
    fn action_risk_gates() {
        let stop = PairRisk {
            stop: 3.0,
            ..PairRisk::default()
        };
        assert_eq!(
            pair_action(&inputs(3.5, true, &stop)),
            PairAction::Close(CloseReason::Stop)
        );

        let hold = PairRisk {
            max_hold: 2,
            ..PairRisk::default()
        };
        let mut i = inputs(1.0, true, &hold);
        i.bars_held = 2;
        assert_eq!(
            pair_action(&i),
            PairAction::Close(CloseReason::Timeout),
            "未回归但超时也要走"
        );

        let edge = PairRisk {
            min_edge: 50.0,
            ..PairRisk::default()
        };
        let mut i = inputs(4.0, false, &edge);
        i.edge = 10.0;
        assert_eq!(pair_action(&i), PairAction::Idle, "毛利盖不住成本就不开");

        let slow = PairRisk {
            max_half_life: 3,
            ..PairRisk::default()
        };
        assert_eq!(
            pair_action(&inputs(4.0, false, &slow)),
            PairAction::Idle,
            "半衰期 5 > 3 不开仓"
        );
        let mut i = inputs(4.0, false, &slow);
        i.half_life = None;
        assert_eq!(pair_action(&i), PairAction::Idle, "估不出半衰期也不开仓");
    }

    #[test]
    fn exit_zero_means_revert_exit_disabled() {
        let risk = PairRisk::default();
        let mut i = inputs(0.0, true, &risk);
        i.exit = 0.0;
        assert_eq!(
            pair_action(&i),
            PairAction::Idle,
            "exit=0 表示只靠止损/超时出场"
        );
    }

    #[test]
    fn orders_are_emitted_per_leg_direction() {
        let a: InstrumentId = "SHFE.rb".parse().unwrap();
        let b: InstrumentId = "SHFE.hc".parse().unwrap();
        let ctx = StrategyCtx::new();

        open_pair(&ctx, &a, 2, &b, 1, false);
        let orders = ctx.drain_orders();
        assert_eq!(orders.len(), 2);
        assert_eq!(orders[0].instrument, a);
        assert_eq!(orders[0].direction, yixin_core::Direction::Sell);
        assert_eq!(orders[0].qty, 2);
        assert_eq!(orders[1].direction, yixin_core::Direction::Buy);
        assert_eq!(orders[1].qty, 1);

        // 平仓只动有持仓的腿：B 腿为空时不应产生 0 手废单。
        let pos_a = PositionView {
            instrument: a.clone(),
            long: 0,
            short: 2,
            avg_price_long: 0.0,
            avg_price_short: 3000.0,
        };
        let pos_b = PositionView {
            instrument: b.clone(),
            long: 1,
            short: 0,
            avg_price_long: 3000.0,
            avg_price_short: 0.0,
        };
        close_pair(&ctx, &a, &pos_a, &b, &pos_b);
        let orders = ctx.drain_orders();
        assert_eq!(orders.len(), 2);
        assert!(orders.iter().all(|o| o.qty > 0));
        assert_eq!(orders[0].direction, yixin_core::Direction::Buy);

        let empty = PositionView {
            instrument: b.clone(),
            long: 0,
            short: 0,
            avg_price_long: 0.0,
            avg_price_short: 0.0,
        };
        close_pair(&ctx, &a, &empty, &b, &empty);
        assert!(ctx.drain_orders().is_empty());
    }

    #[test]
    fn sync_gate_requires_equal_timestamps() {
        let a: InstrumentId = "SHFE.rb".parse().unwrap();
        let b: InstrumentId = "SHFE.hc".parse().unwrap();
        let ctx = ctx_with(&[(&a, &[(0, 3000.0), (1, 3010.0)]), (&b, &[(0, 2900.0)])]);
        assert!(!legs_in_sync(&ctx, &a, &b), "B 腿还停在上一根");
        feed(&ctx, &b, 1, 3001.0);
        assert!(legs_in_sync(&ctx, &a, &b));
    }

    #[test]
    fn entry_is_blocked_inside_stop_zone() {
        let risk = PairRisk {
            stop: 3.0,
            ..PairRisk::default()
        };
        // |z| 已越过止损线时开仓，等于主动开在必损区间：下一根就会被止损打掉。
        assert_eq!(pair_action(&inputs(3.2, false, &risk)), PairAction::Idle);
        assert_eq!(pair_action(&inputs(-3.2, false, &risk)), PairAction::Idle);
        // 止损线以内的正常偏离照开。
        assert_eq!(
            pair_action(&inputs(2.5, false, &risk)),
            PairAction::Open { a_long: false }
        );
    }

    #[test]
    fn cooldown_blocks_entry_until_expired() {
        let risk = PairRisk {
            stop: 3.0,
            cooldown: 2,
            ..PairRisk::default()
        };
        let mut i = inputs(2.5, false, &risk);
        i.cooldown_left = 1;
        assert_eq!(pair_action(&i), PairAction::Idle, "冷却未走完不开仓");
        i.cooldown_left = 0;
        assert_eq!(pair_action(&i), PairAction::Open { a_long: false });
    }

    #[test]
    fn ledger_arms_cooldown_on_stop_and_counts_down_flat() {
        let mut l = PairLedger::default();
        l.after_action(true, &PairAction::Close(CloseReason::Stop), 2);
        assert_eq!(l.cooldown_left(), 2, "止损当根上闸");
        l.after_action(false, &PairAction::Idle, 2);
        assert_eq!(l.cooldown_left(), 1);
        l.after_action(false, &PairAction::Idle, 2);
        assert_eq!(l.cooldown_left(), 0);
        l.after_action(true, &PairAction::Idle, 2);
        assert_eq!(l.cooldown_left(), 0, "持仓中不保留冷却");
        l.after_action(true, &PairAction::Close(CloseReason::Revert), 2);
        assert_eq!(l.cooldown_left(), 0, "只有止损才上冷却");
    }

    /// 灌一根带持仓的 bar（断腿场景需要看到已有持仓）。
    fn feed_pos(ctx: &StrategyCtx, id: &InstrumentId, minute: u32, close: f64, pos: &[Position]) {
        let px = Price::from_f64(close, 1.0);
        let bar = Bar::new(
            id.clone(),
            NaiveDate::from_ymd_opt(2026, 11, 13).unwrap(),
            dt(minute),
            px,
            px,
            px,
            px,
            1,
            1,
        );
        ctx.begin_bar(&bar, pos, Account::new(Money::ZERO));
    }

    #[test]
    fn repair_resends_missing_leg_then_flattens() {
        let a: InstrumentId = "SHFE.rb".parse().unwrap();
        let b: InstrumentId = "SHFE.hc".parse().unwrap();
        let ctx = StrategyCtx::new();
        // 价差 0/10 交替制造方差，最后一根跳到 100 触发开仓。
        for (m, s) in [0.0, 10.0, 0.0, 10.0, 0.0, 100.0].iter().enumerate() {
            feed(&ctx, &a, m as u32, 3000.0 + s);
            feed(&ctx, &b, m as u32, 3000.0);
        }
        let mut core = PairCore::new(
            a.clone(),
            b.clone(),
            PairMode::Diff,
            PriceSpace::Linear,
            Some(5),
            PairRisk {
                repair_bars: 1,
                ..PairRisk::default()
            },
        );
        let d = core.evaluate(&ctx, 2.0, 0.5).expect("应能评估");
        assert_eq!(
            d.action,
            PairAction::Open { a_long: false },
            "价差偏高应卖 A 买 B"
        );
        core.record_open(false, 1, 1);

        // 下一根：A 腿已成交 1 手空单，B 腿未成交 → 先按意图补 B 腿。
        let mut short_a = Position::new(a.clone(), Side::Short);
        short_a.today_qty = 1;
        feed_pos(&ctx, &a, 6, 3100.0, &[short_a.clone()]);
        feed_pos(&ctx, &b, 6, 3000.0, &[short_a.clone()]);
        let d = core.evaluate(&ctx, 2.0, 0.5).expect("应能评估");
        assert_eq!(
            d.action,
            PairAction::Repair {
                missing_a: false,
                long: true,
                qty: 1
            },
            "应按建仓意图补回 B 腿"
        );

        // 再下一根仍只有一腿：补单额度用完，转强平，不留裸敞口。
        feed_pos(&ctx, &a, 7, 3120.0, &[short_a.clone()]);
        feed_pos(&ctx, &b, 7, 3000.0, &[short_a]);
        let d = core.evaluate(&ctx, 2.0, 0.5).expect("应能评估");
        assert_eq!(d.action, PairAction::Reconcile, "补不上就强平");
    }

    #[test]
    fn risk_still_fires_when_legs_desync() {
        // B 腿停在 5 分（模拟停牌/断流），A 腿已走到 6 分且价差拉到 100：
        // 信号评估被同步闸门挡住，但持仓止损必须照常触发。
        let a: InstrumentId = "SHFE.rb".parse().unwrap();
        let b: InstrumentId = "SHFE.hc".parse().unwrap();
        let ctx = StrategyCtx::new();
        let mut short_a = Position::new(a.clone(), Side::Short);
        short_a.today_qty = 1;
        let mut long_b = Position::new(b.clone(), Side::Long);
        long_b.today_qty = 1;
        let pos = [short_a, long_b];
        for m in 0..6u32 {
            feed_pos(&ctx, &a, m, 3000.0, &pos);
            feed_pos(&ctx, &b, m, 3000.0, &pos);
        }
        feed_pos(&ctx, &a, 6, 3100.0, &pos);

        let mut core = PairCore::new(
            a,
            b,
            PairMode::Diff,
            PriceSpace::Linear,
            None,
            PairRisk {
                stop: 50.0,
                ..PairRisk::default()
            },
        );
        assert!(
            core.evaluate(&ctx, 50.0, 15.0).is_none(),
            "失步时不应做信号评估"
        );
        let check = core.evaluate_risk(&ctx).expect("持仓必须仍被风控看到");
        assert_eq!(check.action, PairAction::Close(CloseReason::Stop));
        assert!(check.stale_bars >= 1);
        assert!(check.value.unwrap_or_default() >= 50.0);
    }

    #[test]
    fn in_flight_leg_is_not_treated_as_rejected() {
        // 一腿成交、另一腿还挂在盘上：既不能补腿也不能强平，
        // 否则补单会与随后到达的成交叠加成反向裸腿。
        let a: InstrumentId = "SHFE.rb".parse().unwrap();
        let b: InstrumentId = "SHFE.hc".parse().unwrap();
        let ctx = StrategyCtx::new();
        let mut short_a = Position::new(a.clone(), Side::Short);
        short_a.today_qty = 1;
        let pos = [short_a];
        feed_pos(&ctx, &a, 0, 3000.0, &pos);
        feed_pos(&ctx, &b, 0, 3000.0, &pos);

        let mut core = PairCore::new(
            a.clone(),
            b.clone(),
            PairMode::Diff,
            PriceSpace::Linear,
            None,
            PairRisk {
                repair_bars: 1,
                ..PairRisk::default()
            },
        );
        core.record_open(false, 1, 1); // 卖 A 买 B

        ctx.set_active_orders(vec![OrderView {
            id: 7,
            instrument: b.clone(),
            direction: Direction::Buy,
            offset: Offset::Open,
            qty: 1,
            filled_qty: 0,
            status: OrderStatus::Accepted,
        }]);
        let d = core.evaluate(&ctx, 50.0, 15.0).expect("应能评估");
        assert_eq!(d.action, PairAction::Idle, "在途单不算断腿");

        // 委托撤掉后，才按建仓意图补回 B 腿。
        ctx.set_active_orders(Vec::new());
        let d = core.evaluate(&ctx, 50.0, 15.0).expect("应能评估");
        assert_eq!(
            d.action,
            PairAction::Repair {
                missing_a: false,
                long: true,
                qty: 1
            }
        );
    }

    #[test]
    fn cost_edge_counts_fees_and_requires_specs_for_slippage() {
        let a: InstrumentId = "SHFE.rb".parse().unwrap();
        let b: InstrumentId = "SHFE.hc".parse().unwrap();
        let ctx = StrategyCtx::new();
        feed(&ctx, &a, 0, 3000.0);
        feed(&ctx, &b, 0, 3000.0);

        let core = PairCore::new(
            a,
            b,
            PairMode::Diff,
            PriceSpace::Linear,
            None,
            PairRisk {
                min_edge: 10.0,
                slippage_ticks: 2,
                fee_per_lot: 3.0,
                ..PairRisk::default()
            },
        );
        // 手续费按"两腿 × 开平"四次计入：4 × 3 = 12 个价格单位。
        // 缺合约规格时滑点无法换算，只按手续费计。
        assert!((core.cost_edge(&ctx) - 12.0).abs() < 1e-9);

        let free = PairCore::new(
            "SHFE.rb".parse().unwrap(),
            "SHFE.hc".parse().unwrap(),
            PairMode::Diff,
            PriceSpace::Linear,
            None,
            PairRisk::default(),
        );
        assert_eq!(free.cost_edge(&ctx), 0.0, "全零成本不抬高门槛");
    }

    #[test]
    fn same_side_legs_are_treated_as_broken_hedge() {
        let a: InstrumentId = "SHFE.rb".parse().unwrap();
        let b: InstrumentId = "SHFE.hc".parse().unwrap();
        let ctx = StrategyCtx::new();
        for (m, s) in [0.0, 10.0, 0.0, 10.0, 0.0].iter().enumerate() {
            feed(&ctx, &a, m as u32, 3000.0 + s);
            feed(&ctx, &b, m as u32, 3000.0);
        }
        let mut core = PairCore::new(
            a.clone(),
            b.clone(),
            PairMode::Diff,
            PriceSpace::Linear,
            Some(3),
            PairRisk {
                repair_bars: 0,
                ..PairRisk::default()
            },
        );
        // 两腿同时做多：名义上"有仓"，实际是对冲失效的方向性敞口。
        let mut long_a = Position::new(a.clone(), Side::Long);
        long_a.today_qty = 1;
        let mut long_b = Position::new(b.clone(), Side::Long);
        long_b.today_qty = 1;
        feed_pos(&ctx, &a, 5, 3000.0, &[long_a.clone(), long_b.clone()]);
        feed_pos(&ctx, &b, 5, 3000.0, &[long_a, long_b]);
        let d = core.evaluate(&ctx, 2.0, 0.5).expect("应能评估");
        assert_eq!(d.action, PairAction::Reconcile, "同向双腿要当成断腿处理");
    }

    /* ------------------- 对冲手数与成本口径（回归基线） ------------------- */

    /// 测试用合约规格源：只关心乘数与 tick。
    struct TestSpecs(Vec<yixin_core::InstrumentSpec>);

    impl yixin_core::SpecSource for TestSpecs {
        fn spec(&self, id: &InstrumentId) -> Option<yixin_core::InstrumentSpec> {
            self.0.iter().find(|s| &s.id == id).cloned()
        }
    }

    fn spec_of(id: &str, multiplier: i64, tick: f64) -> yixin_core::InstrumentSpec {
        yixin_core::InstrumentSpec {
            id: id.parse().unwrap(),
            name: id.to_string(),
            tick_size: tick,
            multiplier,
            margin_rate: 0.1,
            commission_open: yixin_core::CommissionRate::Ratio(0.0001),
            commission_close: yixin_core::CommissionRate::Ratio(0.0001),
            commission_close_today: None,
            session: Vec::new(),
            price_limit_pct: 0.0,
            option: None,
        }
    }

    /// 带合约规格与两腿收盘价的上下文（成本与乘数换算都需要 spec）。
    fn priced_ctx(mult_a: i64, mult_b: i64) -> StrategyCtx {
        let a: InstrumentId = "SHFE.rb".parse().unwrap();
        let b: InstrumentId = "SHFE.hc".parse().unwrap();
        let ctx = StrategyCtx::with_specs(std::sync::Arc::new(TestSpecs(vec![
            spec_of("SHFE.rb", mult_a, 1.0),
            spec_of("SHFE.hc", mult_b, 1.0),
        ])));
        feed(&ctx, &a, 0, 3000.0);
        feed(&ctx, &b, 0, 3000.0);
        ctx
    }

    fn core_with(space: PriceSpace, risk: PairRisk) -> PairCore {
        PairCore::new(
            "SHFE.rb".parse().unwrap(),
            "SHFE.hc".parse().unwrap(),
            PairMode::Diff,
            space,
            None,
            risk,
        )
    }

    #[test]
    fn hedge_pair_keeps_the_position_neutral_in_beta() {
        // 价差是 A - βB：要复现它，B 腿敞口必须是 A 腿的 β 倍。
        // 写成 q_a = β·q_b（旧实现）在 β=2 时持有的是 2A-B，方向性敞口差 β² 倍。
        let ctx = priced_ctx(10, 10);
        let core = core_with(PriceSpace::Linear, PairRisk::default());
        assert_eq!(core.hedge_pair(&ctx, 2.0, 1, 0), (1, 2), "β=2 → 1A:2B");
        assert_eq!(core.hedge_pair(&ctx, 0.5, 1, 0), (2, 1), "β=0.5 → 2A:1B");
        assert_eq!(core.hedge_pair(&ctx, 1.0, 3, 0), (3, 3), "β=1 保持 1:1");

        // 盈亏口径校验：ΔA = β·ΔB 时组合盈亏应为 0（各 10 元/手）。
        let (lots_a, lots_b) = core.hedge_pair(&ctx, 2.0, 1, 0);
        let pnl = lots_a as f64 * 10.0 * (2.0 * 5.0) - lots_b as f64 * 10.0 * 5.0;
        assert!(pnl.abs() < 1e-9, "β 对冲应中性，实际 {pnl}");
    }

    #[test]
    fn hedge_pair_normalizes_multipliers() {
        // A 乘数 10、B 乘数 20：1 手 A 的名义只有半手 B，1:1 手数不是对冲。
        let ctx = priced_ctx(10, 20);
        let core = core_with(PriceSpace::Linear, PairRisk::default());
        assert_eq!(core.hedge_pair(&ctx, 1.0, 1, 0), (2, 1));
    }

    #[test]
    fn hedge_pair_caps_both_legs_without_flipping_the_ratio() {
        let ctx = priced_ctx(10, 10);
        let core = core_with(PriceSpace::Linear, PairRisk::default());
        // β=9 且单腿上限定 5：两腿同步缩，不会因为只截一腿把比率放大 9 倍。
        let (lots_a, lots_b) = core.hedge_pair(&ctx, 9.0, 1, 5);
        assert!(
            lots_a <= 5 && lots_b <= 5,
            "两腿都要在上限内：{lots_a}/{lots_b}"
        );
        let ratio = lots_b as f64 / lots_a as f64;
        assert!(
            (ratio - 9.0).abs() / 9.0 < 0.6,
            "截断后比率尽量保留，实际 {ratio}"
        );
    }

    #[test]
    fn hedge_pair_falls_back_to_notional_when_beta_invalid() {
        let ctx = priced_ctx(10, 20);
        let core = core_with(PriceSpace::Linear, PairRisk::default());
        // 预热不足/相关性翻转时 β 不可用：退回 1:1 名义对齐，而不是放大敞口。
        assert_eq!(core.hedge_pair(&ctx, 0.0, 1, 0), (2, 1));
        assert_eq!(core.hedge_pair(&ctx, f64::NAN, 1, 0), (2, 1));
    }

    #[test]
    fn cost_edge_uses_log_units_in_log_space() {
        // 对数口径价差是 lnA - βlnB，成本必须折算成对数收益率：
        // 否则价格点(≈4)远大于对数偏离(≈0.01)，策略永远不进场。
        let ctx = priced_ctx(10, 10);
        let risk = PairRisk {
            slippage_ticks: 1,
            ..PairRisk::default()
        };
        let linear_edge = core_with(PriceSpace::Linear, risk).cost_edge(&ctx);
        assert!((linear_edge - 4.0).abs() < 1e-9, "线性：40 元 / 乘数 10");
        let log_edge = core_with(PriceSpace::Log, risk).cost_edge(&ctx);
        assert!(
            (log_edge - linear_edge / 3000.0).abs() < 1e-12,
            "对数：价格点 / A 腿价格"
        );
        assert!(log_edge < 0.01, "对数口径成本应在 1% 量级以内");
    }

    #[test]
    fn adf_rejects_unit_root_and_accepts_mean_reversion() {
        // 严格 AR(1)：r_t = 0.5·r_{t-1}，γ=-0.5，t 值应显著为负（拒绝单位根）。
        let mut series = vec![100.0f64];
        for _ in 0..60 {
            let next = 0.5 * *series.last().unwrap();
            series.push(next);
        }
        let reversion: Vec<(f64, f64)> = series.iter().rev().map(|v| (*v, 0.0)).collect();
        let hl = half_life(&reversion, 1.0);
        assert!(hl.is_some());
        let t = adf_tstat_hist(&reversion, 1.0).expect("AR(1) 应有 t 值");
        assert!(t < -3.0, "均值回归序列的 ADF t 应显著为负，实际 {t}");

        // 单调趋势（单位根/不回归）：γ≈0，t 不足以拒绝单位根。
        let trend: Vec<(f64, f64)> = (0..40u32).map(|i| (3000.0 + i as f64, 0.0)).rev().collect();
        assert!(half_life(&trend, 1.0).is_none(), "趋势序列估不出半衰期");
        assert!(
            adf_tstat_hist(&trend, 1.0).is_none_or(|t| t > -2.86),
            "趋势序列不应通过 5% 协整门禁"
        );
    }

    #[test]
    fn coint_gate_blocks_entries_without_significance() {
        let risk = PairRisk {
            coint_t: -2.86,
            ..PairRisk::default()
        };
        let mut i = inputs(2.5, false, &risk);
        i.coint_t = Some(-3.5);
        assert_eq!(pair_action(&i), PairAction::Open { a_long: false });
        i.coint_t = Some(-1.2);
        assert_eq!(pair_action(&i), PairAction::Idle, "t 不显著不开仓");
        i.coint_t = None;
        assert_eq!(pair_action(&i), PairAction::Idle, "估不出 t 也按不通过处理");

        // 已有仓位不受协整门禁影响：止损照常。
        let stop = PairRisk {
            stop: 4.0,
            coint_t: -2.86,
            ..PairRisk::default()
        };
        let mut h = inputs(5.0, true, &stop);
        h.coint_t = Some(-0.5);
        assert_eq!(pair_action(&h), PairAction::Close(CloseReason::Stop));
    }

    #[test]
    fn beta_drift_blocks_new_entries_only() {
        let risk = PairRisk {
            beta_drift: 0.3,
            ..PairRisk::default()
        };
        let mut i = inputs(2.5, false, &risk);
        i.beta_drift = Some(0.5);
        assert_eq!(pair_action(&i), PairAction::Idle, "β 跳变期不开新仓");
        i.beta_drift = Some(0.1);
        assert_eq!(pair_action(&i), PairAction::Open { a_long: false });

        // 已有仓位不受 β 漂移影响：止损照常生效，否则会把风险敞口冻住。
        let stop_risk = PairRisk {
            stop: 4.0,
            beta_drift: 0.3,
            ..PairRisk::default()
        };
        let mut h = inputs(5.0, true, &stop_risk);
        h.beta_drift = Some(0.9);
        assert_eq!(pair_action(&h), PairAction::Close(CloseReason::Stop));
    }

    #[test]
    fn kill_switch_beats_signal_exit_and_arms_cooldown() {
        let risk = PairRisk {
            max_loss: 500.0,
            ..PairRisk::default()
        };
        // 价差已回归（本应止盈），但两腿浮亏合计已熔断：钱亏穿了，先离场。
        let mut i = inputs(0.1, true, &risk);
        i.pair_pnl = Some(-600.0);
        assert_eq!(pair_action(&i), PairAction::Close(CloseReason::KillSwitch));

        // 浮亏未到上限：信号口径照常。
        i.pair_pnl = Some(-499.0);
        assert_eq!(pair_action(&i), PairAction::Close(CloseReason::Revert));

        // 浮盈正常持仓：信号在平仓阈值之外、又不触发熔断。
        let mut i = inputs(1.0, true, &risk);
        i.pair_pnl = Some(120.0);
        assert_eq!(pair_action(&i), PairAction::Idle);

        // 缺行情（None）时不触发熔断——宁可漏报也不能拿半个账本判死刑。
        i.pair_pnl = None;
        assert_eq!(pair_action(&i), PairAction::Idle);

        // 熔断与止损一样要上冷却。
        let mut l = PairLedger::default();
        l.after_action(true, &PairAction::Close(CloseReason::KillSwitch), 3);
        assert_eq!(l.cooldown_left(), 3, "熔断当根上闸");
    }

    #[test]
    fn pair_money_sums_legs_pnl_and_margin() {
        // A 腿空 2 手 @3000、B 腿多 1 手 @3000，最新价 A=2980/B=3010，
        // 乘数均为 10、保证金率 10%：
        // 浮盈 = (2980-3000)×(-2×10) + (3010-3000)×(1×10) = 400 + 100 = 500；
        // 保证金 = 2×10×2980×0.1 + 1×10×3010×0.1 = 5960 + 3010 = 8970。
        let a: InstrumentId = "SHFE.rb".parse().unwrap();
        let b: InstrumentId = "SHFE.hc".parse().unwrap();
        let ctx = StrategyCtx::with_specs(std::sync::Arc::new(TestSpecs(vec![
            spec_of("SHFE.rb", 10, 1.0),
            spec_of("SHFE.hc", 10, 1.0),
        ])));
        let mut short_a = Position::new(a.clone(), Side::Short);
        short_a.avg_price = 3000.0;
        short_a.today_qty = 2;
        let mut long_b = Position::new(b.clone(), Side::Long);
        long_b.avg_price = 3000.0;
        long_b.today_qty = 1;
        // begin_bar 会整体替换仓位快照（引擎每根 bar 传全量仓位），两腿都要喂。
        let pos = [short_a, long_b];
        feed_pos(&ctx, &a, 0, 2980.0, &pos);
        feed_pos(&ctx, &b, 0, 3010.0, &pos);

        let core = core_with(PriceSpace::Linear, PairRisk::default());
        let m = core.pair_money(&ctx).expect("有仓且规格齐全");
        assert!(
            (m.pnl - 500.0).abs() < 1e-9,
            "浮盈应 500 元，实际 {}",
            m.pnl
        );
        assert!(
            (m.margin - 8970.0).abs() < 1e-9,
            "保证金应 8970 元，实际 {}",
            m.margin
        );

        // 空仓时没有组合资金视图。
        let empty = ctx_with(&[(&a, &[(0, 3000.0)]), (&b, &[(0, 3000.0)])]);
        assert!(core.pair_money(&empty).is_none());
    }

    #[test]
    fn pair_stats_with_beta_overrides_mode_estimate() {
        // A = 2B + 小噪声：覆盖 β=2 时统计基于 a−2b；非法覆盖应被拒绝。
        let mut pairs: Vec<(f64, f64)> = Vec::new();
        let mut seed = 7.0_f64;
        for i in 0..31usize {
            seed = (seed * 1103515245.0 + 12345.0).rem_euclid(1000.0);
            let noise = (seed / 1000.0 - 0.5) * 4.0;
            let b = 100.0 + i as f64;
            pairs.push((2.0 * b + noise, b));
        }
        pairs.reverse();

        let with = pair_stats_with_beta(&pairs, PairMode::Diff, 30, Some(2.0)).unwrap();
        assert!((with.beta - 2.0).abs() < 1e-9, "覆盖 β 应原样生效");
        assert!(pair_stats_with_beta(&pairs, PairMode::Diff, 30, Some(0.0)).is_none());
        assert!(pair_stats_with_beta(&pairs, PairMode::Diff, 30, Some(-1.0)).is_none());
        assert!(pair_stats_with_beta(&pairs, PairMode::Diff, 30, Some(f64::NAN)).is_none());
        let plain = pair_stats_with_beta(&pairs, PairMode::Diff, 30, None).unwrap();
        assert!((plain.beta - 1.0).abs() < 1e-9, "无覆盖时 Diff 回退 β=1");
    }

    #[test]
    fn kalman_beta_converges_and_tracks_regime_change() {
        // A = 2B：30 根后收敛到 2 附近；随后关系变 0.5，估计器应跟随。
        let mut k = KalmanBeta::new(0.01);
        for i in 1..=30i64 {
            let b = 10.0 + i as f64 * 0.1;
            k.update(2.0 * b, b);
        }
        assert!(
            (k.beta() - 2.0).abs() < 0.2,
            "应收敛到 2 附近，实际 {}",
            k.beta()
        );
        for i in 1..=40i64 {
            let b = 10.0 + i as f64 * 0.1;
            k.update(0.5 * b, b);
        }
        assert!(
            (k.beta() - 0.5).abs() < 0.15,
            "结构变化后应跟随到 0.5，实际 {}",
            k.beta()
        );

        // B≈0 的无效样本应被跳过，不污染估计。
        let mut k2 = KalmanBeta::new(0.01);
        for _ in 0..20 {
            k2.update(1.0, 0.0);
        }
        assert!((k2.beta() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn evaluate_uses_b_weight_for_diff_pricing() {
        // 价差 = A − 2B：A=4560, B=3000 → v=−1440，β 报告为比例本身。
        let a: InstrumentId = "SHFE.rb".parse().unwrap();
        let b: InstrumentId = "SHFE.hc".parse().unwrap();
        let ctx = ctx_with(&[(&a, &[(0, 4560.0)]), (&b, &[(0, 3000.0)])]);
        let mut core = PairCore::new(
            a,
            b,
            PairMode::Diff,
            PriceSpace::Linear,
            None,
            PairRisk::default(),
        )
        .with_b_weight(2.0);
        let d = core
            .evaluate(&ctx, 10.0, 1.0)
            .expect("固定阈值口径直接出信号");
        assert!(
            (d.value - (-1440.0)).abs() < 1e-9,
            "价差应为 A−2B，实际 {}",
            d.value
        );
        assert!((d.beta - 2.0).abs() < 1e-9, "β 应报告对冲比例");
        assert!(matches!(d.action, PairAction::Open { .. }));
    }
}
