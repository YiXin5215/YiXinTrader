import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export {
  onDataChanged,
  onMdBar,
  onMdStatus,
  onMdTick,
  onTradingError,
  onTradingSnapshot,
  onTradingStopped,
} from "../shared/api/events";

/** 回测进度：processed/total 为已处理的 K 线或 tick 条数。 */
export interface BacktestProgress {
  processed: number;
  total: number;
  current: string | null;
}

export function onBacktestProgress(cb: (progress: BacktestProgress) => void): Promise<UnlistenFn> {
  return listen<BacktestProgress>("backtest-progress", (e) => cb(e.payload));
}
