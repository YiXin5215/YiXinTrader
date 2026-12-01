/** 自选列表在 localStorage 里的键；行情页与交易台共用同一份。 */
export const WATCH_KEY = "rt.watchlist";
export const HIDDEN_KEY = "rt.watchlist.hidden";
export const SELECTION_KEY = "rt.market.selection";

export function loadList(key: string): string[] {
  try {
    const raw = localStorage.getItem(key);
    const parsed: unknown = raw ? JSON.parse(raw) : [];
    return Array.isArray(parsed) ? parsed.filter((v): v is string => typeof v === "string") : [];
  } catch {
    return [];
  }
}

export function saveList(key: string, value: string[]) {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // 隐私模式下写入失败不影响当前会话。
  }
}

export interface MarketSelection {
  instrument: string;
  period: string;
}

export function loadSelection(): MarketSelection | null {
  try {
    const raw = localStorage.getItem(SELECTION_KEY);
    if (!raw) return null;
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null) return null;
    const { instrument, period } = parsed as Record<string, unknown>;
    if (typeof instrument !== "string" || typeof period !== "string") return null;
    return { instrument, period };
  } catch {
    return null;
  }
}

export function saveSelection(value: MarketSelection | null) {
  try {
    if (value) localStorage.setItem(SELECTION_KEY, JSON.stringify(value));
    else localStorage.removeItem(SELECTION_KEY);
  } catch {
    // 忽略。
  }
}

/** 是否为期权合约代码：上期所/郑商所 `rb2612C2750`，大商所 `m2612-C-3000`。 */
export const isOptionCode = (id: string): boolean =>
  /^[A-Za-z]+\d{3,4}[CP]\d/i.test(id) || /^[A-Za-z]+\d{3,4}-[CP]-\d/i.test(id);

/** 合约代码去掉月份即品种（rb2601 → rb、rb2612C2750 → rb）。 */
export const productOf = (id: string): string =>
  isOptionCode(id) ? (id.match(/^[A-Za-z]+/)?.[0] ?? id) : id.replace(/\d+$/, "");

/** 行情周期展示文案。 */
export const PERIOD_LABEL: Record<string, string> = {
  "1m": "1 分",
  "5m": "5 分",
  "15m": "15 分",
  "30m": "30 分",
  "1h": "1 时",
  "1d": "日线",
  "1w": "周线",
  "1M": "月线",
};

export const periodLabel = (p: string): string => PERIOD_LABEL[p] ?? p;

/** 按最小变动价位决定价格显示精度。 */
export function priceDigits(tick: number | null | undefined): number {
  if (!tick || !Number.isFinite(tick)) return 2;
  if (tick >= 1) return 0;
  if (tick >= 0.1) return 1;
  if (tick >= 0.01) return 2;
  return 3;
}
