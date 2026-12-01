//! 事件驱动回测引擎（逐 bar）。
//!
//! 单根 bar 的处理顺序固定为：
//! 1. 交易日切换（今仓→昨仓、风控计数复位）；
//! 2. 撮合上一根 bar 留下的挂单（成交/继续挂/撤单）；
//! 3. 按收盘价盯市；
//! 4. 策略 on_bar（只能看到已闭合 bar 与最新权益）；
//! 5. 收集策略订单 → 事前风控 → 入挂单队列；
//! 6. 记录权益点。

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use chrono::{NaiveDate, NaiveDateTime};
use yixin_core::{
    Bar, Direction, InstrumentId, InstrumentSpec, Money, Offset, Order, OrderId, OrderRequest,
    OrderStatus, OrderUpdate, Price, Side, SpecSource, Tick, Trade,
};
use yixin_risk::{RiskContext, RiskEngine};
use yixin_strategy::{OrderView, Strategy, StrategyCtx};

use crate::account_book::AccountBook;
use crate::config::{
    BacktestConfig, BacktestResult, DailyEquity, EquityPoint, LogEntry, Progress, RiskRejectRecord,
};
use crate::errors::{EngineError, Result};
use crate::matcher::{self, MatchOutcome, PendingOrder};
use crate::metrics::Metrics;

pub struct BacktestEngine {
    config: BacktestConfig,
    specs: Arc<dyn SpecSource>,
    strategy: Box<dyn Strategy>,
    ctx: StrategyCtx,
    book: AccountBook,
    risk: Option<RiskEngine>,
    pending: Vec<PendingOrder>,
    orders: HashMap<OrderId, Order>,
    trades: Vec<Trade>,
    equity: Vec<EquityPoint>,
    logs: Vec<LogEntry>,
    risk_rejects: Vec<RiskRejectRecord>,
    last_prices: HashMap<InstrumentId, Price>,
    next_order_id: OrderId,
    trade_seq: u64,
}

/// tick 合成 bar 的累加器：同一合约同一时间桶内逐 tick 聚合 OHLCV。
struct BarAcc {
    instrument: InstrumentId,
    /// 时间桶编号（`dt 秒 ÷ bar_seconds` 向下取整）。
    bucket: i64,
    trading_day: NaiveDate,
    open: Price,
    high: Price,
    low: Price,
    close: Price,
    volume: i64,
    open_interest: i64,
    /// 桶内最后一个 tick 的时间，作为合成 bar 的 dt。
    last_dt: NaiveDateTime,
}

impl BacktestEngine {
    pub fn new(
        config: BacktestConfig,
        specs: Arc<dyn SpecSource>,
        strategy: Box<dyn Strategy>,
    ) -> Self {
        let initial = config.initial_balance;
        let risk = config.risk.clone().map(RiskEngine::new);
        let margin_discount = config.margin_discount;
        let ctx = StrategyCtx::with_specs(specs.clone());
        let mut book = AccountBook::new(initial);
        book.set_margin_discount(margin_discount);
        BacktestEngine {
            config,
            specs,
            strategy,
            ctx,
            book,
            risk,
            pending: Vec::new(),
            orders: HashMap::new(),
            trades: Vec::new(),
            equity: Vec::new(),
            logs: Vec::new(),
            risk_rejects: Vec::new(),
            last_prices: HashMap::new(),
            next_order_id: 1,
            trade_seq: 0,
        }
    }

    pub fn book(&self) -> &AccountBook {
        &self.book
    }

    /// 执行回测。`progress` 每约 1% 回调一次；回调返回 `false` 时中止并返回
    /// [`EngineError::Cancelled`]。
    pub fn run(
        mut self,
        bars: &[Bar],
        mut progress: Option<&mut dyn FnMut(Progress) -> bool>,
    ) -> Result<BacktestResult> {
        if bars.is_empty() {
            return Err(EngineError::BadData("没有可回测的 bar".into()));
        }
        for w in bars.windows(2) {
            if w[1].dt < w[0].dt {
                return Err(EngineError::BadData(format!(
                    "时间乱序: {} 之后出现 {}",
                    w[0].dt, w[1].dt
                )));
            }
        }
        let first_dt = bars[0].dt;
        let first_day = bars[0].trading_day;

        self.log("INFO", first_dt, "回测开始");
        self.ctx.set_params(self.strategy.params());
        self.strategy.on_init(&mut self.ctx)?;
        let init_orders = self.ctx.drain_orders();
        let init_ts = first_dt - chrono::Duration::seconds(1);
        for req in init_orders {
            self.enqueue(req, init_ts, first_day);
        }
        self.flush_strategy_logs();

        let total = bars.len();
        let step = (total / 100).max(1);
        let mut last_day: Option<chrono::NaiveDate> = None;

        for (i, bar) in bars.iter().enumerate() {
            self.book.set_day(bar.trading_day);
            if let Some(risk) = self.risk.as_mut() {
                risk.roll_day(bar.trading_day);
            }
            // 进入新交易日：对已过期期权按内在价值现金结算。
            if last_day != Some(bar.trading_day) {
                last_day = Some(bar.trading_day);
                let specs = self.specs.clone();
                let settled = self.book.expire_options(
                    bar.trading_day,
                    bar.dt,
                    &self.last_prices,
                    specs.as_ref(),
                    &mut self.trade_seq,
                );
                if !settled.is_empty() {
                    self.log(
                        "INFO",
                        bar.dt,
                        &format!("期权到期结算 {} 笔", settled.len()),
                    );
                    self.trades.extend(settled);
                }
            }
            self.last_prices.insert(bar.instrument.clone(), bar.close);

            self.match_pending(bar);
            self.mark();
            if let Some(risk) = self.risk.as_mut() {
                risk.update_day_pnl(bar.trading_day, self.book.day_pnl());
            }

            self.ctx
                .begin_bar(bar, &self.book.positions(), self.book.account());
            self.sync_strategy_orders();
            self.strategy.on_bar(&mut self.ctx, bar)?;
            self.flush_strategy_logs();
            self.apply_strategy_cancels(bar.dt);

            let requests = self.ctx.drain_orders();
            for req in requests {
                self.enqueue(req, bar.dt, bar.trading_day);
            }

            let a = self.book.account();
            self.equity.push(EquityPoint {
                dt: bar.dt,
                trading_day: bar.trading_day,
                equity: a.equity.yuan(),
                balance: a.balance.yuan(),
                unrealized: a.unrealized_pnl.yuan(),
                margin: a.margin.yuan(),
                available: a.available.yuan(),
            });

            if i % step == 0 || i + 1 == total {
                if let Some(cb) = progress.as_deref_mut() {
                    let keep_going = cb(Progress {
                        processed: i + 1,
                        total,
                        current: Some(bar.dt),
                    });
                    if !keep_going {
                        return Err(EngineError::Cancelled);
                    }
                }
            }
        }

        if self.config.close_positions_at_end {
            if let Some(last) = bars.last() {
                self.liquidate(last.dt, last.trading_day);
            }
        }
        self.mark();
        self.strategy.on_stop(&mut self.ctx)?;
        self.flush_strategy_logs();
        self.ctx.take_logs();

        let last_dt = bars.last().map(|b| b.dt).unwrap_or(first_dt);
        let a = self.book.account();
        self.equity.push(EquityPoint {
            dt: last_dt,
            trading_day: bars.last().map(|b| b.trading_day).unwrap_or(first_day),
            equity: a.equity.yuan(),
            balance: a.balance.yuan(),
            unrealized: a.unrealized_pnl.yuan(),
            margin: a.margin.yuan(),
            available: a.available.yuan(),
        });

        let daily = build_daily(&self.equity, &self.trades, self.config.initial_balance);
        let confidence = crate::stats::default_bootstrap_ci(&daily);
        let monte_carlo = self.config.monte_carlo.map(|cfg| {
            crate::monte_carlo::run_monte_carlo(&self.trades, self.config.initial_balance, cfg)
        });
        let metrics = Metrics::compute(
            self.config.initial_balance,
            &self.equity,
            &daily,
            &self.trades,
            self.book.commission(),
            self.book.slippage(),
            self.book.turnover(),
        );

        self.log(
            "INFO",
            last_dt,
            format!("回测结束，成交 {} 笔", self.trades.len()),
        );
        let mut orders: Vec<Order> = self.orders.into_values().collect();
        orders.sort_by_key(|o| o.id);

        Ok(BacktestResult {
            metrics,
            equity: self.equity,
            daily,
            trades: self.trades,
            orders,
            logs: self.logs,
            risk_rejects: self.risk_rejects,
            final_account: self.book.account(),
            bars_processed: bars.len(),
            confidence,
            monte_carlo,
        })
    }

