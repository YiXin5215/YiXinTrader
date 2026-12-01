//! Rhai 脚本宿主。
//!
//! 约定（详见 `strategies/*.rhai` 模板）：
//! - 顶层 `let params = #{ ... };` 定义参数，Rust 侧可覆盖（参数扫描）；
//! - 脚本调 `set_var(ctx, "名称", 值)` 上报运行期变量，实例面板只读展示；
//! - 可选函数：`on_init(ctx)`、`on_bar(ctx, bar)`、`on_tick(ctx, tick)`、
//!   `on_order(ctx, order)`、`on_trade(ctx, trade)`、`on_stop(ctx)`；
//! - 安全护栏：`set_max_operations(1_000_000)`，单次回调 > 50ms 记 WARN，
//!   > 500ms 中断当前 bar 并报错。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rhai::{AST, Array, Dynamic, Engine, EvalAltResult, ImmutableString, Map, Scope};
use yixin_core::{Bar, Direction, InstrumentId, Offset, OrderType, Price, Tick};

use crate::ctx::{PositionView, SeriesPoint, StrategyCtx};
use crate::{Result, Strategy, StrategyError};

/// 单次回调耗时告警阈值。
const SLOW_WARN_MS: u128 = 50;
/// 强制中断阈值。
const SLOW_ABORT_MS: u128 = 500;

/// 传给脚本的上下文句柄（Clone 共享同一份状态）。
#[derive(Clone)]
pub struct ScriptCtx(StrategyCtx);

/// 运行期变量存储：按脚本首次上报顺序保留，同名覆盖不改变位置。
type VarStore = Arc<Mutex<Vec<(String, String)>>>;

fn new_var_store() -> VarStore {
    Arc::new(Mutex::new(Vec::new()))
}

pub struct ScriptStrategy {
    name: String,
    source: String,
    engine: Engine,
    ast: AST,
    scope: Scope<'static>,
    param_overrides: HashMap<String, f64>,
    params: HashMap<String, f64>,
    /// 脚本上报的运行期变量；与脚本作用域同生命周期，重载时整体重置。
    vars: VarStore,
    initialized: bool,
}

impl ScriptStrategy {
    pub fn new(
        name: impl Into<String>,
        source: impl Into<String>,
        params: HashMap<String, f64>,
    ) -> Result<Self> {
        let source = source.into();
        let vars = new_var_store();
        let engine = build_engine(vars.clone());
        let ast = engine
            .compile(&source)
            .map_err(|e| StrategyError::Compile(format!("{e}")))?;
        Ok(ScriptStrategy {
            name: name.into(),
            source,
            engine,
            ast,
            scope: Scope::new(),
            param_overrides: params,
            params: HashMap::new(),
            vars,
            initialized: false,
        })
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    fn ensure_init(&mut self, ctx: &mut StrategyCtx) -> Result<()> {
        if self.initialized {
            return Ok(());
        }
        let sc = ScriptCtx(ctx.clone());
        self.scope.push("ctx", sc.clone());
        self.engine
            .run_ast_with_scope(&mut self.scope, &self.ast)
            .map_err(|e| StrategyError::Runtime(format!("顶层代码执行失败: {e}")))?;

        // 合并脚本参数与外部覆盖参数：Map 里保留字符串等非数值项，
        // 只把数值项同步给 Rust 侧的参数快照。
        let mut merged_map: Map = self.scope.get_value::<Map>("params").unwrap_or_default();
        for (k, v) in &self.param_overrides {
            merged_map.insert(k.as_str().into(), num_dynamic(*v));
        }
        let mut merged: HashMap<String, f64> = map_to_params(&merged_map);
        for (k, v) in &self.param_overrides {
            merged.insert(k.clone(), *v);
        }
        ctx.set_params(merged.clone());
        self.params = merged;
        self.scope.push("params", merged_map);

        if let Some(err) = self.call_optional("on_init", (sc,)) {
            return Err(err);
        }
        self.initialized = true;
        Ok(())
    }

    /// 调用可选函数；函数不存在时返回 `None`。
    fn call_optional<A: rhai::FuncArgs>(&mut self, name: &str, args: A) -> Option<StrategyError> {
        match self
            .engine
            .call_fn::<()>(&mut self.scope, &self.ast, name, args)
        {
            Ok(()) => None,
            Err(e) if is_function_not_found(&e, name) => None,
            Err(e) => Some(StrategyError::Runtime(format!("{name} 执行失败: {e}"))),
        }
    }
}

impl Strategy for ScriptStrategy {
    fn name(&self) -> &str {
        &self.name
    }

    fn on_init(&mut self, ctx: &mut StrategyCtx) -> Result<()> {
        self.ensure_init(ctx)
    }

    fn on_bar(&mut self, ctx: &mut StrategyCtx, bar: &Bar) -> Result<()> {
        self.ensure_init(ctx)?;
        let tick_size = ctx.tick_size(&bar.instrument);
        let sc = ScriptCtx(ctx.clone());
        let bar_map = bar_to_map(bar, tick_size);
        let started = Instant::now();
        match self
            .engine
            .call_fn::<()>(&mut self.scope, &self.ast, "on_bar", (sc, bar_map))
        {
            Ok(()) => {}
            Err(e) if is_function_not_found(&e, "on_bar") => {
                return Err(StrategyError::InvalidParam(format!(
                    "脚本缺少 on_bar(ctx, bar) 函数（rhai: {e}）"
                )));
            }
            Err(e) => {
                return Err(StrategyError::Runtime(format!(
                    "on_bar 执行失败 @ {}: {e}",
                    bar.dt
                )));
            }
        }
        let elapsed = started.elapsed().as_millis();
        if elapsed > SLOW_ABORT_MS {
            return Err(StrategyError::Runtime(format!(
                "on_bar 耗时 {elapsed}ms 超过 {SLOW_ABORT_MS}ms，已中断当前 bar"
            )));
        }
        if elapsed > SLOW_WARN_MS {
            tracing::warn!(
                strategy = %self.name,
                dt = %bar.dt,
                elapsed_ms = elapsed,
                "策略回调偏慢"
            );
        }
        Ok(())
    }

    fn on_tick(&mut self, ctx: &mut StrategyCtx, tick: &Tick) -> Result<()> {
        self.ensure_init(ctx)?;
        let tick_size = ctx.tick_size(&tick.instrument);
        let sc = ScriptCtx(ctx.clone());
        let mut map = Map::new();
        map.insert(
            "instrument".into(),
            Dynamic::from(tick.instrument.to_string()),
        );
        map.insert(
            "trading_day".into(),
            Dynamic::from(tick.trading_day.to_string()),
        );
        map.insert("time".into(), Dynamic::from(tick.dt.to_string()));
        map.insert("last".into(), Dynamic::from(tick.last.to_f64(tick_size)));
        map.insert("volume".into(), Dynamic::from(tick.volume));
        map.insert("open_interest".into(), Dynamic::from(tick.open_interest));
        if let Some(err) = self.call_optional("on_tick", (sc, map)) {
            return Err(err);
        }
        Ok(())
    }

