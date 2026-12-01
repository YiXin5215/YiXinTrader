import { useMemo } from "react";
import type { SpreadPoint } from "../types";
import { SpreadPlot, type PlotLevel, type PlotLegs, type PlotLive, type PlotPoint } from "./spread/SpreadPlot";

/**
 * 历史价差 K 线：两腿 OHLC 合成的价差蜡烛图。
 *
 * 参考线口径必须与纵轴一致：
 * - 固定价差模式：开/平/止损阈值本身就是价差（价格单位），直接画；
 * - z 口径（1:1 或 OLS 残差）：阈值是 z 值，需用最新窗口的
 *   `mean ± z · std` 折算成价格水平，否则阈值线会落在错误位置。
 */
export function SpreadCandleChart({
  points,
  entryZ,
  exitZ,
  stopZ,
  spreadLabel,
  mode = "diff",
  mean = null,
  std = null,
  period = "",
  unit = "点",
  live = null,
  legs = null,
  resetKey,
  fill = false,
}: {
  points: SpreadPoint[];
  /** 开仓阈值：z 口径为 |z|，固定价差口径为价差。 */
  entryZ: number;
  exitZ: number;
  stopZ: number;
  spreadLabel: string;
  /** 价差口径，决定阈值折算法。 */
  mode?: "diff" | "ols" | "fixed";
  /** 最新窗口均值；z 口径下用于折算阈值价格。 */
  mean?: number | null;
  /** 最新窗口标准差。 */
  std?: number | null;
  period?: string;
  unit?: string;
  /** 实时价差，值已换算到当前价格空间。 */
  live?: PlotLive | null;
  /** 双腿价格副图（与 points 等长）；为空时不占高度。 */
  legs?: PlotLegs | null;
  resetKey?: string;
  /** 高度跟随容器填满卡片（与卡片体 flex:1 配合）。 */
  fill?: boolean;
}) {
  const series = useMemo<PlotPoint[]>(
    () =>
      points.map((p) => ({
        dt: p.dt,
        value: p.close,
        ohlc: [p.open, p.high, p.low, p.close] as [number, number, number, number],
        z: p.z,
      })),
    [points],
  );

  const levels = useMemo<PlotLevel[]>(() => {
    const out: PlotLevel[] = [];
    if (mode === "fixed") {
      out.push({ value: 0, label: "0", color: "var(--line-strong)", solid: true });
      const pair = (v: number, name: string, color: string) => {
        if (!(v > 0)) return;
        out.push({ value: v, label: `+${name}`, color });
        out.push({ value: -v, label: `-${name}`, color });
      };
      pair(entryZ, "开仓", "var(--up-color)");
      pair(exitZ, "平仓", "var(--down-color)");
      pair(stopZ, "止损", "var(--warn)");
      return out;
    }
    // 预热不足（无均值/标准差为 0）时无法把 z 折算成价格，只画均值以外的零轴。
    if (mean === null || std === null || !Number.isFinite(mean) || !Number.isFinite(std) || std <= 0) {
      return out;
    }
    out.push({ value: mean, label: "均值", color: "var(--muted)", solid: true });
    const band = (z: number, name: string, color: string) => {
      if (!(z > 0)) return;
      out.push({ value: mean + z * std, label: `+${name}`, color });
      out.push({ value: mean - z * std, label: `-${name}`, color });
    };
    band(entryZ, "开仓", "var(--up-color)");
    band(exitZ, "平仓", "var(--down-color)");
    band(stopZ, "止损", "var(--warn)");
    return out;
  }, [mode, entryZ, exitZ, stopZ, mean, std]);

  return (
    <SpreadPlot
      kind="candle"
      points={series}
      levels={levels}
      axisLabel={spreadLabel}
      unit={unit}
      period={period}
      live={live}
      legs={legs}
      resetKey={resetKey ?? `${spreadLabel}|${mode}|${period}`}
      fill={fill}
      emptyText="所选周期的历史数据不足，无法生成价差 K 线"
    />
  );
}
