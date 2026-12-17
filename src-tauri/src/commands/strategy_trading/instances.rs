//! 策略实例管理：新增/移除/启停/重载/改参，以及实例配置的持久化与恢复。

#![cfg(feature = "strategy")]

use tauri::State;
use yixin_trader_app::{SessionRequest, StrategyInstanceSpec};
use yixin_trader_engine::StrategyInstanceView;
use yixin_trader_mod_strategy_trading::{load_instance_specs, save_instance_specs, TradingService};

use crate::state::{err, AppState};

/* --------------------------- 策略实例管理 --------------------------- */

/// 实例配置持久化文件：会话启动时自动恢复。
fn instances_file(state: &AppState) -> std::path::PathBuf {
    state.paths.root().join("config").join("instances.json")
}

/// 已保存的实例配置（不依赖运行中的会话）。
fn saved_specs(state: &AppState) -> Vec<StrategyInstanceSpec> {
    load_instance_specs(&instances_file(state))
}

/// 会话订阅清单：主合约 + 自选（UI 带入）+ 已保存实例的合约，去重保序。
///
/// 实例合约自动并入，保证「重启会话后恢复的实例」不会因合约不在清单内被拒；
/// 自选存在前端 localStorage，后端看不到，只能由 UI 启动时带入。
pub(crate) fn session_instruments(state: &AppState, req: &SessionRequest) -> Vec<String> {
    let mut out = req.all_instruments();
    for spec in saved_specs(state) {
        for inst in spec.instruments {
            let inst = inst.trim();
            if !inst.is_empty() && !out.iter().any(|c| c == inst) {
                out.push(inst.to_string());
            }
        }
    }
    out
}

/// 把当前实例配置写入磁盘（add/remove/enable 成功后调用）。
fn persist_instances(state: &AppState, service: &TradingService) -> Result<(), String> {
    save_instance_specs(&instances_file(state), &service.instance_specs()).map_err(err)
}

/// 会话启动时恢复持久化实例：逐条尝试，单条失败只告警不阻断（实现在模块内）。
pub(crate) fn restore_instances(state: &AppState, service: &TradingService) {
    service.restore_instances(
        &instances_file(state),
        &state.registry,
        state.specs(),
        &state.paths,
    );
}

/// 添加策略实例：订阅校验 + 编译策略 + 入引擎，并持久化配置。
#[tauri::command]
pub(crate) fn strategy_instance_add(
    state: State<'_, AppState>,
    spec: StrategyInstanceSpec,
) -> Result<StrategyInstanceView, String> {
    // 转换护栏：原生策略未通过 `yixin-trader compare` 等价性对比前不得上线。
    yixin_trader_mod_strategy_trading::ensure_allowed(&state.paths, &spec.strategy).map_err(err)?;
    let instrument = spec.instruments.first().cloned().unwrap_or_default();
    let strategy = state
        .registry
        .build(&spec.strategy, &instrument, &spec.params, &state.paths)
        .map_err(err)?;
    let guard = state.trading_ref()?;
    let service = guard
        .as_ref()
        .ok_or_else(|| "当前没有运行中的交易会话".to_string())?;
    let view = service
        .add_instance(spec, state.specs(), strategy)
        .map_err(err)?;
    persist_instances(&state, service)?;
    Ok(view)
}

/// 添加「未保存脚本」实例（一键回放）：直接用编辑器内容编译。
///
/// 刻意不写 `instances.json`：重启后没有源码可恢复，持久化只会恢复出空策略。
#[tauri::command]
pub(crate) fn strategy_instance_add_source(
    state: State<'_, AppState>,
    spec: StrategyInstanceSpec,
    source: String,
) -> Result<StrategyInstanceView, String> {
    // 单合约口径：合约由实例清单决定，编译时强制注入脚本参数，不用源码里的默认合约。
    let instrument = spec.instruments.first().cloned().unwrap_or_default();
    let strategy = yixin_trader_mod_strategy_trading::compile_inline(
        &spec.strategy,
        &source,
        &instrument,
        &spec.params,
    )
    .map_err(err)?;
    let guard = state.trading_ref()?;
    let service = guard
        .as_ref()
        .ok_or_else(|| "当前没有运行中的交易会话".to_string())?;
    service
        .add_instance(spec, state.specs(), strategy)
        .map_err(err)
}

