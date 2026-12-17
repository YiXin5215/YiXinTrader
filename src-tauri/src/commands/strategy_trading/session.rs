//! 交易会话：模拟盘回放、CTP 实盘启停与会话快照轮询。

use std::sync::atomic::Ordering;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use yixin_core::SpecSource;
use yixin_trader_app::SessionRequest;
use yixin_trader_engine::LiveSnapshot;
use yixin_trader_gateway_ctp::{CtpMdConfig, CtpTdConfig, MdGateway, TdSnapshot};
use yixin_trader_mod_strategy_trading::{PositionStore, ReconcileReport, TradingService};

#[cfg(feature = "strategy")]
use super::instances::{restore_instances, session_instruments};
use crate::startup::flow_tag;
use crate::state::{append_live_bar, err, AppState};

/// 会话订阅清单：并入已保存实例的合约。
#[cfg(feature = "strategy")]
fn session_codes(state: &AppState, req: &SessionRequest) -> Vec<String> {
    session_instruments(state, req)
}

#[cfg(not(feature = "strategy"))]
fn session_codes(_state: &AppState, req: &SessionRequest) -> Vec<String> {
    req.all_instruments()
}

#[derive(Debug, Serialize, ts_rs::TS)]
pub(crate) struct TradingSnapshot {
    running: bool,
    /// `paper` 或 `ctp`。
    #[ts(type = "\"paper\" | \"ctp\"")]
    mode: String,
    account_name: Option<String>,
    live: Option<LiveSnapshot>,
    gateway: Option<TdSnapshot>,
}

/// 停止会话时等待会话线程退出的上限：CTP 登出与网关释放都算在内。
const STOP_WAIT: Duration = Duration::from_secs(8);

/// 实盘 K 线合成：默认按 `(合约, 周期)` 隔离，`legacy` 开关回退到旧单实例路径。
///
/// 旧路径所有合约的 tick 共用一个 1m 合成器，多标的会话会把不同合约的成交
/// 写进同一根 K 线；保留它只为线上出问题时能一键回退，不作为正常路径。
enum LiveSynthesis {
    PerInstrument(yixin_data::BarSet),
    Legacy(Option<yixin_data::BarBuilder>),
}

impl LiveSynthesis {
    /// `periods` 为需要合成的周期；`legacy` 为真时退化为单实例 1m。
    fn new(periods: Vec<yixin_core::Timeframe>, legacy: bool) -> Self {
        if legacy {
            LiveSynthesis::Legacy(None)
        } else {
            LiveSynthesis::PerInstrument(yixin_data::BarSet::new(periods))
        }
    }

    /// 送入一条 tick，返回本次闭合的全部 K 线（周期, K 线）。
    fn on_tick(
        &mut self,
        tick: &yixin_core::Tick,
    ) -> Vec<(yixin_core::Timeframe, yixin_core::Bar)> {
        use yixin_core::Timeframe;
        match self {
            LiveSynthesis::PerInstrument(set) => set.on_tick(tick),
            LiveSynthesis::Legacy(builder) => builder
                .get_or_insert_with(yixin_data::BarBuilder::new)
                .on_tick(tick)
                .map(|bar| vec![(Timeframe::M1, bar)])
                .unwrap_or_default(),
        }
    }

    /// 取走未完成的 K 线（会话停止时补齐落盘）。
    fn drain(&mut self) -> Vec<(yixin_core::Timeframe, yixin_core::Bar)> {
        use yixin_core::Timeframe;
        match self {
            LiveSynthesis::PerInstrument(set) => set.drain_current(),
            LiveSynthesis::Legacy(builder) => builder
                .take()
                .and_then(|mut b| b.take_current())
                .map(|bar| vec![(Timeframe::M1, bar)])
                .unwrap_or_default(),
        }
    }
}

/// 会话展示名：`实盘 CTP · simnow-第一套` / `模拟盘`。
fn session_label(service: &TradingService) -> String {
    let mode = if service.mode().as_str() == "ctp" {
        "实盘 CTP"
    } else {
        "模拟盘"
    };
    match service.account_name() {
        Some(account) => format!("{mode} · {account}"),
        None => mode.to_string(),
    }
}

