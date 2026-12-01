import { yuan } from "../../format";
import { Icon } from "../../icons";
import type { Account, GatewayHealth, RiskAlert, RiskStats } from "../../types";
import { priceDigits } from "../../watchlist";
import { num } from "../../format";
import { SESSION_TEXT, sessionTone, toneOf } from "./shared";
import { fullStamp } from "./ConnTimeline";

/** 柜台连接状态灯：只有 `ready` 才允许开仓，其余状态都意味着暂停。 */
export function GatewayStatus({ health }: { health?: GatewayHealth | null }) {
  if (!health) {
    return <span className="conn-pill bad">柜台未连接</span>;
  }
  const stale = health.state === "ready" && health.query_stale;
  const recent = (health.events ?? []).slice(-3);
  const title = [
    `状态：${SESSION_TEXT[health.state]}（自 ${health.since}）`,
    health.reconnects > 0 ? `重连 ${health.reconnects} 次 / 断开 ${health.disconnects} 次` : null,
    health.last_query_ok_ts ? `最后查询成功：${health.last_query_ok_ts}` : null,
    health.last_event_ts ? `最后回报：${health.last_event_ts}` : "尚未收到回报",
    stale ? "资金/持仓查询超时，柜台数据可能过期，开仓已暂停" : null,
    health.last_error ? `最近错误：${health.last_error}` : null,
    recent.length > 0
      ? `近期事件：\n${recent
          .map((e) => `${fullStamp(e.ts)} ${SESSION_TEXT[e.state]}${e.detail ? ` · ${e.detail}` : ""}`)
          .join("\n")}`
      : null,
  ]
    .filter(Boolean)
    .join("\n");
  return (
    <span
      className={`conn-pill ${stale ? "warn" : sessionTone(health.state)}`}
      title={title}
    >
      <span className="conn-dot" />
      {SESSION_TEXT[health.state]}
      {stale && " · 查询超时"}
      {health.reconnects > 0 && ` · 重连 ${health.reconnects}`}
    </span>
  );
}

/** 账户核心指标横条：交易台顶部常驻，关键数字优先。 */
export function AccountStrip({
  account,
  trades,
  tradingDay,
  halted,
  haltReason,
  alerts,
  riskStats,
}: {
  account: Account | null | undefined;
  trades?: number;
  tradingDay?: string | null;
  halted?: boolean;
  haltReason?: string | null;
  alerts?: RiskAlert[];
  /** 报撤单笔数统计；监管测试「报撤单笔数监测」直接读顶部数字。 */
  riskStats?: RiskStats | null;
}) {
  const items: { label: string; value: string; tone?: string }[] = account
    ? [
        { label: "动态权益", value: yuan(account.equity) },
        { label: "可用资金", value: yuan(account.available) },
        { label: "保证金", value: yuan(account.margin) },
        // 期权买方权利金市值计入权益但不可动用，不单独列会让人算不平账。
        ...(account.frozen > 0 ? [{ label: "冻结", value: yuan(account.frozen) }] : []),
        { label: "浮动盈亏", value: yuan(account.unrealized_pnl), tone: toneOf(account.unrealized_pnl) },
        { label: "已实现盈亏", value: yuan(account.realized_pnl), tone: toneOf(account.realized_pnl) },
        { label: "手续费", value: yuan(account.commission) },
        { label: "成交笔数", value: String(trades ?? 0) },
        { label: "报单笔数", value: String(riskStats?.orders_today ?? 0) },
        { label: "撤单笔数", value: String(riskStats?.cancels_today ?? 0) },
        { label: "交易日", value: tradingDay ?? "-" },
      ]
    : [
        { label: "动态权益", value: "-" },
        { label: "可用资金", value: "-" },
        { label: "保证金", value: "-" },
        { label: "浮动盈亏", value: "-" },
        { label: "已实现盈亏", value: "-" },
        { label: "手续费", value: "-" },
        { label: "成交笔数", value: String(trades ?? 0) },
        { label: "报单笔数", value: String(riskStats?.orders_today ?? 0) },
        { label: "撤单笔数", value: String(riskStats?.cancels_today ?? 0) },
        { label: "交易日", value: "-" },
      ];

  // 只提示 15 分钟内的告警，避免历史告警长期挂在账户条上。
  const nowMs = Date.now();
  const latestAlert = alerts
    ?.filter((a) => a.level !== "info" && nowMs - new Date(a.ts).getTime() < 15 * 60_000)
    .slice(-1)[0];

  return (
    <div className="account-strip">
      {items.map((item) => (
        <div className="strip-stat" key={item.label}>
          <span className="strip-label">{item.label}</span>
          <span className={`strip-value mono ${item.tone ?? ""}`}>{item.value}</span>
        </div>
      ))}
      {latestAlert && (
        <div
          className={`strip-alert ${latestAlert.level}`}
          title={`${latestAlert.message}\n${latestAlert.ts}`}
        >
          <Icon name="bolt" size={13} />
          {latestAlert.level === "critical" ? "风控告警" : "风险提示"}
        </div>
      )}
      {halted && (
        <div className="strip-halt" title={haltReason ?? "触发风控熔断"}>
          <Icon name="bolt" size={13} />
          风控熔断
        </div>
      )}
    </div>
  );
}

/** 行情主标题：最新价、涨跌额/幅与关键统计。 */
export function QuoteHeader({
  instrument,
  name,
  last,
  change,
  changePct,
  tickSize,
  open,
  prevClose,
  high,
  low,
  volume,
  openInterest,
}: {
  instrument: string | null | undefined;
  name: string | null | undefined;
  last: number | null;
  change: number | null;
  changePct: number | null;
  tickSize: number;
  open: number | null | undefined;
  prevClose: number | null | undefined;
  high: number | null | undefined;
  low: number | null | undefined;
  volume: number | null | undefined;
  openInterest: number | null | undefined;
}) {
  const digits = priceDigits(tickSize);
  const tone = changePct === null ? "" : changePct > 0 ? "up" : changePct < 0 ? "down" : "";
  return (
    <div className="quote-head">
      <div className="quote-ident">
        <h2 className="mono">{instrument ?? "选择合约"}</h2>
        <span className="muted small">{name ?? "未获取合约规格"}</span>
      </div>
      <div className={`quote-price mono ${tone}`}>
        {last === null ? "—" : last.toFixed(digits)}
        <span className="quote-change">
          {change === null ? "" : `${change > 0 ? "+" : ""}${change.toFixed(digits)}`}
          {changePct === null ? "" : `  ${changePct > 0 ? "+" : ""}${changePct.toFixed(2)}%`}
        </span>
      </div>
      <div className="quote-stats">
        <span>今开 <b className="mono">{num(open, digits)}</b></span>
        <span>昨收 <b className="mono">{num(prevClose, digits)}</b></span>
        <span>最高 <b className="mono up">{num(high, digits)}</b></span>
        <span>最低 <b className="mono down">{num(low, digits)}</b></span>
        <span>成交量 <b className="mono">{volume == null ? "-" : volume.toLocaleString("zh-CN")}</b></span>
        <span>持仓量 <b className="mono">{openInterest == null ? "-" : openInterest.toLocaleString("zh-CN")}</b></span>
      </div>
    </div>
  );
}
