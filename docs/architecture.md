# 架构说明

## 分层

```
apps/strategy → src-tauri / cli   ← 装配壳：把业务模块登记到策略工厂注册表，再注入回测与实盘
  ├── mod-strategy-trading    ← 策略管理 / 回测 / 优化 / 实盘 / 合规
  ├── app (yixin-app)         ← 框架：配置 / DTO / 路径 / 数据服务 / Module 与工厂注册表
  ├── engine (yixin-engine)   ← 撮合、账户簿、回测、绩效、优化、实盘事件循环
  │     ├── strategy          ← Strategy trait / StrategyCtx / 指标 / Rhai 宿主
  │     ├── risk              ← 事前风控
  │     ├── gateway-ctp       ← CTP 行情/交易网关（feature 门控）
  │     └── data              ← Parquet 存储、合约规格
  └── core (yixin-core)       ← 基础类型，无业务依赖
```

依赖方向严格单向：`core` 不认识任何上层；`engine` 通过 `SpecSource` / `OrderRouter` / `Strategy` 三个 trait 与外部解耦。业务模块只依赖框架与引擎，`app` 不认识具体业务模块；新增模块只需新建 crate 并在壳层 `build_registry()` 中登记一行。

### 依赖规则

- **只允许上层依赖下层**：`apps/strategy → src-tauri/cli → mod-* → app → engine → {strategy, risk, data} → core`。
- **`app` 不得依赖 `gateway-ctp` 与任何 `mod-*`**：它是装配与契约层，不认识具体柜台与业务模块。网关错误在模块边界转换为 `AppError::External`，不再内嵌 `GatewayError`。
- **`mod-*` 之间禁止生产依赖**：跨模块协作一律经由 `app::dto` 的请求/响应契约与 `strategy::Strategy` 抽象；模块之间仅保留测试用 `dev-dependencies`，不进入发布依赖图。
- **壳层只做装配**：解析命令、组装配置、登记模块、转发事件；交易所规则等业务判断必须下沉到 `core`，不能在命令层硬编码。
- **状态单一来源**：壳层 `AppState` 不再各存一份合约规格与交易日历，统一委托 `DataHub`；`AppConfig → LiveConfig` 的映射在 `yixin_app::live_config`，命令层只传请求覆盖值。
- **模块只能通过公开 API 操作其他模块**：实盘模块通过 `LiveEngine` 的 `snapshot/place/cancel` 等方法协作，不直接修改其内部状态。

## 模块职责与调用关系

| Crate | 单一职责 | 对外契约 |
| --- | --- | --- |
| `core` | 领域类型、枚举、错误、交易规则（交易所市价单/平今平昨） | `InstrumentId`、`Order*`、`Position`、`OrderRouter`、`SpecSource` |
| `data` | Parquet 存储、合约规格、数据质量、重采样 | `BarStore`、`TickStore`、`InstrumentSpecs`、`quality` |
| `strategy` | 策略 trait、上下文、指标、Rhai 宿主 | `Strategy`、`StrategyCtx`、`indicators` |
| `risk` | 事前风控与预算 | `RiskEngine`、`RiskLimits` |
| `engine` | 撮合、账户簿、回测、绩效、实盘事件循环、模拟网关 | `Backtest`、`LiveEngine`、`sim::SimRouter`、`OrderRouter` 实现 |
| `gateway-ctp` | CTP 行情/交易适配（feature 门控） | `MdGateway`、`TdGateway` |
| `app` | 配置、DTO 契约、路径、数据服务、模块/工厂注册表 | `AppConfig`、`BacktestRequest`、`DataService`、`DataHub`、`live_config`、`Module` |
| `mod-strategy-trading` | 策略管理、回测/优化/回放、实盘会话、合规对账、平仓计划、实例持久化 | `StrategyTradingModule`、`close_legs`、`load/save_instance_specs`、`journal_index`、`session::spawn_replay` |
| `src-tauri` | 共享桌面壳（Tauri 2 lib）：命令、`AppState`、事件转发、模块注册 | `run()`、`shared_handler`、`AppState` |
| `apps/strategy` | 策略交易应用入口：Tauri 2 薄壳，独立 workspace 并链接 `src-tauri` | `yixintrader-strategy` 可执行文件 |
| `cli` | 命令行入口 | `yixin` 可执行文件 |

调用关系（生产依赖）：

```
apps/strategy ─→ { src-tauri, mod-strategy-trading, app }
src-tauri ─┬─→ mod-strategy-trading ─┐
           └─→ app ──────────────────┴─→ engine ─→ { strategy, risk, data } ─→ core
cli ─→ app ─→ engine
gateway-ctp ─→ core
```

### 跨模块通信契约

