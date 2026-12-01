import { useEffect, useState } from "react";
import { errorText, num } from "../../format";
import type { PairExecState } from "../../pairExecutor";
import { depthFill, tradabilityOf } from "../../spreadRisk";
import { Field } from "../../ui";

export interface LegQuote {
  last: number | null;
  bid: number | null;
  ask: number | null;
  /** 当日涨跌停价：可交易性预检与追价 clamp 用；缺行情源时为 null。 */
  limit_up: number | null;
  limit_down: number | null;
}

/** 一条腿的五档盘口快照（缺行情时为空数组）。 */
export interface LegBook {
  bids: { price: number; volume: number }[];
  asks: { price: number; volume: number }[];
}

/** 后端 OrderStatus → 展示文案。 */
const STATUS_LABEL: Record<string, string> = {
  waiting: "等待",
  sending: "发送中",
  pending: "已受理",
  submitted: "已报单",
  accepted: "已接受",
  partially_filled: "部分成交",
  filled: "全部成交",
  canceled: "已撤单",
  rejected: "已拒绝",
  unknown: "未知",
};

const PHASE_LABEL: Record<string, string> = {
  passive: "① 被动腿挂限价等待",
  active: "② 主动腿追价对冲",
  reconcile: "③ 平裸腿恢复零敞口",
  done: "完成",
  failed: "失败",
};

/**
 * 成对下单：B 腿先挂限价当被动腿（少付冲击成本），A 腿作为主动腿按成交比例
 * 追价对冲。参数收集与预估在此，执行状态机与裸腿处理在 pairExecutor。
 */