    /// tick 级回测：逐 tick 驱动撮合与策略 on_tick，在 bar 边界合成 bar 驱动 on_bar。
    ///
    /// `bar_seconds` 为合成 bar 宽度（秒）：60 = 1 分钟线，86400 = 日线。
    /// 事件顺序与 bar 级对齐，保证同一策略在两种粒度下行为一致：
    /// 1. bar 边界 → 合成上一段 bar，驱动 on_bar（策略只能看到已闭合 bar）；
    /// 2. 交易日切换（今仓→昨仓、风控计数复位、期权到期结算）；
    /// 3. 以最新价撮合在途单（本 tick 产生的订单下一 tick 才能成交，无未来函数）；
    /// 4. 按最新价盯市；
    /// 5. 策略 on_tick；
    /// 6. 收集订单 → 事前风控 → 入挂单队列。
    ///
    /// 权益点只在合成 bar 闭合时记录：逐 tick 记录会把统计口径淹没在噪声里。
    /// `ticks` 必须按时间非降序（不同合约的 tick 允许交错）。
    pub fn run_ticks(
        mut self,
        ticks: &[Tick],
        bar_seconds: i64,
        mut progress: Option<&mut dyn FnMut(Progress) -> bool>,
    ) -> Result<BacktestResult> {
        if ticks.is_empty() {
            return Err(EngineError::BadData("没有可回测的 tick".into()));
        }
        if bar_seconds <= 0 {
            return Err(EngineError::BadData(format!(
                "合成 bar 宽度非法: {bar_seconds} 秒"
            )));
        }
        for w in ticks.windows(2) {
            if w[1].dt < w[0].dt {
                return Err(EngineError::BadData(format!(
                    "tick 时间乱序: {} 之后出现 {}",
                    w[0].dt, w[1].dt
                )));
            }
        }
        let first = &ticks[0];
        self.log("INFO", first.dt, "tick 回测开始");
        self.ctx.set_params(self.strategy.params());
        self.strategy.on_init(&mut self.ctx)?;
        // init 阶段的订单挂到首 tick 之前，首个 tick 即可参与撮合。
        let init_ts = first.dt - chrono::Duration::seconds(1);
        for req in self.ctx.drain_orders() {
            self.enqueue(req, init_ts, first.trading_day);
        }
        self.flush_strategy_logs();

        let mut accs: HashMap<InstrumentId, BarAcc> = HashMap::new();
        // 上一 tick 的成交量：CTP 的 volume 为当日累计口径，用差值还原增量。
        let mut prev_volumes: HashMap<InstrumentId, i64> = HashMap::new();
        let mut last_day: Option<NaiveDate> = None;
        let total = ticks.len();
        let step = (total / 100).max(1);

        for (i, tick) in ticks.iter().enumerate() {
            let bucket = tick.dt.timestamp().div_euclid(bar_seconds);
            // bar 边界：先合成上一段 bar 并驱动 on_bar（持仓沿用当前状态）。
            if let Some(acc) = accs.get(&tick.instrument) {
                if acc.bucket != bucket {
                    let finished = accs.remove(&tick.instrument).expect("checked above");
                    self.finalize_tick_bar(finished)?;
                }
            }
            // 交易日切换
            if last_day != Some(tick.trading_day) {
                last_day = Some(tick.trading_day);
                self.book.set_day(tick.trading_day);
                if let Some(risk) = self.risk.as_mut() {
                    risk.roll_day(tick.trading_day);
                }
                let specs = self.specs.clone();
                let settled = self.book.expire_options(
                    tick.trading_day,
                    tick.dt,
                    &self.last_prices,
                    specs.as_ref(),
                    &mut self.trade_seq,
                );
                if !settled.is_empty() {
                    self.log(
                        "INFO",
                        tick.dt,
                        format!("期权到期结算 {} 笔", settled.len()),
                    );
                    self.trades.extend(settled);
                }
            }
            // tick 成交增量：CTP 的 volume 为当日累计；数据本身非累计口径
            // （增量会变负）时退回直接用 tick.volume。
            let tick_volume = match prev_volumes.get(&tick.instrument) {
                Some(prev) if tick.volume >= *prev => tick.volume - prev,
                _ => tick.volume,
            };
            prev_volumes.insert(tick.instrument.clone(), tick.volume);

            // 累加合成 bar（bucket 变化时上面的 finalize 已把旧段移除，
            // 这里 entry 一定是「新建本段」或「继续本段」二选一）。
            let acc = accs.entry(tick.instrument.clone()).or_insert(BarAcc {
                instrument: tick.instrument.clone(),
                bucket,
                trading_day: tick.trading_day,
                open: tick.last,
                high: tick.last,
                low: tick.last,
                close: tick.last,
                volume: 0,
                open_interest: tick.open_interest,
                last_dt: tick.dt,
            });
            if tick.last.ticks() > acc.high.ticks() {
                acc.high = tick.last;
            }
            if tick.last.ticks() < acc.low.ticks() {
                acc.low = tick.last;
            }
            acc.close = tick.last;
            acc.volume += tick_volume;
            acc.open_interest = tick.open_interest;
            acc.last_dt = tick.dt;

            self.last_prices.insert(tick.instrument.clone(), tick.last);

            // 以最新价撮合本合约在途单
            self.match_pending_tick(tick, tick_volume);
            self.mark();
            if let Some(risk) = self.risk.as_mut() {
                risk.update_day_pnl(tick.trading_day, self.book.day_pnl());
            }

            // 策略 on_tick
            self.ctx
                .begin_tick(tick, &self.book.positions(), self.book.account());
            self.sync_strategy_orders();
            self.strategy.on_tick(&mut self.ctx, tick)?;
            self.flush_strategy_logs();
            self.apply_strategy_cancels(tick.dt);
            for req in self.ctx.drain_orders() {
                self.enqueue(req, tick.dt, tick.trading_day);
            }

            if i % step == 0 || i + 1 == total {
                if let Some(cb) = progress.as_deref_mut() {
                    let keep_going = cb(Progress {
                        processed: i + 1,
                        total,
                        current: Some(tick.dt),
                    });
                    if !keep_going {
                        return Err(EngineError::Cancelled);
                    }
                }
            }
        }

        // 收尾：把未闭合的最后一段 bar 也合成出来，保证 on_bar 序列完整。
        let remaining: Vec<BarAcc> = accs.into_values().collect();
        for acc in remaining {
            self.finalize_tick_bar(acc)?;
        }

        if self.config.close_positions_at_end {
            if let Some(last) = ticks.last() {
                self.liquidate(last.dt, last.trading_day);
            }
        }
        self.mark();
        self.strategy.on_stop(&mut self.ctx)?;
        self.flush_strategy_logs();
        self.ctx.take_logs();

        let last_dt = ticks.last().map(|t| t.dt).unwrap_or(first.dt);
        let a = self.book.account();
        self.equity.push(EquityPoint {
            dt: last_dt,
            trading_day: ticks
                .last()
                .map(|t| t.trading_day)
                .unwrap_or(first.trading_day),
            equity: a.equity.yuan(),
            balance: a.balance.yuan(),
            unrealized: a.unrealized_pnl.yuan(),
            margin: a.margin.yuan(),
            available: a.available.yuan(),
        });

        let daily = build_daily(&self.equity, &self.trades, self.config.initial_balance);
        let confidence = crate::stats::default_bootstrap_ci(&daily);
        let monte_carlo = self.config.monte_carlo.map(|cfg| {
            crate::monte_carlo::run_monte_carlo(&self.trades, self.config.initial_balance, cfg)
        });
        let metrics = Metrics::compute(
            self.config.initial_balance,
            &self.equity,
            &daily,
            &self.trades,
            self.book.commission(),
            self.book.slippage(),
            self.book.turnover(),
        );

        self.log(
            "INFO",
            last_dt,
            format!("tick 回测结束，成交 {} 笔", self.trades.len()),
        );
        let mut orders: Vec<Order> = self.orders.into_values().collect();
        orders.sort_by_key(|o| o.id);

        Ok(BacktestResult {
            metrics,
            equity: self.equity,
            daily,
            trades: self.trades,
            orders,
            logs: self.logs,
            risk_rejects: self.risk_rejects,
            final_account: self.book.account(),
            bars_processed: ticks.len(),
            confidence,
            monte_carlo,
        })
    }
}

