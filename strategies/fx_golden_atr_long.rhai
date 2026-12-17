// 由 YiXinFactor 自动生成，请勿手工修改；调整因子请回到因子仓库重新 emit。
// 因子名称: fx_golden_atr_long
// 因子表达式: max((sma(close, 5) - sma(close, 20)) / atr(14), 0.0)
// 求值窗口: 20 根（lookback=19，need=lookback+1）
// 信号规则: f > 0 做多；f < 0 做空；|f| <= 0 平仓（回到 0）；其余维持原仓位；f 无效时跳过该根。
// 预热: 20 根（lookback=19，need=lookback+1）
// 样本: CZCE.TA701/1d, bars=137
// 全样本评估: horizon=5 n_obs=113 IC=-0.1957 RankIC=-0.2046 ICIR=-1.9315 年化=21.58% 夏普=0.8516 胜率=32.48% 换仓=7 持仓=67.52%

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

fn __fill(c, n) {
    let out = [];
    for i in 0..n {
        out.push(c);
    }
    return out;
}

fn __sub(a, b) {
    let out = [];
    for i in 0..a.len() {
        let x = a[i];
        let y = b[i];
        let v = __nan();
        if __ok(x) && __ok(y) {
            let r = x - y;
            if __ok(r) {
                v = r;
            }
        }
        out.push(v);
    }
    return out;
}

fn __div(a, b) {
    let out = [];
    for i in 0..a.len() {
        let x = a[i];
        let y = b[i];
        let v = __nan();
        if __ok(x) && __ok(y) && y != 0.0 {
            let r = x / y;
            if __ok(r) {
                v = r;
            }
        }
        out.push(v);
    }
    return out;
}

fn __max2(a, b) {
    let out = [];
    for i in 0..a.len() {
        let x = a[i];
        let y = b[i];
        let v = __nan();
        if __ok(x) && __ok(y) {
            let r = x;
            if y > r {
                r = y;
            }
            v = r;
        }
        out.push(v);
    }
    return out;
}

fn __sma(xs, n) {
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
                let r = sum / (n * 1.0);
                if __ok(r) {
                    v = r;
                }
            }
        }
        out.push(v);
    }
    return out;
}

fn __atr(hs, ls, cs, n) {
    let len = hs.len();
    let trs = [];
    for i in 0..len {
        let tr = __nan();
        if i >= 1 {
            let h = hs[i];
            let l = ls[i];
            let c = cs[i];
            let pc = cs[i - 1];
            if __ok(h) && __ok(l) && __ok(c) && __ok(pc) {
                let a = h - l;
                let b = h - pc;
                if b < 0.0 {
                    b = -b;
                }
                let d = l - pc;
                if d < 0.0 {
                    d = -d;
                }
                let t = a;
                if b > t {
                    t = b;
                }
                if d > t {
                    t = d;
                }
                if __ok(t) && t >= 0.0 {
                    tr = t;
                }
            }
        }
        trs.push(tr);
    }
    let out = [];
    for i in 0..len {
        let v = __nan();
        if i + 1 >= n {
            let ok = true;
            let sum = 0.0;
            for j in 0..n {
                let x = trs[i - n + 1 + j];
                if !__ok(x) {
                    ok = false;
                }
                sum += x;
            }
            if ok {
                let r = sum / (n * 1.0);
                if __ok(r) {
                    v = r;
                }
            }
        }
        out.push(v);
    }
    return out;
}

fn on_init(ctx) {
    subscribe(ctx, params.instrument);
    log(ctx, "fx_golden_atr_long 已启动");
}

fn on_bar(ctx, bar) {
    let lots = param(ctx, "lots").to_int();
    if lots <= 0 {
        return;
    }
    let need = 20;
    let __s_high = high_series(ctx, need);
    if __s_high.len() < need {
        return;
    }
    let __s_low = low_series(ctx, need);
    if __s_low.len() < need {
        return;
    }
    let __s_close = close_series(ctx, need);
    if __s_close.len() < need {
        return;
    }
    let t0 = __sma(__s_close, 5);
    let t1 = __sma(__s_close, 20);
    let t2 = __sub(t0, t1);
    let t3 = __atr(__s_high, __s_low, __s_close, 14);
    let t4 = __div(t2, t3);
    let t5 = __fill(0.0, need);
    let t6 = __max2(t4, t5);
    let __f = t6;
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
