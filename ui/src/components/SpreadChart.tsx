import { useMemo } from "react";
import type { SpreadPoint } from "../types";
import { SpreadPlot, type PlotLevel, type PlotLegs, type PlotLive, type PlotPoint } from "./spread/SpreadPlot";

/**
 * z-score 曲线 / 绝对价差曲线。
 *
 * 纵轴口径由 `absolute` 决定：固定价差模式画绝对价差（价格单位），
 * 其余模式画 z-score。逐点时间戳直接来自后端对齐结果，
 * z 缺失（窗口预热、σ=0）处断开折线而非跳过点位，避免曲线错位。
 */
export function SpreadChart({
  points,
  entryZ,
  exitZ,
  stopZ,
  spreadLabel,
  absolute = false,
  period = "",
  unit,
  live = null,
  legs = null,
  resetKey,
  fill = false,
}: {
  points: SpreadPoint[];
  entryZ: number;
  exitZ: number;
  /** 反向止损阈值，0 表示关闭、不画线。 */
  stopZ: number;
  spreadLabel: string;
  /** true 时纵轴为绝对价差（固定价差模式），否则为 z-score。 */
  absolute?: boolean;
  /** 数据周期，用于断点判定与时间标签。 */
  period?: string;
  /** 纵轴单位，缺省按口径推断。 */
  unit?: string;
  /** 实时点，值已换算到当前纵轴口径。 */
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
        value: absolute ? p.spread : p.z,
      })),
    [points, absolute],
  );

  const levels = useMemo<PlotLevel[]>(() => {
    const out: PlotLevel[] = [
      { value: 0, label: absolute ? "0" : "均值", color: "var(--line-strong)", solid: true },
    ];
    const pair = (v: number, name: string, color: string) => {
      if (!(v > 0)) return;
      out.push({ value: v, label: `+${name}`, color });
      out.push({ value: -v, label: `-${name}`, color });
    };
    pair(entryZ, "开仓", "var(--up-color)");
    pair(exitZ, "平仓", "var(--down-color)");
    pair(stopZ, "止损", "var(--warn)");
    return out;
  }, [absolute, entryZ, exitZ, stopZ]);

  return (
    <SpreadPlot
      kind="line"
      points={series}
      levels={levels}
      axisLabel={absolute ? spreadLabel : `${spreadLabel} z-score`}
      unit={unit ?? (absolute ? "点" : "z")}
      period={period}
      live={live}
      legs={legs}
      resetKey={resetKey ?? `${spreadLabel}|${absolute}`}
      fill={fill}
      emptyText="所选区间价差样本不足，无法绘制曲线"
    />
  );
}
