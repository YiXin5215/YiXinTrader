//! 全局状态：产品包装共享 `yixin_desktop::CoreState`，并保留产品特有扩展。

use std::ops::Deref;
use std::sync::Arc;

use yixin_core::Timeframe;
use yixin_desktop::CoreState;
use yixin_engine::LiveConfig;
use yixin_trader_app::modules::StrategyFactoryRegistry;
use yixin_trader_app::SessionRequest;

pub(crate) use yixin_desktop::append_live_bar;
pub(crate) use yixin_desktop::err;
pub use yixin_trader_app::Product;

pub struct AppState {
    pub(crate) core: CoreState,
}

impl AppState {
    pub fn new(registry: Arc<StrategyFactoryRegistry>) -> Self {
        AppState {
            core: CoreState::new(Product::Trader, registry),
        }
    }

    pub fn core(&self) -> &CoreState {
        &self.core
    }

    /// 会话启动的资金/滑点与驱动周期（无多账户参数，账户范围由产品档案决定）。
    pub(crate) fn live_config_session(
        &self,
        req: &SessionRequest,
        bar_period: Timeframe,
    ) -> LiveConfig {
        self.core.live_config_session(req, bar_period, None)
    }
}

impl Deref for AppState {
    type Target = CoreState;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
}
