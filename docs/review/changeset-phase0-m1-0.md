# 变更集审阅：阶段 0（R0-1 / R0-2）+ 阶段 1（M1-0）

> 生成时间口径：工作区当前状态。本文档只读，不含任何提交或推送动作。

## 0. 先说明工作区状态（重要）

本轮结束时，三个仓库的工作区被环境快照成了**新提交**，因此 `git status` 是干净的，直接 `git diff` 看不到本轮改动：

| 仓库 | 原始克隆提交（基线） | 当前快照提交 | 快照说明 |
|---|---|---|---|
| YiXinTrader | `007c655` | `e018750` | `feat: update workspace` |
| YiXinScope | `5520aa2` | `80d19eb` | `feat: update workspace` |
| YiXinChasing | `90f5d5f` | `a6c269b` | `feat: update workspace` |

因此本变更集统一用 **`<基线提交>..<快照提交>`** 还原，等价于"本轮改动"。下面的补丁可以直接 `git diff <基线> <快照>` 复现。

**一个需要知晓的丢失**：上一轮产出的方案文档 `docs/phase0-release-and-phase1-merge.md` 在当前磁盘与快照中都不存在（`docs/` 只剩 `images/`），应是在环境快照过程中被丢弃。它不在本变更集内；需要的话可以按原内容重建。

## 1. 文件清单

| 仓库 | 文件 | 状态 | 增删 |
|---|---|---|---|
| YiXinTrader | `.github/workflows/ci.yml` | 修改 | +41 / -4 |
| YiXinTrader | `VERSION` | 新增 | +1 |
| YiXinTrader | `scripts/set-version.mjs` | 新增 | +158 |
| YiXinTrader | `scripts/baseline.mjs` | 新增 | +327 |
| YiXinScope | `.github/workflows/ci.yml` | 修改 | +41 / -4 |
| YiXinScope | `crates/tls/Cargo.toml` | 修改 | +1 / -1 |
| YiXinScope | `package-lock.json` | 修改 | +2 / -2 |
| YiXinScope | `ui/package-lock.json` | 修改 | +2 / -2 |
| YiXinScope | `VERSION` | 新增 | +1 |
| YiXinScope | `scripts/set-version.mjs` | 新增 | +158 |
| YiXinScope | `scripts/baseline.mjs` | 新增 | +327 |
| YiXinChasing | `.github/workflows/ci.yml` | 修改 | +24 |
| YiXinChasing | `VERSION` | 新增 | +1 |
| YiXinChasing | `scripts/set-version.mjs` | 新增 | +158 |

合计 14 个文件，+1242 / -13。三仓库的 `VERSION` 与 `scripts/set-version.mjs` 内容相同；`scripts/baseline.mjs` 在 Trader/Scope 内容相同（通过读取 `tauri.conf.json` 与 `crates/mod-multi-account` 是否存在于本地自行判定 edition）。

## 2. 关键改动说明

### R0-1 版本单一源

- 新增 `VERSION` 作为唯一版本源；`scripts/set-version.mjs` 把它写入 7 个落点：根 `Cargo.toml` 的 `[workspace.package]`、`src-tauri/Cargo.toml` 的 `[package]`、`src-tauri/tauri.conf.json`、两个 `package.json`、两个 `package-lock.json`（根条目 + `packages[""]`）。
- 逐字面量替换而非全文件重排，`tauri.conf.json` / lockfile 走 JSON 解析回写，diff 只落在版本行。
- `--check` 模式供 CI 使用，并在 `GITHUB_REF=refs/tags/vX.Y.Z` 时顺带比对 tag。
- `src-tauri` 在 Trader/Scope 是被 `exclude` 的独立 workspace（字面量 version），在 Chasing 是 workspace 成员（`version.workspace = true`）；脚本前者写入、后者自动跳过。
- CI 新增 `meta` job（ubuntu，最省时）执行 `--check`。

### R0-2 门禁收紧

- `ci.yml` 增加 `workflow_call` 触发，供后续 `release.yml` 复用同一套测试，避免两处漂移。
- 新增 `audit` job：`taiki-e/install-action@cargo-audit` + `cargo audit`（不走 token 权限，比 audit-check action 少一层配置）。
- workspace clippy 命令切到 `-D warnings`，但**暂挂 `continue-on-error: true`**：CI 原有注释已说明 `risk/data/strategy` 等历史模块存在存量告警，而本次执行环境没有 Rust 工具链，无法确认告警数量。挂起可以避免一上来就红、也不隐藏债务；删掉那一行即转正。
- Chasing 的 workspace clippy 本来就是 `-D warnings`，本次不动，只补 `workflow_call`、`meta`、`audit`。

### M1-0 基线采集

- `scripts/baseline.mjs` 采集：git/工具链信息、逐 crate 源码规模与静态测试数、`cargo test --workspace` 与桌面壳测试的真实通过/失败数、`engine`/`core` 源码树哈希、UI 页面清单、Tauri 命令数、配置清单。
- 金标回测：临时 `--root` 下 `synth --instrument rb --bars 500` + `backtest --strategy sma --fast 5 --slow 20 --lots 1 --full`，对 stdout 取 SHA256。运行前设 `RUST_LOG=off`——CLI 的 tracing 默认写 stdout，日志时间戳会污染哈希，这里只关日志、不改产品行为。
- 未使用 `--locked`，因此 Cargo.lock 中工作区成员版本由 cargo 下次构建自动同步，脚本不直接改写它。
- `--compare <基线>` 比对 7 个关键项（engine/core 树哈希、测试通过数、命令数、页面数、金标哈希），任一漂移退出 1。
- CI 在 `rust` job 末尾采集并上传 `baseline` artifact；没有把 JSON 提交进仓库，避免过期基线误导判断。
- 参数化要点：`--strict` 在 CI 上要求 cargo 可用；本机无工具链时可降级采集静态部分。

### 附带修复的两处既有漂移（Scope）

1. `package-lock.json` / `ui/package-lock.json` 停在 `0.1.0`，而 `package.json` 是 `0.1.0-alpha.1`，`npm ci` 口径不一致；已由脚本对齐。
2. `crates/tls/Cargo.toml` 硬编码 `version = "0.1.0"`，与 workspace 版本脱节；改为 `version.workspace = true`。

### 有意的偏差（需要你确认）

- Scope 的 `VERSION` 仍为 `0.1.0-alpha.1`。决策是"两 edition 共用版本号"，但合并尚未发生，此时改成 `0.1.0` 等于凭空宣布稳定版发布。机制已就绪：合并后在 `VERSION` 改一个数字、两个 edition 同步，`-alpha` 在首个合并版本去掉。

## 3. 完整补丁（逐仓库）

### 3.1 YiXinTrader

基线 `007c655` → 快照 `e018750`

```text
 .github/workflows/ci.yml |  45 ++++++-
 VERSION                  |   1 +
 scripts/baseline.mjs     | 327 +++++++++++++++++++++++++++++++++++++++++++++++
 scripts/set-version.mjs  | 158 +++++++++++++++++++++++
 4 files changed, 527 insertions(+), 4 deletions(-)
```

````diff
diff --git a/.github/workflows/ci.yml b/.github/workflows/ci.yml
index 3184433..b48b1f3 100644
--- a/.github/workflows/ci.yml
+++ b/.github/workflows/ci.yml
@@ -4,6 +4,8 @@ on:
   push:
   pull_request:
   workflow_dispatch:
+  # release.yml 复用同一套门禁，避免两处测试逻辑漂移。
+  workflow_call:
 
 permissions:
   contents: read
@@ -12,6 +14,27 @@ env:
   CARGO_TERM_COLOR: always
 
 jobs:
+  meta:
+    name: Version consistency
+    runs-on: ubuntu-latest
+    steps:
+      - uses: actions/checkout@v4
+      - uses: actions/setup-node@v4
+        with:
+          node-version: 24
+      - name: VERSION 与各构建清单一致
+        run: node scripts/set-version.mjs --check
+
+  audit:
+    name: Dependency audit
+    runs-on: ubuntu-latest
+    # 阶段 0 / R0-2：先把已知告警暴露出来，triage 完成后删除 continue-on-error 转正。
+    continue-on-error: true
+    steps:
+      - uses: actions/checkout@v4
+      - uses: taiki-e/install-action@cargo-audit
+      - run: cargo audit
+
   rust:
     name: Rust workspace
     runs-on: windows-latest
@@ -27,10 +50,12 @@ jobs:
         run: New-Item -ItemType Directory -Force ui/dist | Out-Null
       - name: Format
         run: cargo fmt --all -- --check
-      # 存量告警：risk/data/strategy 等历史模块还有一批 clippy 提示，先按提示处理；
-      # 新增代码的门禁靠下面桌面壳层的 -D warnings。
-      - name: Clippy (workspace)
-        run: cargo clippy --workspace --all-targets
+      # 存量告警：risk/data/strategy 等历史模块还有一批 clippy 提示。
+      # 阶段 0 / R0-2 的目标是全工作区 `-D warnings` 硬门禁；清理完成前用
+      # continue-on-error 挂起，避免一上来就红。删除该行即完成转正。
+      - name: Clippy (workspace, -D warnings; pending cleanup)
+        continue-on-error: true
+        run: cargo clippy --workspace --all-targets -- -D warnings
       - name: Clippy (desktop shell, deny warnings)
         run: cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
       # 桌面壳层（命令层、会话生命周期、窗口装配）此前从未在 CI 编译。
@@ -38,8 +63,20 @@ jobs:
       # 仍只能靠本地 `--features ctp` 构建验证。
       - name: Check desktop shell
         run: cargo check --manifest-path src-tauri/Cargo.toml
+      - uses: actions/setup-node@v4
+        with:
+          node-version: 24
       - name: Test
         run: cargo test --workspace
+      # 阶段 1 / M1-0：合并前的可观测基线（engine 树哈希 / 测试数 / 金标回测哈希）。
+      # 合并后跑 `node scripts/baseline.mjs --compare <基线>` 即可逐项比对漂移。
+      - name: Baseline
+        run: node scripts/baseline.mjs --out docs/baseline.json --strict
+      - uses: actions/upload-artifact@v4
+        with:
+          name: baseline
+          path: docs/baseline.json
+          if-no-files-found: error
 
   ui:
     name: UI build
