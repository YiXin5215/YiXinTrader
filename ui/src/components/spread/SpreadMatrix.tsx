import { useMemo, useState } from "react";
import { num } from "../../format";
import type { SpreadCombo } from "../../spreadBook";
import { comboRiskOf, type ComboLedger } from "../../spreadLedger";
import { priceSpread } from "../../spreadParams";
import { exposureByProduct, type ProductExposure } from "../../spreadRisk";
import type { InstrumentSpec, MdTick, Position, SpreadLatest } from "../../types";

/**
 * 监控矩阵：全部组合同屏对齐——实时价差 / z / β / 可成交价差 / 组合浮盈 /
 * 保证金占用 / 信号 / 熔断告警，支持按列排序。
 *
 * 统计口径与策略同源：价差 = A − βB（β 取监控统计），z 用统计的 mean/std
 * 叠加 tick 实时价差；可成交价差按对手价折算（买 A 卖 B 用 bidA−β·askB）。
 */

type SortKey = "name" | "spread" | "z" | "pnl" | "margin" | "absz";

interface MatrixRow {
  combo: SpreadCombo;
  /** tick 实时价差（统计口径），缺行情时回退监控统计值。 */
  spread: number | null;
  /** 实时 z：统计 mean/std + 实时价差。 */
  z: number | null;
  beta: number;
  /** 可成交：买A卖B / 卖A买B 的对手价口径价差。 */
  execLong: number | null;
  execShort: number | null;
  pnl: number | null;
  margin: number | null;
  direction: boolean | null;
  qtyA: number;
  qtyB: number;
  /** 熔断告警：开了 max_loss 且组合浮亏已越过。 */
  killAlert: boolean;
  statsAt: string | null;
}

const TONE = (v: number | null) => (v === null ? "muted" : v > 0 ? "up" : v < 0 ? "down" : "");

export interface SpreadMatrixProps {
  combos: SpreadCombo[];
  /** comboId → 监控统计（30s 轮询刷新）；缺省为 null。 */
  stats: Record<string, SpreadLatest | null>;
  /** 各组合统计的刷新时刻（ISO），展示陈旧度。 */
  statsAt: Record<string, string>;
  ticks: Record<string, MdTick>;
  positions: Position[];
  /** 组账本：组合持仓归属的唯一来源（组浮盈/保证金/熔断告警按它算）。 */
  ledger: ComboLedger;
  instruments: InstrumentSpec[];
  activeId: string | null;
  onSelect: (id: string) => void;
  /** 熔断告警行的一键平仓。 */
  onFlatten: (combo: SpreadCombo) => void;
}