fn session_busy_error(service: &TradingService) -> String {
    format!(
        "已有一个交易会话在运行（{}），请先停止会话再启动",
        session_label(service)
    )
}

/// 启动前门禁：启动配置解析失败时拒绝新建会话。
///
/// 解析失败会回落默认配置与空规格表，按默认保证金/手续费算账等同于静默错账；
/// 这里直接拒绝，让用户先修正配置文件（改完重启应用生效）。
fn ensure_config_loaded(state: &AppState) -> Result<(), String> {
    match state.config_error() {
        Some(e) => Err(format!(
            "启动配置解析失败，已拒绝启动交易会话（避免按默认参数计算保证金/手续费）：{e}；请修正 config 目录下的文件后重启应用"
        )),
        None => Ok(()),
    }
}

/// 启动前门禁：已有会话立即拒绝。
///
/// 必须放在回测预检、策略编译、网关建连之前——否则每次被拒都会白起一个
/// CTP 会话再销毁（登录挤压 + 复用同一套流文件），且错误要等十几秒才弹出。
fn ensure_no_session(state: &AppState) -> Result<(), String> {
    let guard = state.trading_ref()?;
    match guard.as_ref() {
        Some(service) => Err(session_busy_error(service)),
        None => Ok(()),
    }
}

/// 原子占位：再次校验并安装会话，堵住门禁与安装之间的竞态。
///
/// 停止标志在同一临界区内复位，避免「安装完成、复位之前」的停止指令被覆盖。
fn install_session(state: &AppState, service: TradingService) -> Result<(), String> {
    let mut guard = state.trading_ref()?;
    if let Some(running) = guard.as_ref() {
        return Err(session_busy_error(running));
    }
    *guard = Some(service);
    state.trading_stop.store(false, Ordering::SeqCst);
    Ok(())
}

#[tauri::command]
pub(crate) fn start_paper(
    app: AppHandle,
    state: State<'_, AppState>,
    req: SessionRequest,
    interval_ms: Option<u64>,
) -> Result<LiveSnapshot, String> {
    ensure_config_loaded(&state)?;
    ensure_no_session(&state)?;
    // 回放周期即引擎的驱动周期：非法取值在起会话前就拒绝，不静默回落 1m。
    let bar_period: yixin_core::Timeframe = req
        .period
        .parse()
        .map_err(|e| format!("回放周期非法: {e}"))?;
    let backtest = state.backtest();
    // 回放计划：`period == "tick"` 走 tick 回放（主合约须有已落盘 tick），
    // 其余周期走 bar 回放——主合约过数据门禁，其余订阅合约缺数据自动跳过；
    // 流速夹取到安全区间。
    let (bars, ticks, interval) = if req.period.trim().eq_ignore_ascii_case("tick") {
        let plan = yixin_trader_mod_strategy_trading::ReplayService::new(backtest)
            .plan_ticks(&req, interval_ms)
            .map_err(err)?;
        (Vec::new(), Some(plan.ticks), plan.interval_ms)
    } else {
        let plan = yixin_trader_mod_strategy_trading::ReplayService::new(backtest)
            .plan(&req, interval_ms)
            .map_err(err)?;
        (plan.bars, None, plan.interval_ms)
    };
    // 会话只回放行情、不建策略；策略实例由 UI 在启动后手动添加。
    // 订阅/回放清单 = 主合约 + 自选 + 已保存实例，缺数据的合约回放时自动跳过。
    let subscribed: Vec<yixin_core::InstrumentId> = session_codes(&state, &req)
        .iter()
        .filter_map(|c| c.parse::<yixin_core::InstrumentId>().ok())
        .collect();
    let service = TradingService::paper(state.live_config_session(&req, bar_period), state.specs())
        .map_err(err)?
        .with_registry(state.registry.clone())
        .with_position_store(PositionStore::new(state.paths.positions_dir()))
        .with_order_journal(state.paths.orders_dir().join("模拟盘").join("journal"))
        // 合规日志：风控拦截/告警/连接事件按日 JSONL，模拟盘单独目录。
        .with_compliance(state.paths.logs_dir().join("compliance").join("paper"))
        // 风控告警 webhook 外发（配置关闭时为空操作）。
        .with_notify(&state.config().notify, "paper")
        // 实例创建时校验合约可达性：只允许本次会话订阅清单内的合约。
        .with_subscribed(subscribed);
    // 恢复上次会话持久化的策略实例：单条失败只告警，不阻断会话。
    #[cfg(feature = "strategy")]
    restore_instances(&state, &service);
    let initial = service.snapshot();

    install_session(&state, service)?;

    let trading = state.trading.clone();
    let stop = state.trading_stop.clone();
    // tick 回放：逐条 feed_tick；bar 回放：逐根 feed_bar。
    // 线程循环、停止标志与槽位清理都在模块内，壳层只负责把通知转成事件。
    let emit_snapshot = app.clone();
    let emit_error = app.clone();
    yixin_trader_mod_strategy_trading::spawn_replay(
        trading,
        stop,
        bars,
        ticks.unwrap_or_default(),
        interval,
        yixin_trader_mod_strategy_trading::SessionEvents {
            on_snapshot: Box::new(move |snapshot| {
                let _ = emit_snapshot.emit("trading-snapshot", snapshot);
            }),
            on_error: Box::new(move |e| {
                let _ = emit_error.emit("trading-error", e);
            }),
            on_stopped: Box::new(move || {
                let _ = app.emit("trading-stopped", ());
            }),
        },
    );

    Ok(initial)
}

