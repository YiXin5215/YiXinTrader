import { invoke } from "@tauri-apps/api/core";
import type { BacktestRequest, BacktestResult, ScriptParamSpec } from "../types";
import { strategyApi as sharedStrategyApi } from "../shared/api/strategy";

/** 策略交易命令：公共命令来自共享层，这里保留策略端额外命令。 */
export const strategyApi = {
  ...sharedStrategyApi,
  /** 脚本顶层 `params` 的声明（名称/类型/默认值）：参数表单据此决定控件类型。 */
  strategyParamSchema: (name: string) =>
    invoke<ScriptParamSpec[]>("strategy_param_schema", { name }),
  /** 一键回测：直接用编辑器内容编译运行，不写 strategies/。 */
  runBacktestSource: (req: BacktestRequest, source: string) =>
    invoke<BacktestResult>("run_backtest_source", { req, source }),
  /** 请求中止正在运行的回测，引擎在下一个进度点返回取消错误。 */
  cancelBacktest: () => invoke<void>("cancel_backtest"),
};
