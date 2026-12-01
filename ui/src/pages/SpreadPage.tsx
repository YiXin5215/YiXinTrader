import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, onTradingError, onTradingSnapshot, onTradingStopped } from "../api";
import { BacktestResultView } from "../components/BacktestResultView";
import { SpreadCandleChart } from "../components/SpreadCandleChart";
import { SpreadChart } from "../components/SpreadChart";
import { SpreadParamFields } from "../components/SpreadParamFields";
import { ComboList, type ComboListProps } from "../components/spread/ComboList";
import { PairOrderPanel, type LegQuote } from "../components/spread/PairOrderPanel";
import { SpreadMatrix, type SpreadMatrixProps } from "../components/spread/SpreadMatrix";
import type { PlotLegs } from "../components/spread/SpreadPlot";
import {
  DEFAULT_TRIGGER,
  SpreadTrigger,
  type TriggerConfig,
} from "../components/spread/SpreadTrigger";
import { SpreadZone } from "../components/spread/SpreadZone";
import {
  FillsTable,
  OrdersTable,
  PositionsTable,
  TradeTicket,
  type StopLevelsInput,
} from "../components/Trading";
import { errorText, num } from "../format";
import { marketApi, useMarketSelector } from "../hooks/useMarketFeed";
import { executePairOrder, type PairExecState } from "../pairExecutor";
import {
  loadAlertPrefs,
  playAlertBeep,
  pushSystemNotification,
  requestNotifyPermission,
  saveAlertPrefs,
  type SpreadAlertPrefs,
} from "../spreadAlert";
import { loadBook, newCombo, persistBook, withSyncedName, type SpreadBook, type SpreadCombo } from "../spreadBook";
import {
  comboLegsOf,
  comboRiskOf,
  ingestFills,
  loadLedger,
  persistLedger,
  type ComboLedger,
} from "../spreadLedger";
import { pairMarginEstimate, tradabilityOf } from "../spreadRisk";
import {
  isContinuousLeg,
  priceSpread,
  spreadCalcText,
  spreadHedge,
  spreadLabelOf,
  spreadLegLots,
  spreadSignalText,
  spreadUnitOf,
  toSpreadBacktestRequest,
  toSpreadPreviewRequest,
  validateSpreadParams,
  type SpreadParams,
} from "../spreadParams";
import type {
  BacktestResult,
  InstrumentSpec,
  LiveSnapshot,
  ManualOrder,
  MarketQuote,
  MdTick,
  Position,
  SessionRequest,
  SpreadLatest,
  SpreadPreview,
  TradingSnapshot,
} from "../types";
import { Card, Empty, ErrorBanner, Stat, Tabs } from "../ui";

type BottomTab = "positions" | "orders" | "fills";
type LegTab = "a" | "b";
type ChartView = "candle" | "z";
/** 页面主分区：交易（含全组合监控矩阵）与回测，共用页签栏下的组合与口径配置。 */
type Zone = "trade" | "backtest";

const DAY_MS = 86_400_000;

/** 近 7 天，避免每次分钟统计都全量加载历史。 */
const recentFrom = (): string =>
  new Date(Date.now() - 7 * DAY_MS).toISOString().slice(0, 10);

/** 派生周期的分钟数（这些周期由 1m 合成，不落盘）。 */
const PERIOD_MINUTES: Record<string, number> = {
  "1m": 1,
  "3m": 3,
  "5m": 5,
  "10m": 10,
  "15m": 15,
  "30m": 30,
  "45m": 45,
  "1h": 60,
  "2h": 120,
  "4h": 240,
};
/** 历史图一次最多向前端送多少根（后端 limit 上限也是 5000）。 */
const MAX_HISTORY_BARS = 5_000;
/** 按「源 1m 根数」折算的传输预算：粗周期本身根数少，限制主要作用在 1m/3m/5m 上。 */
const SOURCE_BUDGET = 40_000;

/** 派生周期的分钟数；周期是自由输入框，额外容忍 60m / 2H 这类写法。 */
function periodMinutes(period: string): number | null {
  const known = PERIOD_MINUTES[period];
  if (known) return known;
  // 大小写敏感：M 是月，不是分钟。
  const minute = /^(\d+)m$/.exec(period);
  if (minute) return Number(minute[1]);
  const hour = /^(\d+)h$/i.exec(period);
  if (hour) return Number(hour[1]) * 60;
  return null;
}

/** 按周期换算历史根数：1m 取满 5000 根（≈3 周），越粗的周期根数递减，大致覆盖库里全部样本。 */
function historyLimit(period: string): number {
  const minutes = periodMinutes(period);
  if (!minutes) return 2_000;
  return Math.max(120, Math.min(MAX_HISTORY_BARS, Math.round(SOURCE_BUDGET / minutes)));
}

/**
 * 组合列表的实时价差：单独订阅全部腿的 tick，
 * 这样任意一条腿跳价只重绘制列表，不会带动图表、下单面板与表单。
 */
function ComboListLive(props: Omit<ComboListProps, "liveSpread">) {
  const ticks = useMarketSelector((s) => s.latestTicks);
  const liveSpread = useMemo(() => {
    const out: Record<string, string | null> = {};
    for (const c of props.combos) {
      const a = ticks[c.legA.trim()]?.last;
      const b = ticks[c.legB.trim()]?.last;
      if (!a || !b) {
        out[c.id] = null;
        continue;
      }
      // OLS 组合的 β 未在列表里估计，按 1:1 展示原始价差，点击后看图表口径。
      const v = priceSpread(a, b, c, 1);
      out[c.id] = Number.isFinite(v) ? num(v, 2) : null;
    }
    return out;
  }, [props.combos, ticks]);
  return <ComboList {...props} liveSpread={liveSpread} />;
}

/** 监控矩阵同理：自己订阅全量 tick，页面壳层不为其它组合的腿跳价重渲染。 */
function SpreadMatrixLive(props: Omit<SpreadMatrixProps, "ticks">) {
  const ticks = useMarketSelector((s) => s.latestTicks);
  return <SpreadMatrix {...props} ticks={ticks} />;
}

