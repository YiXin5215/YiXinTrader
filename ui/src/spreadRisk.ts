import type { InstrumentSpec, Position, PriceLevel } from "./types";

/**
 * 组合级风控口径：pair 维度盈亏、保证金占用与产品敞口聚合。
 *
 * 与后端 `PairCore::pair_money` 同口径：单腿盈亏之和 ≠ 价差盈亏
 * （手数与乘数不同），kill switch 看的是钱而不是 z。这里全部在
 * 前端算（组合书在本地），交易所的组保优惠不在其中——显示的是足额占用。
 */

/** 产品代码：SHFE.rb2601 → rb，SHFE.rb_M（主连）→ rb。 */
export function productOf(id: string): string {
  const dot = id.indexOf(".");
  let s = dot >= 0 ? id.slice(dot + 1) : id;
  s = s.replace(/[_-]?[ML]\d*$/i, ""); // 连续合约后缀 _M / _L8
  s = s.replace(/\d+.*$/, ""); // 月份/行权价
  return s || id;
}

/** 单腿净持仓：多空合并后的符号手数与加权均价。 */
interface LegNet {
  net: number;
  avg: number;
}

/** 持仓手数 = 今仓 + 昨仓。 */
const posQty = (p: Position) => p.today_qty + p.yesterday_qty;

/** 按产品归并持仓：组合腿是主连代码时，实际持仓是具体月份合约。 */
function legNet(leg: string, positions: Position[]): LegNet {
  const prod = productOf(leg);
  let longQty = 0;
  let shortQty = 0;
  let longCost = 0;
  let shortCost = 0;
  for (const p of positions) {
    const qty = posQty(p);
    if (productOf(p.instrument) !== prod || qty <= 0) continue;
    if (p.side === "long") {
      longQty += qty;
      longCost += qty * p.avg_price;
    } else {
      shortQty += qty;
      shortCost += qty * p.avg_price;
    }
  }
  if (longQty >= shortQty) {
    const net = longQty - shortQty;
    // 纯多就是多侧均价；多空并存的对锁残留按多侧成本近似。
    const avg = net > 0 && longQty > 0 ? longCost / longQty : 0;
    return { net, avg };
  }
  return { net: -(shortQty - longQty), avg: shortCost / shortQty };
}

/** 规格查找：按产品匹配，主连腿也能找到具体合约的乘数与保证金率。 */
function specFor(leg: string, instruments: InstrumentSpec[]): InstrumentSpec | undefined {
  const prod = productOf(leg);
  return instruments.find((s) => productOf(s.id) === prod);
}

/** 单组合的资金视图：两腿浮动盈亏合计与足额保证金占用（元）。 */
export interface PairRiskView {
  /** 两腿浮动盈亏合计（元，负=亏损）；缺行情/规格/持仓时为 null。 */
  pnl: number | null;
  /** 两腿保证金占用合计（元，按最新价估算）；缺规格/行情时为 null。 */
  margin: number | null;
  /** 持仓方向：true=买价差（多A空B），false=卖价差，null=空仓。 */
  direction: boolean | null;
  /** 两腿净手数（正=多头方向），用于敞口展示。 */
  qtyA: number;
  qtyB: number;
}

export function pairRisk(
  legA: string,
  legB: string,
  positions: Position[],
  instruments: InstrumentSpec[],
  lastOf: (id: string) => number,
): PairRiskView {
  const a = legNet(legA, positions);
  const b = legNet(legB, positions);
  if (a.net === 0 && b.net === 0) {
    return { pnl: null, margin: null, direction: null, qtyA: 0, qtyB: 0 };
  }
  const specA = specFor(legA, instruments);
  const specB = specFor(legB, instruments);
  if (!specA || !specB) return { pnl: null, margin: null, direction: a.net !== 0, qtyA: a.net, qtyB: b.net };

  let pnl = 0;
  let margin = 0;
  for (const [leg, net, avg, spec] of [
    [legA, a.net, a.avg, specA],
    [legB, b.net, b.avg, specB],
  ] as const) {
    const last = lastOf(leg);
    if (net !== 0) {
      // 浮盈按净方向 × 乘数 ×（最新价 − 均价）；缺最新价时贡献 0。
      if (last > 0 && avg > 0) pnl += (last - avg) * net * spec.multiplier;
      const px = last > 0 ? last : avg;
      if (px > 0) margin += Math.abs(net) * spec.multiplier * px * (spec.margin_rate ?? 0);
    }
  }
  return {
    pnl: Number.isFinite(pnl) ? pnl : null,
    margin: Number.isFinite(margin) ? margin : null,
    direction: a.net !== 0 ? a.net > 0 : b.net > 0 ? false : null,
    qtyA: a.net,
    qtyB: b.net,
  };
}

/** 按产品聚合的账户敞口：跨组合合并同名品种，暴露真正的方向性风险。 */
export interface ProductExposure {
  product: string;
  /** 净手数（正=净多）。 */
  netQty: number;
  /** 名义市值（|手数|×乘数×最新价 合计）。 */
  notional: number;
  /** 保证金占用合计（元）。 */
  margin: number;
}