/// 停止会话：置停止标志后等待会话线程真正退出（含 CTP 登出与网关释放）。
///
/// 命令返回即代表会话槽位已释放，前端可以立刻重新启动；否则会出现
/// 「点了停止、界面显示未运行，但再启动仍报已有会话」的窗口期。
#[tauri::command]
pub(crate) fn stop_trading(state: State<'_, AppState>) -> Result<(), String> {
    // 先确认会话在位：空会话时什么也不做，避免把停止标志留给下一个会话。
    let running = {
        let guard = state.trading_ref()?;
        guard.is_some()
    };
    if !running {
        return Ok(());
    }
    tracing::info!("收到停止指令，等待交易会话收尾");
    if !yixin_trader_mod_strategy_trading::stop_and_wait(
        &state.trading,
        &state.trading_stop,
        STOP_WAIT,
    ) {
        tracing::warn!("停止交易会话超时，会话线程仍占用会话槽位");
        return Err(format!(
            "停止超时：会话仍在收尾（{} 秒），请稍后重试",
            STOP_WAIT.as_secs()
        ));
    }
    tracing::info!("交易会话已停止，会话槽位已释放");
    Ok(())
}

/// 启动 CTP 实盘/SimNow 交易会话。
///
/// 交易网关负责报单与回报；另外启动一个行情网关订阅会话合约，
/// 用 tick 驱动策略、盯市和风控。资金与持仓以柜台快照为准。
#[tauri::command]
pub(crate) fn start_ctp_trading(
    app: AppHandle,
    state: State<'_, AppState>,
    req: SessionRequest,
    account: Option<String>,
) -> Result<LiveSnapshot, String> {
    if !cfg!(feature = "ctp") {
        return Err(
            "当前构建未启用 ctp：请用 npm run build -- --no-bundle --features ctp 重新编译"
                .to_string(),
        );
    }
    ensure_config_loaded(&state)?;
    ensure_no_session(&state)?;
    let id: yixin_core::InstrumentId = req
        .instrument
        .parse()
        .map_err(|e| format!("合约非法 {}: {e}", req.instrument))?;
    if id.is_continuous() {
        return Err(format!(
            "{id} 是主力连续代码，CTP 交易需要具体合约（如 SHFE.rb2601）"
        ));
    }
    let config = state.config();
    let acc = config
        .accounts
        .iter()
        .find(|a| a.enabled && account.as_deref().is_none_or(|n| a.name == n))
        .ok_or_else(|| {
            "config/app.toml 没有启用的 CTP 账户：取消注释 [[accounts]] 并填写账户".to_string()
        })?;

    // 会话周期决定驱动方式：`tick` 逐笔驱动；日内分钟周期按该周期合成驱动；
    // 日线无法由 tick 合成（日线来自日终聚合），按 1m 驱动并明确告警。
    let requested: yixin_core::Timeframe = req
        .period
        .parse()
        .map_err(|e| format!("会话周期非法: {e}"))?;
    let drive_period = match requested {
        yixin_core::Timeframe::Tick => None,
        yixin_core::Timeframe::D1 => {
            tracing::warn!("CTP 会话不支持日线驱动，本次按 1m 驱动（日线请在回放/回测中使用）");
            Some(yixin_core::Timeframe::M1)
        }
        tf => Some(tf),
    };
    // 落盘口径固定 1m（回放基准）；驱动周期不是 1m 时额外合成一套。
    let synth_periods: Vec<yixin_core::Timeframe> = match drive_period {
        Some(tf) if tf != yixin_core::Timeframe::M1 => {
            vec![yixin_core::Timeframe::M1, tf]
        }
        _ => vec![yixin_core::Timeframe::M1],
    };
    // 回滚开关：`live.bar_synthesis = "legacy"` 时退回旧的单实例合成路径。
    let legacy_synthesis = !state.config().bar_synthesis_per_instrument();

    // 行情必须订阅策略用到的全部合约：漏订的合约永远没有行情，
    // 策略会卡在同步闸门（`legs_in_sync`）上——表现为"会话在跑但一单不下"。
    // 清单 = 主合约 + 自选 + 已保存实例；自动并入的条目可能含主力连续代码，
    // 这类只告警跳过，避免一个自选条目把整个会话拖到起不来。
    // 这段校验必须在安装会话之前：出错时槽位还没占，不会留下半启动的会话。
    let mut md_instruments: Vec<yixin_core::InstrumentId> = Vec::new();
    for code in session_codes(&state, &req) {
        match code.parse::<yixin_core::InstrumentId>() {
            Ok(inst) if !inst.is_continuous() => {
                if !md_instruments.contains(&inst) {
                    md_instruments.push(inst);
                }
            }
            Ok(inst) => tracing::warn!(%inst, "主力连续代码不能用于 CTP 订阅，已跳过"),
            Err(e) => tracing::warn!(instrument = %code, error = %e, "合约非法，已跳过"),
        }
    }

    // CTP 流文件与会话强绑定：按账户分目录，避免复用上一个账户/上次会话的
    // 残留流文件（CTP 会重放旧流，登录与结算确认会明显变慢甚至报错）。
    let tag = flow_tag(&acc.name);
    let password = acc.effective_password();
    if password.trim().is_empty() {
        return Err(format!(
            "账户「{}」未提供密码：请设置环境变量 {} 或在账户配置里填写 password",
            acc.name,
            acc.password_env
                .as_deref()
                .filter(|k| !k.trim().is_empty())
                .unwrap_or("YIXIN_CTP_PASSWORD")
        ));
    }
    let auth_code = acc.effective_auth_code();
    tracing::info!(account = %acc.name, credential = %acc.credential_hint(), "CTP 凭据已解析");

    let td_config = CtpTdConfig {
        front_addrs: acc.td_front_addrs(),
        broker_id: acc.broker_id.clone(),
        user_id: acc.user_id.clone(),
        password: password.clone(),
        app_id: acc.app_id.clone(),
        auth_code,
        product_info: acc.effective_product_info(),
        investor_id: acc.investor_id.clone(),
        flow_path: state
            .paths
            .flow_dir()
            .join("td")
            .join(&tag)
            .to_string_lossy()
            .into_owned(),
        production_mode: acc.production_mode,
        order_ref_file: state.paths.orders_dir().join("order_ref.json"),
    };
    let (service, events) = TradingService::ctp(
        state.live_config_session(&req, drive_period.unwrap_or(yixin_core::Timeframe::M1)),
        state.specs(),
        td_config,
        acc.name.clone(),
    )
    .map_err(err)?;
    let service = service
        .with_registry(state.registry.clone())
        .with_position_store(PositionStore::new(state.paths.positions_dir()));
    // 合规日志：风控拦截/告警/连接事件按日 JSONL，目录按账户隔离（ASCII 安全名）。
    let service = service.with_compliance(
        state
            .paths
            .logs_dir()
            .join("compliance")
            .join(flow_tag(&acc.name)),
    );
    // 实例创建时校验合约可达性；白名单与 CTP 实际订阅清单同口径。
    let service = service.with_subscribed(md_instruments.clone());
    // 风控告警 webhook 外发（配置关闭时为空操作）。
    let service = service.with_notify(&state.config().notify, &acc.name);
    // 恢复上次会话持久化的策略实例（在网关启动前挂载，避免错过首个行情事件）。
    #[cfg(feature = "strategy")]
    restore_instances(&state, &service);
    // 先占位再启网关：占位失败时网关尚未启动，不会白起一次 CTP 登录。
    install_session(&state, service)?;
    let started = {
        let guard = state.trading_ref()?;
        match guard.as_ref() {
            Some(service) => service.start_gateway().map_err(err),
            None => Err("交易会话已结束，请重新启动".to_string()),
        }
    };
    if let Err(e) = started {
        // 网关启动失败要释放槽位，否则界面停在运行中、又无法重新启动。
        if let Ok(mut guard) = state.trading.lock() {
            *guard = None;
        }
        return Err(e);
    }
    let initial = {
        let guard = state.trading_ref()?;
        guard
            .as_ref()
            .map(TradingService::snapshot)
            .ok_or_else(|| "交易会话已结束，请重新启动".to_string())?
    };

    // 停止标志已在占位临界区内复位（见 `install_session`）。

    let md_cfg = CtpMdConfig {
        front_addrs: acc.md_front_addrs(),
        broker_id: acc.broker_id.clone(),
        user_id: acc.user_id.clone(),
        password: password.clone(),
        // 与行情页的 flow/md 分开，避免 CTP 流文件互相覆盖。
        flow_path: state
            .paths
            .flow_dir()
            .join("trade_md")
            .join(&tag)
            .to_string_lossy()
            .into_owned(),
        production_mode: acc.production_mode,
        instruments: md_instruments,
        // 只有生产（真实）行情源才过滤重放的旧 tick；SimNow 等评测/7×24 环境
        // 按虚拟时钟回放（ActionDay 落后真实日期），过滤会把整路行情丢光。
        drop_stale_ticks: acc.production_mode,
    };
    let (md, ticks) = MdGateway::new(md_cfg, state.specs(), state.calendar());
    let md_error = md.start().err().map(|e| e.to_string());

    let trading = state.trading.clone();
    let stop = state.trading_stop.clone();
    let symbol = id.to_string();
    let store = state.data().store();
    // 7×24 仿真源只驱动策略与前端，不把虚拟时钟的行情写进历史文件。
    let record_market_data = acc.record_market_data;
    let specs = state.specs();
    let trade_inst = id.clone();

    std::thread::spawn(move || {
        if let Some(e) = md_error {
            let _ = app.emit("trading-error", format!("{symbol} 行情订阅失败：{e}"));
        }
        // tick 会话不驱动 bar：若同时关闭落盘，本区间事后没有任何 bar 可回放，
        // 必须显式告知，而不是等到回放时才发现没数据。
        if drive_period.is_none() && !record_market_data {
            let _ = app.emit(
                "trading-error",
                format!("{symbol} 为 tick 会话且已关闭行情落盘：本区间不会有 bar 数据，事后无法按 bar 回放"),
            );
        }
        // 按 (合约, 周期) 各建一个合成器：多标的会话共用实例会把不同合约的
        // tick 写进同一根 K 线；同时 1m 用于落盘、会话周期用于驱动。
        let mut synth = LiveSynthesis::new(synth_periods, legacy_synthesis);
        let mut last_timer = std::time::Instant::now();
        // 快照限频：状态变化（成交、盯市、风控）几乎每 tick 都发生，但快照只是
        // 给前端刷面板；4~5Hz 足够流畅，避免持会话锁反复序列化、事件泵被淹没。
        const SNAPSHOT_MIN_INTERVAL: Duration = Duration::from_millis(200);
        let mut last_snapshot: Option<std::time::Instant> = None;
        // 行情断流监测：只在交易时段判定，避开收盘后的正常静默。
        const MD_STALE_SECS: u64 = 15;
        let mut last_tick_at = std::time::Instant::now();
        let mut md_stale = false;
        loop {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let tick = ticks.recv_timeout(Duration::from_millis(100));
            let mut snapshot = None;
            // 锁内只记录待落盘的 K 线，写文件放到锁外，避免持锁做整文件重写。
            let mut pending_bars: Vec<yixin_core::Bar> = Vec::new();
            {
                // 锁中毒不退出线程：策略 panic 已由 TradingService 捕获转成错误，
                // 万一还是中毒，恢复内部数据继续跑，事件泵不能死。
                let guard = trading.lock().unwrap_or_else(|e| e.into_inner());
                let Some(service) = guard.as_ref() else {
                    break;
                };
                let mut changed = false;
                match tick {
                    Ok(t) => {
                        last_tick_at = std::time::Instant::now();
                        if md_stale {
                            md_stale = false;
                            service.set_market_data_halt(None);
                            tracing::info!("行情恢复，解除断流熔断");
                        }
                        // 1m 只落盘，会话周期的 bar 才驱动策略：bar 级评估全部在
                        // `on_bar` 里做，只喂 tick 会让 bar 类策略在实盘静默不交易。
                        for (period, bar) in synth.on_tick(&t) {
                            if period == yixin_core::Timeframe::M1 && record_market_data {
                                pending_bars.push(bar.clone());
                            }
                            if drive_period == Some(period) {
                                if let Err(e) = service.feed_bar(bar) {
                                    let _ = app.emit("trading-error", e.to_string());
                                }
                            }
                        }
                        if let Err(e) = service.feed_tick(t) {
                            let _ = app.emit("trading-error", e.to_string());
                        }
                        changed = true;
                    }
                    // 普通超时已经等了 100ms，无需再 sleep；
                    // 只有接收端全部断开（网关销毁）才退出，避免空转。
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                        let _ = app.emit(
                            "trading-error",
                            format!("{symbol} 行情通道已断开，交易线程退出"),
                        );
                        break;
                    }
                }
                while let Ok(event) = events.try_recv() {
                    if let Err(e) = service.on_event(event) {
                        let _ = app.emit("trading-error", e.to_string());
                    }
                    changed = true;
                }
                if last_timer.elapsed() >= Duration::from_secs(1) {
                    // 没有 tick 时也要推进交易日/盯市，并同步柜台资金与持仓。
                    let _ = service
                        .on_event(yixin_core::Event::Timer(chrono::Local::now().naive_local()));
                    let _ = service.sync_gateway();
                    last_timer = std::time::Instant::now();
                    changed = true;
                }
                // 断流判定：交易时段内超过阈值无 tick，暂停开仓并上抛告警。
                // 行情断了本地最新价与止损判断都不可信，继续开仓等于盲开。
                let in_session = specs
                    .spec(&trade_inst)
                    .map(|s| s.is_in_session(chrono::Local::now().time()))
                    .unwrap_or(false);
                let silent = last_tick_at.elapsed() >= Duration::from_secs(MD_STALE_SECS);
                if in_session && silent && !md_stale {
                    md_stale = true;
                    let reason = format!("行情 {MD_STALE_SECS} 秒无更新，已暂停开仓");
                    service.set_market_data_halt(Some(reason.clone()));
                    tracing::warn!(%reason, "行情断流熔断");
                    let _ = app.emit("trading-error", reason);
                    changed = true;
                }
                let snapshot_due =
                    last_snapshot.is_none_or(|at| at.elapsed() >= SNAPSHOT_MIN_INTERVAL);
                if changed && snapshot_due {
                    last_snapshot = Some(std::time::Instant::now());
                    snapshot = Some(service.snapshot());
                }
            }
            for bar in pending_bars.drain(..) {
                append_live_bar(&store, &bar);
            }
            if let Some(s) = snapshot {
                let _ = app.emit("trading-snapshot", &s);
            }
        }
        // 停止前补一次快照：限频可能吞掉最后几笔流水，停止后前端需要最终状态。
        // 与常规快照一样在锁外发事件，避免前端回调反向取锁。
        let mut final_snapshot = None;
        // 锁中毒也必须收尾：否则网关不停、槽位不清，界面停在「运行中」且无法再启动。
        // 与其它会话路径一致，按中毒恢复处理（策略 panic 已由 TradingService 拦截）。
        let mut guard = trading.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(service) = guard.as_ref() {
            // 停前再同步一次，确保最后一笔成交也落盘。
            let _ = service.sync_gateway();
            let _ = service.on_event(yixin_core::Event::Stop);
            service.stop_gateway();
            final_snapshot = Some(service.snapshot());
        }
        *guard = None;
        if let Some(snapshot) = final_snapshot {
            let _ = app.emit("trading-snapshot", &snapshot);
        }
        // 停止时补齐所有未完成的 K 线（只有 1m 参与落盘）。
        if record_market_data {
            for (period, bar) in synth.drain() {
                if period == yixin_core::Timeframe::M1 {
                    append_live_bar(&store, &bar);
                }
            }
        }
        md.stop();
        let _ = app.emit("trading-stopped", ());
    });

    Ok(initial)
}

