// 由 YiXinFactor 自动生成，请勿手工修改；调整因子请回到因子仓库重新 emit。
// 因子名称: fx_reversal_n20
// 因子表达式: -zscore(close, 20)
// 求值窗口: 20 根（lookback=19，need=lookback+1）
// 信号规则: f > 0 做多；f < 0 做空；|f| <= 0 平仓（回到 0）；其余维持原仓位；f 无效时跳过该根。
// 预热: 20 根（lookback=19，need=lookback+1）
// 样本: CZCE.TA701/1d, bars=137
// 全样本评估: horizon=5 n_obs=113 IC=0.1498 RankIC=0.1788 ICIR=1.2102 年化=-4.51% 夏普=-0.1498 胜率=57.26% 换仓=16 持仓=100.00%

let params = #{
    instrument: "CZCE.TA701",
    lots: 1,
    entry: 0.0,
    exit: 0.0
};
let __pos = 0;

fn __nan() {
    let big = 1e308 * 10.0;
    return big - big;
}

fn __ok(x) {
    return (x * 0.0) == 0.0;
}

fn __neg(a) {
    let out = [];
    for i in 0..a.len() {
        let x = a[i];
        let v = __nan();
        if __ok(x) {
            let r = -x;
            if __ok(r) {
                v = r;
            }
        }
        out.push(v);
    }
    return out;
}

fn __zscore(xs, n) {
    let out = [];
    let len = xs.len();
    for i in 0..len {
        let v = __nan();
        if i + 1 >= n {
            let ok = true;
            let sum = 0.0;
            for j in 0..n {
                let x = xs[i - n + 1 + j];
                if !__ok(x) {
                    ok = false;
                }
                sum += x;
            }
            if ok {
                let mean = sum / (n * 1.0);
                let ss = 0.0;
                for j in 0..n {
                    let d = xs[i - n + 1 + j] - mean;
                    ss += d * d;
                }
                let sd = sqrt(ss / (n * 1.0));
                if sd > 0.0 {
                    let r = (xs[i] - mean) / sd;
                    if __ok(r) {
                        v = r;
                    }
                }
            }
        }
        out.push(v);
    }
    return out;
}

fn on_init(ctx) {
    subscribe(ctx, params.instrument);
    log(ctx, "fx_reversal_n20 已启动");
}

fn on_bar(ctx, bar) {
    let lots = param(ctx, "lots").to_int();
    if lots <= 0 {
        return;
    }
    let need = 20;
    let __s_close = close_series(ctx, need);
    if __s_close.len() < need {
        return;
    }
    let t0 = __zscore(__s_close, 20);
    let t1 = __neg(t0);
    let __f = t1;
    if type_of(__f) != "array" {
        return;
    }
    let f = __f[__f.len() - 1];
    if !__ok(f) {
        return;
    }
    let entry = param(ctx, "entry");
    let exit_p = param(ctx, "exit");
    set_var(ctx, "因子", f);
    if f > entry {
        __pos = 1;
    } else if f < -entry {
        __pos = -1;
    } else if f <= exit_p && f >= -exit_p {
        __pos = 0;
    }
    set_var(ctx, "仓位", __pos);
    let pos = position(ctx, params.instrument);
    if __pos == 1 && pos.long == 0 {
        if pos.short > 0 {
            buy_close(ctx, params.instrument, pos.short);
        }
        buy(ctx, params.instrument, lots);
    } else if __pos == -1 && pos.short == 0 {
        if pos.long > 0 {
            sell_close(ctx, params.instrument, pos.long);
        }
        sell(ctx, params.instrument, lots);
    } else if __pos == 0 {
        if pos.long > 0 {
            sell_close(ctx, params.instrument, pos.long);
        }
        if pos.short > 0 {
            buy_close(ctx, params.instrument, pos.short);
        }
    }
}
