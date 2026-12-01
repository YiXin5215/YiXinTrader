import { Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "./api";
import { errorText } from "./format";
import { Icon } from "./icons";
import { applyStoredTheme, useTheme } from "./theme";
import { useMarketSync } from "./hooks/useMarketFeed";
import type { AppInfo, InstrumentSpec, StrategyInfo } from "./types";
import { ErrorBanner, ErrorBoundary, Kbd, PageLoading } from "./ui";
import { AccountManager } from "./components/AccountManager";
import { currentModule, groupModules, resolveModules } from "./modules/registry";
import type { AppModule, ProductKind } from "./modules/types";

applyStoredTheme();

/** 上次选择「仅本地数据」时写入 localStorage 的标记。 */
const LOCAL = "__local__";
const NAV_KEY = "rt.navCollapsed";

interface FocusRequest {
  code: string;
  nonce: number;
}

export default function App({ product = "strategy" }: { product?: ProductKind }) {
  const [tab, setTab] = useState(product === "arbitrage" ? "spread" : "desk");
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [instruments, setInstruments] = useState<InstrumentSpec[]>([]);
  const [strategies, setStrategies] = useState<StrategyInfo[]>([]);
  /** 后端已装配的模块名；null 表示尚未取到。 */
  const [enabledModules, setEnabledModules] = useState<string[] | null>(null);
  const [error, setError] = useState("");
  const [source, setSource] = useState(() => localStorage.getItem("rt.mdSource") ?? "");
  // 记住上次登录的账户：有记录就直接连，不再每次启动都强制选账户。
  const [sourcePicked, setSourcePicked] = useState(
    () => !!localStorage.getItem("rt.mdSource"),
  );
  const [focus, setFocus] = useState<FocusRequest | null>(null);

  const [navCollapsed, setNavCollapsed] = useState(() => localStorage.getItem(NAV_KEY) === "1");
  const [navOpen, setNavOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [helpOpen, setHelpOpen] = useState(false);

  const { theme, toggleTheme } = useTheme();

  // 行情数据层在模块级 store 中维护：App 只做接线，不订阅 tick，
  // 因此实时推送不会牵动整个应用重渲染；页面各自按需订阅所需切片。
  useMarketSync({
    account: source === LOCAL ? undefined : source,
    instruments,
    focus,
  });

  // 页面清单由后端装配结果与产品形态共同决定：装/卸模块只需改壳层，前端自动跟随。
  const modules = useMemo(
    () => resolveModules(enabledModules ?? [], product),
    [enabledModules, product],
  );
  const navGroups = useMemo(() => groupModules(modules), [modules]);

  useEffect(() => {
    void (async () => {
      try {
        const [appInfo, specs, scripts, enabled] = await Promise.all([
          api.appInfo(),
          api.listInstruments(),
          // 策略源码命令只在策略端编译；套利端直接给空清单。
          product === "strategy" ? api.listStrategies() : Promise.resolve([] as StrategyInfo[]),
          api.listModules().catch(() => [] as string[]),
        ]);
        setInfo(appInfo);
        // 期权合约数量大，交易页按需加载；这里只保留期货/品种规格。
        setInstruments(specs);
        setStrategies(scripts);
        setEnabledModules(enabled);
      } catch (e) {
        setError(errorText(e));
      }
    })();
  }, [product]);

  // 模块被卸载后，当前页可能已不存在：回到第一个可用页面。
  useEffect(() => {
    const first = modules[0];
    if (first && !modules.some((m) => m.key === tab)) setTab(first.key);
  }, [modules, tab]);

  useEffect(() => {
    try {
      localStorage.setItem(NAV_KEY, navCollapsed ? "1" : "0");
    } catch {
      // 忽略写入失败。
    }
  }, [navCollapsed]);

  // Alt + 1..0 快速切页（0 对应第 10 项）；Ctrl/Cmd + K 搜索合约；? 查看快捷键。
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement | null;
      const tag = el?.tagName;
      const typing =
        tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || Boolean(el?.isContentEditable);

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setPaletteOpen(true);
        return;
      }
      if (e.key === "Escape") {
        setPaletteOpen(false);
        setHelpOpen(false);
        return;
      }
      if (typing) return;
      if (e.altKey && !e.ctrlKey && !e.metaKey) {
        const index = e.key === "0" ? 9 : Number(e.key) - 1;
        const item = modules[index];
        if (!item) return;
        e.preventDefault();
        setTab(item.key);
        return;
      }
      if (e.key === "?" || (e.shiftKey && e.key === "/")) {
        e.preventDefault();
        setHelpOpen((v) => !v);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [modules]);

  /** 右上角行情源是行情与交易唯一的登录入口：切换时先停掉旧连接，再全局生效。 */
  const confirmSource = async (chosen: string): Promise<boolean> => {
    if (chosen !== source) {
      let running = false;
      try {
        running = (await api.tradingSnapshot()).running;
      } catch {
        // 读取失败时按无会话处理。
      }
      if (running && !window.confirm("切换行情源会停止当前交易会话并断开行情推送，是否继续？")) {
        return false;
      }
      if (running) await api.stopTrading().catch(() => undefined);
      await api.mdStop().catch(() => undefined);
    }
    setSource(chosen);
    try {
      localStorage.setItem("rt.mdSource", chosen || LOCAL);
    } catch {
      // 忽略写入失败。
    }
    setSourcePicked(true);
    return true;
  };

  // 记住的账户被删除或停用后，重新弹一次账户选择，避免连到不存在的账户。
  useEffect(() => {
    if (!source || source === LOCAL) return;
    void api
      .listAccounts()
      .then((list) => {
        if (!list.some((a) => a.enabled && a.name === source)) setSourcePicked(false);
      })
      .catch(() => undefined);
  }, [source]);

  const goToInstrument = useCallback(
    (code: string) => {
      setFocus({ code, nonce: Date.now() });
      // 策略端有交易台；套利端没有交易台，跳到套利工作台查看行情。
      setTab(product === "arbitrage" ? "spread" : "desk");
      setNavOpen(false);
    },
    [product],
  );

  const picking = !sourcePicked;
  const current = currentModule(modules, tab);
  const sourceLabel = source === LOCAL ? "仅本地数据" : source || "默认环境";
  // 两个产品共用一套界面：策略端为 YiXinTrader（CTA），套利端为 YiXinArbitrage。
  const brandTitle = product === "arbitrage" ? "YiXinArbitrage" : "YiXinTrader";
  const brandSub = product === "arbitrage" ? "ARBITRAGE TERMINAL" : "CTA TERMINAL";
  const crumbRoot = product === "arbitrage" ? "YiXinArbitrage" : "YiXinTrader";
  // 快捷键帮助：套利端没有交易台，过滤掉交易台专用按键。
  const shortcuts: [string, string][] =
    product === "arbitrage"
      ? [
          ["Ctrl / ⌘ + K", "搜索合约与页面"],
          ["Alt + 1…0", "切换功能页"],
          ["滚轮 / 拖拽", "图表缩放 / 平移"],
          ["?", "打开/关闭本帮助"],
        ]
      : [
          ["Ctrl / ⌘ + K", "搜索合约与页面"],
          ["Alt + 1…0", "切换功能页"],
          ["B", "交易台：买开"],
          ["S", "交易台：卖开"],
          ["M / L", "交易台：市价 / 限价"],
          ["Enter", "交易台：提交委托"],
          ["滚轮 / 拖拽", "K 线缩放 / 平移"],
          ["双击图表", "复位 K 线视图"],
          ["?", "打开/关闭本帮助"],
        ];

  const switchTab = (key: string) => {
    setTab(key);
    setNavOpen(false);
  };

  return (
    <div
      className={`app ${navCollapsed ? "nav-collapsed" : ""} ${navOpen ? "nav-open" : ""}`}
    >
      <aside className="sidebar">
        <div className="brand">
          <span className="brand-mark">
            <Icon name="logo" size={18} />
          </span>
          <div className="brand-text">
            <h1>{brandTitle}</h1>
            <small>{brandSub}</small>
          </div>
        </div>

        <nav className="nav">
          {navGroups.map((group) => (
            <div className="nav-group" key={group.label}>
              <div className="nav-group-label">{group.label}</div>
              {group.items.map((item) => (
                <button
                  key={item.key}
                  className={tab === item.key ? "active" : ""}
                  onClick={() => switchTab(item.key)}
                  onMouseEnter={item.preload}
                  title={navCollapsed ? `${item.label} · ${item.hint}` : undefined}
                  aria-current={tab === item.key ? "page" : undefined}
                >
                  <span className="nav-icon">
                    <Icon name={item.icon} size={16} />
                  </span>
                  <span className="nav-label">{item.label}</span>
                  <span className="nav-hint">{item.hint}</span>
                </button>
              ))}
            </div>
          ))}
        </nav>

        <div className="sidebar-foot">
          <div className="foot-status">
            <span className={`foot-dot ${info?.ctp ? "ok" : ""}`} />
            <span>{info?.ctp ? "CTP 已启用" : "CTP 未启用"}</span>
          </div>
          <div className="foot-meta">
            <span>{info?.instruments ?? instruments.length} 合约</span>
            <span className="mono">v{info?.version ?? "-"}</span>
          </div>
          <div className="foot-path" title={info?.root ?? ""}>
            {info?.root ?? "读取数据目录…"}
          </div>
        </div>
      </aside>

      {navOpen && <div className="nav-mask" onClick={() => setNavOpen(false)} />}

      <main className="main">
        <header className="topbar">
          <div className="topbar-left">
            <button
              className="icon-btn mobile-only"
              onClick={() => setNavOpen(true)}
              title="打开导航"
            >
              <Icon name="menu" size={17} />
            </button>
            <button
              className="icon-btn desktop-only"
              onClick={() => setNavCollapsed((v) => !v)}
              title={navCollapsed ? "展开导航" : "收起导航"}
            >
              <Icon name="panel" size={17} />
            </button>
            <div className="crumb">
              <span className="crumb-root">{crumbRoot}</span>
              <span className="crumb-sep">/</span>
              <span className="crumb-now">{current.label}</span>
              <span className="crumb-hint">{current.hint}</span>
            </div>
          </div>

          <button className="search-trigger" onClick={() => setPaletteOpen(true)}>
            <Icon name="search" size={14} />
            <span>搜索合约或页面</span>
            <Kbd>Ctrl</Kbd>
            <Kbd>K</Kbd>
          </button>

          <div className="topbar-right">
            <Clock />
            <span className="status-pill desktop-only">
              <span className={`pill-dot ${info?.ctp ? "ok" : ""}`} />
              CTP {info?.ctp ? "已启用" : "未启用"}
            </span>
            <span
              className="status-pill desktop-only"
              onClick={() => setSourcePicked(false)}
              title="行情与交易统一登录：点击切换行情源"
              style={{ cursor: "pointer" }}
            >
              行情源 · {sourceLabel}
            </span>
            <button className="icon-btn" onClick={toggleTheme} title={theme === "dark" ? "切换亮色主题" : "切换暗黑主题"}>
              <Icon name={theme === "dark" ? "sun" : "moon"} size={16} />
            </button>
            <button className="icon-btn" onClick={() => setHelpOpen(true)} title="快捷键">
              <Icon name="keyboard" size={16} />
            </button>
          </div>
        </header>

        {/* 仅交易台铺满视口、面板内部滚动；其余页面（含套利页）整页滚动 */}
        <div className={`page-scroll ${tab === "desk" ? "page-scroll-desk" : ""}`}>
          {error && <ErrorBanner message={error} onClose={() => setError("")} />}
          <Suspense fallback={<PageLoading />}>
            <div className="page" key={tab}>
              <ErrorBoundary label="该页面">
                {current.render({
                  product,
                  source: source === LOCAL ? undefined : source,
                  instruments,
                  strategies,
                  onPickSource: () => setSourcePicked(false),
                })}
              </ErrorBoundary>
            </div>
          </Suspense>
        </div>
      </main>

      {paletteOpen && (
        <CommandPalette
          instruments={instruments}
          tabs={modules}
          onClose={() => setPaletteOpen(false)}
          onPickInstrument={goToInstrument}
          onPickTab={switchTab}
        />
      )}

      {helpOpen && (
        <div className="modal-mask" onClick={() => setHelpOpen(false)}>
          <div className="modal help-modal" role="dialog" aria-modal="true" onClick={(e) => e.stopPropagation()}>
            <div className="modal-title-row">
              <h2>快捷键</h2>
              <button className="icon-btn" onClick={() => setHelpOpen(false)} aria-label="关闭">
                <Icon name="close" size={15} />
              </button>
            </div>
            <div className="shortcut-grid">
              {shortcuts.map(([key, desc]) => (
                <div className="shortcut-row" key={key}>
                  <span>{desc}</span>
                  <Kbd>{key}</Kbd>
                </div>
              ))}
            </div>
          </div>
        </div>
      )}

      {picking && <AccountManager defaultSource={source} onConfirm={confirmSource} />}
    </div>
  );
}

/** 命令面板：合约搜索优先，其次页面跳转。 */
function CommandPalette({
  instruments,
  tabs,
  onClose,
  onPickInstrument,
  onPickTab,
}: {
  instruments: InstrumentSpec[];
  tabs: AppModule[];
  onClose: () => void;
  onPickInstrument: (code: string) => void;
  onPickTab: (key: string) => void;
}) {
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  const kw = query.trim().toLowerCase();
  const matchedInstruments = useMemo(
    () =>
      instruments
        .filter((s) => !kw || s.id.toLowerCase().includes(kw) || s.name.toLowerCase().includes(kw))
        .slice(0, 12),
    [instruments, kw],
  );
  const matchedTabs = useMemo(
    () => tabs.filter((t) => !kw || t.label.includes(kw) || t.key.includes(kw) || t.hint.toLowerCase().includes(kw)),
    [tabs, kw],
  );
  const total = matchedInstruments.length + matchedTabs.length;

  useEffect(() => setActive(0), [kw]);

  const choose = (index: number) => {
    if (index < matchedInstruments.length) {
      onPickInstrument(matchedInstruments[index].id);
      onClose();
      return;
    }
    const tab = matchedTabs[index - matchedInstruments.length];
    if (tab) {
      onPickTab(tab.key);
      onClose();
    }
  };

  return (
    <div className="modal-mask palette-mask" onClick={onClose}>
      <div className="palette" role="dialog" aria-modal="true" aria-label="命令面板" onClick={(e) => e.stopPropagation()}>
        <div className="palette-input">
          <Icon name="search" size={16} />
          <input
            ref={inputRef}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="输入合约代码（rb2601）或页面名称…"
            onKeyDown={(e) => {
              if (e.key === "Escape") onClose();
              if (e.key === "ArrowDown") {
                e.preventDefault();
                setActive((i) => (total === 0 ? 0 : (i + 1) % total));
              }
              if (e.key === "ArrowUp") {
                e.preventDefault();
                setActive((i) => (total === 0 ? 0 : (i - 1 + total) % total));
              }
              if (e.key === "Enter") {
                e.preventDefault();
                choose(active);
              }
            }}
          />
          <Kbd>Esc</Kbd>
        </div>
        <div className="palette-list">
          {total === 0 && <p className="muted small palette-empty">没有匹配结果</p>}
          {matchedInstruments.length > 0 && <div className="palette-group">合约</div>}
          {matchedInstruments.map((s, i) => (
            <button
              key={s.id}
              className={`palette-item ${active === i ? "active" : ""}`}
              onMouseEnter={() => setActive(i)}
              onClick={() => choose(i)}
            >
              <span className="mono">{s.id}</span>
              <span className="muted small">{s.name}</span>
              <span className="palette-go">交易</span>
            </button>
          ))}
          {matchedTabs.length > 0 && <div className="palette-group">页面</div>}
          {matchedTabs.map((t, i) => {
            const index = matchedInstruments.length + i;
            return (
              <button
                key={t.key}
                className={`palette-item ${active === index ? "active" : ""}`}
                onMouseEnter={() => setActive(index)}
                onClick={() => choose(index)}
              >
                <span className="palette-icon">
                  <Icon name={t.icon} size={14} />
                </span>
                <span>{t.label}</span>
                <span className="muted small">{t.hint}</span>
              </button>
            );
          })}
        </div>
      </div>
    </div>
  );
}

/** 顶栏时钟：独立成组件，秒级刷新只重渲染这一小块，不再牵动整页。 */
function Clock() {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(new Date()), 1000);
    return () => window.clearInterval(timer);
  }, []);
  return (
    <span className="clock mono" title="本机时间">
      {now.toLocaleTimeString("zh-CN", { hour12: false })}
    </span>
  );
}