- **请求/响应**：统一使用 `app::dto` 中的 `BacktestRequest`、`OptimizeRequest`、`SessionRequest`、`DataResponse` 等；模块不得自定义平行结构。
- **策略种类**：`StrategyRef` 是唯一事实来源，`kind()` 供工厂注册表分发，`legs()` 供数据加载、行情订阅与报告统一取双腿；新增策略只改枚举与所属工厂。
- **参数覆盖**：扫参/实盘实例的参数覆盖统一走 `app::strategy_params`（`param_usize`、`over_count/over_lots/over_i64/over_min/over_bool`），模块不得手写解析。
- **JSONL 流水**：成交（`journal.rs`）、委托（`order_journal.rs`）、合规（`compliance.rs`）共用 `read_jsonl / append_jsonl / jsonl_day_path / jsonl_days` 四个助手；一行一条记录、按 `<YYYYMMDD>.jsonl` 切日、损坏行读取端跳过。
- **错误边界**：`AppError` 只表达应用层错误；`DataError/StrategyError/EngineError` 通过 `From` 归一，`GatewayError` 由调用模块显式转换。
- **禁止项**：跨 crate 直接访问私有字段、绕过 `DataService/LiveEngine` 公开方法读写内部文件、在命令层 match 交易所代码或实现平仓拆腿/实例恢复等业务规则。

### DataService 内部结构

`yixin_app::services::data` 按职责拆分为子模块，外部 API 不变：

| 子模块 | 职责 |
| --- | --- |
| `import` | 模拟生成、CSV 导入、在线历史（新浪/东财）、东财合约清单（带缓存） |
| `export` | 数据集导出 CSV / Parquet |
| `maintain` | 质量体检、数据集删除、清库、遗留周期清理 |
| `query` | K 线读取与周期合成（`bars_for`/`market_bars`/`datasets`/`describe`） |
| `continuous` | 主力连续拼接与合约发现 |
| `tick` | tick 落盘统计与查询 |
| `readiness` | 数据就绪度预检（`readiness`/`ensure_ready`） |
| `hub` | `DataHub` 全局中枢（路径/规格/日历/修订号/tick 攒批） |

### 资金口径分层

- **账本权威**：`engine::account_book::AccountBook` 是唯一入账点（手续费、保证金、平今、浮动盈亏以成交回报为准）。


## 三个关键抽象

| 抽象 | 作用 | 实现 |
| --- | --- | --- |
| `SpecSource` | 查询合约规格（tick、乘数、保证金、手续费、小节） | `InstrumentSpecs`、`SimpleSpecs` |
| `OrderRouter` | 下单/撤单出口 | `TdGateway`（CTP）、`SimRouter`（`engine::sim`，内存撮合） |
| `Strategy` | 策略回调 | `SmaCrossStrategy`、`BreakoutStrategy`、`ScriptStrategy`（Rhai） |

回测与实盘复用同一套 `AccountBook`、`RiskEngine`、`StrategyCtx`，差别只在：

1. 行情来源：回测一次性切片 vs 实盘事件流；
2. 成交来源：回测内部撮合 vs 柜台回报（`OrderUpdate`）。

因此「模拟盘跑通」意味着回测的成交假设是可实现的。

## 数据流

```
CTP Md ──Tick──┐
               ├─→ LiveEngine::on_event ─→ StrategyCtx ─→ Strategy::on_bar/on_tick
Bar 回放 ──────┘                                   │
                                                   ├─→ ctx.drain_orders()
                                                   ▼
                                              submit() ─→ 风控 ─→ OrderRouter
                                                                      │
                       OrderUpdate / Trade ←───────────────────────────┘
                              │
                              ▼
                    AccountBook.apply_fill（唯一入账点）
```

资金口径：网关只保证 `OrderUpdate.filled_qty`（累计成交量）与成交价正确，**手续费、平今、保证金、浮动盈亏全部由引擎计算**。`Event::Trade` 只转发给策略，不重复入账。

## 交易日模型

- `TradingCalendar::trading_day_of(ts)`：夜盘（21:00 之后）归属**下一交易日**，周五夜盘归属下周一。
- 交易日切换时：`AccountBook.set_day` 今仓转昨仓、`RiskEngine.roll_day` 重置日内计数（报单/撤单/日盈亏熔断）。
- 绩效指标全部按交易日聚合（夏普 252 交易日年化），不使用自然日。

## 撮合规则（回测与 SimRouter 一致）

1. 策略在 T 根收盘时下单 → 挂到 `pending`；
2. T+1 根开盘价撮合：市价单按开盘价 ± 滑点成交；
3. 限价单：买单 `open <= limit` 成交，卖单 `open >= limit` 成交，否则挂单等待；
4. 成交价被钳制在当日涨跌停内；
5. 收盘强平（回测可选）按最后收盘价成交。

`SimRouter` 独立于 `engine::live`（`engine/src/sim.rs`），只做「内存挂单 → 行情驱动撮合」，复用 `engine::matcher`，与回测同一套成交假设。

## 交易所规则（core）

交易所差异集中在 `InstrumentId`，上层不再出现交易所字符串判断：

| 方法 | 语义 |
| --- | --- |
| `is_cffex()` | 是否中金所合约 |
| `supports_market_order()` | 是否支持 CTP 原生市价单（目前仅中金所） |
| `splits_close_offsets()` | 平仓是否需区分今仓/昨仓（上期所、能源中心） |

