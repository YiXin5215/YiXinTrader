import type {
  BacktestRequest,
  DatasetReadiness,
  InstrumentSpec,
  SessionRequest,
  StrategyInfo,
} from "./types";
import { useEffect, useId, useState } from "react";

import { api } from "./api";
import { errorText } from "./format";
import { Field } from "./ui";
import { useDataRevision } from "./hooks/useDataRevision";
import { periodLabel } from "./watchlist";

/** 回测/回放可选的 K 线周期；日线在前，符合默认习惯。 */
const PERIOD_OPTIONS = ["1d", "1m", "5m", "15m", "30m", "1h", "1w", "1M"];

export interface BacktestFormState {
  instrument: string;
  period: string;
  kind: "sma" | "breakout" | "script";
  fast: number;
  slow: number;
  entry: number;
  exit: number;
  lots: number;
  script: string;
  from: string;
  to: string;
  initialBalance: string;
  slippage: string;
  paramsText: string;
}

export function defaultForm(
  instrument: string,
  period: string,
  strategies: StrategyInfo[],
): BacktestFormState {
  return {
    instrument,
    period,
    kind: "sma",
    fast: 5,
    slow: 20,
    entry: 20,
    exit: 10,
    lots: 1,
    script: strategies[0]?.name ?? "",
    from: "",
    to: "",
    initialBalance: "",
    slippage: "",
    paramsText: "",
  };
}

/** 把表单里的 `fast=5, slow=20` 解析成参数覆盖。 */
export function parseParams(text: string): Record<string, number> {
  const out: Record<string, number> = {};
  for (const piece of text.split(/[,\n]/)) {
    const [k, v] = piece.split(/[=:]/).map((s) => s.trim());
    if (!k || !v) continue;
    const n = Number(v);
    if (Number.isFinite(n)) out[k] = n;
  }
  return out;
}

export function toRequest(form: BacktestFormState): BacktestRequest {
  return {
    instrument: form.instrument,
    instruments: [],
    period: form.period || "1d",
    strategy:
      form.kind === "sma"
        ? { kind: "sma_cross", fast: form.fast, slow: form.slow, lots: form.lots }
        : form.kind === "breakout"
          ? { kind: "breakout", entry: form.entry, exit: form.exit, lots: form.lots }
          : { kind: "script", name: form.script },
    from: form.from || null,
    to: form.to || null,
    initial_balance: form.initialBalance ? Number(form.initialBalance) : null,
    slippage_ticks: form.slippage ? Number(form.slippage) : null,
    max_fill_participation: null,
    margin_discount: null,
    params: parseParams(form.paramsText),
    // 回测默认附带蒙特卡洛鲁棒性检验：样本量远小于 1000 次重采样成本可忽略。
    monte_carlo: true,
  };
}

/** 会话启动请求：只含通道/回放与订阅，策略由「策略实例」单独配置。
 *
 * `watchlist` 由调用方从自选列表自动带入；已保存实例的合约由后端再行并入。
 */
export function toSessionRequest(form: BacktestFormState, watchlist: string[] = []): SessionRequest {
  return {
    instrument: form.instrument.trim(),
    instruments: watchlist.map((s) => s.trim()).filter(Boolean),
    period: form.period || "1d",
    from: form.from || null,
    to: form.to || null,
    initial_balance: form.initialBalance ? Number(form.initialBalance) : null,
    slippage_ticks: form.slippage ? Number(form.slippage) : null,
  };
}

