//! 价差预览：两腿对齐、滚动统计与价差 K 线合成。
//!
//! 对齐与统计直接调用 [`yixin_arbitrage`] 的 pair 原语，与三条内置套利策略
//! 是同一份算法：监控曲线上读到的 z，就是回测里触发开平仓的那个 z。

use std::collections::HashMap;
use std::sync::Arc;

use chrono::NaiveTime;
use yixin_app::config::AppConfig;
use yixin_app::dto::{SpreadLatest, SpreadPoint, SpreadPreview, SpreadPreviewRequest};
use yixin_app::error::{AppError, AppResult};
use yixin_app::paths::AppPaths;
use yixin_app::services::DataService;
use yixin_arbitrage::{KalmanBeta, PairMode, PriceSpace, align_points, pair_stats_with_beta};
use yixin_core::{Bar, InstrumentId, TradingCalendar};
use yixin_data::InstrumentSpecs;
use yixin_strategy::MAX_POINTS;

/// 价差窗口上限：引擎单腿只保留 [`MAX_POINTS`] 根，留一根作当前样本。
const MAX_WINDOW: usize = MAX_POINTS - 1;

pub struct ArbitrageService {
    paths: AppPaths,
    specs: Arc<InstrumentSpecs>,
    config: AppConfig,
    calendar: TradingCalendar,
}

impl ArbitrageService {
    pub fn new(paths: AppPaths, specs: Arc<InstrumentSpecs>, config: AppConfig) -> Self {
        let calendar = yixin_app::config::load_calendar(paths.calendar_file()).unwrap_or_default();
        Self::with_calendar(paths, specs, config, calendar)
    }

    /// 用已加载的日历构造，避免重复读交易日历文件。
    pub fn with_calendar(
        paths: AppPaths,
        specs: Arc<InstrumentSpecs>,
        config: AppConfig,
        calendar: TradingCalendar,
    ) -> Self {
        ArbitrageService {
            paths,
            specs,
            config,
            calendar,
        }
    }

    /// 数据服务：复用本服务已加载的日历与配置，不再重复读盘。
    fn data(&self) -> DataService {
        DataService::with_parts(
            self.paths.clone(),
            self.config.data_root(&self.paths),
            self.specs.clone(),
            self.calendar.clone(),
        )
    }