/// 冰山单本批次可见手数：无 `display_qty` 时为全部剩余；有则取较小值。
fn visible_qty(req: &OrderRequest, remaining: i64) -> i64 {
    match req.display_qty {
        Some(d) if d > 0 => remaining.min(d as i64),
        _ => remaining,
    }
}

/// 按交易日汇总权益、盈亏、手续费与成交笔数。
fn build_daily(equity: &[EquityPoint], trades: &[Trade], initial: Money) -> Vec<DailyEquity> {
    let mut last_equity: BTreeMap<NaiveDate, f64> = BTreeMap::new();
    for p in equity {
        last_equity.insert(p.trading_day, p.equity);
    }
    let mut commission: HashMap<NaiveDate, Money> = HashMap::new();
    let mut counts: HashMap<NaiveDate, usize> = HashMap::new();
    for t in trades {
        *commission.entry(t.trading_day).or_insert(Money::ZERO) += t.commission;
        *counts.entry(t.trading_day).or_insert(0) += 1;
    }
    let mut out = Vec::with_capacity(last_equity.len());
    let mut prev = initial.yuan();
    for (day, eq) in last_equity {
        out.push(DailyEquity {
            trading_day: day,
            equity: eq,
            pnl: eq - prev,
            commission: commission.get(&day).map(|m| m.yuan()).unwrap_or(0.0),
            trades: *counts.get(&day).unwrap_or(&0),
        });
        prev = eq;
    }
    out
}

mod matching;
mod orders;
mod reporting;

#[cfg(test)]
mod tests {
    use super::*;
    use yixin_core::CommissionRate;

    fn spec() -> InstrumentSpec {
        InstrumentSpec {
            id: "SHFE.rb".parse().unwrap(),
            name: "螺纹钢".into(),
            tick_size: 1.0,
            multiplier: 10,
            margin_rate: 0.10,
            commission_open: CommissionRate::Ratio(0.0001),
            commission_close: CommissionRate::Ratio(0.0001),
            commission_close_today: Some(CommissionRate::Ratio(0.0003)),
            session: vec![],
            price_limit_pct: 0.07,
            option: None,
        }
    }

    fn bar(day: u32, hour: u32, minute: u32, o: i64, h: i64, l: i64, c: i64) -> Bar {
        let d = NaiveDate::from_ymd_opt(2026, 11, day).unwrap();
        Bar::new(
            "SHFE.rb".parse().unwrap(),
            d,
            d.and_hms_opt(hour, minute, 0).unwrap(),
            Price(o),
            Price(h),
            Price(l),
            Price(c),
            100,
            1000,
        )
    }

    struct TwiceStrategy {
        i: usize,
        opened: bool,
    }

    impl Strategy for TwiceStrategy {
        fn name(&self) -> &str {
            "twice"
        }
        fn on_init(&mut self, ctx: &mut StrategyCtx) -> yixin_strategy::Result<()> {
            ctx.subscribe("SHFE.rb".parse().unwrap());
            Ok(())
        }
        fn on_bar(&mut self, ctx: &mut StrategyCtx, _bar: &Bar) -> yixin_strategy::Result<()> {
            let id: InstrumentId = "SHFE.rb".parse().unwrap();
            if self.i == 1 {
                ctx.buy(&id, 1, yixin_core::OrderType::Market, None);
                self.opened = true;
            } else if self.i == 2 && self.opened {
                ctx.close_long(&id, 1, yixin_core::OrderType::Market, None);
            }
            self.i += 1;
            Ok(())
        }
    }

    fn config(slippage: i64) -> BacktestConfig {
        BacktestConfig {
            slippage_ticks: slippage,
            ..BacktestConfig::default()
        }
    }

    fn bars() -> Vec<Bar> {
        vec![
            bar(13, 9, 1, 3000, 3005, 2995, 3000),
            bar(13, 9, 2, 3000, 3005, 2995, 3000),
            bar(13, 9, 3, 3010, 3020, 3005, 3015),
            bar(13, 9, 4, 3030, 3035, 3025, 3030),
        ]
    }

    fn run_with(strategy: Box<dyn Strategy>, slippage: i64) -> BacktestResult {
        let specs = Arc::new(crate::SimpleSpecs::new(vec![spec()]));
        let engine = BacktestEngine::new(config(slippage), specs, strategy);
        engine.run(&bars(), None).unwrap()
    }

    #[test]
    fn signal_on_close_fills_next_open_without_lookahead() {
        let r = run_with(
            Box::new(TwiceStrategy {
                i: 0,
                opened: false,
            }),
            0,
        );
        assert_eq!(r.trades.len(), 2);
        // 买入信号出现在 09:02，成交必须在 09:03 开盘
        assert_eq!(r.trades[0].ts, bars()[2].dt);
        assert_eq!(r.trades[0].price, Price(3010));
        // 平仓信号出现在 09:03，成交在 09:04 开盘
        assert_eq!(r.trades[1].ts, bars()[3].dt);
        assert_eq!(r.trades[1].price, Price(3030));
    }

    #[test]
    fn partial_fill_respects_participation_and_keeps_remainder() {
        // 每根 bar 成交量 100，参与率 0.1 → 每根最多成交 10 手；
        // 一次买 50 手要 5 根 bar 才能全成，剩余手数必须留在队列里。
        struct Once(usize);
        impl Strategy for Once {
            fn name(&self) -> &str {
                "once"
            }
            fn on_init(&mut self, ctx: &mut StrategyCtx) -> yixin_strategy::Result<()> {
                ctx.subscribe("SHFE.rb".parse().unwrap());
                Ok(())
            }
            fn on_bar(&mut self, ctx: &mut StrategyCtx, _bar: &Bar) -> yixin_strategy::Result<()> {
                if self.0 == 1 {
                    let id: InstrumentId = "SHFE.rb".parse().unwrap();
                    ctx.buy(&id, 50, yixin_core::OrderType::Market, None);
                }
                self.0 += 1;
                Ok(())
            }
        }

        let bars: Vec<Bar> = (0..8)
            .map(|i| bar(13, 9, 1 + i, 3000, 3005, 2995, 3000))
            .collect();
        let cfg = BacktestConfig {
            slippage_ticks: 0,
            max_fill_participation: 0.1,
            close_positions_at_end: false,
            ..BacktestConfig::default()
        };
        let engine = BacktestEngine::new(
            cfg,
            Arc::new(crate::SimpleSpecs::new(vec![spec()])),
            Box::new(Once(0)),
        );
        let r = engine.run(&bars, None).unwrap();

        assert_eq!(r.trades.len(), 5, "每根 10 手，5 根成交完");
        let filled: i64 = r.trades.iter().map(|t| t.qty).sum();
        assert_eq!(filled, 50);
        let order = r
            .orders
            .iter()
            .find(|o| o.request.offset == Offset::Open)
            .expect("应有开仓委托");
        assert_eq!(order.status, OrderStatus::Filled);
        assert_eq!(order.filled_qty, 50);
    }