/// 移除策略实例：引擎摘除并同步持久化配置。
#[tauri::command]
pub(crate) fn strategy_instance_remove(state: State<'_, AppState>, id: u64) -> Result<(), String> {
    let guard = state.trading_ref()?;
    let service = guard
        .as_ref()
        .ok_or_else(|| "当前没有运行中的交易会话".to_string())?;
    service.remove_instance(id).map_err(err)?;
    persist_instances(&state, service)?;
    Ok(())
}

/// 启停策略实例：禁用后不再接收事件，已有持仓/挂单保持不变。
#[tauri::command]
pub(crate) fn strategy_instance_set_enabled(
    state: State<'_, AppState>,
    id: u64,
    enabled: bool,
) -> Result<(), String> {
    let guard = state.trading_ref()?;
    let service = guard
        .as_ref()
        .ok_or_else(|| "当前没有运行中的交易会话".to_string())?;
    service.set_instance_enabled(id, enabled).map_err(err)?;
    persist_instances(&state, service)?;
    Ok(())
}

/// 热加载实例策略：重新编译并全新初始化（指标重新预热、统计清零）。
///
/// 新策略初始化失败时保留旧策略不变，返回明确错误。
#[tauri::command]
pub(crate) fn strategy_instance_reload(
    state: State<'_, AppState>,
    id: u64,
) -> Result<StrategyInstanceView, String> {
    let guard = state.trading_ref()?;
    let service = guard
        .as_ref()
        .ok_or_else(|| "当前没有运行中的交易会话".to_string())?;
    let spec = service
        .instance_spec(id)
        .ok_or_else(|| format!("策略实例 #{id} 不存在"))?;
    let instrument = spec.instruments.first().cloned().unwrap_or_default();
    let strategy = state
        .registry
        .build(&spec.strategy, &instrument, &spec.params, &state.paths)
        .map_err(err)?;
    service
        .reload_instance(id, strategy, state.registry.describe(&spec.strategy))
        .map_err(err)
}

/// 修改实例参数：按新参数重建策略并热加载，成功后写回持久化配置。
///
/// `params` 与创建实例时同一口径（覆盖表，空表即回到策略默认值）；
/// 重建会重新预热指标并清零实例级统计，与「重载」一致。
#[tauri::command]
pub(crate) fn strategy_instance_set_params(
    state: State<'_, AppState>,
    id: u64,
    params: std::collections::HashMap<String, yixin_core::ParamValue>,
) -> Result<StrategyInstanceView, String> {
    if let Some((k, _)) = params
        .iter()
        .find(|(_, v)| v.as_f64().is_some_and(|n| !n.is_finite()))
    {
        return Err(format!("参数 {k} 的值不是有限数字"));
    }
    let guard = state.trading_ref()?;
    let service = guard
        .as_ref()
        .ok_or_else(|| "当前没有运行中的交易会话".to_string())?;
    let mut spec = service
        .instance_spec(id)
        .ok_or_else(|| format!("策略实例 #{id} 不存在"))?;
    spec.params = params;
    let instrument = spec.instruments.first().cloned().unwrap_or_default();
    let strategy = state
        .registry
        .build(&spec.strategy, &instrument, &spec.params, &state.paths)
        .map_err(err)?;
    // 热加载失败会保留旧策略与旧统计，镜像配置也不动，避免“配置已改、跑的仍是旧参数”。
    let view = service
        .reload_instance(id, strategy, state.registry.describe(&spec.strategy))
        .map_err(err)?;
    service.update_instance_spec(id, spec).map_err(err)?;
    persist_instances(&state, service)?;
    Ok(view)
}

/// 读取已保存的实例配置：会话参数里展示「自动订阅清单」用（无会话也可调用）。
#[tauri::command]
pub(crate) fn saved_instance_specs(state: State<'_, AppState>) -> Vec<StrategyInstanceSpec> {
    saved_specs(&state)
}
