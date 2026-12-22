import { invoke } from "@tauri-apps/api/core";
import { tradingApi as sharedTradingApi } from "../shared/api/trading";
import type {
  AlgoRequest,
  BatchCancelReport,
  CancelScope,
  CloseReport,
  LiveSnapshot,
  ManualOrder,
  PortfolioVar,
  ReconcileReport,
  SessionRequest,
  StrategyInstanceView,
  StrategyInstanceSpec,
  TradingPoll,
  TradingSnapshot,
} from "../types";

/** 实盘交易命令：会话、委托、算法单、日志、合规与对账。 */

export const tradingApi = {
  ...sharedTradingApi,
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
  /** 导出某账户某交易日的成交明细 CSV 到 output/，返回文件路径。 */
  tradeJournalExport: (account: string, day: string) =>
    invoke<string>("trade_journal_export", { account, day }),
  /** 导出某账户某交易日的委托事件 CSV 到 output/，返回文件路径。 */
  orderJournalExport: (account: string, day: string) =>
    invoke<string>("order_journal_export", { account, day }),
  reconcileNow: () => invoke<ReconcileReport>("reconcile_now"),
};