/// 本地账本与柜台账本对账：只读比对，不改单、不补单。
#[tauri::command]
pub(crate) fn reconcile_now(state: State<'_, AppState>) -> Result<ReconcileReport, String> {
    let guard = state
        .trading
        .lock()
        .map_err(|_| "交易状态损坏".to_string())?;
    let service = guard
        .as_ref()
        .ok_or_else(|| "当前没有交易会话".to_string())?;
    service.reconcile().map_err(err)
}

#[tauri::command]
pub(crate) fn trading_snapshot(state: State<'_, AppState>) -> TradingSnapshot {
    let guard = match state.trading.lock() {
        Ok(g) => g,
        Err(_) => {
            return TradingSnapshot {
                running: false,
                mode: "paper".into(),
                account_name: None,
                live: None,
                gateway: None,
            }
        }
    };
    match guard.as_ref() {
        Some(service) => TradingSnapshot {
            running: true,
            mode: service.mode().as_str().into(),
            account_name: service.account_name().map(str::to_string),
            live: Some(service.snapshot()),
            gateway: service.gateway_snapshot(),
        },
        None => TradingSnapshot {
            running: false,
            mode: "paper".into(),
            account_name: None,
            live: None,
            gateway: None,
        },
    }
}

/// 轻量会话轮询：只含运行状态与柜台快照，供前端每秒兜底刷新。
///
/// 重量级 `live` 快照（净值曲线/成交流水/风控告警）由 `trading-snapshot`
/// 事件按 tick/bar 频率推送，轮询不再每秒全量序列化一遍。
#[derive(Debug, Serialize, ts_rs::TS)]
pub(crate) struct TradingPoll {
    running: bool,
    #[ts(type = "\"paper\" | \"ctp\"")]
    mode: String,
    account_name: Option<String>,
    gateway: Option<TdSnapshot>,
}

#[tauri::command]
pub(crate) fn trading_poll(state: State<'_, AppState>) -> TradingPoll {
    let guard = match state.trading.lock() {
        Ok(g) => g,
        Err(_) => {
            return TradingPoll {
                running: false,
                mode: "paper".into(),
                account_name: None,
                gateway: None,
            }
        }
    };
    match guard.as_ref() {
        Some(service) => TradingPoll {
            running: true,
            mode: service.mode().as_str().into(),
            account_name: service.account_name().map(str::to_string),
            gateway: service.gateway_snapshot(),
        },
        None => TradingPoll {
            running: false,
            mode: "paper".into(),
            account_name: None,
            gateway: None,
        },
    }
}
