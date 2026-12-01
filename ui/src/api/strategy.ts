import { invoke } from "@tauri-apps/api/core";
import type {
  BacktestRequest,
  BacktestResult,
  OptimizeRequest,
  OptimizeResponse,
  StrategyInfo,
} from "../types";

/** 策略交易模块命令：策略管理与回测/优化。 */
export const strategyApi = {
  listStrategies: () => invoke<StrategyInfo[]>("list_strategies"),
  readStrategy: (name: string) => invoke<string>("read_strategy", { name }),
  saveStrategy: (name: string, source: string) => invoke<void>("save_strategy", { name, source }),

  runBacktest: (req: BacktestRequest) => invoke<BacktestResult>("run_backtest", { req }),
  /** 请求中止正在运行的回测，引擎在下一个进度点返回取消错误。 */
  cancelBacktest: () => invoke<void>("cancel_backtest"),
  runOptimize: (req: OptimizeRequest) => invoke<OptimizeResponse>("run_optimize", { req }),
  exportReport: (req: BacktestRequest, path?: string | null) =>
    invoke<string>("export_report", { req, path: path && path.length > 0 ? path : null }),
};
