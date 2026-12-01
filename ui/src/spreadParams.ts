import type {
  BacktestRequest,
  SpreadPreviewRequest,
  StrategyRef,
} from "./types";

/** 价差套利模式：固定比例 1:1、协整 OLS、固定价差阈值。 */
export type SpreadMode = "diff" | "ols" | "fixed";

/**
 * 套利参数：回测页、优化页、套利工作台共用同一份定义，
 * 避免三处各写一套默认值与校验。
 */
export interface SpreadParams {
  legA: string;
  legB: string;
  mode: SpreadMode;
  period: string;
  /** 统计窗口（对齐后样本数）；固定价差模式不参与策略计算。 */
  window: number;
  /** z 阈值；固定价差模式下为价差阈值。 */
  entryZ: number;
  exitZ: number;
  /** B 腿基准手数；OLS 模式下 A 腿按 β 派生。 */
  lots: number;
  /** OLS 模式单腿手数上限。 */
  maxLots: number;
  priceSpace: "linear" | "log";
  /** 反向止损：z 模式为 |z|，固定价差模式为价差；0 关闭。 */
  stop: number;
  /** 最大持仓 bar 数，0 不限。 */
  maxHold: number;
  /** 最小回归空间（价格单位），0 关闭；仅 z 模式生效。 */
  minEdge: number;
  /** 均值回归半衰期上限（bar 数），0 关闭；仅 z 模式生效。 */
  maxHalfLife: number;
  /** 止损后冷却（bar 数）：冷却期内禁止开仓，0 关闭。 */
  cooldown: number;
  /** 单组合最大浮亏（元）：两腿浮动盈亏合计跌破即熔断平仓，0 关闭。 */
  maxLoss: number;
  /** 固定价差模式的 B 腿对冲比例：价差 = A − 比例×B，1 即经典 1:1。 */
  hedgeRatio: number;
  /** OLS 模式的 Kalman 过程噪声（>0 启用流式 β），0 = 滚动 OLS。 */
  kalmanQ: number;
  from: string;
  to: string;
  initialBalance: string;
  slippage: string;
}

export const DEFAULT_SPREAD_PARAMS: SpreadParams = {
  legA: "rb",
  legB: "hc",
  mode: "diff",
  period: "1d",
  window: 60,
  entryZ: 2,
  exitZ: 0.5,
  lots: 1,
  maxLots: 5,
  priceSpace: "linear",
  stop: 0,
  maxHold: 0,
  minEdge: 0,
  maxHalfLife: 0,
  cooldown: 0,
  maxLoss: 0,
  hedgeRatio: 1,
  kalmanQ: 0,
  from: "",
  to: "",
  initialBalance: "",
  slippage: "",
};

/** 周期写法：数字 + 单位（1m / 5m / 15m / 1h / 1d / 1w / 1M）。 */
const PERIOD_PATTERN = /^\d{1,4}[mhHdwM]$/;

/**
 * 周期输入过滤：只保留数字与单位字符。
 *
 * 周期框是自由文本，中文输入法下会出现「1（」这类半成品值——后端按周期合成 K 线时
 * 会拒绝它（曾因按字节切片直接 panic），所以在输入层就把非法字符挡掉。
 */
export function sanitizePeriod(raw: string): string {
  return raw.replace(/[^0-9mhHdwM]/g, "").slice(0, 5);
}

/** 参数校验：与策略层 check_risk 同规则，非法时返回中文原因。 */
export function validateSpreadParams(p: SpreadParams): string | null {
  const legA = p.legA.trim();
  const legB = p.legB.trim();
  if (!legA || !legB) return "两腿合约都不能为空";
  if (legA === legB) return "两腿合约不能相同";
  if (!PERIOD_PATTERN.test(p.period.trim()))
    return "周期只支持 1m / 5m / 15m / 1h / 1d / 1w / 1M 这类写法";
  if (p.window < 2) return "统计窗口至少为 2";
  if (p.window > 4999) return "统计窗口不能超过 4999（行情序列上限 5000 根）";
  if (p.exitZ < 0 || p.entryZ <= p.exitZ) return "必须满足 0 <= 平仓阈值 < 开仓阈值";
  if (p.lots <= 0) return "手数必须大于 0";
  if (p.mode === "ols" && p.maxLots < p.lots) return "协整模式下手数上限不能小于 B 腿手数";
  if (p.mode === "fixed" && (!Number.isFinite(p.hedgeRatio) || p.hedgeRatio <= 0))
    return "对冲比例必须是正数（价差 = A − 比例×B）";
  if (p.mode === "ols" && (!Number.isFinite(p.kalmanQ) || p.kalmanQ < 0))
    return "Kalman 过程噪声不能为负（0 = 滚动 OLS）";
  const unit = p.mode === "fixed" ? "价差" : "Z";
  if (p.stop < 0) return "止损阈值不能为负";
  if (p.stop > 0 && p.stop <= p.entryZ)
    return `止损${unit} 必须大于开仓${unit}，否则开仓即触发`;
  if (p.maxHold === 1) return "最大持仓不能为 1 根（建仓当根就超时平仓），请用 0 或 >= 2";
  if (p.mode !== "fixed" && (p.minEdge < 0 || p.maxHalfLife < 0)) return "风控阈值不能为负";
  if (!Number.isInteger(p.cooldown) || p.cooldown < 0) return "止损冷却必须是非负整数（bar 数）";
  if (p.maxLoss < 0) return "组合熔断金额不能为负";
  return null;
}

