import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import type { ProductKind } from "./modules/types";
import "./styles.css";
import { applyStoredZoom } from "./uiZoom";

/**
 * DPI 自适应：Windows 清单已声明 PerMonitorV2 感知，这里再把根字号与
 * devicePixelRatio 挂钩，rem 定义的字体/间距会在跨显示器、系统缩放变化时重算。
 * 缩放做阻尼处理，避免与系统缩放叠加后布局被放大两次。
 */
function dpiScale(dpr: number): number {
  return Math.min(1.25, Math.max(1, 1 + (dpr - 1) * 0.2));
}

function applyDpiScale(): void {
  const dpr = window.devicePixelRatio || 1;
  document.documentElement.style.setProperty("--dpi-scale", dpiScale(dpr).toFixed(3));
}

/** 监听当前 DPR 对应的分辨率查询：窗口拖到缩放比不同的显示器时触发。 */
let resolutionQuery: MediaQueryList | null = null;

function onResolutionChange(): void {
  applyDpiScale();
  watchResolution();
}

function watchResolution(): void {
  resolutionQuery?.removeEventListener("change", onResolutionChange);
  resolutionQuery = window.matchMedia(`(resolution: ${window.devicePixelRatio || 1}dppx)`);
  resolutionQuery.addEventListener("change", onResolutionChange);
}

applyDpiScale();
watchResolution();
window.addEventListener("resize", applyDpiScale);
applyStoredZoom();

// 产品形态由入口 HTML 的 data-product 决定：index.html 为策略交易，arbitrage.html 为套利交易。
const root = document.getElementById("root") as HTMLElement;
const product: ProductKind = root.dataset.product === "arbitrage" ? "arbitrage" : "strategy";

ReactDOM.createRoot(root).render(
  <React.StrictMode>
    <App product={product} />
  </React.StrictMode>,
);
