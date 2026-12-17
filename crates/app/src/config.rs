//! 应用配置（`config/app.toml`）。

use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use yixin_core::{Money, RuntimeCounters, TradingCalendar};
use yixin_trader_engine::{LiveConfig, StopRules};
use yixin_trader_risk::{MonitorLimits, RiskLimits};

use crate::error::{AppError, AppResult};
use crate::paths::AppPaths;

/// 顶层配置。缺省字段全部走 Default，允许只写关心的部分。
///
/// `deny_unknown_fields`：拼错的键（如 `max_orber_qty`）必须报错而不是被静默
/// 丢弃，否则用户以为改了的阈值其实没生效。
#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[serde(default, deny_unknown_fields)]
pub struct AppConfig {
    /// 初始资金（元）。
    pub initial_balance: f64,
    /// 市价单滑点（tick）。
    pub slippage_ticks: i64,
    /// 实盘市价单价格保护（tick）：换成「最新价 ± N tick」的限价单，0 关闭。
    pub market_protect_ticks: i64,
    pub default_instrument: String,
    pub default_period: String,
    /// 覆盖默认数据目录；相对路径基于工作区根目录。
    pub data_dir: Option<String>,
    /// 是否把 CTP 实时 tick 落盘到 `<数据目录>/ticks`（默认开启）。
    #[serde(default = "default_record_ticks")]
    pub record_ticks: bool,
    /// 启动时自动用新浪补齐已有数据集到最新（只做尾部追加，不改历史）。
    #[serde(default = "default_true")]
    pub auto_fetch_on_start: bool,
    /// 每个交易日收盘后自动补齐的触发时刻（本地时间 HH:MM，如 "15:35"）；
    /// 留空或非法则关闭定时补齐。
    #[serde(default = "default_auto_fetch_time")]
    pub auto_fetch_time: String,
    pub risk: RiskLimits,
    /// 持仓级止损止盈（全 0 = 禁用）。
    #[serde(default)]
    pub stop: StopRules,
    /// 独立实时风控监控（保证金占用 / 总敞口 / 集中度 / 日内亏损预警）。
    #[serde(default)]
    pub monitor: MonitorLimits,
    /// 风控告警外发（webhook）；默认关闭。
    #[serde(default)]
    pub notify: NotifyConfig,
    /// 组合预算组：组内实例共享保证金/名义敞口预算，超限暂停新报单。
    #[serde(default)]
    pub groups: Vec<yixin_trader_risk::GroupBudget>,
    /// 实盘 K 线合成口径：`per_instrument`（默认，按合约与周期隔离）
    /// 或 `legacy`（多合约共用一个合成器，仅供线上回滚到旧行为）。
    #[serde(default = "default_bar_synthesis")]
    pub bar_synthesis: String,
    pub accounts: Vec<AccountConfig>,
}

impl Default for AppConfig {
    fn default() -> Self {
        AppConfig {
            initial_balance: 1_000_000.0,
            slippage_ticks: 1,
            market_protect_ticks: 0,
            default_instrument: "SHFE.rb".into(),
            default_period: "1d".into(),
            data_dir: None,
            record_ticks: true,
            auto_fetch_on_start: true,
            auto_fetch_time: "15:35".into(),
            risk: RiskLimits::default(),
            stop: StopRules::default(),
            monitor: MonitorLimits::default(),
            notify: NotifyConfig::default(),
            groups: Vec::new(),
            bar_synthesis: default_bar_synthesis(),
            accounts: Vec::new(),
        }
    }
}

fn default_bar_synthesis() -> String {
    "per_instrument".to_string()
}

impl AppConfig {
    pub fn load(path: impl AsRef<Path>) -> AppResult<Self> {
        let text = std::fs::read_to_string(path)?;
        let config: Self = toml::from_str(&text)?;
        config.validate()?;
        Ok(config)
    }

