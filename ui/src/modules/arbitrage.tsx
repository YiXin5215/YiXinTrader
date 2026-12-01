import { lazy } from "react";
import type { ModuleDef } from "./types";

// 套利页：两腿价差预览与套利回测。
// 是否显示由后端是否装配 `arbitrage` 模块决定（见 `list_modules`）。
const SpreadPage = lazy(() => import("../pages/SpreadPage"));

export const spreadModule: ModuleDef = {
  key: "spread",
  label: "套利",
  icon: "spread",
  group: "研究",
  module: "arbitrage",
  preload: () => void import("../pages/SpreadPage"),
  render: (ctx) => (
    <SpreadPage
      instruments={ctx.instruments}
      source={ctx.source}
      onPickSource={ctx.onPickSource}
    />
  ),
};
