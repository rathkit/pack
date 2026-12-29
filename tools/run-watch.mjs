// Tests for --watch: the bundler rebuilds when a file it read changes, plugins hear about it (buildStart,
// watchChange, closeWatcher), a changed config starts everything again, and Ctrl-C ends it cleanly.
//   node tools/run-watch.mjs
import { spawn } from 'node:child_process';
import { mkdtempSync, writeFileSync, utimesSync, readFileSync, existsSync, rmSync, mkdirSync, openSync, writeSync, closeSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { tmpdir } from 'node:os';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const bin = process.env.RATHKIT_PACK_BIN ?? join(root, 'target', 'release', 'rkp');
const dir = mkdtempSync(join(tmpdir(), 'watch-'));
const out = join(dir, 'out', 'bundle.mjs');
const log = join(dir, 'hooks.log');
const write = (name, text) => writeFileSync(join(dir, name), text);
const config = (banner) => `
import fs from 'node:fs';
const note = (text) => fs.appendFileSync(${JSON.stringify(log)}, text + '\\n');
export default {
  plugins: [{
    name: 'recorder',
    buildStart() { note('start watch=' + this.meta.watchMode); },
    watchChange(id, { event }) { note('change ' + id.split(/[\\\\/]/).pop() + ' ' + event); },
    renderChunk(code) { return { code: ${JSON.stringify(banner)} + '\\n' + code, map: null }; },
    closeWatcher() { note('closeWatcher'); },
  }],
};
`;
write('dep.js', 'export const value = "v1";\n');
write('main.js', 'import { value } from "./dep.js";\nconsole.log(value);\n');
write('rathkit.config.mjs', config('// config one'));
writeFileSync(log, '');

const child = spawn(bin, ['bundle', 'main.js', '--outfile', out, '--watch'], { cwd: dir, stdio: ['ignore', 'ignore', 'pipe'] });
let stderr = '';
child.stderr.on('data', (d) => (stderr += d));
const exited = new Promise((resolve) => child.on('exit', (code, signal) => resolve({ code, signal })));

const until = async (what, check, ms = 15000) => {
  const start = Date.now();
  while (Date.now() - start < ms) {
    try {
      if (check()) return;
    } catch {}
    await new Promise((r) => setTimeout(r, 40));
  }
  throw new Error(`timed out waiting for ${what}\n--- stderr\n${stderr}\n--- log\n${readFileSync(log, 'utf8')}`);
};
const output = () => readFileSync(out, 'utf8');
// The watcher writes the output, then arms its watches, then says "watching N files". A change made before that line may fall between the build's
// read and the new watch, so the next change waits for it.
const settled = () => until('the watcher to settle', () => /watching \d+ files[^\n]*\n$/.test(stderr));
let failed = null;
try {
  await until('the first build', () => output().includes('v1') && output().startsWith('// config one'));
  await settled();

  write('dep.js', 'export const value = "v2";\n');
  await until('a rebuild after dep.js changed', () => output().includes('v2'));
  await settled();

  // A file the build did not read before: main.js now imports it, and it is watched from then on.
  write('extra.js', 'export const extra = "x1";\n');
  write('main.js', 'import { value } from "./dep.js";\nimport { extra } from "./extra.js";\nconsole.log(value, extra);\n');
  await until('a rebuild with extra.js', () => output().includes('x1'));
  await settled();
  // A change of size too: the watcher compares the modification time and the size, and a write that follows the last build by less
  // than a clock tick of the file system (a few milliseconds) with the same size looks like no change.
  write('extra.js', 'export const extra = "x2-changed";\n');
  await until('a rebuild after extra.js changed', () => output().includes('x2-changed'));
  await settled();

  // A file added to a directory that `import.meta.glob` lists is picked up, though no file the build read changed.
  mkdirSync(join(dir, 'items'));
  write('items/a.js', 'export default "g1";\n');
  write('main.js', 'import { value } from "./dep.js";\nimport { extra } from "./extra.js";\nconst items = import.meta.glob("./items/*.js", { eager: true, import: "default" });\nconsole.log(value, extra, items);\n');
  await until('a build that lists items', () => output().includes('g1'));
  await settled();
  write('items/b.js', 'export default "g2";\n');
  await until('a rebuild with a file added to the glob', () => output().includes('g2'));
  await settled();
  // A file whose content comes a moment after the file: while the build runs that its appearance started, or before.
  for (let i = 0; i < 12; i++) {
    const fd = openSync(join(dir, `items/late${i}.js`), 'w');
    const from = performance.now();
    while (performance.now() - from < i * 0.5);
    writeSync(fd, `export default "late ${i}";\n`);
    closeSync(fd);
    await until(`a rebuild with what was written to a new file ${i * 0.5} ms after it was made`, () => output().includes(`"late ${i}"`));
  }
  await settled();

  // The config is read again, so the new plugin's banner shows.
  write('rathkit.config.mjs', config('// config two'));
  await until('a restart with the new config', () => output().startsWith('// config two'));

  write('dep.js', 'export const value = "v3";\n');
  await until('a rebuild after the restart', () => output().includes('v3'));

  child.kill('SIGINT');
  const { code } = await Promise.race([exited, new Promise((_, no) => setTimeout(() => no(new Error('did not stop on SIGINT')), 10000))]);
  // Windows has no SIGINT to send a child: Node ends it at once, so the clean stop (exit 0, closeWatcher) can be checked on other systems only.
  const windows = process.platform === 'win32';
  if (!windows && code !== 0) throw new Error(`exit code ${code}\n${stderr}`);
  const lines = readFileSync(log, 'utf8').trim().split('\n');
  const text = lines.join(' | ');
  for (const wanted of ['start watch=true', 'change dep.js update', 'change extra.js update', ...(windows ? [] : ['closeWatcher'])]) {
    if (!text.includes(wanted)) throw new Error(`the plugin never logged "${wanted}": ${text}`);
  }
  // Every change comes before the build it causes.
  const first = lines.indexOf('change dep.js update');
  if (lines[first + 1] !== 'start watch=true') throw new Error(`expected a build to follow the change: ${text}`);
} catch (error) {
  failed = error;
  child.kill('SIGKILL');
}
if (failed) {
  console.log(`FAIL watch: ${failed.message}`);
  process.exit(1);
}
console.log('watch: rebuilds, hooks, restart on config change and Ctrl-C all work');
// A killed server (and its plugin host) may still hold the folder for a moment on Windows, which cannot delete what a process is in.
try {
  rmSync(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 250 });
} catch (error) {
  if (process.platform !== 'win32') throw error;
}