    /// 文件不存在时返回默认配置（首次启动不报错）。
    pub fn load_or_default(path: impl AsRef<Path>) -> AppResult<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let config: Self = toml::from_str(&text)?;
                config.validate()?;
                Ok(config)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(AppConfig::default()),
            Err(e) => Err(AppError::Io(e)),
        }
    }

    /// 校验配置合法性：非法阈值不得进入交易链路。
    ///
    /// 要拦的是「静默失效」类错误：`max_daily_loss = -1`（熔断判据是 `> 0`，
    /// 负数等于永久关闭）、`nan` 百分比（任何比较都为假）、拼错的键被忽略。
    /// 所有问题一次性聚合返回，避免改一个报一个。
    pub fn validate(&self) -> AppResult<()> {
        let mut errors: Vec<String> = Vec::new();
        // 资金以「分」为 i64 存储：上限 1e12 元（=1e14 分）远离 i64 饱和边界，
        // 防止 f64→i64 饱和转换把资金静默截成 i64::MAX。
        const MAX_BALANCE_YUAN: f64 = 1e12;
        if !self.initial_balance.is_finite()
            || self.initial_balance <= 0.0
            || self.initial_balance > MAX_BALANCE_YUAN
        {
            errors.push(format!(
                "initial_balance 必须在 (0, {MAX_BALANCE_YUAN}] 元范围内，当前 {}",
                self.initial_balance
            ));
        }
        errors.extend(self.risk.validate().err());
        errors.extend(self.monitor.validate().err());
        // 止损止盈的阈值单位是 tick，<= 0 表示禁用；负数只会让规则静默失效。
        for (name, ticks) in [
            ("stop.stop_loss_ticks", self.stop.stop_loss_ticks),
            ("stop.take_profit_ticks", self.stop.take_profit_ticks),
            ("stop.trailing_ticks", self.stop.trailing_ticks),
        ] {
            if ticks < 0 {
                errors.push(format!("{name} 不能为负数（0 表示禁用），当前 {ticks}"));
            }
        }
        for (product, levels) in &self.stop.per_product {
            for (name, ticks) in [
                ("stop_loss_ticks", levels.stop_loss_ticks),
                ("take_profit_ticks", levels.take_profit_ticks),
                ("trailing_ticks", levels.trailing_ticks),
            ] {
                if ticks < 0 {
                    errors.push(format!(
                        "stop.per_product.{product}.{name} 不能为负数（0 表示禁用），当前 {ticks}"
                    ));
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(AppError::Config(errors.join("；")))
        }
    }

    /// 保存配置。已声明环境变量来源的凭据会被清空后再写盘，
    /// 避免「配置里存明文 + 环境变量覆盖」两套来源并存，导致明文长期驻留磁盘。
    pub fn save(&self, path: impl AsRef<Path>) -> AppResult<()> {
        // 先校验再落盘：否则非法阈值会写进 app.toml，下次启动直接拒绝启动，
        // 而那时用户已经没法从界面改回来（界面本身起不来）。
        self.validate()?;
        let mut copy = self.clone();
        for acc in &mut copy.accounts {
            if acc
                .password_env
                .as_deref()
                .is_some_and(|k| !k.trim().is_empty())
            {
                acc.password.clear();
            }
            if acc
                .auth_code_env
                .as_deref()
                .is_some_and(|k| !k.trim().is_empty())
            {
                acc.auth_code.clear();
            }
        }
        let text = toml::to_string_pretty(&copy)
            .map_err(|e| AppError::Config(format!("序列化配置失败: {e}")))?;
        if let Some(dir) = path.as_ref().parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, text)?;
        Ok(())
    }

    /// 回测默认关闭时段校验（历史数据可能在夜盘/非交易时段）。
    pub fn backtest_risk(&self) -> RiskLimits {
        RiskLimits {
            enforce_sessions: false,
            ..self.risk.clone()
        }
    }

    /// 实盘风控阈值：原样返回配置里的 `[risk]`，**保留** `enforce_sessions`。
    ///
    /// 不能复用 [`Self::backtest_risk`]：那条路径强制关掉交易时段校验，
    /// 实盘沿用它等于把时段校验永久关闭，夜盘/非交易时段也能报单。
    pub fn live_risk(&self) -> RiskLimits {
        self.risk.clone()
    }

    /// 实盘 K 线是否按「合约 + 周期」隔离合成；`legacy` 为旧单实例路径。
    pub fn bar_synthesis_per_instrument(&self) -> bool {
        !self.bar_synthesis.trim().eq_ignore_ascii_case("legacy")
    }

    /// 数据根目录，交给 [`yixin_data::BarStore`]（它会再拼 `bars/`）。
    pub fn data_root(&self, paths: &AppPaths) -> std::path::PathBuf {
        match &self.data_dir {
            Some(dir) => {
                let p = std::path::PathBuf::from(dir);
                if p.is_absolute() {
                    p
                } else {
                    paths.root().join(p)
                }
            }
            None => paths.data_dir(),
        }
    }
}