    #[test]
    fn iceberg_limit_fills_in_display_batches() {
        // 冰山限价买 10 手、每次只暴露 3 手：每根 bar 成交一批，
        // 4 根后合计 10 手（3+3+3+1），对外始终是同一张委托。
        struct Iceberg {
            i: usize,
        }
        impl Strategy for Iceberg {
            fn name(&self) -> &str {
                "iceberg"
            }
            fn on_init(&mut self, ctx: &mut StrategyCtx) -> yixin_strategy::Result<()> {
                ctx.subscribe("SHFE.rb".parse().unwrap());
                Ok(())
            }
            fn on_bar(&mut self, ctx: &mut StrategyCtx, _bar: &Bar) -> yixin_strategy::Result<()> {
                if self.i == 1 {
                    let id: InstrumentId = "SHFE.rb".parse().unwrap();
                    ctx.limit_iceberg(&id, Direction::Buy, Offset::Open, 10, Price(3005), 3);
                }
                self.i += 1;
                Ok(())
            }
        }
        let bars: Vec<Bar> = (0..7)
            .map(|i| bar(13, 9, 1 + i, 3000, 3005, 2995, 3000))
            .collect();
        let cfg = BacktestConfig {
            slippage_ticks: 0,
            close_positions_at_end: false,
            ..BacktestConfig::default()
        };
        let engine = BacktestEngine::new(
            cfg,
            Arc::new(crate::SimpleSpecs::new(vec![spec()])),
            Box::new(Iceberg { i: 0 }),
        );
        let r = engine.run(&bars, None).unwrap();
        let qtys: Vec<i64> = r.trades.iter().map(|t| t.qty).collect();
        assert_eq!(qtys, vec![3, 3, 3, 1], "每批暴露 3 手，最后一批 1 手");
        let order = r
            .orders
            .iter()
            .find(|o| o.request.offset == Offset::Open)
            .unwrap();
        assert_eq!(order.status, OrderStatus::Filled);
        assert_eq!(order.filled_qty, 10);
        assert_eq!(order.request.display_qty, Some(3));
    }

    #[test]
    fn iceberg_partial_batch_then_gtd_cancel() {
        // 冰山单只成交一批后到期：整张委托被撤，已成交部分保留。
        struct IcebergGtd {
            i: usize,
        }
        impl Strategy for IcebergGtd {
            fn name(&self) -> &str {
                "iceberg-gtd"
            }
            fn on_init(&mut self, ctx: &mut StrategyCtx) -> yixin_strategy::Result<()> {
                ctx.subscribe("SHFE.rb".parse().unwrap());
                Ok(())
            }
            fn on_bar(&mut self, ctx: &mut StrategyCtx, _bar: &Bar) -> yixin_strategy::Result<()> {
                if self.i == 1 {
                    let id: InstrumentId = "SHFE.rb".parse().unwrap();
                    let expire = NaiveDate::from_ymd_opt(2026, 11, 13)
                        .unwrap()
                        .and_hms_opt(9, 4, 0)
                        .unwrap();
                    ctx.submit(
                        OrderRequest::limit(id, Direction::Buy, Offset::Open, Price(3005), 10)
                            .with_display_qty(3)
                            .with_valid_until(expire),
                    );
                }
                self.i += 1;
                Ok(())
            }
        }
        let bars: Vec<Bar> = (0..6)
            .map(|i| bar(13, 9, 1 + i, 3000, 3005, 2995, 3000))
            .collect();
        let cfg = BacktestConfig {
            slippage_ticks: 0,
            close_positions_at_end: false,
            ..BacktestConfig::default()
        };
        let engine = BacktestEngine::new(
            cfg,
            Arc::new(crate::SimpleSpecs::new(vec![spec()])),
            Box::new(IcebergGtd { i: 0 }),
        );
        let r = engine.run(&bars, None).unwrap();
        // bar2 成交第一批 3 手；bar3（09:04）时 GTD 到期，剩余撤销。
        let filled: i64 = r.trades.iter().map(|t| t.qty).sum();
        assert_eq!(filled, 3, "到期前只成交了一批");
        let order = r
            .orders
            .iter()
            .find(|o| o.request.offset == Offset::Open)
            .unwrap();
        assert_eq!(order.status, OrderStatus::Canceled);
        assert!(
            r.logs.iter().any(|l| l.message.contains("GTD 到期撤销")),
            "应记录 GTD 到期撤销"
        );
    }

    #[test]
    fn costs_and_pnl_match_hand_calculation() {
        let r = run_with(
            Box::new(TwiceStrategy {
                i: 0,
                opened: false,
            }),
            0,
        );
        // 逐笔盈亏：买 3010 卖 3030 → 20 tick * 10 = 200 元
        assert_eq!(r.trades[1].realized_pnl, Money::from_yuan(200.0));
        // 手续费：开 30100*0.0001=3.01；平今 30300*0.0003=9.09；合计 12.10
        assert_eq!(r.metrics.commission_total, 12.10);
        assert_eq!(r.final_account.commission, Money::from_yuan(12.10));
        assert!((r.metrics.final_equity - 1_000_187.90).abs() < 0.001);
        assert_eq!(r.metrics.trade_count, 1);
        assert_eq!(r.metrics.win_count, 1);
        assert_eq!(r.metrics.win_rate_pct, 100.0);
    }

    #[test]
    fn slippage_is_deducted_from_equity() {
        let r = run_with(
            Box::new(TwiceStrategy {
                i: 0,
                opened: false,
            }),
            1,
        );
        // 买卖各滑 1 tick：2 tick * 10 元 = 20 元
        assert_eq!(r.metrics.slippage_total, 20.0);
        assert!((r.metrics.final_equity - 1_000_167.90).abs() < 0.001);
    }

    #[test]
    fn over_close_is_rejected_at_enqueue() {
        struct OverCloser {
            n: usize,
        }
        impl Strategy for OverCloser {
            fn name(&self) -> &str {
                "over"
            }
            fn on_init(&mut self, _ctx: &mut StrategyCtx) -> yixin_strategy::Result<()> {
                Ok(())
            }
            fn on_bar(&mut self, ctx: &mut StrategyCtx, _bar: &Bar) -> yixin_strategy::Result<()> {
                let id: InstrumentId = "SHFE.rb".parse().unwrap();
                if self.n == 0 {
                    ctx.close_long(&id, 1, yixin_core::OrderType::Market, None);
                }
                self.n += 1;
                Ok(())
            }
        }
        let r = run_with(Box::new(OverCloser { n: 0 }), 0);
        assert!(r.trades.is_empty());
        assert!(!r.risk_rejects.is_empty());
    }

    /* ------------------------- tick 级回测 ------------------------- */

    fn tick(day: u32, sec: i64, last: i64, cum_volume: i64) -> Tick {
        let d = NaiveDate::from_ymd_opt(2026, 11, day).unwrap();
        let dt = d.and_hms_opt(0, 0, 0).unwrap() + chrono::Duration::seconds(9 * 3600 + sec);
        Tick {
            instrument: "SHFE.rb".parse().unwrap(),
            trading_day: d,
            dt,
            last: Price(last),
            open: Price(3000),
            high: Price(last.max(3000)),
            low: Price(last.min(3000)),
            pre_close: Price(3000),
            volume: cum_volume,
            open_interest: 1000,
            bid1: None,
            ask1: None,
            limit_up: None,
            limit_down: None,
            bids: vec![],
            asks: vec![],
        }
    }