    fn on_stop(&mut self, ctx: &mut StrategyCtx) -> Result<()> {
        if !self.initialized {
            return Ok(());
        }
        let sc = ScriptCtx(ctx.clone());
        if let Some(err) = self.call_optional("on_stop", (sc,)) {
            return Err(err);
        }
        Ok(())
    }

    fn params(&self) -> HashMap<String, f64> {
        self.params.clone()
    }

    fn variables(&self) -> Vec<(String, String)> {
        self.vars.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn reload(&mut self, source: &str, params: &HashMap<String, f64>) -> Result<()> {
        let vars = new_var_store();
        let engine = build_engine(vars.clone());
        let ast = engine
            .compile(source)
            .map_err(|e| StrategyError::Compile(format!("{e}")))?;
        self.engine = engine;
        self.ast = ast;
        self.source = source.to_string();
        self.scope = Scope::new();
        self.param_overrides = params.clone();
        self.params.clear();
        self.vars = vars;
        self.initialized = false;
        Ok(())
    }
}

/* ------------------------- 组合脚本（多品种） ------------------------- */

/// 编译脚本并判断是否为组合脚本：定义了 `on_bars(ctx, bars)` 即按组合层驱动。
///
/// 编译失败直接返回 [`StrategyError::Compile`]，与实际加载行为一致——
/// 调用方可以先跑本函数分流，再构造对应宿主，不产生二次编译开销的问题
/// 只在分流处多一次编译，脚本都很小、成本可忽略。
pub fn is_portfolio_script(source: &str) -> Result<bool> {
    let engine = Engine::new();
    let ast = engine
        .compile(source)
        .map_err(|e| StrategyError::Compile(format!("{e}")))?;
    Ok(ast
        .iter_functions()
        .any(|f| f.name.to_string() == "on_bars"))
}

/// Rhai 组合脚本宿主：多品种组合层的脚本入口。
///
/// 脚本约定（详见 `strategies/*.rhai` 模板）：
/// - 顶层 `let params = #{ ... };` 定义参数，Rust 侧可覆盖；
/// - 可选函数：`on_init(ctx)`、`on_stop(ctx)`；
/// - 必填函数：`on_bars(ctx, bars)`——`bars` 为该对齐时点的全品种快照，
///   元素结构与单合约脚本的 `bar` 相同（`instrument`/`time`/`open`/`high`/
///   `low`/`close`/`volume` 等），可 `for bar in bars { ... }` 遍历；
/// - 跨品种下单直接用 `ctx.buy("SHFE.rb", lots)` / `ctx.sell(...)` 等
///   既有函数；对齐闸门与缺腿策略由 [`crate::portfolio::PortfolioAdapter`] 控制。
pub struct ScriptPortfolioStrategy {
    name: String,
    engine: Engine,
    ast: AST,
    scope: Scope<'static>,
    param_overrides: HashMap<String, f64>,
    params: HashMap<String, f64>,
    initialized: bool,
}

impl ScriptPortfolioStrategy {
    pub fn new(
        name: impl Into<String>,
        source: impl Into<String>,
        params: HashMap<String, f64>,
    ) -> Result<Self> {
        let source = source.into();
        let engine = build_engine(new_var_store());
        let ast = engine
            .compile(&source)
            .map_err(|e| StrategyError::Compile(format!("{e}")))?;
        if !ast
            .iter_functions()
            .any(|f| f.name.to_string() == "on_bars")
        {
            return Err(StrategyError::Compile(
                "组合脚本必须定义 on_bars(ctx, bars) 函数".into(),
            ));
        }
        Ok(ScriptPortfolioStrategy {
            name: name.into(),
            engine,
            ast,
            scope: Scope::new(),
            param_overrides: params,
            params: HashMap::new(),
            initialized: false,
        })
    }

    /// 与 [`ScriptStrategy::ensure_init`] 同口径：首次调用执行顶层代码、
    /// 合并参数并回调可选的 `on_init`。
    fn ensure_init(&mut self, ctx: &mut StrategyCtx) -> Result<()> {
        if self.initialized {
            return Ok(());
        }
        let sc = ScriptCtx(ctx.clone());
        self.scope.push("ctx", sc.clone());
        self.engine
            .run_ast_with_scope(&mut self.scope, &self.ast)
            .map_err(|e| StrategyError::Runtime(format!("顶层代码执行失败: {e}")))?;

        let mut merged_map: Map = self.scope.get_value::<Map>("params").unwrap_or_default();
        for (k, v) in &self.param_overrides {
            merged_map.insert(k.as_str().into(), num_dynamic(*v));
        }
        let mut merged: HashMap<String, f64> = map_to_params(&merged_map);
        for (k, v) in &self.param_overrides {
            merged.insert(k.clone(), *v);
        }
        ctx.set_params(merged.clone());
        self.params = merged;
        self.scope.push("params", merged_map);

        if let Some(err) = self.call_optional("on_init", (sc,)) {
            return Err(err);
        }
        self.initialized = true;
        Ok(())
    }

    fn call_optional<A: rhai::FuncArgs>(&mut self, name: &str, args: A) -> Option<StrategyError> {
        match self
            .engine
            .call_fn::<()>(&mut self.scope, &self.ast, name, args)
        {
            Ok(()) => None,
            Err(e) if is_function_not_found(&e, name) => None,
            Err(e) => Some(StrategyError::Runtime(format!("{name} 执行失败: {e}"))),
        }
    }
}

impl crate::PortfolioStrategy for ScriptPortfolioStrategy {
    fn name(&self) -> &str {
        &self.name
    }

    fn on_init(&mut self, ctx: &mut crate::PortfolioCtx) -> Result<()> {
        self.ensure_init(ctx.inner_mut())
    }

    fn on_bars(
        &mut self,
        ctx: &mut crate::PortfolioCtx,
        snapshot: &crate::BarSnapshot,
    ) -> Result<()> {
        let inner = ctx.inner_mut();
        self.ensure_init(inner)?;
        let sc = ScriptCtx(inner.clone());
        // 快照转脚本数组：按合约代码顺序（BTreeMap），每腿结构与单合约 bar 一致。
        let bars: Array = snapshot
            .iter()
            .map(|(id, bar)| Dynamic::from(bar_to_map(bar, inner.tick_size(id))))
            .collect();
        let started = Instant::now();
        self.engine
            .call_fn::<()>(&mut self.scope, &self.ast, "on_bars", (sc, bars))
            .map_err(|e| {
                StrategyError::Runtime(format!("on_bars 执行失败 @ {}: {e}", snapshot.dt))
            })?;
        let elapsed = started.elapsed().as_millis();
        if elapsed > SLOW_ABORT_MS {
            return Err(StrategyError::Runtime(format!(
                "on_bars 耗时 {elapsed}ms 超过 {SLOW_ABORT_MS}ms，已中断当前快照"
            )));
        }
        if elapsed > SLOW_WARN_MS {
            tracing::warn!(
                strategy = %self.name,
                dt = %snapshot.dt,
                elapsed_ms = elapsed,
                "组合脚本回调偏慢"
            );
        }
        Ok(())
    }