/// 由应用配置装配实盘会话配置：请求只覆盖资金与滑点，其余取配置默认值。
///
/// 板块映射来自 `config/products.toml`，供实盘的板块集中度告警使用；
/// 风控取 [`AppConfig::live_risk`]（保留交易时段校验），不要用回测口径。
pub fn live_config(
    config: &AppConfig,
    paths: &AppPaths,
    calendar: &TradingCalendar,
    counters: &Arc<RuntimeCounters>,
    initial_balance: Option<f64>,
    slippage_ticks: Option<i64>,
    bar_period: yixin_core::Timeframe,
) -> LiveConfig {
    let products =
        yixin_data::ProductInfos::load_or_default(paths.config_file("products.toml"))
            .unwrap_or_default();
    let sectors = products
        .all()
        .filter(|p| !p.category.trim().is_empty())
        .map(|p| (p.code.clone(), p.category.clone()))
        .collect();
    LiveConfig {
        initial_balance: Money::from_yuan(initial_balance.unwrap_or(config.initial_balance)),
        slippage_ticks: slippage_ticks.unwrap_or(config.slippage_ticks),
        close_today_first: true,
        risk: Some(config.live_risk()),
        calendar: calendar.clone(),
        stop_rules: config.stop.clone(),
        monitor: config.monitor.clone(),
        groups: config.groups.clone(),
        market_protect_ticks: config.market_protect_ticks,
        sectors,
        counters: Some(counters.clone()),
        bar_period,
        ..LiveConfig::default()
    }
}

/// 风控告警 webhook 外发配置（`config/app.toml` 的 `[notify]` 段）。
#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[serde(default, deny_unknown_fields)]
pub struct NotifyConfig {
    /// 总开关；关闭时不建立外发线程。
    pub enabled: bool,
    /// webhook 地址（POST JSON）。
    pub webhook_url: String,
    /// 最低外发级别：`warning`（默认，含 critical）或 `critical`。
    pub min_level: String,
    /// 同一 `AlertCode` 的外发冷却（秒），与 monitor 内部冷却独立。
    pub cooldown_secs: i64,
}

impl Default for NotifyConfig {
    fn default() -> Self {
        NotifyConfig {
            enabled: false,
            webhook_url: String::new(),
            min_level: "warning".into(),
            cooldown_secs: 300,
        }
    }
}

