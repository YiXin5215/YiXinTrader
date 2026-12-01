//! 命令行入口：无 UI 也能完成「造数据 → 回测 → 优化」的完整验证。

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use tracing_subscriber::EnvFilter;
use yixin_app::{AppConfig, AppPaths, BacktestRequest, DataService, OptimizeRequest, StrategyRef};
use yixin_data::InstrumentSpecs;
use yixin_engine::ParamGrid;
use yixin_mod_strategy_trading::{BacktestService, OptimizationService, StrategyService};

#[derive(Debug, Parser)]
#[command(
    name = "yixin",
    version,
    about = "YiXinTrader · Rust 期货量化工具（回测/优化/模拟盘）"
)]
struct Cli {
    /// 工作区根目录（含 config/data/strategies）。
    #[arg(long, global = true)]
    root: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// 生成确定性模拟日线，写入 data/bars。
    Synth {
        #[arg(long, default_value = "rb")]
        instrument: String,
        #[arg(long, default_value = "1d")]
        period: String,
        #[arg(long, default_value_t = 500)]
        bars: usize,
        #[arg(long)]
        start: Option<String>,
        #[arg(long, default_value_t = 20260101)]
        seed: u64,
    },
    /// 导入 CSV 行情。
    Import {
        #[arg(long)]
        instrument: String,
        #[arg(long, default_value = "1d")]
        period: String,
        #[arg(long)]
        csv: PathBuf,
    },
    /// 跑一次回测。
    Backtest {
        #[arg(long)]
        instrument: Option<String>,
        /// 多品种组合回测的合约列表（逗号分隔，含 `--instrument`）。留空则单合约。
        #[arg(long, value_delimiter = ',')]
        instruments: Vec<String>,
        #[arg(long, default_value = "1d")]
        period: String,
        /// `sma` 或 `script:<名称>`。
        #[arg(long, default_value = "sma")]
        strategy: String,
        #[arg(long, default_value_t = 5)]
        fast: usize,
        #[arg(long, default_value_t = 20)]
        slow: usize,
        #[arg(long, default_value_t = 1)]
        lots: i64,
        /// 突破策略入场通道周期（`--strategy breakout`）。
        #[arg(long, default_value_t = 20)]
        entry: usize,
        /// 突破策略离场通道周期。
        #[arg(long, default_value_t = 10)]
        exit: usize,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        initial_balance: Option<f64>,
        /// 输出完整结果（逐 bar 权益 + 成交）。
        #[arg(long)]
        full: bool,
        /// 同时导出 HTML 报告（可选自定义路径）。
        #[arg(long, num_args = 0..=1, default_missing_value = "")]
        report: Option<String>,
    },
    /// 导出回测 HTML 报告。
    Report {
        #[arg(long)]
        instrument: Option<String>,
        /// 多品种组合回测的合约列表（逗号分隔，含 `--instrument`）。留空则单合约。
        #[arg(long, value_delimiter = ',')]
        instruments: Vec<String>,
        #[arg(long, default_value = "1d")]
        period: String,
        #[arg(long, default_value = "sma")]
        strategy: String,
        #[arg(long, default_value_t = 5)]
        fast: usize,
        #[arg(long, default_value_t = 20)]
        slow: usize,
        #[arg(long, default_value_t = 1)]
        lots: i64,
        #[arg(long, default_value_t = 20)]
        entry: usize,
        #[arg(long, default_value_t = 10)]
        exit: usize,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        initial_balance: Option<f64>,
        /// 输出路径，默认 `output/report_<合约>_<时间>.html`。
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// 检查数据集质量。
    Quality {
        #[arg(long)]
        instrument: Option<String>,
        #[arg(long, default_value = "1d")]
        period: String,
    },
    /// 参数网格优化。
    Optimize {
        #[arg(long)]
        instrument: Option<String>,
        #[arg(long, default_value = "1d")]
        period: String,
        #[arg(long, default_value = "sma")]
        strategy: String,
        /// 逗号分隔，如 `5,10,20`。
        #[arg(long, default_value = "5,10")]
        fast: String,
        #[arg(long, default_value = "20,60")]
        slow: String,
        #[arg(long, default_value_t = 1)]
        lots: i64,
        /// 突破策略入场通道周期。
        #[arg(long, default_value_t = 20)]
        entry: usize,
        /// 突破策略离场通道周期。
        #[arg(long, default_value_t = 10)]
        exit: usize,
        /// 样本内比例（0~1），设置后启用 walk-forward。
        #[arg(long)]
        split: Option<f64>,
        /// 只看前 N 名。
        #[arg(long, default_value_t = 10)]
        top: usize,
    },
    /// 列出数据集。
    Data,
    /// 列出策略脚本。
    Strategies,
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let cli = Cli::parse();
    let paths = match cli.root {
        Some(root) => AppPaths::new(root),
        None => AppPaths::discover(),
    };
    paths.ensure_dirs().context("创建工作区目录失败")?;
    tracing::info!(root = %paths.root().display(), "工作区已就绪");

    let config =
        AppConfig::load_or_default(paths.config_file("app.toml")).context("读取配置失败")?;
    let specs = std::sync::Arc::new(
        InstrumentSpecs::load_or_builtin(paths.config_file("instruments.toml"))
            .context("读取合约规格失败")?,
    );

    match cli.command {
        Command::Synth {
            instrument,
            period,
            bars,
            start,
            seed,
        } => {
            let start = match start {
                Some(s) => Some(parse_date(&s)?),
                None => None,
            };
            let svc = DataService::new(paths.clone(), &config, specs);
            let info = svc.generate_daily(&instrument, &period, bars, start, seed)?;
            println!("{}", serde_json::to_string_pretty(&info)?);
        }
        Command::Import {
            instrument,
            period,
            csv,
        } => {
            let svc = DataService::new(paths.clone(), &config, specs);
            let info = svc.import_csv(&instrument, &period, &csv)?;
            println!("{}", serde_json::to_string_pretty(&info)?);
        }
        Command::Backtest {
            instrument,
            period,
            strategy,
            fast,
            slow,
            lots,
            entry,
            exit,
            from,
            to,
            initial_balance,
            full,
            report,
            instruments,
        } => {
            let instrument = instrument.unwrap_or_else(|| config.default_instrument.clone());
            let req = BacktestRequest {
                instrument,
                instruments,
                period,
                strategy: parse_strategy(&strategy, fast, slow, lots, entry, exit)?,
                from: from.as_deref().map(parse_date).transpose()?,
                to: to.as_deref().map(parse_date).transpose()?,
                initial_balance,
                slippage_ticks: None,
                max_fill_participation: None,
                margin_discount: None,
                params: HashMap::new(),
                tick: None,
                monte_carlo: None,
            };
            let svc = BacktestService::new(paths.clone(), specs, config);
            let result = svc.run(&req)?;
            if full {
                println!("{}", serde_json::to_string_pretty(&result)?);
            } else {
                println!("{}", serde_json::to_string_pretty(&result.metrics)?);
                println!("成交笔数: {}", result.trades.len());
                println!("拒单记录: {}", result.risk_rejects.len());
            }
            if let Some(path) = report {
                let path = if path.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(path))
                };
                let out = svc.export_report(&req, path)?;
                println!("报告已写入: {}", out.display());
            }
        }
        Command::Report {
            instrument,
            period,
            strategy,
            fast,
            slow,
            lots,
            entry,
            exit,
            from,
            to,
            initial_balance,
            out,
            instruments,
        } => {
            let instrument = instrument.unwrap_or_else(|| config.default_instrument.clone());
            let req = BacktestRequest {
                instrument,
                instruments,
                period,
                strategy: parse_strategy(&strategy, fast, slow, lots, entry, exit)?,
                from: from.as_deref().map(parse_date).transpose()?,
                to: to.as_deref().map(parse_date).transpose()?,
                initial_balance,
                slippage_ticks: None,
                max_fill_participation: None,
                margin_discount: None,
                params: HashMap::new(),
                tick: None,
                monte_carlo: None,
            };
            let svc = BacktestService::new(paths.clone(), specs, config);
            let path = svc.export_report(&req, out)?;
            println!("报告已写入: {}", path.display());
        }
        Command::Quality { instrument, period } => {
            let instrument = instrument.unwrap_or_else(|| config.default_instrument.clone());
            let svc = DataService::new(paths.clone(), &config, specs);
            let report = svc.quality(&instrument, &period)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            if report.ok {
                println!(
                    "检查通过：{} 行 / {} 个交易日，{} 个警告",
                    report.rows,
                    report.trading_days,
                    report.warning_count()
                );
            } else {
                println!(
                    "发现错误：{} 个错误 / {} 个警告",
                    report.error_count(),
                    report.warning_count()
                );
            }
        }
        Command::Optimize {
            instrument,
            period,
            strategy,
            fast,
            slow,
            lots,
            entry,
            exit,
            split,
            top,
        } => {
            let instrument = instrument.unwrap_or_else(|| config.default_instrument.clone());
            let mut grid = ParamGrid::new();
            if matches!(strategy.as_str(), "sma") {
                grid = grid
                    .axis("fast", parse_list(&fast)?)
                    .axis("slow", parse_list(&slow)?);
            } else if matches!(strategy.as_str(), "breakout") {
                grid = grid
                    .axis("entry", parse_list(&fast)?)
                    .axis("exit", parse_list(&slow)?);
            }
            let req = OptimizeRequest {
                base: BacktestRequest {
                    instrument,
                    instruments: Vec::new(),
                    period,
                    strategy: parse_strategy(&strategy, 5, 20, lots, entry, exit)?,
                    from: None,
                    to: None,
                    initial_balance: None,
                    slippage_ticks: None,
                    max_fill_participation: None,
                    margin_discount: None,
                    params: HashMap::new(),
                    tick: None,
                    monte_carlo: None,
                },
                grid,
                split,
                mode: None,
                samples: None,
                seed: None,
                population_size: None,
                generations: None,
                crossover_rate: None,
                mutation_rate: None,
            };
            let backtest = BacktestService::new(paths.clone(), specs, config);
            let response = OptimizationService::new(backtest).run(&req)?;
            println!(
                "组合 {}，耗时 {}ms，成功 {}{}",
                response.combos,
                response.elapsed_ms,
                response.results.len(),
                if split.is_some() {
                    "（walk-forward：按样本外评分）"
                } else {
                    ""
                }
            );
            let fmt_opt = |v: Option<f64>| match v {
                Some(x) => format!("{x:.2}"),
                None => "—".to_string(),
            };
            for (i, r) in response.results.iter().take(top).enumerate() {
                let oos = r
                    .oos_metrics
                    .as_ref()
                    .map(|m| {
                        format!(
                            " | 样本外收益={:>7.2}% 回撤={:>7.2}% 卡玛={}",
                            m.total_return_pct,
                            m.max_drawdown_pct,
                            fmt_opt(m.calmar)
                        )
                    })
                    .unwrap_or_default();
                println!(
                    "#{:>2} fast={:<5} slow={:<5} 样本内收益={:>8.2}% 回撤={:>7.2}% 夏普={} 卡玛={}{}",
                    i + 1,
                    r.params
                        .get("fast")
                        .or_else(|| r.params.get("entry"))
                        .copied()
                        .unwrap_or_default(),
                    r.params
                        .get("slow")
                        .or_else(|| r.params.get("exit"))
                        .copied()
                        .unwrap_or_default(),
                    r.metrics.total_return_pct,
                    r.metrics.max_drawdown_pct,
                    fmt_opt(r.metrics.sharpe),
                    fmt_opt(r.metrics.calmar),
                    oos
                );
            }
        }
        Command::Data => {
            let svc = DataService::new(paths.clone(), &config, specs);
            for dataset in svc.datasets()? {
                println!("{dataset}");
            }
        }
        Command::Strategies => {
            for info in StrategyService::new(paths.clone()).list()? {
                println!("{:<24} {:>6} bytes  {}", info.name, info.bytes, info.path);
            }
        }
    }
    Ok(())
}

fn parse_strategy(
    raw: &str,
    fast: usize,
    slow: usize,
    lots: i64,
    entry: usize,
    exit: usize,
) -> Result<StrategyRef> {
    if let Some(name) = raw.strip_prefix("script:") {
        if name.is_empty() {
            anyhow::bail!("script: 后面需要策略名");
        }
        return Ok(StrategyRef::Script {
            name: name.to_string(),
        });
    }
    match raw {
        "sma" => Ok(StrategyRef::SmaCross { fast, slow, lots }),
        "breakout" => Ok(StrategyRef::Breakout { entry, exit, lots }),
        other => anyhow::bail!("未知策略 {other}，可用：sma、breakout 或 script:<名称>"),
    }
}

fn parse_date(raw: &str) -> Result<chrono::NaiveDate> {
    chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d")
        .with_context(|| format!("日期格式应为 YYYY-MM-DD，收到 {raw}"))
}

fn parse_list(raw: &str) -> Result<Vec<f64>> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.parse::<f64>()
                .with_context(|| format!("不是合法数字: {s}"))
        })
        .collect()
}
