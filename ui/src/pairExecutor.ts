import type { ManualOrder } from "./types";

/**
 * 成对下单的执行状态机：被动腿限价 + 主动腿追价 + 超时撤单 + 逐腿回执。
 *
 * 旧行为是"两腿先后发市价单，B 失败 500ms 后查一次再平 A"——市价裸奔吃滑点，
 * 失败恢复只看一眼。这里的流程：
 *
 * 1. 被动腿先挂限价（买挂卖一/卖挂买一的对敲价，可再挂深一档），在窗口期内
 *    等待成交；超时或窗口结束撤掉未成交部分，一分未成交就中止（不追价差）。
 * 2. 主动腿按被动腿的成交比例对冲：先发穿越对手价的激进限价，未在追价间隔内
 *    成交则撤单重发更激进价格；最后一档转市价单交给后端保护价兜底。
 * 3. 任一环节主动腿无法成交 → 平掉被动腿已成交部分，组合回到零敞口。
 *
 * 全程通过 `onUpdate` 汇报逐腿回执（单号/状态/成交量/均价），UI 只渲染不判断。
 */

export type PairExecPhase =
  | "passive" // 被动腿挂限价等待
  | "active" // 主动腿追价
  | "reconcile" // 平裸腿
  | "done"
  | "failed";

export interface PairLegReceipt {
  leg: "a" | "b";
  instrument: string;
  direction: "buy" | "sell";
  /** 计划手数；主动腿会按被动腿实际成交量比例缩放。 */
  qty: number;
  passive: boolean;
  orderId: number | null;
  status: string;
  filled: number;
  avgPrice: number | null;
  note: string;
}

export interface PairExecState {
  phase: PairExecPhase;
  legs: PairLegReceipt[];
  note: string;
}

export interface PairLegPlan {
  leg: "a" | "b";
  instrument: string;
  direction: "buy" | "sell";
  qty: number;
  /** 被动腿限价（元）。主动腿忽略该字段，价格由 deps.activePrice 按追价轮次给出。 */
  price: number;
}

export interface PairExecPlan {
  passive: PairLegPlan;
  active: PairLegPlan;
  /** 被动腿等待成交窗口（ms），超时撤掉未成交部分。 */
  passiveWaitMs: number;
  /** 主动腿每轮追价的等待间隔（ms）。 */
  chaseMs: number;
  /** 主动腿追价轮数；第 0 轮是对手价限价，之后逐轮更激进，最后一轮转市价。 */
  chaseMax: number;
}

export interface PairExecDeps {
  place: (o: ManualOrder) => Promise<number | null>;
  cancel: (id: number) => Promise<void>;
  /** 平掉某合约某方向的全部（或指定手数）持仓。 */
  flatten: (instrument: string, side: "long" | "short") => Promise<void>;
  /** 拉取单笔委托最新状态；快照里找不到时返回 null（网络抖动不终止状态机）。 */
  pollOrder: (
    id: number,
  ) => Promise<{ status: string; filled_qty: number; avg_price: number | null } | null>;
  /** 第 attempt 轮主动腿限价（0 = 对手价），null 表示该轮转市价。 */
  activePrice: (attempt: number) => number | null;
  onUpdate: (s: PairExecState) => void;
  /** 测试注入；缺省用真实定时器。 */
  sleep?: (ms: number) => Promise<void>;
}

/** 终态：到达后不再轮询。与后端 OrderStatus（snake_case）一致。 */
const TERMINAL = new Set(["filled", "canceled", "rejected"]);

const wait = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));

function mkLeg(p: PairLegPlan, passive: boolean): PairLegReceipt {
  return {
    leg: p.leg,
    instrument: p.instrument,
    direction: p.direction,
    qty: p.qty,
    passive,
    orderId: null,
    status: "waiting",
    filled: 0,
    avgPrice: null,
    note: passive ? "被动腿：等待挂单" : "主动腿：等待被动腿",
  };
}

/**
 * 轮询一笔委托直到终态或超时。返回最后一次可见状态（可能仍是中间态）。
 * 每次可见变化都回调 `onTick`，让回执实时更新。
 */
async function awaitTerminal(
  id: number,
  deadlineMs: number,
  pollMs: number,
  deps: PairExecDeps,
  onTick: (o: { status: string; filled_qty: number; avg_price: number | null }) => void,
): Promise<{ status: string; filled_qty: number; avg_price: number | null } | null> {
  const end = Date.now() + deadlineMs;
  let last: { status: string; filled_qty: number; avg_price: number | null } | null = null;
  while (Date.now() < end) {
    const o = await deps.pollOrder(id).catch(() => null);
    if (o) {
      last = o;
      onTick(o);
      if (TERMINAL.has(o.status)) return o;
    }
    await (deps.sleep ?? wait)(pollMs);
  }
  return last;
}

