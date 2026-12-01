//! 策略参数覆盖工具：扫参结果按 key 覆盖请求里的静态参数。
//!
//! 回测与实盘实例共用同一套覆盖规则，避免「回测里怎么跑、实盘就怎么跑」出现口径漂移。

use std::collections::HashMap;

/// 正整数参数覆盖（窗口、快慢周期）。
pub fn param_usize(params: &HashMap<String, f64>, key: &str) -> Option<usize> {
    params
        .get(key)
        .filter(|v| v.is_finite() && **v >= 0.0)
        .map(|v| *v as usize)
}

/// 扫参覆盖：`params[key]` 有限且通过 `ok` 校验时生效，否则回落到请求里的静态值。
///
/// 优化器给的越界值（如负的止损阈值）不报错而是忽略，避免整轮网格因一个组合失败而中断。
pub fn over(
    params: &HashMap<String, f64>,
    key: &str,
    fallback: f64,
    ok: impl Fn(f64) -> bool,
) -> f64 {
    params
        .get(key)
        .copied()
        .filter(|v| v.is_finite() && ok(*v))
        .unwrap_or(fallback)
}

/// 计数类覆盖（bar 数、窗口），允许 0（表示关闭）。
pub fn over_count(params: &HashMap<String, f64>, key: &str, fallback: usize) -> usize {
    over(params, key, fallback as f64, |v| v >= 0.0) as usize
}

/// 手数覆盖：只接受正整数。
pub fn over_lots(params: &HashMap<String, f64>, key: &str, fallback: i64) -> i64 {
    over(params, key, fallback as f64, |v| v >= 1.0) as i64
}

/// 整型覆盖（滑点 tick、A 腿手数上限），允许 0。
pub fn over_i64(params: &HashMap<String, f64>, key: &str, fallback: i64) -> i64 {
    over(params, key, fallback as f64, |v| v >= 0.0) as i64
}

/// 阈值覆盖：`min` 为下界（价差阈值可为 0，开仓阈值必须为正）。
pub fn over_min(params: &HashMap<String, f64>, key: &str, fallback: f64, min: f64) -> f64 {
    over(params, key, fallback, |v| v >= min)
}

/// 布尔覆盖：非 0.0 视为真（扫参网格只能给数值）。
pub fn over_bool(params: &HashMap<String, f64>, key: &str, fallback: bool) -> bool {
    params.get(key).map(|v| *v != 0.0).unwrap_or(fallback)
}
