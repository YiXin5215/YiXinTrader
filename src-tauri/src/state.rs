//! 全局状态：产品包装共享 `yixin_desktop::CoreState`，并保留产品特有扩展。

use std::ops::Deref;
use std::sync::Arc;

use yixin_desktop::CoreState;
use yixin_trader_app::modules::StrategyFactoryRegistry;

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

}

impl Deref for AppState {
    type Target = CoreState;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
}