/**
 * 两腿对冲手数：与后端 `pair::PairCore::hedge_pair` 同口径。
 *
 * 价差是 `A - βB`，要让组合盈亏复现它，B 腿敞口必须是 A 腿的 β 倍
 * （`q_b ≈ β·q_a`，q = 手数 × 乘数）。把 β 乘在 A 腿上是反向对冲：
 * β=2 时持有的是 2A-B，方向性敞口差 β² 倍。β 不可用时退回 1:1 名义对齐。
 * `lots` 是 B 腿基准手数；整数化后由 A 腿反算 B 腿，避免四舍五入拉偏比率。
 */
export function spreadHedge(
  p: SpreadParams,
  beta: number | null | undefined,
  multA = 1,
  multB = 1,
): { a: number; b: number } {
  const ma = multA > 0 ? multA : 1;
  const mb = multB > 0 ? multB : 1;
  // fixed 模式的对冲比例是显式参数；ols 模式用监控统计的 β 估计值。
  const ratio = p.mode === "fixed" ? p.hedgeRatio : beta;
  const usable =
    p.mode !== "diff" && ratio !== null && ratio !== undefined && Number.isFinite(ratio) && ratio > 0;
  const b0 = usable ? (ratio as number) : 1;
  const base = Math.max(1, Math.round(p.lots));
  let lotsA = Math.max(1, Math.round((base * mb) / (b0 * ma)));
  let lotsB = Math.max(1, Math.round((b0 * ma * lotsA) / mb));
  const cap = p.mode === "ols" ? Math.max(1, Math.round(p.maxLots)) : 0;
  if (cap > 0) {
    const peak = Math.max(lotsA, lotsB);
    if (peak > cap) {
      const scale = cap / peak;
      lotsA = Math.min(cap, Math.max(1, Math.round(lotsA * scale)));
      lotsB = Math.min(cap, Math.max(1, Math.round(lotsB * scale)));
    }
  }
  return { a: lotsA, b: lotsB };
}

/** A 腿手数（展示/估值用），口径同 {@link spreadHedge}。 */
export function spreadLegLots(
  p: SpreadParams,
  beta: number | null | undefined,
  multA = 1,
  multB = 1,
): number {
  return spreadHedge(p, beta, multA, multB).a;
}

/** 构造内置套利策略引用，回测与导出报告共用。 */
export function toSpreadStrategy(p: SpreadParams): StrategyRef {
  if (p.mode === "ols") {
    return {
      kind: "spread_ols",
      leg_a: p.legA.trim(),
      leg_b: p.legB.trim(),
      window: p.window,
      entry_z: p.entryZ,
      exit_z: p.exitZ,
      lots: p.lots,
      max_lots: p.maxLots,
      price_space: p.priceSpace,
      stop_z: p.stop,
      max_hold: p.maxHold,
      min_edge: p.minEdge,
      max_half_life: p.maxHalfLife,
      cooldown: p.cooldown,
      repair_bars: 1,
      beta_drift: 0,
      coint_t: 0,
      max_loss: p.maxLoss,
      kalman_q: p.kalmanQ,
    };
  }
  if (p.mode === "fixed") {
    return {
      kind: "spread_fixed",
      leg_a: p.legA.trim(),
      leg_b: p.legB.trim(),
      entry_spread: p.entryZ,
      exit_spread: p.exitZ,
      lots: p.lots,
      hedge_ratio: p.hedgeRatio,
      stop_spread: p.stop,
      max_hold: p.maxHold,
      cooldown: p.cooldown,
      repair_bars: 1,
      max_loss: p.maxLoss,
    };
  }
  return {
    kind: "spread",
    leg_a: p.legA.trim(),
    leg_b: p.legB.trim(),
    window: p.window,
    entry_z: p.entryZ,
    exit_z: p.exitZ,
    lots: p.lots,
    price_space: p.priceSpace,
    stop_z: p.stop,
    max_hold: p.maxHold,
    min_edge: p.minEdge,
    max_half_life: p.maxHalfLife,
    cooldown: p.cooldown,
    repair_bars: 1,
    beta_drift: 0,
    coint_t: 0,
    max_loss: p.maxLoss,
  };
}