    fn on_stop(&mut self, ctx: &mut crate::PortfolioCtx) -> Result<()> {
        if !self.initialized {
            return Ok(());
        }
        let sc = ScriptCtx(ctx.inner_mut().clone());
        if let Some(err) = self.call_optional("on_stop", (sc,)) {
            return Err(err);
        }
        Ok(())
    }

    fn params(&self) -> HashMap<String, f64> {
        self.params.clone()
    }
}

/// 只把「被调用的顶层函数本身不存在」当作可忽略，避免掩盖脚本内部的调用错误。
fn is_function_not_found(e: &EvalAltResult, name: &str) -> bool {
    match e {
        EvalAltResult::ErrorFunctionNotFound(sig, _) => {
            let head = sig.split('(').next().unwrap_or(sig).trim();
            head == name
        }
        _ => false,
    }
}

fn build_engine(vars: VarStore) -> Engine {
    let mut engine = Engine::new();
    // 脚本死循环护栏：默认无限制会把引擎永久挂死。
    let _ = engine.set_max_operations(1_000_000);
    // 放宽表达式嵌套上限：Rhai 默认值会让较长的字符串插值/条件链误报
    // "Expression exceeds maximum complexity"。
    engine.set_max_expr_depths(128, 64);
    engine.register_type_with_name::<ScriptCtx>("Ctx");

    engine.register_fn("log", |ctx: &mut ScriptCtx, msg: ImmutableString| {
        ctx.0.log(msg.to_string());
    });
    engine.register_fn("subscribe", |ctx: &mut ScriptCtx, sym: ImmutableString| {
        if let Ok(id) = sym.parse::<InstrumentId>() {
            ctx.0.subscribe(id);
        } else {
            ctx.0.log(format!("subscribe 参数非法: {sym}"));
        }
    });
    engine.register_fn("trading_day", |ctx: &mut ScriptCtx| -> ImmutableString {
        ctx.0.trading_day().to_string().into()
    });
    engine.register_fn("time", |ctx: &mut ScriptCtx| -> ImmutableString {
        ctx.0.now().to_string().into()
    });
    engine.register_fn(
        "param",
        |ctx: &mut ScriptCtx, name: ImmutableString| -> f64 { ctx.0.param(&name) },
    );
    engine.register_fn("params", |ctx: &mut ScriptCtx| -> Map {
        params_to_map(&ctx.0.params())
    });
    // 运行期变量：脚本上报的观测值，实例面板只读展示，不参与调参与持久化。
    {
        let vars = vars.clone();
        engine.register_fn(
            "set_var",
            move |_ctx: &mut ScriptCtx, name: ImmutableString, value: Dynamic| {
                let text = dynamic_text(&value);
                let mut vars = vars.lock().unwrap_or_else(|e| e.into_inner());
                match vars.iter_mut().find(|(k, _)| k == name.as_str()) {
                    Some(slot) => slot.1 = text,
                    None => vars.push((name.to_string(), text)),
                }
            },
        );
    }
    engine.register_fn(
        "position",
        |ctx: &mut ScriptCtx, sym: ImmutableString| -> Map {
            match sym.parse::<InstrumentId>() {
                Ok(id) => position_to_map(&ctx.0.position(&id)),
                Err(_) => Map::new(),
            }
        },
    );
    engine.register_fn("account", |ctx: &mut ScriptCtx| -> Map {
        let a = ctx.0.account();
        let mut m = Map::new();
        m.insert("balance".into(), Dynamic::from(a.balance.yuan()));
        m.insert("equity".into(), Dynamic::from(a.equity.yuan()));
        m.insert("available".into(), Dynamic::from(a.available.yuan()));
        m.insert("margin".into(), Dynamic::from(a.margin.yuan()));
        m.insert("realized_pnl".into(), Dynamic::from(a.realized_pnl.yuan()));
        m.insert("commission".into(), Dynamic::from(a.commission.yuan()));
        m
    });
    engine.register_fn("close_series", |ctx: &mut ScriptCtx, n: i64| -> Array {
        let Some(id) = ctx.0.current_instrument() else {
            return Array::new();
        };
        ctx.0
            .close_series(&id, n.max(0) as usize)
            .into_iter()
            .map(Dynamic::from)
            .collect()
    });
    engine.register_fn("high_series", |ctx: &mut ScriptCtx, n: i64| -> Array {
        let Some(id) = ctx.0.current_instrument() else {
            return Array::new();
        };
        ctx.0
            .high_series(&id, n.max(0) as usize)
            .into_iter()
            .map(Dynamic::from)
            .collect()
    });
    engine.register_fn("low_series", |ctx: &mut ScriptCtx, n: i64| -> Array {
        let Some(id) = ctx.0.current_instrument() else {
            return Array::new();
        };
        ctx.0
            .low_series(&id, n.max(0) as usize)
            .into_iter()
            .map(Dynamic::from)
            .collect()
    });
    engine.register_fn("open_series", |ctx: &mut ScriptCtx, n: i64| -> Array {
        let Some(id) = ctx.0.current_instrument() else {
            return Array::new();
        };
        ctx.0
            .open_series(&id, n.max(0) as usize)
            .into_iter()
            .map(Dynamic::from)
            .collect()
    });
    engine.register_fn("volume_series", |ctx: &mut ScriptCtx, n: i64| -> Array {
        let Some(id) = ctx.0.current_instrument() else {
            return Array::new();
        };
        ctx.0
            .volume_series(&id, n.max(0) as usize)
            .into_iter()
            .map(Dynamic::from)
            .collect()
    });
    engine.register_fn("bar_at", |ctx: &mut ScriptCtx, offset: i64| -> Map {
        let Some(id) = ctx.0.current_instrument() else {
            return Map::new();
        };
        ctx.0
            .bar_at(&id, offset.max(0) as usize)
            .map(|p| point_to_map(&p, &id))
            .unwrap_or_default()
    });
    engine.register_fn("current_bar", |ctx: &mut ScriptCtx| -> Map {
        let Some(id) = ctx.0.current_instrument() else {
            return Map::new();
        };
        ctx.0
            .bar_at(&id, 0)
            .map(|p| point_to_map(&p, &id))
            .unwrap_or_default()
    });

    register_order_fns(&mut engine);

    // 指标函数
    engine.register_fn("ind_sma", |values: Array, period: i64| -> f64 {
        let v = array_to_f64(&values);
        crate::indicators::sma(&v, period.max(0) as usize).unwrap_or(f64::NAN)
    });
    engine.register_fn("ind_ema", |values: Array, period: i64| -> f64 {
        let v = array_to_f64(&values);
        crate::indicators::ema(&v, period.max(0) as usize).unwrap_or(f64::NAN)
    });
    engine.register_fn("ind_rsi", |values: Array, period: i64| -> f64 {
        let v = array_to_f64(&values);
        crate::indicators::rsi(&v, period.max(0) as usize).unwrap_or(f64::NAN)
    });
    engine.register_fn("ind_highest", |values: Array, period: i64| -> f64 {
        let v = array_to_f64(&values);
        crate::indicators::highest(&v, period.max(0) as usize).unwrap_or(f64::NAN)
    });
    engine.register_fn("ind_lowest", |values: Array, period: i64| -> f64 {
        let v = array_to_f64(&values);
        crate::indicators::lowest(&v, period.max(0) as usize).unwrap_or(f64::NAN)
    });
    engine.register_fn("ind_atr", |ctx: &mut ScriptCtx, period: i64| -> f64 {
        let Some(id) = ctx.0.current_instrument() else {
            return f64::NAN;
        };
        let n = period.max(1) as usize + 1;
        let highs = ctx.0.high_series(&id, n);
        let lows = ctx.0.low_series(&id, n);
        let closes = ctx.0.close_series(&id, n);
        crate::indicators::atr(&highs, &lows, &closes, period.max(1) as usize).unwrap_or(f64::NAN)
    });
    engine.register_fn("ind_boll", |values: Array, period: i64, k: f64| -> Map {
        let v = array_to_f64(&values);
        match crate::indicators::boll(&v, period.max(0) as usize, k) {
            Some((mid, up, low)) => {
                let mut m = Map::new();
                m.insert("mid".into(), Dynamic::from(mid));
                m.insert("upper".into(), Dynamic::from(up));
                m.insert("lower".into(), Dynamic::from(low));
                m
            }
            None => Map::new(),
        }
    });
    engine.register_fn("ind_wma", |values: Array, period: i64| -> f64 {
        let v = array_to_f64(&values);
        crate::indicators::wma(&v, period.max(0) as usize).unwrap_or(f64::NAN)
    });
    engine.register_fn("ind_stddev", |values: Array, period: i64| -> f64 {
        let v = array_to_f64(&values);
        crate::indicators::stddev(&v, period.max(0) as usize).unwrap_or(f64::NAN)
    });
    engine.register_fn("ind_roc", |values: Array, period: i64| -> f64 {
        let v = array_to_f64(&values);
        crate::indicators::roc(&v, period.max(0) as usize).unwrap_or(f64::NAN)
    });
    engine.register_fn(
        "ind_macd",
        |values: Array, fast: i64, slow: i64, signal: i64| -> Map {
            let v = array_to_f64(&values);
            match crate::indicators::macd(
                &v,
                fast.max(1) as usize,
                slow.max(1) as usize,
                signal.max(1) as usize,
            ) {
                Some((dif, dea, hist)) => {
                    let mut m = Map::new();
                    m.insert("dif".into(), Dynamic::from(dif));
                    m.insert("dea".into(), Dynamic::from(dea));
                    m.insert("hist".into(), Dynamic::from(hist));
                    m
                }
                None => Map::new(),
            }
        },
    );
    engine.register_fn("ind_donchian", |ctx: &mut ScriptCtx, period: i64| -> Map {
        let Some(id) = ctx.0.current_instrument() else {
            return Map::new();
        };
        let n = period.max(1) as usize;
        let highs = ctx.0.high_series(&id, n);
        let lows = ctx.0.low_series(&id, n);
        match crate::indicators::donchian(&highs, &lows, n) {
            Some((upper, lower)) => {
                let mut m = Map::new();
                m.insert("upper".into(), Dynamic::from(upper));
                m.insert("lower".into(), Dynamic::from(lower));
                m
            }
            None => Map::new(),
        }
    });
    engine.register_fn(
        "ind_kdj",
        |ctx: &mut ScriptCtx, period: i64, k_smooth: i64, d_smooth: i64| -> Map {
            let Some(id) = ctx.0.current_instrument() else {
                return Map::new();
            };
            let n = period.max(1) as usize;
            let highs = ctx.0.high_series(&id, n);
            let lows = ctx.0.low_series(&id, n);
            let closes = ctx.0.close_series(&id, n);
            match crate::indicators::kdj(
                &highs,
                &lows,
                &closes,
                n,
                k_smooth.max(1) as usize,
                d_smooth.max(1) as usize,
            ) {
                Some((k, d, j)) => {
                    let mut m = Map::new();
                    m.insert("k".into(), Dynamic::from(k));
                    m.insert("d".into(), Dynamic::from(d));
                    m.insert("j".into(), Dynamic::from(j));
                    m
                }
                None => Map::new(),
            }
        },
    );
    engine.register_fn("ind_cci", |ctx: &mut ScriptCtx, period: i64| -> f64 {
        let Some(id) = ctx.0.current_instrument() else {
            return f64::NAN;
        };
        let n = period.max(1) as usize;
        let highs = ctx.0.high_series(&id, n);
        let lows = ctx.0.low_series(&id, n);
        let closes = ctx.0.close_series(&id, n);
        crate::indicators::cci(&highs, &lows, &closes, n).unwrap_or(f64::NAN)
    });
    engine.register_fn("ind_vwap", |ctx: &mut ScriptCtx, period: i64| -> f64 {
        let Some(id) = ctx.0.current_instrument() else {
            return f64::NAN;
        };
        let n = period.max(1) as usize;
        let highs = ctx.0.high_series(&id, n);
        let lows = ctx.0.low_series(&id, n);
        let closes = ctx.0.close_series(&id, n);
        let volumes = ctx.0.volume_series(&id, n);
        crate::indicators::vwap(&highs, &lows, &closes, &volumes, n).unwrap_or(f64::NAN)
    });

    /* ------------------------- 趋势与摆动扩展指标 ------------------------- */
    engine.register_fn("ind_mom", |values: Array, period: i64| -> f64 {
        let v = array_to_f64(&values);
        crate::indicators::mom(&v, period.max(0) as usize).unwrap_or(f64::NAN)
    });
    engine.register_fn("ind_willr", |ctx: &mut ScriptCtx, period: i64| -> f64 {
        let Some(id) = ctx.0.current_instrument() else {
            return f64::NAN;
        };
        let n = period.max(1) as usize;
        let highs = ctx.0.high_series(&id, n);
        let lows = ctx.0.low_series(&id, n);
        let closes = ctx.0.close_series(&id, n);
        crate::indicators::willr(&highs, &lows, &closes, n).unwrap_or(f64::NAN)
    });
    engine.register_fn("ind_adx", |ctx: &mut ScriptCtx, period: i64| -> Map {
        let Some(id) = ctx.0.current_instrument() else {
            return Map::new();
        };
        let n = (period.max(1) as usize) * 2 + 1;
        let highs = ctx.0.high_series(&id, n);
        let lows = ctx.0.low_series(&id, n);
        let closes = ctx.0.close_series(&id, n);
        match crate::indicators::adx(&highs, &lows, &closes, period.max(1) as usize) {
            Some((adx, pdi, mdi)) => {
                let mut m = Map::new();
                m.insert("adx".into(), Dynamic::from(adx));
                m.insert("plus_di".into(), Dynamic::from(pdi));
                m.insert("minus_di".into(), Dynamic::from(mdi));
                m
            }
            None => Map::new(),
        }
    });
    engine.register_fn(
        "ind_stoch",
        |ctx: &mut ScriptCtx, period: i64, k_smooth: i64, d_smooth: i64| -> Map {
            let Some(id) = ctx.0.current_instrument() else {
                return Map::new();
            };
            let n =
                period.max(1) as usize + (k_smooth.max(1) as usize) + (d_smooth.max(1) as usize);
            let highs = ctx.0.high_series(&id, n);
            let lows = ctx.0.low_series(&id, n);
            let closes = ctx.0.close_series(&id, n);
            match crate::indicators::stoch(
                &highs,
                &lows,
                &closes,
                period.max(1) as usize,
                k_smooth.max(1) as usize,
                d_smooth.max(1) as usize,
            ) {
                Some((k, d)) => {
                    let mut m = Map::new();
                    m.insert("k".into(), Dynamic::from(k));
                    m.insert("d".into(), Dynamic::from(d));
                    m
                }
                None => Map::new(),
            }
        },
    );
    engine.register_fn("ind_obv", |ctx: &mut ScriptCtx, n: i64| -> f64 {
        let Some(id) = ctx.0.current_instrument() else {
            return f64::NAN;
        };
        let k = n.max(2) as usize;
        let closes = ctx.0.close_series(&id, k);
        let volumes = ctx.0.volume_series(&id, k);
        crate::indicators::obv(&closes, &volumes).unwrap_or(f64::NAN)
    });
    engine.register_fn("ind_corr", |a: Array, b: Array, period: i64| -> f64 {
        let (x, y) = (array_to_f64(&a), array_to_f64(&b));
        crate::indicators::corr(&x, &y, period.max(0) as usize).unwrap_or(f64::NAN)
    });
    engine.register_fn("ind_beta", |a: Array, b: Array, period: i64| -> f64 {
        let (x, y) = (array_to_f64(&a), array_to_f64(&b));
        crate::indicators::beta(&x, &y, period.max(0) as usize).unwrap_or(f64::NAN)
    });
    // 序列输出：EMA/ATR 整条曲线（用于画带、ATR 倍数止损等）。
    engine.register_fn("ind_ema_series", |values: Array, period: i64| -> Array {
        let v = array_to_f64(&values);
        crate::indicators::ema_series(&v, period.max(1) as usize)
            .into_iter()
            .map(Dynamic::from)
            .collect()
    });
    engine.register_fn(
        "ind_atr_series",
        |ctx: &mut ScriptCtx, period: i64| -> Array {
            let Some(id) = ctx.0.current_instrument() else {
                return Array::new();
            };
            let n = period.max(1) as usize + 1;
            let highs = ctx.0.high_series(&id, n);
            let lows = ctx.0.low_series(&id, n);
            let closes = ctx.0.close_series(&id, n);
            crate::indicators::atr_series(&highs, &lows, &closes, period.max(1) as usize)
                .into_iter()
                .map(Dynamic::from)
                .collect()
        },
    );

    /* ------------------------- 仓位 sizing ------------------------- */
    engine.register_fn(
        "risk_lots",
        |equity: f64, risk_pct: f64, entry: f64, stop: f64, multiplier: f64| -> i64 {
            crate::sizing::risk_lots(equity, risk_pct, entry, stop, multiplier)
        },
    );
    engine.register_fn(
        "vol_target_lots",
        |equity: f64,
         target_vol: f64,
         realized_vol: f64,
         price: f64,
         multiplier: f64,
         max_lots: i64|
         -> i64 {
            crate::sizing::vol_target_lots(
                equity,
                target_vol,
                realized_vol,
                price,
                multiplier,
                max_lots,
            )
        },
    );

    engine
}

fn register_order_fns(engine: &mut Engine) {
    engine.register_fn(
        "buy",
        |ctx: &mut ScriptCtx, sym: ImmutableString, lots: i64| {
            place(
                ctx,
                &sym,
                lots,
                Direction::Buy,
                Offset::Open,
                OrderType::Market,
                None,
                None,
                None,
                None,
                None,
            );
        },
    );
    engine.register_fn(
        "buy",
        |ctx: &mut ScriptCtx, sym: ImmutableString, lots: i64, opts: Map| {
            place_with_opts(ctx, &sym, lots, Direction::Buy, Offset::Open, &opts);
        },
    );
    engine.register_fn(
        "sell",
        |ctx: &mut ScriptCtx, sym: ImmutableString, lots: i64| {
            place(
                ctx,
                &sym,
                lots,
                Direction::Sell,
                Offset::Open,
                OrderType::Market,
                None,
                None,
                None,
                None,
                None,
            );
        },
    );
    engine.register_fn(
        "sell",
        |ctx: &mut ScriptCtx, sym: ImmutableString, lots: i64, opts: Map| {
            place_with_opts(ctx, &sym, lots, Direction::Sell, Offset::Open, &opts);
        },
    );
    engine.register_fn(
        "sell_close",
        |ctx: &mut ScriptCtx, sym: ImmutableString, lots: i64| {
            place(
                ctx,
                &sym,
                lots,
                Direction::Sell,
                Offset::Close,
                OrderType::Market,
                None,
                None,
                None,
                None,
                None,
            );
        },
    );
    engine.register_fn(
        "sell_close",
        |ctx: &mut ScriptCtx, sym: ImmutableString, lots: i64, opts: Map| {
            place_with_opts(ctx, &sym, lots, Direction::Sell, Offset::Close, &opts);
        },
    );
    engine.register_fn(
        "buy_close",
        |ctx: &mut ScriptCtx, sym: ImmutableString, lots: i64| {
            place(
                ctx,
                &sym,
                lots,
                Direction::Buy,
                Offset::Close,
                OrderType::Market,
                None,
                None,
                None,
                None,
                None,
            );
        },
    );
    engine.register_fn(
        "buy_close",
        |ctx: &mut ScriptCtx, sym: ImmutableString, lots: i64, opts: Map| {
            place_with_opts(ctx, &sym, lots, Direction::Buy, Offset::Close, &opts);
        },
    );
}

fn place_with_opts(
    ctx: &mut ScriptCtx,
    sym: &str,
    lots: i64,
    direction: Direction,
    offset: Offset,
    opts: &Map,
) {
    let kind = map_get(opts, "type")
        .and_then(|d| d.clone().try_cast::<ImmutableString>())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "market".to_string());
    let price = map_get(opts, "price").and_then(dynamic_to_f64);
    let stop_price = map_get(opts, "stop_price").and_then(dynamic_to_f64);
    // 移动止损回撤距离（tick 数）：type=stop 且携带 trailing_ticks 时为移动止损单。
    let trailing = map_get(opts, "trailing_ticks").and_then(|d| d.clone().try_cast::<i64>());
    // GTD 有效期（Unix 时间戳秒）：到期未成交自动撤销。
    let expire_ts = map_get(opts, "valid_until_ts").and_then(|d| d.clone().try_cast::<i64>());
    // 冰山单可见量（手）：成交一批后同价补挂下一批。
    let display_qty = map_get(opts, "display_qty").and_then(|d| d.clone().try_cast::<i64>());
    // trailing_ticks 非法值直接拒绝：移动止损回撤距离必须为正。
    if matches!(trailing, Some(t) if t <= 0) {
        ctx.0.log("trailing_ticks 必须大于 0");
        return;
    }
    if matches!(display_qty, Some(d) if d <= 0) {
        ctx.0.log("display_qty 必须大于 0");
        return;
    }
    if let Some(ts) = expire_ts {
        if chrono::DateTime::from_timestamp(ts, 0).is_none() {
            ctx.0.log("valid_until_ts 非法（Unix 时间戳秒）");
            return;
        }
    }
    let id = match sym.parse::<InstrumentId>() {
        Ok(id) => id,
        Err(_) => {
            ctx.0.log(format!("下单合约代码非法: {sym}"));
            return;
        }
    };
    // 价格统一换算成 tick 整数后交给 place 做统一校验。
    let tick_price = price.map(|p| ctx.0.price_from_f64(&id, p));
    let tick_stop = stop_price.map(|p| ctx.0.price_from_f64(&id, p));
    let order_type = match kind.as_str() {
        "market" => OrderType::Market,
        "limit" => OrderType::Limit,
        // 止损：触发后转市价。
        "stop" => OrderType::Stop,
        // 止损限价：触发后按 price 挂限价。
        "stop_limit" => OrderType::StopLimit,
        "fak" => OrderType::FAK,
        "fok" => OrderType::FOK,
        other => {
            ctx.0.log(format!(
                "不支持的委托类型: {other}（可选 market/limit/stop/stop_limit/fak/fok）"
            ));
            return;
        }
    };
    place(
        ctx,
        sym,
        lots,
        direction,
        offset,
        order_type,
        tick_price,
        tick_stop,
        trailing,
        expire_ts,
        display_qty,
    );
}

#[allow(clippy::too_many_arguments)]
fn place(
    ctx: &mut ScriptCtx,
    sym: &str,
    lots: i64,
    direction: Direction,
    offset: Offset,
    order_type: OrderType,
    price: Option<Price>,
    stop_price: Option<Price>,
    trailing: Option<i64>,
    expire_ts: Option<i64>,
    display_qty: Option<i64>,
) {
    if lots <= 0 {
        ctx.0.log(format!("下单手数非法: {lots}"));
        return;
    }
    let instrument = match sym.parse::<InstrumentId>() {
        Ok(id) => id,
        Err(_) => {
            ctx.0.log(format!("下单合约代码非法: {sym}"));
            return;
        }
    };
    if order_type.needs_limit_price() && price.is_none() {
        ctx.0.log("限价单必须提供 price");
        return;
    }
    if order_type.is_conditional() && stop_price.is_none() {
        ctx.0.log("条件单必须提供 stop_price");
        return;
    }
    let mut req = yixin_core::OrderRequest {
        instrument,
        direction,
        offset,
        price: if order_type == OrderType::Market {
            None
        } else {
            price
        },
        trailing_ticks: trailing,
        valid_until: expire_ts
            .and_then(|ts| chrono::DateTime::from_timestamp(ts, 0))
            .map(|dt| dt.naive_utc()),
        qty: lots,
        order_type,
        stop_price,
        combo: None,
        algo: None,
        display_qty: None,
    };
    // 冰山单：可见量 < 总量时才生效，等于总量时与普通限价单一致。
    if let Some(d) = display_qty.filter(|d| *d > 0) {
        req = req.with_display_qty(d as u64);
    }
    ctx.0.push_order(req);
}

fn map_get<'a>(m: &'a Map, key: &str) -> Option<&'a Dynamic> {
    m.iter().find(|(k, _)| k.as_str() == key).map(|(_, v)| v)
}

