import { useId } from "react";
import { sanitizePeriod, type SpreadParams } from "../spreadParams";
import type { InstrumentSpec } from "../types";
import { Field } from "../ui";

/**
 * 套利参数块：套利工作台完整展示。
 *
 * 套利页把字段拆到「交易区顶部 / 回测区」两块渲染：`section` 只决定渲染哪一批字段，
 * 数据仍然只读改同一个 SpreadParams（不复制状态），所以两侧不会出现两份不同口径。
 */
export function SpreadParamFields({
  value,
  onChange,
  instruments,
  section = "all",
}: {
  value: SpreadParams;
  onChange: (next: SpreadParams) => void;
  instruments: InstrumentSpec[];
  /** `common` 只渲染共用口径字段；`backtest` 只渲染回测区间与成本；默认全部。 */
  section?: "all" | "common" | "backtest";
}) {
  const legAListId = useId();
  const legBListId = useId();
  const isFixed = value.mode === "fixed";
  const stopUnit = isFixed ? "价差" : "Z";
  const showBacktest = section !== "common";

  const set = <K extends keyof SpreadParams>(key: K, v: SpreadParams[K]) =>
    onChange({ ...value, [key]: v });

  /** 回测专属：取样区间与成本假设，只影响回测/导出，不影响实时下单。 */
  const backtestFields = (
    <>
      <Field label="起始日期" hint="可空，也限定图表取样">
        <input
          type="date"
          value={value.from}
          onChange={(e) => set("from", e.target.value)}
        />
      </Field>
      <Field label="结束日期" hint="可空">
        <input type="date" value={value.to} onChange={(e) => set("to", e.target.value)} />
      </Field>
      <Field label="初始资金" hint="元，空=配置">
        <input
          value={value.initialBalance}
          placeholder="1000000"
          onChange={(e) => set("initialBalance", e.target.value)}
        />
      </Field>
      <Field label="滑点" hint="tick，空=配置">
        <input
          value={value.slippage}
          placeholder="1"
          onChange={(e) => set("slippage", e.target.value)}
        />
      </Field>
    </>
  );

  // 回测区单独渲染：四项排成一行，与下方的结果区拉开层级
  if (section === "backtest")
    return <div className="grid cols-4 spread-param-form">{backtestFields}</div>;

  const legInput = (
    key: "legA" | "legB",
    label: string,
    hint: string,
    listId: string,
  ) => (
    <Field label={label} hint={hint}>
      <input
        list={listId}
        value={value[key]}
        placeholder="如 rb2601"
        onChange={(e) => set(key, e.target.value)}
      />
      <datalist id={listId}>
        {instruments.map((s) => (
          <option key={s.id} value={s.id}>
            {s.name}
          </option>
        ))}
      </datalist>
    </Field>
  );

  return (
    <div className="grid spread-param-form">
      <div className="grid cols-2">
        {legInput("legA", "A 腿合约", "价差被减项", legAListId)}
        {legInput("legB", "B 腿合约", "价差减项", legBListId)}
      </div>

      <div className="grid cols-2">
        <Field label="套利模式">
          <select
            value={value.mode}
            onChange={(e) => set("mode", e.target.value as SpreadParams["mode"])}
          >
            <option value="diff">固定比例 1:1（z-score）</option>
            <option value="ols">协整 OLS（β 对冲比率）</option>
            <option value="fixed">固定价差阈值</option>
          </select>
        </Field>
        <Field
          label="B 腿手数"
          hint={
            value.mode === "ols"
              ? "A 腿按 β 与两腿乘数反算（q_B ≈ β·q_A）"
              : "A 腿按两腿乘数归一（名义对齐）"
          }
        >
          <input
            type="number"
            min={1}
            value={value.lots}
            onChange={(e) => set("lots", Number(e.target.value))}
          />
        </Field>
      </div>

      {value.mode === "ols" && (
        <div className="grid cols-2">
          <Field label="手数上限" hint="防 β 异常放大">
            <input
              type="number"
              min={1}
              value={value.maxLots}
              onChange={(e) => set("maxLots", Number(e.target.value))}
            />
          </Field>
          <Field label="Kalman 噪声" hint="q>0 启用流式 β，0=OLS">
            <input
              type="number"
              step={0.0001}
              min={0}
              value={value.kalmanQ}
              onChange={(e) => set("kalmanQ", Number(e.target.value))}
            />
          </Field>
        </div>
      )}

      <div className="grid cols-3">
        <Field label="周期" hint="1m / 5m / 1d">
          <input
            value={value.period}
            placeholder="1m / 5m / 15m / 1h / 1d"
            // 只留数字与单位：中文输入法下的「1（」这类半成品不能发给后端。
            onChange={(e) => set("period", sanitizePeriod(e.target.value))}
          />
        </Field>
        <Field
          label="统计窗口"
          hint={isFixed ? "仅预览曲线用" : "对齐后样本数"}
        >
          <input
            type="number"
            min={2}
            max={4999}
            value={value.window}
            onChange={(e) => set("window", Number(e.target.value))}
          />
        </Field>
        <Field
          label={isFixed ? "开仓价差" : "开仓 Z"}
          hint={isFixed ? "价格单位，越过开仓" : "|z| 超过即开"}
        >
          <input
            type="number"
            step={0.1}
            min={0}
            value={value.entryZ}
            onChange={(e) => set("entryZ", Number(e.target.value))}
          />
        </Field>
        <Field
          label={isFixed ? "平仓价差" : "平仓 Z"}
          hint={isFixed ? "价格单位，回归平仓" : "|z| 回落即平"}
        >
          <input
            type="number"
            step={0.1}
            min={0}
            value={value.exitZ}
            onChange={(e) => set("exitZ", Number(e.target.value))}
          />
        </Field>
      </div>

      <div className="grid cols-3">
        {isFixed ? (
          <Field label="对冲比例" hint="价差 = A − 比例×B">
            <input
              type="number"
              step={0.01}
              min={0.01}
              value={value.hedgeRatio}
              onChange={(e) => set("hedgeRatio", Number(e.target.value))}
            />
          </Field>
        ) : (
          <Field label="价格空间" hint="量级差异大用比值">
            <select
              value={value.priceSpace}
              onChange={(e) =>
                set("priceSpace", e.target.value as SpreadParams["priceSpace"])
              }
            >
              <option value="linear">原始价格（A - B）</option>
              <option value="log">对数比值（ln A - ln B）</option>
            </select>
          </Field>
        )}
        <Field label={`止损${stopUnit}`} hint="反向扩大离场，0=关闭">
          <input
            type="number"
            step={0.1}
            min={0}
            value={value.stop}
            onChange={(e) => set("stop", Number(e.target.value))}
          />
        </Field>
        <Field label="最大持仓" hint="bar 数，0 不限">
          <input
            type="number"
            min={0}
            value={value.maxHold}
            onChange={(e) => set("maxHold", Number(e.target.value))}
          />
        </Field>
        <Field label="止损冷却" hint="止损后空仓 bar 数，0=不冷却">
          <input
            type="number"
            min={0}
            value={value.cooldown}
            onChange={(e) => set("cooldown", Number(e.target.value))}
          />
        </Field>
        <Field label="组合熔断" hint="两腿浮亏≥此值强平（元），0=关闭">
          <input
            type="number"
            min={0}
            value={value.maxLoss}
            onChange={(e) => set("maxLoss", Number(e.target.value))}
          />
        </Field>
        {!isFixed && (
          <>
            <Field label="最小回归空间" hint="不足则不开仓，0=关闭">
              <input
                type="number"
                step={0.1}
                min={0}
                value={value.minEdge}
                onChange={(e) => set("minEdge", Number(e.target.value))}
              />
            </Field>
            <Field label="半衰期上限" hint="回归太慢不开仓，0=关闭">
              <input
                type="number"
                min={0}
                value={value.maxHalfLife}
                onChange={(e) => set("maxHalfLife", Number(e.target.value))}
              />
            </Field>
          </>
        )}
      </div>

      {showBacktest && <div className="grid cols-2">{backtestFields}</div>}
    </div>
  );
}