/// CTP 账户配置。
///
/// 凭据解析优先级（`password` / `auth_code` 各一套）：
/// 1. `password_env` / `auth_code_env` 指向的环境变量；
/// 2. 账户名派生的环境变量 `YIXIN_CTP_PASSWORD_<NAME>` / `YIXIN_CTP_AUTH_CODE_<NAME>`；
/// 3. 全局 `YIXIN_CTP_PASSWORD` / `YIXIN_CTP_AUTH_CODE`；
/// 4. 配置里的明文字段（仅建议用于 SimNow 等公开测试账户）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ts_rs::TS)]
#[serde(default, deny_unknown_fields)]
pub struct AccountConfig {
    pub name: String,
    pub broker_id: String,
    pub user_id: String,
    /// 明文密码；配置了 `password_env` 时该字段会在保存时被清空。
    pub password: String,
    /// 密码所在的环境变量名（推荐）。
    pub password_env: Option<String>,
    pub app_id: String,
    /// 明文认证码；配置了 `auth_code_env` 时该字段会在保存时被清空。
    pub auth_code: String,
    /// 认证码所在的环境变量名（推荐）。
    pub auth_code_env: Option<String>,
    pub product_info: String,
    pub investor_id: String,
    pub md_front: String,
    pub td_front: String,
    /// true=实盘前置，false=SimNow/测评。
    pub production_mode: bool,
    /// 是否把该环境的行情（tick 与实时合成的 1m K 线）落盘。
    /// 7×24 仿真环境的行情按虚拟时钟推进，落盘会把非交易时段的仿真数据
    /// 写进历史文件，这类源应关闭。
    #[serde(default = "default_record_market_data")]
    pub record_market_data: bool,
    pub enabled: bool,
}

impl AccountConfig {
    pub fn effective_password(&self) -> String {
        resolve_credential(
            self.password_env.as_deref(),
            &self.name,
            "YIXIN_CTP_PASSWORD",
        )
        .or_else(|| non_empty(&self.password))
        .unwrap_or_default()
    }

    pub fn effective_auth_code(&self) -> String {
        resolve_credential(
            self.auth_code_env.as_deref(),
            &self.name,
            "YIXIN_CTP_AUTH_CODE",
        )
        .or_else(|| non_empty(&self.auth_code))
        .unwrap_or_default()
    }

    /// 凭据来源说明（不含凭据本身），用于启动日志与界面提示。
    pub fn credential_hint(&self) -> String {
        if let Some(src) = credential_source(
            self.password_env.as_deref(),
            &self.name,
            "YIXIN_CTP_PASSWORD",
        ) {
            return format!("密码来自 {src}");
        }
        if self.password.is_empty() {
            "未配置密码（配置 password 或 password_env）".into()
        } else {
            "密码来自配置文件明文（建议改用环境变量）".into()
        }
    }

    /// CTP 认证要求 `ProductInfo` 非空，未配置时用 `AppID` 兜底
    /// （多数券商的产品信息就是 AppID），否则认证会失败、登录一直卡住。
    pub fn effective_product_info(&self) -> String {
        if self.product_info.trim().is_empty() {
            self.app_id.clone()
        } else {
            self.product_info.clone()
        }
    }

    pub fn md_front_addrs(&self) -> Vec<String> {
        split_fronts(&self.md_front)
    }

    pub fn td_front_addrs(&self) -> Vec<String> {
        split_fronts(&self.td_front)
    }
}

fn non_empty(v: &str) -> Option<String> {
    if v.trim().is_empty() {
        None
    } else {
        Some(v.to_string())
    }
}

