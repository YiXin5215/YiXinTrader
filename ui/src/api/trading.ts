import { invoke } from "@tauri-apps/api/core";
import type {
  AlgoRequest,
  BatchCancelReport,
  CancelScope,
  CloseReport,
  ComplianceEntry,
  JournalArchive,
  LiveSnapshot,
  ManualOrder,
  OrderEvent,
  PortfolioVar,
  ReconcileReport,
  SessionRequest,
  StrategyInstanceView,
  StoredPositionSnapshot,
  StrategyInstanceSpec,
  Trade,
  TradingPoll,
  TradingSnapshot,
} from "../types";

/** 实盘交易命令：会话、委托、算法单、日志、合规与对账。 */
export const tradingApi = {
  startPaper: (req: SessionRequest, intervalMs?: number) =>
    invoke<LiveSnapshot>("start_paper", { req, intervalMs: intervalMs ?? 60 }),
  startCtpTrading: (req: SessionRequest, account?: string) =>
    invoke<LiveSnapshot>("start_ctp_trading", { req, account: account ?? null }),
  stopTrading: () => invoke<void>("stop_trading"),
  tradingSnapshot: () => invoke<TradingSnapshot>("trading_snapshot"),
  tradingPoll: () => invoke<TradingPoll>("trading_poll"),

  /** 策略实例管理：多实例共享会话账户，实例出错只停用自身。 */
  addInstance: (spec: StrategyInstanceSpec) =>
    invoke<StrategyInstanceView>("strategy_instance_add", { spec }),
  /** 一键回放：用编辑器内容临时编译实例，不写 strategies/、不持久化配置。 */
  addInstanceSource: (spec: StrategyInstanceSpec, source: string) =>
    invoke<StrategyInstanceView>("strategy_instance_add_source", { spec, source }),
  removeInstance: (id: number) => invoke<void>("strategy_instance_remove", { id }),
  setInstanceEnabled: (id: number, enabled: boolean) =>
    invoke<void>("strategy_instance_set_enabled", { id, enabled }),
  reloadInstance: (id: number) => invoke<StrategyInstanceView>("strategy_instance_reload", { id }),
  /** 修改参数：按新参数重建实例（统计清零），成功后写回持久化配置。 */
  setInstanceParams: (id: number, params: Record<string, number>) =>
    invoke<StrategyInstanceView>("strategy_instance_set_params", { id, params }),
  /** 已保存的实例配置（不依赖运行中的会话）：会话参数展示自动订阅清单用。 */
  savedInstanceSpecs: () => invoke<StrategyInstanceSpec[]>("saved_instance_specs"),
  placeOrder: (order: ManualOrder) => invoke<number | null>("place_order", { order }),
  /** 创建本地算法单（TWAP / POV），返回父单号。 */
  spawnAlgo: (req: AlgoRequest) => invoke<number>("spawn_algo", { req }),
  cancelAlgo: (algoId: number) => invoke<void>("cancel_algo", { algoId }),
  resumeAlgo: (algoId: number) => invoke<void>("resume_algo", { algoId }),
  /** 组合历史模拟 VaR / CVaR（按当前持仓与日线计算）。 */
  portfolioVar: () => invoke<PortfolioVar>("portfolio_var"),
  cancelOrder: (orderId: number) => invoke<void>("cancel_order", { orderId }),
  /** 批量撤单：全撤 / 按合约 / 按勾选；只撤单不停开仓（停开仓用 `emergencyStop`）。 */
  cancelBatch: (scope: CancelScope) =>
    invoke<BatchCancelReport>("cancel_batch", { scope }),
  /** 改价：限价单撤单重发（返回新单号）；条件单只改触发价（返回原单号）。 */
  modifyOrder: (orderId: number, instrument: string, price: number) =>
    invoke<number | null>("modify_order", { orderId, instrument, price }),
  /** 急停：撤销全部活动委托 + 暂停全部新报单，返回可展示的结果文案。 */
  emergencyStop: (reason?: string | null) =>
    invoke<string>("emergency_stop", { reason: reason ?? null }),
  /** 解除人工急停；返回是否确有可解除的急停。 */
  resumeTrading: () => invoke<boolean>("resume_trading"),
  closePosition: (
    instrument?: string | null,
    side?: "long" | "short" | null,
    qty?: number | null,
    offset?: "close_today" | "close_yesterday" | null,
    combo?: string | null,
  ) =>
    invoke<CloseReport>("close_position", {
      instrument: instrument ?? null,
      side: side ?? null,
      qty: qty ?? null,
      offset: offset ?? null,
      combo: combo ?? null,
    }),
  setPositionStop: (
    instrument: string,
    side: "long" | "short",
    stopLossTicks: number,
    takeProfitTicks: number,
    trailingTicks: number,
  ) =>
    invoke<void>("set_position_stop", {
      instrument,
      side,
      stopLossTicks,
      takeProfitTicks,
      trailingTicks,
    }),
  latestPositionSnapshot: (account: string) =>
    invoke<StoredPositionSnapshot | null>("latest_position_snapshot", { account }),
  listPositionSnapshots: (account: string, limit = 30) =>
    invoke<StoredPositionSnapshot[]>("list_position_snapshots", { account, limit }),
  /** 交易归档索引：有委托事件或成交的账户与交易日（会话未运行也可查）。 */
  journalIndex: () => invoke<JournalArchive[]>("journal_index"),
  /** 某账户某交易日的委托事件（观测时间正序，最多 limit 条）。 */
  orderJournal: (account: string, day: string, limit = 500) =>
    invoke<OrderEvent[]>("order_journal", { account, day, limit }),
  /** 某账户某交易日的成交明细（成交时间正序，最多 limit 条）。 */
  tradeJournal: (account: string, day: string, limit = 500) =>
    invoke<Trade[]>("trade_journal", { account, day, limit }),
  /** 导出某账户某交易日的成交明细 CSV 到 output/，返回文件路径。 */
  tradeJournalExport: (account: string, day: string) =>
    invoke<string>("trade_journal_export", { account, day }),
  /** 导出某账户某交易日的委托事件 CSV 到 output/，返回文件路径。 */
  orderJournalExport: (account: string, day: string) =>
    invoke<string>("order_journal_export", { account, day }),
  /** 合规日志索引：有记录的账户与交易日（会话未运行也可查）。 */
  complianceIndex: () => invoke<JournalArchive[]>("compliance_index"),
  /** 某账户某交易日的合规记录（风控拦截/告警/柜台错误/连接事件）。 */
  complianceDay: (account: string, day: string, limit = 500) =>
    invoke<ComplianceEntry[]>("compliance_day", { account, day, limit }),
  /** 导出合规日志 CSV 到 output/，返回文件路径（报送附件用）。 */
  complianceExport: (account: string, day: string) =>
    invoke<string>("compliance_export", { account, day }),
  reconcileNow: () => invoke<ReconcileReport>("reconcile_now"),
};
