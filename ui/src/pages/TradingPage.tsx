import { useCallback, useEffect, useState } from "react";
import { api, onTradingError, onTradingSnapshot, onTradingStopped } from "../api";
import { RiskAlertList } from "../components/risk/RiskAlertList";
import { OrderMonitor } from "../components/risk/OrderMonitor";
import { RiskMeters } from "../components/risk/RiskMeters";
import { ConnTimeline } from "../components/trading/ConnTimeline";
import { OrderJournalPanel } from "../components/trading/OrderJournalPanel";
import {
  AccountStrip,
  EquityCostPanel,
  ReconcilePanel,
  SESSION_TEXT,
} from "../components/Trading";
import { PositionHistory } from "../components/PositionHistory";
import { errorText, money } from "../format";
import type {
  AppConfig,
  InstrumentSpec,
  LiveSnapshot,
  PortfolioVar,
  ReconcileReport,
  TradingSnapshot,
} from "../types";
import { Card, Empty, ErrorBanner, Tabs } from "../ui";

type Mode = "paper" | "ctp";
/** 页内分区：账户总览、实时风险、告警留痕、委托流水、对账与持仓；各区块常驻，切换不丢筛选状态。 */
type Zone = "overview" | "risk" | "alerts" | "journal" | "history";

/** 账户风控：资金、实时风险指标、风控告警留痕、柜台对账、净值归因与持仓历史；下单与启停在交易台。 */
export default function TradingPage({
  source,
  onPickSource,
  instruments,
}: {
  /** 右上角行情源，行情与交易统一使用；undefined 表示仅本地数据。 */
  source?: string;
  onPickSource?: () => void;
  instruments: InstrumentSpec[];
}) {
  const [snap, setSnap] = useState<LiveSnapshot | null>(null);
  const [running, setRunning] = useState(false);
  const [sessionMode, setSessionMode] = useState<Mode>("paper");
  const [gateway, setGateway] = useState<TradingSnapshot["gateway"]>(null);
  const [error, setError] = useState("");
  const [reconcile, setReconcile] = useState<ReconcileReport | null>(null);
  const [reconciling, setReconciling] = useState(false);
  /** 风控阈值来源：与后端同一份 AppConfig，只作展示，不在本页修改。 */
  const [config, setConfig] = useState<AppConfig | null>(null);
  const [zone, setZone] = useState<Zone>("overview");
  const [varData, setVarData] = useState<PortfolioVar | null>(null);
  const [varBusy, setVarBusy] = useState(false);

  const loadVar = useCallback(async () => {
    setVarBusy(true);
    try {
      setVarData(await api.portfolioVar());
    } catch {
      // 无会话/无持仓时后端返回空结果；网络类错误不打断页面。
    } finally {
      setVarBusy(false);
    }
  }, []);

  const refresh = useCallback(async () => {
    const s = await api.tradingSnapshot();
    setRunning(s.running);
    setSessionMode(s.mode);
    setSnap(s.live);
    setGateway(s.gateway);
  }, []);

  useEffect(() => {
    let alive = true;
    let unlisteners: (() => void)[] = [];
    void Promise.all([
      onTradingSnapshot((s) => setSnap(s)),
      onTradingStopped(() => setRunning(false)),
      onTradingError((msg) => setError(msg)),
    ]).then((fns) => {
      if (alive) unlisteners = fns;
      else fns.forEach((f) => f());
    });
    void refresh().catch(() => undefined);
    return () => {
      alive = false;
      unlisteners.forEach((f) => f());
    };
  }, [refresh]);

  // 运行中每秒轻量兜底：柜台资金与连接状态不走事件；live 快照由事件推送，
  // 轮询只取会话状态与柜台快照，避免每秒全量序列化净值曲线与流水。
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
  // CTP 会话以柜台资金为准，模拟盘用本地账户簿。
  const accountView = isCtp && gateway?.logged_in ? gateway.account : snap?.account;

  const runReconcile = async () => {
    setReconciling(true);
    setError("");
    try {
      setReconcile(await api.reconcileNow());
    } catch (e) {
      setError(errorText(e));
    } finally {
      setReconciling(false);
    }
  };

  // 风控阈值进页读一次：改 app.toml 后需重启会话，重进页面自然会重新拉取。
  useEffect(() => {
    void api
      .loadConfig()
      .then(setConfig)
      .catch(() => undefined);
  }, []);

  // 风险度量按需计算：只在「风险监控」区且会话运行时拉取，15 秒刷新。
  useEffect(() => {
    if (zone !== "risk" || !running) return;
    void loadVar();
    const timer = window.setInterval(() => void loadVar(), 15_000);
    return () => window.clearInterval(timer);
  }, [zone, running, loadVar]);

  const alerts = snap?.alerts ?? [];
  const criticalCount = alerts.filter((a) => a.level === "critical").length;

  return (
    <>
      <div className="page-head">
        <div>
          <h1>账户风控</h1>
          <p>
            资金、实时风险指标、告警留痕、委托流水、柜台对账、净值归因与持仓历史；下单与会话启停在交易台。
            风险指标与熔断判据同源（引擎账本），阈值在设置页的 [risk] / [monitor] 段调整。
          </p>
        </div>
        <div className="row gap">
          <span className={`tag ${running ? "up" : ""}`}>
            {running ? `运行中·${sessionMode === "ctp" ? "CTP" : "模拟盘"}` : "未运行"}
          </span>
          <span className="tag" title="行情与交易统一使用右上角行情源">
            {source || "仅本地数据"}
          </span>
          {onPickSource && !running && (
            <button className="ghost" onClick={onPickSource} title="在右上角切换行情源">
              切换行情源
            </button>
          )}
        </div>
      </div>

      <AccountStrip
        account={accountView}
        trades={snap?.trades}
        tradingDay={snap?.trading_day ?? gateway?.trading_day}
        halted={snap?.halted}
        haltReason={snap?.halt_reason}
        alerts={snap?.alerts}
        riskStats={snap?.risk_stats}
      />

      {error && <ErrorBanner message={error} onClose={() => setError("")} />}
      {snap?.last_reject && (
        <div className="banner error">
          <span>最近拒单：{snap.last_reject}</span>
          <button className="link" onClick={() => void refresh()}>
            刷新
          </button>
        </div>
      )}
      {isCtp && (
        <>
          {running && gateway?.health && gateway.health.state !== "ready" && (
            <div className="banner error">
              <span>
                柜台连接异常（{SESSION_TEXT[gateway.health.state]}），已暂停开仓
                {gateway.health.last_error ? `：${gateway.health.last_error}` : ""}
              </span>
            </div>
          )}
          {running && gateway?.health?.query_stale && (
            <div className="banner error">
              <span>柜台查询超时，资金/持仓数据可能过期，已暂停开仓</span>
            </div>
          )}
        </>
      )}

      <div className="trading-tabsbar">
        <Tabs
          value={zone}
          onChange={setZone}
          items={[
            { key: "overview", label: "账户总览" },
            { key: "risk", label: snap?.halted ? "风险监控 · 熔断" : "风险监控" },
            { key: "alerts", label: `告警流水 ${alerts.length}` },
            { key: "journal", label: "交易记录" },
            { key: "history", label: "对账与持仓" },
          ]}
        />
        <div className="trading-tabsbar-actions">
          <span className="tag" title="资金条按柜台口径，风险指标按引擎账本">
            {isCtp ? "柜台账本" : "本地账本"}
          </span>
          {snap && (
            <span className="tag" title="日内亏损进度的分母基准（权益 − 日初权益）">
              日内基准·{money(snap.day_start_equity)}
            </span>
          )}
        </div>
      </div>

      <div className="trading-zone-panel" hidden={zone !== "overview"}>
        <Card
          dense
          title="实盘净值与成本归因"
          subtitle="按交易日采样 · 已实现与手续费来自成交回报"
        >
          <EquityCostPanel curve={snap?.equity_curve ?? []} costs={snap?.costs} />
        </Card>
      </div>

      <div className="trading-zone-panel" hidden={zone !== "risk"}>
        <Card
          dense
          title="交易监测"
          subtitle={
            snap?.risk_stats
              ? `报单 ${snap.risk_stats.orders_today} 笔 · 撤单 ${snap.risk_stats.cancels_today} 笔 · 拒单 ${snap.risk_stats.rejected_today} 笔`
              : "启动会话并下单后出现"
          }
        >
          <OrderMonitor stats={snap?.risk_stats} />
        </Card>
        <Card
          dense
          title="实时风险指标"
          subtitle="与熔断判据同源：分子分母均取引擎账本，阈值来自 app.toml 的 [monitor] / [risk]"
        >
          <RiskMeters
            ledger={snap}
            monitor={config?.monitor ?? null}
            risk={config?.risk ?? null}
            instruments={instruments}
            halted={Boolean(snap?.halted)}
            haltReason={snap?.halt_reason}
          />
        </Card>
        <Card
          dense
          title="风险度量（历史模拟 VaR）"
          subtitle="近 250 个交易日日收益率；缺日线数据的合约跳过并计入覆盖率"
          actions={
            <button className="ghost small-btn" disabled={varBusy} onClick={() => void loadVar()}>
              {varBusy ? "计算中…" : "刷新"}
            </button>
          }
        >
          {!varData || (varData.included === 0 && varData.skipped === 0) ? (
            <Empty text={running ? "暂无持仓或无日线数据" : "启动会话并持仓后计算"} />
          ) : (
            <>
              <div className="grid cols-4">
                <div className="stat">
                  <span className="stat-label">95% VaR</span>
                  <span className="stat-value down">{varData.var_95.toFixed(2)}</span>
                </div>
                <div className="stat">
                  <span className="stat-label">99% VaR</span>
                  <span className="stat-value down">{varData.var_99.toFixed(2)}</span>
                </div>
                <div className="stat">
                  <span className="stat-label">95% CVaR</span>
                  <span className="stat-value down">{varData.cvar_95.toFixed(2)}</span>
                </div>
                <div className="stat">
                  <span className="stat-label">组合市值</span>
                  <span className="stat-value">{varData.value.toFixed(2)}</span>
                </div>
              </div>
              <p className="muted small">
                覆盖 {varData.included} 个合约 · 跳过 {varData.skipped} 个 · {varData.days} 个共同交易日
                {varData.coverage < 0.8 && (
                  <strong className="down"> · 覆盖率 {Math.round(varData.coverage * 100)}%，低于 80%，结果仅供参考</strong>
                )}
              </p>
            </>
          )}
        </Card>
        <Card dense title="组合希腊字母" subtitle="按标的期货聚合：期权最新价反推 IV，缺价腿跳过并计数">
          {(snap?.portfolio_greeks ?? []).length === 0 ? (
            <Empty text="当前没有期权持仓" />
          ) : (
            <div className="table-wrap">
              <table>
                <thead>
                  <tr>
                    <th>标的</th>
                    <th>Delta 当量（手）</th>
                    <th>Gamma</th>
                    <th>Vega</th>
                    <th>Theta</th>
                    <th>腿数</th>
                    <th>跳过</th>
                  </tr>
                </thead>
                <tbody>
                  {(snap?.portfolio_greeks ?? []).map((g) => (
                    <tr key={g.underlying}>
                      <td className="mono">{g.underlying}</td>
                      <td className={g.delta_eq >= 0 ? "up" : "down"}>{g.delta_eq.toFixed(3)}</td>
                      <td>{g.gamma.toFixed(4)}</td>
                      <td>{g.vega.toFixed(2)}</td>
                      <td>{g.theta.toFixed(2)}</td>
                      <td>{g.legs}</td>
                      <td className={g.skipped > 0 ? "down" : ""}>
                        {g.skipped > 0 ? `${g.skipped} 腿缺价` : "0"}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </Card>
      </div>

      {isCtp && (
        <div className="trading-zone-panel" hidden={zone !== "risk"}>
          <Card
            dense
            title="连接监测"
            subtitle={
              gateway?.health
                ? `断开 ${gateway.health.disconnects} 次 · 重连 ${gateway.health.reconnects} 次 · ${gateway.health.events.length} 条事件`
                : "尚未建立柜台连接"
            }
          >
            <ConnTimeline events={gateway?.health?.events} />
          </Card>
        </div>
      )}

      <div className="trading-zone-panel" hidden={zone !== "alerts"}>
        <Card
          dense
          title="风控告警流水"
          subtitle={`${alerts.length} 条 · 危险 ${criticalCount} 条 · 按时间倒序`}
        >
          <RiskAlertList alerts={alerts} />
        </Card>
        <Card dense title="最近拒单" subtitle="下单成功后清空，仅反映最近一次本地校验/风控拒绝">
          {snap?.last_reject ? (
            <p className="mono">{snap.last_reject}</p>
          ) : (
            <Empty text="本次会话暂无拒单" />
          )}
        </Card>
      </div>

      <div className="trading-zone-panel" hidden={zone !== "journal"}>
        <Card
          dense
          title="交易记录"
          subtitle="读盘归档，会话未运行也可查；成交按 TradeID 去重，委托事件每次状态变化一行"
        >
          <OrderJournalPanel
            instruments={instruments}
            currentAccount={sessionMode === "paper" ? "模拟盘" : null}
          />
        </Card>
      </div>

      <div className="trading-zone-panel" hidden={zone !== "history"}>
        {isCtp && (
          <Card title="账本对账" subtitle="本地影子账本 vs 柜台真账本；只读比对，不自动改单">
            <ReconcilePanel report={reconcile} onRun={() => void runReconcile()} busy={reconciling} />
          </Card>
        )}
        <PositionHistory instruments={instruments} />
      </div>
    </>
  );
}