    #[test]
    fn tick_backtest_fills_at_tick_price_and_synthesizes_bars() {
        // 60 秒一根合成 bar：09:01:00-09:01:59 / 09:02:00-59 / 09:03:00-59，共 3 根。
        let ticks = vec![
            tick(13, 60, 3000, 100),
            tick(13, 119, 3002, 140),
            tick(13, 120, 3005, 200),
            tick(13, 179, 3008, 240),
            tick(13, 180, 3010, 300),
            tick(13, 239, 3012, 340),
        ];
        // on_tick 第 3 根（09:02:00）发出的市价单，最早在下一根 tick（09:02:59）
        // 以最新价 ± 滑点成交 —— 与 bar 级「信号在收盘、成交在下一根」同一无未来函数口径。
        struct TickStrategy {
            tick_count: usize,
            bars: Vec<(i64, i64, i64, i64)>, // (high, low, close, volume)
        }
        impl Strategy for TickStrategy {
            fn name(&self) -> &str {
                "tick"
            }
            fn on_init(&mut self, ctx: &mut StrategyCtx) -> yixin_strategy::Result<()> {
                ctx.subscribe("SHFE.rb".parse().unwrap());
                Ok(())
            }
            fn on_tick(
                &mut self,
                ctx: &mut StrategyCtx,
                _tick: &Tick,
            ) -> yixin_strategy::Result<()> {
                self.tick_count += 1;
                if self.tick_count == 3 {
                    let id: InstrumentId = "SHFE.rb".parse().unwrap();
                    ctx.buy(&id, 1, yixin_core::OrderType::Market, None);
                }
                Ok(())
            }
            fn on_bar(&mut self, _ctx: &mut StrategyCtx, bar: &Bar) -> yixin_strategy::Result<()> {
                self.bars.push((
                    bar.high.ticks(),
                    bar.low.ticks(),
                    bar.close.ticks(),
                    bar.volume,
                ));
                Ok(())
            }
        }
        let specs = Arc::new(crate::SimpleSpecs::new(vec![spec()]));
        let engine = BacktestEngine::new(
            config(1),
            specs,
            Box::new(TickStrategy {
                tick_count: 0,
                bars: Vec::new(),
            }),
        );
        let r = engine.run_ticks(&ticks, 60, None).unwrap();

        assert_eq!(r.bars_processed, ticks.len());
        assert!(!r.logs.is_empty(), "应有回测日志");
        // 市价单在 09:02:59 的 tick 上按 3008+1 滑点成交。
        let open_trade = &r.trades[0];
        assert_eq!(open_trade.price, Price(3009));
        assert_eq!(open_trade.ts, ticks[3].dt);
    }

    #[test]
    fn tick_backtest_synthesizes_bars_and_equity_points() {
        let ticks = vec![
            tick(13, 60, 3000, 100),
            tick(13, 119, 3002, 140),
            tick(13, 120, 3005, 200),
            tick(13, 179, 3008, 240),
            tick(13, 180, 3010, 300),
            tick(13, 239, 3012, 340),
        ];
        // 通过共享捕获器验证合成 bar 的 OHLCV。
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        struct BarRecorder {
            bars: std::sync::Arc<std::sync::Mutex<Vec<(i64, i64, i64, i64)>>>,
            tick_count: usize,
        }
        impl Strategy for BarRecorder {
            fn name(&self) -> &str {
                "bar-recorder"
            }
            fn on_init(&mut self, ctx: &mut StrategyCtx) -> yixin_strategy::Result<()> {
                ctx.subscribe("SHFE.rb".parse().unwrap());
                Ok(())
            }
            fn on_tick(
                &mut self,
                ctx: &mut StrategyCtx,
                _tick: &Tick,
            ) -> yixin_strategy::Result<()> {
                // 第三根 tick 开 1 手市价买，为收盘强平产生持仓。
                self.tick_count += 1;
                if self.tick_count == 3 {
                    let id: InstrumentId = "SHFE.rb".parse().unwrap();
                    ctx.buy(&id, 1, yixin_core::OrderType::Market, None);
                }
                Ok(())
            }
            fn on_bar(&mut self, _ctx: &mut StrategyCtx, bar: &Bar) -> yixin_strategy::Result<()> {
                self.bars.lock().unwrap().push((
                    bar.high.ticks(),
                    bar.low.ticks(),
                    bar.close.ticks(),
                    bar.volume,
                ));
                Ok(())
            }
        }
        let specs = Arc::new(crate::SimpleSpecs::new(vec![spec()]));
        let engine = BacktestEngine::new(
            config(0),
            specs,
            Box::new(BarRecorder {
                bars: seen.clone(),
                tick_count: 0,
            }),
        );
        let r = engine.run_ticks(&ticks, 60, None).unwrap();

        // 3 根合成 bar：每根闭合记录一个权益点 + 收尾一个最终点。
        assert_eq!(r.equity.len(), 4, "3 根 bar + 最终点");
        let bars = seen.lock().unwrap().clone();
        assert_eq!(bars.len(), 3);
        // 首根含开盘前的全部累计成交量（100+40），其余按差值累加。
        assert_eq!(bars[0], (3002, 3000, 3002, 140));
        assert_eq!(bars[1], (3008, 3005, 3008, 100));
        assert_eq!(bars[2], (3012, 3010, 3012, 100));
        // close_positions_at_end 默认开启：买入持仓被收盘强平。
        assert_eq!(r.trades.len(), 2, "开仓 1 笔 + 收盘强平 1 笔");
    }

    #[test]
    fn empty_bars_is_error() {
        let specs = Arc::new(crate::SimpleSpecs::new(vec![spec()]));
        let engine = BacktestEngine::new(
            config(0),
            specs,
            Box::new(TwiceStrategy {
                i: 0,
                opened: false,
            }),
        );
        assert!(matches!(
            engine.run(&[], None),
            Err(EngineError::BadData(_))
        ));
    }

    #[test]
    fn unsorted_bars_are_rejected() {
        let mut b = bars();
        b.swap(0, 2);
        let specs = Arc::new(crate::SimpleSpecs::new(vec![spec()]));
        let engine = BacktestEngine::new(
            config(0),
            specs,
            Box::new(TwiceStrategy {
                i: 0,
                opened: false,
            }),
        );
        assert!(matches!(engine.run(&b, None), Err(EngineError::BadData(_))));
    }

    #[test]
    fn progress_callback_monotonic() {
        let specs = Arc::new(crate::SimpleSpecs::new(vec![spec()]));
        let engine = BacktestEngine::new(
            config(0),
            specs,
            Box::new(TwiceStrategy {
                i: 0,
                opened: false,
            }),
        );
        let mut seen = Vec::new();
        let mut cb = |p: Progress| {
            seen.push(p.processed);
            true
        };
        let _ = engine.run(&bars(), Some(&mut cb)).unwrap();
        assert_eq!(seen.last().copied(), Some(bars().len()));
        assert!(seen.windows(2).all(|w| w[0] <= w[1]));
    }

    fn spec_au() -> InstrumentSpec {
        InstrumentSpec {
            id: "SHFE.au".parse().unwrap(),
            name: "黄金".into(),
            tick_size: 1.0,
            multiplier: 100,
            margin_rate: 0.10,
            commission_open: CommissionRate::Ratio(0.0001),
            commission_close: CommissionRate::Ratio(0.0001),
            commission_close_today: None,
            session: vec![],
            price_limit_pct: 0.07,
            option: None,
        }
    }

    fn bar_au(day: u32, hour: u32, minute: u32, o: i64, h: i64, l: i64, c: i64) -> Bar {
        let d = NaiveDate::from_ymd_opt(2026, 11, day).unwrap();
        Bar::new(
            "SHFE.au".parse().unwrap(),
            d,
            d.and_hms_opt(hour, minute, 0).unwrap(),
            Price(o),
            Price(h),
            Price(l),
            Price(c),
            100,
            1000,
        )
    }

    fn spread_bar(id: &str, minute: u32, close: i64) -> Bar {
        let d = NaiveDate::from_ymd_opt(2026, 11, 13).unwrap();
        let dt = d.and_hms_opt(9, 0, 0).unwrap() + chrono::Duration::minutes(minute as i64);
        Bar::new(
            id.parse().unwrap(),
            d,
            dt,
            Price(close),
            Price(close + 5),
            Price(close - 5),
            Price(close),
            100,
            1000,
        )
    }