/** 套利工作台：多组合实时价差监控、分钟统计、成对下单与单腿补单。 */
export default function SpreadPage({
  instruments,
  source,
  onPickSource,
}: {
  instruments: InstrumentSpec[];
  /** 当前行情源账户；undefined 表示仅本地数据（只能启动模拟盘）。 */
  source?: string;
  /** 打开账户选择弹层，切换行情源/交易账户。 */
  onPickSource?: () => void;
}) {
  // 行情状态由模块级 store 维护：页面只订阅当前组合两腿与错误等低频切片，
  // 组合列表/监控矩阵各自订阅全量 tick，避免任意腿跳价带动整页重渲染。
  const [book, setBook] = useState<SpreadBook>(() => loadBook());
  const [preview, setPreview] = useState<SpreadPreview | null>(null);
  const [history, setHistory] = useState<SpreadPreview | null>(null);
  const [chartView, setChartView] = useState<ChartView>("candle");
  const [previewErr, setPreviewErr] = useState("");
  const [historyErr, setHistoryErr] = useState("");
  const [result, setResult] = useState<BacktestResult | null>(null);
  const [busy, setBusy] = useState(false);
  /** 会话启动/停止中：期间禁用按钮，避免重复点击。 */
  const [sessionBusy, setSessionBusy] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [error, setError] = useState("");
  const [note, setNote] = useState("");
  const [statAt, setStatAt] = useState("");
  /** 成对下单的逐腿执行回执（被动腿/主动腿状态机）。 */
  const [exec, setExec] = useState<PairExecState | null>(null);
  /** 监控矩阵的统计缓存：comboId → 最新统计（30s 轮询）。 */
  const [matrixStats, setMatrixStats] = useState<Record<string, SpreadLatest | null>>({});
  const [matrixAt, setMatrixAt] = useState<Record<string, string>>({});
  /** 告警偏好：声音/系统通知开关，持久化到 localStorage。 */
  const [alertPrefs, setAlertPrefs] = useState<SpreadAlertPrefs>(() => loadAlertPrefs());
  /** 页内告警横幅的最新文案；空串表示当前无告警。 */
  const [alertNote, setAlertNote] = useState("");
  /** 条件委托布防配置：只存会话内存，刷新后需重新布防。 */
  const [trigger, setTrigger] = useState<TriggerConfig>(DEFAULT_TRIGGER);
  /** 条件委托发单中标记：防止同一信号在冷却窗口内重复成对开仓。 */
  const firingRef = useRef(false);
  /** 上次布防触发时刻（ms），配合冷却秒数使用。 */
  const lastFireAt = useRef(0);
  /** 告警冷却：同一组合同一类告警 60s 只响一次。 */
  const alertStateRef = useRef<{ key: string; at: number }>({ key: "", at: 0 });
  /** 套利组合的本地持仓账本：按成交 combo 标签归集，跨会话持久化。 */
  const [ledger, setLedger] = useState<ComboLedger>(() => loadLedger());

  const [snap, setSnap] = useState<LiveSnapshot | null>(null);
  const [running, setRunning] = useState(false);
  const [sessionMode, setSessionMode] = useState<"paper" | "ctp">("paper");
  const [gateway, setGateway] = useState<TradingSnapshot["gateway"]>(null);
  const [bottom, setBottom] = useState<BottomTab>("positions");
  const [legTab, setLegTab] = useState<LegTab>("a");
  /** 当前展示的分区；两区组件常驻，切换不丢失图表缩放与回测结果。 */
  const [zone, setZone] = useState<Zone>("trade");
  /** 监控矩阵卡的展开状态：默认展开，收起后不再渲染两张宽表，减少盘中重绘。 */
  const [matrixOpen, setMatrixOpen] = useState(true);

  const combo = useMemo(
    () => book.combos.find((c) => c.id === book.activeId) ?? null,
    [book],
  );
  const legA = combo?.legA.trim() ?? "";
  const legB = combo?.legB.trim() ?? "";
  const invalid = combo ? validateSpreadParams(combo) : "请先新建套利组合";

  useEffect(() => persistBook(book), [book]);

  // 监控矩阵要同屏展示全部组合：订阅所有组合的两腿行情；连续合约无法订阅，跳过。
  const allLegs = useMemo(() => {
    const s = new Set<string>();
    for (const c of book.combos) {
      for (const leg of [c.legA.trim(), c.legB.trim()]) {
        if (leg && !isContinuousLeg(leg)) s.add(leg);
      }
    }
    return s;
  }, [book.combos]);

  // 两腿行情走全局 feed：进入页面/组合腿变化时声明关注合约，订阅生命周期与自选一致，
  // 离开页面不取消（与交易台同一约定），由全局行情源统一管理。
  useEffect(() => {
    marketApi.ensureSubscribed([...allLegs]);
  }, [allLegs]);

  // 只订阅当前组合的两腿：其它组合的腿跳价只更新 list/matrix 两个叶子组件。
  const tickA = useMarketSelector((s) => s.latestTicks[legA] ?? null);
  const tickB = useMarketSelector((s) => s.latestTicks[legB] ?? null);
  // 尚无实时 tick 时回退到概览报价（自选/订阅已落库但推送未就绪）。
  const fallbackA = useMarketSelector(
    (s) => (tickA ? null : (s.quotes.find((q) => q.instrument === legA) ?? null)),
  );
  const fallbackB = useMarketSelector(
    (s) => (tickB ? null : (s.quotes.find((q) => q.instrument === legB) ?? null)),
  );
  const feedError = useMarketSelector((s) => s.error);

  // 组账本归集：带 combo 标签的成交按 tradeId 去重进账本；成交流水是增量来源。
  // 标签在快照收口回填（后端按 order_id 反查订单），这里只管归集与去重。
  useEffect(() => {
    setLedger((cur) => ingestFills(cur, snap?.fills ?? []));
  }, [snap?.fills]);

  // 账本落盘（内部防抖），跨会话恢复组持仓。
  useEffect(() => persistLedger(ledger), [ledger]);

  const refreshPreview = useCallback(async (): Promise<boolean> => {
    if (!combo) return false;
    if (validateSpreadParams(combo)) return false;
    try {
      const data = await api.spreadPreview(
        toSpreadPreviewRequest(combo, {
          period: "1m",
          from: recentFrom(),
          to: null,
          // z 曲线跟着 1m 序列走：给到 1200 根（≈3~4 个交易日），不再被 240 根截成一天。
          limit: Math.max(combo.window + 5, 1_200),
        }),
      );
      setPreview(data);
      setPreviewErr("");
      setStatAt(
        new Date().toLocaleTimeString("zh-CN", { hour12: false, hour: "2-digit", minute: "2-digit", second: "2-digit" }),
      );
      return true;
    } catch (e) {
      // 1m 尚未落盘时后端会报「没有行情数据」，保留旧曲线并给出预热提示。
      setPreviewErr(errorText(e));
      return false;
    }
  }, [combo]);

  // 分钟边界 +3s 刷新统计；失败（1m 未落盘 / 断线回补中）改用 15s 快重试，
  // 恢复后自动回到分钟节奏；页面重新可见时立即补一次，长时间定格后不会空等一分钟。
  useEffect(() => {
    if (!combo) return;
    let alive = true;
    let timer = 0;
    const step = async () => {
      if (!alive) return;
      const ok = await refreshPreview();
      if (!alive) return;
      const delay = ok ? 60_000 - (Date.now() % 60_000) + 3_000 : 15_000;
      timer = window.setTimeout(() => void step(), delay);
    };
    void step();
    const onVisible = () => {
      if (document.visibilityState === "visible") void refreshPreview();
    };
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      alive = false;
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", onVisible);
    };
    // 只随影响价差统计的字段重建定时器。
  }, [combo?.legA, combo?.legB, combo?.mode, combo?.window, combo?.priceSpace, refreshPreview]);

  // 历史价差 K 线：按组合自身周期与日期区间取最近 historyLimit(period) 根，与分钟统计解耦。
  const refreshHistory = useCallback(async () => {
    if (!combo || validateSpreadParams(combo)) return;
    const legA = combo.legA.trim();
    const legB = combo.legB.trim();
    const period = combo.period || "1d";
    try {
      const data = await api.spreadPreview(
        toSpreadPreviewRequest(combo, {
          from: combo.from || null,
          to: combo.to || null,
          limit: historyLimit(period),
        }),
      );
      setHistory(data);
      setHistoryErr("");
      setStatAt(
        new Date().toLocaleTimeString("zh-CN", { hour12: false, hour: "2-digit", minute: "2-digit", second: "2-digit" }),
      );
    } catch (e) {
      setHistoryErr(errorText(e));
      // 断线/回补中的瞬时失败保留上一版曲线（同一组合同一周期），避免图表闪空；
      // 切组合后旧数据不再匹配，直接清掉，防止张冠李戴。
      setHistory((cur) =>
        cur && cur.leg_a === legA && cur.leg_b === legB && cur.period === period ? cur : null,
      );
    }
  }, [combo]);

  // 历史 K 线每分钟重取（新一根对齐样本），实时值由 tick 单独叠加到图尾。
  useEffect(() => {
    if (!combo) return;
    const timer = window.setInterval(() => void refreshHistory(), 60_000);
    return () => window.clearInterval(timer);
  }, [refreshHistory, combo]);

  useEffect(() => {
    void refreshHistory();
  }, [
    combo?.legA,
    combo?.legB,
    combo?.mode,
    combo?.period,
    combo?.window,
    combo?.priceSpace,
    combo?.from,
    combo?.to,
    refreshHistory,
  ]);

  // 监控矩阵统计：全部组合的 1m 窗口统计按序轮询（30s 一轮）。
  // 逐个请求避免一次并发打满数据层；失败保留旧值，下一轮自动补上。
  useEffect(() => {
    if (book.combos.length === 0) return;
    let alive = true;
    const refreshAll = async () => {
      for (const c of book.combos) {
        if (!alive || validateSpreadParams(c)) continue;
        try {
          const data = await api.spreadPreview(
            toSpreadPreviewRequest(c, {
              period: "1m",
              from: recentFrom(),
              to: null,
              limit: Math.max(c.window + 5, 200),
            }),
          );
          if (!alive) return;
          setMatrixStats((prev) => ({ ...prev, [c.id]: data.latest }));
          setMatrixAt((prev) => ({
            ...prev,
            [c.id]: new Date().toLocaleTimeString("zh-CN", {
              hour12: false,
              hour: "2-digit",
              minute: "2-digit",
              second: "2-digit",
            }),
          }));
        } catch {
          // 1m 未落盘/断线回补中：保留旧统计，矩阵行显示为待刷新。
        }
      }
    };
    void refreshAll();
    const timer = window.setInterval(() => void refreshAll(), 30_000);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, [book.combos]);

  // 交易会话：进入页面取一次快照，之后走事件 + 运行中每秒兜底。
  const refreshTrading = useCallback(async (): Promise<TradingSnapshot> => {
    const s = await api.tradingSnapshot();
    setRunning(s.running);
    setSessionMode(s.mode);
    setSnap(s.live);
    setGateway(s.gateway);
    return s;
  }, []);

  /** 启动交易会话：有行情源账户走 CTP 实盘，否则起模拟盘，订阅全部组合的两腿合约。 */
  const startSession = async () => {
    setSessionBusy(true);
    setError("");
    setNote("");
    try {
      const legs = book.combos
        .flatMap((c) => [c.legA.trim(), c.legB.trim()])
        .filter(Boolean);
      const instrumentsToWatch = [...new Set(legs)];
      const main = combo?.legA.trim() || instrumentsToWatch[0] || "rb2601";
      const req: SessionRequest = {
        instrument: main,
        instruments: instrumentsToWatch,
        period: "1d",
        from: null,
        to: null,
        initial_balance: null,
        slippage_ticks: null,
      };
      if (source) {
        setSnap(await api.startCtpTrading(req, source));
        setSessionMode("ctp");
        setNote(`CTP 会话已启动（${source}），等待柜台登录与结算确认…`);
      } else {
        setSnap(await api.startPaper(req, 60));
        setSessionMode("paper");
        setNote("模拟盘已启动");
      }
      setRunning(true);
      await refreshTrading();
    } catch (e) {
      setError(errorText(e));
      // 被「已有会话」拒绝时对齐运行态，保证「停止」按钮可用。
      await refreshTrading().catch(() => undefined);
    } finally {
      setSessionBusy(false);
    }
  };

  const stopSession = async () => {
    setSessionBusy(true);
    setError("");
    try {
      await api.stopTrading();
      await refreshTrading();
      setNote("交易会话已停止");
    } catch (e) {
      setError(errorText(e));
      await refreshTrading().catch(() => undefined);
    } finally {
      setSessionBusy(false);
    }
  };

  useEffect(() => {
    let alive = true;
    let offs: (() => void)[] = [];
    void Promise.all([
      onTradingSnapshot((s) => setSnap(s)),
      onTradingStopped(() => {
        setRunning(false);
        setNote("交易会话已结束");
      }),
      onTradingError((msg) => setError(msg)),
    ]).then((fns) => {
      if (alive) offs = fns;
      else fns.forEach((f) => f());
    });
    void refreshTrading().catch(() => undefined);
    return () => {
      alive = false;
      offs.forEach((f) => f());
    };
  }, [refreshTrading]);

  useEffect(() => {
    if (!running) return;
    const timer = window.setInterval(() => {
      void api
        .tradingPoll()
        .then((s) => {
          setRunning(s.running);
          setSessionMode(s.mode);
          setGateway(s.gateway);
        })
        .catch(() => undefined);
    }, 1000);
    return () => window.clearInterval(timer);
  }, [running]);

  const isCtp = sessionMode === "ctp";
  const ctpReady = Boolean(gateway?.logged_in && gateway.settle_confirmed);
  const canTrade = running && (!isCtp || ctpReady);
  const fromGateway = Boolean(isCtp && gateway?.logged_in);
  const positions: Position[] = fromGateway ? (gateway?.positions ?? []) : (snap?.positions ?? []);
  const orders = fromGateway ? (gateway?.orders ?? []) : (snap?.orders ?? []);
  const fills = snap?.fills ?? [];

  const legSet = new Set([legA, legB].filter(Boolean));
  const legPositions = positions.filter((p) => legSet.has(p.instrument));
  const legOrders = orders.filter((o) => legSet.has(o.request.instrument));
  const legFills = fills.filter((f) => legSet.has(f.instrument));
  const lastPrices: Record<string, number> = {
    ...(snap?.last_prices ?? {}),
    ...(tickA && tickA.last > 0 ? { [legA]: tickA.last } : {}),
    ...(tickB && tickB.last > 0 ? { [legB]: tickB.last } : {}),
  };

  const specOf = marketApi.specOf;

  const quoteOf = (tick: MdTick | null, quote: MarketQuote | null): LegQuote => {
    if (tick)
      return {
        last: tick.last || null,
        bid: tick.bid1,
        ask: tick.ask1,
        limit_up: tick.limit_up,
        limit_down: tick.limit_down,
      };
    return {
      last: quote?.last ?? null,
      bid: null,
      ask: null,
      limit_up: null,
      limit_down: null,
    };
  };

  const quoteA = quoteOf(tickA, fallbackA);
  const quoteB = quoteOf(tickB, fallbackB);

  const previewLatest = preview?.latest ?? null;
  const historyLatest = history?.latest ?? null;

  // 双腿价格副图：直接用后端按同一批对齐时间戳下发的两腿收盘价，与价差点一一对应，
  // 不会因为前端再拉一次 K 线而出现“价差和价格差一根”的口径偏移。
  const historyLegs = useMemo<PlotLegs | null>(() => {
    if (!history || history.points.length === 0) return null;
    return {
      a: history.points.map((p) => p.a),
      b: history.points.map((p) => p.b),
      labelA: history.leg_a,
      labelB: history.leg_b,
    };
  }, [history]);
  const previewLegs = useMemo<PlotLegs | null>(() => {
    if (!preview || preview.points.length === 0) return null;
    return {
      a: preview.points.map((p) => p.a),
      b: preview.points.map((p) => p.b),
      labelA: preview.leg_a,
      labelB: preview.leg_b,
    };
  }, [preview]);
  // β 取当前展示周期的最新统计（策略按 combo.period 计算），缺失时退回 1m 统计；
  // fixed 组合再退到自定义对冲比例，与策略端 A − 比例×B 同口径。
  const fixedRatio = combo?.mode === "fixed" ? combo.hedgeRatio : null;
  const chartBeta = historyLatest?.beta ?? previewLatest?.beta ?? fixedRatio ?? 1;
  // 下单手数派生仍用 1m 统计的 β：跟随最新行情，避免日线 β 迟钝。
  const beta = previewLatest?.beta ?? historyLatest?.beta ?? fixedRatio ?? null;

  // 实时价差与图表同口径：A − βB / ln A − ln B / A − B，β 为当前周期估计值。
  const liveSpread =
    combo && quoteA.last !== null && quoteB.last !== null
      ? priceSpread(quoteA.last, quoteB.last, combo, chartBeta)
      : null;
  /** 非有限值（如对数口径下的非正价格）不参与绘图与信号判定。 */
  const finiteSpread = liveSpread !== null && Number.isFinite(liveSpread) ? liveSpread : null;

  // 实时点：两腿都有 tick 才画，时间取较新的一条，保证实时点落在最后一根 K 之后。
  const liveDt = (() => {
    const ta = tickA?.dt;
    const tb = tickB?.dt;
    if (!ta || !tb) return "";
    return ta >= tb ? ta : tb;
  })();

  // 手数口径与策略层一致：B 腿敞口取 A 腿的 β 倍，并按两腿乘数归一。
  const multA = specOf(legA)?.multiplier ?? 1;
  const multB = specOf(legB)?.multiplier ?? 1;
  const hedge = combo ? spreadHedge(combo, beta, multA, multB) : { a: 1, b: 1 };
  const lotsA = hedge.a;
  const lotsB = hedge.b;

  /** 组账本口径的两腿浮动盈亏视图（元）：只统计本组合成交归集，不扫账户持仓。 */
  const comboRisk = combo
    ? comboRiskOf(combo.id, legA, legB, ledger, instruments, (id) => lastPrices[id] ?? 0)
    : null;
  /** 熔断告警：开启 maxLoss 且组合浮亏已越过阈值。 */
  const killAlert = Boolean(
    combo &&
      combo.maxLoss > 0 &&
      comboRisk &&
      comboRisk.pnl !== null &&
      comboRisk.pnl <= -combo.maxLoss,
  );
  /** 成对下单的保证金预估（双边足额）与账户可用资金，缺数据时不拦截下单。 */
  const estimatedMargin = combo
    ? pairMarginEstimate(legA, lotsA, legB, lotsB, instruments, (id) => lastPrices[id] ?? 0)
    : null;
  const availableBalance = snap?.account?.available ?? null;
  /** 组合价值价差（元/组）：两腿 `价格 × 乘数 × 手数` 之差。 */
  const valueSpread =
    combo && quoteA.last !== null && quoteB.last !== null
      ? quoteA.last * multA * lotsA - quoteB.last * multB * lotsB
      : null;
  const spreadUnit = combo ? spreadUnitOf(combo) : "点";
  const zOf = (spread: number | null, mean?: number, std?: number) =>
    spread !== null && mean !== undefined && std !== undefined && std > 0
      ? (spread - mean) / std
      : null;
  const liveZ = zOf(finiteSpread, previewLatest?.mean, previewLatest?.std);

  // tick 级滚动 z：窗口 = 「去掉最新已完成样本的尾部 window-1 根 + 当前实时价差」，
  // 样本数恰为 window。与分钟口径（liveZ：基准窗口不含当前样本、只换分子）相比，
  // 窗口随实时样本滚动——盘中价差变化同时进入分子与分母，信号时效能到秒级。
  // 预热不足 window 根历史点时返回 null，调用方回退 liveZ。
  const tickZ = useMemo(() => {
    const w = Math.max(2, combo?.window ?? 60);
    const points = preview?.points;
    if (combo?.mode === "fixed" || finiteSpread === null || !points || points.length < w) {
      return null;
    }
    // points 最后一根是最新已完成样本；再取尾部 w-1 根与实时价差组成完整窗口。
    const closes = points.map((p) => p.close);
    const samples = [...closes.slice(closes.length - w, closes.length - 1), finiteSpread];
    const mean = samples.reduce((a, b) => a + b, 0) / samples.length;
    const varSum = samples.reduce((a, b) => a + (b - mean) * (b - mean), 0);
    const std = Math.sqrt(varSum / (samples.length - 1));
    if (!(std > 0)) return null;
    const z = (finiteSpread - mean) / std;
    return Number.isFinite(z) ? z : null;
  }, [combo?.mode, combo?.window, preview?.points, finiteSpread]);

  /** 信号 z：tick 级滚动窗口优先，预热不足时回退分钟口径（liveZ）。 */
  const signalZ = tickZ ?? liveZ;

  // 告警判定：熔断浮亏 > 触及开仓阈值 > 回归平仓区间，同一组合同一类 60s 只响一次。
  // fixed 模式阈值是价差单位直接比；diff/ols 用实时 z 分。
  useEffect(() => {
    if (!combo) return;
    const sig = combo.mode === "fixed" ? finiteSpread : signalZ;
    const kind = killAlert
      ? "kill"
      : sig !== null && Math.abs(sig) >= combo.entryZ
        ? "entry"
        : sig !== null && Math.abs(sig) <= combo.exitZ && comboRisk?.direction != null
          ? "exit"
          : null;
    if (kind === null) return;
    const key = `${combo.id}|${kind}`;
    const now = Date.now();
    if (alertStateRef.current.key === key && now - alertStateRef.current.at < 60_000) return;
    alertStateRef.current = { key, at: now };
    const text =
      kind === "kill"
        ? `${combo.name}：组合浮亏 ${num(comboRisk?.pnl ?? 0, 0)} 元已越过熔断线 ${num(combo.maxLoss, 0)} 元`
        : kind === "entry"
          ? `${combo.name}：信号 ${num(sig, 2)} 越过开仓阈值，考虑按口径方向开仓`
          : `${combo.name}：信号 ${num(sig, 2)} 回到平仓区间，考虑止盈离场`;
    setAlertNote(text);
    if (alertPrefs.sound) playAlertBeep(kind === "kill" ? 4 : 2);
    if (alertPrefs.notify) pushSystemNotification("套利信号告警", text);
    // comboRisk 是每帧新对象，但判定走 60s 冷却重跑无害；列进依赖避免遗漏告警。
  }, [combo, finiteSpread, signalZ, killAlert, alertPrefs, comboRisk]);

  const updateActive = (patch: Partial<SpreadParams>) => {
    setBook((prev) => ({
      ...prev,
      // 改腿时同步组合名，矩阵与组合列表共用一个口径。
      combos: prev.combos.map((c) =>
        c.id === prev.activeId ? withSyncedName({ ...c, ...patch }) : c,
      ),
    }));
  };

  const selectCombo = (id: string) => {
    setBook((prev) => ({ ...prev, activeId: id }));
    setPreview(null);
    setHistory(null);
    setPreviewErr("");
    setResult(null);
    // 切组合时顺手确认两腿在订阅表里：当初并发首次订阅失败、或网关重启丢掉订阅的腿，
    // 在切到这条组合时自动补上（已订阅的腿是空操作）。
    const target = book.combos.find((c) => c.id === id);
    if (target) {
      const legs = [target.legA.trim(), target.legB.trim()].filter(
        (leg) => leg && !isContinuousLeg(leg),
      );
      marketApi.ensureSubscribed(legs);
    }
  };

  const createCombo = () => {
    const combo = newCombo();
    setBook((prev) => ({ ...prev, combos: [...prev.combos, combo], activeId: combo.id }));
    setPreview(null);
    setHistory(null);
    setResult(null);
  };

  const duplicateCombo = () => {
    if (!combo) return;
    // 名字由两腿派生，副本与原件同名（id 不同）；改腿后自然分开，不再加「副本」后缀。
    const copy = newCombo(combo);
    setBook((prev) => ({ ...prev, combos: [...prev.combos, copy], activeId: copy.id }));
  };

  const deleteCombo = () => {
    if (!combo) return;
    if (!window.confirm(`确认删除组合 ${combo.name}？`)) return;
    setBook((prev) => {
      const combos = prev.combos.filter((c) => c.id !== combo.id);
      return {
        ...prev,
        combos,
        activeId: prev.activeId === combo.id ? (combos[0]?.id ?? null) : prev.activeId,
      };
    });
    setPreview(null);
    setHistory(null);
    setResult(null);
  };

  const runBacktest = async () => {
    if (!combo) return;
    const reason = validateSpreadParams(combo);
    if (reason) {
      setError(reason);
      return;
    }
    setBusy(true);
    setError("");
    setNote("");
    try {
      setResult(await api.runBacktest(toSpreadBacktestRequest(combo)));
      setNote("回测完成");
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const exportReport = async () => {
    if (!combo) return;
    const reason = validateSpreadParams(combo);
    if (reason) {
      setError(reason);
      return;
    }
    setExporting(true);
    setError("");
    try {
      const path = await api.exportReport(toSpreadBacktestRequest(combo));
      setNote(`报告已生成：${path}`);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setExporting(false);
    }
  };

  /** 单腿下单：由 TradeTicket 回调，失败展示在页面横幅。 */
  const submitOne = async (order: ManualOrder) => {
    setError("");
    setNote("");
    try {
      const id = await api.placeOrder(order);
      if (id === null) {
        const s = await refreshTrading();
        setError(s.live?.last_reject ?? "委托已被风控拒绝");
      } else {
        setNote(`委托已提交：本地单号 ${id}`);
        await refreshTrading();
      }
    } catch (e) {
      setError(errorText(e));
    }
  };

  const cancel = async (id: number) => {
    setError("");
    try {
      await api.cancelOrder(id);
      setNote(`已发送撤单：单号 ${id}`);
      await refreshTrading();
    } catch (e) {
      setError(errorText(e));
    }
  };

  const closeOne = async (p: Position, qty: number, offset?: "close_today" | "close_yesterday") => {
    setError("");
    try {
      const report = await api.closePosition(p.instrument, p.side, qty, offset ?? null);
      setNote(
        report.rejected > 0
          ? `平仓提交 ${report.submitted.length} 笔，被拒 ${report.rejected} 笔：${report.reason ?? ""}`
          : `平仓已提交 ${report.submitted.length} 笔`,
      );
      await refreshTrading();
    } catch (e) {
      setError(errorText(e));
    }
  };

  const saveStop = async (p: Position, levels: StopLevelsInput) => {
    setError("");
    try {
      await api.setPositionStop(
        p.instrument,
        p.side,
        levels.stop_loss_ticks,
        levels.take_profit_ticks,
        levels.trailing_ticks,
      );
      setNote("止损止盈已更新");
      await refreshTrading();
    } catch (e) {
      setError(errorText(e));
    }
  };

  /**
   * 成对开仓（执行状态机）：B 腿先挂限价当被动腿，A 腿作为主动腿按成交比例
   * 追价对冲；被动腿超时撤单、主动腿追价失败则平裸腿，全程逐腿回执见 exec。
   */
  const submitPair = async (side: "long" | "short", lots: number, lotsA: number) => {
    if (!combo) return;
    const aDir: "buy" | "sell" = side === "long" ? "buy" : "sell";
    const bDir: "buy" | "sell" = side === "long" ? "sell" : "buy";
    const qb = quoteB;
    if (qb.last === null) throw new Error("等待 B 腿最新价，暂时无法下单");
    // 可交易性预检：主动腿在锁死板追价必然轮空（还要触发平裸腿），直接拒绝。
    const checkA = tradabilityOf(quoteA, aDir, false);
    if (!checkA.ok) throw new Error(checkA.reason);
    const tickSize = specOf(legA)?.tick_size ?? 1;
    const activeTouch = () => {
      const qa = quoteA;
      if (qa.last === null) return null;
      const touch = aDir === "buy" ? (qa.ask ?? qa.last) : (qa.bid ?? qa.last);
      const beyond = touch + (aDir === "buy" ? tickSize : -tickSize);
      // 追价超价不得越过涨跌停边界，否则必然废单；缺涨跌停数据时不裁剪。
      const clamp = (p: number) => {
        if (qa.limit_up !== null && p > qa.limit_up) return qa.limit_up;
        if (qa.limit_down !== null && p < qa.limit_down) return qa.limit_down;
        return p;
      };
      return { touch: clamp(touch), beyond: clamp(beyond) };
    };

    setError("");
    setNote("");
    setExec(null);
    const st = await executePairOrder(
      {
        passive: {
          leg: "b",
          instrument: legB,
          direction: bDir,
          qty: lots,
          price: bDir === "buy" ? (qb.ask ?? qb.last) : (qb.bid ?? qb.last),
        },
        active: { leg: "a", instrument: legA, direction: aDir, qty: lotsA, price: 0 },
        passiveWaitMs: 10_000,
        chaseMs: 4_000,
        chaseMax: 2,
      },
      {
        place: (o) => api.placeOrder({ ...o, combo: combo.id }),
        cancel: (id) => api.cancelOrder(id),
        flatten: (inst, s) => api.closePosition(inst, s, null, null).then(() => undefined),
        pollOrder: async (id) => {
          const s = await api.tradingSnapshot();
          const o =
            s.gateway?.orders.find((x) => x.id === id) ??
            s.live?.orders.find((x) => x.id === id);
          if (o) {
            // 轮询顺手刷新页面快照，底部委托表与执行回执保持一致。
            setSnap(s.live);
            setGateway(s.gateway);
            return { status: o.status, filled_qty: o.filled_qty, avg_price: o.avg_fill_price };
          }
          return null;
        },
        activePrice: (attempt) => {
          const t = activeTouch();
          if (t === null) return null;
          return attempt === 0 ? t.touch : t.beyond;
        },
        onUpdate: setExec,
      },
    );
    await refreshTrading();
    if (st.phase === "done") setNote(st.note);
    else setError(st.note);
  };

  // 条件委托：布防后按所选口径的信号阈值自动成对开仓。发单期间 firingRef 挡住
  // 重入，触发后按配置决定是否保持布防；状态只在会话内存里，刷新即失效。
  useEffect(() => {
    if (!trigger.enabled || !combo || !canTrade || firingRef.current) return;
    if (validateSpreadParams(combo)) return;
    const sig = trigger.metric === "z" ? signalZ : finiteSpread;
    if (sig === null) return;
    if (Date.now() - lastFireAt.current < trigger.cooldownSec * 1000) return;
    const hit = trigger.side === "long" ? sig <= -trigger.threshold : sig >= trigger.threshold;
    if (!hit) return;
    firingRef.current = true;
    lastFireAt.current = Date.now();
    const keep = trigger.keepArmed;
    setTrigger((cur) => ({ ...cur, enabled: keep, firedAt: new Date().toISOString() }));
    setNote(`${combo.name}：条件委托触发，成对开仓中…`);
    void submitPair(trigger.side, lotsB, lotsA)
      .catch((e) => setError(errorText(e)))
      .finally(() => {
        firingRef.current = false;
      });
    // submitPair 闭包依赖当帧的行情快照，触发时机就是「拿到信号的那一帧」，
    // 不列入依赖：引用每帧变化会让 effect 失去意义。
  }, [combo, canTrade, trigger, finiteSpread, signalZ, lotsA, lotsB]);

  /**
   * 监控矩阵的熔断处置：按组账本归集的净持仓平掉该组合。
   * 平仓单携带组合标签，成交归集回本组合账本；组账本手数超过账户可平
   * （手动干预过账户）时由后端拒绝并展示，不静默缩量。
   */
  const flattenCombo = async (c: SpreadCombo) => {
    setError("");
    try {
      const legs = comboLegsOf(ledger, c.id);
      if (legs.length === 0) {
        setNote(`${c.name}：组账本无持仓`);
        return;
      }
      let submitted = 0;
      for (const l of legs) {
        // 多单平卖、空单平买。
        if (l.longQty > 0) {
          const r = await api.closePosition(l.instrument, "long", l.longQty, null, c.id);
          submitted += r.submitted.length;
        }
        if (l.shortQty > 0) {
          const r = await api.closePosition(l.instrument, "short", l.shortQty, null, c.id);
          submitted += r.submitted.length;
        }
      }
      setNote(`${c.name}：按组账本平仓已提交 ${submitted} 笔`);
      await refreshTrading();
    } catch (e) {
      setError(`熔断平仓失败：${errorText(e)}`);
    }
  };

  const toPrice = (id: string, ticks: number | null) =>
    ticks === null ? null : ticks * (specOf(id)?.tick_size ?? 1);

  const signalValue = finiteSpread ?? previewLatest?.spread ?? 0;
  const signal = combo ? spreadSignalText(combo, signalValue) : "-";

  return (
    <div className="desk spread-page">
      <div className="page-head">
        <div>
          <h1>套利</h1>
          <p>
            组合与价差口径三个分区共用一份；交易区看实时价差与下单，矩阵同屏监控全部组合，回测区跑区间绩效，
            切换不清空彼此状态。两腿价差按 tick 更新，z / β / 半衰期 / 协整 ADF 每分钟基于已落盘的
            1 分钟 K 线刷新，与回测同口径。
          </p>
        </div>
      </div>

      {/* 三区页签栏：左侧切分区，右侧只放当前分区的操作，切区不引起页头高度变化 */}
      <div className="spread-tabsbar">
        <Tabs
          value={zone}
          onChange={setZone}
          className="spread-zone-tabs"
          items={[
            { key: "trade", label: "交易区" },
            { key: "backtest", label: "回测区" },
          ]}
        />
        <div className="spread-tabsbar-actions">
          {zone === "trade" && (
            <>
              <button
                className="ghost small-btn"
                onClick={onPickSource}
                title="切换行情源 / 交易账户"
                disabled={running}
              >
                {source ? `账户 ${source}` : "仅本地数据"}
              </button>
              {running ? (
                <button className="ghost" onClick={() => void stopSession()} disabled={sessionBusy}>
                  {sessionBusy
                    ? "停止中…"
                    : `停止会话 · ${sessionMode === "ctp" ? "CTP" : "模拟盘"}`}
                </button>
              ) : (
                <button className="primary" onClick={() => void startSession()} disabled={sessionBusy}>
                  {sessionBusy ? "启动中…" : source ? "启动 CTP 实盘" : "启动模拟盘"}
                </button>
              )}
              <div className="spread-alert-prefs">
                <label className="alert-toggle" title="信号触发时播放提示音">
                  <input
                    type="checkbox"
                    checked={alertPrefs.sound}
                    onChange={(e) => {
                      const next = { ...alertPrefs, sound: e.target.checked };
                      setAlertPrefs(next);
                      saveAlertPrefs(next);
                      if (next.sound) playAlertBeep(1);
                    }}
                  />
                  <span>声音</span>
                </label>
                <label className="alert-toggle" title="信号触发时推送系统通知">
                  <input
                    type="checkbox"
                    checked={alertPrefs.notify}
                    onChange={(e) => {
                      const next = { ...alertPrefs, notify: e.target.checked };
                      setAlertPrefs(next);
                      saveAlertPrefs(next);
                      if (next.notify) {
                        const hint = requestNotifyPermission();
                        if (hint) setAlertNote(hint);
                      }
                    }}
                  />
                  <span>系统通知</span>
                </label>
                <span className="spread-param-state" title={alertNote || invalid || "参数有效"}>
                  {alertNote || invalid || "参数有效"}
                </span>
              </div>
              <button className="ghost" onClick={() => void refreshPreview()} disabled={!combo}>
                刷新统计
              </button>
            </>
          )}
          {zone === "backtest" && (
            <>
              {result && (
                <button className="ghost" onClick={() => void exportReport()} disabled={exporting}>
                  {exporting ? "生成中…" : "导出 HTML 报告"}
                </button>
              )}
              <button
                className="primary"
                onClick={() => void runBacktest()}
                disabled={!combo || busy}
              >
                {busy ? "运行中…" : "开始回测"}
              </button>
            </>
          )}
        </div>
      </div>

      {(error || feedError) && (
        <ErrorBanner
          message={error || feedError}
          onClose={() => {
            setError("");
            marketApi.setError("");
          }}
        />
      )}
      {note && (
        <div className="banner">
          <span>{note}</span>
        </div>
      )}

      <div className="spread-zone-panel" hidden={zone !== "trade"}>
        <SpreadZone hint="组合与价差口径在此调整，回测区共用同一份；下方依次为图表与下单、持仓委托、全组合监控矩阵。">
          <div className="split">
            <Card dense title="套利组合" subtitle={`${book.combos.length} 个`}>
              <ComboListLive
                combos={book.combos}
                activeId={book.activeId}
                onSelect={selectCombo}
                onCreate={createCombo}
                onDuplicate={duplicateCombo}
                onDelete={deleteCombo}
              />
            </Card>

            <Card dense title="组合参数" subtitle={invalid ?? "参数有效"}>
              {combo ? (
                <SpreadParamFields
                  value={combo}
                  onChange={updateActive}
                  instruments={instruments}
                  section="common"
                />
              ) : (
                <Empty text="请先新建套利组合" />
              )}
              {combo && (isContinuousLeg(combo.legA) || isContinuousLeg(combo.legB)) && (
                <p className="muted small">
                  连续合约无法订阅实时行情与下单，两腿请填写具体月份合约（如 rb2601）。
                </p>
              )}
            </Card>
          </div>

          <div className="spread-trade-grid">
            <Card
              dense
              className="spread-trade-chart"
              title={combo ? `${combo.legA} - ${combo.legB}` : "组合行情"}
              subtitle={previewLatest ? `最新 ${previewLatest.dt}` : "等待分钟统计"}
            >
              {combo ? (
                <>
                  <div className="grid cols-4">
                    <Stat
                      label="实时价差"
                      value={finiteSpread === null ? "-" : num(finiteSpread, 3)}
                      hint={`${signal}（单位 ${spreadUnit}）`}
                    />
                    <Stat
                      label="组合价值价差"
                      value={valueSpread === null ? "-" : num(valueSpread, 0)}
                      hint={`元/组：A 腿 ${lotsA} 手×${num(multA, 0)} − B 腿 ${lotsB} 手×${num(multB, 0)}`}
                    />
                    <Stat
                      label="z-score"
                      value={num(previewLatest?.z ?? null)}
                      hint={`分钟窗口口径 · 实时 z ${num(signalZ, 2)}（滚动窗口含当前样本）`}
                    />
                    <Stat
                      label="β 对冲比率"
                      value={num(chartBeta, 3)}
                      hint={
                        combo.mode === "ols"
                          ? `当前周期统计；A 腿 ${lotsA} 手 / B 腿 ${lotsB} 手`
                          : "固定 1:1（diff 口径）"
                      }
                    />
                    <Stat label="均值" value={num(previewLatest?.mean ?? null, 3)} hint="1m 窗口，价差价格水平" />
                    <Stat label="标准差" value={num(previewLatest?.std ?? null, 3)} hint="历史窗口样本标准差" />
                    <Stat
                      label="半衰期"
                      value={num(previewLatest?.half_life ?? null, 1)}
                      hint="bar 数"
                    />
                    <Stat
                      label="ADF t"
                      value={num(previewLatest?.coint_t ?? null, 2)}
                      hint="协整检验：< -2.86 通过 5% 临界"
                    />
                  </div>
                  <div className="hr" />
                  <Tabs
                    value={chartView}
                    onChange={setChartView}
                    items={[
                      { key: "candle", label: "价差 K 线" },
                      { key: "z", label: "z-score 曲线" },
                    ]}
                  />
                  {chartView === "candle" ? (
                    history && history.points.length > 1 ? (
                      <SpreadCandleChart
                        points={history.points}
                        entryZ={combo.entryZ}
                        exitZ={combo.exitZ}
                        stopZ={combo.stop}
                        spreadLabel={spreadLabelOf(combo)}
                        mode={combo.mode}
                        mean={historyLatest?.mean ?? null}
                        std={historyLatest?.std ?? null}
                        period={history?.period ?? combo.period}
                        unit={spreadUnit}
                        live={
                          finiteSpread !== null && liveDt ? { dt: liveDt, value: finiteSpread } : null
                        }
                        legs={historyLegs}
                        resetKey={`${combo.id}|candle|${combo.period}|${combo.mode}|${combo.priceSpace}`}
                        fill
                      />
                    ) : (
                      <Empty text={historyErr || "所选周期的历史数据不足，无法生成价差 K 线"} />
                    )
                  ) : preview && preview.points.length > 1 ? (
                    <SpreadChart
                      points={preview.points}
                      entryZ={combo.entryZ}
                      exitZ={combo.exitZ}
                      stopZ={combo.stop}
                      spreadLabel={spreadLabelOf(combo)}
                      absolute={combo.mode === "fixed"}
                      period={preview.period}
                      unit={combo.mode === "fixed" ? spreadUnit : "z"}
                      live={
                        combo.mode === "fixed"
                          ? finiteSpread !== null && liveDt
                            ? { dt: liveDt, value: finiteSpread }
                            : null
                          : signalZ !== null && liveDt
                            ? { dt: liveDt, value: signalZ }
                            : null
                      }
                      resetKey={`${combo.id}|z|${combo.mode}|${combo.priceSpace}`}
                      legs={previewLegs}
                      fill
                    />
                  ) : (
                    <Empty text={previewErr || "等待 1 分钟 K 线落盘后生成价差曲线"} />
                  )}
                  <p className="muted small">
                    口径 {spreadCalcText({ ...combo, lots: lotsB }, chartView === "candle" ? chartBeta : (previewLatest?.beta ?? null), lotsA)}
                    {" · "}单位 {spreadUnit} · 乘数 {num(multA, 0)}/{num(multB, 0)}
                    {" · "}下方副图为两腿价格（A 左轴 {legA || "-"} / B 右轴 {legB || "-"}）
                    {" · "}断点处为非交易时段或单腿缺行情，不做插补
                  </p>
                  <p className="muted small">
                    {chartView === "candle"
                      ? `K 线周期 ${history?.period ?? combo.period} · 载入 ${history?.points.length ?? 0} 根${
                          history && history.aligned > history.points.length
                            ? `（库里对齐 ${history.aligned} 根，只取最近一段）`
                            : ""
                        }`
                      : `统计周期 ${preview?.period ?? "1m"} · 载入 ${preview?.points.length ?? 0} 根 · z 窗口 ${combo.window} 根`}
                    {chartView === "candle" && history && history.aligned > history.points.length
                      ? " · 更早的行情把周期调粗（如 5m/15m）即可看到"
                      : ""}
                    {chartView === "candle" && history && history.bars_a !== history.bars_b
                      ? ` · 两腿不等长（${history.bars_a}/${history.bars_b} 根），仅绘制交集`
                      : ""}
                    {` · 价格空间 ${combo.mode === "fixed" ? "linear" : combo.priceSpace}`}
                    {statAt ? ` · 统计更新 ${statAt}` : ""}
                    {previewErr ? ` · ${previewErr}` : ""}
                    {chartView === "candle" && historyErr ? ` · ${historyErr}` : ""}
                  </p>
                </>
              ) : (
                <Empty text="请先新建套利组合" />
              )}
            </Card>

            <Card
              dense
              className="spread-trade-pair"
              title="成对下单"
              subtitle={canTrade ? "B 腿挂限价等待 · A 腿追价对冲" : "交易会话未就绪"}
            >
              {combo ? (
                <>
                  <PairOrderPanel
                    key={combo.id}
                    legA={legA}
                    legB={legB}
                    quoteA={quoteA}
                    quoteB={quoteB}
                    lotA={(lots) => spreadLegLots({ ...combo, lots }, beta, multA, multB)}
                    defaultLots={lotsB}
                    canTrade={canTrade}
                    running={running}
                    execState={exec}
                    availableBalance={availableBalance}
                    estimatedMargin={estimatedMargin}
                    bookA={{ bids: tickA?.bids ?? [], asks: tickA?.asks ?? [] }}
                    bookB={{ bids: tickB?.bids ?? [], asks: tickB?.asks ?? [] }}
                    onSubmit={submitPair}
                  />
                  <div className="hr" />
                  <SpreadTrigger
                    config={trigger}
                    onChange={setTrigger}
                    liveZ={signalZ}
                    liveSpread={finiteSpread}
                    lotsA={lotsA}
                    lotsB={lotsB}
                  />
                </>
              ) : (
                <Empty text="请先新建套利组合" />
              )}
            </Card>

            <Card
              dense
              className="spread-trade-single"
              title="单腿补单"
              subtitle={legTab === "a" ? legA : legB}
            >
              <Tabs
                value={legTab}
                onChange={setLegTab}
                items={[
                  { key: "a", label: `A 腿 ${legA || "-"}` },
                  { key: "b", label: `B 腿 ${legB || "-"}` },
                ]}
              />
              {combo && legTab === "a" && (
                <TradeTicket
                  instrument={legA}
                  spec={specOf(legA)}
                  lastPrice={quoteA.last}
                  bid={quoteA.bid}
                  ask={quoteA.ask}
                  canTrade={canTrade}
                  running={running}
                  positions={legPositions}
                  onSubmit={submitOne}
                />
              )}
              {combo && legTab === "b" && (
                <TradeTicket
                  instrument={legB}
                  spec={specOf(legB)}
                  lastPrice={quoteB.last}
                  bid={quoteB.bid}
                  ask={quoteB.ask}
                  canTrade={canTrade}
                  running={running}
                  positions={legPositions}
                  onSubmit={submitOne}
                />
              )}
            </Card>

            <Card
              dense
              className="spread-trade-table"
              title="持仓 / 委托 / 成交"
              subtitle={fromGateway ? "柜台数据" : "本地账本"}
            >
              <Tabs
                value={bottom}
                onChange={setBottom}
                items={[
                  { key: "positions", label: `持仓 ${legPositions.length}` },
                  { key: "orders", label: `委托 ${legOrders.length}` },
                  { key: "fills", label: `成交 ${legFills.length}` },
                ]}
              />
              {bottom === "positions" && (
                <PositionsTable
                  positions={legPositions}
                  lastPrices={lastPrices}
                  specOf={specOf}
                  canTrade={canTrade}
                  onCloseQty={(p, qty, offset) => void closeOne(p, qty, offset)}
                  onSetStop={(p, levels) => void saveStop(p, levels)}
                />
              )}
              {bottom === "orders" && (
                <OrdersTable
                  orders={legOrders}
                  canTrade={canTrade}
                  onCancel={(id) => void cancel(id)}
                  toPrice={toPrice}
                />
              )}
              {bottom === "fills" && <FillsTable fills={legFills} toPrice={toPrice} />}
            </Card>

            <Card
              dense
              className="spread-trade-matrix"
              title="监控矩阵"
              subtitle={`${book.combos.length} 个组合 · ${running ? "会话运行中" : "未运行会话"} · 点击行切换组合`}
              actions={
                <button className="ghost small-btn" onClick={() => setMatrixOpen((v) => !v)}>
                  {matrixOpen ? "收起" : "展开"}
                </button>
              }
            >
              {matrixOpen ? (
                <SpreadMatrixLive
                  combos={book.combos}
                  stats={matrixStats}
                  statsAt={matrixAt}
                  positions={snap?.positions ?? []}
                  ledger={ledger}
                  instruments={instruments}
                  activeId={book.activeId}
                  onSelect={selectCombo}
                  onFlatten={(c) => void flattenCombo(c)}
                />
              ) : (
                <p className="muted small">
                  全部 {book.combos.length} 个组合的实时价差、z、β、浮盈与熔断状态已收起。
                </p>
              )}
            </Card>
          </div>
        </SpreadZone>
      </div>

      <div className="spread-zone-panel" hidden={zone !== "backtest"}>
        <SpreadZone hint="区间、资金与滑点只进回测请求，不影响实时委托；下单参数在交易区顶部。">
          <div className="spread-backtest">
            <Card
              dense
              className="spread-backtest-form"
              title="回测参数"
              subtitle={invalid ?? "参数有效"}
            >
              {combo ? (
                <SpreadParamFields
                  value={combo}
                  onChange={updateActive}
                  instruments={instruments}
                  section="backtest"
                />
              ) : (
                <Empty text="请先新建套利组合" />
              )}
            </Card>

            <div className="spread-backtest-result">
              {result ? (
                <BacktestResultView result={result} />
              ) : (
                <Card dense title="回测结果" subtitle="区间回测的绩效、权益与成交明细">
                  <Empty
                    text={busy ? "回测运行中…" : "尚无结果：设置区间与成本后点击「开始回测」"}
                  />
                </Card>
              )}
            </div>
          </div>
        </SpreadZone>
      </div>
    </div>
  );
}
