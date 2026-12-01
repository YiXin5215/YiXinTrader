import { DEFAULT_SPREAD_PARAMS, type SpreadParams } from "./spreadParams";

export interface SpreadCombo extends SpreadParams {
  id: string;
  name: string;
}

export interface SpreadBook {
  version: 1;
  activeId: string | null;
  combos: SpreadCombo[];
}

const BOOK_KEY = "rt.spread.combos.v1";
/** 旧版单表单参数，首次打开时迁移为一条组合。 */
const LEGACY_KEY = "rt.spread.form.v1";

const uid = () => `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;

/** 组合名：唯一口径是由两腿合约派生，组合列表与监控矩阵不会各显示一套。 */
export function comboName(legA: string, legB: string): string {
  return `${legA.trim() || "A"}-${legB.trim() || "B"}`;
}

/** 两腿改动后把组合名同步回「A-B」口径；已一致时返回原对象，避免多余重渲染。 */
export function withSyncedName(combo: SpreadCombo): SpreadCombo {
  const name = comboName(combo.legA, combo.legB);
  return combo.name === name ? combo : { ...combo, name };
}

export function newCombo(params: Partial<SpreadParams> = {}): SpreadCombo {
  const merged = { ...DEFAULT_SPREAD_PARAMS, ...params };
  return withSyncedName({ ...merged, id: uid(), name: "" });
}

function normalize(raw: unknown): SpreadCombo | null {
  if (!raw || typeof raw !== "object") return null;
  const item = raw as Partial<SpreadCombo>;
  if (typeof item.id !== "string" || typeof item.legA !== "string") return null;
  const merged = { ...DEFAULT_SPREAD_PARAMS, ...item };
  // 历史数据里 name 可能停留在改腿之前的旧值，读盘时按两腿重算一次即可自愈。
  return withSyncedName({ ...merged, id: item.id, name: item.name ?? "" });
}

/** 读取组合库；没有库时用旧版表单参数迁移出一条。 */
export function loadBook(): SpreadBook {
  try {
    const raw = localStorage.getItem(BOOK_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as Partial<SpreadBook>;
      const combos = Array.isArray(parsed.combos)
        ? parsed.combos.map(normalize).filter((c): c is SpreadCombo => c !== null)
        : [];
      if (combos.length > 0) {
        const activeId = combos.some((c) => c.id === parsed.activeId)
          ? (parsed.activeId as string)
          : combos[0].id;
        return { version: 1, activeId, combos };
      }
    }
    const legacy = localStorage.getItem(LEGACY_KEY);
    if (legacy) {
      const parsed = JSON.parse(legacy) as Partial<SpreadParams>;
      const combo = newCombo(parsed);
      return { version: 1, activeId: combo.id, combos: [combo] };
    }
  } catch {
    // 解析失败时退回空库，不影响页面使用。
  }
  const combo = newCombo();
  return { version: 1, activeId: combo.id, combos: [combo] };
}

let timer: number | null = null;

/** 组合库写回：参数编辑时高频触发，做 300ms 防抖。 */
export function persistBook(book: SpreadBook): void {
  if (timer !== null) window.clearTimeout(timer);
  timer = window.setTimeout(() => {
    timer = null;
    try {
      localStorage.setItem(BOOK_KEY, JSON.stringify(book));
    } catch {
      // 隐私模式或配额不足时忽略。
    }
  }, 300);
}