    #[test]
    fn spread_strategy_backtests_two_legs() {
        let hc = InstrumentSpec {
            id: "SHFE.hc".parse().unwrap(),
            name: "热卷".into(),
            ..spec()
        };
        let specs = Arc::new(crate::SimpleSpecs::new(vec![spec(), hc]));
        let strategy = yixin_arbitrage::SpreadStrategy::new(yixin_arbitrage::SpreadParams {
            leg_a: "rb".into(),
            leg_b: "hc".into(),
            window: 10,
            entry_z: 2.0,
            exit_z: 0.5,
            lots: 1,
            ..Default::default()
        })
        .unwrap();
        let engine = BacktestEngine::new(config(0), specs, Box::new(strategy));

        // rb - hc 的价差先窄幅波动（0/10），随后跳升到 60 再回落到 5，
        // 依次触发「卖 A 买 B」开仓与「价差回归」平仓。
        let mut bars = Vec::new();
        for i in 0..90u32 {
            let spread = if i < 60 {
                if i % 2 == 0 { 0 } else { 10 }
            } else if i < 70 {
                60
            } else {
                5
            };
            bars.push(spread_bar("SHFE.rb", i, 3000 + spread));
            bars.push(spread_bar("SHFE.hc", i, 3000));
        }

        let r = engine.run(&bars, None).unwrap();
        let legs: std::collections::HashSet<String> =
            r.trades.iter().map(|t| t.instrument.to_string()).collect();
        assert!(r.trades.len() >= 2, "至少开平各触发一次");
        assert_eq!(legs.len(), 2, "两腿都应成交");
        assert!(r.risk_rejects.is_empty(), "合成数据不应触发风控拒单");
    }

    #[test]
    fn spread_ols_strategy_scales_leg_lots() {
        let hc = InstrumentSpec {
            id: "SHFE.hc".parse().unwrap(),
            name: "热卷".into(),
            ..spec()
        };
        let specs = Arc::new(crate::SimpleSpecs::new(vec![spec(), hc]));
        let strategy = yixin_arbitrage::SpreadOlsStrategy::new(yixin_arbitrage::SpreadOlsParams {
            leg_a: "rb".into(),
            leg_b: "hc".into(),
            window: 12, // 12 = 3 个完整 4 周期噪声块，OLS 估计出的 beta 恰为 2.0
            entry_z: 2.0,
            exit_z: 1.5,
            lots: 1,
            max_lots: 10,
            ..Default::default()
        })
        .unwrap();
        let engine = BacktestEngine::new(config(0), specs, Box::new(strategy));

        // A = 2B + e：B 在 3000/3010 交替，残差 e 以 4 根为周期取 0/10/0/-10，
        // 保证协整残差均值 0、样本标准差 ≈7.39（总体口径 7.07）；中段 e 跳到 60
        // 触发开仓，随后回归平仓。
        let noise = |i: u32| match i % 4 {
            1 => 10.0,
            3 => -10.0,
            _ => 0.0,
        };
        let mut bars = Vec::new();
        for i in 0..90u32 {
            let b_close: i64 = 3000 + (i % 2) as i64 * 10;
            let e = if (60..70).contains(&i) {
                60.0
            } else {
                noise(i)
            };
            bars.push(spread_bar("SHFE.rb", i, (2.0 * b_close as f64 + e) as i64));
            bars.push(spread_bar("SHFE.hc", i, b_close));
        }

        let r = engine.run(&bars, None).unwrap();
        let legs: std::collections::HashSet<String> =
            r.trades.iter().map(|t| t.instrument.to_string()).collect();
        assert!(r.trades.len() >= 2, "至少开平各触发一次");
        assert_eq!(legs.len(), 2, "两腿都应成交");
        // β 精确等于 2 时价差是 A - 2B：B 腿敞口必须是 A 腿的两倍，
        // 即 A 1 手 / B 2 手。旧实现按 A 2 手 / B 1 手，那是反向对冲。
        let qty_of = |code: &str| -> std::collections::HashSet<i64> {
            r.trades
                .iter()
                .filter(|t| t.instrument == code.parse().unwrap())
                .map(|t| t.qty)
                .collect()
        };
        assert!(
            qty_of("SHFE.rb").contains(&1),
            "A 腿应为 1 手，实际 {:?}",
            qty_of("SHFE.rb")
        );
        assert!(
            qty_of("SHFE.hc").contains(&2),
            "B 腿应为 2 手，实际 {:?}",
            qty_of("SHFE.hc")
        );
    }

    #[test]
    fn spread_legs_are_scaled_by_contract_multiplier() {
        // A 腿乘数 10、B 腿乘数 20：1:1 手数的名义敞口差一倍，
        // 乘数归一后 A 腿应下 2 手才与 1 手 B 腿等价。
        let hc = InstrumentSpec {
            id: "SHFE.hc".parse().unwrap(),
            name: "热卷".into(),
            multiplier: 20,
            ..spec()
        };
        let specs = Arc::new(crate::SimpleSpecs::new(vec![spec(), hc]));
        let strategy =
            yixin_arbitrage::SpreadFixedStrategy::new(yixin_arbitrage::SpreadFixedParams {
                leg_a: "rb".into(),
                leg_b: "hc".into(),
                entry_spread: 50.0,
                exit_spread: 15.0,
                lots: 1,
                slippage_ticks: 0,
                fee_per_lot: 0.0,
                ..Default::default()
            })
            .unwrap();
        let engine = BacktestEngine::new(config(0), specs, Box::new(strategy));

        let mut bars = Vec::new();
        for i in 0..90u32 {
            let spread = if i < 60 {
                if i % 2 == 0 { 0 } else { 10 }
            } else if i < 70 {
                60
            } else {
                5
            };
            bars.push(spread_bar("SHFE.rb", i, 3000 + spread));
            bars.push(spread_bar("SHFE.hc", i, 3000));
        }

        let r = engine.run(&bars, None).unwrap();
        let rb: InstrumentId = "SHFE.rb".parse().unwrap();
        let hc_id: InstrumentId = "SHFE.hc".parse().unwrap();
        let a_open: Vec<i64> = r
            .trades
            .iter()
            .filter(|t| t.instrument == rb && t.offset == Offset::Open)
            .map(|t| t.qty)
            .collect();
        let b_open: Vec<i64> = r
            .trades
            .iter()
            .filter(|t| t.instrument == hc_id && t.offset == Offset::Open)
            .map(|t| t.qty)
            .collect();
        assert!(!a_open.is_empty() && !b_open.is_empty(), "两腿都应开仓");
        assert_eq!(a_open[0], 2, "A 腿按乘数比放大到 2 手");
        assert_eq!(b_open[0], 1);
    }

    #[test]
    fn spread_fixed_strategy_trades_on_absolute_thresholds() {
        let hc = InstrumentSpec {
            id: "SHFE.hc".parse().unwrap(),
            name: "热卷".into(),
            ..spec()
        };
        let specs = Arc::new(crate::SimpleSpecs::new(vec![spec(), hc]));
        let strategy =
            yixin_arbitrage::SpreadFixedStrategy::new(yixin_arbitrage::SpreadFixedParams {
                leg_a: "rb".into(),
                leg_b: "hc".into(),
                entry_spread: 50.0,
                exit_spread: 15.0,
                lots: 1,
                // 只验证阈值逻辑，成本项单独测。
                slippage_ticks: 0,
                fee_per_lot: 0.0,
                ..Default::default()
            })
            .unwrap();
        let engine = BacktestEngine::new(config(0), specs, Box::new(strategy));

        // 与 z-score 测试同一份数据：价差 0/10 窄幅震荡，随后跳到 60
        // （>= 50 开仓），最后回落到 5（|5| <= 15 平仓）。无预热期，首根即可评估。
        let mut bars = Vec::new();
        for i in 0..90u32 {
            let spread = if i < 60 {
                if i % 2 == 0 { 0 } else { 10 }
            } else if i < 70 {
                60
            } else {
                5
            };
            bars.push(spread_bar("SHFE.rb", i, 3000 + spread));
            bars.push(spread_bar("SHFE.hc", i, 3000));
        }

        let r = engine.run(&bars, None).unwrap();
        let legs: std::collections::HashSet<String> =
            r.trades.iter().map(|t| t.instrument.to_string()).collect();
        assert!(r.trades.len() >= 2, "至少开平各触发一次");
        assert_eq!(legs.len(), 2, "两腿都应成交");
        let a_qty: std::collections::HashSet<i64> = r
            .trades
            .iter()
            .filter(|t| t.instrument == "SHFE.rb".parse().unwrap())
            .map(|t| t.qty)
            .collect();
        assert!(a_qty.contains(&1), "固定价差 1:1 对冲，A 腿 1 手");
    }

