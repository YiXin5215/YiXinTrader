//! 由实时 [`Tick`] 合成 1 分钟 K 线。
//!
//! CTP 的 `volume` 是当日累计成交量，这里按相邻 tick 的累计量差分得到单根
//! K 线的成交量。只有时间跨过整分钟时才吐出一根已完成的 K 线，当前未完成
//! 的一根由 [`BarBuilder::current`] 暴露给调用方（前端展示、落盘兜底）。
//!
//! 只负责「tick → 1m」，其余周期沿用 [`crate::resample`] 在读取时合成。

use chrono::{NaiveDateTime, Timelike};
use yixin_core::{Bar, Tick};

/// 单合约的 1 分钟 K 线合成器。
#[derive(Debug, Default)]
pub struct BarBuilder {
    current: Option<Bar>,
    /// 上一条 tick 的当日累计成交量。
    last_cum_volume: Option<i64>,
    /// 上一条被接受的 tick 时间，用于过滤乱序重推。
    last_dt: Option<NaiveDateTime>,
}

impl BarBuilder {
    pub fn new() -> Self {
        BarBuilder::default()
    }

    /// 当前未完成的 1 分钟 K 线。
    pub fn current(&self) -> Option<&Bar> {
        self.current.as_ref()
    }

    /// 送入一条 tick：跨分钟时返回上一根已完成的 K 线。
    ///
    /// - 价格无效（≤0）的 tick 直接忽略；
    /// - 时间早于上一条已接受 tick 的乱序重推直接忽略；
    /// - 成交量按累计量差分，跨交易日/重启导致累计量回退时按 0 处理。
    pub fn on_tick(&mut self, tick: &Tick) -> Option<Bar> {
        if self.last_dt.is_some_and(|prev| tick.dt < prev) {
            return None;
        }
        if tick.last.ticks() <= 0 {
            return None;
        }
        self.last_dt = Some(tick.dt);
        let minute = truncate_minute(tick.dt);
        let delta = self
            .last_cum_volume
            .map_or(0, |prev| (tick.volume - prev).max(0));
        self.last_cum_volume = Some(tick.volume);

        let rolled = self.current.as_ref().is_some_and(|b| b.dt != minute);
        let finished = if rolled { self.current.take() } else { None };

        match self.current.as_mut() {
            Some(bar) => {
                bar.high = bar.high.max(tick.last);
                bar.low = bar.low.min(tick.last);
                bar.close = tick.last;
                bar.volume += delta;
                bar.open_interest = tick.open_interest;
                bar.limit_up = tick.limit_up;
                bar.limit_down = tick.limit_down;
            }
            None => {
                let mut bar = Bar::new(
                    tick.instrument.clone(),
                    tick.trading_day,
                    minute,
                    tick.last,
                    tick.last,
                    tick.last,
                    tick.last,
                    delta,
                    tick.open_interest,
                );
                bar.limit_up = tick.limit_up;
                bar.limit_down = tick.limit_down;
                self.current = Some(bar);
            }
        }
        finished
    }
}

fn truncate_minute(dt: NaiveDateTime) -> NaiveDateTime {
    dt.with_second(0)
        .and_then(|d| d.with_nanosecond(0))
        .unwrap_or(dt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use yixin_core::{InstrumentId, Price};

    fn tick(min: u32, sec: u32, px: i64, cum_volume: i64) -> Tick {
        let d = NaiveDate::from_ymd_opt(2026, 11, 19).unwrap();
        Tick {
            instrument: InstrumentId::new("SHFE", "rb2601"),
            trading_day: d,
            dt: d.and_hms_opt(9, min, sec).unwrap(),
            last: Price(px),
            open: Price(3000),
            high: Price(px),
            low: Price(px),
            pre_close: Price(2990),
            volume: cum_volume,
            open_interest: 1000,
            bid1: None,
            ask1: None,
            limit_up: None,
            limit_down: None,
            bids: Vec::new(),
            asks: Vec::new(),
        }
    }

    #[test]
    fn aggregates_ticks_until_minute_rolls_over() {
        let mut b = BarBuilder::new();
        assert!(b.on_tick(&tick(0, 0, 3010, 100)).is_none());
        assert!(b.on_tick(&tick(0, 20, 3015, 130)).is_none());
        assert!(b.on_tick(&tick(0, 40, 3005, 160)).is_none());

        let cur = b.current().expect("已有未完成 K 线");
        assert_eq!(
            cur.dt,
            NaiveDate::from_ymd_opt(2026, 11, 19)
                .unwrap()
                .and_hms_opt(9, 0, 0)
                .unwrap()
        );
        assert_eq!(cur.open, Price(3010));
        assert_eq!(cur.high, Price(3015));
        assert_eq!(cur.low, Price(3005));
        assert_eq!(cur.close, Price(3005));
        // 首条 tick 无差分基准，第二、三条各贡献 30 手。
        assert_eq!(cur.volume, 60);

        let next = tick(1, 1, 3020, 200);
        let done = b.on_tick(&next).expect("跨分钟应吐出上一根");
        assert_eq!(done.dt.hour(), 9);
        assert_eq!(done.dt.minute(), 0);
        assert_eq!(done.close, Price(3005));
        assert_eq!(done.volume, 60);

        let cur = b.current().expect("新分钟 K 线");
        assert_eq!(cur.dt.minute(), 1);
        assert_eq!(cur.open, Price(3020));
        // 跨分钟那一笔的增量记入新 K 线。
        assert_eq!(cur.volume, 40);
    }

    #[test]
    fn ignores_zero_price_and_out_of_order_ticks() {
        let mut b = BarBuilder::new();
        assert!(b.on_tick(&tick(0, 30, 0, 10)).is_none());
        assert!(b.current().is_none());

        assert!(b.on_tick(&tick(0, 40, 3000, 100)).is_none());
        // 早于上一条 tick 的乱序重推不改变已合成内容。
        assert!(b.on_tick(&tick(0, 10, 3900, 120)).is_none());
        assert_eq!(b.current().unwrap().high, Price(3000));
        assert_eq!(b.current().unwrap().volume, 0);
    }

    #[test]
    fn cumulative_volume_reset_counts_as_zero() {
        let mut b = BarBuilder::new();
        b.on_tick(&tick(0, 5, 3000, 500));
        // 新交易日累计量回退。
        b.on_tick(&tick(0, 20, 3001, 5));
        assert_eq!(b.current().unwrap().volume, 0);
    }
}
