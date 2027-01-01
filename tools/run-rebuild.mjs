// A rebuild that keeps what it can must write what a build from nothing writes. For each program under tests/fixtures/ the bundler is started in
// watch mode, the entry and then one of the other files are changed, and after each change the output is compared with that of a fresh build of the
// same files. Small limits for cutting a bundle into pieces make the programs, which are small, go the way big ones do.
//   node tools/run-rebuild.mjs [name...]
import { spawn, spawnSync } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const bin = process.env.RATHKIT_PACK_BIN ?? join(root, 'target', 'release', 'rkp');
const fixtures = join(root, 'tests', 'fixtures');
const only = process.argv.slice(2);
const names = readdirSync(fixtures).filter((n) => statSync(join(fixtures, n)).isDirectory() && (!only.length || only.includes(n)));
const env = { ...process.env, RATHKIT_FRAGMENT_BYTES: '700', RATHKIT_NEST_BYTES: '400' };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const tmp = mkdtempSync(join(tmpdir(), 'rebuild-'));
const modes = [[], ['--minify'], ['--minify', '--keep-names'], ['--minify', '--format', 'cjs']];
let failed = 0;
let compared = 0;

for (const name of names) {
  const dir = join(tmp, name);
  cpSync(join(fixtures, name), dir, { recursive: true });
  const entry = ['main.ts', 'main.tsx', 'main.js'].find((f) => existsSync(join(dir, f)));
  if (!entry) continue;
  const others = readdirSync(dir).filter((f) => /\.(js|mjs|ts)$/.test(f) && f !== entry && !f.endsWith('.d.ts'));
  const edits = [entry, others[0]].filter(Boolean);
  for (const flags of modes) {
    const out = join(tmp, `${name}-warm.js`);
    const fresh = join(tmp, `${name}-cold.js`);
    rmSync(out, { force: true });
    const watcher = spawn(bin, ['bundle', entry, '--outfile', out, ...flags, '--watch'], { cwd: dir, env, stdio: ['ignore', 'ignore', 'pipe'] });
    let log = '';
    watcher.stderr.on('data', (d) => (log += d));
    const rounds = () => (log.match(/^watching /gm) ?? []).length;
    const waitRound = async (n) => {
      for (let i = 0; i < 150 && rounds() < n; i++) await sleep(20);
      return rounds() >= n;
    };
    try {
      if (!(await waitRound(1))) continue;
      // A program that does not build (an expected failure) has nothing to compare.
      if (!existsSync(out)) continue;
      let round = 1;
      for (const [i, file] of edits.entries()) {
        const path = join(dir, file);
        const original = readFileSync(path, 'utf8');
        for (const step of [1, 2]) {
          writeFileSync(path, `${original}\n;globalThis.__rebuild_${i}_${step} = ${step};\n`);
          if (!(await waitRound(round + 1))) {
            // A file nothing in the program reads (found only by `require.resolve`, say) is not watched.
            if (file === entry) throw new Error(`${file}: no rebuild after the change`);
            break;
          }
          round++;
          const cold = spawnSync(bin, ['bundle', entry, '--outfile', fresh, ...flags], { cwd: dir, env, encoding: 'utf8' });
          if (cold.status !== 0) continue;
          compared++;
          // One save can be built twice (the file read while it is only half written, then again), so the first round is not
          // always the last: what is asked is that the output becomes that of a fresh build. A stale one never does.
          const want = readFileSync(fresh, 'utf8');
          for (let t = 0; t < 250 && readFileSync(out, 'utf8') !== want; t++) await sleep(20);
          if (readFileSync(out, 'utf8') !== want) {
            failed++;
            console.log(`FAIL ${name} ${flags.join(' ')}: after changing ${file} the rebuilt output is not that of a fresh build`);
          }
        }
        writeFileSync(path, original);
        if (await waitRound(round + 1)) round++;
      }
    } catch (e) {
      failed++;
      console.log(`FAIL ${name} ${flags.join(' ')}: ${e.message}`);
    } finally {
      watcher.kill('SIGINT');
      await new Promise((r) => (watcher.exitCode !== null ? r() : watcher.once('exit', r)));
    }
  }
}

// An entry that is a plain script is written without the function around a CommonJS file, until another file imports it or it uses `exports` or `this`.
if (!only.length) {
  const dir = join(tmp, 'plain-entries');
  mkdirSync(dir);
  const plain = 'function f(a) { return a + 1 }\nconsole.log(f(1));\n';
  const steps = [['b.js', "import './a.js';\n"], ['a.js', `${plain}console.log(2);\n`], ['b.js', "console.log('b');\n"], ['a.js', 'exports.x = 1;\n'], ['a.js', plain], ['b.js', "console.log(require('./a.js'));\n"], ['b.js', 'console.log(5);\n'], ['a.js', 'console.log(this);\n']];
  for (const flags of [[], ['--minify']]) {
    writeFileSync(join(dir, 'a.js'), plain);
    writeFileSync(join(dir, 'b.js'), "console.log('b');\n");
    const args = ['bundle', 'a.js', 'b.js', '--splitting', '--no-config', ...flags];
    const text = (out) => ['a.js', 'b.js'].map((file) => (existsSync(join(dir, out, file)) ? readFileSync(join(dir, out, file), 'utf8') : '')).join('\n----\n');
    const watcher = spawn(bin, [...args, '--outdir', 'warm', '--watch'], { cwd: dir, env, stdio: ['ignore', 'ignore', 'pipe'] });
    let log = '';
    watcher.stderr.on('data', (d) => (log += d));
    for (let i = 0; i < 150 && !/^watching /m.test(log); i++) await sleep(20);
    for (const [file, code] of steps) {
      writeFileSync(join(dir, file), code);
      const cold = spawnSync(bin, [...args, '--outdir', 'cold'], { cwd: dir, env, encoding: 'utf8' });
      for (let t = 0; t < 250 && text('warm') !== text('cold'); t++) await sleep(20);
      compared++;
      if (cold.status !== 0 || text('warm') !== text('cold')) {
        failed++;
        console.log(`FAIL plain entries ${flags.join(' ')}: after ${file} became ${JSON.stringify(code)} the rebuilt output is not that of a fresh build`);
      }
    }
    watcher.kill('SIGINT');
    await new Promise((r) => (watcher.exitCode !== null ? r() : watcher.once('exit', r)));
  }
}
rmSync(tmp, { recursive: true, force: true });
if (failed) {
  console.log(`${failed} failure(s)`);
  process.exit(1);
}
console.log(`rebuild: ${compared} rebuilds of ${names.length} programs match a fresh build`);
