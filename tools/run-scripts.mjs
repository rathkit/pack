// Programs of several files as plain scripts (`--format iife --splitting`), in a browser: the files of a page in any order, lazy ones, and what
// happens when one does not come. Each case is built as it is and minified.
//
//   node tools/run-scripts.mjs [PATH OF rkp] [CASE]
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { createServer } from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { browserKind, findBrowser, openBrowser } from './lib/browsers.mjs';

const root = path.dirname(import.meta.dirname);
const exe = process.argv[2] ?? path.join(root, 'target', 'release', process.platform === 'win32' ? 'rkp.exe' : 'rkp');
const kind = browserKind();
const binary = findBrowser(kind);
if (!binary) {
  console.log(`scripts: no ${kind} browser found (see tools/lib/browsers.mjs); nothing is checked`);
  process.exit(0);
}

const shared = { 'shared.js': 'let n = 0;\nexport const next = () => ++n;\n' };
const two = {
  ...shared,
  'a.js': "import { next } from './shared.js';\nlog.push('a' + next());\n",
  'b.js': "import { next } from './shared.js';\nlog.push('b' + next());\n",
};
const tag = (src, more = '') => `<script ${more}src="${src}"></script>`;
/** `page` gets the names of the files made: `of('shared')` is the one that starts so. */
const cases = {
  'two entries that share a file': { files: two, entries: ['a.js', 'b.js'], page: (of) => tag(of('chunk')) + tag('a.js') + tag('b.js'), says: 'a1 b2' },
  'the shared file last': { files: two, entries: ['a.js', 'b.js'], page: (of) => tag('a.js') + tag('b.js') + tag(of('chunk')), says: 'a1 b2' },
  'the page names only the entries': { files: two, entries: ['a.js', 'b.js'], page: () => tag('a.js') + tag('b.js'), says: 'a1 b2' },
  'async tags': { files: two, entries: ['a.js', 'b.js'], page: (of) => [of('chunk'), 'a.js', 'b.js'].map((src) => tag(src, 'async ')).join(''), says: 'a b', sorted: true },
  'an entry alone needs no table': { files: { 'a.js': "import { x } from './x.js';\nlog.push(x, typeof rkpChunks);\n", 'x.js': 'export const x = 1;\n' }, entries: ['a.js'], page: () => tag('a.js'), says: '1 undefined' },
  'exports as a global, right after the tag': { files: { 'a.js': "export const x = 1;\nexport const later = () => import('./l.js');\n", 'l.js': 'export default 2;\n' }, entries: ['a.js'], flags: ['--global-name=Lib'], page: () => `${tag('a.js')}<script>log.push(Lib.x); Lib.later().then((m) => log.push(m.default));</script>`, says: '1 2' },
  'a CommonJS entry as a global': { files: { 'a.cjs': 'module.exports = function () { return 7; };\n' }, entries: ['a.cjs'], flags: ['--global-name=My.Lib'], page: () => `${tag('a.js')}<script>log.push(My.Lib());</script>`, says: '7' },
  'a lazy file reads from the entry': {
    files: { 'a.js': "log.push('entry');\nexport let state = 1;\nexport const set = (v) => { state = v; };\nimport('./lazy.js').then((m) => { log.push(m.read()); set(5); log.push(m.read()); });\n", 'lazy.js': "import { state } from './a.js';\nexport const read = () => state;\n" },
    entries: ['a.js'], page: () => tag('a.js'), says: 'entry 1 5',
  },
  'lazy files that share a file': {
    files: { ...shared, 'a.js': "Promise.all([import('./x.js'), import('./y.js')]).then(([x, y]) => log.push([x.default / 10, y.default / 100].sort().join(), Object.keys(x).join()));\n", 'x.js': "import { next } from './shared.js';\nexport default next() * 10;\n", 'y.js': "import { next } from './shared.js';\nexport default next() * 100;\n" },
    entries: ['a.js'], page: () => tag('a.js'), says: '1,2 default', // (Which of the two comes first is not given.)
  },
  'a lazy CommonJS module': { files: { 'a.js': "import('./old.cjs').then((m) => log.push(m.x, m.default.x));\n", 'old.cjs': 'exports.x = 3;\n' }, entries: ['a.js'], page: () => tag('a.js'), says: '3 3' },
  'a file that does not come, and does later': {
    files: { 'a.js': "const load = () => import('./lazy.js');\nload().catch((error) => { log.push(error.name); return load(); }).then((m) => log.push(m.default));\n", 'lazy.js': "export default 'there';\n" },
    entries: ['a.js'], page: () => tag('a.js'), fails: /^lazy/, says: 'ChunkLoadError there',
  },
  'await at the top': {
    files: { 'wait.js': "export const value = await new Promise((done) => setTimeout(done, 30, 'waited'));\n", 'a.js': "import { value } from './wait.js';\nlog.push('a ' + value);\nimport('./lazy.js').then((m) => log.push(m.default));\n", 'b.js': "import { value } from './wait.js';\nlog.push('b ' + value);\n", 'lazy.js': "export default await Promise.resolve('lazy');\n" },
    entries: ['a.js', 'b.js'], page: (of) => tag(of('chunk')) + tag('a.js') + tag('b.js'), says: 'a waited b waited lazy', sorted: true,
  },
  'two programs of one page': {
    files: { 'a.js': "import('./lazy.js').then((m) => log.push(m.default));\n", 'lazy.js': 'export default NAME;\n' },
    builds: [['--define:NAME="one"', '--chunk-global=one', '--outdir=out/one', '--chunk-names=lazy'], ['--define:NAME="two"', '--chunk-global=two', '--outdir=out/two', '--chunk-names=lazy']],
    entries: ['a.js'], page: () => tag('one/a.js') + tag('two/a.js'), says: 'one two', sorted: true,
  },
  'a public path': { files: { 'a.js': "import('./lazy.js').then((m) => log.push(m.default));\n", 'lazy.js': 'export default 1;\n' }, entries: ['a.js'], flags: ['--public-path=/static/'], page: () => tag('/static/a.js'), says: '1' },
  'files in folders': { files: { 'a.js': "import('./lazy.js').then((m) => log.push(m.default, new URL(import.meta.url).pathname));\n", 'lazy.js': 'export default new URL(import.meta.url).pathname;\n' }, entries: ['a.js'], flags: ['--entry-names=js/[name]', '--chunk-names=js/lazy/[name]'], page: () => tag('js/a.js'), says: '/js/lazy/lazy.js /js/a.js' },
  'an external module': { files: { 'a.js': "import $, { x } from 'lib';\nlog.push($.x + x);\nimport('./lazy.js').then((m) => log.push(m.default));\n", 'lazy.js': "import { x } from 'lib';\nexport default x;\n" }, entries: ['a.js'], flags: ['--external=lib', '--global=lib=Library'], page: () => `<script>var Library = { x: 4 };</script>${tag('a.js')}`, says: '8 4' },
  'names with a hash': { files: two, entries: ['a.js', 'b.js'], flags: ['--entry-names=[name].[hash]', '--chunk-names=[name].[hash]'], page: (of) => tag(of('a.')) + tag(of('b.')), says: 'a1 b2' },
  'a worker': {
    files: { 'a.js': "const worker = new Worker('worker.js');\nworker.onmessage = (event) => log.push(event.data);\n", 'worker.js': "import('./lazy.js').then((m) => postMessage(m.default));\n", 'lazy.js': "export default 'from a worker';\n" },
    entries: ['a.js', 'worker.js'], page: () => tag('a.js'), says: 'from a worker',
  },
  // (The last one: WebKit does not go from such a page to one of the server.)
  'a file on the disk': { files: { 'a.js': "import('./lazy.js').then((m) => log.push(m.default));\n", 'lazy.js': 'export default 1;\n' }, entries: ['a.js'], page: () => tag('a.js'), disk: true, says: '1' },
};