/** 主动腿追价：撤掉旧单，按轮次递增的价格补发未成交部分。 */
export async function executePairOrder(
  plan: PairExecPlan,
  deps: PairExecDeps,
): Promise<PairExecState> {
  const legs = [mkLeg(plan.passive, true), mkLeg(plan.active, false)];
  const st: PairExecState = { phase: "passive", legs, note: "被动腿挂限价，等待成交" };
  const emit = () => deps.onUpdate({ ...st, legs: legs.map((l) => ({ ...l })) });

  /* ---------- 阶段 1：被动腿限价挂单 ---------- */
  const p = legs[0];
  p.status = "sending";
  emit();
  const pId = await deps.place({
    instrument: p.instrument,
    direction: p.direction,
    offset: "open",
    qty: p.qty,
    price: plan.passive.price,
    market: false,
    order_type: "limit",
    stop_price: null,
    // 组合标签由调用方（SpreadPage 的 place 包装层）统一打上。
    combo: null,
  });
  if (pId === null) {
    p.status = "rejected";
    p.note = "挂单被拒";
    st.phase = "failed";
    st.note = "被动腿挂单被拒，未发出主动腿";
    emit();
    return st;
  }
  p.orderId = pId;
  p.status = "pending";
  emit();

  const tickPassive = (o: { status: string; filled_qty: number; avg_price: number | null }) => {
    p.status = o.status;
    p.filled = o.filled_qty;
    p.avgPrice = o.avg_price;
    emit();
  };

  // 等待窗口：成交/撤单/拒单任一终态提前返回，否则到点撤未成交部分。
  // 注意后端 OrderStatus 是 snake_case（core/order.rs rename_all），全成时不走撤单分支，
  // 否则要白等一轮撤单回执才能发对冲单，拉长裸敞口窗口。
  let pRes = await awaitTerminal(pId, plan.passiveWaitMs, 350, deps, tickPassive);
  if (pRes === null || pRes.status !== "filled") {
    await deps.cancel(pId).catch(() => undefined);
    p.note = "撤未成交部分";
    emit();
    // 撤单回报可能慢一拍，再给一秒兜底轮询。
    pRes = (await awaitTerminal(pId, 1500, 250, deps, tickPassive)) ?? pRes;
  }
  const pFilled = pRes?.filled_qty ?? 0;
  if (pFilled <= 0) {
    st.phase = pRes?.status === "rejected" ? "failed" : "done";
    st.note =
      pRes?.status === "rejected"
        ? "被动腿被拒单，已中止"
        : "被动腿未成交已撤单，未发出主动腿";
    emit();
    return st;
  }
  p.note = `成交 ${pFilled}/${p.qty}`;

  /* ---------- 阶段 2：主动腿按成交比例对冲 ---------- */
  const a = legs[1];
  a.qty = Math.max(1, Math.round((pFilled / Math.max(1, plan.passive.qty)) * plan.active.qty));
  st.phase = "active";
  st.note = `被动腿成交 ${pFilled} 手，主动腿对冲 ${a.qty} 手`;
  emit();

  let hedgeDone = false;
  let hedgeFilled = 0; // 跨追价轮次累计的对冲成交量（每轮新单的回报只含自己）
  for (let attempt = 0; attempt <= plan.chaseMax && !hedgeDone; attempt++) {
    const isLast = attempt === plan.chaseMax;
    const price = isLast ? null : deps.activePrice(attempt);
    const remain = a.qty - hedgeFilled;
    if (remain <= 0) {
      hedgeDone = true;
      break;
    }
    a.status = "sending";
    a.note = isLast ? "市价兜底" : `限价追价第 ${attempt + 1} 轮`;
    emit();
    const aId = await deps.place({
      instrument: a.instrument,
      direction: a.direction,
      offset: "open",
      qty: remain,
      price: price ?? (a.avgPrice ?? plan.active.price),
      market: isLast,
      order_type: isLast ? "market" : "limit",
      stop_price: null,
      combo: null,
    });
    if (aId === null) {
      a.status = "rejected";
      a.note = "对冲单被拒";
      break;
    }
    a.orderId = aId;
    emit();

    // 本轮基线：新单回报只含本轮成交，累计要加上前面轮次。
    const base = hedgeFilled;
    const tickActive = (o: { status: string; filled_qty: number; avg_price: number | null }) => {
      a.status = o.status;
      a.filled = base + o.filled_qty;
      if (o.avg_price !== null) a.avgPrice = o.avg_price;
      emit();
    };

    const res = await awaitTerminal(aId, plan.chaseMs, 300, deps, tickActive);
    hedgeFilled = base + (res?.filled_qty ?? 0);
    if (res?.status === "filled" || hedgeFilled >= a.qty) {
      hedgeDone = true;
      break;
    }
    if (res?.status === "rejected") {
      a.note = "对冲单被拒";
      break;
    }
    // 超时未完单：撤未成交部分，下一轮更激进地补。
    await deps.cancel(aId).catch(() => undefined);
    const after = await awaitTerminal(aId, 1200, 250, deps, tickActive);
    if (after) hedgeFilled = Math.max(hedgeFilled, base + after.filled_qty);
  }

  /* ---------- 阶段 3：对冲未完成 → 平裸腿 ---------- */
  if (hedgeFilled < a.qty) {
    st.phase = "reconcile";
    st.note = `主动腿缺口 ${a.qty - hedgeFilled} 手，平掉被动腿裸敞口`;
    emit();
    await deps
      .flatten(p.instrument, p.direction === "buy" ? "long" : "short")
      .catch(() => undefined);
    p.status = "canceled";
    p.note = `${p.note}；对冲失败已平裸腿`;
    st.phase = "failed";
    st.note = `对冲未完成（主动腿 ${hedgeFilled}/${a.qty}），已平被动腿，组合回到零敞口`;
    emit();
    return st;
  }

  st.phase = "done";
  st.note = `成对完成：被动腿 ${pFilled} 手 @ ${p.avgPrice ?? "-"}，主动腿 ${a.filled} 手 @ ${
    a.avgPrice ?? "-"
  }`;
  emit();
  return st;
}
