import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// 本目录（ui/）：双入口 HTML 的解析基准，ESM 下不能用 __dirname。
const here = dirname(fileURLToPath(import.meta.url));

// Tauri 会以固定端口 5173 加载 dev 页面，strictPort 避免端口漂移导致白屏。
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: 5173,
    strictPort: true,
  },
  // 预构建体积大且不常变的依赖，缩短冷启动与首次打开页面的等待。
  optimizeDeps: {
    include: [
      "react",
      "react-dom",
      "react-dom/client",
      "@tauri-apps/api/core",
      "@tauri-apps/api/event",
    ],
  },
  build: {
    target: "chrome110",
    outDir: "dist",
    emptyOutDir: true,
    cssCodeSplit: true,
    chunkSizeWarningLimit: 800,
    rollupOptions: {
      // 双入口：index.html 为策略交易，arbitrage.html 为套利交易；两者共用同一份代码。
      input: {
        main: resolve(here, "index.html"),
        arbitrage: resolve(here, "arbitrage.html"),
      },
      output: {
        // 页面已按路由懒加载，这里再把框架与 Tauri API 拆成稳定长缓存块。
        manualChunks: {
          "react-vendor": ["react", "react-dom"],
          "tauri-api": ["@tauri-apps/api/core", "@tauri-apps/api/event"],
        },
      },
    },
  },
});