    /// 计算两腿价差及滚动 z-score；数据加载、日期过滤与回测保持同一口径。
    pub fn spread_preview(&self, req: &SpreadPreviewRequest) -> AppResult<SpreadPreview> {
        let leg_a = req.leg_a.trim();
        let leg_b = req.leg_b.trim();
        if leg_a.is_empty() || leg_b.is_empty() {
            return Err(AppError::Config("两腿合约不能为空".into()));
        }
        if leg_a == leg_b {
            return Err(AppError::Config("两腿合约不能相同".into()));
        }
        if req.window < 2 || req.window > MAX_WINDOW {
            return Err(AppError::Config(format!(
                "统计窗口需在 2 ~ {MAX_WINDOW} 之间（行情序列上限 {MAX_POINTS} 根）"
            )));
        }
        let mode = match req.mode.as_deref().unwrap_or("diff") {
            "" | "diff" => PairMode::Diff,
            "ols" => PairMode::Ols,
            other => {
                return Err(AppError::Config(format!(
                    "价差口径只支持 diff / ols，收到 {other}"
                )));
            }
        };
        let space = req
            .price_space
            .as_deref()
            .unwrap_or("linear")
            .parse::<PriceSpace>()
            .map_err(AppError::Config)?;
        // diff 口径的自定义对冲比例与 ols 口径的 Kalman 流式 β：
        // 与策略端共用同一覆盖机制（pair_stats_with_beta），监控/回测一个口径。
        let ratio_override = match mode {
            PairMode::Diff => req.hedge_ratio.filter(|h| h.is_finite() && *h > 0.0),
            PairMode::Ols => None,
        };
        let mut kalman = match mode {
            PairMode::Ols => req
                .kalman_q
                .filter(|q| q.is_finite() && *q > 0.0)
                .map(KalmanBeta::new),
            PairMode::Diff => None,
        };
        let period = if req.period.trim().is_empty() {
            "1d"
        } else {
            req.period.trim()
        };
        let data = self.data();
        data.ensure_ready(
            &[leg_a.to_string(), leg_b.to_string()],
            period,
            req.from,
            req.to,
        )?;
        let bars_a = data.bars_for(leg_a, period, req.from, req.to, None)?;
        let bars_b = data.bars_for(leg_b, period, req.from, req.to, None)?;

        // 收盘价换算到实际小数并进入目标价格空间，与策略读到的序列一致。
        let closes = |bars: &[Bar], inst: &str| -> Vec<(chrono::NaiveDateTime, f64)> {
            let tick = inst
                .parse::<InstrumentId>()
                .map(|id| self.specs.tick_size(&id))
                .unwrap_or(1.0);
            bars.iter().map(|b| (b.dt, b.close.to_f64(tick))).collect()
        };
        let closes_a = closes(&bars_a, leg_a);
        let closes_b = closes(&bars_b, leg_b);
        // 双腿价格副图要的是真实报价：log 口径下对齐结果存的是 ln 价，不能直接当价格画，
        // 所以另建dt→收盘价索引，按同一批对齐时间戳取值。
        let leg_price_a: HashMap<chrono::NaiveDateTime, f64> = closes_a.iter().copied().collect();
        let leg_price_b: HashMap<chrono::NaiveDateTime, f64> = closes_b.iter().copied().collect();
        let merged = align_points(&closes_a, &closes_b, space);
        // 价差 K 线：两腿 OHLC 先换算到同一价格空间，再按当根 β 合成价差 OHLC。
        let ohlc_map = |bars: &[Bar], inst: &str| -> HashMap<chrono::NaiveDateTime, [f64; 4]> {
            let tick = inst
                .parse::<InstrumentId>()
                .map(|id| self.specs.tick_size(&id))
                .unwrap_or(1.0);
            let to_space = |v: f64| -> Option<f64> {
                if space.as_str() == "log" {
                    (v > 0.0).then(|| v.ln())
                } else {
                    Some(v)
                }
            };
            bars.iter()
                .filter_map(|b| {
                    let mut out = [0.0f64; 4];
                    let vals = [
                        b.open.to_f64(tick),
                        b.high.to_f64(tick),
                        b.low.to_f64(tick),
                        b.close.to_f64(tick),
                    ];
                    for (slot, v) in out.iter_mut().zip(vals) {
                        *slot = to_space(v)?;
                    }
                    Some((b.dt, out))
                })
                .collect()
        };
        let ohlc_a = ohlc_map(&bars_a, leg_a);
        let ohlc_b = ohlc_map(&bars_b, leg_b);
        // 策略按"最新在前"取窗口，监控按时间正序画点；两者共用同一份统计。
        let latest_first: Vec<(f64, f64)> = merged.iter().rev().map(|(_, a, b)| (*a, *b)).collect();

        let mut points = Vec::with_capacity(merged.len());
        let mut latest = None;
        for (i, (dt, a, b)) in merged.iter().enumerate() {
            // Kalman 先吃当前样本再出统计，与策略 evaluate 的更新顺序一致。
            if let Some(k) = kalman.as_mut() {
                k.update(*a, *b);
            }
            let beta_override = kalman.as_ref().map(|k| k.beta()).or(ratio_override);
            // latest_first[k] 对应 merged[len-1-k]：第 i 个正序样本的最新在前下标即 len-1-i。
            let stat = pair_stats_with_beta(
                &latest_first[latest_first.len() - 1 - i..],
                mode,
                req.window,
                beta_override,
            );
            // 预热不足时按覆盖 β（或 1）回退，与下面画原始价差的口径一致。
            let beta = stat.map(|s| s.beta).or(beta_override).unwrap_or(1.0);
            let [open, high, low, close] = match (ohlc_a.get(dt), ohlc_b.get(dt)) {
                (Some(oa), Some(ob)) => spread_ohlc(oa, ob, beta),
                // 缺失 OHLC 时退回收盘价，保证点数与对齐结果一致。
                _ => [a - beta * b; 4],
            };
            points.push(SpreadPoint {
                dt: bar_dt(*dt),
                // 预热不足时画原始价差（OLS 口径下即 1:1），有统计后画口径值。
                spread: close,
                z: stat.and_then(|s| s.z),
                open,
                high,
                low,
                close,
                a: leg_price_a.get(dt).copied(),
                b: leg_price_b.get(dt).copied(),
            });
            // 最新统计严格对应最后一根对齐样本；与策略跳过行为一致。
            if i + 1 == merged.len() {
                latest = stat.map(|s| SpreadLatest {
                    dt: bar_dt(*dt),
                    spread: s.value,
                    mean: s.mean,
                    std: s.std,
                    z: s.z,
                    beta: s.beta,
                    half_life: s.half_life,
                    coint_t: s.coint_t,
                });
            }
        }

        let first = merged.first().map(|(dt, _, _)| bar_dt(*dt));
        let last = merged.last().map(|(dt, _, _)| bar_dt(*dt));
        let limit = req.limit.unwrap_or(800).clamp(1, 5_000);
        let start = points.len().saturating_sub(limit);
        Ok(SpreadPreview {
            leg_a: leg_a.to_string(),
            leg_b: leg_b.to_string(),
            period: period.to_string(),
            window: req.window,
            price_space: space.as_str().to_string(),
            aligned: merged.len(),
            bars_a: bars_a.len(),
            bars_b: bars_b.len(),
            first,
            last,
            latest,
            points: points[start..].to_vec(),
        })
    }
}