export function SpreadMatrix({
  combos,
  stats,
  statsAt,
  ticks,
  positions,
  ledger,
  instruments,
  activeId,
  onSelect,
  onFlatten,
}: SpreadMatrixProps) {
  const [sort, setSort] = useState<{ key: SortKey; desc: boolean }>({ key: "absz", desc: true });

  const lastOf = (id: string) => ticks[id]?.last ?? 0;

  const rows = useMemo<MatrixRow[]>(() => {
    return combos.map((combo) => {
      const legA = combo.legA.trim();
      const legB = combo.legB.trim();
      const ta = ticks[legA];
      const tb = ticks[legB];
      const s = stats[combo.id] ?? null;
      // 无统计时 fixed 组合用自己的对冲比例，其余回退 1（与策略口径一致）。
      const beta = s?.beta ?? (combo.mode === "fixed" ? combo.hedgeRatio : 1);
      let spread: number | null = null;
      if (ta?.last && tb?.last) {
        const v = priceSpread(ta.last, tb.last, combo, beta);
        if (Number.isFinite(v)) spread = v;
      }
      if (spread === null && s) spread = s.spread;

      const z =
        spread !== null && s && s.std > 0 ? (spread - s.mean) / s.std : (s?.z ?? null);

      // 可成交价差：按对手价折算的组合价值口径（价格单位近似）。
      const execLong =
        ta?.bid1 && tb?.ask1 ? priceSpread(ta.bid1, tb.ask1, combo, beta) : null;
      const execShort =
        ta?.ask1 && tb?.bid1 ? priceSpread(ta.ask1, tb.bid1, combo, beta) : null;

      const risk = comboRiskOf(combo.id, legA, legB, ledger, instruments, lastOf);
      const killAlert =
        combo.maxLoss > 0 && risk.pnl !== null && risk.pnl <= -combo.maxLoss;

      return {
        combo,
        spread,
        z: z !== null && Number.isFinite(z) ? z : null,
        beta,
        execLong: execLong !== null && Number.isFinite(execLong) ? execLong : null,
        execShort: execShort !== null && Number.isFinite(execShort) ? execShort : null,
        pnl: risk.pnl,
        margin: risk.margin,
        direction: risk.direction,
        qtyA: risk.qtyA,
        qtyB: risk.qtyB,
        killAlert,
        statsAt: statsAt[combo.id] ?? null,
      };
    });
  }, [combos, stats, statsAt, ticks, positions, instruments, ledger]);

  const sorted = useMemo(() => {
    const val = (r: MatrixRow): number | string => {
      switch (sort.key) {
        case "name":
          return r.combo.name;
        case "spread":
          return r.spread ?? Number.NEGATIVE_INFINITY;
        case "z":
          return r.z ?? Number.NEGATIVE_INFINITY;
        case "pnl":
          return r.pnl ?? Number.NEGATIVE_INFINITY;
        case "margin":
          return r.margin ?? Number.NEGATIVE_INFINITY;
        case "absz":
          return r.z === null ? Number.NEGATIVE_INFINITY : Math.abs(r.z);
      }
    };
    const dir = sort.desc ? -1 : 1;
    return [...rows].sort((x, y) => {
      const vx = val(x);
      const vy = val(y);
      if (typeof vx === "string" || typeof vy === "string") {
        return String(vx).localeCompare(String(vy)) * -dir;
      }
      return (vx - vy) * -dir;
    });
  }, [rows, sort]);

  const clickSort = (key: SortKey) =>
    setSort((cur) => ({ key, desc: cur.key === key ? !cur.desc : true }));

  const arrow = (key: SortKey) => (sort.key === key ? (sort.desc ? " ↓" : " ↑") : "");

  // 账户按产品聚合敞口（跨组合合并同名品种）。
  const exposure: ProductExposure[] = useMemo(
    () => exposureByProduct(positions, instruments, lastOf),
    // ticks 参与取最新价，但 lastOf 每次渲染都重建；矩阵随 tick 渲染节流过。
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [positions, instruments, ticks],
  );

  return (
    <div className="grid">
      <div className="table-wrap spread-matrix">
        <table>
          <thead>
            <tr>
              <th onClick={() => clickSort("name")}>组合{arrow("name")}</th>
              <th>持仓</th>
              <th onClick={() => clickSort("spread")}>价差{arrow("spread")}</th>
              <th onClick={() => clickSort("z")}>z{arrow("z")}</th>
              <th>β</th>
              <th>可成交 买/卖</th>
              <th onClick={() => clickSort("pnl")}>浮盈{arrow("pnl")}</th>
              <th onClick={() => clickSort("margin")}>保证金{arrow("margin")}</th>
              <th onClick={() => clickSort("absz")}>信号{arrow("absz")}</th>
              <th>操作</th>
            </tr>
          </thead>
          <tbody>
            {sorted.length === 0 ? (
              <tr>
                <td colSpan={10} className="muted">
                  还没有套利组合
                </td>
              </tr>
            ) : (
              sorted.map((r) => {
                const c = r.combo;
                const entryZ = c.entryZ;
                const signal =
                  r.z === null
                    ? "统计不足"
                    : Math.abs(r.z) >= entryZ
                      ? r.z > 0
                        ? "卖价差（价差偏高）"
                        : "买价差（价差偏低）"
                      : c.exitZ > 0 && Math.abs(r.z) <= c.exitZ
                        ? "回归区间"
                        : "观望";
                return (
                  <tr
                    key={c.id}
                    className={r.killAlert ? "down" : c.id === activeId ? "active-row" : ""}
                    onClick={() => onSelect(c.id)}
                    style={{ cursor: "pointer" }}
                  >
                    <td className="mono">
                      {c.name}
                      {r.killAlert && <strong className="down"> 熔断!</strong>}
                    </td>
                    <td>
                      {r.direction === null
                        ? "-"
                        : `${r.direction ? "多A/空B" : "空A/多B"} ${r.qtyA ? `${r.qtyA > 0 ? "+" : ""}${r.qtyA}` : "0"}/${r.qtyB ? `${r.qtyB > 0 ? "+" : ""}${r.qtyB}` : "0"}`}
                    </td>
                    <td className="mono">{r.spread === null ? "-" : num(r.spread, 2)}</td>
                    <td className={`mono ${r.z === null ? "" : Math.abs(r.z) >= entryZ ? "down" : ""}`}>
                      {r.z === null ? "-" : num(r.z, 2)}
                    </td>
                    <td className="mono">{num(r.beta, 3)}</td>
                    <td className="mono small">
                      {r.execLong === null ? "-" : num(r.execLong, 2)}
                      {" / "}
                      {r.execShort === null ? "-" : num(r.execShort, 2)}
                    </td>
                    <td className={TONE(r.pnl)}>
                      {r.pnl === null ? "-" : `${num(r.pnl, 0)} 元`}
                    </td>
                    <td className="mono">
                      {r.margin === null ? "-" : `${num(r.margin, 0)} 元`}
                    </td>
                    <td className="small">{signal}</td>
                    <td>
                      {r.killAlert ? (
                        <button
                          className="danger small"
                          onClick={(e) => {
                            e.stopPropagation();
                            onFlatten(c);
                          }}
                        >
                          立即平仓
                        </button>
                      ) : (
                        <span className="muted small">{r.statsAt ? "" : "统计待刷新"}</span>
                      )}
                    </td>
                  </tr>
                );
              })
            )}
          </tbody>
        </table>
      </div>
      {exposure.length > 0 && (
        <div className="table-wrap spread-exposure">
          <table>
            <thead>
              <tr>
                <th>产品敞口</th>
                <th>净手数</th>
                <th>名义市值</th>
                <th>保证金占用</th>
              </tr>
            </thead>
            <tbody>
              {exposure.map((e) => (
                <tr key={e.product}>
                  <td className="mono">{e.product}</td>
                  <td className={e.netQty > 0 ? "up" : e.netQty < 0 ? "down" : "muted"}>
                    {e.netQty > 0 ? `+${e.netQty}` : e.netQty}
                  </td>
                  <td className="mono">{num(e.notional, 0)} 元</td>
                  <td className="mono">{num(e.margin, 0)} 元</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}