/** 价差监控请求：比例与 Kalman 覆盖与策略同口径，监控曲线不再是两套算法。 */
export function toSpreadPreviewRequest(
  p: SpreadParams,
  overrides: Partial<SpreadPreviewRequest> = {},
): SpreadPreviewRequest {
  return {
    leg_a: p.legA.trim(),
    leg_b: p.legB.trim(),
    period: p.period || "1d",
    window: p.window,
    from: p.from || null,
    to: p.to || null,
    limit: 800,
    mode: p.mode === "ols" ? "ols" : "diff",
    price_space: p.mode === "fixed" ? null : p.priceSpace,
    hedge_ratio: p.mode === "fixed" ? p.hedgeRatio : null,
    kalman_q: p.mode === "ols" && p.kalmanQ > 0 ? p.kalmanQ : null,
    ...overrides,
  };
}

/** 回测/导出请求：A 腿作为主合约，B 腿走 instruments 列表。 */
export function toSpreadBacktestRequest(p: SpreadParams): BacktestRequest {
  return {
    instrument: p.legA.trim(),
    instruments: [p.legA.trim(), p.legB.trim()],
    period: p.period || "1d",
    strategy: toSpreadStrategy(p),
    from: p.from || null,
    to: p.to || null,
    initial_balance: p.initialBalance ? Number(p.initialBalance) : null,
    slippage_ticks: p.slippage ? Number(p.slippage) : null,
    // 套利双腿流动性差异大：默认限制到 bar 量的 10%，避免回测高估价差收益。
    max_fill_participation: 0.1,
    // 跨期对锁默认按大边保证金（1.0）计优惠；跨品种组合可按交易所规则下调。
    margin_discount: 1.0,
    params: {},
  };
}

/** 信号文案：止损优先，与策略层 pair_action 判定顺序保持一致。 */
export function spreadSignalText(p: SpreadParams, value: number): string {
  if (p.stop > 0 && Math.abs(value) >= p.stop) return "反向扩大：触发止损离场";
  if (value >= p.entryZ) return "价差偏高：卖 A、买 B";
  if (value <= -p.entryZ) return "价差偏低：买 A、卖 B";
  if (Math.abs(value) <= p.exitZ) return "回归区间：持仓可平仓";
  return "偏离未达阈值：观望";
}

/** 价差曲线的纵轴名称。 */
export function spreadLabelOf(p: SpreadParams): string {
  if (p.mode === "ols") return "残差";
  if (p.mode === "fixed") return "价差";
  return p.priceSpace === "log" ? "比值价差" : "价差";
}

/**
 * 价格空间价差：与后端 `spread_preview` 及三条内置套利策略同口径。
 * `ols` 用 A − β·B，固定价差用 A − 比例×B（beta 传比例），`log` 用 ln A − ln B。
 */
export function priceSpread(a: number, b: number, p: SpreadParams, beta = 1): number {
  if (p.mode === "ols") return a - beta * b;
  if (p.mode !== "fixed" && p.priceSpace === "log") {
    if (!(a > 0) || !(b > 0)) return Number.NaN;
    return Math.log(a) - Math.log(b);
  }
  if (p.mode === "fixed") return a - beta * b;
  return a - b;
}

/** 价差单位：比值口径无量纲，其余按腿报价单位（点）。 */
export function spreadUnitOf(p: SpreadParams): string {
  if (p.mode === "fixed") return "点";
  return p.priceSpace === "log" ? "ln 比值" : "点";
}

/** 计算口径文案：图表与图例用它说明价差是怎么算出来的，含手数与 β。 */
export function spreadCalcText(p: SpreadParams, beta: number | null, lotsA: number): string {
  const a = p.legA.trim() || "A";
  const b = p.legB.trim() || "B";
  if (p.mode === "ols") {
    const k = beta !== null && Number.isFinite(beta) ? beta.toFixed(3) : "-";
    return `${a} − ${k}×${b}（OLS 残差）· ${a} ${lotsA} 手 / ${b} ${p.lots} 手`;
  }
  if (p.mode === "fixed") {
    const ratio = Number.isFinite(p.hedgeRatio) ? p.hedgeRatio : 1;
    const left = ratio === 1 ? `${a} − ${b}` : `${a} − ${ratio}×${b}`;
    return `${left}（固定价差阈值）· ${a} ${lotsA} 手 / ${b} ${p.lots} 手`;
  }
  if (p.priceSpace === "log") return `ln ${a} − ln ${b}（比值口径）· 每腿 ${p.lots} 手`;
  return `${a} − ${b}（1:1）· 每腿 ${p.lots} 手`;
}

/** 合约是否为主力连续代码：CTP 合约代码都带月份数字，无数字即连续。 */
export function isContinuousLeg(code: string): boolean {
  const id = code.trim();
  if (!id) return false;
  const bare = id.includes(".") ? id.split(".").pop() ?? id : id;
  return !/\d/.test(bare);
}
