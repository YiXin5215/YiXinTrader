# 陷阱清单（CTP / 回测 / 数据）

按「踩过就会亏钱」的优先级排列。本项目里每一节都对应一处实现，改动相关代码前先读这里。

## 1. CTP 登录与结算确认

- `OnFrontConnected` 后必须先 `ReqAuthenticate`（有 AppID/AuthCode 时），成功后才能 `ReqUserLogin`。顺序错会得到 `CTP:不合法的登录`。
- 登录成功后**必须** `ReqSettlementInfoConfirm`，否则 `ReqOrderInsert` 一律返回「未确认结算单」。断线重连后也要重新确认（SimNow 每天重启前置）。
- 只有 `OnRspSettlementInfoConfirm` 回来才算就绪；本地用 `settle_confirmed` 标记。
- 登录前 `ReqSettlementInfoConfirm` 会失败，需要重试；本项目在回调里做了一次确认 + 失败日志。

## 2. 交易日与时间

- CTP 的 `TradingDay` 是**交易日**，`ActionDay` 是**自然日**。夜盘 21:00 后两者不同：
  - 行情时间优先用 `ActionDay` 拼 `UpdateTime`（否则 23:00 的 tick 会被记成前一天）；
  - 交易日、平今判定、结算用 `TradingDay`。
- 不要把 `Local::now()` 当作行情时间，回放历史数据会全错。
- 周五夜盘归属下周一（`TradingCalendar` 已处理），`settle()` 只在交易日切换时调用。

## 3. 平今 / 平昨

- 上期所（SHFE/INE）必须区分平今与平昨；其他交易所 `Close` 即可。用错报单会返回 `CTP:平仓量超过持仓量`。
- 平今手续费通常是开仓的数倍（见 `instruments.toml` 的 `commission_close_today`），忽略它会让日内策略回测收益虚高。
- 日内先开后平：`close_today_first = true` 时优先消耗今仓。

## 4. 报单引用（OrderRef）

- `OrderRef` 在同一交易日内必须唯一，且**重启后不能从头开始**，否则会与历史委托撞号被柜台拒单。
- 本项目按交易日持久化到 `data/orders/order_ref.json`（12 位定宽），交易日变化时重置。
- `OrderSysID` 只有交易所接受后才有，撤单必须带它（或本地时间 + 报单引用，视柜台）。

## 5. 查询限流

- `ReqQryTradingAccount` / `ReqQryInvestorPosition` / `ReqQryOrder` 官方限制约 **1 秒 1 次**，超频会返回 `CTP:查询未就绪` 甚至被断开。
- 本项目 `QueryGate`：3 秒超时、在途请求合并、超时自动补发；不要在回调里直接递归查询。

## 6. 断线重连

- 行情/交易前置都可能断；重连后需要重新认证、登录、结算确认、查询持仓。
- 断线期间本地状态可能失真，`OrderStatus::Unknown` 表示「需要以柜台查询结果覆盖」，不要当作已撤单。
- 停止引擎时会自动撤掉所有活动委托，避免无人值守留下裸单。

## 7. 价格与 tick

- 所有内部价格都是 tick 整数（`Price(i64)`），只在展示与名义价值计算时乘回 `tick_size`。
- 浮点价格直接比较会导致「差 1 tick 没成交」；`Price::from_f64` 已做四舍五入。
- 不同合约 tick 不同（rb=1、au=0.02、IF=0.2），未知合约按 1.0 兜底仅用于展示，**不能用于成交判断**——`submit` 缺规格时直接拒单。

## 8. 涨跌停

- 市价单在涨跌停板上会无法成交或全部成交在板上；回测里成交价被钳制在当日涨跌停内。
- 连续同方向涨跌停时，撮合结果与真实排队位置差异很大，回测收益偏高要打折看待。

## 9. 回测禁止未来函数

- 信号只用 `close_series(n)` 里**不含当前 bar** 的历史值（脚本模板里 `prev` 的构造就是为此）。
- 成交发生在下一根开盘，不允许「当根收盘价成交」。
- 参数优化时每个组合独立重建策略实例，避免上下文串味。

## 10. 数据与复权

- `BarStore` 路径 `data/bars/<合约>/<周期>/<年份>.parquet`，追加写入按 `dt` 去重排序。
- 换月合约价格不连续，直接跨月回测会凭空产生跳空盈亏；需要连续合约时用 `continuous` 模块拼接。
- CSV 导入的缺失工作日通过 `Coverage.missing_weekdays` 暴露，先确认数据完整再做绩效归因。

## 11. 脚本策略

- 单次回调超过 50ms 记 WARN，超过 500ms 中断当前 bar；死循环由 `set_max_operations(1_000_000)` 兜底。
- 脚本参数统一走 `param(ctx, "name").to_int()/to_float()`（Rhai 的 `params` 里都是 f64）。
- 保存脚本前会编译一次，语法错误不会落盘。

## 12. 本地条件单与 FAK/FOK

- CTP 柜台不支持通用条件单，Stop/StopLimit 只存在于引擎本地内存；会话停止或跨交易日会失效（与 CTP 当日委托一致）。
- 实盘会话会把条件单原子写入 `data/orders/<账户>/conditional.json`（临时文件 + rename），启动时按同一交易日恢复；恢复后首个行情事件若已跨日则整批撤销，不要把快照当成长期挂单。
- 移动止损每个 tick 都会改触发价，快照写入做了 1 秒节流；进程被强杀时至多丢失最近 1 秒的价格移动，不会丢失整张条件单。
- FAK/FOK 在 CTP 里不是价格类型，而是 `TimeCondition=IOC` + `VolumeCondition`：FAK = IOC + AV，FOK = IOC + CV（`MinVolume` 必须等于委托量）。回测/模拟盘的即时撮合与柜台 IOC 语义一致，但交易所是否支持依品种而异，被拒时看 `OnRspOrderInsert` 错误。

## 13. 桌面端长任务与取消

- Tauri 的同步 command 默认在 IPC 主线程执行，回测、优化、数据导入/质检这类耗时操作会把窗口卡住。必须声明为 `async` 并放到 `spawn_blocking`，否则界面在跑完前一直无响应。
- 回测取消标志（`AppState.backtest_cancel`）**每次启动前必须复位**；引擎在进度回调中收到 `false` 立即返回 `EngineError::Cancelled`，前端应把「已取消」当正常结束，不弹错误条。
- 进度事件是全局广播：只在回测页挂载时订阅，页面卸载时 `unlisten`，避免切页后仍收到旧任务的进度。

## 14. 前端行情重渲染与推送限流

- 不要把全量行情快照放进 `App` 的 `useState`：一条 tick 会重渲染整棵组件树，切页时还会重建订阅、丢最新价/盘口/逐笔。行情状态应放模块级 store，页面用选择器只订阅需要的切片。
- 选择器返回新数组/对象时要做内容比较并复用旧引用，否则每次都判定为变化，细粒度订阅失效。
- 行情推送限流必须**按合约分别计时**。用一个全局时间戳会让多合约互相挤掉，行情快时部分自选几分钟不刷新。

