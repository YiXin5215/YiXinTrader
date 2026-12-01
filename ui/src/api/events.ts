import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { DataChanged, LiveSnapshot, MdBar, MdStatus, MdTick } from "../types";

export function onTradingSnapshot(cb: (snap: LiveSnapshot) => void): Promise<UnlistenFn> {
  return listen<LiveSnapshot>("trading-snapshot", (e) => cb(e.payload));
}

/** 数据导入/删除/更新成功后的广播；各页据此自动刷新。 */
export function onDataChanged(cb: (payload: DataChanged) => void): Promise<UnlistenFn> {
  return listen<DataChanged>("data-changed", (e) => cb(e.payload));
}

export function onTradingStopped(cb: () => void): Promise<UnlistenFn> {
  return listen("trading-stopped", () => cb());
}

export function onTradingError(cb: (msg: string) => void): Promise<UnlistenFn> {
  return listen<string>("trading-error", (e) => cb(e.payload));
}

export function onMdTick(cb: (tick: MdTick) => void): Promise<UnlistenFn> {
  return listen<MdTick>("md-tick", (e) => cb(e.payload));
}

export function onMdBar(cb: (bar: MdBar) => void): Promise<UnlistenFn> {
  return listen<MdBar>("md-bar", (e) => cb(e.payload));
}

export function onMdStatus(cb: (status: MdStatus) => void): Promise<UnlistenFn> {
  return listen<MdStatus>("md-status", (e) => cb(e.payload));
}

/** 回测进度：processed/total 为已处理的 K 线或 tick 条数。 */
export interface BacktestProgress {
  processed: number;
  total: number;
  current: string | null;
}

export function onBacktestProgress(cb: (progress: BacktestProgress) => void): Promise<UnlistenFn> {
  return listen<BacktestProgress>("backtest-progress", (e) => cb(e.payload));
}