const work = fs.mkdtempSync(path.join(os.tmpdir(), 'scripts-'));
let here = '';
let failing = null;
let asked = [];
const server = createServer((request, response) => {
  const name = new URL(request.url, 'http://x').pathname.replace(/^\/static\//, '/').slice(1);
  asked.push(name);
  if (failing?.test(path.basename(name))) {
    failing = null;
    return response.writeHead(500, { 'cache-control': 'no-store' }).end();
  }
  const file = path.join(here, name || 'index.html');
  let bytes;
  try { bytes = fs.readFileSync(file); } catch { return response.writeHead(404).end(); }
  response.writeHead(200, { 'content-type': file.endsWith('.html') ? 'text/html' : file.endsWith('.css') ? 'text/css' : 'text/javascript' }).end(bytes);
});
await new Promise((done) => server.listen(0, '127.0.0.1', done));
const page = await openBrowser(kind, binary);
let uncaught = [];
page.onEvent((event) => { if (event.type === 'exception') uncaught.push(event.text); });

let failed = 0;
let count = 0;
for (const [name, test] of Object.entries(cases).filter(([name]) => !process.argv[3] || name.includes(process.argv[3]))) {
  for (const more of [[], ['--minify'], ['--minify', '--target=es2017', '--sourcemap']]) {
    if (name === 'await at the top' && more.length > 1) continue; // (It is not in es2017.)
    count++;
    const dir = fs.mkdtempSync(path.join(work, 'case-'));
    for (const [file, text] of Object.entries(test.files)) fs.writeFileSync(path.join(dir, file), text);
    const said = (test.builds ?? [['--outdir=out']]).map((flags) => spawnSync(exe, ['bundle', ...test.entries, '--format=iife', '--splitting', ...(test.flags ?? []), ...flags, ...more], { cwd: dir, encoding: 'utf8' })).filter((made) => made.status !== 0).map((made) => made.stderr);
    here = path.join(dir, 'out');
    uncaught = [];
    asked = [];
    let log = '';
    if (said.length === 0) {
      const made = fs.readdirSync(here);
      const of = (start) => made.find((file) => file.startsWith(start) && file.endsWith('.js')) ?? `no-file-${start}`;
      fs.writeFileSync(path.join(here, 'index.html'), `<!doctype html><script>globalThis.log = [];</script><body>${test.page(of)}</body>`);
      failing = test.fails ?? null;
      await page.navigate(test.disk ? pathToFileURL(path.join(here, 'index.html')).href : `http://127.0.0.1:${server.address().port}/`);
      const settle = (text) => (test.sorted ? text.replace(/\d/g, '').split(' ').sort().join(' ') : text);
      for (const end = Date.now() + 3000; Date.now() < end; await new Promise((done) => setTimeout(done, 15))) {
        log = String(await page.evaluate('globalThis.log ? log.join(" ") : ""'));
        if (settle(log) === settle(test.says)) break;
      }
      if (settle(log) === settle(test.says) && uncaught.length === 0) continue;
    }
    failed++;
    console.log(`FAIL ${name} ${more.join(' ')}\n  expected: ${test.says}\n  got:      ${log}\n  ${[...said, ...uncaught, `asked for ${asked.join(', ')}`].join('\n  ').slice(0, 1200)}`);
  }
}
await page.close();
server.close();
fs.rmSync(work, { recursive: true, force: true });
console.log(failed === 0 ? `all ${count} pages of plain scripts work (${kind})` : `${failed} of ${count} pages of plain scripts failed (${kind})`);
process.exit(failed === 0 ? 0 : 1);
