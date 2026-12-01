//! 全局状态与共享辅助：`AppState`、错误转换与实时 K 线落盘。

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use chrono::NaiveDateTime;
use yixin_app::modules::StrategyFactoryRegistry;
use yixin_app::{load_calendar, AppConfig, AppPaths, DataHub, SessionRequest};
use yixin_core::{RuntimeCounters, TradingCalendar};
use yixin_data::InstrumentSpecs;
use yixin_engine::LiveConfig;
use yixin_gateway_ctp::MdGateway;
#[cfg(feature = "strategy")]
use yixin_mod_strategy_trading::StrategyService;
use yixin_mod_strategy_trading::{BacktestService, TradingService};

/// 产品元信息：两个应用壳共用同一套服务，仅品牌与配置档案不同。
#[derive(Debug, Clone, Copy)]
pub struct Product {
    pub id: &'static str,
    pub name: &'static str,
    /// 配置档案名；`None` 为策略交易端，沿用默认目录。
    pub profile: Option<&'static str>,
}

impl Product {
    pub const STRATEGY: Product = Product {
        id: "strategy",
        name: "CTA 策略交易",
        profile: None,
    };
    pub const ARBITRAGE: Product = Product {
        id: "arbitrage",
        name: "套利交易",
        profile: Some("arbitrage"),
    };
}

pub struct AppState {
    pub(crate) paths: AppPaths,
    pub(crate) product: Product,
    /// 策略工厂注册表：回测与实盘共用同一份模块装配结果。
    pub(crate) registry: Arc<StrategyFactoryRegistry>,
    pub(crate) config: Mutex<AppConfig>,
    /// 全局数据中枢：统一数据服务、修订号与配置/规格热更新。
    pub(crate) hub: Arc<DataHub>,
    pub(crate) trading: Arc<Mutex<Option<TradingService>>>,
    /// 停止标志：模拟盘回放线程与 CTP 交易会话共用。
    pub(crate) trading_stop: Arc<AtomicBool>,
    /// 已启动的 CTP 行情网关（同一时间只允许一个订阅）。
    pub(crate) md: Mutex<Option<MdGateway>>,
    pub(crate) md_stop: Arc<AtomicBool>,
    /// 运行指标：引擎、行情线程与数据层共用同一组原子计数器。
    pub(crate) counters: Arc<RuntimeCounters>,
    /// 回测取消标志：进度回调每约 1% 检查一次，置位后引擎立即返回取消错误。
    pub(crate) backtest_cancel: Arc<AtomicBool>,
    /// 最近一条行情 tick 的本地接收时刻：系统自检的「最新 tick 距今秒数」。
    pub(crate) last_tick_at: Arc<Mutex<Option<NaiveDateTime>>>,
}

impl AppState {
    pub fn new(registry: Arc<StrategyFactoryRegistry>, product: Product) -> Self {
        let paths = AppPaths::discover_for_gui(product.profile);
        let _ = paths.ensure_dirs();
        let config = AppConfig::load_or_default(paths.app_config_file()).unwrap_or_default();
        let calendar = load_calendar(paths.calendar_file()).unwrap_or_default();
        let specs = InstrumentSpecs::load_or_builtin(paths.config_file("instruments.toml"))
            .unwrap_or_else(|_| InstrumentSpecs::new());
        let specs = Arc::new(specs);
        let hub = Arc::new(DataHub::with_calendar(
            paths.clone(),
            &config,
            specs.clone(),
            calendar.clone(),
        ));
        // 运行指标注册全局：`BarStore` 写盘耗时等数据层埋点从这里取。
        let counters = Arc::new(RuntimeCounters::new());
        yixin_core::install_global(counters.clone());
        AppState {
            paths,
            product,
            registry,
            config: Mutex::new(config),
            hub,
            trading: Arc::new(Mutex::new(None)),
            trading_stop: Arc::new(AtomicBool::new(false)),
            md: Mutex::new(None),
            md_stop: Arc::new(AtomicBool::new(false)),
            counters,
            last_tick_at: Arc::new(Mutex::new(None)),
            backtest_cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn product(&self) -> Product {
        self.product
    }

    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    /// 合约规格：与数据中枢同源，热替换只需写 Hub。
    pub(crate) fn specs(&self) -> Arc<InstrumentSpecs> {
        self.hub.specs()
    }

    /// 交易日历：与数据中枢同源，避免两处各存一份。
    pub(crate) fn calendar(&self) -> TradingCalendar {
        self.hub.calendar()
    }

    pub(crate) fn config(&self) -> AppConfig {
        self.config.lock().map(|c| c.clone()).unwrap_or_default()
    }

    pub(crate) fn data(&self) -> yixin_app::DataService {
        self.hub.data()
    }

    pub(crate) fn backtest(&self) -> BacktestService {
        BacktestService::with_calendar(
            self.paths.clone(),
            self.specs(),
            self.config(),
            self.calendar(),
        )
        .with_registry(self.registry.clone())
    }

    /// 策略源码服务：仅策略端（CTA）使用。
    #[cfg(feature = "strategy")]
    pub(crate) fn strategies(&self) -> StrategyService {
        StrategyService::new(self.paths.clone())
    }

    /// 套利服务：复用同一份规格与日历，价差口径与回测一致。
    #[cfg(feature = "arbitrage")]
    pub(crate) fn arbitrage(&self) -> yixin_mod_arbitrage::ArbitrageService {
        yixin_mod_arbitrage::ArbitrageService::with_calendar(
            self.paths.clone(),
            self.specs(),
            self.config(),
            self.calendar(),
        )
    }

    /// 品种规格写盘后热替换内存表，避免重启才能生效。
    pub(crate) fn reload_specs(&self) -> Result<(), String> {
        let path = self.paths.config_file("instruments.toml");
        let reloaded = Arc::new(InstrumentSpecs::load_or_builtin(&path).map_err(err)?);
        self.hub.replace_specs(reloaded);
        Ok(())
    }

    /// 配置保存后同步到数据中枢（数据根目录、读缓存与 tick 落盘目标），避免改配置要重启。
    pub(crate) fn apply_config(&self, config: &AppConfig) {
        if let Ok(mut guard) = self.config.lock() {
            *guard = config.clone();
        }
        self.hub.apply_config(config);
    }

    /// 会话启动的资金/滑点：映射逻辑在 `yixin_app::live_config`，壳层只传状态。
    pub(crate) fn live_config_session(&self, req: &SessionRequest) -> LiveConfig {
        yixin_app::live_config(
            &self.config(),
            &self.paths,
            &self.calendar(),
            &self.counters,
            req.initial_balance,
            req.slippage_ticks,
        )
    }

    pub(crate) fn trading_ref(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, Option<TradingService>>, String> {
        self.trading
            .lock()
            .map_err(|_| "交易服务状态损坏（锁中毒）".to_string())
    }
}

pub(crate) fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// 把已合成的 1 分钟 K 线写入数据目录；并发保护在 [`yixin_data::BarStore`] 内部。
pub(crate) fn append_live_bar(store: &yixin_data::BarStore, bar: &yixin_core::Bar) {
    if let Err(e) = store.append(&bar.instrument, "1m", std::slice::from_ref(bar)) {
        tracing::warn!(error = %e, instrument = %bar.instrument, "tick 合成 K 线落盘失败");
    }
}
