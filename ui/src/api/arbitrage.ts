import { invoke } from "@tauri-apps/api/core";
import type { SpreadPreview, SpreadPreviewRequest } from "../types";

/** 套利模块命令：价差预览。 */
export const arbitrageApi = {
  spreadPreview: (req: SpreadPreviewRequest) => invoke<SpreadPreview>("spread_preview", { req }),
};
