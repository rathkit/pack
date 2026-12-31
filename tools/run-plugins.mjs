// Tests for plugins. Each program under tests/plugins/ has a rathkit.config.mjs that lists plugins
// (Rollup, Vite, esbuild, webpack loaders); it is bundled in several output modes and run with
// Node. What it prints must equal expected.txt, and the log a plugin writes at the end (if the
// program has expected-hooks.log) must equal that file.
//   node tools/run-plugins.mjs [name...]
import { spawnSync } from 'node:child_process';
import { readdirSync, statSync, mkdtempSync, rmSync, readFileSync, existsSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { tmpdir } from 'node:os';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const bin = process.env.RATHKIT_PACK_BIN ?? join(root, 'target', 'release', 'rkp');
const base = join(root, 'tests', 'plugins');
const only = process.argv.slice(2);
const names = readdirSync(base).filter((n) => statSync(join(base, n)).isDirectory() && (!only.length || only.includes(n)));
const tmp = mkdtempSync(join(tmpdir(), 'plugins-'));
let failed = 0, builds = 0;
for (const name of names) {
  const dir = join(base, name);
  const expected = readFileSync(join(dir, 'expected.txt'), 'utf8');
  // A program that checks source maps needs them in every build.
  let modes = name.startsWith('source-maps') ? [['--sourcemap'], ['--sourcemap', '--minify'], ['--sourcemap', '--format', 'cjs']] : [[], ['--minify'], ['--format', 'cjs'], ['--sourcemap']];
  // A program with an esm-only file needs several output files, which only the esm format has.
  if (existsSync(join(dir, 'esm-only'))) modes = modes.filter((m) => !m.includes('cjs'));
  for (const flags of modes) {
    const out = join(tmp, `${name}-${flags.join('') || 'plain'}`);
    const file = join(out, flags.includes('cjs') ? 'bundle.cjs' : 'bundle.mjs');
    const env = { ...process.env, OUT_DIR: out, BUNDLE: file };
    const b = spawnSync(bin, ['bundle', 'main.js', '--outfile', file, ...flags], { cwd: dir, encoding: 'utf8', env });
    builds++;
    let problem = null;
    if (b.status !== 0) problem = `bundler failed: ${b.stderr.trim()}`;
    else {
      const r = spawnSync('node', ['--no-warnings', '--enable-source-maps', file], { cwd: dir, encoding: 'utf8', env });
      if (r.stdout !== expected || r.status !== 0) problem = `output differs (${flags.join(' ')})\n--- expected\n${expected}--- got (exit ${r.status})\n${r.stdout}${r.stderr}`;
      const hooks = join(dir, 'expected-hooks.log');
      if (!problem && existsSync(hooks)) {
        const written = ['hooks.log', 'esbuild.log'].map((f) => join(out, f)).find(existsSync);
        const got = written ? readFileSync(written, 'utf8') : '(no log was written)';
        if (got !== readFileSync(hooks, 'utf8')) problem = `hook log differs: ${JSON.stringify(got)} vs ${JSON.stringify(readFileSync(hooks, 'utf8'))}`;
      }
    }
    if (problem) {
      failed++;
      console.log(`FAIL ${name} [${flags.join(' ')}]: ${problem}`);
    }
  }
}
// The names of the output are templates: the small builds that a loader's result is run in have a made-up name, which must not go into one.
if (!only.length || only.includes('webpack-extract-css')) {
  const out = join(tmp, 'extract-names');
  const b = spawnSync(bin, ['bundle', 'main.js', '--outdir', out, '--splitting', '--entry-names=static/[name].[hash]', '--chunk-names=static/[name].[hash]'], { cwd: join(base, 'webpack-extract-css'), encoding: 'utf8' });
  builds++;
  const written = existsSync(join(out, 'static')) ? readdirSync(join(out, 'static')) : [];
  const sheet = written.find((f) => /^main\..+\.css$/.test(f));
  if (b.status !== 0 || !sheet || !readFileSync(join(out, 'static', sheet), 'utf8').includes('.card_x1')) {
    failed++;
    console.log(`FAIL webpack-extract-css with name templates (exit ${b.status}, wrote ${written.join(', ') || 'nothing'}): ${b.stderr}`);
  }
}

console.log(failed ? `${failed} failure(s)` : `all ${builds} plugin builds agree`);
if (!failed) try { rmSync(tmp, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch {} // Windows may still hold a file of a process that just ended
process.exit(failed ? 1 : 0);