// Without plugins a module that did not change is kept between builds (not read or parsed again), and with file events (Linux) so is
// where its imports were found; a file made or removed beside it still changes what `./a` means, and an editor's save by rename is seen.
{
  const { renameSync, unlinkSync } = await import('node:fs');
  const plain = mkdtempSync(join(tmpdir(), 'watch-plain-'));
  const put = (name, text) => writeFileSync(join(plain, name), text);
  const target = join(plain, 'out.mjs');
  put('a.js', 'export const a = "from-js";\n');
  put('dep.js', 'export const v = "v1";\n');
  put('main.js', 'import { a } from "./a";\nimport { v } from "./dep.js";\nconsole.log(a, v);\n');
  const watcher = spawn(bin, ['bundle', 'main.js', '--outfile', target, '--watch'], { cwd: plain, stdio: ['ignore', 'ignore', 'pipe'] });
  let log2 = '';
  watcher.stderr.on('data', (d) => (log2 += d));
  const seen = async (what, check) => {
    const start = Date.now();
    while (Date.now() - start < 15000) {
      try {
        if (check(readFileSync(target, 'utf8'))) return;
      } catch {}
      await new Promise((r) => setTimeout(r, 20));
    }
    throw new Error(`timed out waiting for ${what}\n${log2}`);
  };
  let problem = null;
  try {
    await seen('the first build', (t) => t.includes('from-js') && t.includes('v1'));
    // A save by writing a new file and renaming it over the old one.
    put('dep.tmp', 'export const v = "v2";\n');
    renameSync(join(plain, 'dep.tmp'), join(plain, 'dep.js'));
    await seen('a rebuild after a rename save', (t) => t.includes('v2'));
    // `./a` now finds a.ts first; main.js did not change, and the next build is for another file.
    put('a.ts', 'export const a: string = "from-ts";\n');
    put('dep.js', 'export const v = "v3-changed";\n');
    await seen('the new file taking the import', (t) => t.includes('from-ts') && t.includes('v3-changed'));
    unlinkSync(join(plain, 'a.ts'));
    put('dep.js', 'export const v = "v4-changed-again";\n');
    await seen('the removed file giving the import back', (t) => t.includes('from-js') && t.includes('v4-changed-again') && !t.includes('from-ts'));
  } catch (error) {
    problem = error;
  }
  watcher.kill('SIGKILL');
  await new Promise((r) => watcher.on('exit', r));
  if (problem) {
    console.log(`FAIL watch without plugins: ${problem.message}`);
    process.exit(1);
  }
  console.log('watch without plugins: rename saves, and files made or removed beside kept modules, are seen');
  try {
    rmSync(plain, { recursive: true, force: true, maxRetries: 20, retryDelay: 250 });
  } catch (error) {
    if (process.platform !== 'win32') throw error;
  }
}

