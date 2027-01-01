#!/usr/bin/env node
// `rkp('bun', options)` against `Bun.build(options)`: each program of lib/bun-in-code.mjs runs in Bun with both, and in Node with Pack, and has to say the same.
//
//   pnpm install --dir test-deps-libraries --frozen-lockfile --ignore-scripts          (RATHKIT_BUN names another Bun)
//   node tools/run-bun.mjs [path/to/rkp] [part of a title]
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const root = path.dirname(import.meta.dirname);
const bin = path.resolve(process.argv[2] || process.env.RATHKIT_PACK_BIN || path.join(root, 'target', 'release', process.platform === 'win32' ? 'rkp.exe' : 'rkp'));

/** The program in the package of this platform. */
function installed() {
  const beside = path.join(process.env.RATHKIT_LIBRARY_DEPS ?? path.join(root, 'test-deps-libraries'), 'node_modules', '@oven');
  const all = (fs.existsSync(beside) ? fs.readdirSync(beside) : []).map((name) => path.join(beside, name, 'bin', process.platform === 'win32' ? 'bun.exe' : 'bun'));
  return all.find((file) => fs.existsSync(file) && spawnSync(file, ['--version']).status === 0);
}
const bun = process.env.RATHKIT_BUN ?? installed();
if (!bun) {
  console.log('bun: test-deps-libraries is not installed, or has no Bun for this machine; nothing is checked');
  process.exit(0);
}

const work = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'run-bun-')));
const answers = (program, who) => {
  const dir = path.join(work, `${who}-${path.basename(program)}`);
  fs.mkdirSync(dir);
  const { stdout, stderr } = spawnSync(program, [path.join(import.meta.dirname, 'lib', 'bun-in-code.mjs'), who, process.argv[3] ?? ''], { cwd: dir, encoding: 'utf8', maxBuffer: 1 << 26, timeout: 110000, env: { ...process.env, RATHKIT_PACK_BIN: bin, NODE_ENV: '', PUBLIC_A: 'public', OTHER: 'other' } });
  const said = new Map(stdout.split('\n').filter((line) => line.startsWith('CASE ')).map((line) => JSON.parse(line.slice(5))));
  if (!said.size) console.log(`${who}: ${stdout.slice(-2000)}${stderr.slice(-2000)}`);
  return said;
};
const real = answers(bun, 'bun');
let failed = real.size ? 0 : 1;
let count = 0;
for (const [where, said] of [['in Bun', answers(bun, 'pack')], ['in Node', answers(process.execPath, 'pack')]]) {
  for (const [title, wanted] of real) {
    if (!said.has(title) && where === 'in Node' && /^(?:data files|Node's modules)/.test(title)) continue;
    count++;
    const [a, b] = [JSON.stringify(wanted, null, 1), JSON.stringify(said.get(title), null, 1) ?? 'nothing'];
    if (a === b) continue;
    failed++;
    const [left, right] = [a.split('\n'), b.split('\n')];
    console.log(`FAIL ${title} (${where})\n${left.map((line, i) => (line === right[i] ? null : `  Bun  ${line}\n  Pack ${right[i]}`)).filter(Boolean).slice(0, 14).join('\n')}`);
  }
}
fs.rmSync(work, { recursive: true, force: true });
console.log(failed === 0 ? `all ${count} programs do the same with Pack as with Bun` : `${failed} of ${count} programs do something else with Pack`);
process.exit(failed === 0 ? 0 : 1);
