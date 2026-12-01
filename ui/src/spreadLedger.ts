import type { InstrumentSpec, Trade } from "./types";
import { productOf, type PairRiskView } from "./spreadRisk";

/**
 * 套利组合的本地持仓账本：按成交标签归集，解决「两个组合共用同名品种时
 * 组级盈亏/平仓归属混叠」的问题。
 *
 * 期货持仓在柜台侧只按「合约+方向」聚合，组合归属只能维护在本地：下单时
 * 给订单打 combo 标签，成交从所属订单继承标签（后端 snapshot 收口回填），
 * 这里按 tradeId 去重归集。账本持久化在 localStorage，跨会话重建；长时间
 * 离线导致的成交缺口以「组账本 vs 账户持仓」偏差的形式暴露，不做静默校正。
 */

/** 一条已归集的组合成交。 */
export interface LedgerFill {
  /** 成交编号（CTP TradeID / 本地 T 序号），去重键。 */
  id: string;
  combo: string;
  instrument: string;
  direction: "buy" | "sell";
  offset: "open" | "close" | "close_today" | "close_yesterday";
  price: number;
  qty: number;
  /** 归属交易日（夜盘已修正）；保留用于排查与按日清理。 */
  tradingDay: string | null;
}

export interface ComboLedger {
  version: 1;
  fills: LedgerFill[];
}

/** 持久化键：改结构时旧数据读不出来就落到空账本，不会报错。 */
const LEDGER_KEY = "rt.spread.ledger.v1";
/** 保留的成交条数上限：只为重建组净持仓，多日流水做截断保护。 */
const MAX_FILLS = 4_000;

let timer: number | null = null;

/** 账本写回：归集相对低频，300ms 防抖即可。 */
export function persistLedger(ledger: ComboLedger): void {
  if (timer !== null) window.clearTimeout(timer);
  timer = window.setTimeout(() => {
    timer = null;
    try {
      localStorage.setItem(LEDGER_KEY, JSON.stringify(ledger));
    } catch {
      // 隐私模式或配额不足时忽略。
    }
  }, 300);
}

function isFill(raw: unknown): raw is LedgerFill {
  if (!raw || typeof raw !== "object") return false;
  const f = raw as Partial<LedgerFill>;
  return (
    typeof f.id === "string" &&
    typeof f.combo === "string" &&
    typeof f.instrument === "string" &&
    (f.direction === "buy" || f.direction === "sell") &&
    typeof f.price === "number" &&
    typeof f.qty === "number" &&
    f.qty > 0
  );
}

/** 读取组账本；缺项/坏值逐条丢弃，整体不失败。 */
export function loadLedger(): ComboLedger {
  try {
    const raw = localStorage.getItem(LEDGER_KEY);
    if (!raw) return { version: 1, fills: [] };
    const parsed = JSON.parse(raw) as Partial<ComboLedger>;
    const fills = Array.isArray(parsed.fills) ? parsed.fills.filter(isFill) : [];
    return { version: 1, fills };
  } catch {
    return { version: 1, fills: [] };
  }
}

/**
 * 增量归集成交流水：按 tradeId 去重，只收带 combo 标签的成交。
 * 无新增时返回原对象（调用方可据此跳过渲染与写盘）。
 */
export function ingestFills(ledger: ComboLedger, fills: Trade[]): ComboLedger {
  if (fills.length === 0) return ledger;
  const seen = new Set(ledger.fills.map((f) => f.id));
  const fresh: LedgerFill[] = [];
  for (const t of fills) {
    if (!t.combo || seen.has(t.id)) continue;
    if (!(t.qty > 0) || !(t.price > 0)) continue;
    seen.add(t.id);
    fresh.push({
      id: t.id,
      combo: t.combo,
      instrument: t.instrument,
      direction: t.direction,
      offset: t.offset,
      price: t.price,
      qty: t.qty,
      tradingDay: t.trading_day ?? null,
    });
  }
  if (fresh.length === 0) return ledger;
  const merged = [...ledger.fills, ...fresh];
  return {
    version: 1,
    fills: merged.length > MAX_FILLS ? merged.slice(merged.length - MAX_FILLS) : merged,
  };
}