fn dynamic_to_f64(d: &Dynamic) -> Option<f64> {
    d.clone()
        .try_cast::<f64>()
        .or_else(|| d.clone().try_cast::<i64>().map(|v| v as f64))
}

fn array_to_f64(a: &Array) -> Vec<f64> {
    a.iter().filter_map(dynamic_to_f64).collect()
}

fn map_to_params(m: &Map) -> HashMap<String, f64> {
    m.iter()
        .filter_map(|(k, v)| dynamic_to_f64(v).map(|f| (k.to_string(), f)))
        .collect()
}

fn params_to_map(params: &HashMap<String, f64>) -> Map {
    let mut m = Map::new();
    for (k, v) in params {
        m.insert(k.as_str().into(), num_dynamic(*v));
    }
    m
}

/// 整数值保持 int，脚本里 `params.lots` 才能直接当手数用。
fn num_dynamic(v: f64) -> Dynamic {
    if v.fract() == 0.0 && v.abs() < i64::MAX as f64 {
        Dynamic::from(v as i64)
    } else {
        Dynamic::from(v)
    }
}

/// `set_var` 的变量展示文本：整数原样输出，浮点保留 4 位小数并去尾零。
fn dynamic_text(value: &Dynamic) -> String {
    if let Some(i) = value.clone().try_cast::<i64>() {
        return i.to_string();
    }
    if let Some(f) = value.clone().try_cast::<f64>() {
        return crate::fmt_num(f);
    }
    value.to_string()
}