// The output beside the sources: writing it again is no reason to look every import up again, and a file that is new beside them still is.
{
  const beside = mkdtempSync(join(tmpdir(), 'watch-beside-'));
  const put = (name, text) => writeFileSync(join(beside, name), text);
  put('main.js', 'import { a } from "./a";\nconsole.log(a);\n');
  put('a.js', 'export const a = "v0";\n');
  const watcher = spawn(bin, ['bundle', 'main.js', '--outfile', 'bundle.js', '--watch', '--no-config'], { cwd: beside, stdio: ['ignore', 'ignore', 'pipe'], env: { ...process.env, RATHKIT_TIMING: '1' } });
  let heard = '';
  watcher.stderr.on('data', (d) => (heard += d));
  const wait = async (what, check) => {
    const start = Date.now();
    while (Date.now() - start < 15000) {
      if (check()) return;
      await new Promise((r) => setTimeout(r, 20));
    }
    throw new Error(`timed out waiting for ${what}\n${heard}`);
  };
  const built = (text) => existsSync(join(beside, 'bundle.js')) && readFileSync(join(beside, 'bundle.js'), 'utf8').includes(text) && /watching \d+ files[^\n]*\n$/.test(heard);
  let problem = null;
  try {
    await wait('the first build', () => built('v0'));
    for (const n of [1, 2, 3]) {
      heard = '';
      put('a.js', `export const a = "v${n}${'!'.repeat(n)}";\n`);
      await wait(`rebuild ${n}`, () => built(`v${n}!`));
    }
    // Only where the watcher hears of every change (Linux) is a graph patched at all.
    if (process.platform === 'linux' && !/graph: .*patched/.test(heard)) throw new Error(`the third rebuild looked every import up again\n${heard}`);
    put('a.ts', 'export const a: string = "from-ts";\n');
    put('main.js', 'import { a } from "./a";\nconsole.log(a, 1);\n');
    await wait('the new file taking the import', () => built('from-ts'));
  } catch (error) {
    problem = error;
  }
  watcher.kill('SIGKILL');
  await new Promise((r) => watcher.on('exit', r));
  if (problem) {
    console.log(`FAIL watch with the output beside the sources: ${problem.message}`);
    process.exit(1);
  }
  console.log('watch with the output beside the sources: imports are kept, and a new file beside them is seen');
  try {
    rmSync(beside, { recursive: true, force: true, maxRetries: 20, retryDelay: 250 });
  } catch (error) {
    if (process.platform !== 'win32') throw error;
  }
}