/** 单腿的组内持仓：多空分开记量与加权均价（同一腿可能同时有多空残留）。 */
export interface ComboLeg {
  instrument: string;
  longQty: number;
  shortQty: number;
  longAvg: number;
  shortAvg: number;
}

/** 归集成交 → 某组合的逐腿持仓（开仓加、平仓减；平仓不改开仓均价）。 */
export function comboLegsOf(ledger: ComboLedger, comboId: string): ComboLeg[] {
  const map = new Map<string, ComboLeg>();
  for (const f of ledger.fills) {
    if (f.combo !== comboId) continue;
    const leg = map.get(f.instrument) ?? {
      instrument: f.instrument,
      longQty: 0,
      shortQty: 0,
      longAvg: 0,
      shortAvg: 0,
    };
    const open = f.offset === "open";
    const buy = f.direction === "buy";
    if (open && buy) {
      leg.longAvg =
        (leg.longAvg * leg.longQty + f.price * f.qty) / (leg.longQty + f.qty);
      leg.longQty += f.qty;
    } else if (open) {
      leg.shortAvg =
        (leg.shortAvg * leg.shortQty + f.price * f.qty) / (leg.shortQty + f.qty);
      leg.shortQty += f.qty;
    } else if (buy) {
      // 买平：平空头（今昨仓的区分不影响组账本，只看净方向）。
      leg.shortQty = Math.max(0, leg.shortQty - f.qty);
    } else {
      // 卖平：平多头。
      leg.longQty = Math.max(0, leg.longQty - f.qty);
    }
    map.set(f.instrument, leg);
  }
  return [...map.values()].filter((l) => l.longQty > 0 || l.shortQty > 0);
}

/** 组内某腿的净手数（正=多），按产品匹配以兼容主连代码。 */
export function comboNetOf(ledger: ComboLedger, comboId: string, leg: string): number {
  const prod = productOf(leg);
  let net = 0;
  for (const l of comboLegsOf(ledger, comboId)) {
    if (productOf(l.instrument) !== prod) continue;
    net += l.longQty - l.shortQty;
  }
  return net;
}

/**
 * 组级风险视图：与账户级 `pairRisk` 同形，但只统计本组合的成交归集，
 * 不再扫账户持仓——两组合同用同名品种时 pnl / 保证金 / 方向各自独立。
 */
export function comboRiskOf(
  comboId: string,
  legA: string,
  legB: string,
  ledger: ComboLedger,
  instruments: InstrumentSpec[],
  lastOf: (id: string) => number,
): PairRiskView {
  const legs = comboLegsOf(ledger, comboId);
  if (legs.length === 0) {
    return { pnl: null, margin: null, direction: null, qtyA: 0, qtyB: 0 };
  }
  let pnl = 0;
  let margin = 0;
  let specMissing = false;
  for (const l of legs) {
    const prod = productOf(l.instrument);
    const spec = instruments.find((s) => productOf(s.id) === prod);
    if (!spec) {
      specMissing = true;
      continue;
    }
    const last = lastOf(l.instrument);
    // 浮盈按净方向 × 乘数 ×（最新价 − 开仓均价）；缺最新价时该腿贡献 0。
    if (last > 0) {
      pnl += (last - l.longAvg) * l.longQty * spec.multiplier;
      pnl += (l.shortAvg - last) * l.shortQty * spec.multiplier;
    }
    const pxLong = last > 0 ? last : l.longAvg;
    const pxShort = last > 0 ? last : l.shortAvg;
    const rate = spec.margin_rate ?? 0;
    margin += l.longQty * spec.multiplier * pxLong * rate;
    margin += l.shortQty * spec.multiplier * pxShort * rate;
  }
  const qtyA = comboNetOf(ledger, comboId, legA);
  const qtyB = comboNetOf(ledger, comboId, legB);
  if (specMissing) {
    return { pnl: null, margin: null, direction: qtyA !== 0, qtyA, qtyB };
  }
  return {
    pnl: Number.isFinite(pnl) ? pnl : null,
    margin: Number.isFinite(margin) ? margin : null,
    direction: qtyA !== 0 ? qtyA > 0 : qtyB > 0 ? false : null,
    qtyA,
    qtyB,
  };
}
