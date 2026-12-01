import {
  memo,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { num } from "../../format";
import { Empty } from "../../ui";

/** 图表上一个对齐后的时间点。`value` 为 null 表示该点无有效样本（预热期或 σ=0）。 */
export interface PlotPoint {
  dt: string;
  value: number | null;
  /** K 线四价 [开, 高, 低, 收]；缺省时按一字线绘制。 */
  ohlc?: [number, number, number, number];
  /** 该点的 z-score（K 线视图没有纵轴 z，仅用于悬停明细）。 */
  z?: number | null;
}

/** 参考线：阈值、均值、零轴。 */
export interface PlotLevel {
  value: number;
  label: string;
  color: string;
  /** 实线（零轴、均值）；默认虚线阈值。 */
  solid?: boolean;
}

/** 实时点：等宽于历史点的一个槽位，用虚线连到最后一根。 */
export interface PlotLive {
  dt: string;
  value: number | null;
}

/**
 * 双腿价格副图：与 points 等长，值为两腿真实报价（未做价格空间变换）。
 *
 * 两腿各自独立缩放（A 用左轴、B 用右轴），rb 与 hc 这种量级接近的组合不会被压平，
 * TA 与 RM 这种量级相差很大的组合也能看清各自趋势。
 */
export interface PlotLegs {
  a: (number | null)[];
  b: (number | null)[];
  /** 图例文案，通常是合约代码。 */
  labelA: string;
  labelB: string;
}

const INTRADAY = new Set(["1m", "3m", "5m", "10m", "15m", "30m", "45m", "1h", "2h", "4h"]);
/** 缺口语义：分钟线超过中位间隔 1.9 倍即断（含 10:15 休市、夜盘开盘前），日线 4 倍（容周末）。 */
const GAP_FACTOR_INTRADAY = 1.9;
const GAP_FACTOR_DAILY = 4;
const MIN_LABEL_GAP = 58;
/** 默认可视根数：1m 下约 1.5 个交易日，再密就分不清单根 K 线了。 */
const DEFAULT_BARS = 480;

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

/** 后端下发的是交易所本地时间（`YYYY-MM-DD[ HH:MM]`），只用于求间隔，不做时区换算。
 *  直接按数字换算时间戳（不 new Date），全量重算几千个点也不产生对象分配。 */
function parseDt(dt: string): number {
  const y = Number(dt.slice(0, 4));
  const m = Number(dt.slice(5, 7));
  const d = Number(dt.slice(8, 10));
  const hh = dt.length > 12 ? Number(dt.slice(11, 13)) : 0;
  const mm = dt.length > 12 ? Number(dt.slice(14, 16)) : 0;
  return Date.UTC(y, (m || 1) - 1, d || 1, hh || 0, mm || 0);
}

const dayOf = (dt: string) => dt.slice(0, 10);

/** 坐标轴时间文案：跨交易日时带日期，同日内只留时分；夜盘因此不会与日盘混淆。 */
function axisTime(dt: string, withDate: boolean, withYear: boolean): string {
  const day = dayOf(dt);
  const time = dt.slice(11, 16);
  if (!time) return withYear ? day : day.slice(5);
  if (!withDate) return time;
  return `${withYear ? day : day.slice(5)} ${time}`;
}

/** 1/2/2.5/5/10 阶梯的「好看」刻度。 */
function niceTicks(lo: number, hi: number, target = 5): number[] {
  const span = hi - lo;
  if (!Number.isFinite(span) || span <= 0) return [lo];
  const raw = span / target;
  const mag = 10 ** Math.floor(Math.log10(raw));
  const norm = raw / mag;
  const step = (norm <= 1 ? 1 : norm <= 2 ? 2 : norm <= 2.5 ? 2.5 : norm <= 5 ? 5 : 10) * mag;
  const start = Math.ceil(lo / step) * step;
  const out: number[] = [];
  for (let v = start; v <= hi + step * 1e-6; v += step) {
    out.push(Math.abs(v) < step * 1e-9 ? 0 : v);
  }
  return out;
}

/** 按可视跨度决定小数位：价差 3000 → 0 位，对数价差 0.01 → 4 位。 */
function digitsFor(span: number): number {
  if (!Number.isFinite(span) || span === 0) return 3;
  const mag = Math.floor(Math.log10(Math.abs(span)));
  return clamp(2 - mag, 0, 4);
}

interface CandleBar {
  dt: string;
  cx: number;
  color: string;
  top: number;
  bottom: number;
  high: number;
  low: number;
  ohlc: [number, number, number, number];
}

/**
 * 价差图表引擎：纯 SVG，Responsive，支持 K 线/折线、Y 轴自适应与刻度、跨交易日 X 轴、
 * 参考线、断点标识、实时点、十字线与悬停明细、滚轮缩放/拖拽平移/区间切换。
 *
 * 设计约束：
 * - 横轴按「槽位」等距排布（非交易时段折叠），缺口用色带标出，避免虚假连续曲线；
 * - 实时点单独占一个槽位，只画一条虚线连到最后一根，不改写已收盘数据；
 * - 所有几何量按 props 记忆化，悬停只重绘十字线与浮层，实时刷新不重建整条曲线。
 */
export const SpreadPlot = memo(function SpreadPlot({
  points,
  levels,
  kind,
  unit,
  axisLabel,
  live,
  legs = null,
  period,
  resetKey,
  height = 268,
  fill = false,
  emptyText = "暂无价差数据",
}: {
  points: PlotPoint[];
  levels: PlotLevel[];
  kind: "line" | "candle";
  /** 纵轴单位：`点`、`ln 比值`、`z`。 */
  unit: string;
  /** 纵轴名称：`价差`、`残差`、`z-score`。 */
  axisLabel: string;
  live?: PlotLive | null;
  /** 双腿价格副图数据；null/缺省时不占高度，图表与原来一致。 */
  legs?: PlotLegs | null;
  /** 数据周期，决定缺口判定与时间标签格式。 */
  period: string;
  /** 组合/口径切换时复位缩放窗口。 */
  resetKey: string;
  height?: number;
  /** true 时高度不再固定，而是跟随容器（配合卡片体 flex:1），用于让图表填满整张卡片。 */
  fill?: boolean;
  emptyText?: string;
}) {
  const chartRef = useRef<HTMLDivElement>(null);
  const svgRef = useRef<SVGSVGElement>(null);
  const dragRef = useRef<{ x: number; end: number; step: number } | null>(null);
  const prevTotalRef = useRef(0);
  const resetRef = useRef(resetKey);

  const hasLive = !!live && live.value !== null && Number.isFinite(live.value);
  const n = points.length;
  const total = n + (hasLive ? 1 : 0);
  /** 有双腿副图时左侧要腾出 A 腿价格刻度。 */
  const legsOn = !!legs && n > 0;

  const [size, setSize] = useState({ w: 720, h: height });
  /** 画布节点用 state 承接 ref：空态 → 有数据时会重新挂载，量测 effect 必须跟着重跑。 */
  const [canvasEl, setCanvasEl] = useState<HTMLDivElement | null>(null);
  /** svg 相对容器的纵向偏移（工具栏高度）：悬浮层坐标系基于 svg。 */
  const [svgTop, setSvgTop] = useState(0);
  const [count, setCount] = useState(() => Math.min(DEFAULT_BARS, Math.max(total, 1)));
  const [end, setEnd] = useState(total);
  const [hover, setHover] = useState<number | null>(null);
  const [cursorY, setCursorY] = useState<number | null>(null);

  // 换组合/换口径：缩放窗口回到默认，避免沿用上一个组合的区间。
  useEffect(() => {
    if (resetRef.current === resetKey) return;
    resetRef.current = resetKey;
    prevTotalRef.current = 0;
    setHover(null);
    setCount(Math.min(DEFAULT_BARS, Math.max(total, 1)));
    setEnd(total);
  }, [resetKey, total]);

  // 只量「画布」的宽度（fill 模式下连高度一起量）。svg 绝对定位、脱离固有尺寸计算——
  // 否则「svg 宽度 = 容器量出的宽度」会形成反馈环：容器每帧被自己的边框和取整撑宽 2~3px，
  // 图表无限向右延伸（外层 grid 的 auto 轨道会按 svg 的 min-content 撑大）。
  useEffect(() => {
    if (!canvasEl) return;
    const measure = () => {
      const rect = canvasEl.getBoundingClientRect();
      setSize({
        w: Math.max(240, Math.floor(rect.width)),
        // fill 模式：画布高度由卡片剩余空间决定，svg 绝对定位因此不会反向撑高容器。
        h: fill ? Math.max(180, Math.floor(rect.height)) : height,
      });
      const chart = chartRef.current;
      // 画布相对图表容器的纵向偏移（工具栏高度），悬浮层坐标系基于图表容器。
      if (chart) setSvgTop(Math.max(0, Math.round(rect.top - chart.getBoundingClientRect().top)));
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(canvasEl);
    return () => ro.disconnect();
  }, [canvasEl, height, fill]);

  // 数据增长（实时点/回补）：用户停在右端时自动跟随，否则保持其缩放窗口。
  useEffect(() => {
    const prev = prevTotalRef.current;
    prevTotalRef.current = total;
    if (total === 0) return;
    setEnd((cur) => (prev === 0 || cur >= prev ? total : clamp(cur, 1, total)));
    setCount((cur) => clamp(cur, Math.min(20, total), Math.max(total, 1)));
  }, [total]);

  const zoomAt = useCallback(
    (factor: number, ratio = 1) => {
      if (total === 0) return;
      const minCount = Math.min(20, total);
      const nextCount = clamp(Math.round(count * factor), minCount, total);
      const startNow = clamp(end - count, 0, Math.max(total - 1, 0));
      const anchor = startNow + ratio * count;
      const nextStart = clamp(Math.round(anchor - ratio * nextCount), 0, Math.max(total - nextCount, 0));
      setCount(nextCount);
      setEnd(nextStart + nextCount);
    },
    [count, end, total],
  );

  const pickRange = useCallback(
    (bars: number) => {
      if (total === 0) return;
      const next = clamp(bars, Math.min(20, total), total);
      setCount(next);
      setEnd(total);
      setHover(null);
    },
    [total],
  );

  // 滚轮缩放：React 的 onWheel 是 passive，需挂原生监听才能阻止页面滚动。
  useEffect(() => {
    const el = svgRef.current;
    if (!el) return;
    const onWheel = (ev: WheelEvent) => {
      if (total === 0) return;
      ev.preventDefault();
      const rect = el.getBoundingClientRect();
      const padLeft = legsOn ? 52 : 8;
      const plotW = Math.max(rect.width - padLeft - 62, 1);
      const ratio = clamp((ev.clientX - rect.left - padLeft) / plotW, 0, 1);
      zoomAt(ev.deltaY > 0 ? 1.22 : 0.82, ratio);
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [total, zoomAt, legsOn]);

  const W = size.w;
  const H = fill ? Math.max(180, size.h) : Math.max(180, height);

  const layout = useMemo(() => {
    // 有双腿副图时左侧腾出 A 腿价格刻度，无副图保持原来的窄边距。
    const padLeft = legsOn ? 52 : 8;
    const padRight = 62;
    const padTop = 16;
    const padBottom = 24;
    const plotW = Math.max(W - padLeft - padRight, 40);
    const totalH = Math.max(H - padTop - padBottom, 60);
    // 副图占三成高度：价差仍是主角，但两腿价格的趋势变化要能看清。
    const legsH = legsOn ? clamp(Math.round(totalH * 0.3), 54, 170) : 0;
    const legsGap = legsOn ? 14 : 0;
    const plotH = Math.max(totalH - legsH - legsGap, 60);
    const safeTotal = Math.max(total, 1);
    const viewCount = Math.min(count, safeTotal);
    const start = clamp(end - viewCount, 0, Math.max(safeTotal - 1, 0));
    const stop = Math.min(start + viewCount, safeTotal);
    const step = plotW / Math.max(stop - start, 1);
    const view = points.slice(start, Math.min(stop, n));
    const liveInView = hasLive && stop > n;
    const intraday = INTRADAY.has(period);

    const stamps = view.map((p) => parseDt(p.dt));
    const deltas: number[] = [];
    for (let i = 1; i < stamps.length; i += 1) {
      const d = stamps[i] - stamps[i - 1];
      if (d > 0) deltas.push(d);
    }
    const sorted = [...deltas].sort((a, b) => a - b);
    const median = sorted.length ? sorted[Math.floor(sorted.length / 2)] : 0;
    const factor = intraday ? GAP_FACTOR_INTRADAY : GAP_FACTOR_DAILY;
    const gapBefore = view.map((_, i) => i > 0 && median > 0 && stamps[i] - stamps[i - 1] > median * factor);

    // 纵轴：可见点 + 视野附近的阈值 + 实时值；过远的阈值不参与，避免把曲线压成一条线。
    let dataLo = Number.POSITIVE_INFINITY;
    let dataHi = Number.NEGATIVE_INFINITY;
    const grow = (v: number | null | undefined) => {
      if (v === null || v === undefined || !Number.isFinite(v)) return;
      if (v < dataLo) dataLo = v;
      if (v > dataHi) dataHi = v;
    };
    for (const p of view) {
      grow(p.value);
      if (p.ohlc) {
        grow(p.ohlc[1]);
        grow(p.ohlc[2]);
      }
    }
    if (liveInView && live) grow(live.value);
    const hasData = Number.isFinite(dataLo) && Number.isFinite(dataHi);
    const base = hasData ? dataHi - dataLo || Math.max(Math.abs(dataHi) * 0.01, 1e-6) : 0;
    let lo = hasData ? dataLo : Number.POSITIVE_INFINITY;
    let hi = hasData ? dataHi : Number.NEGATIVE_INFINITY;
    const drawnLevels: PlotLevel[] = [];
    for (const level of levels) {
      if (!Number.isFinite(level.value)) continue;
      // 无有效样本时按阈值定范围；有样本时跳过离数据过远的阈值，避免曲线被压平。
      if (hasData && (level.value < lo - base * 1.2 || level.value > hi + base * 1.2)) continue;
      drawnLevels.push(level);
      if (level.value < lo) lo = level.value;
      if (level.value > hi) hi = level.value;
    }
    if (!Number.isFinite(lo) || !Number.isFinite(hi)) {
      lo = -1;
      hi = 1;
    } else if (hi === lo) {
      const pad = Math.max(Math.abs(hi) * 0.01, 1e-6);
      lo -= pad;
      hi += pad;
    }
    const padSpan = hi - lo || 1;
    lo -= padSpan * 0.06;
    hi += padSpan * 0.06;
    const span = hi - lo || 1;
    const y = (v: number) => padTop + ((hi - v) / span) * plotH;
    const x = (slot: number) => padLeft + (slot - start + 0.5) * step;
    const digits = digitsFor(hi - lo);

    // 折线：null 与缺口都断开，不做跨段连线。
    const segments: string[] = [];
    if (kind === "line") {
      let d = "";
      let prevValid = false;
      view.forEach((p, i) => {
        const ok = p.value !== null && Number.isFinite(p.value);
        if (!ok) {
          if (d) segments.push(d.trim());
          d = "";
          prevValid = false;
          return;
        }
        const cmd = prevValid && !gapBefore[i] ? "L" : "M";
        d += `${cmd}${x(start + i).toFixed(2)},${y(p.value as number).toFixed(2)} `;
        prevValid = true;
      });
      if (d) segments.push(d.trim());
    }

    let bodyW = clamp(step * 0.62, 1, 12);
    const candles: CandleBar[] = [];
    if (kind === "candle") {
      // 窄于 1px 时先合成桶：一根看不见宽度的 K 线画上千次只会拖慢渲染，
      // 开/高/低/收的正确性由首根开、末根收、最大高、最小低保证。
      const bucket = Math.max(1, Math.ceil(view.length / Math.max(plotW, 1)));
      bodyW = clamp(step * bucket * 0.62, 1, 12);
      for (let i = 0; i < view.length; i += bucket) {
        const stopI = Math.min(i + bucket, view.length);
        let open: number | null = null;
        let close: number | null = null;
        let high = Number.NEGATIVE_INFINITY;
        let low = Number.POSITIVE_INFINITY;
        let last: PlotPoint | null = null;
        for (let k = i; k < stopI; k += 1) {
          const p = view[k];
          const ohlc =
            p.ohlc ??
            (p.value === null || !Number.isFinite(p.value)
              ? null
              : ([p.value, p.value, p.value, p.value] as [number, number, number, number]));
          if (!ohlc) continue;
          if (open === null) open = ohlc[0];
          close = ohlc[3];
          if (ohlc[1] > high) high = ohlc[1];
          if (ohlc[2] < low) low = ohlc[2];
          last = p;
        }
        if (open === null || close === null || last === null) continue;
        candles.push({
          dt: last.dt,
          cx: x(start + (i + stopI - 1) / 2),
          color: close >= open ? "var(--up-color)" : "var(--down-color)",
          top: y(Math.max(open, close)),
          bottom: y(Math.min(open, close)),
          high: y(high),
          low: y(low),
          ohlc: [open, high, low, close],
        });
      }
    }

    // 缺口色带 + 每日分隔线：非交易时段/单腿缺行情在图上可见，不制造虚假连续。
    // 横轴按槽位等距排布，缺口没有「空白宽度」，因此用跳到缺口后的那根高亮。
    const gaps: { x0: number; x1: number; slot: number; at: number }[] = [];
    view.forEach((_, i) => {
      if (!gapBefore[i]) return;
      const at = start + i;
      gaps.push({ x0: x(at) - step / 2, x1: x(at) + step / 2, slot: step, at });
    });
    const dayMarks: { x: number; label: string }[] = [];
    if (intraday) {
      for (let i = 1; i < view.length; i += 1) {
        if (dayOf(view[i].dt) !== dayOf(view[i - 1].dt)) {
          dayMarks.push({ x: x(start + i) - step / 2, label: dayOf(view[i].dt).slice(5) });
        }
      }
    }

    const multiDay = new Set(view.map((p) => dayOf(p.dt))).size > 1;
    const yearOf = (dt: string) => dt.slice(0, 4);
    const multiYear = new Set(view.map((p) => yearOf(p.dt))).size > 1;

    // X 轴标签：等距取样并按最小像素间距去重，避免文字重叠。
    const labels: { x: number; text: string; anchor: "start" | "middle" | "end" }[] = [];
    if (view.length > 0) {
      const wanted = clamp(Math.floor(plotW / 92), 2, 6);
      let lastX = Number.NEGATIVE_INFINITY;
      for (let k = 0; k <= wanted; k += 1) {
        const i = Math.round(((view.length - 1) * k) / wanted);
        const px = x(start + i);
        if (px - lastX < MIN_LABEL_GAP && k !== wanted) continue;
        lastX = px;
        labels.push({
          x: px,
          text: axisTime(view[i].dt, multiDay, multiYear),
          anchor: k === 0 ? "start" : k === wanted ? "end" : "middle",
        });
      }
    }

    const ticks = niceTicks(lo, hi, clamp(Math.round(plotH / 42), 3, 6));

    // 双腿价格副图：两腿各自缩放（A 用左轴、B 用右轴），横轴与价差共用槽位；
    // 缺口同样断开，不做跨段连线，避免把非交易时段画成价格跳变。
    let legsPanel = {
      renderable: false,
      top: padTop + plotH + legsGap,
      h: legsH,
      pathsA: [] as string[],
      pathsB: [] as string[],
      ticksA: [] as { y: number; v: number }[],
      ticksB: [] as { y: number; v: number }[],
      digitsA: 2,
      digitsB: 2,
      lastA: null as number | null,
      lastB: null as number | null,
    };
    if (legsOn && legs) {
      const source = legs;
      const rangeOf = (pick: (slot: number) => number | null | undefined) => {
        let low = Number.POSITIVE_INFINITY;
        let high = Number.NEGATIVE_INFINITY;
        for (let i = 0; i < view.length; i += 1) {
          const v = pick(start + i);
          if (v === null || v === undefined || !Number.isFinite(v)) continue;
          if (v < low) low = v;
          if (v > high) high = v;
        }
        if (!Number.isFinite(low) || !Number.isFinite(high)) return null;
        const pad = (high - low || Math.max(Math.abs(high) * 0.01, 1e-6)) * 0.08;
        return { low: low - pad, high: high + pad };
      };
      const rangeA = rangeOf((slot) => source.a[slot]);
      const rangeB = rangeOf((slot) => source.b[slot]);
      if (rangeA && rangeB) {
        const top = padTop + plotH + legsGap;
        const scaleOf =
          (r: { low: number; high: number }) =>
          (v: number) =>
            top + ((r.high - v) / (r.high - r.low)) * legsH;
        const yA = scaleOf(rangeA);
        const yB = scaleOf(rangeB);
        const segmentsOf = (
          pick: (slot: number) => number | null | undefined,
          yOf: (v: number) => number,
        ) => {
          const out: string[] = [];
          let d = "";
          let prev = false;
          for (let i = 0; i < view.length; i += 1) {
            const v = pick(start + i);
            if (v === null || v === undefined || !Number.isFinite(v)) {
              if (d) out.push(d.trim());
              d = "";
              prev = false;
              continue;
            }
            const cmd = prev && !gapBefore[i] ? "L" : "M";
            d += `${cmd}${x(start + i).toFixed(2)},${yOf(v).toFixed(2)} `;
            prev = true;
          }
          if (d) out.push(d.trim());
          return out;
        };
        const ticksOf = (r: { low: number; high: number }, yOf: (v: number) => number) =>
          [0, 0.5, 1].map((k) => {
            const v = r.high - (r.high - r.low) * k;
            return { y: yOf(v), v };
          });
        const lastOf = (pick: (slot: number) => number | null | undefined) => {
          for (let i = view.length - 1; i >= 0; i -= 1) {
            const v = pick(start + i);
            if (v !== null && v !== undefined && Number.isFinite(v)) return v;
          }
          return null;
        };
        legsPanel = {
          renderable: true,
          top,
          h: legsH,
          pathsA: segmentsOf((slot) => source.a[slot], yA),
          pathsB: segmentsOf((slot) => source.b[slot], yB),
          ticksA: ticksOf(rangeA, yA),
          ticksB: ticksOf(rangeB, yB),
          digitsA: digitsFor(rangeA.high - rangeA.low),
          digitsB: digitsFor(rangeB.high - rangeB.low),
          lastA: lastOf((slot) => source.a[slot]),
          lastB: lastOf((slot) => source.b[slot]),
        };
      }
    }

    // 实时点到最后一根的连接线起点（最近的有效点）。
    let liveFrom: { x: number; y: number } | null = null;
    if (liveInView && hasLive) {
      for (let i = view.length - 1; i >= 0; i -= 1) {
        const v = view[i].value;
        if (v !== null && Number.isFinite(v)) {
          liveFrom = { x: x(start + i), y: y(v) };
          break;
        }
      }
    }

    const viewValid = view.some((p) => p.value !== null && Number.isFinite(p.value));

    return {
      padLeft,
      padRight,
      padTop,
      padBottom,
      plotW,
      plotH,
      start,
      stop,
      step,
      view,
      liveInView,
      intraday,
      gaps,
      dayMarks,
      labels,
      ticks,
      drawnLevels,
      digits,
      y,
      x,
      lo,
      hi,
      segments,
      candles,
      bodyW,
      multiDay,
      multiYear,
      liveFrom,
      viewValid,
      legsPanel,
      hasData: hasData || drawnLevels.length > 0,
    };
  }, [W, H, count, end, total, n, points, levels, live, hasLive, kind, period, legs, legsOn]);

  const { padLeft, padTop, plotW, plotH, step, start, stop, view, digits, x, y } = layout;
  const cursorLabel = cursorY === null ? null : layout.hi - ((cursorY - padTop) / plotH) * (layout.hi - layout.lo);

  // 悬停：槽位下标（含实时槽位），并吸附到最近的 K 线。
  const onPointerMove = (ev: ReactPointerEvent<SVGSVGElement>) => {
    const rect = ev.currentTarget.getBoundingClientRect();
    const mx = ev.clientX - rect.left;
    const my = clamp(ev.clientY - rect.top, padTop, padTop + plotH);

    if (dragRef.current) {
      const drag = dragRef.current;
      const moved = Math.round((drag.x - ev.clientX) / Math.max(drag.step, 1));
      if (moved !== 0) {
        setEnd(clamp(drag.end + moved, count, total));
        setHover(null);
        return;
      }
    }

    const slot = Math.floor((mx - padLeft) / step) + start;
    const inside = mx >= padLeft && mx <= padLeft + plotW;
    setHover(inside && slot >= start && slot < stop ? slot : null);
    setCursorY(my);
  };

  const onPointerDown = (ev: ReactPointerEvent<SVGSVGElement>) => {
    ev.currentTarget.setPointerCapture(ev.pointerId);
    dragRef.current = { x: ev.clientX, end, step };
  };

  if (n === 0) return <Empty text={emptyText} />;
  if (!layout.viewValid) {
    return <Empty text={`${emptyText}（所选区间无有效价差样本，预热期或窗口标准差为 0）`} />;
  }
  if (!layout.hasData) return <Empty text={`${emptyText}（样本与阈值均无有效值）`} />;

  const hoverSlot = hover !== null && hover >= start && hover < stop ? hover : null;
  const hoveredPoint = hoverSlot === null ? null : hoverSlot < n ? points[hoverSlot] : null;
  const hoveredLive = hoverSlot !== null && hoverSlot >= n && hasLive;
  const lastValid = (() => {
    for (let i = view.length - 1; i >= 0; i -= 1) {
      const v = view[i].value;
      if (v !== null && Number.isFinite(v)) return { i, v };
    }
    return null;
  })();
  const firstValid = (() => {
    for (let i = 0; i < view.length; i += 1) {
      const v = view[i].value;
      if (v !== null && Number.isFinite(v)) return v;
    }
    return null;
  })();
  const shown = hoveredLive && live ? live.value : hoveredPoint ? hoveredPoint.value : (lastValid?.v ?? null);
  const deltaFromFirst =
    shown !== null && firstValid !== null ? shown - firstValid : null;
  const gapCount = layout.gaps.length;
  const ranges = [120, 240, 480, 1200].filter((r) => r < total);
  const activeRange = ranges.find((r) => r === count) ?? null;

  return (
    <div className={fill ? "spread-chart fill" : "spread-chart"} ref={chartRef}>
      <div className="spread-chart-bar">
        <span className="muted small">
          {axisLabel} · 单位 {unit}
        </span>
        <div className="spread-chart-range">
          {ranges.map((r) => (
            <button
              key={r}
              className={activeRange === r ? "active" : ""}
              onClick={() => pickRange(r)}
              title={`只显示最近 ${r} 个对齐样本`}
            >
              {r}
            </button>
          ))}
          <button className={activeRange === null ? "active" : ""} onClick={() => pickRange(total)}>
            全部
          </button>
        </div>
        <span className="muted small spread-chart-hint">滚轮缩放 · 拖拽平移 · 双击复位</span>
      </div>

      <div
        className="spread-chart-canvas"
        ref={setCanvasEl}
        style={fill ? undefined : { height: H }}
      >
        <svg
          ref={svgRef}
          width={W}
          height={H}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={() => {
            dragRef.current = null;
          }}
          onPointerCancel={() => {
            dragRef.current = null;
          }}
          onPointerLeave={() => {
            dragRef.current = null;
            setHover(null);
            setCursorY(null);
          }}
          onDoubleClick={() => {
            setHover(null);
            pickRange(Math.min(DEFAULT_BARS, total));
          }}
          role="img"
          aria-label={`${axisLabel}图`}
        >
        {layout.ticks.map((t) => (
          <g key={t}>
            <line
              x1={padLeft}
              x2={padLeft + plotW}
              y1={y(t)}
              y2={y(t)}
              stroke="var(--line)"
              strokeDasharray="2 4"
            />
            <text className="chart-axis" x={padLeft + plotW + 6} y={y(t) + 3}>
              {t.toFixed(digits)}
            </text>
          </g>
        ))}
        <text className="chart-tip-label" x={padLeft + plotW + 6} y={padTop - 5}>
          {unit}
        </text>

        {layout.gaps.map((g) => (
          <g key={`gap-${g.x0}`}>
            <rect
              x={g.x0}
              y={padTop}
              width={Math.max(g.x1 - g.x0, 1)}
              height={plotH}
              fill="var(--hover-fill)"
              stroke="var(--line)"
              strokeDasharray="2 3"
            />
            {g.slot >= 14 && (
              <text className="chart-tip-label" x={(g.x0 + g.x1) / 2} y={padTop + 10} textAnchor="middle">
                断
              </text>
            )}
          </g>
        ))}

        {layout.dayMarks.map((m) => (
          <g key={`day-${m.x}`}>
            <line
              x1={m.x}
              x2={m.x}
              y1={padTop}
              y2={padTop + plotH}
              stroke="var(--line-strong)"
              strokeDasharray="3 5"
              opacity={0.7}
            />
            <text className="chart-tip-label" x={m.x + 3} y={padTop - 5}>
              {m.label}
            </text>
          </g>
        ))}

        {layout.drawnLevels.map((level) => (
          <g key={`${level.label}-${level.value}`}>
            <line
              x1={padLeft}
              x2={padLeft + plotW}
              y1={y(level.value)}
              y2={y(level.value)}
              stroke={level.color}
              strokeDasharray={level.solid ? undefined : "4 5"}
              strokeOpacity={level.solid ? 0.75 : 0.5}
            />
            <text
              className="chart-tip-label"
              x={padLeft + 3}
              y={y(level.value) - 3}
              fill={level.color}
              opacity={0.85}
            >
              {level.label} {level.value.toFixed(digits)}
            </text>
          </g>
        ))}

        {kind === "candle"
          ? layout.candles.map((c) => (
              <g key={c.dt}>
                <line x1={c.cx} x2={c.cx} y1={c.high} y2={c.low} stroke={c.color} strokeWidth={1} />
                <rect
                  x={c.cx - layout.bodyW / 2}
                  y={c.top}
                  width={layout.bodyW}
                  height={Math.max(c.bottom - c.top, 1)}
                  fill={c.color}
                />
              </g>
            ))
          : layout.segments.map((d, i) => (
              <path key={`seg-${i}`} d={d} fill="none" stroke="var(--accent)" strokeWidth={1.6} />
            ))}

        {layout.liveInView && live && live.value !== null && (
          <g>
            {layout.liveFrom && (
              <line
                x1={layout.liveFrom.x}
                y1={layout.liveFrom.y}
                x2={x(n)}
                y2={y(live.value)}
                stroke="var(--accent-2)"
                strokeDasharray="3 3"
                strokeWidth={1.3}
                opacity={0.9}
              />
            )}
            <circle cx={x(n)} cy={y(live.value)} r={3} fill="var(--accent-2)" />
            <line
              x1={padLeft}
              x2={padLeft + plotW}
              y1={y(live.value)}
              y2={y(live.value)}
              stroke="var(--accent-2)"
              strokeDasharray="4 4"
              opacity={0.55}
            />
            <rect x={padLeft + plotW + 3} y={y(live.value) - 8} width={56} height={16} rx={3} fill="var(--accent)" />
            <text className="chart-tag" x={padLeft + plotW + 31} y={y(live.value) + 4} textAnchor="middle">
              {live.value.toFixed(digits)}
            </text>
          </g>
        )}

        {layout.legsPanel.renderable && legs && (
          <g>
            <line
              x1={padLeft}
              x2={padLeft + plotW}
              y1={layout.legsPanel.top}
              y2={layout.legsPanel.top}
              stroke="var(--line-strong)"
              strokeDasharray="3 5"
              opacity={0.85}
            />
            <text className="chart-tip-label" x={padLeft + 2} y={layout.legsPanel.top + 11}>
              双腿价格
            </text>
            {/* A 腿左轴（与价差共用左侧边距）：刻度只画三段，保持简洁。 */}
            {layout.legsPanel.ticksA.map((t) => (
              <g key={`leg-a-${t.y.toFixed(1)}`}>
                <line
                  x1={padLeft - 4}
                  x2={padLeft}
                  y1={t.y}
                  y2={t.y}
                  stroke="var(--accent-2)"
                  opacity={0.45}
                />
                <text
                  className="chart-axis"
                  x={padLeft - 7}
                  y={t.y + 3}
                  textAnchor="end"
                  style={{ fill: "var(--accent-2)" }}
                >
                  {t.v.toFixed(layout.legsPanel.digitsA)}
                </text>
              </g>
            ))}
            {/* B 腿右轴：与价差刻度同侧但不同颜色，不会混淆。 */}
            {layout.legsPanel.ticksB.map((t) => (
              <text
                key={`leg-b-${t.y.toFixed(1)}`}
                className="chart-axis"
                x={padLeft + plotW + 6}
                y={t.y + 3}
                style={{ fill: "var(--warn)" }}
              >
                {t.v.toFixed(layout.legsPanel.digitsB)}
              </text>
            ))}
            {layout.legsPanel.pathsA.map((d, i) => (
              <path
                key={`leg-pa-${i}`}
                d={d}
                fill="none"
                stroke="var(--accent-2)"
                strokeWidth={1.2}
                opacity={0.9}
              />
            ))}
            {layout.legsPanel.pathsB.map((d, i) => (
              <path
                key={`leg-pb-${i}`}
                d={d}
                fill="none"
                stroke="var(--warn)"
                strokeWidth={1.2}
                opacity={0.9}
              />
            ))}
          </g>
        )}

        {layout.labels.map((l) => (
          <text key={`x-${l.x}`} className="chart-axis" x={l.x} y={H - 6} textAnchor={l.anchor}>
            {l.text}
          </text>
        ))}

        {hover !== null && hoverSlot !== null && (
          <g pointerEvents="none">
            <line
              x1={x(hoverSlot)}
              x2={x(hoverSlot)}
              y1={padTop}
              y2={layout.legsPanel.renderable ? layout.legsPanel.top + layout.legsPanel.h : padTop + plotH}
              stroke="var(--crosshair)"
              strokeDasharray="3 3"
              opacity={0.7}
            />
            {cursorY !== null && (
              <>
                <line
                  x1={padLeft}
                  x2={padLeft + plotW}
                  y1={cursorY}
                  y2={cursorY}
                  stroke="var(--crosshair)"
                  strokeDasharray="3 3"
                  opacity={0.45}
                />
                <rect
                  x={padLeft + plotW + 3}
                  y={cursorY - 8}
                  width={56}
                  height={16}
                  rx={3}
                  fill="var(--panel-3)"
                  stroke="var(--line-strong)"
                />
                <text className="chart-axis" x={padLeft + plotW + 31} y={cursorY + 4} textAnchor="middle">
                  {(cursorLabel ?? 0).toFixed(digits)}
                </text>
              </>
            )}
          </g>
        )}
        </svg>
      </div>

      {hoverSlot !== null && (hoveredPoint || hoveredLive) && (
        <div
          className="spread-tip"
          style={{
            left: clamp(x(hoverSlot) + 12, 8, Math.max(W - 208, 8)),
            top: clamp((cursorY ?? padTop + 20) + svgTop - 12, 6, Math.max(H - 150, 6)),
          }}
        >
          <div className="spread-tip-dt mono">
            {hoveredLive && live ? `${live.dt} · 实时` : hoveredPoint?.dt}
          </div>
          {legs && hoveredPoint && hoverSlot !== null && (
            <>
              <div style={{ color: "var(--accent-2)" }}>
                {legs.labelA} <b>{num(legs.a[hoverSlot] ?? null, 2)}</b>
              </div>
              <div style={{ color: "var(--warn)" }}>
                {legs.labelB} <b>{num(legs.b[hoverSlot] ?? null, 2)}</b>
              </div>
            </>
          )}
          <div>
            {axisLabel} <b>{shown === null ? "-" : shown.toFixed(digits)}</b>{" "}
            <span className="muted">{unit}</span>
          </div>
          {hoveredPoint?.ohlc && (
            <div className="muted">
              开 {num(hoveredPoint.ohlc[0], digits)} · 高 {num(hoveredPoint.ohlc[1], digits)} · 低{" "}
              {num(hoveredPoint.ohlc[2], digits)} · 收 {num(hoveredPoint.ohlc[3], digits)}
            </div>
          )}
          {hoveredPoint?.z !== undefined && hoveredPoint.z !== null && (
            <div className="muted">z {num(hoveredPoint.z, 2)}</div>
          )}
          {deltaFromFirst !== null && (
            <div className={deltaFromFirst >= 0 ? "up" : "down"}>
              较窗口起点 {deltaFromFirst >= 0 ? "+" : ""}
              {deltaFromFirst.toFixed(digits)}（
              {firstValid ? `${((deltaFromFirst / Math.abs(firstValid)) * 100).toFixed(2)}%` : "-"}）
            </div>
          )}
          {layout.gaps.some((g) => g.at === hoverSlot) && (
            <div className="muted">该点前存在断点：非交易时段或单腿缺行情</div>
          )}
        </div>
      )}

      <div className="spread-chart-legend">
        <span className="accent">
          — {kind === "candle" ? `${axisLabel} K 线` : axisLabel}
        </span>
        {layout.legsPanel.renderable && legs && (
          <>
            <span style={{ color: "var(--accent-2)" }}>
              — {legs.labelA} {num(layout.legsPanel.lastA, 2)}
            </span>
            <span style={{ color: "var(--warn)" }}>
              — {legs.labelB} {num(layout.legsPanel.lastB, 2)}
            </span>
          </>
        )}
        {layout.drawnLevels.map((level) => (
          <span key={`lg-${level.label}-${level.value}`} style={{ color: level.color }}>
            -- {level.label}
          </span>
        ))}
        {levels.length > layout.drawnLevels.length && (
          <span className="muted">（{levels.length - layout.drawnLevels.length} 条阈值在视野外）</span>
        )}
        <span>
          当前 <b>{shown === null ? "-" : shown.toFixed(digits)}</b> {unit}
        </span>
        {shown !== null && deltaFromFirst !== null && (
          <span className={deltaFromFirst >= 0 ? "up" : "down"}>
            较起点 {deltaFromFirst >= 0 ? "+" : ""}
            {deltaFromFirst.toFixed(digits)}
            {firstValid ? `（${((deltaFromFirst / Math.abs(firstValid)) * 100).toFixed(2)}%）` : ""}
          </span>
        )}
        {live && live.value !== null && (
          <span className="accent">实时 {live.value.toFixed(digits)}</span>
        )}
        <span className="muted">
          区间 {view[0]?.dt ?? "-"} → {view[view.length - 1]?.dt ?? "-"}
        </span>
        {gapCount > 0 && <span className="warn">断点 {gapCount} 处</span>}
      </div>
    </div>
  );
});