    /// 用固定价差阈值跑一遍风控出口：绝对阈值可手算，不必迁就滚动统计的预热。
    fn fixed_run(
        entry: f64,
        exit: f64,
        stop: f64,
        max_hold: usize,
        spreads: &[i64],
    ) -> BacktestResult {
        let hc = InstrumentSpec {
            id: "SHFE.hc".parse().unwrap(),
            name: "热卷".into(),
            ..spec()
        };
        let specs = Arc::new(crate::SimpleSpecs::new(vec![spec(), hc]));
        let strategy =
            yixin_arbitrage::SpreadFixedStrategy::new(yixin_arbitrage::SpreadFixedParams {
                leg_a: "rb".into(),
                leg_b: "hc".into(),
                entry_spread: entry,
                exit_spread: exit,
                lots: 1,
                stop_spread: stop,
                max_hold,
                cooldown: 0,
                slippage_ticks: 0,
                fee_per_lot: 0.0,
                ..Default::default()
            })
            .unwrap();
        let engine = BacktestEngine::new(config(0), specs, Box::new(strategy));
        let bars: Vec<Bar> = spreads
            .iter()
            .enumerate()
            .flat_map(|(i, s)| {
                [
                    spread_bar("SHFE.rb", i as u32, 3000 + s),
                    spread_bar("SHFE.hc", i as u32, 3000),
                ]
            })
            .collect();
        engine.run(&bars, None).unwrap()
    }

    #[test]
    fn spread_fixed_stop_loss_exits_widening_spread() {
        // 开仓后价差继续拉大到 200（止损 120），既没回归也没到时限，只能由止损出场。
        let spreads: Vec<i64> = (0..30u32)
            .map(|i| match i {
                0..=9 => 0,
                10..=14 => 60,
                _ => 200,
            })
            .collect();
        let r = fixed_run(50.0, 15.0, 120.0, 0, &spreads);
        let msgs: Vec<&str> = r.logs.iter().map(|l| l.message.as_str()).collect();
        assert!(
            msgs.iter().any(|m| m.contains("触发止损")),
            "应记录止损出场，实际日志 {msgs:?}"
        );
        // 止损平掉两腿后价差仍在 200，远高于开仓阈值：不该再开新仓之外的其它出口。
        assert!(
            !msgs.iter().any(|m| m.contains("价差回归")),
            "价差从未回归，不应出现止盈平仓"
        );
        let closes = r
            .orders
            .iter()
            .filter(|o| o.request.offset == Offset::Close)
            .count();
        assert!(closes >= 2, "止损应平掉两腿，实际平仓委托 {closes} 笔");
    }

    #[test]
    fn spread_fixed_timeout_exits_stalled_spread() {
        // 价差停在 60：高于平仓 15、低于止损 200，只有持仓时限能让它出场。
        let spreads: Vec<i64> = (0..30u32).map(|i| if i < 10 { 0 } else { 60 }).collect();
        let r = fixed_run(50.0, 15.0, 200.0, 3, &spreads);
        let msgs: Vec<&str> = r.logs.iter().map(|l| l.message.as_str()).collect();
        assert!(
            msgs.iter().any(|m| m.contains("持仓超时")),
            "应记录超时出场，实际日志 {msgs:?}"
        );
        assert!(
            !msgs.iter().any(|m| m.contains("触发止损")),
            "价差未达止损，不应出现止损出场"
        );

        // 同一段数据不设时限：仓位会一直挂着，证明确实是 max_hold 起的作用。
        let r_forever = fixed_run(50.0, 15.0, 200.0, 0, &spreads);
        let forever: Vec<&str> = r_forever.logs.iter().map(|l| l.message.as_str()).collect();
        assert!(
            !forever.iter().any(|m| m.contains("持仓超时")),
            "关闭时限后不应再出现超时出场"
        );
        let timed_closes = r
            .orders
            .iter()
            .filter(|o| o.request.offset == Offset::Close)
            .count();
        let open_closes = r_forever
            .orders
            .iter()
            .filter(|o| o.request.offset == Offset::Close)
            .count();
        assert!(
            timed_closes > open_closes,
            "启用时限应产生更多平仓：{timed_closes} vs {open_closes}"
        );
    }

    #[test]
    fn multi_instrument_portfolio_shares_account() {
        struct Portfolio {
            bought: std::collections::HashSet<InstrumentId>,
        }
        impl Strategy for Portfolio {
            fn name(&self) -> &str {
                "portfolio"
            }
            fn on_init(&mut self, ctx: &mut StrategyCtx) -> yixin_strategy::Result<()> {
                ctx.subscribe("SHFE.rb".parse().unwrap());
                ctx.subscribe("SHFE.au".parse().unwrap());
                Ok(())
            }
            fn on_bar(&mut self, ctx: &mut StrategyCtx, bar: &Bar) -> yixin_strategy::Result<()> {
                if self.bought.insert(bar.instrument.clone()) {
                    ctx.buy(&bar.instrument, 1, yixin_core::OrderType::Market, None);
                }
                Ok(())
            }
        }

        let specs = Arc::new(crate::SimpleSpecs::new(vec![spec(), spec_au()]));
        let engine = BacktestEngine::new(
            config(0),
            specs,
            Box::new(Portfolio {
                bought: Default::default(),
            }),
        );

        // 已按时间归并的多合约 bar 序列：rb 与 au 交替推进，共享同一账户。
        let bars = vec![
            bar(13, 9, 1, 3000, 3005, 2995, 3000),
            bar_au(13, 9, 1, 500, 505, 495, 500),
            bar(13, 9, 2, 3010, 3020, 3005, 3015),
            bar_au(13, 9, 2, 510, 515, 505, 510),
        ];
        let r = engine.run(&bars, None).unwrap();

        let instruments: std::collections::HashSet<String> =
            r.trades.iter().map(|t| t.instrument.to_string()).collect();
        assert_eq!(instruments.len(), 2, "两个合约各自成交");
        assert!(r.trades.len() >= 2, "至少两笔成交");
    }

    #[test]
    fn portfolio_adapter_runs_two_legs_and_attributes() {
        use yixin_strategy::{BarSnapshot, PortfolioCtx, PortfolioStrategy};
        struct TwoLeg {
            opened: std::collections::HashSet<InstrumentId>,
        }
        impl PortfolioStrategy for TwoLeg {
            fn name(&self) -> &str {
                "two-leg"
            }
            fn on_init(&mut self, ctx: &mut PortfolioCtx) -> yixin_strategy::Result<()> {
                ctx.subscribe("SHFE.rb".parse().unwrap());
                ctx.subscribe("SHFE.au".parse().unwrap());
                Ok(())
            }
            fn on_bars(
                &mut self,
                ctx: &mut PortfolioCtx,
                snapshot: &BarSnapshot,
            ) -> yixin_strategy::Result<()> {
                for id in snapshot.instruments() {
                    if self.opened.insert(id.clone()) {
                        ctx.buy(id, 1, yixin_core::OrderType::Market, None);
                    }
                }
                Ok(())
            }
        }

        let specs = Arc::new(crate::SimpleSpecs::new(vec![spec(), spec_au()]));
        let engine = BacktestEngine::new(
            BacktestConfig {
                slippage_ticks: 0,
                close_positions_at_end: false,
                ..BacktestConfig::default()
            },
            specs,
            yixin_strategy::boxed_portfolio(TwoLeg {
                opened: Default::default(),
            }),
        );
        let bars = vec![
            bar(13, 9, 1, 3000, 3005, 2995, 3000),
            bar_au(13, 9, 1, 500, 505, 495, 500),
            bar(13, 9, 2, 3010, 3020, 3005, 3015),
            bar_au(13, 9, 2, 510, 515, 505, 510),
        ];
        let r = engine.run(&bars, None).unwrap();
        let legs: std::collections::HashSet<String> =
            r.trades.iter().map(|t| t.instrument.to_string()).collect();
        assert_eq!(legs.len(), 2, "组合快照应驱动两腿下单");
        assert_eq!(r.trades.len(), 2, "两腿各成交一笔");
        // WP-1：归因按品种拆成两行。
        assert_eq!(r.metrics.attribution.len(), 2);
    }