export function PairOrderPanel({
  legA,
  legB,
  quoteA,
  quoteB,
  lotA,
  defaultLots,
  canTrade,
  running,
  execState,
  availableBalance,
  estimatedMargin,
  bookA,
  bookB,
  onSubmit,
}: {
  legA: string;
  legB: string;
  quoteA: LegQuote;
  quoteB: LegQuote;
  /** OLS 模式下按 β 派生的 A 腿手数；其余模式等于 lots。 */
  lotA: (lots: number) => number;
  defaultLots: number;
  canTrade: boolean;
  running: boolean;
  /** 执行状态机的逐腿回执；未在下单时为 null。 */
  execState: PairExecState | null;
  /** 账户可用资金（元）；缺账户快照时为 null（不拦截下单）。 */
  availableBalance: number | null;
  /** 组合保证金预估（元）；缺规格/行情时为 null（不拦截下单）。 */
  estimatedMargin: number | null;
  /** 两腿五档盘口：主动腿吃单冲击预估用。 */
  bookA: LegBook;
  bookB: LegBook;
  onSubmit: (side: "long" | "short", lots: number, lotsA: number) => Promise<void>;
}) {
  const [side, setSide] = useState<"long" | "short">("long");
  const [lots, setLots] = useState(defaultLots);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  // 组合参数里修改手数时同步到下单面板。
  useEffect(() => setLots(defaultLots), [defaultLots]);

  const lotsA = lotA(lots);
  const missing = quoteA.last === null || quoteB.last === null;
  // 保证金预检：两边数据都齐且确认超额才拦（宁可漏拦，不误拦）。
  const marginShort =
    estimatedMargin !== null && availableBalance !== null && estimatedMargin > availableBalance;
  // 可交易性预检：主动腿（吃单）在锁死板无对手盘则拦截；被动腿排队合法只警示。
  const aDir = side === "long" ? "buy" : "sell";
  const bDir = side === "long" ? "sell" : "buy";
  const checkA = tradabilityOf(quoteA, aDir, false);
  const checkB = tradabilityOf(quoteB, bDir, true);
  const disabled = !canTrade || missing || lots <= 0 || busy || marginShort || !checkA.ok;

  // 主动腿按五档吃单的 VWAP 冲击预估：买方向吃卖盘、卖方向吃买盘。
  const impactLevels = side === "long" ? bookA.asks : bookA.bids;
  const impact = impactLevels.length > 0 ? depthFill(impactLevels, lotsA) : null;
  const impactPrice = side === "long" ? quoteA.ask ?? quoteA.last : quoteA.bid ?? quoteA.last;

  const submit = async () => {
    if (disabled) return;
    setBusy(true);
    setError("");
    try {
      await onSubmit(side, lots, lotsA);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const active = side === "long" ? "买" : "卖";
  const passive = side === "long" ? "卖" : "买";
  const passivePrice = side === "long" ? quoteB.bid ?? quoteB.last : quoteB.ask ?? quoteB.last;
  // 被动腿挂单是 maker：挂价位上的排队量决定等多久能成交，量太小就可能一直排在队尾。
  const passiveLevels = side === "long" ? bookB.bids : bookB.asks;
  const passiveQueue =
    passivePrice !== null
      ? (passiveLevels.find((l) => Math.abs(l.price - passivePrice) < 1e-9)?.volume ?? null)
      : null;

  return (
    <div className="grid">
      <div className="grid cols-2">
        <Field label="价差方向">
          <select value={side} onChange={(e) => setSide(e.target.value as "long" | "short")}>
            <option value="long">买价差（买 A / 卖 B）</option>
            <option value="short">卖价差（卖 A / 买 B）</option>
          </select>
        </Field>
        <Field label="B 腿手数" hint={`${legB} · 被动腿`}>
          <input
            type="number"
            min={1}
            value={lots}
            onChange={(e) => setLots(Math.max(1, Number(e.target.value) || 1))}
          />
        </Field>
      </div>

      <div className="grid cols-2">
        <div>
          <span className="muted small">A 腿 {legA} · 主动腿</span>
          <div className="mono">
            {active} {lotsA} 手 · 对手价{" "}
            {num(side === "long" ? quoteA.ask ?? quoteA.last : quoteA.bid ?? quoteA.last, 2)}
          </div>
        </div>
        <div>
          <span className="muted small">B 腿 {legB} · 被动腿</span>
          <div className="mono">
            {passive} {lots} 手 · 挂 {num(passivePrice, 2)}（10s 超时撤单）
            {passiveQueue !== null && (
              <span className="muted"> · 挂价位排队 {passiveQueue} 手</span>
            )}
          </div>
        </div>
      </div>

      <div className="grid cols-2">
        <div>
          <span className="muted small">预计保证金（双边足额）</span>
          <div className="mono">
            {estimatedMargin === null ? "规格/行情不足" : `${num(estimatedMargin, 0)} 元`}
            {availableBalance !== null && (
              <span className="muted small"> · 可用 {num(availableBalance, 0)} 元</span>
            )}
          </div>
        </div>
        <div>
          <span className="muted small">A 腿吃单预估（五档 VWAP）</span>
          <div className="mono">
            {impact === null
              ? "-"
              : `${num(impact.avg ?? impactPrice, 2)}${impact.enough ? "" : "（深度不足）"}`}
          </div>
        </div>
      </div>

      {error && <span className="down small">{error}</span>}
      {!checkA.ok && <span className="down small">A 腿{checkA.reason}</span>}
      {checkA.ok && checkB.reason && <span className="muted small">B 腿{checkB.reason}。</span>}
      {marginShort && (
        <span className="down small">
          预计保证金超过账户可用资金，已禁止下单——请减少手数或补足资金。
        </span>
      )}
      {!running && <span className="muted small">当前没有运行中的交易会话，请先在交易台启动。</span>}
      {missing && running && <span className="muted small">等待两腿最新价…</span>}

      <button className="primary" onClick={() => void submit()} disabled={disabled}>
        {busy ? "执行中…" : side === "long" ? "买入价差（被动 B + 追价 A）" : "卖出价差（被动 B + 追价 A）"}
      </button>

      {execState && (
        <div className="pair-exec-receipt grid">
          <div className="row" style={{ justifyContent: "space-between" }}>
            <strong className="small">{PHASE_LABEL[execState.phase] ?? execState.phase}</strong>
            <span className="muted small">{execState.note}</span>
          </div>
          <table>
            <thead>
              <tr>
                <th>腿</th>
                <th>方向</th>
                <th>手数</th>
                <th>状态</th>
                <th>成交</th>
                <th>均价</th>
                <th>说明</th>
              </tr>
            </thead>
            <tbody>
              {execState.legs.map((l) => (
                <tr key={l.leg} className={l.status === "rejected" ? "down" : ""}>
                  <td>
                    {l.leg.toUpperCase()} {l.passive ? "（被动）" : "（主动）"}
                  </td>
                  <td>{l.direction === "buy" ? "买" : "卖"}</td>
                  <td className="mono">{l.qty}</td>
                  <td>{STATUS_LABEL[l.status] ?? l.status}</td>
                  <td className="mono">{l.filled}</td>
                  <td className="mono">{l.avgPrice === null ? "-" : num(l.avgPrice, 2)}</td>
                  <td className="muted small">{l.note}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}
