import { useCallback, useEffect, useState } from "react";

import { api, onTradingError, onTradingSnapshot, onTradingStopped } from "../api";
import type { Account, AppConfig, LiveSnapshot, TradingSnapshot } from "../types";

type Mode = "paper" | "ctp";

/**
 * 实盘会话视图：账户页与风控页共用同一份订阅与轮询，
 * 切页只切换展示分区，不重复建立事件监听。
 */
export function useLiveSession() {
  const [snap, setSnap] = useState<LiveSnapshot | null>(null);
  const [running, setRunning] = useState(false);
  const [sessionMode, setSessionMode] = useState<Mode>("paper");
  const [gateway, setGateway] = useState<TradingSnapshot["gateway"]>(null);
  const [error, setError] = useState("");
  /** 风控阈值来源：与后端同一份 AppConfig，只作展示，不在页面修改。 */
  const [config, setConfig] = useState<AppConfig | null>(null);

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

  // 风控阈值进页读一次：改 app.toml 后需重启会话，重进页面自然会重新拉取。
  useEffect(() => {
    void api
      .loadConfig()
      .then(setConfig)
      .catch(() => undefined);
  }, []);

  const isCtp = sessionMode === "ctp";
  // CTP 会话以柜台资金为准，模拟盘用本地账户簿。
  const accountView: Account | undefined =
    isCtp && gateway?.logged_in ? gateway.account : snap?.account;

  return {
    snap,
    running,
    sessionMode,
    gateway,
    error,
    setError,
    config,
    isCtp,
    accountView,
  };
}
