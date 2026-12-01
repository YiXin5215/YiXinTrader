import type { ReactNode } from "react";
import type { IconName } from "../icons";
import type { InstrumentSpec, StrategyInfo } from "../types";

/** 页面渲染上下文：由 App 统一持有并注入各模块。 */
export interface ModuleRenderCtx {
  /** 当前产品形态：策略交易 / 套利交易。 */
  product: ProductKind;
  /** 当前行情源账户；未选择（仅本地数据）时为 undefined。 */
  source?: string;
  instruments: InstrumentSpec[];
  strategies: StrategyInfo[];
  /** 请求重新选择行情源（打开账户选择弹层）。 */
  onPickSource: () => void;
}

export type ModuleGroup = "交易" | "研究" | "数据" | "系统";

/**
 * 产品形态：同一份前端代码产出两个独立应用。
 * 与后端 `Product` 的 id 对齐（策略交易 `strategy` / 套利交易 `arbitrage`）。
 */
export type ProductKind = "strategy" | "arbitrage";

/** 一个功能页模块：声明导航信息、懒加载入口与页面渲染方式。 */
export interface ModuleDef {
  key: string;
  label: string;
  icon: IconName;
  group: ModuleGroup;
  /**
   * 所属后端模块名（对应 `Module::name`）。
   * 未声明表示基础页，始终显示；声明后只有后端装配了该模块才显示。
   */
  module?: string;
  /** 悬停/预取时提前加载页面 chunk。 */
  preload: () => void;
  render: (ctx: ModuleRenderCtx) => ReactNode;
}

/** 装配后的模块：`hint` 由注册表按最终顺序生成，避免手工编号与 Alt 快捷键错位。 */
export interface AppModule extends ModuleDef {
  hint: string;
}