/// 两腿 OHLC 合成价差 OHLC（价差 = A - β·B）。
///
/// 高低价按 β 的符号取两腿极值的组合：β > 0 时价差最大出现在 A 高 B 低，
/// β < 0 时相反；直接取两腿 high/low 相减会在负 β 下给出错误的振幅。
fn spread_ohlc(a: &[f64; 4], b: &[f64; 4], beta: f64) -> [f64; 4] {
    let (oa, ha, la, ca) = (a[0], a[1], a[2], a[3]);
    let (ob, hb, lb, cb) = (b[0], b[1], b[2], b[3]);
    let (high, low) = if beta >= 0.0 {
        (ha - beta * lb, la - beta * hb)
    } else {
        (ha - beta * hb, la - beta * lb)
    };
    [oa - beta * ob, high, low, ca - beta * cb]
}

/// 日线只显示日期，分钟线带上时分，与行情接口保持一致。
fn bar_dt(dt: chrono::NaiveDateTime) -> String {
    if dt.time() == NaiveTime::MIN {
        dt.format("%Y-%m-%d").to_string()
    } else {
        dt.format("%Y-%m-%d %H:%M").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, NaiveDate};
    use yixin_core::Price;

    #[test]
    fn spread_preview_aligns_legs_and_uses_prior_window() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(tmp.path());
        let specs = Arc::new(InstrumentSpecs::new());
        let data = DataService::new(paths.clone(), &AppConfig::default(), specs.clone());
        let rb: InstrumentId = "SHFE.rb".parse().unwrap();
        let hc: InstrumentId = "SHFE.hc".parse().unwrap();
        let day0 = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
        let mut rb_bars = Vec::new();
        let mut hc_bars = Vec::new();
        for i in 0..20i64 {
            let day = day0 + Duration::days(i);
            let spread = if i % 2 == 0 { 0 } else { 10 };
            let mk = |id: &InstrumentId, close: i64| {
                Bar::new(
                    id.clone(),
                    day,
                    day.and_hms_opt(0, 0, 0).unwrap(),
                    Price(close),
                    Price(close),
                    Price(close),
                    Price(close),
                    1,
                    1,
                )
            };
            rb_bars.push(mk(&rb, 3000 + spread));
            hc_bars.push(mk(&hc, 3000));
        }
        data.store().append(&rb, "1d", &rb_bars).unwrap();
        data.store().append(&hc, "1d", &hc_bars).unwrap();

        let svc = ArbitrageService::new(paths, specs, AppConfig::default());
        let preview = svc
            .spread_preview(&SpreadPreviewRequest {
                leg_a: "rb".into(),
                leg_b: "hc".into(),
                period: "1d".into(),
                window: 10,
                from: None,
                to: None,
                limit: Some(5),
                mode: None,
                price_space: None,
                hedge_ratio: None,
                kalman_q: None,
            })
            .unwrap();

        assert_eq!(preview.aligned, 20);
        assert_eq!(preview.points.len(), 5, "只返回尾部 limit 根");
        assert_eq!(preview.price_space, "linear");
        let latest = preview.latest.expect("应有最新统计");
        // 最后一根价差为 10，前 10 根均值 5、样本标准差 5·sqrt(10/9)，故 z ≈ 0.9487。
        // 用样本标准差（n-1）而不是总体标准差：窗口本身就是估计，
        // 除以 n 会系统性低估波动、高估 |z|，短窗口下尤其明显。
        let expect_std = 5.0 * (10.0_f64 / 9.0).sqrt();
        assert_eq!(latest.spread, 10.0);
        assert!((latest.mean - 5.0).abs() < 1e-9);
        assert!((latest.std - expect_std).abs() < 1e-9);
        assert!((latest.z.unwrap() - 5.0 / expect_std).abs() < 1e-9);
        // diff 口径恒为 1:1 对冲；交替序列严格回归均值，半衰期应能估计出来。
        assert_eq!(latest.beta, 1.0);
        // 两腿每根 OHLC 相同，合成的价差 K 线四个价格都应等于收盘价差。
        let last_point = preview.points.last().unwrap();
        assert_eq!(
            [
                last_point.open,
                last_point.high,
                last_point.low,
                last_point.close
            ],
            [10.0; 4]
        );
        assert!(
            latest.half_life.is_some_and(|h| h > 0.0),
            "交替价差应有正半衰期，实际 {:?}",
            latest.half_life
        );
        // 双腿价格副图：每根都带上两腿当时的真实收盘价（i=19 时 A 为 3010、B 为 3000）。
        assert_eq!(last_point.a, Some(3010.0));
        assert_eq!(last_point.b, Some(3000.0));
    }

    #[test]
    fn spread_ohlc_handles_negative_beta() {
        let a = [10.0, 12.0, 9.0, 11.0];
        let b = [4.0, 5.0, 3.0, 4.5];
        // β > 0：最大价差在 A 高 B 低，最小在 A 低 B 高。
        assert_eq!(spread_ohlc(&a, &b, 2.0), [2.0, 6.0, -1.0, 2.0]);
        // β < 0：极值组合反过来，避免振幅被低估。
        assert_eq!(spread_ohlc(&a, &b, -2.0), [18.0, 22.0, 15.0, 20.0]);
    }

    #[test]
    fn spread_preview_log_space_uses_ratio_spread() {
        // 对数口径下价差 = ln A - ln B；量级不同的两腿用它才不至于随点位漂移。
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(tmp.path());
        let specs = Arc::new(InstrumentSpecs::new());
        let data = DataService::new(paths.clone(), &AppConfig::default(), specs.clone());
        let rb: InstrumentId = "SHFE.rb".parse().unwrap();
        let hc: InstrumentId = "SHFE.hc".parse().unwrap();
        let day0 = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
        let mut rb_bars = Vec::new();
        let mut hc_bars = Vec::new();
        for i in 0..12i64 {
            let day = day0 + Duration::days(i);
            let mk = |id: &InstrumentId, close: f64| {
                let p = Price(close.round() as i64);
                Bar::new(
                    id.clone(),
                    day,
                    day.and_hms_opt(0, 0, 0).unwrap(),
                    p,
                    p,
                    p,
                    p,
                    1,
                    1,
                )
            };
            // B 腿固定 3000，A 腿在 3000/3300 之间交替：比值价差 ≈ ln(1.1)。
            let a = if i % 2 == 0 { 3000.0 } else { 3300.0 };
            rb_bars.push(mk(&rb, a));
            hc_bars.push(mk(&hc, 3000.0));
        }
        data.store().append(&rb, "1d", &rb_bars).unwrap();
        data.store().append(&hc, "1d", &hc_bars).unwrap();

        let svc = ArbitrageService::new(paths, specs, AppConfig::default());
        let req = SpreadPreviewRequest {
            leg_a: "rb".into(),
            leg_b: "hc".into(),
            period: "1d".into(),
            window: 6,
            from: None,
            to: None,
            limit: None,
            mode: None,
            price_space: Some("log".into()),
            hedge_ratio: None,
            kalman_q: None,
        };
        let preview = svc.spread_preview(&req).unwrap();
        assert_eq!(preview.price_space, "log");
        let latest = preview.latest.expect("应有最新统计");
        assert!(
            (latest.spread - (3300.0_f64 / 3000.0).ln()).abs() < 1e-9,
            "对数口径的价差应是 ln(3300/3000)，实际 {}",
            latest.spread
        );
        // 副图用的是真实报价：对数口径下 a/b 不能跟着变成 ln 价，否则副图刻度不可读。
        let last_point = preview.points.last().unwrap();
        assert!((last_point.a.unwrap() - 3300.0).abs() < 1e-9);
        assert!((last_point.b.unwrap() - 3000.0).abs() < 1e-9);

        // 非正价格在对数口径下无定义：该样本被丢弃，而不是配到隔壁时间戳上。
        let zero_bar = |day: chrono::NaiveDate| {
            Bar::new(
                hc.clone(),
                day,
                day.and_hms_opt(0, 0, 0).unwrap(),
                Price(0),
                Price(0),
                Price(0),
                Price(0),
                1,
                1,
            )
        };
        let mut bad = vec![zero_bar(day0)];
        bad.extend_from_slice(&hc_bars[1..]);
        data.store()
            .append(&"SHFE.hc2".parse().unwrap(), "1d", &bad)
            .unwrap();
        let req_bad = SpreadPreviewRequest {
            leg_a: "rb".into(),
            leg_b: "hc2".into(),
            price_space: Some("log".into()),
            ..req.clone()
        };
        assert_eq!(
            svc.spread_preview(&req_bad).unwrap().aligned,
            preview.aligned - 1,
            "首根 0 价应对齐失败"
        );

        // 非法口径立即报错，不静默退回 linear。
        assert!(
            svc.spread_preview(&SpreadPreviewRequest {
                price_space: Some("sqrt".into()),
                ..req
            })
            .is_err()
        );
    }
}
