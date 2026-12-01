import { num } from "../../format";
import { Field } from "../../ui";

/**
 * 条件委托（布防/触发）：布防后按实时信号阈值自动成对开仓。
 *
 * 状态只存在会话内存里、不持久化——自动开仓是危险操作，重启后必须重新布防，
 * 避免隔夜行情里残留的布防状态无人值守地开仓。触发判定在 SpreadPage 的
 * effect 里，本组件只负责配置与状态展示。
 */

/** 条件委托配置。 */
export interface TriggerConfig {
  enabled: boolean;
  /** 触发口径：z 分或实时价差绝对值。 */
  metric: "z" | "spread";
  /** 方向：long = 信号 <= -threshold 买价差；short = >= +threshold 卖价差。 */
  side: "long" | "short";
  /** 触发阈值（z 分或价格单位）。 */
  threshold: number;
  /** 触发后是否保持布防（false = 单次触发后自动撤防）。 */
  keepArmed: boolean;
  /** 触发冷却（秒）：防止瞬间反复开仓。 */
  cooldownSec: number;
  /** 上次触发时刻（ISO 字符串），用于冷却判定与展示。 */
  firedAt: string | null;
}

export const DEFAULT_TRIGGER: TriggerConfig = {
  enabled: false,
  metric: "z",
  side: "long",
  threshold: 2,
  keepArmed: false,
  cooldownSec: 60,
  firedAt: null,
};

export function SpreadTrigger({
  config,
  onChange,
  liveZ,
  liveSpread,
  lotsA,
  lotsB,
}: {
  config: TriggerConfig;
  onChange: (next: TriggerConfig) => void;
  /** 实时 z 分（滚动窗口含当前样本，秒级刷新）；预热不足时为 null。 */
  liveZ: number | null;
  /** 实时价差（价格单位）。 */
  liveSpread: number | null;
  lotsA: number;
  lotsB: number;
}) {
  const set = <K extends keyof TriggerConfig>(key: K, v: TriggerConfig[K]) =>
    onChange({ ...config, [key]: v });

  const canArm = Number.isFinite(config.threshold) && config.threshold > 0;
  const armed = config.enabled && canArm;
  const sig = config.metric === "z" ? liveZ : liveSpread;
  const hit =
    armed &&
    sig !== null &&
    (config.side === "long" ? sig <= -config.threshold : sig >= config.threshold);

  const arm = () => onChange({ ...config, enabled: true, firedAt: null });
  const disarm = () => onChange({ ...config, enabled: false });

  const stateText = !canArm
    ? "阈值需大于 0"
    : armed
      ? hit
        ? "已布防 · 条件命中"
        : "已布防 · 等待条件"
      : "未布防";

  const unit = config.metric === "z" ? "z" : "价差";
  const dirText = config.side === "long" ? `信号 <= -${num(config.threshold, 2)} 买价差` : `信号 >= +${num(config.threshold, 2)} 卖价差`;

  return (
    <div className="grid spread-trigger">
      <div className="row" style={{ justifyContent: "space-between" }}>
        <strong className="small">条件委托 {stateText}</strong>
        <button
          className={armed ? "danger small" : "primary small"}
          onClick={armed ? disarm : arm}
          disabled={!armed && !canArm}
        >
          {armed ? "撤防" : "布防"}
        </button>
      </div>

      <div className="grid cols-3">
        <Field label="触发口径">
          <select
            value={config.metric}
            disabled={armed}
            onChange={(e) => set("metric", e.target.value as TriggerConfig["metric"])}
          >
            <option value="z">z 分</option>
            <option value="spread">实时价差</option>
          </select>
        </Field>
        <Field label="方向">
          <select
            value={config.side}
            disabled={armed}
            onChange={(e) => set("side", e.target.value as TriggerConfig["side"])}
          >
            <option value="long">买价差（信号向下）</option>
            <option value="short">卖价差（信号向上）</option>
          </select>
        </Field>
        <Field label="阈值" hint={`${unit}单位`}>
          <input
            type="number"
            step={0.1}
            min={0}
            value={config.threshold}
            disabled={armed}
            onChange={(e) => set("threshold", Number(e.target.value))}
          />
        </Field>
      </div>

      <div className="grid cols-3">
        <Field label="冷却" hint="秒，防反复触发">
          <input
            type="number"
            min={0}
            value={config.cooldownSec}
            disabled={armed}
            onChange={(e) => set("cooldownSec", Math.max(0, Number(e.target.value)))}
          />
        </Field>
        <Field label="触发后" hint="保持布防可连续开仓">
          <select
            value={config.keepArmed ? "keep" : "once"}
            disabled={armed}
            onChange={(e) => set("keepArmed", e.target.value === "keep")}
          >
            <option value="once">单次：自动撤防</option>
            <option value="keep">保持布防</option>
          </select>
        </Field>
        <div>
          <span className="muted small">当前信号</span>
          <div className="mono">
            {config.metric === "z"
              ? liveZ === null
                ? "-"
                : num(liveZ, 2)
              : liveSpread === null
                ? "-"
                : num(liveSpread, 2)}
            {config.firedAt && (
              <span className="muted small"> · 上次触发 {config.firedAt.slice(11, 19)}</span>
            )}
          </div>
        </div>
      </div>

      <span className="muted small">
        布防后 {dirText}，触发即成对开仓（A {lotsA} 手 / B {lotsB} 手，主动腿追价）；
        资金不足或无行情时不会发出。状态仅保存在本页会话，刷新后需重新布防。
      </span>
    </div>
  );
}
