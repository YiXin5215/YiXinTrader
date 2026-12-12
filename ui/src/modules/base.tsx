import { lazy } from "react";
import type { ModuleDef } from "./types";

// 基础页：交易台、账户、风控、数据、品种、设置。
const DeskPage = lazy(() => import("../pages/DeskPage"));
const AccountPage = lazy(() => import("../pages/AccountPage"));
const RiskPage = lazy(() => import("../pages/RiskPage"));
const DataPage = lazy(() => import("../pages/DataPage"));
const ProductPage = lazy(() => import("../pages/ProductPage"));
const SettingsPage = lazy(() => import("../pages/SettingsPage"));

export const deskModule: ModuleDef = {
  key: "desk",
  label: "交易",
  icon: "layers",
  group: "交易",
  preload: () => void import("../pages/DeskPage"),
  render: (ctx) => (
    <DeskPage
      source={ctx.source}
      onPickSource={ctx.onPickSource}
      instruments={ctx.instruments}
      strategies={ctx.strategies}
    />
  ),
};

export const accountModule: ModuleDef = {
  key: "account",
  label: "账户",
  icon: "trading",
  group: "交易",
  preload: () => void import("../pages/AccountPage"),
  render: (ctx) => (
    <AccountPage
      source={ctx.source}
      onPickSource={ctx.onPickSource}
      instruments={ctx.instruments}
    />
  ),
};

export const riskModule: ModuleDef = {
  key: "risk",
  label: "风控",
  icon: "shield",
  group: "交易",
  preload: () => void import("../pages/RiskPage"),
  render: (ctx) => (
    <RiskPage source={ctx.source} instruments={ctx.instruments} />
  ),
};

export const dataModule: ModuleDef = {
  key: "data",
  label: "数据",
  icon: "data",
  group: "数据",
  preload: () => void import("../pages/DataPage"),
  render: (ctx) => <DataPage instruments={ctx.instruments} />,
};

export const productModule: ModuleDef = {
  key: "product",
  label: "品种",
  icon: "product",
  group: "数据",
  preload: () => void import("../pages/ProductPage"),
  render: () => <ProductPage />,
};

export const settingsModule: ModuleDef = {
  key: "settings",
  label: "设置",
  icon: "settings",
  group: "系统",
  preload: () => void import("../pages/SettingsPage"),
  render: () => <SettingsPage />,
};