diff --git a/VERSION b/VERSION
new file mode 100644
index 0000000..6e8bf73
--- /dev/null
+++ b/VERSION
@@ -0,0 +1 @@
+0.1.0
diff --git a/scripts/baseline.mjs b/scripts/baseline.mjs
new file mode 100644
index 0000000..835a2aa
--- /dev/null
+++ b/scripts/baseline.mjs
@@ -0,0 +1,327 @@
+#!/usr/bin/env node
+/**
+ * 合并前基线采集（阶段 1 / M1-0）。
+ *
+ * 目的：在改结构之前，把「可观测的等价性证据」固化下来，供合并后逐项比对。
+ * 产出的 JSON 只记录可复现的度量，不含时间戳以外的随机量。
+ *
+ * 用法：
+ *   node scripts/baseline.mjs                          # 写入 docs/baseline.json
+ *   node scripts/baseline.mjs --out baseline/x.json    # 指定输出
+ *   node scripts/baseline.mjs --compare baseline/prev.json   # 与基线比对，漂移则退出 1
+ *   node scripts/baseline.mjs --strict                 # 缺 cargo/node 时直接失败（CI 用）
+ *
+ * 采集项：
+ *   1. 环境与 git 版本
+ *   2. 源码规模与静态测试计数（不依赖编译，任何平台可跑）
+ *   3. 工作区测试汇总（cargo test --workspace）
+ *   4. 桌面壳测试汇总（cargo test --manifest-path src-tauri/Cargo.toml）
+ *   5. engine 源码树哈希（合并后必须逐字节一致）
+ *   6. 金标回测：synth 500 根 + sma 回测 --full 的 stdout 哈希
+ *   7. 前端页面清单、Tauri 命令数、配置清单
+ */
+import { createHash } from 'node:crypto';
+import { spawnSync } from 'node:child_process';
+import {
+  existsSync,
+  mkdirSync,
+  mkdtempSync,
+  readdirSync,
+  readFileSync,
+  statSync,
+  writeFileSync,
+} from 'node:fs';
+import { tmpdir } from 'node:os';
+import { dirname, join, relative, resolve, sep } from 'node:path';
+import { fileURLToPath } from 'node:url';
+
+const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
+
+function flagValue(name, fallback = null) {
+  const index = process.argv.indexOf(name);
+  if (index < 0) return fallback;
+  const value = process.argv[index + 1];
+  return value && !value.startsWith('--') ? value : fallback;
+}
+const OUT = resolve(ROOT, flagValue('--out', 'docs/baseline.json'));
+const COMPARE = flagValue('--compare', null);
+const STRICT = process.argv.includes('--strict');
+
+function run(cmd, cmdArgs, options = {}) {
+  const result = spawnSync(cmd, cmdArgs, {
+    cwd: options.cwd ?? ROOT,
+    encoding: 'utf8',
+    maxBuffer: 128 * 1024 * 1024,
+    env: { ...process.env, ...(options.env ?? {}) },
+  });
+  return {
+    ok: !result.error && result.status === 0,
+    status: result.status,
+    stdout: result.stdout ?? '',
+    stderr: result.stderr ?? '',
+    error: result.error ? String(result.error.message) : null,
+  };
+}
+
+function git(args) {
+  const result = run('git', args);
+  return result.ok ? result.stdout.trim() : null;
+}
+
+function sha256(input) {
+  return createHash('sha256').update(input).digest('hex');
+}
+
+function walk(dir, filter) {
+  const files = [];
+  const visit = (current) => {
+    for (const entry of readdirSync(current, { withFileTypes: true })) {
+      const path = join(current, entry.name);
+      if (entry.isDirectory()) {
+        if (entry.name === 'target' || entry.name === 'node_modules') continue;
+        visit(path);
+      } else if (!filter || filter(path)) {
+        files.push(path);
+      }
+    }
+  };
+  if (existsSync(dir)) visit(dir);
+  return files.sort();
+}
+
+function hashTree(dir) {
+  if (!existsSync(dir)) return null;
+  const hash = createHash('sha256');
+  const files = walk(dir);
+  for (const file of files) {
+    hash.update(relative(ROOT, file).split(sep).join('/'));
+    hash.update('\0');
+    hash.update(readFileSync(file));
+    hash.update('\0');
+  }
+  return { files: files.length, sha256: hash.digest('hex') };
+}
+
+function scanRust(dir) {
+  const files = walk(dir, (p) => p.endsWith('.rs'));
+  let lines = 0;
+  let tests = 0;
+  for (const file of files) {
+    const text = readFileSync(file, 'utf8');
+    lines += text.split('\n').length;
+    tests += (text.match(/#\[(?:tokio::)?test\]/g) ?? []).length;
+  }
+  return { files: files.length, lines, tests };
+}
+
+function parseTestSummary(output) {
+  const regex = /test result: (\w+)\. (\d+) passed; (\d+) failed; (\d+) ignored/g;
+  let suites = 0;
+  let passed = 0;
+  let failed = 0;
+  let ignored = 0;
+  for (const match of output.matchAll(regex)) {
+    suites += 1;
+    passed += Number(match[2]);
+    failed += Number(match[3]);
+    ignored += Number(match[4]);
+  }
+  return { suites, passed, failed, ignored };
+}
+
+const hasCargo = run('cargo', ['--version']).ok;
+if (!hasCargo && STRICT) {
+  console.error('[baseline] --strict 要求 cargo 可用，但当前环境找不到 cargo');
+  process.exit(1);
+}
+
+const workspaceTests = (() => {
+  if (!hasCargo) return { skipped: 'cargo not found' };
+  const result = run('cargo', ['test', '--workspace', '--no-fail-fast']);
+  return { ...parseTestSummary(result.stdout + result.stderr), exitCode: result.status };
+})();
+
+const shellTests = (() => {
+  if (!hasCargo) return { skipped: 'cargo not found' };
+  // `generate_context!` 要求 frontendDist 目录存在，CI 里通常先 stub 一个空目录。
+  const dist = join(ROOT, 'ui', 'dist');
+  if (!existsSync(dist)) mkdirSync(dist, { recursive: true });
+  const result = run('cargo', [
+    'test',
+    '--manifest-path',
+    'src-tauri/Cargo.toml',
+    '--no-fail-fast',
+  ]);
+  return { ...parseTestSummary(result.stdout + result.stderr), exitCode: result.status };
+})();
+
+const golden = (() => {
+  if (!hasCargo) return { skipped: 'cargo not found' };
+  const workdir = mkdtempSync(join(tmpdir(), 'yixin-baseline-'));
+  // CLI 的 tracing 默认写 stdout，日志时间戳会污染金标哈希；这里只关日志、不改产品行为。
+  const quiet = { RUST_LOG: 'off' };
+  const base = ['run', '-q', '-p', 'yixin-cli', '--', '--root', workdir];
+  const synth = run('cargo', [...base, 'synth', '--instrument', 'rb', '--bars', '500'], {
+    env: quiet,
+  });
+  if (!synth.ok) {
+    return { error: 'synth failed', exitCode: synth.status, stderr: synth.stderr.slice(-1500) };
+  }
+  const backtest = run('cargo', [
+    ...base,
+    'backtest',
+    '--instrument',
+    'rb',
+    '--strategy',
+    'sma',
+    '--fast',
+    '5',
+    '--slow',
+    '20',
+    '--lots',
+    '1',
+    '--full',
+  ], { env: quiet });
+  if (!backtest.ok) {
+    return {
+      error: 'backtest failed',
+      exitCode: backtest.status,
+      stderr: backtest.stderr.slice(-1500),
+    };
+  }
+  let trades = null;
+  let barsProcessed = null;
+  try {
+    const parsed = JSON.parse(backtest.stdout);
+    trades = Array.isArray(parsed.trades) ? parsed.trades.length : null;
+    barsProcessed = parsed.bars_processed ?? null;
+  } catch {
+    // 输出不是 JSON 时保留 null，哈希仍然可用作回归基线。
+  }
+  return {
+    input: { instrument: 'rb', bars: 500, seed: 20260101, strategy: 'sma', fast: 5, slow: 20 },
+    sha256: sha256(backtest.stdout),
+    bytes: Buffer.byteLength(backtest.stdout),
+    trades,
+    barsProcessed,
+  };
+})();
+
+const crates = (() => {
+  const dir = join(ROOT, 'crates');
+  if (!existsSync(dir)) return [];
+  return readdirSync(dir)
+    .filter((name) => statSync(join(dir, name)).isDirectory())
+    .sort()
+    // 整目录统计：`tests/` 下的集成测试同样属于该 crate 的测试面。
+    .map((name) => ({ name, ...scanRust(join(dir, name)) }));
+})();
+
+const pagesDir = join(ROOT, 'ui', 'src', 'pages');
+const pages = existsSync(pagesDir)
+  ? readdirSync(pagesDir)
+      .filter((name) => name.endsWith('.tsx'))
+      .sort()
+  : [];
+
+const tauriSrc = join(ROOT, 'src-tauri', 'src');
+const tauriCommands = walk(tauriSrc, (p) => p.endsWith('.rs')).reduce((sum, file) => {
+  const text = readFileSync(file, 'utf8');
+  return sum + (text.match(/#\[tauri::command\]/g) ?? []).length;
+}, 0);
+
+const tauriConfPath = join(ROOT, 'src-tauri', 'tauri.conf.json');
+const tauriConf = existsSync(tauriConfPath)
+  ? JSON.parse(readFileSync(tauriConfPath, 'utf8'))
+  : {};
+
+const configDir = join(ROOT, 'config');
+const configFiles = existsSync(configDir) ? readdirSync(configDir).sort() : [];
+
+const readVersion = existsSync(join(ROOT, 'VERSION'))
+  ? readFileSync(join(ROOT, 'VERSION'), 'utf8').trim()
+  : null;
+
+const baseline = {
+  schema: 1,
+  generatedAt: new Date().toISOString(),
+  edition: {
+    productName: tauriConf.productName ?? null,
+    identifier: tauriConf.identifier ?? null,
+    version: readVersion,
+    tauriVersion: tauriConf.version ?? null,
+    multiAccountCrate: existsSync(join(ROOT, 'crates', 'mod-multi-account')),
+  },
+  git: {
+    sha: git(['rev-parse', 'HEAD']),
+    branch: git(['rev-parse', '--abbrev-ref', 'HEAD']),
+    dirty: (git(['status', '--porcelain']) ?? '').length > 0,
+  },
+  env: {
+    node: process.version,
+    platform: process.platform,
+    arch: process.arch,
+    rustc: hasCargo ? run('rustc', ['--version']).stdout.trim() || null : null,
+    cargo: hasCargo ? run('cargo', ['--version']).stdout.trim() || null : null,
+  },
+  source: {
+    crates,
+    shell: { ...scanRust(tauriSrc), tauriCommands },
+    ui: { pages, pageCount: pages.length },
+    config: configFiles,
+  },
+  hashes: {
+    engine: hashTree(join(ROOT, 'crates', 'engine', 'src')),
+    core: hashTree(join(ROOT, 'crates', 'core', 'src')),
+    workspace: hashTree(join(ROOT, 'crates')),
+  },
+  tests: {
+    workspace: workspaceTests,
+    shell: shellTests,
+    static: crates.reduce((sum, crate) => sum + crate.tests, 0),
+  },
+  golden,
+};
+
+function printSummary(data) {
+  console.log(`[baseline] ${data.edition.productName} ${data.edition.version} @ ${data.git.sha ?? '?'}`);
+  console.log(`  workspace tests : ${data.tests.workspace.passed ?? '-'} passed / ${data.tests.workspace.failed ?? '-'} failed`);
+  console.log(`  shell tests     : ${data.tests.shell.passed ?? '-'} passed / ${data.tests.shell.failed ?? '-'} failed`);
+  console.log(`  engine hash     : ${data.hashes.engine?.sha256 ?? 'n/a'}`);
+  console.log(`  golden backtest : ${data.golden.sha256 ?? data.golden.skipped ?? data.golden.error}`);
+}
+
+if (COMPARE) {
+  if (!existsSync(COMPARE)) {
+    console.error(`[baseline] 找不到比对目标：${COMPARE}`);
+    process.exit(1);
+  }
+  const previous = JSON.parse(readFileSync(COMPARE, 'utf8'));
+  const rows = [
+    ['engine tree hash', previous.hashes?.engine?.sha256, baseline.hashes.engine?.sha256],
+    ['core tree hash', previous.hashes?.core?.sha256, baseline.hashes.core?.sha256],
+    ['workspace tests passed', previous.tests?.workspace?.passed, baseline.tests.workspace.passed],
+    ['shell tests passed', previous.tests?.shell?.passed, baseline.tests.shell.passed],
+    ['tauri commands', previous.source?.shell?.tauriCommands, baseline.source.shell.tauriCommands],
+    ['ui pages', previous.source?.ui?.pageCount, baseline.source.ui.pageCount],
+    ['golden backtest hash', previous.golden?.sha256, baseline.golden?.sha256],
+  ];
+  let drift = 0;
+  console.log(`[baseline] 与 ${relative(ROOT, resolve(COMPARE))} 比对`);
+  for (const [name, before, now] of rows) {
+    const same = before === now;
+    if (!same) drift += 1;
+    console.log(`  [${same ? 'same' : 'DIFF'}] ${name.padEnd(22)} ${before ?? '-'} / ${now ?? '-'}`);
+  }
+  if (drift > 0) {
+    console.error(`[baseline] 检出 ${drift} 处漂移`);
+    process.exit(1);
+  }
+  console.log('[baseline] 无漂移');
+  process.exit(0);
+}
+
+mkdirSync(dirname(OUT), { recursive: true });
+writeFileSync(OUT, `${JSON.stringify(baseline, null, 2)}\n`);
+printSummary(baseline);
+console.log(`[baseline] 已写入 ${relative(ROOT, OUT)}`);
diff --git a/scripts/set-version.mjs b/scripts/set-version.mjs
new file mode 100644
index 0000000..5e40748
--- /dev/null
+++ b/scripts/set-version.mjs
@@ -0,0 +1,158 @@
+#!/usr/bin/env node
+/**
+ * 版本单一源：仓库根 `VERSION` 是唯一来源，本脚本把它写进各构建清单。
+ *
+ * 用法：
+ *   node scripts/set-version.mjs            # 写入
+ *   node scripts/set-version.mjs --check    # 只校验，不一致时退出码 1
+ *
+ * CI 中若设置了 GITHUB_REF=refs/tags/vX.Y.Z，会额外比对 tag 与 VERSION。
+ *
+ * 覆盖范围：
+ *   Cargo.toml            [workspace.package] version
+ *   src-tauri/Cargo.toml  [package] version（若该文件用 version.workspace = true 则跳过）
+ *   src-tauri/tauri.conf.json
+ *   package.json / ui/package.json
+ *   package-lock.json / ui/package-lock.json（根条目的 version，保持 npm ci 一致）
+ *
+ * 注意：Cargo.lock 里工作区成员的版本由 cargo 在下次构建时自动同步（本项目不用
+ * `--locked`），因此本脚本不直接改写 Cargo.lock。
+ */
+import { existsSync, readFileSync, writeFileSync } from 'node:fs';
+import { dirname, join, resolve } from 'node:path';
+import { fileURLToPath } from 'node:url';
+
+const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
+const CHECK = process.argv.includes('--check');
+const SEMVER = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;
+
+const targets = [
+  { file: 'Cargo.toml', kind: 'toml', section: 'workspace.package' },
+  { file: 'src-tauri/Cargo.toml', kind: 'toml', section: 'package' },
+  { file: 'src-tauri/tauri.conf.json', kind: 'json' },
+  { file: 'package.json', kind: 'json' },
+  { file: 'ui/package.json', kind: 'json' },
+  { file: 'package-lock.json', kind: 'lock' },
+  { file: 'ui/package-lock.json', kind: 'lock' },
+];
+
+function fail(message) {
+  console.error(`[set-version] ${message}`);
+  process.exit(1);
+}
+
+function readVersion() {
+  const file = join(ROOT, 'VERSION');
+  if (!existsSync(file)) fail('缺少 VERSION 文件（仓库根）');
+  const version = readFileSync(file, 'utf8').trim();
+  if (!SEMVER.test(version)) fail(`VERSION 内容不是合法 semver：${JSON.stringify(version)}`);
+  return version;
+}
+
+/** 在 `[section]` 内替换第一个字面量 `version = "..."`；找不到返回 null。 */
+function setTomlVersion(text, section, version) {
+  const lines = text.split('\n');
+  let inSection = false;
+  for (let i = 0; i < lines.length; i += 1) {
+    const trimmed = lines[i].trim();
+    if (trimmed.startsWith('[') && trimmed.endsWith(']')) {
+      inSection = trimmed === `[${section}]`;
+      continue;
+    }
+    if (!inSection) continue;
+    const match = lines[i].match(/^(\s*version\s*=\s*")([^"]*)(")/);
+    if (!match) continue;
+    const found = match[2];
+    if (found !== version) lines[i] = lines[i].replace(/(")[^"]*(")/, `$1${version}$2`);
+    return { text: lines.join('\n'), found };
+  }
+  return null;
+}
+
+function readJson(file) {
+  return JSON.parse(readFileSync(file, 'utf8'));
+}
+
+function writeJson(file, value) {
+  writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`);
+}
+
+const version = readVersion();
+const results = [];
+
+for (const target of targets) {
+  const file = join(ROOT, target.file);
+  if (!existsSync(file)) continue;
+
+  if (target.kind === 'toml') {
+    const text = readFileSync(file, 'utf8');
+    const updated = setTomlVersion(text, target.section, version);
+    if (updated === null) {
+      results.push({ file: target.file, status: 'skip', detail: `无 [${target.section}] 字面量 version` });
+      continue;
+    }
+    const same = updated.found === version;
+    if (!same && !CHECK) writeFileSync(file, updated.text);
+    results.push({
+      file: target.file,
+      status: same ? 'ok' : CHECK ? 'mismatch' : 'updated',
+      detail: `${updated.found} -> ${version}`,
+    });
+    continue;
+  }
+
+  if (target.kind === 'json') {
+    const json = readJson(file);
+    if (json.version === undefined) {
+      results.push({ file: target.file, status: 'skip', detail: '无 version 字段' });
+      continue;
+    }
+    const same = json.version === version;
+    if (!same && !CHECK) {
+      json.version = version;
+      writeJson(file, json);
+    }
+    results.push({
+      file: target.file,
+      status: same ? 'ok' : CHECK ? 'mismatch' : 'updated',
+      detail: `${json.version} -> ${version}`,
+    });
+    continue;
+  }
+
+  // lock：根条目 + packages[""] 两处 version
+  const lock = readJson(file);
+  const rootEntry = lock.packages?.[''];
+  const before = [lock.version, rootEntry?.version].filter((v) => v !== undefined);
+  const same = before.every((v) => v === version);
+  if (!same && !CHECK) {
+    if (lock.version !== undefined) lock.version = version;
+    if (rootEntry?.version !== undefined) rootEntry.version = version;
+    writeJson(file, lock);
+  }
+  results.push({
+    file: target.file,
+    status: same ? 'ok' : CHECK ? 'mismatch' : 'updated',
+    detail: `${before.join(' / ') || '(无)'} -> ${version}`,
+  });
+}
+
+// tag 校验：refs/tags/v0.1.0
+const ref = process.env.GITHUB_REF ?? '';
+const tagVersion = ref.startsWith('refs/tags/v') ? ref.slice('refs/tags/v'.length) : null;
+const tagMismatch = tagVersion !== null && tagVersion !== version;
+
+console.log(`[set-version] VERSION = ${version}${CHECK ? '（check）' : ''}`);
+for (const r of results) {
+  const mark = { ok: 'ok  ', updated: 'write', mismatch: 'DIFF', skip: 'skip' }[r.status];
+  console.log(`  [${mark}] ${r.file.padEnd(28)} ${r.detail}`);
+}
+if (tagVersion !== null) {
+  console.log(`  [${tagMismatch ? 'DIFF' : 'ok  '}] git tag        v${tagVersion}`);
+}
+
+const problems = results.filter((r) => r.status === 'mismatch').length + (tagMismatch ? 1 : 0);
+if (CHECK && problems > 0) {
+  console.error(`[set-version] 校验失败：${problems} 处与 VERSION 不一致`);
+  process.exit(1);
+}
````

### 3.2 YiXinScope

基线 `5520aa2` → 快照 `80d19eb`

```text
 .github/workflows/ci.yml |  45 ++++++-
 VERSION                  |   1 +
 crates/tls/Cargo.toml    |   2 +-
 package-lock.json        |   4 +-
 scripts/baseline.mjs     | 327 +++++++++++++++++++++++++++++++++++++++++++++++
 scripts/set-version.mjs  | 158 +++++++++++++++++++++++
 ui/package-lock.json     |   4 +-
 7 files changed, 532 insertions(+), 9 deletions(-)
```

````diff
diff --git a/.github/workflows/ci.yml b/.github/workflows/ci.yml
index 3184433..b48b1f3 100644
--- a/.github/workflows/ci.yml
+++ b/.github/workflows/ci.yml
@@ -4,6 +4,8 @@ on:
   push:
   pull_request:
   workflow_dispatch:
+  # release.yml 复用同一套门禁，避免两处测试逻辑漂移。
+  workflow_call:
 
 permissions:
   contents: read
@@ -12,6 +14,27 @@ env:
   CARGO_TERM_COLOR: always
 
 jobs:
+  meta:
+    name: Version consistency
+    runs-on: ubuntu-latest
+    steps:
+      - uses: actions/checkout@v4
+      - uses: actions/setup-node@v4
+        with:
+          node-version: 24
+      - name: VERSION 与各构建清单一致
+        run: node scripts/set-version.mjs --check
+
+  audit:
+    name: Dependency audit
+    runs-on: ubuntu-latest
+    # 阶段 0 / R0-2：先把已知告警暴露出来，triage 完成后删除 continue-on-error 转正。
+    continue-on-error: true
+    steps:
+      - uses: actions/checkout@v4
+      - uses: taiki-e/install-action@cargo-audit
+      - run: cargo audit
+
   rust:
     name: Rust workspace
     runs-on: windows-latest
@@ -27,10 +50,12 @@ jobs:
         run: New-Item -ItemType Directory -Force ui/dist | Out-Null
       - name: Format
         run: cargo fmt --all -- --check
-      # 存量告警：risk/data/strategy 等历史模块还有一批 clippy 提示，先按提示处理；
-      # 新增代码的门禁靠下面桌面壳层的 -D warnings。
-      - name: Clippy (workspace)
-        run: cargo clippy --workspace --all-targets
+      # 存量告警：risk/data/strategy 等历史模块还有一批 clippy 提示。
+      # 阶段 0 / R0-2 的目标是全工作区 `-D warnings` 硬门禁；清理完成前用
+      # continue-on-error 挂起，避免一上来就红。删除该行即完成转正。
+      - name: Clippy (workspace, -D warnings; pending cleanup)
+        continue-on-error: true
+        run: cargo clippy --workspace --all-targets -- -D warnings
       - name: Clippy (desktop shell, deny warnings)
         run: cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
       # 桌面壳层（命令层、会话生命周期、窗口装配）此前从未在 CI 编译。
@@ -38,8 +63,20 @@ jobs:
       # 仍只能靠本地 `--features ctp` 构建验证。
       - name: Check desktop shell
         run: cargo check --manifest-path src-tauri/Cargo.toml
+      - uses: actions/setup-node@v4
+        with:
+          node-version: 24
       - name: Test
         run: cargo test --workspace
+      # 阶段 1 / M1-0：合并前的可观测基线（engine 树哈希 / 测试数 / 金标回测哈希）。
+      # 合并后跑 `node scripts/baseline.mjs --compare <基线>` 即可逐项比对漂移。
+      - name: Baseline
+        run: node scripts/baseline.mjs --out docs/baseline.json --strict
+      - uses: actions/upload-artifact@v4
+        with:
+          name: baseline
+          path: docs/baseline.json
+          if-no-files-found: error
 
   ui:
     name: UI build
diff --git a/VERSION b/VERSION
new file mode 100644
index 0000000..d6711f8
--- /dev/null
+++ b/VERSION
@@ -0,0 +1 @@
+0.1.0-alpha.1
diff --git a/crates/tls/Cargo.toml b/crates/tls/Cargo.toml
index 25477ec..6e35328 100644
--- a/crates/tls/Cargo.toml
+++ b/crates/tls/Cargo.toml
@@ -1,6 +1,6 @@
 [package]
 name = "yixin-tls"
-version = "0.1.0"
+version.workspace = true
 edition.workspace = true
 license.workspace = true
 publish.workspace = true
diff --git a/package-lock.json b/package-lock.json
index b34d171..18bde99 100644
--- a/package-lock.json
+++ b/package-lock.json
@@ -1,12 +1,12 @@
 {
   "name": "yixinscope",
-  "version": "0.1.0",
+  "version": "0.1.0-alpha.1",
   "lockfileVersion": 3,
   "requires": true,
   "packages": {
     "": {
       "name": "yixinscope",
-      "version": "0.1.0",
+      "version": "0.1.0-alpha.1",
       "devDependencies": {
         "@tauri-apps/cli": "^2"
       }
diff --git a/scripts/baseline.mjs b/scripts/baseline.mjs
new file mode 100644
index 0000000..835a2aa
--- /dev/null
+++ b/scripts/baseline.mjs
@@ -0,0 +1,327 @@
+#!/usr/bin/env node
+/**
+ * 合并前基线采集（阶段 1 / M1-0）。
+ *
+ * 目的：在改结构之前，把「可观测的等价性证据」固化下来，供合并后逐项比对。
+ * 产出的 JSON 只记录可复现的度量，不含时间戳以外的随机量。
+ *
+ * 用法：
+ *   node scripts/baseline.mjs                          # 写入 docs/baseline.json
+ *   node scripts/baseline.mjs --out baseline/x.json    # 指定输出
+ *   node scripts/baseline.mjs --compare baseline/prev.json   # 与基线比对，漂移则退出 1
+ *   node scripts/baseline.mjs --strict                 # 缺 cargo/node 时直接失败（CI 用）
+ *
+ * 采集项：
+ *   1. 环境与 git 版本
+ *   2. 源码规模与静态测试计数（不依赖编译，任何平台可跑）
+ *   3. 工作区测试汇总（cargo test --workspace）
+ *   4. 桌面壳测试汇总（cargo test --manifest-path src-tauri/Cargo.toml）
+ *   5. engine 源码树哈希（合并后必须逐字节一致）
+ *   6. 金标回测：synth 500 根 + sma 回测 --full 的 stdout 哈希
+ *   7. 前端页面清单、Tauri 命令数、配置清单
+ */
+import { createHash } from 'node:crypto';
+import { spawnSync } from 'node:child_process';
+import {
+  existsSync,
+  mkdirSync,
+  mkdtempSync,
+  readdirSync,
+  readFileSync,
+  statSync,
+  writeFileSync,
+} from 'node:fs';
+import { tmpdir } from 'node:os';
+import { dirname, join, relative, resolve, sep } from 'node:path';
+import { fileURLToPath } from 'node:url';
+
+const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
+
+function flagValue(name, fallback = null) {
+  const index = process.argv.indexOf(name);
+  if (index < 0) return fallback;
+  const value = process.argv[index + 1];
+  return value && !value.startsWith('--') ? value : fallback;
+}
+const OUT = resolve(ROOT, flagValue('--out', 'docs/baseline.json'));
+const COMPARE = flagValue('--compare', null);
+const STRICT = process.argv.includes('--strict');
+
+function run(cmd, cmdArgs, options = {}) {
+  const result = spawnSync(cmd, cmdArgs, {
+    cwd: options.cwd ?? ROOT,
+    encoding: 'utf8',
+    maxBuffer: 128 * 1024 * 1024,
+    env: { ...process.env, ...(options.env ?? {}) },
+  });
+  return {
+    ok: !result.error && result.status === 0,
+    status: result.status,
+    stdout: result.stdout ?? '',
+    stderr: result.stderr ?? '',
+    error: result.error ? String(result.error.message) : null,
+  };
+}
+
+function git(args) {
+  const result = run('git', args);
+  return result.ok ? result.stdout.trim() : null;
+}
+
+function sha256(input) {
+  return createHash('sha256').update(input).digest('hex');
+}
+
+function walk(dir, filter) {
+  const files = [];
+  const visit = (current) => {
+    for (const entry of readdirSync(current, { withFileTypes: true })) {
+      const path = join(current, entry.name);
+      if (entry.isDirectory()) {
+        if (entry.name === 'target' || entry.name === 'node_modules') continue;
+        visit(path);
+      } else if (!filter || filter(path)) {
+        files.push(path);
+      }
+    }
+  };
+  if (existsSync(dir)) visit(dir);
+  return files.sort();
+}
+
+function hashTree(dir) {
+  if (!existsSync(dir)) return null;
+  const hash = createHash('sha256');
+  const files = walk(dir);
+  for (const file of files) {
+    hash.update(relative(ROOT, file).split(sep).join('/'));
+    hash.update('\0');
+    hash.update(readFileSync(file));
+    hash.update('\0');
+  }
+  return { files: files.length, sha256: hash.digest('hex') };
+}
+
+function scanRust(dir) {
+  const files = walk(dir, (p) => p.endsWith('.rs'));
+  let lines = 0;
+  let tests = 0;
+  for (const file of files) {
+    const text = readFileSync(file, 'utf8');
+    lines += text.split('\n').length;
+    tests += (text.match(/#\[(?:tokio::)?test\]/g) ?? []).length;
+  }
+  return { files: files.length, lines, tests };
+}
+
+function parseTestSummary(output) {
+  const regex = /test result: (\w+)\. (\d+) passed; (\d+) failed; (\d+) ignored/g;
+  let suites = 0;
+  let passed = 0;
+  let failed = 0;
+  let ignored = 0;
+  for (const match of output.matchAll(regex)) {
+    suites += 1;
+    passed += Number(match[2]);
+    failed += Number(match[3]);
+    ignored += Number(match[4]);
+  }
+  return { suites, passed, failed, ignored };
+}
+
+const hasCargo = run('cargo', ['--version']).ok;
+if (!hasCargo && STRICT) {
+  console.error('[baseline] --strict 要求 cargo 可用，但当前环境找不到 cargo');
+  process.exit(1);
+}
+
+const workspaceTests = (() => {
+  if (!hasCargo) return { skipped: 'cargo not found' };
+  const result = run('cargo', ['test', '--workspace', '--no-fail-fast']);
+  return { ...parseTestSummary(result.stdout + result.stderr), exitCode: result.status };
+})();
+
+const shellTests = (() => {
+  if (!hasCargo) return { skipped: 'cargo not found' };
+  // `generate_context!` 要求 frontendDist 目录存在，CI 里通常先 stub 一个空目录。
+  const dist = join(ROOT, 'ui', 'dist');
+  if (!existsSync(dist)) mkdirSync(dist, { recursive: true });
+  const result = run('cargo', [
+    'test',
+    '--manifest-path',
+    'src-tauri/Cargo.toml',
+    '--no-fail-fast',
+  ]);
+  return { ...parseTestSummary(result.stdout + result.stderr), exitCode: result.status };
+})();
+
+const golden = (() => {
+  if (!hasCargo) return { skipped: 'cargo not found' };
+  const workdir = mkdtempSync(join(tmpdir(), 'yixin-baseline-'));
+  // CLI 的 tracing 默认写 stdout，日志时间戳会污染金标哈希；这里只关日志、不改产品行为。
+  const quiet = { RUST_LOG: 'off' };
+  const base = ['run', '-q', '-p', 'yixin-cli', '--', '--root', workdir];
+  const synth = run('cargo', [...base, 'synth', '--instrument', 'rb', '--bars', '500'], {
+    env: quiet,
+  });
+  if (!synth.ok) {
+    return { error: 'synth failed', exitCode: synth.status, stderr: synth.stderr.slice(-1500) };
+  }
+  const backtest = run('cargo', [
+    ...base,
+    'backtest',
+    '--instrument',
+    'rb',
+    '--strategy',
+    'sma',
+    '--fast',
+    '5',
+    '--slow',
+    '20',
+    '--lots',
+    '1',
+    '--full',
+  ], { env: quiet });
+  if (!backtest.ok) {
+    return {
+      error: 'backtest failed',
+      exitCode: backtest.status,
+      stderr: backtest.stderr.slice(-1500),
+    };
+  }
+  let trades = null;
+  let barsProcessed = null;
+  try {
+    const parsed = JSON.parse(backtest.stdout);
+    trades = Array.isArray(parsed.trades) ? parsed.trades.length : null;
+    barsProcessed = parsed.bars_processed ?? null;
+  } catch {
+    // 输出不是 JSON 时保留 null，哈希仍然可用作回归基线。
+  }
+  return {
+    input: { instrument: 'rb', bars: 500, seed: 20260101, strategy: 'sma', fast: 5, slow: 20 },
+    sha256: sha256(backtest.stdout),
+    bytes: Buffer.byteLength(backtest.stdout),
+    trades,
+    barsProcessed,
+  };
+})();
+
+const crates = (() => {
+  const dir = join(ROOT, 'crates');
+  if (!existsSync(dir)) return [];
+  return readdirSync(dir)
+    .filter((name) => statSync(join(dir, name)).isDirectory())
+    .sort()
+    // 整目录统计：`tests/` 下的集成测试同样属于该 crate 的测试面。
+    .map((name) => ({ name, ...scanRust(join(dir, name)) }));
+})();
+
+const pagesDir = join(ROOT, 'ui', 'src', 'pages');
+const pages = existsSync(pagesDir)
+  ? readdirSync(pagesDir)
+      .filter((name) => name.endsWith('.tsx'))
+      .sort()
+  : [];
+
+const tauriSrc = join(ROOT, 'src-tauri', 'src');
+const tauriCommands = walk(tauriSrc, (p) => p.endsWith('.rs')).reduce((sum, file) => {
+  const text = readFileSync(file, 'utf8');
+  return sum + (text.match(/#\[tauri::command\]/g) ?? []).length;
+}, 0);
+
+const tauriConfPath = join(ROOT, 'src-tauri', 'tauri.conf.json');
+const tauriConf = existsSync(tauriConfPath)
+  ? JSON.parse(readFileSync(tauriConfPath, 'utf8'))
+  : {};
+
+const configDir = join(ROOT, 'config');
+const configFiles = existsSync(configDir) ? readdirSync(configDir).sort() : [];
+
+const readVersion = existsSync(join(ROOT, 'VERSION'))
+  ? readFileSync(join(ROOT, 'VERSION'), 'utf8').trim()
+  : null;
+
+const baseline = {
+  schema: 1,
+  generatedAt: new Date().toISOString(),
+  edition: {
+    productName: tauriConf.productName ?? null,
+    identifier: tauriConf.identifier ?? null,
+    version: readVersion,
+    tauriVersion: tauriConf.version ?? null,
+    multiAccountCrate: existsSync(join(ROOT, 'crates', 'mod-multi-account')),
+  },
+  git: {
+    sha: git(['rev-parse', 'HEAD']),
+    branch: git(['rev-parse', '--abbrev-ref', 'HEAD']),
+    dirty: (git(['status', '--porcelain']) ?? '').length > 0,
+  },
+  env: {
+    node: process.version,
+    platform: process.platform,
+    arch: process.arch,
+    rustc: hasCargo ? run('rustc', ['--version']).stdout.trim() || null : null,
+    cargo: hasCargo ? run('cargo', ['--version']).stdout.trim() || null : null,
+  },
+  source: {
+    crates,
+    shell: { ...scanRust(tauriSrc), tauriCommands },
+    ui: { pages, pageCount: pages.length },
+    config: configFiles,
+  },
+  hashes: {
+    engine: hashTree(join(ROOT, 'crates', 'engine', 'src')),
+    core: hashTree(join(ROOT, 'crates', 'core', 'src')),
+    workspace: hashTree(join(ROOT, 'crates')),
+  },
+  tests: {
+    workspace: workspaceTests,
+    shell: shellTests,
+    static: crates.reduce((sum, crate) => sum + crate.tests, 0),
+  },
+  golden,
+};
+
+function printSummary(data) {
+  console.log(`[baseline] ${data.edition.productName} ${data.edition.version} @ ${data.git.sha ?? '?'}`);
+  console.log(`  workspace tests : ${data.tests.workspace.passed ?? '-'} passed / ${data.tests.workspace.failed ?? '-'} failed`);
+  console.log(`  shell tests     : ${data.tests.shell.passed ?? '-'} passed / ${data.tests.shell.failed ?? '-'} failed`);
+  console.log(`  engine hash     : ${data.hashes.engine?.sha256 ?? 'n/a'}`);
+  console.log(`  golden backtest : ${data.golden.sha256 ?? data.golden.skipped ?? data.golden.error}`);
+}
+
+if (COMPARE) {
+  if (!existsSync(COMPARE)) {
+    console.error(`[baseline] 找不到比对目标：${COMPARE}`);
+    process.exit(1);
+  }
+  const previous = JSON.parse(readFileSync(COMPARE, 'utf8'));
+  const rows = [
+    ['engine tree hash', previous.hashes?.engine?.sha256, baseline.hashes.engine?.sha256],
+    ['core tree hash', previous.hashes?.core?.sha256, baseline.hashes.core?.sha256],
+    ['workspace tests passed', previous.tests?.workspace?.passed, baseline.tests.workspace.passed],
+    ['shell tests passed', previous.tests?.shell?.passed, baseline.tests.shell.passed],
+    ['tauri commands', previous.source?.shell?.tauriCommands, baseline.source.shell.tauriCommands],
+    ['ui pages', previous.source?.ui?.pageCount, baseline.source.ui.pageCount],
+    ['golden backtest hash', previous.golden?.sha256, baseline.golden?.sha256],
+  ];
+  let drift = 0;
+  console.log(`[baseline] 与 ${relative(ROOT, resolve(COMPARE))} 比对`);
+  for (const [name, before, now] of rows) {
+    const same = before === now;
+    if (!same) drift += 1;
+    console.log(`  [${same ? 'same' : 'DIFF'}] ${name.padEnd(22)} ${before ?? '-'} / ${now ?? '-'}`);
+  }
+  if (drift > 0) {
+    console.error(`[baseline] 检出 ${drift} 处漂移`);
+    process.exit(1);
+  }
+  console.log('[baseline] 无漂移');
+  process.exit(0);
+}
+
+mkdirSync(dirname(OUT), { recursive: true });
+writeFileSync(OUT, `${JSON.stringify(baseline, null, 2)}\n`);
+printSummary(baseline);
+console.log(`[baseline] 已写入 ${relative(ROOT, OUT)}`);
diff --git a/scripts/set-version.mjs b/scripts/set-version.mjs
new file mode 100644
index 0000000..5e40748
--- /dev/null
+++ b/scripts/set-version.mjs
@@ -0,0 +1,158 @@
+#!/usr/bin/env node
+/**
+ * 版本单一源：仓库根 `VERSION` 是唯一来源，本脚本把它写进各构建清单。
+ *
+ * 用法：
+ *   node scripts/set-version.mjs            # 写入
+ *   node scripts/set-version.mjs --check    # 只校验，不一致时退出码 1
+ *
+ * CI 中若设置了 GITHUB_REF=refs/tags/vX.Y.Z，会额外比对 tag 与 VERSION。
+ *
+ * 覆盖范围：
+ *   Cargo.toml            [workspace.package] version
+ *   src-tauri/Cargo.toml  [package] version（若该文件用 version.workspace = true 则跳过）
+ *   src-tauri/tauri.conf.json
+ *   package.json / ui/package.json
+ *   package-lock.json / ui/package-lock.json（根条目的 version，保持 npm ci 一致）
+ *
+ * 注意：Cargo.lock 里工作区成员的版本由 cargo 在下次构建时自动同步（本项目不用
+ * `--locked`），因此本脚本不直接改写 Cargo.lock。
+ */
+import { existsSync, readFileSync, writeFileSync } from 'node:fs';
+import { dirname, join, resolve } from 'node:path';
+import { fileURLToPath } from 'node:url';
+
+const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
+const CHECK = process.argv.includes('--check');
+const SEMVER = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;
+
+const targets = [
+  { file: 'Cargo.toml', kind: 'toml', section: 'workspace.package' },
+  { file: 'src-tauri/Cargo.toml', kind: 'toml', section: 'package' },
+  { file: 'src-tauri/tauri.conf.json', kind: 'json' },
+  { file: 'package.json', kind: 'json' },
+  { file: 'ui/package.json', kind: 'json' },
+  { file: 'package-lock.json', kind: 'lock' },
+  { file: 'ui/package-lock.json', kind: 'lock' },
+];
+
+function fail(message) {
+  console.error(`[set-version] ${message}`);
+  process.exit(1);
+}
+
+function readVersion() {
+  const file = join(ROOT, 'VERSION');
+  if (!existsSync(file)) fail('缺少 VERSION 文件（仓库根）');
+  const version = readFileSync(file, 'utf8').trim();
+  if (!SEMVER.test(version)) fail(`VERSION 内容不是合法 semver：${JSON.stringify(version)}`);
+  return version;
+}
+
+/** 在 `[section]` 内替换第一个字面量 `version = "..."`；找不到返回 null。 */
+function setTomlVersion(text, section, version) {
+  const lines = text.split('\n');
+  let inSection = false;
+  for (let i = 0; i < lines.length; i += 1) {
+    const trimmed = lines[i].trim();
+    if (trimmed.startsWith('[') && trimmed.endsWith(']')) {
+      inSection = trimmed === `[${section}]`;
+      continue;
+    }
+    if (!inSection) continue;
+    const match = lines[i].match(/^(\s*version\s*=\s*")([^"]*)(")/);
+    if (!match) continue;
+    const found = match[2];
+    if (found !== version) lines[i] = lines[i].replace(/(")[^"]*(")/, `$1${version}$2`);
+    return { text: lines.join('\n'), found };
+  }
+  return null;
+}
+
+function readJson(file) {
+  return JSON.parse(readFileSync(file, 'utf8'));
+}
+
+function writeJson(file, value) {
+  writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`);
+}
+
+const version = readVersion();
+const results = [];
+
+for (const target of targets) {
+  const file = join(ROOT, target.file);
+  if (!existsSync(file)) continue;
+
+  if (target.kind === 'toml') {
+    const text = readFileSync(file, 'utf8');
+    const updated = setTomlVersion(text, target.section, version);
+    if (updated === null) {
+      results.push({ file: target.file, status: 'skip', detail: `无 [${target.section}] 字面量 version` });
+      continue;
+    }
+    const same = updated.found === version;
+    if (!same && !CHECK) writeFileSync(file, updated.text);
+    results.push({
+      file: target.file,
+      status: same ? 'ok' : CHECK ? 'mismatch' : 'updated',
+      detail: `${updated.found} -> ${version}`,
+    });
+    continue;
+  }
+
+  if (target.kind === 'json') {
+    const json = readJson(file);
+    if (json.version === undefined) {
+      results.push({ file: target.file, status: 'skip', detail: '无 version 字段' });
+      continue;
+    }
+    const same = json.version === version;
+    if (!same && !CHECK) {
+      json.version = version;
+      writeJson(file, json);
+    }
+    results.push({
+      file: target.file,
+      status: same ? 'ok' : CHECK ? 'mismatch' : 'updated',
+      detail: `${json.version} -> ${version}`,
+    });
+    continue;
+  }
+
+  // lock：根条目 + packages[""] 两处 version
+  const lock = readJson(file);
+  const rootEntry = lock.packages?.[''];
+  const before = [lock.version, rootEntry?.version].filter((v) => v !== undefined);
+  const same = before.every((v) => v === version);
+  if (!same && !CHECK) {
+    if (lock.version !== undefined) lock.version = version;
+    if (rootEntry?.version !== undefined) rootEntry.version = version;
+    writeJson(file, lock);
+  }
+  results.push({
+    file: target.file,
+    status: same ? 'ok' : CHECK ? 'mismatch' : 'updated',
+    detail: `${before.join(' / ') || '(无)'} -> ${version}`,
+  });
+}
+
+// tag 校验：refs/tags/v0.1.0
+const ref = process.env.GITHUB_REF ?? '';
+const tagVersion = ref.startsWith('refs/tags/v') ? ref.slice('refs/tags/v'.length) : null;
+const tagMismatch = tagVersion !== null && tagVersion !== version;
+
+console.log(`[set-version] VERSION = ${version}${CHECK ? '（check）' : ''}`);
+for (const r of results) {
+  const mark = { ok: 'ok  ', updated: 'write', mismatch: 'DIFF', skip: 'skip' }[r.status];
+  console.log(`  [${mark}] ${r.file.padEnd(28)} ${r.detail}`);
+}
+if (tagVersion !== null) {
+  console.log(`  [${tagMismatch ? 'DIFF' : 'ok  '}] git tag        v${tagVersion}`);
+}
+
+const problems = results.filter((r) => r.status === 'mismatch').length + (tagMismatch ? 1 : 0);
+if (CHECK && problems > 0) {
+  console.error(`[set-version] 校验失败：${problems} 处与 VERSION 不一致`);
+  process.exit(1);
+}
diff --git a/ui/package-lock.json b/ui/package-lock.json
index 7e255bc..094bc92 100644
--- a/ui/package-lock.json
+++ b/ui/package-lock.json
@@ -1,12 +1,12 @@
 {
   "name": "yixinscope-ui",
-  "version": "0.1.0",
+  "version": "0.1.0-alpha.1",
   "lockfileVersion": 3,
   "requires": true,
   "packages": {
     "": {
       "name": "yixinscope-ui",
-      "version": "0.1.0",
+      "version": "0.1.0-alpha.1",
       "dependencies": {
         "@tauri-apps/api": "^2.1.1",
         "react": "^18.3.1",
````

### 3.3 YiXinChasing

基线 `90f5d5f` → 快照 `a6c269b`

```text
 .github/workflows/ci.yml |  24 +++++++
 VERSION                  |   1 +
 scripts/set-version.mjs  | 158 +++++++++++++++++++++++++++++++++++++++++++++++
 3 files changed, 183 insertions(+)
```

````diff
diff --git a/.github/workflows/ci.yml b/.github/workflows/ci.yml
index 3c5519e..2e74391 100644
--- a/.github/workflows/ci.yml
+++ b/.github/workflows/ci.yml
@@ -4,8 +4,32 @@ on:
   push:
     branches: [main, master]
   pull_request:
+  workflow_dispatch:
+  # release.yml 复用同一套门禁。
+  workflow_call:
 
 jobs:
+  meta:
+    name: Version consistency
+    runs-on: ubuntu-latest
+    steps:
+      - uses: actions/checkout@v4
+      - uses: actions/setup-node@v4
+        with:
+          node-version: 24
+      - name: VERSION 与各构建清单一致
+        run: node scripts/set-version.mjs --check
+
+  audit:
+    name: Dependency audit
+    runs-on: ubuntu-latest
+    # 阶段 0 / R0-2：先把已知告警暴露出来，triage 完成后删除 continue-on-error 转正。
+    continue-on-error: true
+    steps:
+      - uses: actions/checkout@v4
+      - uses: taiki-e/install-action@cargo-audit
+      - run: cargo audit
+
   backend:
     name: Rust 测试与静态检查
     runs-on: windows-latest
diff --git a/VERSION b/VERSION
new file mode 100644
index 0000000..6e8bf73
--- /dev/null
+++ b/VERSION
@@ -0,0 +1 @@
+0.1.0
diff --git a/scripts/set-version.mjs b/scripts/set-version.mjs
new file mode 100644
index 0000000..5e40748
--- /dev/null
+++ b/scripts/set-version.mjs
@@ -0,0 +1,158 @@
+#!/usr/bin/env node
+/**
+ * 版本单一源：仓库根 `VERSION` 是唯一来源，本脚本把它写进各构建清单。
+ *
+ * 用法：
+ *   node scripts/set-version.mjs            # 写入
+ *   node scripts/set-version.mjs --check    # 只校验，不一致时退出码 1
+ *
+ * CI 中若设置了 GITHUB_REF=refs/tags/vX.Y.Z，会额外比对 tag 与 VERSION。
+ *
+ * 覆盖范围：
+ *   Cargo.toml            [workspace.package] version
+ *   src-tauri/Cargo.toml  [package] version（若该文件用 version.workspace = true 则跳过）
+ *   src-tauri/tauri.conf.json
+ *   package.json / ui/package.json
+ *   package-lock.json / ui/package-lock.json（根条目的 version，保持 npm ci 一致）
+ *
+ * 注意：Cargo.lock 里工作区成员的版本由 cargo 在下次构建时自动同步（本项目不用
+ * `--locked`），因此本脚本不直接改写 Cargo.lock。
+ */
+import { existsSync, readFileSync, writeFileSync } from 'node:fs';
+import { dirname, join, resolve } from 'node:path';
+import { fileURLToPath } from 'node:url';
+
+const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
+const CHECK = process.argv.includes('--check');
+const SEMVER = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;
+
+const targets = [
+  { file: 'Cargo.toml', kind: 'toml', section: 'workspace.package' },
+  { file: 'src-tauri/Cargo.toml', kind: 'toml', section: 'package' },
+  { file: 'src-tauri/tauri.conf.json', kind: 'json' },
+  { file: 'package.json', kind: 'json' },
+  { file: 'ui/package.json', kind: 'json' },
+  { file: 'package-lock.json', kind: 'lock' },
+  { file: 'ui/package-lock.json', kind: 'lock' },
+];
+
+function fail(message) {
+  console.error(`[set-version] ${message}`);
+  process.exit(1);
+}
+
+function readVersion() {
+  const file = join(ROOT, 'VERSION');
+  if (!existsSync(file)) fail('缺少 VERSION 文件（仓库根）');
+  const version = readFileSync(file, 'utf8').trim();
+  if (!SEMVER.test(version)) fail(`VERSION 内容不是合法 semver：${JSON.stringify(version)}`);
+  return version;
+}
+
+/** 在 `[section]` 内替换第一个字面量 `version = "..."`；找不到返回 null。 */
+function setTomlVersion(text, section, version) {
+  const lines = text.split('\n');
+  let inSection = false;
+  for (let i = 0; i < lines.length; i += 1) {
+    const trimmed = lines[i].trim();
+    if (trimmed.startsWith('[') && trimmed.endsWith(']')) {
+      inSection = trimmed === `[${section}]`;
+      continue;
+    }
+    if (!inSection) continue;
+    const match = lines[i].match(/^(\s*version\s*=\s*")([^"]*)(")/);
+    if (!match) continue;
+    const found = match[2];
+    if (found !== version) lines[i] = lines[i].replace(/(")[^"]*(")/, `$1${version}$2`);
+    return { text: lines.join('\n'), found };
+  }
+  return null;
+}
+
+function readJson(file) {
+  return JSON.parse(readFileSync(file, 'utf8'));
+}
+
+function writeJson(file, value) {
+  writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`);
+}
+
+const version = readVersion();
+const results = [];
+
+for (const target of targets) {
+  const file = join(ROOT, target.file);
+  if (!existsSync(file)) continue;
+
+  if (target.kind === 'toml') {
+    const text = readFileSync(file, 'utf8');
+    const updated = setTomlVersion(text, target.section, version);
+    if (updated === null) {
+      results.push({ file: target.file, status: 'skip', detail: `无 [${target.section}] 字面量 version` });
+      continue;
+    }
+    const same = updated.found === version;
+    if (!same && !CHECK) writeFileSync(file, updated.text);
+    results.push({
+      file: target.file,
+      status: same ? 'ok' : CHECK ? 'mismatch' : 'updated',
+      detail: `${updated.found} -> ${version}`,
+    });
+    continue;
+  }
+
+  if (target.kind === 'json') {
+    const json = readJson(file);
+    if (json.version === undefined) {
+      results.push({ file: target.file, status: 'skip', detail: '无 version 字段' });
+      continue;
+    }
+    const same = json.version === version;
+    if (!same && !CHECK) {
+      json.version = version;
+      writeJson(file, json);
+    }
+    results.push({
+      file: target.file,
+      status: same ? 'ok' : CHECK ? 'mismatch' : 'updated',
+      detail: `${json.version} -> ${version}`,
+    });
+    continue;
+  }
+
+  // lock：根条目 + packages[""] 两处 version
+  const lock = readJson(file);
+  const rootEntry = lock.packages?.[''];
+  const before = [lock.version, rootEntry?.version].filter((v) => v !== undefined);
+  const same = before.every((v) => v === version);
+  if (!same && !CHECK) {
+    if (lock.version !== undefined) lock.version = version;
+    if (rootEntry?.version !== undefined) rootEntry.version = version;
+    writeJson(file, lock);
+  }
+  results.push({
+    file: target.file,
+    status: same ? 'ok' : CHECK ? 'mismatch' : 'updated',
+    detail: `${before.join(' / ') || '(无)'} -> ${version}`,
+  });
+}
+
+// tag 校验：refs/tags/v0.1.0
+const ref = process.env.GITHUB_REF ?? '';
+const tagVersion = ref.startsWith('refs/tags/v') ? ref.slice('refs/tags/v'.length) : null;
+const tagMismatch = tagVersion !== null && tagVersion !== version;
+
+console.log(`[set-version] VERSION = ${version}${CHECK ? '（check）' : ''}`);
+for (const r of results) {
+  const mark = { ok: 'ok  ', updated: 'write', mismatch: 'DIFF', skip: 'skip' }[r.status];
+  console.log(`  [${mark}] ${r.file.padEnd(28)} ${r.detail}`);
+}
+if (tagVersion !== null) {
+  console.log(`  [${tagMismatch ? 'DIFF' : 'ok  '}] git tag        v${tagVersion}`);
+}
+
+const problems = results.filter((r) => r.status === 'mismatch').length + (tagMismatch ? 1 : 0);
+if (CHECK && problems > 0) {
+  console.error(`[set-version] 校验失败：${problems} 处与 VERSION 不一致`);
+  process.exit(1);
+}
````

## 4. 新增文件的完整内容

补丁里已包含这些文件，下面是便于逐行审阅的完整正文。

### 4.1 YiXinTrader / VERSION

`/workspace/YiXinTrader-en264thd/VERSION`

````text
0.1.0
````

### 4.2 YiXinTrader / scripts/set-version.mjs

`/workspace/YiXinTrader-en264thd/scripts/set-version.mjs`

````javascript
#!/usr/bin/env node
/**
 * 版本单一源：仓库根 `VERSION` 是唯一来源，本脚本把它写进各构建清单。
 *
 * 用法：
 *   node scripts/set-version.mjs            # 写入
 *   node scripts/set-version.mjs --check    # 只校验，不一致时退出码 1
 *
 * CI 中若设置了 GITHUB_REF=refs/tags/vX.Y.Z，会额外比对 tag 与 VERSION。
 *
 * 覆盖范围：
 *   Cargo.toml            [workspace.package] version
 *   src-tauri/Cargo.toml  [package] version（若该文件用 version.workspace = true 则跳过）
 *   src-tauri/tauri.conf.json
 *   package.json / ui/package.json
 *   package-lock.json / ui/package-lock.json（根条目的 version，保持 npm ci 一致）
 *
 * 注意：Cargo.lock 里工作区成员的版本由 cargo 在下次构建时自动同步（本项目不用
 * `--locked`），因此本脚本不直接改写 Cargo.lock。
 */
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CHECK = process.argv.includes('--check');
const SEMVER = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;

const targets = [
  { file: 'Cargo.toml', kind: 'toml', section: 'workspace.package' },
  { file: 'src-tauri/Cargo.toml', kind: 'toml', section: 'package' },
  { file: 'src-tauri/tauri.conf.json', kind: 'json' },
  { file: 'package.json', kind: 'json' },
  { file: 'ui/package.json', kind: 'json' },
  { file: 'package-lock.json', kind: 'lock' },
  { file: 'ui/package-lock.json', kind: 'lock' },
];

function fail(message) {
  console.error(`[set-version] ${message}`);
  process.exit(1);
}

function readVersion() {
  const file = join(ROOT, 'VERSION');
  if (!existsSync(file)) fail('缺少 VERSION 文件（仓库根）');
  const version = readFileSync(file, 'utf8').trim();
  if (!SEMVER.test(version)) fail(`VERSION 内容不是合法 semver：${JSON.stringify(version)}`);
  return version;
}

/** 在 `[section]` 内替换第一个字面量 `version = "..."`；找不到返回 null。 */
function setTomlVersion(text, section, version) {
  const lines = text.split('\n');
  let inSection = false;
  for (let i = 0; i < lines.length; i += 1) {
    const trimmed = lines[i].trim();
    if (trimmed.startsWith('[') && trimmed.endsWith(']')) {
      inSection = trimmed === `[${section}]`;
      continue;
    }
    if (!inSection) continue;
    const match = lines[i].match(/^(\s*version\s*=\s*")([^"]*)(")/);
    if (!match) continue;
    const found = match[2];
    if (found !== version) lines[i] = lines[i].replace(/(")[^"]*(")/, `$1${version}$2`);
    return { text: lines.join('\n'), found };
  }
  return null;
}

function readJson(file) {
  return JSON.parse(readFileSync(file, 'utf8'));
}

function writeJson(file, value) {
  writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`);
}

const version = readVersion();
const results = [];

for (const target of targets) {
  const file = join(ROOT, target.file);
  if (!existsSync(file)) continue;

  if (target.kind === 'toml') {
    const text = readFileSync(file, 'utf8');
    const updated = setTomlVersion(text, target.section, version);
    if (updated === null) {
      results.push({ file: target.file, status: 'skip', detail: `无 [${target.section}] 字面量 version` });
      continue;
    }
    const same = updated.found === version;
    if (!same && !CHECK) writeFileSync(file, updated.text);
    results.push({
      file: target.file,
      status: same ? 'ok' : CHECK ? 'mismatch' : 'updated',
      detail: `${updated.found} -> ${version}`,
    });
    continue;
  }

  if (target.kind === 'json') {
    const json = readJson(file);
    if (json.version === undefined) {
      results.push({ file: target.file, status: 'skip', detail: '无 version 字段' });
      continue;
    }
    const same = json.version === version;
    if (!same && !CHECK) {
      json.version = version;
      writeJson(file, json);
    }
    results.push({
      file: target.file,
      status: same ? 'ok' : CHECK ? 'mismatch' : 'updated',
      detail: `${json.version} -> ${version}`,
    });
    continue;
  }

  // lock：根条目 + packages[""] 两处 version
  const lock = readJson(file);
  const rootEntry = lock.packages?.[''];
  const before = [lock.version, rootEntry?.version].filter((v) => v !== undefined);
  const same = before.every((v) => v === version);
  if (!same && !CHECK) {
    if (lock.version !== undefined) lock.version = version;
    if (rootEntry?.version !== undefined) rootEntry.version = version;
    writeJson(file, lock);
  }
  results.push({
    file: target.file,
    status: same ? 'ok' : CHECK ? 'mismatch' : 'updated',
    detail: `${before.join(' / ') || '(无)'} -> ${version}`,
  });
}

// tag 校验：refs/tags/v0.1.0
const ref = process.env.GITHUB_REF ?? '';
const tagVersion = ref.startsWith('refs/tags/v') ? ref.slice('refs/tags/v'.length) : null;
const tagMismatch = tagVersion !== null && tagVersion !== version;

console.log(`[set-version] VERSION = ${version}${CHECK ? '（check）' : ''}`);
for (const r of results) {
  const mark = { ok: 'ok  ', updated: 'write', mismatch: 'DIFF', skip: 'skip' }[r.status];
  console.log(`  [${mark}] ${r.file.padEnd(28)} ${r.detail}`);
}
if (tagVersion !== null) {
  console.log(`  [${tagMismatch ? 'DIFF' : 'ok  '}] git tag        v${tagVersion}`);
}

const problems = results.filter((r) => r.status === 'mismatch').length + (tagMismatch ? 1 : 0);
if (CHECK && problems > 0) {
  console.error(`[set-version] 校验失败：${problems} 处与 VERSION 不一致`);
  process.exit(1);
}
````

### 4.3 YiXinTrader / scripts/baseline.mjs

`/workspace/YiXinTrader-en264thd/scripts/baseline.mjs`

````javascript
#!/usr/bin/env node
/**
 * 合并前基线采集（阶段 1 / M1-0）。
 *
 * 目的：在改结构之前，把「可观测的等价性证据」固化下来，供合并后逐项比对。
 * 产出的 JSON 只记录可复现的度量，不含时间戳以外的随机量。
 *
 * 用法：
 *   node scripts/baseline.mjs                          # 写入 docs/baseline.json
 *   node scripts/baseline.mjs --out baseline/x.json    # 指定输出
 *   node scripts/baseline.mjs --compare baseline/prev.json   # 与基线比对，漂移则退出 1
 *   node scripts/baseline.mjs --strict                 # 缺 cargo/node 时直接失败（CI 用）
 *
 * 采集项：
 *   1. 环境与 git 版本
 *   2. 源码规模与静态测试计数（不依赖编译，任何平台可跑）
 *   3. 工作区测试汇总（cargo test --workspace）
 *   4. 桌面壳测试汇总（cargo test --manifest-path src-tauri/Cargo.toml）
 *   5. engine 源码树哈希（合并后必须逐字节一致）
 *   6. 金标回测：synth 500 根 + sma 回测 --full 的 stdout 哈希
 *   7. 前端页面清单、Tauri 命令数、配置清单
 */
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');

function flagValue(name, fallback = null) {
  const index = process.argv.indexOf(name);
  if (index < 0) return fallback;
  const value = process.argv[index + 1];
  return value && !value.startsWith('--') ? value : fallback;
}
const OUT = resolve(ROOT, flagValue('--out', 'docs/baseline.json'));
const COMPARE = flagValue('--compare', null);
const STRICT = process.argv.includes('--strict');

function run(cmd, cmdArgs, options = {}) {
  const result = spawnSync(cmd, cmdArgs, {
    cwd: options.cwd ?? ROOT,
    encoding: 'utf8',
    maxBuffer: 128 * 1024 * 1024,
    env: { ...process.env, ...(options.env ?? {}) },
  });
  return {
    ok: !result.error && result.status === 0,
    status: result.status,
    stdout: result.stdout ?? '',
    stderr: result.stderr ?? '',
    error: result.error ? String(result.error.message) : null,
  };
}

function git(args) {
  const result = run('git', args);
  return result.ok ? result.stdout.trim() : null;
}

function sha256(input) {
  return createHash('sha256').update(input).digest('hex');
}

function walk(dir, filter) {
  const files = [];
  const visit = (current) => {
    for (const entry of readdirSync(current, { withFileTypes: true })) {
      const path = join(current, entry.name);
      if (entry.isDirectory()) {
        if (entry.name === 'target' || entry.name === 'node_modules') continue;
        visit(path);
      } else if (!filter || filter(path)) {
        files.push(path);
      }
    }
  };
  if (existsSync(dir)) visit(dir);
  return files.sort();
}

function hashTree(dir) {
  if (!existsSync(dir)) return null;
  const hash = createHash('sha256');
  const files = walk(dir);
  for (const file of files) {
    hash.update(relative(ROOT, file).split(sep).join('/'));
    hash.update('\0');
    hash.update(readFileSync(file));
    hash.update('\0');
  }
  return { files: files.length, sha256: hash.digest('hex') };
}

function scanRust(dir) {
  const files = walk(dir, (p) => p.endsWith('.rs'));
  let lines = 0;
  let tests = 0;
  for (const file of files) {
    const text = readFileSync(file, 'utf8');
    lines += text.split('\n').length;
    tests += (text.match(/#\[(?:tokio::)?test\]/g) ?? []).length;
  }
  return { files: files.length, lines, tests };
}

function parseTestSummary(output) {
  const regex = /test result: (\w+)\. (\d+) passed; (\d+) failed; (\d+) ignored/g;
  let suites = 0;
  let passed = 0;
  let failed = 0;
  let ignored = 0;
  for (const match of output.matchAll(regex)) {
    suites += 1;
    passed += Number(match[2]);
    failed += Number(match[3]);
    ignored += Number(match[4]);
  }
  return { suites, passed, failed, ignored };
}

const hasCargo = run('cargo', ['--version']).ok;
if (!hasCargo && STRICT) {
  console.error('[baseline] --strict 要求 cargo 可用，但当前环境找不到 cargo');
  process.exit(1);
}

const workspaceTests = (() => {
  if (!hasCargo) return { skipped: 'cargo not found' };
  const result = run('cargo', ['test', '--workspace', '--no-fail-fast']);
  return { ...parseTestSummary(result.stdout + result.stderr), exitCode: result.status };
})();

const shellTests = (() => {
  if (!hasCargo) return { skipped: 'cargo not found' };
  // `generate_context!` 要求 frontendDist 目录存在，CI 里通常先 stub 一个空目录。
  const dist = join(ROOT, 'ui', 'dist');
  if (!existsSync(dist)) mkdirSync(dist, { recursive: true });
  const result = run('cargo', [
    'test',
    '--manifest-path',
    'src-tauri/Cargo.toml',
    '--no-fail-fast',
  ]);
  return { ...parseTestSummary(result.stdout + result.stderr), exitCode: result.status };
})();

const golden = (() => {
  if (!hasCargo) return { skipped: 'cargo not found' };
  const workdir = mkdtempSync(join(tmpdir(), 'yixin-baseline-'));
  // CLI 的 tracing 默认写 stdout，日志时间戳会污染金标哈希；这里只关日志、不改产品行为。
  const quiet = { RUST_LOG: 'off' };
  const base = ['run', '-q', '-p', 'yixin-cli', '--', '--root', workdir];
  const synth = run('cargo', [...base, 'synth', '--instrument', 'rb', '--bars', '500'], {
    env: quiet,
  });
  if (!synth.ok) {
    return { error: 'synth failed', exitCode: synth.status, stderr: synth.stderr.slice(-1500) };
  }
  const backtest = run('cargo', [
    ...base,
    'backtest',
    '--instrument',
    'rb',
    '--strategy',
    'sma',
    '--fast',
    '5',
    '--slow',
    '20',
    '--lots',
    '1',
    '--full',
  ], { env: quiet });
  if (!backtest.ok) {
    return {
      error: 'backtest failed',
      exitCode: backtest.status,
      stderr: backtest.stderr.slice(-1500),
    };
  }
  let trades = null;
  let barsProcessed = null;
  try {
    const parsed = JSON.parse(backtest.stdout);
    trades = Array.isArray(parsed.trades) ? parsed.trades.length : null;
    barsProcessed = parsed.bars_processed ?? null;
  } catch {
    // 输出不是 JSON 时保留 null，哈希仍然可用作回归基线。
  }
  return {
    input: { instrument: 'rb', bars: 500, seed: 20260101, strategy: 'sma', fast: 5, slow: 20 },
    sha256: sha256(backtest.stdout),
    bytes: Buffer.byteLength(backtest.stdout),
    trades,
    barsProcessed,
  };
})();

const crates = (() => {
  const dir = join(ROOT, 'crates');
  if (!existsSync(dir)) return [];
  return readdirSync(dir)
    .filter((name) => statSync(join(dir, name)).isDirectory())
    .sort()
    // 整目录统计：`tests/` 下的集成测试同样属于该 crate 的测试面。
    .map((name) => ({ name, ...scanRust(join(dir, name)) }));
})();

const pagesDir = join(ROOT, 'ui', 'src', 'pages');
const pages = existsSync(pagesDir)
  ? readdirSync(pagesDir)
      .filter((name) => name.endsWith('.tsx'))
      .sort()
  : [];

const tauriSrc = join(ROOT, 'src-tauri', 'src');
const tauriCommands = walk(tauriSrc, (p) => p.endsWith('.rs')).reduce((sum, file) => {
  const text = readFileSync(file, 'utf8');
  return sum + (text.match(/#\[tauri::command\]/g) ?? []).length;
}, 0);

const tauriConfPath = join(ROOT, 'src-tauri', 'tauri.conf.json');
const tauriConf = existsSync(tauriConfPath)
  ? JSON.parse(readFileSync(tauriConfPath, 'utf8'))
  : {};

const configDir = join(ROOT, 'config');
const configFiles = existsSync(configDir) ? readdirSync(configDir).sort() : [];

const readVersion = existsSync(join(ROOT, 'VERSION'))
  ? readFileSync(join(ROOT, 'VERSION'), 'utf8').trim()
  : null;

const baseline = {
  schema: 1,
  generatedAt: new Date().toISOString(),
  edition: {
    productName: tauriConf.productName ?? null,
    identifier: tauriConf.identifier ?? null,
    version: readVersion,
    tauriVersion: tauriConf.version ?? null,
    multiAccountCrate: existsSync(join(ROOT, 'crates', 'mod-multi-account')),
  },
  git: {
    sha: git(['rev-parse', 'HEAD']),
    branch: git(['rev-parse', '--abbrev-ref', 'HEAD']),
    dirty: (git(['status', '--porcelain']) ?? '').length > 0,
  },
  env: {
    node: process.version,
    platform: process.platform,
    arch: process.arch,
    rustc: hasCargo ? run('rustc', ['--version']).stdout.trim() || null : null,
    cargo: hasCargo ? run('cargo', ['--version']).stdout.trim() || null : null,
  },
  source: {
    crates,
    shell: { ...scanRust(tauriSrc), tauriCommands },
    ui: { pages, pageCount: pages.length },
    config: configFiles,
  },
  hashes: {
    engine: hashTree(join(ROOT, 'crates', 'engine', 'src')),
    core: hashTree(join(ROOT, 'crates', 'core', 'src')),
    workspace: hashTree(join(ROOT, 'crates')),
  },
  tests: {
    workspace: workspaceTests,
    shell: shellTests,
    static: crates.reduce((sum, crate) => sum + crate.tests, 0),
  },
  golden,
};

function printSummary(data) {
  console.log(`[baseline] ${data.edition.productName} ${data.edition.version} @ ${data.git.sha ?? '?'}`);
  console.log(`  workspace tests : ${data.tests.workspace.passed ?? '-'} passed / ${data.tests.workspace.failed ?? '-'} failed`);
  console.log(`  shell tests     : ${data.tests.shell.passed ?? '-'} passed / ${data.tests.shell.failed ?? '-'} failed`);
  console.log(`  engine hash     : ${data.hashes.engine?.sha256 ?? 'n/a'}`);
  console.log(`  golden backtest : ${data.golden.sha256 ?? data.golden.skipped ?? data.golden.error}`);
}

if (COMPARE) {
  if (!existsSync(COMPARE)) {
    console.error(`[baseline] 找不到比对目标：${COMPARE}`);
    process.exit(1);
  }
  const previous = JSON.parse(readFileSync(COMPARE, 'utf8'));
  const rows = [
    ['engine tree hash', previous.hashes?.engine?.sha256, baseline.hashes.engine?.sha256],
    ['core tree hash', previous.hashes?.core?.sha256, baseline.hashes.core?.sha256],
    ['workspace tests passed', previous.tests?.workspace?.passed, baseline.tests.workspace.passed],
    ['shell tests passed', previous.tests?.shell?.passed, baseline.tests.shell.passed],
    ['tauri commands', previous.source?.shell?.tauriCommands, baseline.source.shell.tauriCommands],
    ['ui pages', previous.source?.ui?.pageCount, baseline.source.ui.pageCount],
    ['golden backtest hash', previous.golden?.sha256, baseline.golden?.sha256],
  ];
  let drift = 0;
  console.log(`[baseline] 与 ${relative(ROOT, resolve(COMPARE))} 比对`);
  for (const [name, before, now] of rows) {
    const same = before === now;
    if (!same) drift += 1;
    console.log(`  [${same ? 'same' : 'DIFF'}] ${name.padEnd(22)} ${before ?? '-'} / ${now ?? '-'}`);
  }
  if (drift > 0) {
    console.error(`[baseline] 检出 ${drift} 处漂移`);
    process.exit(1);
  }
  console.log('[baseline] 无漂移');
  process.exit(0);
}

mkdirSync(dirname(OUT), { recursive: true });
writeFileSync(OUT, `${JSON.stringify(baseline, null, 2)}\n`);
printSummary(baseline);
console.log(`[baseline] 已写入 ${relative(ROOT, OUT)}`);
````

### 4.4 YiXinScope / VERSION

`/workspace/YiXinScope-z386hwa4/VERSION`

````text
0.1.0-alpha.1
````

### 4.5 YiXinChasing / VERSION

`/workspace/YiXinChasing-5ey0st2y/VERSION`

````text
0.1.0
````

## 5. 审阅关注点

1. **clippy 挂起**：`continue-on-error: true` 是否接受。接受则存量告警清零后删一行转正；不接受则本轮就应改为硬门禁，但需要先在装有 Rust 的 Windows 机器上跑一次 `cargo clippy --workspace --all-targets -- -D warnings` 得到告警清单。
2. **版本值**：Scope 维持 `0.1.0-alpha.1`、Trader 与 Chasing 为 `0.1.0`。合并后统一。
3. **lockfile 回写方式**：脚本用 JSON 解析回写 `package-lock.json`，依赖 npm 的 2 空格缩进约定；升级 npm 主版本后如格式变化需复核 diff。
4. **基线未落库**：`docs/baseline.json` 只作为 CI artifact，建议把首次绿色运行的产物提交为合并前参照，之后 `--compare` 才有对象。
5. **丢失的方案文档**：`docs/phase0-release-and-phase1-merge.md` 需要重建，否则 R0-3 及之后的执行缺少依据。

## 6. 未验证项

- `cargo test` 真实通过数、金标回测哈希：执行环境无 Rust 工具链（`cargo: command not found`），这两项只能在 Windows CI 上产生。
- CI YAML 未做机器解析（环境无 YAML 解析器），按现有 job 结构逐行核对。
- `cargo audit` 的告警数量未知，因此 job 暂挂。

## 7. 复现与应用

```bash
# 逐仓库查看本轮改动
git -C YiXinTrader-en264thd diff 007c655 e018750
git -C YiXinScope-z386hwa4   diff 5520aa2 80d19eb
git -C YiXinChasing-5ey0st2y diff 90f5d5f a6c269b

# 导出为可单独应用的补丁（按仓库分别应用，路径是仓库相对路径）
git -C YiXinTrader-en264thd diff 007c655 e018750 > trader.patch

# 校验脚本（任何有 Node 18+ 的环境）
node scripts/set-version.mjs --check
node scripts/baseline.mjs --out docs/baseline.json --strict   # 需 cargo
```

> 本文件本身是审阅产物，放在 `docs/review/` 下，不属于上述补丁内容；确认后可删除。