命令层与网关层只调用这些方法；新增交易所规则只改 `crates/core/src/instrument.rs`。


## 实盘线程模型

- **回调线程**（CTP 内部线程）：只做「转换 + 投递 crossbeam channel」，不阻塞、不做 IO；
- **引擎线程**（Tauri 后台线程 / CLI 主循环）：消费 `Event`，串行驱动策略与账户，天然无锁；
- 共享状态只有 `TradingService` 的 `Mutex<LiveEngine>`，前端命令拿锁执行一次同步动作后立刻释放；
- CTP 查询（账户/持仓/委托）走 `QueryGate`：3 秒超时、在途请求合并补发，避免超频被柜台限流。

## 桌面端命令与前端状态

- **命令线程**：轻量命令保持同步，直接取 `AppState` 后返回；耗时命令（`run_backtest` / `run_optimize` / `export_report` / 数据导入与质检）声明为 `async` 并丢到 `async_runtime::spawn_blocking`，避免占住主线程导致窗口无响应。
- **回测进度与取消**：`BacktestService::run_with_progress` 把引擎的进度回调透传给命令层，每约 1% 通过 `backtest-progress` 事件推送；`cancel_backtest` 置位 `AppState.backtest_cancel`，回调返回 `false` 后引擎在下个进度点返回 `EngineError::Cancelled`。每次启动回测前先复位该标志，取消按正常结束处理，不弹错误条。
- **行情推送限流**：CTP 回调线程按**合约**分别限流（每合约 10 条/秒），而不是全局共享一个时间戳，避免多合约同时推送时互相挤掉。
- **前端行情 store**：行情状态放在模块级 store，`App` 只调用 `useMarketSync` 做账户/规格/焦点接线，不订阅 tick；页面与叶子组件用 `useMarketSelector` 订阅所需切片，派生数组/对象按内容比较复用旧引用。单条行情只重绘相关面板（自选表、盘口、图表、成交明细各自订阅）。
- **渲染隔离**：顶栏时钟、页面级 `ErrorBoundary` 各自独立；单个面板渲染异常只替换出错区域，保留外壳与导航。

## 大文件内部结构

`engine` 的两个事件循环已按职责簇拆成目录模块，对外路径与 API 不变：

- `engine::live`：`LiveEngine` 字段与快照类型留在 `mod.rs`；方法按职责分到
  `session`（生命周期与事件循环）、`orders`（下单/撤单/成交入账）、`monitor`（风控监控与紧急平仓）、
  `stops`（止损与移动止损）、`conditional`（条件单）、`algo`（算法单）、`slots`（策略槽）、
  `gateway`（柜台账户同步）、`report`（快照与 Greeks）。跨簇内部方法用 `pub(super)`，对外仍是 `pub`。
- `engine::backtest`：`mod.rs` 保留入口 `run` / `run_ticks` 与结果组装；`matching` 负责撮合推进与成交，
  `orders` 负责委托生命周期，`reporting` 负责日志。

命令层只做参数转换与事件转发：回放线程与停止等待在
`yixin_mod_strategy_trading::session`（`spawn_replay` / `stop_and_wait`），通过 `SessionEvents`
回调外发快照/错误/停止事件，不依赖 Tauri。

## 研究产出

- **绩效**：`Metrics` 在收益/回撤/夏普之外，包含盈亏比、盈利因子、恢复因子、平均单笔、最大连亏、保证金占用与逐月收益。
- **报告**：`yixin_engine::report` 直接由 `BacktestResult` 渲染自包含 HTML（内嵌 SVG 权益/回撤/月度柱状图），无模板引擎与外部资源依赖；CLI `--report`、`report` 子命令、Tauri `export_report` 与前端按钮共用。
- **防过拟合**：`OptimizationService` 在 `split` 存在时按 bar 数切分样本，样本内调参、样本外验证，`OptResult::score()` 优先使用样本外卡玛/夏普排序。

## 数据质量

`yixin_data::quality` 对 `Bar` 序列做独立校验（与存储解耦，便于测试与扩展）：重复/乱序时间戳、非正价格、OHLC 关系、涨跌停越界、负/零成交量、单日 bar 数偏少、缺失工作日。错误级问题阻断回测，警告级问题提示人工确认。

## 扩展点

- **新策略**：Rhai 脚本放 `strategies/`（保存时自动编译校验）；或实现 `Strategy` trait，并在所属模块中实现 `StrategyFactory`、通过 `Module::register` 登记到注册表。
- **新数据源**：写 CSV 用 `DataService::import_csv`，或在 `data` crate 增加采集器写入 `BarStore`。
- **新柜台**：实现 `OrderRouter` + `Receiver<Event>` 即可接入 `LiveEngine`，不必改引擎。
- **新合约**：在 `config/instruments.toml` 增加条目（优先于内置表）。
- **新交易所规则**：只修改 `core::InstrumentId` 的规则方法，命令与网关层自动继承。