fn position_to_map(p: &PositionView) -> Map {
    let mut m = Map::new();
    m.insert("long".into(), Dynamic::from(p.long));
    m.insert("short".into(), Dynamic::from(p.short));
    m.insert("qty".into(), Dynamic::from(p.long + p.short));
    m.insert("avg_price".into(), Dynamic::from(p.avg_price()));
    m.insert("avg_price_long".into(), Dynamic::from(p.avg_price_long));
    m.insert("avg_price_short".into(), Dynamic::from(p.avg_price_short));
    m
}

fn point_to_map(p: &SeriesPoint, id: &InstrumentId) -> Map {
    let mut m = Map::new();
    m.insert("instrument".into(), Dynamic::from(id.to_string()));
    m.insert("time".into(), Dynamic::from(p.dt.to_string()));
    m.insert("open".into(), Dynamic::from(p.open));
    m.insert("high".into(), Dynamic::from(p.high));
    m.insert("low".into(), Dynamic::from(p.low));
    m.insert("close".into(), Dynamic::from(p.close));
    m.insert("volume".into(), Dynamic::from(p.volume));
    m
}

fn bar_to_map(bar: &Bar, tick_size: f64) -> Map {
    let mut m = Map::new();
    m.insert(
        "instrument".into(),
        Dynamic::from(bar.instrument.to_string()),
    );
    m.insert(
        "trading_day".into(),
        Dynamic::from(bar.trading_day.to_string()),
    );
    m.insert("time".into(), Dynamic::from(bar.dt.to_string()));
    m.insert("datetime".into(), Dynamic::from(bar.dt.to_string()));
    m.insert("open".into(), Dynamic::from(bar.open.to_f64(tick_size)));
    m.insert("high".into(), Dynamic::from(bar.high.to_f64(tick_size)));
    m.insert("low".into(), Dynamic::from(bar.low.to_f64(tick_size)));
    m.insert("close".into(), Dynamic::from(bar.close.to_f64(tick_size)));
    m.insert("volume".into(), Dynamic::from(bar.volume));
    m.insert("open_interest".into(), Dynamic::from(bar.open_interest));
    m.insert("is_bullish".into(), Dynamic::from(bar.is_bullish()));
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use yixin_core::{Account, Money};

    fn make_bar(px: f64) -> Bar {
        let d = NaiveDate::from_ymd_opt(2026, 11, 13).unwrap();
        let p = Price::from_f64(px, 1.0);
        Bar::new(
            "SHFE.rb2601".parse().unwrap(),
            d,
            d.and_hms_opt(9, 1, 0).unwrap(),
            p,
            p,
            p,
            p,
            100,
            1000,
        )
    }

    const SRC: &str = r#"
let params = #{ lots: 1, entry: 3000.0 };
fn on_init(ctx) {
    ctx.log("script init");
    ctx.subscribe("SHFE.rb2601");
}
fn on_bar(ctx, bar) {
    if bar.close > params.entry {
        ctx.buy("SHFE.rb2601", params.lots, #{ type: "market" });
    }
}
"#;

    #[test]
    fn script_runs_and_queues_order() {
        let mut s = ScriptStrategy::new("t", SRC, HashMap::new()).unwrap();
        let mut ctx = StrategyCtx::new();
        s.on_init(&mut ctx).unwrap();
        ctx.begin_bar(
            &make_bar(3050.0),
            &[],
            Account::new(Money::from_yuan(100_000.0)),
        );
        s.on_bar(&mut ctx, &make_bar(3050.0)).unwrap();
        let orders = ctx.drain_orders();
        assert_eq!(orders.len(), 1);
        assert_eq!(orders[0].qty, 1);
        assert_eq!(orders[0].order_type, OrderType::Market);
        assert_eq!(orders[0].direction, Direction::Buy);
        assert!(s.params().contains_key("entry"));
    }

    #[test]
    fn script_params_can_be_overridden() {
        let overrides = HashMap::from([("entry".to_string(), 4000.0), ("lots".to_string(), 3.0)]);
        let mut s = ScriptStrategy::new("t", SRC, overrides).unwrap();
        let mut ctx = StrategyCtx::new();
        ctx.begin_bar(
            &make_bar(3050.0),
            &[],
            Account::new(Money::from_yuan(100_000.0)),
        );
        s.on_bar(&mut ctx, &make_bar(3050.0)).unwrap();
        assert!(ctx.drain_orders().is_empty(), "被覆盖的入场阈值不应触发");
        assert_eq!(s.params()["lots"], 3.0);
    }

    #[test]
    fn invalid_source_is_compile_error() {
        assert!(matches!(
            ScriptStrategy::new("bad", "fn on_bar( {", HashMap::new()),
            Err(StrategyError::Compile(_))
        ));
    }

    #[test]
    fn string_interpolation_compiles() {
        let src = r#"
let params = #{ lots: 2 };
fn on_bar(ctx, bar) {
    log(ctx, `close=${bar.close} lots=${params.lots}`);
}
"#;
        let mut s = ScriptStrategy::new("interp", src, HashMap::new()).unwrap();
        let mut ctx = StrategyCtx::new();
        let bar = make_bar(3000.0);
        ctx.begin_bar(&bar, &[], Account::new(Money::from_yuan(100_000.0)));
        s.on_bar(&mut ctx, &bar).unwrap();
        assert!(ctx.take_logs().iter().any(|l| l.contains("close=")));
    }

    #[test]
    fn script_reports_variables_via_set_var() {
        let src = r#"
fn on_bar(ctx, bar) {
    set_var(ctx, "快线", 12.3456);
    set_var(ctx, "手数", 3);
    set_var(ctx, "状态", "就绪");
}
"#;
        let mut s = ScriptStrategy::new("vars", src, HashMap::new()).unwrap();
        let mut ctx = StrategyCtx::new();
        let bar = make_bar(3000.0);
        ctx.begin_bar(&bar, &[], Account::new(Money::from_yuan(100_000.0)));
        s.on_bar(&mut ctx, &bar).unwrap();
        let vars = s.variables();
        let get = |name: &str| {
            vars.iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.as_str())
                .unwrap_or("")
        };
        assert_eq!(get("快线"), "12.3456");
        assert_eq!(get("手数"), "3");
        assert_eq!(get("状态"), "就绪");
    }

    #[test]
    fn script_can_use_extended_indicators() {
        let src = r#"
let params = #{ lots: 1 };
fn on_bar(ctx, bar) {
    let closes = ctx.close_series(60);
    let m = ind_macd(closes, 12, 26, 9);
    let d = ctx.ind_donchian(20);
    let k = ctx.ind_kdj(9, 3, 3);
    let c = ctx.ind_cci(14);
    let v = ctx.ind_vwap(20);
    if m.hist > 0.0 && d.upper > 0.0 && k.k > 0.0 && c > -1000.0 && v > 0.0 {
        ctx.buy("SHFE.rb2601", params.lots);
    }
}
"#;
        let mut s = ScriptStrategy::new("ind", src, HashMap::new()).unwrap();
        let mut ctx = StrategyCtx::new();
        for i in 0..40 {
            let bar = make_bar(3000.0 + i as f64);
            ctx.begin_bar(&bar, &[], Account::new(Money::from_yuan(100_000.0)));
            s.on_bar(&mut ctx, &bar).unwrap();
        }
    }

    #[test]
    fn script_can_place_stop_orders_via_opts() {
        let src = r#"
fn on_bar(ctx, bar) {
    ctx.buy("SHFE.rb2601", 1, #{ type: "stop", stop_price: bar.close + 10.0 });
    ctx.sell_close("SHFE.rb2601", 1, #{ type: "stop_limit", stop_price: bar.close - 5.0, price: bar.close - 8.0 });
    ctx.buy_close("SHFE.rb2601", 1, #{ type: "fok", price: bar.close });
    ctx.sell("SHFE.rb2601", 1, #{ type: "fak", price: bar.close + 1.0 });
}
"#;
        let mut s = ScriptStrategy::new("stop", src, HashMap::new()).unwrap();
        let mut ctx = StrategyCtx::new();
        let bar = make_bar(3000.0);
        ctx.begin_bar(&bar, &[], Account::new(Money::from_yuan(100_000.0)));
        s.on_bar(&mut ctx, &bar).unwrap();
        let orders = ctx.drain_orders();
        assert_eq!(orders.len(), 4);
        assert_eq!(orders[0].order_type, OrderType::Stop);
        assert_eq!(orders[0].direction, Direction::Buy);
        assert_eq!(orders[0].stop_price, Some(Price(3010)));
        assert_eq!(orders[0].price, None, "触发后转市价，不应携带限价");
        assert_eq!(orders[1].order_type, OrderType::StopLimit);
        assert_eq!(orders[1].stop_price, Some(Price(2995)));
        assert_eq!(orders[1].price, Some(Price(2992)));
        assert_eq!(orders[2].order_type, OrderType::FOK);
        assert_eq!(orders[2].price, Some(Price(3000)));
        assert_eq!(orders[3].order_type, OrderType::FAK);
        assert_eq!(orders[3].direction, Direction::Sell);
    }

    #[test]
    fn script_rejects_stop_without_stop_price() {
        let src = r#"
fn on_bar(ctx, bar) {
    ctx.buy("SHFE.rb2601", 1, #{ type: "stop" });
    ctx.buy("SHFE.rb2601", 1, #{ type: "limit" });
}
"#;
        let mut s = ScriptStrategy::new("bad-stop", src, HashMap::new()).unwrap();
        let mut ctx = StrategyCtx::new();
        let bar = make_bar(3000.0);
        ctx.begin_bar(&bar, &[], Account::new(Money::from_yuan(100_000.0)));
        s.on_bar(&mut ctx, &bar).unwrap();
        assert!(ctx.drain_orders().is_empty());
        let logs = ctx.take_logs().join("\n");
        assert!(logs.contains("条件单必须提供 stop_price"), "{logs}");
        assert!(logs.contains("限价单必须提供 price"), "{logs}");
    }

    #[test]
    fn script_can_use_sizing_and_new_indicators() {
        let src = r#"
fn on_bar(ctx, bar) {
    let lots = risk_lots(100000.0, 0.01, bar.close, bar.close - 20.0, 10.0);
    let m = ctx.ind_adx(14);
    let s = ctx.ind_stoch(9, 3, 3);
    let r = ctx.ind_willr(14);
    let o = ctx.ind_obv(30);
    let atr_s = ctx.ind_atr_series(14);
    let ema_s = ind_ema_series(ctx.close_series(30), 10);
    let c = ind_corr(ctx.close_series(30), ctx.close_series(30), 10);
    if m.adx > 25.0 && s.k > 50.0 && r <= 0.0 && o > 0.0 && atr_s.len() > 0
        && ema_s.len() > 0 && c > 0.9 && lots > 0 {
        ctx.buy("SHFE.rb2601", lots);
    }
}
"#;
        let mut s = ScriptStrategy::new("sizing", src, HashMap::new()).unwrap();
        let mut ctx = StrategyCtx::new();
        for i in 0..60 {
            let bar = make_bar(3000.0 + i as f64);
            ctx.begin_bar(&bar, &[], Account::new(Money::from_yuan(100_000.0)));
            s.on_bar(&mut ctx, &bar).unwrap();
        }
        let orders = ctx.drain_orders();
        assert!(
            !orders.is_empty(),
            "sizing + 新指标齐全的单边上行应产生开仓单"
        );
        // 风险预算手数：1% × 10 万 ÷ (20 × 10) = 5 手。
        assert_eq!(orders[0].qty, 5);
    }

    #[test]
    fn infinite_loop_is_stopped_by_operation_limit() {
        let src = r#"
fn on_bar(ctx, bar) {
    let x = 0;
    while true { x += 1; }
}
"#;
        let mut s = ScriptStrategy::new("loop", src, HashMap::new()).unwrap();
        let mut ctx = StrategyCtx::new();
        ctx.begin_bar(&make_bar(3000.0), &[], Account::new(Money::ZERO));
        let r = s.on_bar(&mut ctx, &make_bar(3000.0));
        assert!(matches!(r, Err(StrategyError::Runtime(_))));
    }

    /* ------------------------- 组合脚本 ------------------------- */

    const PORTFOLIO_SRC: &str = r#"
fn on_init(ctx) {
    ctx.subscribe("SHFE.rb2601");
    ctx.subscribe("SHFE.hc2601");
}
fn on_bars(ctx, bars) {
    let n = 0;
    for bar in bars {
        n += 1;
        set_var(ctx, "腿数", n);
    }
    // 两腿都在同一时点才下单（对齐闸门由适配层保证，这里再做一次显式检查）。
    if n == 2 {
        ctx.buy("SHFE.rb2601", 1);
        ctx.sell("SHFE.hc2601", 1);
    }
}
"#;

    fn make_leg_bar(id: &str, close: i64) -> Bar {
        let d = NaiveDate::from_ymd_opt(2026, 11, 13).unwrap();
        let p = Price(close);
        Bar::new(
            id.parse().unwrap(),
            d,
            d.and_hms_opt(9, 1, 0).unwrap(),
            p,
            p,
            p,
            p,
            100,
            1000,
        )
    }

    #[test]
    fn portfolio_script_drives_both_legs_when_aligned() {
        use crate::portfolio::PortfolioAdapter;
        let mut s = ScriptPortfolioStrategy::new("pf", PORTFOLIO_SRC, HashMap::new()).unwrap();
        let mut adapter = PortfolioAdapter::new(s);
        let mut ctx = StrategyCtx::new();
        adapter.on_init(&mut ctx).unwrap();
        let account = Account::new(Money::from_yuan(100_000.0));
        // 缺腿：只喂 rb，不应产生订单。
        ctx.begin_bar(&make_leg_bar("SHFE.rb2601", 3000), &[], account);
        adapter
            .on_bar(&mut ctx, &make_leg_bar("SHFE.rb2601", 3000))
            .unwrap();
        assert!(ctx.drain_orders().is_empty(), "缺腿时不应下单");
        // 双腿同刻到齐：两腿各下一单。
        ctx.begin_bar(&make_leg_bar("SHFE.hc2601", 3400), &[], account);
        adapter
            .on_bar(&mut ctx, &make_leg_bar("SHFE.hc2601", 3400))
            .unwrap();
        let orders = ctx.drain_orders();
        assert_eq!(orders.len(), 2);
        assert_eq!(orders[0].instrument.to_string(), "rb2601");
        assert_eq!(orders[0].direction, Direction::Buy);
        assert_eq!(orders[1].instrument.to_string(), "hc2601");
        assert_eq!(orders[1].direction, Direction::Sell);
    }

    #[test]
    fn portfolio_script_params_can_be_overridden() {
        use crate::portfolio::PortfolioAdapter;
        let src = r#"
let params = #{ lots: 2 };
fn on_bars(ctx, bars) {
    ctx.buy("SHFE.rb2601", params.lots);
}
"#;
        let overrides = HashMap::from([("lots".to_string(), 3.0)]);
        let mut s = ScriptPortfolioStrategy::new("pf", src, overrides).unwrap();
        let mut adapter = PortfolioAdapter::new(s);
        let mut ctx = StrategyCtx::new();
        adapter.on_init(&mut ctx).unwrap();
        let account = Account::new(Money::from_yuan(100_000.0));
        ctx.begin_bar(&make_leg_bar("SHFE.rb2601", 3000), &[], account);
        adapter
            .on_bar(&mut ctx, &make_leg_bar("SHFE.rb2601", 3000))
            .unwrap();
        let orders = ctx.drain_orders();
        assert_eq!(orders.len(), 1);
        assert_eq!(orders[0].qty, 3, "参数覆盖应生效");
    }

    #[test]
    fn portfolio_script_requires_on_bars() {
        let src = r#"
fn on_bar(ctx, bar) { }
"#;
        assert!(matches!(
            ScriptPortfolioStrategy::new("bad", src, HashMap::new()),
            Err(StrategyError::Compile(_))
        ));
    }

    #[test]
    fn is_portfolio_script_detects_on_bars() {
        assert!(is_portfolio_script("fn on_bars(ctx, bars) { }").unwrap());
        assert!(!is_portfolio_script("fn on_bar(ctx, bar) { }").unwrap());
        assert!(matches!(
            is_portfolio_script("fn on_bars( {"),
            Err(StrategyError::Compile(_))
        ));
    }
}
