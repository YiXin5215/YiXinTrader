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
