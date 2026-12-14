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