    #[test]
    fn trailing_stop_raises_on_new_high_and_fills_at_raised_stop() {
        // 多头移动止损（bar 通道）：新高抬价、回撤触发；触发价只抬不降。
        // trail = 10 tick，单根 bar 振幅小于 10，避免「同 bar 内先抬价又触发」。
        struct TrailLong {
            i: usize,
        }
        impl Strategy for TrailLong {
            fn name(&self) -> &str {
                "trail_long"
            }
            fn on_init(&mut self, ctx: &mut StrategyCtx) -> yixin_strategy::Result<()> {
                ctx.subscribe("SHFE.rb".parse().unwrap());
                Ok(())
            }
            fn on_bar(&mut self, ctx: &mut StrategyCtx, _bar: &Bar) -> yixin_strategy::Result<()> {
                let id: InstrumentId = "SHFE.rb".parse().unwrap();
                if self.i == 0 {
                    // bar1 信号 → bar2 开盘 3000 成交
                    ctx.buy(&id, 1, yixin_core::OrderType::Market, None);
                } else if self.i == 1 {
                    // bar2 挂移动止损：初始触发 2990，回撤 10 tick
                    ctx.close_long_trailing_stop(&id, 1, Price(2990), 10);
                }
                self.i += 1;
                Ok(())
            }
        }

        // bar3：新高 3015 → 触发价抬至 3005，低点 3008 未触及；
        // bar4：新高 3025 → 抬至 3015，低点 3016 未触及；
        // bar5：回撤到 3000 → 触发；开盘 3018 高于触发价，按触发价 3015 成交。
        let bars = vec![
            bar(13, 9, 1, 3000, 3005, 2995, 3000),
            bar(13, 9, 2, 3000, 3010, 2998, 3005),
            bar(13, 9, 3, 3006, 3015, 3008, 3012),
            bar(13, 9, 4, 3014, 3025, 3016, 3020),
            bar(13, 9, 5, 3018, 3020, 3000, 3005),
        ];
        let specs = Arc::new(crate::SimpleSpecs::new(vec![spec()]));
        let engine = BacktestEngine::new(config(0), specs, Box::new(TrailLong { i: 0 }));
        let r = engine.run(&bars, None).unwrap();

        assert_eq!(r.trades.len(), 2);
        assert_eq!(r.trades[0].price, Price(3000));
        // 成交价 = 抬升后的触发价 3015，而非初始 2990
        assert_eq!(r.trades[1].price, Price(3015));
        assert_eq!(r.trades[1].ts, bars[4].dt);
        let close = r
            .orders
            .iter()
            .find(|o| o.request.offset == Offset::Close)
            .expect("应有移动止损平仓委托");
        assert_eq!(close.status, OrderStatus::Filled);
        // 已实现盈亏 = (3015-3000) * 10 = 150 元
        assert_eq!(r.trades[1].realized_pnl, Money::from_yuan(150.0));
    }

    #[test]
    fn trailing_stop_tick_channel_lowers_stop_for_short_and_triggers() {
        // 空头移动止损（tick 通道）：新低压价、反弹触发；口径为 tick.last。
        struct TrailShort {
            n: usize,
        }
        impl Strategy for TrailShort {
            fn name(&self) -> &str {
                "trail_short"
            }
            fn on_init(&mut self, ctx: &mut StrategyCtx) -> yixin_strategy::Result<()> {
                ctx.subscribe("SHFE.rb".parse().unwrap());
                Ok(())
            }
            fn on_tick(
                &mut self,
                ctx: &mut StrategyCtx,
                _tick: &Tick,
            ) -> yixin_strategy::Result<()> {
                let id: InstrumentId = "SHFE.rb".parse().unwrap();
                if self.n == 0 {
                    // t0 信号 → t1 按最新价 2995 成交
                    ctx.sell(&id, 1, yixin_core::OrderType::Market, None);
                } else if self.n == 1 {
                    // t1 挂移动止损：初始触发 3050 是保护性起点（下跌行情永不触发）
                    ctx.close_short_trailing_stop(&id, 1, Price(3050), 8);
                }
                self.n += 1;
                Ok(())
            }
            fn on_bar(&mut self, _ctx: &mut StrategyCtx, _bar: &Bar) -> yixin_strategy::Result<()> {
                Ok(())
            }
        }

        // t2 2990 → 触发价降至 2998；t3 2985 → 2993；t4 2982 → 2990；
        // t5 反弹到 2990 → 触发，按下移后的触发价 2990 成交。
        let ticks = vec![
            tick(13, 60, 3000, 100),
            tick(13, 61, 2995, 140),
            tick(13, 62, 2990, 180),
            tick(13, 63, 2985, 220),
            tick(13, 64, 2982, 260),
            tick(13, 65, 2990, 300),
        ];
        let specs = Arc::new(crate::SimpleSpecs::new(vec![spec()]));
        let engine = BacktestEngine::new(config(0), specs, Box::new(TrailShort { n: 0 }));
        let r = engine.run_ticks(&ticks, 60, None).unwrap();

        assert_eq!(r.trades.len(), 2);
        assert_eq!(r.trades[0].price, Price(2995));
        // 成交价 = 跟随新低下移后的触发价 2990，而非初始 3050
        assert_eq!(r.trades[1].price, Price(2990));
        let close = r
            .orders
            .iter()
            .find(|o| o.request.offset == Offset::Close)
            .expect("应有移动止损平仓委托");
        assert_eq!(close.status, OrderStatus::Filled);
    }

    #[test]
    fn gtd_limit_order_is_canceled_at_expiry() {
        // GTD：到期（含到期时刻）未成交自动撤销，且不产生任何成交。
        struct Gtd {
            i: usize,
        }
        impl Strategy for Gtd {
            fn name(&self) -> &str {
                "gtd"
            }
            fn on_init(&mut self, ctx: &mut StrategyCtx) -> yixin_strategy::Result<()> {
                ctx.subscribe("SHFE.rb".parse().unwrap());
                Ok(())
            }
            fn on_bar(&mut self, ctx: &mut StrategyCtx, _bar: &Bar) -> yixin_strategy::Result<()> {
                if self.i == 1 {
                    // bar2 挂限价买 @2990（低于市价不会成交），有效期到 bar4 时刻
                    let expire = NaiveDate::from_ymd_opt(2026, 11, 13)
                        .unwrap()
                        .and_hms_opt(9, 4, 0)
                        .unwrap();
                    ctx.limit_gtd(
                        &"SHFE.rb".parse().unwrap(),
                        Direction::Buy,
                        Offset::Open,
                        1,
                        Price(2990),
                        expire,
                    );
                }
                self.i += 1;
                Ok(())
            }
        }

        let bars = vec![
            bar(13, 9, 1, 3000, 3005, 2995, 3000),
            bar(13, 9, 2, 3000, 3005, 2996, 3002),
            bar(13, 9, 3, 3002, 3006, 2997, 3004),
            bar(13, 9, 4, 3004, 3008, 2998, 3006),
            bar(13, 9, 5, 3006, 3010, 3000, 3008),
        ];
        let specs = Arc::new(crate::SimpleSpecs::new(vec![spec()]));
        let engine = BacktestEngine::new(config(0), specs, Box::new(Gtd { i: 0 }));
        let r = engine.run(&bars, None).unwrap();

        assert!(r.trades.is_empty(), "限价 2990 未被触及，不应成交");
        let order = r
            .orders
            .iter()
            .find(|o| o.request.order_type == yixin_core::OrderType::Limit)
            .expect("应有限价委托");
        assert_eq!(order.status, OrderStatus::Canceled);
        assert!(
            r.logs.iter().any(|l| l.message.contains("GTD 到期撤销")),
            "应有 GTD 到期日志"
        );
    }
}