/// 账户名派生环境变量后缀：非字母数字统一转下划线，便于跨 shell 使用。
fn env_suffix(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// 按优先级查找环境变量里的凭据，返回命中的变量名。
fn credential_source(explicit: Option<&str>, account: &str, global: &str) -> Option<String> {
    let mut keys: Vec<String> = Vec::new();
    if let Some(k) = explicit.map(str::trim).filter(|k| !k.is_empty()) {
        keys.push(k.to_string());
    }
    keys.push(format!("{global}_{}", env_suffix(account)));
    keys.push(global.to_string());
    keys.into_iter().find(|k| {
        std::env::var(k)
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
    })
}

fn resolve_credential(explicit: Option<&str>, account: &str, global: &str) -> Option<String> {
    let key = credential_source(explicit, account, global)?;
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

fn split_fronts(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(str::to_string)
        .collect()
}

/// tick 落盘默认开启：历史回放与 tick 级复盘依赖它。
fn default_record_ticks() -> bool {
    true
}

/// 启动自动补齐默认开启：尾部追加是幂等且低成本的，保持数据新鲜。
fn default_true() -> bool {
    true
}

/// 收盘自动补齐默认 15:35：日盘 15:00 收市后给行情源留出结算时间。
fn default_auto_fetch_time() -> String {
    "15:35".into()
}

/// 账户行情落盘默认开启：真实/SimNow 行情是历史数据的唯一来源。
fn default_record_market_data() -> bool {
    true
}

/// 从 `config/trading_calendar.toml` 加载交易日历。
///
/// 文件缺失时回退到仅按周末推断（等价于空节假日表），首次启动不报错；
/// 解析失败则返回错误，避免在错误日历上继续统计。
pub fn load_calendar(path: impl AsRef<Path>) -> AppResult<TradingCalendar> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            toml::from_str(&text).map_err(|e| AppError::Config(format!("解析交易日历失败: {e}")))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(TradingCalendar::default()),
        Err(e) => Err(AppError::Io(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_record_market_data_defaults_to_true() {
        let acc: AccountConfig = toml::from_str("").unwrap();
        assert!(acc.record_market_data, "缺省账户应落盘，避免历史数据断档");
        let off: AccountConfig = toml::from_str("record_market_data = false").unwrap();
        assert!(!off.record_market_data);
    }

    #[test]
    fn credential_resolution_prefers_env_and_reports_source() {
        let mut acc = AccountConfig {
            name: "实盘-1080".into(),
            password: "plain".into(),
            ..AccountConfig::default()
        };
        // 无环境变量时回退到配置明文，并明确提示风险。
        assert_eq!(acc.effective_password(), "plain");
        assert!(acc.credential_hint().contains("明文"));

        // 显式环境变量名优先于全局与明文。
        // SAFETY: 单线程测试内设置，键名唯一不与其它用例冲突。
        unsafe { std::env::set_var("YIXIN_TEST_PW_1080", "from-env") };
        acc.password_env = Some("YIXIN_TEST_PW_1080".into());
        assert_eq!(acc.effective_password(), "from-env");
        assert!(acc.credential_hint().contains("YIXIN_TEST_PW_1080"));

        // 声明了环境变量来源时保存不落明文。
        let dir = std::env::temp_dir().join("yixin_cred_test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.toml");
        let cfg = AppConfig {
            accounts: vec![acc.clone()],
            ..AppConfig::default()
        };
        cfg.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("plain"), "明文不应写盘：{text}");
        unsafe { std::env::remove_var("YIXIN_TEST_PW_1080") };
    }

    #[test]
    fn load_calendar_parses_holidays() {
        let dir = std::env::temp_dir().join("yixin_cal_test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("trading_calendar.toml");
        std::fs::write(&path, "holidays = [\"2026-01-01\"]").unwrap();

        let cal = load_calendar(&path).unwrap();
        let d = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        assert!(cal.holidays.contains(&d));
        assert!(!cal.is_trading_day(d));
    }

    #[test]
    fn load_calendar_missing_file_falls_back_to_default() {
        let path = std::env::temp_dir().join("yixin_cal_missing.toml");
        let _ = std::fs::remove_file(&path);
        let cal = load_calendar(&path).unwrap();
        assert!(cal.holidays.is_empty());
    }

    #[test]
    fn live_risk_keeps_session_enforcement() {
        let cfg = AppConfig::default();
        assert!(cfg.live_risk().enforce_sessions, "实盘必须保留交易时段校验");
        assert!(
            !cfg.backtest_risk().enforce_sessions,
            "回测口径仍强制关闭时段校验"
        );
        // 用户显式关闭时实盘也尊重配置值，不做二次覆盖。
        let mut off = cfg.clone();
        off.risk.enforce_sessions = false;
        assert!(!off.live_risk().enforce_sessions);
    }

    #[test]
    fn validate_rejects_unsafe_risk_limits() {
        assert!(
            AppConfig::default().validate().is_ok(),
            "默认配置必须通过校验"
        );

        let nan = AppConfig {
            risk: RiskLimits {
                max_daily_loss: f64::NAN,
                ..RiskLimits::default()
            },
            ..AppConfig::default()
        };
        assert!(nan.validate().is_err(), "NaN 日亏损上限必须拒绝");

        let negative = AppConfig {
            risk: RiskLimits {
                max_daily_loss: -100.0,
                ..RiskLimits::default()
            },
            ..AppConfig::default()
        };
        assert!(
            negative.validate().is_err(),
            "负数日亏损上限会让熔断静默失效"
        );

        let zero_qty = AppConfig {
            risk: RiskLimits {
                max_order_qty: 0,
                ..RiskLimits::default()
            },
            ..AppConfig::default()
        };
        assert!(zero_qty.validate().is_err(), "0 手限额等于全拒单");

        let bad_pct = AppConfig {
            risk: RiskLimits {
                order_warn_pct: 1.5,
                ..RiskLimits::default()
            },
            ..AppConfig::default()
        };
        assert!(bad_pct.validate().is_err(), "预警比例必须在 0~1");

        let bad_monitor = AppConfig {
            monitor: MonitorLimits {
                margin_usage_critical_pct: f64::NAN,
                ..MonitorLimits::default()
            },
            ..AppConfig::default()
        };
        assert!(bad_monitor.validate().is_err(), "NaN 监控阈值必须拒绝");

        let warn_after_critical = AppConfig {
            monitor: MonitorLimits {
                margin_usage_warn_pct: 0.9,
                margin_usage_critical_pct: 0.5,
                ..MonitorLimits::default()
            },
            ..AppConfig::default()
        };
        assert!(
            warn_after_critical.validate().is_err(),
            "预警阈值晚于危险阈值等于没有预警"
        );

        let bad_balance = AppConfig {
            initial_balance: 0.0,
            ..AppConfig::default()
        };
        assert!(bad_balance.validate().is_err(), "初始资金必须为正");

        let huge_balance = AppConfig {
            initial_balance: 1e30,
            ..AppConfig::default()
        };
        assert!(
            huge_balance.validate().is_err(),
            "超额资金会饱和成 i64::MAX，必须拒绝"
        );

        let bad_stop = AppConfig {
            stop: StopRules {
                stop_loss_ticks: -1,
                ..StopRules::default()
            },
            ..AppConfig::default()
        };
        assert!(bad_stop.validate().is_err(), "负 tick 止损会静默失效");
    }

    #[test]
    fn unknown_config_keys_are_rejected() {
        let text = r#"
[risk]
max_order_qty = 10
max_position_qty = 10
max_daily_loss = 1000.0
max_orders_per_day = 10
max_cancels_per_day = 10
max_orders_per_sec = 1
max_cancels_per_sec = 1
max_price_deviation_pct = 0.05
enforce_sessions = true
max_orber_qty = 10
"#;
        let err = toml::from_str::<AppConfig>(text).unwrap_err();
        assert!(
            err.to_string().contains("max_orber_qty"),
            "拼错的风控键必须报错：{err}"
        );

        let err = toml::from_str::<AppConfig>("initial_balanse = 1.0").unwrap_err();
        assert!(
            err.to_string().contains("initial_balanse"),
            "顶层未知键必须报错：{err}"
        );
    }

    #[test]
    fn save_rejects_invalid_config() {
        let dir = std::env::temp_dir().join("yixin_cfg_save_invalid");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.toml");

        let bad = AppConfig {
            risk: RiskLimits {
                max_order_qty: 0,
                ..RiskLimits::default()
            },
            ..AppConfig::default()
        };
        assert!(bad.save(&path).is_err(), "非法阈值不得写盘");
        assert!(!path.exists(), "校验失败时不应产生配置文件");

        AppConfig::default().save(&path).unwrap();
        assert!(path.exists(), "合法配置应正常写盘");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