export function BacktestForm({
  value,
  onChange,
  instruments,
  strategies,
  compact = false,
  mode = "backtest",
  channel = "paper",
}: {
  value: BacktestFormState;
  onChange: (next: BacktestFormState) => void;
  instruments: InstrumentSpec[];
  strategies: StrategyInfo[];
  compact?: boolean;
  /** `session` = 通道与订阅：隐藏策略字段，只留通道/回放与订阅。 */
  mode?: "backtest" | "session";
  /** 会话通道：实盘下周期/起止/滑点与数据预检都不生效，需要隐藏。 */
  channel?: "paper" | "ctp";
}) {
  const set = <K extends keyof BacktestFormState>(key: K, v: BacktestFormState[K]) =>
    onChange({ ...value, [key]: v });
  const instrumentListId = useId();
  const session = mode === "session";
  const ctp = session && channel === "ctp";

  // 数据就绪度预检：与回测/套利/模拟盘的后端门禁同一口径，提前暴露缺数据与未更新。
  const dataRevision = useDataRevision();
  const [readiness, setReadiness] = useState<DatasetReadiness[]>([]);
  const [readinessErr, setReadinessErr] = useState("");

  useEffect(() => {
    // 实盘按 tick 驱动、不读历史 K 线，就绪度预检在 CTP 下没有意义，也只会报误导性缺口。
    if (ctp) {
      setReadiness([]);
      setReadinessErr("");
      return;
    }
    const period = value.period.trim();
    const primary = value.instrument.trim();
    if (!period || !primary) {
      setReadiness([]);
      setReadinessErr("");
      return;
    }
    // 会话模式只预检主合约（自选/实例合约由后端在回放时容错跳过）。
    const legs = [primary];
    const targets = [...new Set(legs.filter((leg) => leg.length > 0))];
    let alive = true;
    // 输入过程中做防抖，避免每个按键都扫一遍数据目录。
    const timer = window.setTimeout(() => {
      void Promise.all(
        targets.map((leg) =>
          api.datasetReadiness(leg, period, value.from || null, value.to || null),
        ),
      )
        .then((list) => {
          if (!alive) return;
          setReadiness(list);
          setReadinessErr(list.flatMap((r) => (r.level === "error" ? r.messages : [])).join("；"));
        })
        .catch((e) => {
          if (!alive) return;
          setReadiness([]);
          setReadinessErr(errorText(e));
        });
    }, 350);
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
  }, [
    value.instrument,
    value.period,
    value.from,
    value.to,
    session,
    ctp,
    dataRevision,
  ]);

  // 合约输入：CTP 下是订阅与断流监测标的，模拟盘是回放标的。
  const instrumentField = (
    <Field label={ctp ? "主合约" : "合约"}>
      {/* 期权合约数量大且按需导入，这里用可输入的下拉建议而非定长列表。 */}
      <input
        list={instrumentListId}
        value={value.instrument}
        placeholder="如 rb2601、rb2612C2750、m2612-C-3000"
        onChange={(e) => set("instrument", e.target.value)}
      />
      <datalist id={instrumentListId}>
        {instruments.map((s) => (
          <option key={s.id} value={s.id}>
            {s.name}
          </option>
        ))}
      </datalist>
    </Field>
  );

  return (
    <div className="grid">
      {ctp ? (
        instrumentField
      ) : (
        <div className={`grid ${compact ? "cols-3" : "cols-2"}`}>
          {instrumentField}
          <Field label="周期" hint="K 线周期">
            <select value={value.period} onChange={(e) => set("period", e.target.value)}>
              {PERIOD_OPTIONS.map((p) => (
                <option key={p} value={p}>
                  {periodLabel(p)}
                </option>
              ))}
              {/* 历史配置里可能有非常用周期，补一个选项避免下拉框显示为空。 */}
              {value.period && !PERIOD_OPTIONS.includes(value.period) && (
                <option value={value.period}>{periodLabel(value.period)}</option>
              )}
            </select>
          </Field>
        </div>
      )}

      {!session && (
        <>
          <div className="grid cols-2">
            <Field label="策略类型">
              <select
                value={value.kind}
                onChange={(e) => set("kind", e.target.value as BacktestFormState["kind"])}
              >
                <option value="sma">内置双均线</option>
                <option value="breakout">内置通道突破</option>
                <option value="script">Rhai 脚本</option>
              </select>
            </Field>
            {value.kind !== "script" ? (
              <Field label="手数">
                <input
                  type="number"
                  min={1}
                  value={value.lots}
                  onChange={(e) => set("lots", Number(e.target.value))}
                />
              </Field>
            ) : (
              <Field label="脚本">
                <select value={value.script} onChange={(e) => set("script", e.target.value)}>
                  {strategies.map((s) => (
                    <option key={s.name} value={s.name}>
                      {s.name}
                    </option>
                  ))}
                </select>
              </Field>
            )}
          </div>

          {value.kind === "sma" ? (
            <div className="grid cols-2">
              <Field label="快线">
                <input
                  type="number"
                  min={1}
                  value={value.fast}
                  onChange={(e) => set("fast", Number(e.target.value))}
                />
              </Field>
              <Field label="慢线">
                <input
                  type="number"
                  min={1}
                  value={value.slow}
                  onChange={(e) => set("slow", Number(e.target.value))}
                />
              </Field>
            </div>
          ) : value.kind === "breakout" ? (
            <div className="grid cols-2">
              <Field label="入场通道" hint="突破 N 根高点">
                <input
                  type="number"
                  min={1}
                  value={value.entry}
                  onChange={(e) => set("entry", Number(e.target.value))}
                />
              </Field>
              <Field label="离场通道" hint="跌破 M 根低点">
                <input
                  type="number"
                  min={1}
                  value={value.exit}
                  onChange={(e) => set("exit", Number(e.target.value))}
                />
              </Field>
            </div>
          ) : (
            <Field label="参数覆盖" hint="如 fast=10, slow=40">
              <input
                value={value.paramsText}
                placeholder="fast=10, slow=40"
                onChange={(e) => set("paramsText", e.target.value)}
              />
            </Field>
          )}
        </>
      )}

      {!ctp && (
        <div className="grid cols-2">
          <Field label="起始日期" hint="可空">
            <input value={value.from} onChange={(e) => set("from", e.target.value)} />
          </Field>
          <Field label="结束日期" hint="可空">
            <input value={value.to} onChange={(e) => set("to", e.target.value)} />
          </Field>
        </div>
      )}

      {!ctp && (readiness.length > 0 || readinessErr) && (
        <p className={readinessErr ? "small down" : "muted small"}>
          {readiness
            .map((r) => {
              const status =
                r.level === "ok" ? "已就绪" : r.level === "warning" ? "有缺口/未更新" : "缺少数据";
              // error 的口径已在 readinessErr 里汇总，这里只补 warning / ok 的提示（如主连换月口径）。
              const notes =
                r.level !== "error" && r.messages.length > 0 ? `，${r.messages.join("；")}` : "";
              return `${r.dataset} ${status}（${r.bars} 根，${r.first ?? "-"} ~ ${r.last ?? "-"}）${notes}`;
            })
            .join("；")}
          {readinessErr ? ` ${readinessErr}` : ""}
        </p>
      )}

      {ctp && (
        <p className="muted small">实盘按 tick 驱动，不做历史数据校验；资金与持仓以柜台为准。</p>
      )}

      <div className={`grid ${ctp ? "" : "cols-2"}`}>
        <Field
          label="初始资金"
          hint={ctp ? "本地影子账本初值，登录后以柜台为准" : "元，空则用配置"}
        >
          <input
            value={value.initialBalance}
            placeholder="1000000"
            onChange={(e) => set("initialBalance", e.target.value)}
          />
        </Field>
        {!ctp && (
          <Field label="滑点" hint="tick，空则用配置">
            <input
              value={value.slippage}
              placeholder="1"
              onChange={(e) => set("slippage", e.target.value)}
            />
          </Field>
        )}
      </div>

      {session && (
        <p className="muted small">
          {ctp
            ? "实盘按订阅清单逐条下发 CTP 行情订阅，主力连续代码自动跳过；策略收 tick 驱动、下单走柜台，资金与持仓以柜台为准。策略与参数在下方「策略实例」中配置。"
            : "模拟盘按此周期与区间回放订阅清单，缺数据集的合约自动跳过；成交按 bar 撮合并计入滑点。策略与参数在下方「策略实例」中配置。"}
        </p>
      )}
    </div>
  );
}