// Files saved right before the start. The clock that files are stamped with stands still for up to 16 ms (on Windows), so they can have the time the
// build began at, or, as here, a later one. They are as the build read them, and nothing is built again.
{
  const at = mkdtempSync(join(tmpdir(), 'watch-saved-'));
  const files = { 'main.js': 'import "./a.js"; import "./a.css"; console.log("main");\n', 'a.js': 'console.log("a");\n', 'a.css': 'p { color: red }\n', 'index.html': '<script type="module" src="./main.js"></script>\n', 'rathkit.config.mjs': 'export default {};\n', 'package.json': '{ "name": "saved", "type": "module" }\n', 'tsconfig.json': '{}\n', '.env': 'VITE_A=1\n' };
  const soon = new Date(Date.now() + 60000);
  for (const [name, text] of Object.entries(files)) {
    writeFileSync(join(at, name), text);
    utimesSync(join(at, name), soon, soon);
  }
  let problem;
  for (const args of [['bundle', 'main.js', '--outdir', 'out', '--watch'], ['serve', 'index.html', '--port', '0'], ['serve', 'main.js', '--hmr', '--no-config', '--port', '0']]) {
    const child = spawn(bin, args, { cwd: at, stdio: ['ignore', 'pipe', 'pipe'] });
    const over = new Promise((r) => child.on('exit', r));
    let said = '';
    for (const stream of [child.stdout, child.stderr]) stream.on('data', (d) => (said += d));
    for (const from = Date.now(); !said.includes('watching') && Date.now() - from < 20000; ) await new Promise((r) => setTimeout(r, 20));
    // Everything is looked at again after 2 seconds.
    await new Promise((r) => setTimeout(r, 2500));
    if (!said.includes('watching') || /changed|rebuilt/.test(said)) problem ??= `${args.join(' ')}\n${said}`;
    // One that changes is seen.
    writeFileSync(join(at, 'a.js'), 'console.log("b");\n');
    utimesSync(join(at, 'a.js'), soon, new Date(soon.getTime() + 1000));
    for (const from = Date.now(); !said.includes('rebuilt') && Date.now() - from < 10000; ) await new Promise((r) => setTimeout(r, 20));
    if (!said.includes('rebuilt')) problem ??= `${args.join(' ')}: a change was not seen\n${said}`;
    child.kill('SIGKILL');
    await over;
    writeFileSync(join(at, 'a.js'), files['a.js']);
    utimesSync(join(at, 'a.js'), soon, soon);
  }
  try {
    rmSync(at, { recursive: true, force: true, maxRetries: 20, retryDelay: 250 });
  } catch (error) {
    if (process.platform !== 'win32') throw error;
  }
  if (problem) {
    console.log(`FAIL files saved right before the start: ${problem}`);
    process.exit(1);
  }
  console.log('files saved right before the start: nothing is built again until one changes');
}

// A file added while the first build runs. The build may have listed the folder already, and its watch is not there yet: the file has to come in
// with a rebuild. In small programs that is a matter of a millisecond, less than the clock that files are stamped with can tell.
{
  const rounds = process.platform === 'linux' ? 160 : 16;
  const missed = [];
  const round = async () => {
    const at = mkdtempSync(join(tmpdir(), 'watch-start-'));
    mkdirSync(join(at, 'p'));
    writeFileSync(join(at, 'p', 'a.js'), 'export default "first";\n');
    writeFileSync(join(at, 'main.js'), 'console.log(import.meta.glob("./p/*.js", { eager: true }));\n');
    // What is there before the start is older than it, by any clock.
    await new Promise((r) => setTimeout(r, 40));
    const watcher = spawn(bin, ['bundle', 'main.js', '--outfile', 'out.js', '--no-config', '--watch'], { cwd: at, stdio: 'ignore' });
    const over = new Promise((r) => watcher.on('exit', r));
    const delay = Math.random() * 2;
    for (const from = performance.now(); performance.now() - from < delay; ) await new Promise(setImmediate);
    writeFileSync(join(at, 'p', 'b.js'), 'export default "second";\n');
    const built = () => existsSync(join(at, 'out.js')) && readFileSync(join(at, 'out.js'), 'utf8').includes('second');
    for (const from = Date.now(); !built() && Date.now() - from < 20000; ) await new Promise((r) => setTimeout(r, 20));
    if (!built()) missed.push(`${delay.toFixed(2)} ms`);
    watcher.kill('SIGKILL');
    await over;
    try {
      rmSync(at, { recursive: true, force: true, maxRetries: 20, retryDelay: 250 });
    } catch (error) {
      if (process.platform !== 'win32') throw error;
    }
  };
  let left = rounds;
  await Promise.all(Array.from({ length: 4 }, async () => {
    while (left-- > 0) await round();
  }));
  if (missed.length > 0) {
    console.log(`FAIL a file added during the first build: ${missed.length} of ${rounds} never came in (added after ${missed.join(', ')})`);
    process.exit(1);
  }
  console.log(`a file added during the first build: it came in every time (${rounds} rounds)`);
}