export function exposureByProduct(
  positions: Position[],
  instruments: InstrumentSpec[],
  lastOf: (id: string) => number,
): ProductExposure[] {
  const map = new Map<string, ProductExposure>();
  for (const p of positions) {
    const qty = posQty(p);
    if (qty <= 0) continue;
    const spec = instruments.find((s) => productOf(s.id) === productOf(p.instrument));
    if (!spec) continue;
    const row =
      map.get(productOf(spec.id)) ??
      ({ product: productOf(spec.id), netQty: 0, notional: 0, margin: 0 } as ProductExposure);
    const signed = p.side === "long" ? qty : -qty;
    row.netQty += signed;
    const px = lastOf(p.instrument) > 0 ? lastOf(p.instrument) : p.avg_price;
    row.notional += Math.abs(signed) * spec.multiplier * px;
    row.margin += Math.abs(signed) * spec.multiplier * px * (spec.margin_rate ?? 0);
    map.set(productOf(spec.id), row);
  }
  return [...map.values()].sort((x, y) => y.notional - x.notional);
}

/** 逐档吃单结果：均价、成交手数与深度是否覆盖目标。 */
export interface DepthFill {
  /** 吃单均价；一档都没吃到时为 null。 */
  avg: number | null;
  /** 实际吃到的手数。 */
  filled: number;
  /** 盘口深度是否覆盖目标手数（不足时只能部分成交）。 */
  enough: boolean;
}

/**
 * 按五档盘口吃 `qty` 手的 VWAP 预估：逐档吃满为止，超出深度的部分不计价。
 * 买方向传 asks、卖方向传 bids。下大单前先看 `enough`——
 * 均价与一档价差过大说明冲击成本已经不可忽略。
 */
export function depthFill(levels: PriceLevel[], qty: number): DepthFill {
  const target = Math.max(0, Math.round(qty));
  let cost = 0;
  let filled = 0;
  for (const l of levels) {
    if (filled >= target) break;
    if (l.volume <= 0 || !(l.price > 0)) continue;
    const take = Math.min(target - filled, l.volume);
    cost += take * l.price;
    filled += take;
  }
  return {
    avg: filled > 0 ? cost / filled : null,
    filled,
    enough: filled >= target,
  };
}

/**
 * 成对下单前的组合保证金预估：两腿按 `手数×乘数×最新价×保证金率` 足额合计，
 * 不计组保优惠（保守口径，实盘按交易所结算）。
 *
 * 任一**要下**的腿缺规格或最新价时返回 null——宁可不给预检数据（不拦截下单），
 * 也不能拿半个账本说"保证金不够"。
 */
export function pairMarginEstimate(
  legA: string,
  lotsA: number,
  legB: string,
  lotsB: number,
  instruments: InstrumentSpec[],
  lastOf: (id: string) => number,
): number | null {
  let total = 0;
  let any = false;
  for (const [leg, lots] of [
    [legA, lotsA],
    [legB, lotsB],
  ] as const) {
    if (!(lots > 0)) continue;
    const spec = specFor(leg, instruments);
    if (!spec) return null;
    const px = lastOf(leg);
    if (!(px > 0)) return null;
    total += lots * spec.multiplier * px * (spec.margin_rate ?? 0);
    any = true;
  }
  return any && Number.isFinite(total) ? total : null;
}

/** 可交易性预检结果：`ok` 为 false 时拦截下单，为 true 时 `reason` 仅作警示。 */
export interface Tradability {
  ok: boolean;
  /** 拦截或警示原因；可正常交易时为空串。 */
  reason: string;
}

/** 预检所需的最小行情快照：与 MdTick / LegQuote 的相关字段同形。 */
export interface TradabilityQuote {
  last: number | null;
  bid: number | null;
  ask: number | null;
  limit_up: number | null;
  limit_down: number | null;
}

/**
 * 一条腿某方向的可交易性预检：锁死板（涨停无卖盘 / 跌停无买盘）时对手盘消失。
 * - 主动腿（吃单）在该方向必然吃不到对手，追价轮空后还会触发平裸腿，直接拦截；
 * - 被动腿（挂单排队）是合法行为，只给警示，10s 超时撤单机制兑底。
 * 无行情时不拦（与保证金预检同一取向：宁可漏拦，不误拦）。
 */
export function tradabilityOf(
  q: TradabilityQuote | null,
  direction: "buy" | "sell",
  passive: boolean,
): Tradability {
  // 无行情不拦（与保证金预检同一取向：宁可漏拦，不误拦）。
  if (!q || q.last === null || !(q.last > 0)) return { ok: true, reason: "" };
  const { last, bid, ask, limit_up, limit_down } = q;
  // 锁死的本质是对手盘消失：涨停无人卖（ask 空）、跌停无人买（bid 空）。
  const hasCounter = direction === "buy" ? ask !== null && ask > 0 : bid !== null && bid > 0;
  if (hasCounter) return { ok: true, reason: "" };
  const atLimit =
    direction === "buy"
      ? limit_up !== null && last >= limit_up - 1e-9
      : limit_down !== null && last <= limit_down + 1e-9;
  const board = atLimit ? (direction === "buy" ? "涨停" : "跌停") : "对手盘";
  if (passive)
    return { ok: true, reason: `${board}无对手盘，挂单只能排队，可能等满窗口才撤单` };
  return { ok: false, reason: `${board}锁死无对手盘：主动腿追价无法成交，已阻止下单` };
}
