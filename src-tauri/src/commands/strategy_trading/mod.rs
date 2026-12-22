//! 策略交易模块命令：实时交易两端共用，策略研究与实例管理仅策略端启用。

mod backtest;
mod compliance;
#[cfg(feature = "strategy")]
mod instances;
mod orders;
mod session;
mod strategy;

pub(crate) use backtest::*;
pub(crate) use compliance::*;
#[cfg(feature = "strategy")]
pub(crate) use instances::*;
pub(crate) use orders::*;
pub(crate) use session::*;
pub(crate) use strategy::*;
