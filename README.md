# YiXinTrader

[![CI](https://github.com/YiXin5215/YiXinTrader/actions/workflows/ci.yml/badge.svg)](https://github.com/YiXin5215/YiXinTrader/actions/workflows/ci.yml)
[![License: AGPL-3.0-or-later](https://img.shields.io/badge/license-AGPL--3.0--or--later-blue.svg)](LICENSE)
[![Rust 1.85+](https://img.shields.io/badge/rust-1.85%2B-orange.svg)](https://www.rust-lang.org)
[![Tests](https://img.shields.io/badge/tests-400%2B-brightgreen.svg)](#测试)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20Linux%20%7C%20macOS-lightgrey.svg)](#环境要求)
[![CLA](https://img.shields.io/badge/CLA-required-blueviolet.svg)](CLA.md)

Rust 编写的**开源期货 CTA 量化交易系统**：**行情数据 → 策略编写 → 回测 → 参数优化 → 模拟盘 / CTP 实盘** 全链路共用同一套撮合、账户、风控与交易日历，命令行和 Tauri 桌面端都能用。适合想把策略从历史回测一路做到期货公司柜台的独立交易者与小团队。

*An open-source Rust futures CTA system for Chinese commodity & financial futures — one matching engine shared by backtesting, paper trading and CTP live trading, with a Tauri desktop UI.*

> **免责声明**：本项目仅用于技术研究与学习，**不构成任何投资建议**。历史回测与模拟盘结果不代表未来收益，期货交易具有高风险，实盘使用所产生的盈亏与后果由使用者自行承担。请勿将本项目用于代客理财或对外提供投资建议。

![YiXinTrader 桌面端 · 交易台](docs/images/desk.png)

## 亮点

- **回测、模拟盘、实盘只有一套代码**：撮合器、`AccountBook`、风控、交易日历各只有一份实现。模拟盘跑通，等于验证了回测的成交假设；转实盘只把 `OrderRouter` 从 `SimRouter` 换成 `TdGateway`，策略一行不改。
- **整数计价，账不怕累加漂移**：价格 `Price(i64)` 以最小变动价位为单位，金额 `Money(i64)` 以分为单位，盈亏、手续费、保证金全程整数运算。
- **策略写成脚本也能跑全流程**：Rhai 脚本带参数表单、保存即编译校验，同样支持回测、walk-forward、模拟盘与实盘，调参不必重新编译 Rust。
- **不给漂亮的假曲线**：优化器默认按样本外卡玛 / 夏普排序；脏数据（重复时间戳、OHLC 非法、涨跌停越界、缺失工作日等）会阻断回测，而不是静默算完。
- **账目经得起对**：柜台只回报成交量与成交价，手续费、平今、保证金、浮动盈亏全部由引擎计算；配套告警留痕、委托流水与柜台对账。
- **报告就是一个文件**：一键导出内嵌 SVG 的自包含 HTML，双击就能打开，不用装 Python。
- **长任务不卡界面，也能中途停**：回测与优化丢在阻塞线程池里跑，进度大约每 1% 推一次；前端行情按选择器细粒度订阅，单条 tick 只重绘相关面板。

> 400+ 单元与集成测试（当前 443）覆盖撮合、账户、风控、交易日历与绩效口径，重构引擎不至于悄悄改错账。

## 适合谁

- **独立交易者 / 小团队**：用一套代码完成策略研究、历史回测、模拟盘与 CTP 实盘，不必维护「Python 回测 + 另一套实盘」两份逻辑。
- **量化研究者**：看重可复现的撮合口径、脏数据门禁和样本外参数优化，回测报告能直接发出去。
- **Rust 开发者**：想找能跑通国内期货（上期所、能源中心、大商所、郑商所、中金所）的量化回测与交易框架。
- **桌面端用户**：希望本地离线运行、不需要 Python 环境，打开窗口就能看行情、跑回测、连柜台。

如果你只需要一个轻量的 Python 回测脚本，本项目的工程化程度可能超出所需；但当你开始在意「回测和实盘是不是同一套账」时，它更合适。

## 一套代码，三种跑法：回测 / 模拟盘 / CTP 实盘

| 环节 | 回测 | 模拟盘 | CTP 实盘 |
| --- | --- | --- | --- |
| 行情来源 | Parquet 历史 Bar | Bar / Tick 回放（`feed_bar`） | CTP 行情前置 |
| 下单出口 | 内部撮合 `matcher` | 同一个 `matcher`（`SimRouter`） | 柜台回报 `OrderUpdate` |
| 撮合规则 | T+1 开盘 + 滑点 + 涨跌停钳制 | 完全一致 | 期货公司撮合 |
| 账户入账 | `AccountBook::apply_fill` | 同左 | 同左 |
| 手续费 / 保证金 | 引擎按合约规格计算 | 同左 | 同左（不采信柜台数字） |
| 事前风控 | `RiskEngine` | 同左 | 同左 |
| 交易日历 | `TradingCalendar` | 同左 | 同左 |
| 策略代码 | Rust 内置 / Rhai 脚本 | 同左 | 同左 |

上表每一行都对应同一份实现：`matcher`、`AccountBook`、`RiskEngine`、`TradingCalendar` 在 [`backtest`](crates/engine/src/backtest) 与 [`live`](crates/engine/src/live) 模块中被直接复用，而不是各写一套近似逻辑。

## 工程约定

| 主题 | 约定 |
| --- | --- |
| 价格 | `Price(i64)`，单位为一跳；价格运算全部在整数域完成 |
| 金额 | `Money(i64)`，单位为分；前后端传输同样用分 |
| 撮合 | T 根收盘出信号 → **T+1 开盘成交**；市价单加滑点，限价单按可成交价；成交价钳制在涨跌停内 |
| 交易日 | 夜盘归属下一交易日；绩效按交易日聚合，夏普按 252 个交易日年化 |
| 合约代码 | 全项目统一用「交易所.合约」（`SHFE.rb2601`、`CZCE.MA605`、`CFFEX.IF2611`）；主力连续省略月份（`SHFE.rb`）。解析仍兼容 CTP 原生写法（`rb2601`），输出与落盘始终带交易所前缀 |
| 账户 | `AccountBook` 是唯一入账点；网关只报增量，费用由引擎统一计算 |
| 风控 | 手数、持仓、日亏损、报撤单次数（含报撤合计上限、每秒流控与分合约统计）、限价偏离、交易时段；熔断只禁止开仓，平仓照放 |
| 优化 | 支持 walk-forward：样本内调参、样本外验证，按样本外表现排序 |

## 技术栈

| 层 | 选型 |
| --- | --- |
| 核心 / 引擎 | Rust（edition 2024），无 GC，命令行可单二进制分发 |
| 策略 | Rust 内置策略 + Rhai 脚本，保存即编译校验，参数表单可视化 |
| 桌面端 | Tauri 2 + React + TypeScript + Vite |
| 行情存储 | 本地 Parquet Bar 库（按合约 / 周期分目录），支持 CSV 导入与 CTP 行情录制 |
| 交易通道 | CTP（期货公司柜台 / SimNow 仿真），默认构建不编译 C++ |
| 测试 | 400+ 单元与集成测试，撮合、账户、风控、日历与绩效都有覆盖 |

## 目录结构

```
crates/
  core/                 价格/金额/合约规格/订单/持仓/账户/交易日历/事件与路由 trait
  data/                 Parquet BarStore、合约规格表、连续合约、行情录制、数据质量检查
  strategy/             Strategy trait、策略上下文、指标库、Rhai 脚本宿主、双均线/通道突破内置策略
  risk/                 风控引擎与阈值
  engine/               撮合、账户簿、回测、绩效指标、HTML 报告、参数优化、实盘事件循环
  gateway-ctp/          CTP 行情/交易网关（默认纯 Rust；`ctp` feature 才编译 C++ bridge）
  app/                  应用框架：配置/DTO/路径/数据服务 + 模块注册框架（Module / StrategyFactory）
  mod-strategy-trading/ 策略交易模块：策略管理、回测、优化、实盘交易与合规模块
  cli/                  命令行入口（`yixin-trader`）
src-tauri/              桌面壳（Tauri 2 应用：入口 main.rs + 命令 / 状态 / 事件，独立 workspace）
ui/                     React + TypeScript 前端（`src/modules/` 为页面模块注册表，构建到 ui/dist）
config/         app.toml（资金/风控/CTP 账户，从 app.example.toml 复制）、instruments.toml（合约规格）、products.toml（品种基本面）
strategies/     Rhai 策略脚本
```

核心、数据、引擎、风控与 CTP 网关等共享 crate 来自 YiXinShared，在 `Cargo.toml` 里按 tag 以 git 依赖引入，`cargo build` 会自动拉取。桌面端前端还要把共享 UI 源码同步到 `ui/src/shared`，由 `ui/scripts/sync-shared.mjs` 完成，它按 `YIXIN_SHARED_UI`、上级目录 `../YiXinShared/ui/src`、`.shared/ui/src` 的顺序查找，因此构建前需把 YiXinShared 检出到本仓库同级目录，或显式设置 `YIXIN_SHARED_UI`。

## 环境要求

- Rust **1.85+**（核心工作区使用 `edition = "2024"`，桌面壳为 `2021`）
- Node.js **18+**（仅桌面端前端需要）
- 可选：CTP 实盘需要 C++ 工具链与 CTP API 库（见下文）

CI 在 `windows-latest` 上验证全流程；Linux / macOS 可正常构建与回测，CTP 实盘目前仅 Windows 可用。

> CTP SDK 受授权限制，**不随仓库分发**，需自行获取并按 [3rdparty/README.md](3rdparty/README.md) 所述用环境变量指定路径。缺少 SDK 时相关功能不可用，其余功能不受影响。

## 快速开始：三条命令跑通回测

三条命令跑通全链路（无真实数据时先合成一份）：

```powershell
cargo build --workspace

# 生成 500 根确定性模拟日线
cargo run -p yixin-trader-cli -- synth --instrument rb --bars 500

# 双均线回测，终端直接打印绩效
cargo run -p yixin-trader-cli -- backtest --instrument rb --strategy sma --fast 5 --slow 20 --lots 1
```

其余常用命令：

```powershell
# 完整结果：逐 bar 权益 + 成交明细（JSON）
cargo run -p yixin-trader-cli -- backtest --instrument rb --full

# 撮合与交易成本覆盖：滑点、参与率、保证金优惠、策略参数
cargo run -p yixin-trader-cli -- backtest --instrument rb --slippage-ticks 2 --max-fill-participation 0.1 --margin-discount 0.5 --param fast=3
# tick 级回测 + 蒙特卡洛鲁棒性检验
cargo run -p yixin-trader-cli -- backtest --instrument rb --tick --monte-carlo

# 网格 / 随机 / 遗传优化，按 卡玛 → 夏普 → 年化 排序
cargo run -p yixin-trader-cli -- optimize --instrument rb --fast 3,5,8,13 --slow 20,40,60 --top 10
cargo run -p yixin-trader-cli -- optimize --mode random --samples 200 --seed 7 --grid fast=3,5,8 --grid slow=20,60
cargo run -p yixin-trader-cli -- optimize --mode ga --population-size 40 --generations 20 --split 0.7
cargo run -p yixin-trader-cli -- optimize --strategy script:donchian_breakout --grid entry=10,20,30 --grid exit=5,10 --json

# walk-forward：前 70% 调参、后 30% 验证，按样本外表现排序
cargo run -p yixin-trader-cli -- optimize --instrument rb --strategy sma --fast 3,5,8 --slow 20,40 --split 0.7

# 通道突破与脚本策略
cargo run -p yixin-trader-cli -- backtest --instrument rb --strategy breakout --entry 20 --exit 10
cargo run -p yixin-trader-cli -- backtest --instrument rb --strategy script:donchian_breakout

# 导出自包含 HTML 报告（默认写入 output/）
cargo run -p yixin-trader-cli -- backtest --instrument rb --strategy breakout --report
cargo run -p yixin-trader-cli -- report --instrument rb --strategy sma --out output\rb.html

# 数据管理：列表、详情、在线拉取 / 补齐、合约、tick、就绪度、导出、删除、清空、巡检
cargo run -p yixin-trader-cli -- data
cargo run -p yixin-trader-cli -- data info
cargo run -p yixin-trader-cli -- data fetch --instrument rb --period 1m --source sina --from 2024-01-01
cargo run -p yixin-trader-cli -- data update --instrument rb
cargo run -p yixin-trader-cli -- data update --all
cargo run -p yixin-trader-cli -- data contracts --exchange SHFE --product rb
cargo run -p yixin-trader-cli -- data ticks
cargo run -p yixin-trader-cli -- data ticks --instrument rb --limit 20
cargo run -p yixin-trader-cli -- data readiness --instrument rb --period 1m --from 2024-01-01
cargo run -p yixin-trader-cli -- data export --instrument rb --format parquet
cargo run -p yixin-trader-cli -- data delete --instrument rb --from 2024-03-01 --to 2024-03-31          # 仅预览
cargo run -p yixin-trader-cli -- data delete --instrument rb --from 2024-03-01 --to 2024-03-31 --yes    # 真正删除
cargo run -p yixin-trader-cli -- data clear                                                           # 仅预览
cargo run -p yixin-trader-cli -- data clear --scope ticks --yes
cargo run -p yixin-trader-cli -- data validate
cargo run -p yixin-trader-cli -- data cleanup-legacy

# 策略脚本管理：查看、默认参数、保存、版本、回滚
cargo run -p yixin-trader-cli -- strategies
cargo run -p yixin-trader-cli -- strategies show donchian_breakout
cargo run -p yixin-trader-cli -- strategies defaults donchian_breakout
cargo run -p yixin-trader-cli -- strategies save my_strategy --file .\my_strategy.rhai
Get-Content .\my_strategy.rhai | cargo run -p yixin-trader-cli -- strategies save my_strategy --file -
cargo run -p yixin-trader-cli -- strategies versions my_strategy
cargo run -p yixin-trader-cli -- strategies version my_strategy --version 1
cargo run -p yixin-trader-cli -- strategies rollback my_strategy --version 1

# 模拟回放计划（bar / tick），校验数据与流速
cargo run -p yixin-trader-cli -- replay --instrument rb --from 2024-01-01 --interval-ms 60
cargo run -p yixin-trader-cli -- replay --instrument rb --tick --interval-ms 100

# 数据质量体检
cargo run -p yixin-trader-cli -- quality --instrument rb
```

导入 CSV（列：`date[,time],open,high,low,close,volume[,open_interest]`）：

```powershell
cargo run -p yixin-trader-cli -- import --instrument rb --csv D:\data\rb_1d.csv
```

## 桌面端（Tauri + React）

```powershell
# 首次准备：根目录安装 Tauri CLI，前端安装依赖
npm install
npm --prefix ui install

# 开发：一条命令同时启动 vite 与桌面窗口
npm run dev

# 打包
npm run build

# 只调试前端（后端命令会失败，仅用于看页面）
npm --prefix ui run dev

# Windows 一键 release 构建：自动安装依赖，产出桌面端 + CLI（需已安装 CTP SDK）
.\build.bat
```

九个页面，全部走同一套后端命令。下单、看账、盯风险拆成三页：交易台管下单与会话启停，账户页管资金、净值归因与对账，风控页管指标、告警与熔断结论，页头常驻状态标签，切页不用重新找数。

| 页面 | 快捷键 | 内容 |
| --- | --- | --- |
| 交易 | Alt+1 | 自选合约、K 线 + 成交量 + MA、盘口、手工下单、算法单、策略实例 |
| 账户 | Alt+2 | 页头资金总览给动态权益、可用资金、浮盈、已实现盈亏；页签分净值与归因、交易记录、对账与持仓 |
| 风控 | Alt+3 | 页首风险态势条给熔断结论与告警计数；页签分风险监控（四项指标、交易监测、VaR 与希腊字母、连接监测）与告警流水 |
| 策略 | Alt+4 | Rhai 脚本编辑与编译校验 |
| 回测 | Alt+5 | 绩效 / 权益曲线 / 月度收益 / 成交明细，进度条与取消，一键导出 HTML 报告 |
| 优化 | Alt+6 | 网格扫描 + 样本内 / 外 walk-forward，后台执行并显示已耗时 |
| 数据 | Alt+7 | 生成 / 导入 / 覆盖度 / 质量体检 |
| 品种 | Alt+8 | 合约规格、基本面与交易费率维护 |
| 设置 | Alt+9 | 资金、风控与监控阈值、CTP 账户、系统自检、日志与取证 |

![桌面端页面切换演示](docs/images/demo.gif)

| 账户 | 风控 |
| :---: | :---: |
| ![账户](docs/images/account.png) | ![风控](docs/images/risk.png) |

| 回测 | 参数优化 |
| :---: | :---: |
| ![回测](docs/images/backtest.png) | ![参数优化](docs/images/optimize.png) |

| 数据 | 品种 |
| :---: | :---: |
| ![数据](docs/images/data.png) | ![品种](docs/images/product.png) |

| 策略 | 设置 |
| :---: | :---: |
| ![策略](docs/images/strategy.png) | ![设置](docs/images/settings.png) |

## CTP 实盘

默认构建**不编译 C++**，`MdGateway::start` / `TdGateway::start` 返回 `FeatureDisabled`，没有 C++ 工具链的机器照常构建与回测。

启用方式：

```powershell
# 需要 MSVC（或 MinGW）与 CTP API 头文件/库；CTP 网关来自 YiXinShared 的 yixin-gateway-ctp
cd src-tauri; cargo build --features ctp

# 或直接使用一键脚本：自动检测 CTP SDK 并编译桌面端 + CLI
.\build.bat
```

账户写在 `config/app.toml` 的 `[[accounts]]` 中，密码建议通过环境变量注入：

```powershell
$env:YIXIN_CTP_PASSWORD = "******"
```

登录在回调线程内自动完成：连接 → 认证（配置了 AppID / AuthCode 时）→ 登录 → 结算单确认 → 查询账户与持仓 → 就绪。报单引用（OrderRef）按交易日持久化到 `data/orders/` 并跨日自动重置，重启不会撞号。

## 配置

- `config/app.toml`：初始资金、滑点、默认合约与周期、风控阈值、CTP 账户；首次使用可从 `config/app.example.toml` 复制
- `config/instruments.toml`：合约规格（tick、乘数、保证金率、手续费、平今费率、交易小节）；缺省时用 `YiXinShared/crates/data/src/specs.rs` 内置表兜底
- `config/products.toml`：品种基本面（板块、报价单位、合约月份、最后交易日、交割方式、品种简介），由「品种」页维护
- `YIXIN_ROOT`：指定工作区根目录（含 `config/`）；未设置时按「当前目录 → 可执行文件目录」探测

## 测试

```powershell
cargo fmt --all
cargo test --workspace
cargo clippy --workspace --all-targets

# 前端：类型检查 + 构建、指标库单测
npm --prefix ui run build
npm --prefix ui test
```

## 更多文档

- [架构说明](docs/architecture.md)：分层、三个核心抽象、数据流与线程模型
- [CTP 与回测陷阱清单](docs/pitfalls.md)：实际踩过的坑与对应的处理方式

## 常见问题（FAQ）

### 支持哪些交易所和品种？

覆盖上期所（SHFE）、上海国际能源交易中心（INE）、大商所（DCE）、郑商所（CZCE）和中金所（CFFEX）的期货合约。合约规格在「品种」页或 `config/instruments.toml` 里改，没配的用内置规格表兜底。

### 行情数据从哪里来？支持哪些格式和周期？

回测读取本地 Parquet Bar 库，按「合约 / 周期」分目录（如 `data/bars/rb/1d`、`data/bars/sc2701/1m`）；也可用 CSV 导入历史数据，或从 CTP 行情源录制。没有真实数据时，`synth` 命令会生成确定性模拟日线，用于先跑通「回测 → 优化 → 模拟盘」链路。

### 能直接做实盘吗？SimNow 模拟盘怎么接？

可以。在 `config/app.toml` 的 `[[accounts]]` 中配置账户后，桌面端右上角选择行情源即可连接 CTP；`config/app.example.toml` 提供了 SimNow 仿真账户示例。默认构建不含 C++ 代码，启用实盘需自备 CTP API 库并以 `--features ctp` 构建（当前仅 Windows）。

### 和 Python 量化框架（vn.py、backtrader 等）有什么区别？

Python 生态胜在策略库和社区，这个项目选了 Rust 单栈：回测、模拟盘、实盘共用同一个撮合器、账户簿、风控和交易日历，账目全程整数计价，交付物是原生可执行文件加桌面端，不依赖 Python 运行时。两者不冲突，挑顺手的用；也可以把这里当成「回测和实盘同一套账」的参考实现。

### 为什么用 Rust，而不是 Python 或 C++？

行情回放、撮合与风控在同一进程内完成，Rust 兼顾内存安全与单二进制部署；没有解释器启动开销，回测与实盘的事件循环是同一份代码。策略仍可用 Rhai 脚本编写，调参不必重新编译 Rust。

### 有现成的策略可以直接跑吗？

内置双均线（SMA 交叉）与通道突破（Donchian 通道）两种策略，`strategies/` 下附带 Rhai 示例脚本；参数可通过命令行、桌面端表单或脚本参数覆盖，支持网格搜索和样本内 / 样本外 walk-forward。

### 支持哪些操作系统？必须装 CTP SDK 吗？

Windows 功能最完整（含 CTP 实盘）；Linux / macOS 可构建核心与 CLI 并完成回测，桌面端需要对应平台的 Tauri 依赖。不装 CTP SDK 不影响回测、优化与模拟盘，只有实盘相关入口会在构建时被裁掉或返回 `FeatureDisabled`。

### 项目提供投资建议或盈利保证吗？

不提供。项目定位是技术研究与学习工具，回测与模拟盘结果不代表未来收益；策略、参数和实盘风险由使用者自行承担。

## 贡献

欢迎提交 Issue 与 PR。首次提交 PR 需签署[贡献者许可协议（CLA）](CLA.md)：**你保留自己代码的版权**，仅授权维护者以 AGPL 或商业许可再授权；机器人会自动引导，回复一句话即可完成。

- 开发环境、提交流程与代码风格见 [CONTRIBUTING.md](CONTRIBUTING.md)
- 想找切入点可看 `good first issue` 标签
- 文档修正、示例补充、Issue 复现同样欢迎，微小改动无需签署 CLA

## 许可证

本项目采用 [GNU Affero General Public License v3.0](LICENSE)（AGPL-3.0-or-later）授权。

- 个人学习、研究、自用实盘：免费，可自由修改
- 修改后分发，或把修改版作为网络服务对外提供（云端部署、SaaS、代运营），须按 AGPL 公开对应源码
- 需要闭源集成、私有部署或二次分发而不适用 AGPL 的场景，可联系作者购买商业授权

---

*关键词：Rust 量化交易框架 · 期货 CTA · 程序化交易 · 自动交易 · 策略回测 · 参数优化 · walk-forward · CTP 实盘 · SimNow · Tauri 桌面端 · Parquet 行情 · Rhai 脚本*
