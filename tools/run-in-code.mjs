// `rkp` in place of another tool in a program: the same options are built with the tool and with Pack, and what the files do is compared, in a
// browser and in Node.js.
//
//   RATHKIT_RSBUILD_DEPS=DIR RATHKIT_LIBRARY_DEPS=DIR RATHKIT_TEST_DEPS=DIR node tools/run-in-code.mjs [PATH OF rkp] [CASE] [TOOL]
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { createServer } from 'node:http';
import { createRequire } from 'node:module';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { browserKind, findBrowser, openBrowser } from './lib/browsers.mjs';
import { esbuildCases } from './lib/esbuild-in-code.mjs';
import { libraryCases, libraryTools } from './lib/library-in-code.mjs';
import { nccCases } from './lib/ncc-in-code.mjs';
import { parcelCases, runParcel } from './lib/parcel-in-code.mjs';
import { farmCases, runFarm } from './lib/farm-in-code.mjs';
import { rollupCases } from './lib/rollup-in-code.mjs';
import { rsbuildCases } from './lib/rsbuild-in-code.mjs';
import { textCases, textTools } from './lib/text-in-code.mjs';
import { viteCases } from './lib/vite-in-code.mjs';

const root = path.dirname(import.meta.dirname);
process.env.RATHKIT_PACK_BIN = path.resolve(process.argv[2] ?? process.env.RATHKIT_PACK_BIN ?? path.join(root, 'target', 'release', process.platform === 'win32' ? 'rkp.exe' : 'rkp'));
const { rkp } = createRequire(import.meta.url)(path.join(root, 'npm/pack/index.js'));
const deps = [process.env.RATHKIT_TEST_DEPS ?? path.join(root, 'test-deps'), process.env.RATHKIT_RSBUILD_DEPS ?? path.join(root, 'test-deps-rsbuild'), process.env.RATHKIT_LIBRARY_DEPS ?? path.join(root, 'test-deps-libraries')];
/** A package of the test projects, also one that only another package there depends on. */
function find(name, version = '') {
  for (const dir of deps) {
    const store = path.join(dir, 'node_modules', '.pnpm');
    const places = [path.join(dir, 'node_modules', name), ...(fs.existsSync(store) ? fs.readdirSync(store).filter((one) => one.startsWith(`${name.replace('/', '+')}@${version}`)).map((one) => path.join(store, one, 'node_modules', name)) : [])];
    const found = places.find((place) => fs.existsSync(place));
    if (found) return fs.realpathSync(found);
  }
  return null;
}
const load = async (name, part = '.', version = '') => {
  const dir = find(name, version);
  if (!dir) return null;
  const { main, exports = {} } = JSON.parse(fs.readFileSync(path.join(dir, 'package.json'), 'utf8'));
  const start = exports[part]?.import ?? exports[part]?.default ?? exports[part] ?? main ?? 'index.js';
  const file = path.join(dir, typeof start === 'string' ? start : main);
  const module = await import(pathToFileURL(fs.existsSync(file) ? file : `${file}.js`).href);
  return module.rspack ?? module.default ?? module;
};
const tools = { webpack: await load('webpack'), rspack: await load('@rspack/core'), esbuild: await load('esbuild'), vite: await load('vite'), rollup: await load('rollup'), rolldown: await load('rolldown') };
for (const name of textTools) tools[name] = name === 'swc' ? await load('@swc/core') : name === 'typescript' ? await load(name, '.', '5.') : name === 'oxc-minify' ? (await load(name)) ?? (await load('rolldown', './utils')) : await load(name);
for (const [name, create] of [['rsbuild', 'createRsbuild'], ['rslib', 'createRslib']]) {
  const dir = find(`@${name}/core`);
  tools[name] = dir && { create: (await import(pathToFileURL(path.join(dir, 'dist', 'index.js')).href))[create] };
}
for (const [name, build] of Object.entries(libraryTools)) {
  const dir = find(name);
  const own = dir && (await import(pathToFileURL([path.join(dir, 'dist', 'index.mjs'), path.join(dir, 'dist', 'index.js')].find((file) => fs.existsSync(file))).href));
  tools[name] = own && { [build]: own[build] ?? own.default?.[build] };
}
const nccIn = find('@vercel/ncc');
tools.ncc = nccIn && { ncc: createRequire(import.meta.url)(nccIn) };
// (Loading Parcel takes a second, so it is loaded when it is its turn.)
const parcelIn = find('@parcel/core');
tools.parcel = parcelIn && { get parcel() { const { Parcel } = createRequire(import.meta.url)(parcelIn); return (options) => new Parcel(options); } };
const farmIn = find('@farmfe/core');
tools.farm = farmIn && (await import(pathToFileURL(path.join(farmIn, 'dist', 'index.js'))));
/** Tools that are several functions: the one that `rkp(name, …)` stands for. */
const main = { esbuild: 'build', vite: 'build', rollup: 'rollup', rolldown: 'rolldown', rsbuild: 'create', rslib: 'create', ...libraryTools, ncc: 'ncc', parcel: 'parcel', farm: 'build', ...Object.fromEntries(textTools.map((name) => [name, 'no build function'])) };
/** The file that the command of a tool is. */
const commandOf = (name) => {
  const dir = name === 'ncc' ? nccIn : find(name === 'farm' ? '@farmfe/cli' : name);
  const { bin } = dir ? JSON.parse(fs.readFileSync(path.join(dir, 'package.json'), 'utf8')) : {};
  return path.join(dir ?? '', bin?.[name] ?? (typeof bin === 'string' ? bin : ''));
};
const Html = await load('html-webpack-plugin');
const Css = await load('mini-css-extract-plugin');
const cssLoader = find('css-loader') && createRequire(import.meta.url).resolve(find('css-loader'));

const lib = { 'src/index.js': "import dep from 'dep';\nexport const x = dep.v + 1;\nexport default { inner: 'inner' };\nexport const later = () => import('./later.js').then((m) => m.default);\n", 'src/later.js': "export default 'later';\n" };
/** Lazy files with one name: what each of them uses runs when it is asked for, and once. */
const sharing = {
  'src/index.js': "import { s } from './s.js';\nlog.push('main' + s);\nconst a = () => import(/* webpackChunkName: 'account' */ './a.js');\na().then((one) => { log.push(one.a, one.default, Object.keys(one).sort().join()); return Promise.all([a(), import(/* webpackChunkName: 'account' */ './b.js'), import(/* webpackChunkName: 'account' */ './old.js')]); }).then(([one, two, old]) => { log.push(one.count(), two.b, old.default.old, old.old); return import(/* webpackChunkName: 'alone' */ './alone.js'); }).then((alone) => log.push(alone.default));\n",
  'src/s.js': "log.push('run s');\nexport const s = 's';\n", 'src/d.js': "log.push('run d');\nexport let d = 0;\nexport const next = () => ++d;\n",
  'src/a.js': "import { d, next } from './d.js';\nimport { s } from './s.js';\nlog.push('run a');\nexport const a = 'a' + next() + s;\nexport const count = () => d;\nexport default 'default of a';\n",
  'src/b.js': "import { next } from './d.js';\nimport { only } from './only.js';\nlog.push('run b');\nexport const b = 'b' + next() + only;\n", 'src/only.js': "log.push('run only');\nexport const only = 'only';\n",
  'src/old.js': "const { only } = require('./only.js');\nlog.push('run old');\nexports.old = 'old' + only;\n", 'src/alone.js': "log.push('run alone');\nexport default 'alone';\n",
};
const dep = "<script>globalThis.Dep = { v: 1 };</script>";
const say = (what) => `<script>Promise.resolve(${what}).then((value) => log.push(value));</script>`;
/** `page`: the body of a page of one's own; without it the first page that the build wrote. `node`: a program that Node.js runs beside the files. */
const cases = {
  'the compiler in a program': {
    use: used,
    files: { 'src/index.js': "import text from './t.txt';\nimport('./later.js').then((m) => (globalThis.ready = [NAME, text, m.default].join()));\n", 'src/later.js': 'export default 5;\n', 'src/first.js': 'globalThis.first = 1;\n', 'src/t.txt': 'text', 'src/bad.js': "import './nothing.js';\n" },
  },
  'a page with a script tag': {
    files: { 'src/index.js': "import { x } from './x.js';\nlog.push(x);\nimport('./later.js').then((m) => log.push(m.default));\n", 'src/x.js': 'export const x = 1;\n', 'src/later.js': "import { x } from './x.js';\nexport default 'later' + x;\n" },
    page: '<script src="main.js"></script>',
  },
  'files in a folder, found from the script': {
    files: { 'src/index.js': "import image from './p.png';\nimport('./later.js').then((m) => { log.push(m.default); return fetch(image); }).then((r) => log.push(r.status, new URL(image, location).pathname));\n", 'src/later.js': "export default 'later';\n", 'src/p.png': 'x'.repeat(9000) },
    options: { output: { filename: 'js/[name].js', chunkFilename: 'js/lazy/[name].js', assetModuleFilename: 'img/[name][ext]' }, module: { rules: [{ test: /\.png$/, type: 'asset/resource' }] } },
    page: '<script src="js/main.js"></script>',
  },
  'pages and style sheets of plugins': {
    needs: () => Html && Css && cssLoader,
    files: { 'src/index.js': "import './a.css';\nimport('./later.js').then((m) => log.push(m.default()));\n", 'src/a.css': 'body { color: rgb(1, 2, 3) }\n', 'src/later.js': "import './l.css';\nexport default () => [getComputedStyle(document.body).color, getComputedStyle(document.body).backgroundColor].join();\n", 'src/l.css': 'body { background: rgb(4, 5, 6) }\n', 'src/t.html': '<!doctype html><head><script>globalThis.log = [];</script></head><body></body>' },
    options: (tool) => ({ module: { rules: [{ test: /\.css$/, use: [(tool.CssExtractRspackPlugin ?? Css).loader, cssLoader] }] }, plugins: [new Html({ template: './src/t.html' }), new (tool.CssExtractRspackPlugin ?? Css)({ filename: '[name].css' })] }),
    tags: true,
  },
  'two entries with shared files': {
    needs: () => Html,
    files: { 'src/a.js': "import { next } from './shared.js';\nlog.push('a' + next());\n", 'src/b.js': "import { next } from './shared.js';\nlog.push('b' + next());\n", 'src/shared.js': `let n = 0;\nexport const next = () => ++n;\nexport const long = '${'long '.repeat(6000)}';\n`, 'src/t.html': '<!doctype html><head><script>globalThis.log = [];</script></head><body></body>' },
    options: () => ({ entry: { a: './src/a.js', b: './src/b.js' }, optimization: { splitChunks: { chunks: 'all', minSize: 0 } }, plugins: [new Html({ template: './src/t.html' })] }),
  },
  'two entries with one runtime': {
    needs: () => Html,
    files: { 'src/a.js': "import { next } from './shared.js';\nlog.push('a' + next());\n", 'src/b.js': "import { next } from './shared.js';\nlog.push('b' + next());\n", 'src/shared.js': `let n = 0;\nexport const next = () => ++n;\nexport const long = '${'long '.repeat(6000)}';\n`, 'src/t.html': '<!doctype html><head><script>globalThis.log = [];</script></head><body></body>' },
    options: () => ({ entry: { a: './src/a.js', b: './src/b.js' }, optimization: { runtimeChunk: 'single', splitChunks: { chunks: 'all', minSize: 0 } }, plugins: [new Html({ template: './src/t.html' })] }),
  },
  'a program for Node.js': {
    files: { 'src/index.js': "import fs from 'fs';\nimport os from 'node:os';\nimport given from 'given';\nconsole.log(typeof fs.readFileSync, typeof os.cpus, given.v, typeof require);\nimport('./later.js').then((m) => console.log(m.default));\n", 'src/later.js': "export default 'later';\n", 'node_modules/given/index.js': 'exports.v = 5;\n' },
    options: { target: 'node', externals: { given: 'commonjs given' } }, node: "require('./main.js')",
  },
  'a library: var': { files: lib, options: { externals: { dep: 'Dep' }, output: { library: 'Lib' } }, page: `${dep}<script src="main.js"></script>${say('[Lib.x, Lib.default.inner]')}${say('Lib.later()')}` },
  'a library: a part of it, under two names': { files: lib, options: { externals: { dep: 'Dep' }, output: { library: { name: ['My', 'Lib'], type: 'window', export: 'default' } } }, page: `${dep}<script src="main.js"></script>${say('window.My.Lib.inner')}` },
  'a library: all exports as globals': { files: lib, options: { externals: { dep: ['Deep', 'dep'] }, output: { library: { type: 'window' } } }, page: `<script>var Deep = { dep: { v: 2 } };</script><script src="main.js"></script>${say('window.x')}` },
  'a library: UMD in a page': { files: lib, options: { externals: { dep: { root: 'Dep', commonjs: 'dep', commonjs2: 'dep', amd: 'dep' } }, output: { library: { name: 'Lib', type: 'umd' }, globalObject: 'this' } }, page: `${dep}<script src="main.js"></script>${say('Lib.x')}` },
  'a library: UMD for AMD': { files: lib, options: { externals: { dep: { root: 'Dep', commonjs: 'dep', commonjs2: 'dep', amd: 'dep' } }, output: { library: { name: 'Lib', type: 'umd' } } }, page: `<script>function define(names, make) { log.push(names.join(), make({ v: 8 }).x, typeof Lib); } define.amd = {};</script><script src="main.js"></script>` },
  'a library: UMD in Node.js': { files: { ...lib, 'out/node_modules/dep/index.js': 'exports.v = 3;\n' }, options: { externals: { dep: { root: 'Dep', commonjs: 'dep', commonjs2: 'dep', amd: 'dep' } }, output: { publicPath: '', library: { name: 'Lib', type: 'umd' }, globalObject: 'this' } }, node: "console.log(require('./main.js').x, require('./main.js').default.inner)" },
  'a library: AMD': { files: lib, options: { externals: ['dep'], output: { library: { type: 'amd' } } }, page: `<script>function define(names, make) { log.push(names.join(), make({ v: 8 }).x); } define.amd = {};</script><script src="main.js"></script>` },
  'a library: CommonJS': { files: { ...lib, 'out/node_modules/dep/index.js': 'exports.v = 3;\n' }, options: { target: 'node', externals: ['dep'], output: { library: { type: 'commonjs2' } } }, node: "const lib = require('./main.js'); console.log(lib.x, Object.keys(lib).sort().join()); lib.later().then(console.log)" },
  'a library: a part of a CommonJS one': { files: { 'src/index.js': "export default () => 'called';\n" }, options: { target: 'node', output: { library: { type: 'commonjs2', export: 'default' } } }, node: "console.log(require('./main.js')())" },
  'a library: an ES module': { files: { 'src/index.js': 'export const x = 1;\nexport default 2;\n' }, options: { experiments: { outputModule: true }, output: { module: true, filename: 'main.mjs', library: { type: 'module' } } }, node: "import(require('path').resolve('main.mjs')).then((m) => console.log(m.x, m.default))" },
  'external modules by pattern and function': {
    files: { 'src/index.js': "import a from 'pkg-a';\nimport b from 'made/b';\nimport c from 'c';\nlog.push(a.v, b.v, c.v);\n" },
    options: { externals: [{ 'pkg-a': 'PkgA' }, ({ request }, callback) => (/^made\//.test(request) ? callback(null, `var Made.${request.slice(5)}`) : callback()), { c: 'window C' }] },
    page: '<script>var PkgA = { v: 1 }, Made = { b: { v: 2 } }, C = { v: 3 };</script><script src="main.js"></script>',
  },
  'names of lazy files': {
    files: { 'src/index.js': "Promise.all([import(/* webpackChunkName: \"first\" */ './x.js'), import(/* webpackPrefetch: false */ /* webpackChunkName: 'deep/second' */ './y.js')]).then(([x, y]) => log.push(x.default + y.default));\n", 'src/x.js': 'export default 1;\n', 'src/y.js': 'export default 2;\n' },
    options: { output: { chunkFilename: 'lazy/[name].js' } }, page: '<script src="main.js"></script>', lists: true,
  },
  'lazy files that share a name': {
    files: sharing, options: { output: { chunkFilename: 'lazy/[name].js' } }, page: '<script src="main.js"></script>',
  },
  'the files of imports that share a name': {
    files: { 'src/index.js': "Promise.all(['a', 'b'].map((one) => (one === 'a' ? import(/* webpackChunkName: 'both' */ './a.js') : import(/* webpackChunkName: 'both' */ './b.js')))).then(([a, b]) => log.push(a.default, b.default));\n", 'src/a.js': "import d from './d.js';\nexport default 'a' + d;\n", 'src/b.js': "import d from './d.js';\nexport default 'b' + d;\n", 'src/d.js': "export default 'd';\n" },
    page: '<script src="main.js"></script>', lists: true,
  },
  'lazy files that share a name, in Node.js': {
    files: sharing, options: { target: 'node' }, node: "globalThis.log = { push: (...words) => console.log(words.join()) }; require('./main.js')",
  },
  'lazy files that share a name, for old browsers': { files: sharing, options: { target: ['web', 'es5'] }, page: '<script src="main.js"></script>' },
  // (Where a file for both would run something early, Pack leaves them two: the order is the same.)
  'lazy files that share a name, with a module that others use': {
    files: {
      'src/index.js': "import(/* webpackChunkName: 'both' */ './a.js').then(({ a }) => { log.push(a); return import(/* webpackChunkName: 'both' */ './b.js'); }).then(({ b }) => { log.push(b); return import('./other.js'); }).then(({ other }) => log.push(other));\n",
      'src/a.js': "import { plain } from './plain.js';\nlog.push('run a');\nexport const a = 'a' + plain;\n", 'src/b.js': "import { loud } from './loud.js';\nimport { plain } from './plain.js';\nlog.push('run b');\nexport const b = 'b' + loud + plain;\n",
      'src/other.js': "import { loud } from './loud.js';\nimport { plain } from './plain.js';\nlog.push('run other');\nexport const other = loud + plain;\n", 'src/loud.js': "log.push('run loud');\nexport const loud = 'loud';\n", 'src/plain.js': "export const plain = 'plain';\n",
    },
    page: '<script src="main.js"></script>',
  },
  'lazy files that share a name, one with an await': {
    files: { 'src/index.js': "import(/* webpackChunkName: 'both' */ './a.js').then(({ a }) => { log.push(a); return import(/* webpackChunkName: 'both' */ './b.js'); }).then(({ b }) => log.push(b));\n", 'src/a.js': "log.push('run a');\nexport const a = 'a';\n", 'src/b.js': "log.push('run b');\nexport const b = await Promise.resolve('b');\n" },
    page: '<script src="main.js"></script>',
  },
  'lazy files that share a name, beside a file for packages': {
    files: { ...sharing, 'src/a.js': `import { far } from 'far';\nlog.push(far);\n${sharing['src/a.js']}`, 'node_modules/far/index.js': "log.push('run far');\nexport const far = 'far';\n", 'node_modules/far/package.json': '{ "name": "far", "type": "module", "main": "index.js" }' },
    options: { optimization: { splitChunks: { chunks: 'all', minSize: 0, cacheGroups: { vendors: { test: /node_modules/, name: 'vendors', chunks: 'all' } } } } }, page: '<script src="main.js"></script>',
  },
  'an import() that needs no file': {
    files: {
      'src/index.js': "log.push('main');\nimport(/* webpackMode: \"eager\" */ './a.js').then(({ a }) => { log.push(a); return import(/* webpackMode: 'eager' */ './old.js'); }).then((old) => { log.push(old.default.old, old.old); return import(/* webpackMode: 'eager' */ './never.js').catch((error) => log.push(error.message)); });\nlog.push('after');\n",
      'src/a.js': "import { d } from './d.js';\nlog.push('run a');\nexport const a = 'a' + d;\n", 'src/d.js': "log.push('run d');\nexport const d = 'd';\n", 'src/old.js': "log.push('run old');\nexports.old = 'old';\n", 'src/never.js': "throw new Error('never');\nexport const never = 1;\n",
    },
    page: '<script src="main.js"></script>', lists: true,
  },
  'an import() that is left alone': { files: { 'src/index.js': "import(/* webpackIgnore: true */ './own.js').then((m) => log.push(m.default));\n", 'out/own.js': "export default 'own';\n" }, page: '<script src="main.js"></script>', lists: true },
  'the names in a CSS module': {
    files: { 'src/index.js': "import * as card from './my-card.module.css';\nlog.push(JSON.stringify(Object.entries(card).filter(([name]) => name !== 'default').sort()));\n", 'src/my-card.module.css': '.card-box { top: 0 }\n.Title { top: 1px; animation: turn 1s }\n@keyframes turn { to { top: 0 } }\n' },
    options: { experiments: { css: true }, module: { rules: [{ test: /\.module\.css$/, type: 'css/module' }], generator: { 'css/module': { localIdentName: '[name]__[local]', exportsConvention: 'camel-case' } } } }, page: '<script src="main.js"></script>',
  },
  'the query of a module': { files: { 'src/index.js': "import a from './x.js?a=1';\nimport b from './x.js';\nlog.push(a, '|' + b + '|');\n", 'src/x.js': 'export default __resourceQuery;\n' }, page: '<script src="main.js"></script>' },
  'license comments': {
    files: { 'src/index.js': "/*! a license */\nimport './x.js';\nconsole.log('ran');\n", 'src/x.js': "/** @license MIT x */\nmodule.exports = 1;\n" }, options: { target: 'node' },
    node: "const all = fs.readdirSync('.').filter((name) => /^main/.test(name)).map((name) => fs.readFileSync(name, 'utf8')); console.log(['! a license', '@license MIT x', 'For license information'].map((text) => all.some((one) => one.includes(text))).join())",
  },
  'await at the top': { files: { 'src/index.js': "import { v } from './w.js';\nlog.push(v);\n", 'src/w.js': "export const v = await Promise.resolve('waited');\n" }, page: '<script src="main.js"></script>' },
  'a worker': { files: { 'src/index.js': "const worker = new Worker(new URL('./worker.js', import.meta.url));\nworker.onmessage = (event) => log.push(event.data);\n", 'src/worker.js': "import('./later.js').then((m) => postMessage(m.default));\n", 'src/later.js': "export default 'from a worker';\n" }, page: '<script src="main.js"></script>' },
};

const work = fs.mkdtempSync(path.join(os.tmpdir(), 'in-code-'));
let here = '';
/** Whether the pages get a `log` from the server. */
let logs = false;
const types = { '.html': 'text/html', '.css': 'text/css', '.js': 'text/javascript', '.svg': 'image/svg+xml' };
const server = createServer((request, response) => {
  const file = path.join(here, new URL(request.url, 'http://x').pathname.slice(1) || 'index.html');
  let bytes;
  try { bytes = fs.readFileSync(file); } catch { return response.writeHead(404).end(); }
  if (logs && file.endsWith('.html')) bytes = String(bytes).replace(/^(?:<!doctype[^>]*>)?/i, (start) => `${start}<script>globalThis.log = [];</script>`);
  response.writeHead(200, { 'content-type': types[path.extname(file)] ?? 'application/octet-stream' }).end(bytes);
});
await new Promise((done) => server.listen(0, '127.0.0.1', done));
const kind = browserKind();
const binary = findBrowser(kind);
const page = binary && (await openBrowser(kind, binary));
if (!page) console.log(`in code: no ${kind} browser found (see tools/lib/browsers.mjs); only the programs for Node.js are compared`);
let uncaught = [];
page?.onEvent((event) => { if (event.type === 'exception') uncaught.push(event.text); });

/** What the files do that `call(options)` makes: what the page or the program says, and the errors of the build. */
async function outcome(call, test, dir, expected) {
  const out = path.join(dir, 'out');
  const options = typeof test.options === 'function' ? test.options(call.tool) : test.options ?? {};
  const compiler = call({ mode: 'production', context: dir, ...options, output: { path: out, ...options.output } });
  const stats = await new Promise((resolve, reject) => compiler.run((error, stats) => (error ? reject(error) : resolve(stats))));
  await new Promise((done) => compiler.close(done));
  if (stats.hasErrors()) return `build: ${stats.toString({ all: false, errors: true })}`;
  const listed = test.lists ? `\nfiles: ${fs.readdirSync(out, { recursive: true }).map((file) => file.replaceAll('\\', '/')).filter((file) => file.endsWith('.js')).sort().join(' ')}` : '';
  if (test.node) {
    const run = spawnSync(process.execPath, ['-e', test.node], { cwd: out, encoding: 'utf8' });
    return run.stdout + run.stderr;
  }
  here = out;
  uncaught = [];
  if (test.page) fs.writeFileSync(path.join(out, 'index.html'), `<!doctype html><script>globalThis.log = [];</script><body>${test.page}</body>`);
  await page.navigate(`http://127.0.0.1:${server.address().port}/`);
  let log = '';
  // The page of the tool itself is done when it has said something and then nothing else for a while; Pack's is done when it says the same. (A slow
  // machine needs more than a moment for a file that is loaded later, and what is still loading fails when the next page is opened.)
  let since = Date.now();
  for (const end = Date.now() + (expected === undefined ? 5000 : 2500); Date.now() < end; await new Promise((done) => setTimeout(done, 15))) {
    const before = log;
    log = String(await page.evaluate('globalThis.log ? log.join(" ") : ""')) + uncaught.map((text) => `\nuncaught: ${text}`).join('');
    if (log !== before) since = Date.now();
    if (expected === undefined && log && Date.now() - since > 400) break;
    if (expected !== undefined && expected.startsWith(log) && log.length === expected.split(/\n(?:tags|files):/)[0].length) break;
  }
  const tags = test.tags ? `\ntags: ${(fs.readFileSync(path.join(out, 'index.html'), 'utf8').match(/<(?:script|link)[^>]*>/gi) ?? []).join('').replace(/="defer"|"/g, '')}` : '';
  return log + tags + listed;
}

/** What a program sees that uses the compiler: the order of the hooks, results, an error, several configurations and watching. */
async function used(call, dir) {
  const { tool } = call;
  const said = [];
  const say = (name, ...what) => said.push(`${name} ${JSON.stringify(what)}`);
  const run = (compiler) => new Promise((done, fail) => compiler.run((error, stats) => (error ? fail(error) : done(stats))));
  const one = (more) => ({ mode: 'production', context: dir, entry: './src/later.js', ...more, output: { path: path.join(dir, 'out'), ...more?.output } });
  const own = {
    apply(compiler) {
      say('the plugin sees', compiler.options.mode, typeof compiler.webpack.sources.RawSource, compiler.outputPath === path.join(dir, 'out'));
      compiler.hooks.thisCompilation.tap('own', (compilation) => compilation.hooks.processAssets.tap('own', () => compilation.emitAsset('own.txt', new compiler.webpack.sources.RawSource('own'))));
    },
  };
  const compiler = call(one({
    entry: { main: './src/index.js', two: ['./src/first.js', './src/later.js'] }, output: { filename: 'js/[name].[contenthash:8].js' },
    module: { rules: [{ test: /\.txt$/, type: 'asset/source' }] }, plugins: [new tool.DefinePlugin({ NAME: '"name"' }), new tool.BannerPlugin('a banner'), own],
  }));
  const order = [];
  for (const name of ['beforeRun', 'run', 'compile', 'thisCompilation', 'make', 'afterCompile', 'emit', 'afterEmit', 'done', 'afterDone', 'shutdown']) compiler.hooks[name].tap('test', () => void (order.at(-1) !== name && order.push(name)));
  const stats = await run(compiler);
  await new Promise((done) => compiler.close(done));
  say('hooks', order);
  const json = stats.toJson({ all: true });
  const assets = stats.compilation.getAssets().map((asset) => asset.name);
  // (webpack moves a banner to the file with the licenses; Pack leaves it at the top of the script.)
  say('result', stats.hasErrors(), stats.hasWarnings(), Object.keys(json.entrypoints), assets.map((name) => name.replace(/\.\w{8}\./, '.')).filter((name) => /main|two|own/.test(name) && !name.endsWith('.LICENSE.txt')).sort());
  say('written', assets.every((name) => fs.existsSync(path.join(dir, 'out', name))));
  const failing = await run(call(one({ entry: './src/bad.js', mode: 'development' })));
  say('an error', failing.hasErrors(), failing.toJson({ all: true }).errors.length, /nothing/.test(failing.toJson({ all: true }).errors[0].message));
  await new Promise((done) => call([one({ name: 'a', output: { path: path.join(dir, 'a') } }), one({ name: 'b', dependencies: ['a'], output: { path: path.join(dir, 'b') } })], (error, both) => {
    say('two', !error, both.stats.map((each) => each.compilation.compiler.name), both.toJson({ all: true }).children.map((child) => child.assets.map((asset) => asset.name)));
    done();
  }));
  const watched = path.join(dir, 'src', 'watched.js');
  fs.writeFileSync(watched, 'console.log("first")');
  const watcher = call(one({ entry: watched, mode: 'development', output: { path: path.join(dir, 'w') } }));
  let told = 0;
  let wrong = 0;
  // (How often it is told may differ: a file that was just written may be built twice.)
  const writes = async (word) => {
    for (const stop = Date.now() + 8000; Date.now() < stop; await new Promise((done) => setTimeout(done, 20))) if (told > 0 && fs.readFileSync(path.join(dir, 'w', 'main.js'), 'utf8').includes(word)) return true;
    return false;
  };
  const watching = watcher.watch({}, (error, result) => { told++; if (error || result.hasErrors()) wrong++; });
  const first = await writes('first');
  fs.writeFileSync(watched, 'console.log("second")');
  say('watched', first, await writes('second'), wrong);
  await new Promise((done) => watching.close(done));
  await new Promise((done) => watcher.close(done));
  return said.join('\n');
}

/** What a folder says when it is opened in the browser: the value of `expression`, once `word` is in it. */
async function shown(dir, expression, word) {
  if (!page) return 'no browser';
  here = dir;
  uncaught = [];
  await page.navigate(`http://127.0.0.1:${server.address().port}/`);
  let said = '';
  for (const end = Date.now() + 5000; Date.now() < end && !said.includes(word); await new Promise((done) => setTimeout(done, 15))) said = String(await page.evaluate(expression));
  return said + uncaught.join();
}

/** Puts packages of the test projects into the project; `false` when one is not installed. */
shown.install = (dir, names) => names.every((name) => {
  const from = find(name);
  const to = path.join(dir, 'node_modules', name);
  if (from) fs.mkdirSync(path.dirname(to), { recursive: true }), fs.symlinkSync(from, to, 'junction');
  return !!from;
});
/** Opens an address, and gives what asks the page: the value of an expression once all the words are in it. */
shown.visit = async (url) => {
  if (!page) return async () => 'no browser';
  // (The browser waits for the first of an answer, for as long as it takes.)
  const opened = await Promise.race([page.navigate(url), new Promise((done) => setTimeout(done, 9000, 'late'))]);
  if (opened === 'late') console.log(`in code: ${url} gave no answer in 9 seconds`);
  return async (expression, ...words) => {
    let said = '';
    for (const end = Date.now() + 9000; Date.now() < end; await new Promise((done) => setTimeout(done, 15))) {
      said = String(await page.evaluate(expression));
      if (words.every((word) => said.includes(word))) return said;
    }
    console.log(`in code: ${url} did not say ${words.join(' and ')} in 9 seconds: ${said.slice(0, 200)}\n${String(await page.evaluate('document.documentElement.outerHTML')).slice(0, 600)}`);
    return said;
  };
};

/** A page of a folder that the build wrote: its `log` when nothing has come to it for a while, and the value of an expression. */
const logged = (dir) => async (folder, name, expression = "''") => {
  if (!page) return 'no browser';
  here = path.join(dir, folder);
  logs = true;
  uncaught = [];
  await page.navigate(`http://127.0.0.1:${server.address().port}/${name}`);
  let said;
  for (let same = 0, end = Date.now() + 5000; same < 20 && Date.now() < end; await new Promise((done) => setTimeout(done, 20))) {
    const now = String(await page.evaluate(`globalThis.log?.map(String).sort().join(' ') + ' / ' + ${expression}`));
    same = now === said ? same + 1 : 0;
    said = now;
  }
  logs = false;
  return said + uncaught.join();
};
/** Parcel finds its plugins from the folder of the project. */
const parcelCase = (title) => ({ files: {}, use: async ({ own, command }, dir) => JSON.stringify(await runParcel(title, { Parcel: function Parcel(options) { return own.parcel(options); }, command, dir: fs.realpathSync.native(dir), modules: path.join(deps[2], 'node_modules'), config: createRequire(path.join(deps[2], 'package.json')).resolve('@parcel/config-default'), show: logged(dir) }), null, 1) });
const farmCase = (title) => ({ files: {}, use: async ({ own, command }, dir) => JSON.stringify(await runFarm(title, { farm: own, command, dir: fs.realpathSync.native(dir), modules: path.join(deps[2], 'node_modules'), show: logged(dir), visit: shown.visit }), null, 1) });

let failed = 0;
const shownLength = process.env.RATHKIT_WIDE ? 9000 : 900;
let count = 0;
for (const [name, tool] of Object.entries(tools)) {
  if (!tool) {
    console.log(`in code: ${name} is not installed; it is not compared`);
    continue;
  }
  if (process.argv[4] && process.argv[4] !== name) continue;
  // (`@parcel/source-map` is published without a file for it.)
  if (name === 'parcel' && process.platform === 'win32' && process.arch === 'arm64') {
    console.log('in code: parcel does not run on Windows for ARM; it is not compared');
    continue;
  }
  for (const [title, test] of Object.entries(name === 'esbuild' ? esbuildCases : name === 'vite' ? viteCases(shown) : /^rs(?:build|lib)$/.test(name) ? rsbuildCases(name, shown) : libraryTools[name] ? libraryCases(name) : name === 'ncc' ? nccCases : name === 'parcel' ? Object.fromEntries(Object.keys(parcelCases).map((title) => [title, parcelCase(title)])) : name === 'farm' ? Object.fromEntries(Object.keys(farmCases).map((title) => [title, farmCase(title)])) : textTools.includes(name) ? textCases(name) : main[name] ? rollupCases(name, load) : cases)) {
    if ((process.argv[3] && !title.includes(process.argv[3])) || (!page && (test.page || (!test.node && !test.use))) || (test.needs && !test.needs())) continue;
    count++;
    const said = [];
    // (A tool that is several functions: each is `rkp.NAME(tool, …)` in its place.)
    const calls = main[name] ? [{ own: tool, command: [process.execPath, commandOf(name)] }, { command: [process.env.RATHKIT_PACK_BIN, 'exec', commandOf(name)], own: new Proxy({}, { get: (_, one) => (...args) => (one === main[name] ? rkp(name, ...args) : rkp[one](name, ...args)) }) }] : [Object.assign((...args) => tool(...args), { tool }), Object.assign((...args) => rkp(name, ...args), { tool })];
    for (const call of calls) {
      const late = setTimeout(() => { console.log(`FAIL ${name}: ${title}: no end after two minutes${call === calls[0] ? '' : ', with Pack'}`); process.exit(1); }, 120000);
      const dir = fs.mkdtempSync(path.join(work, 'case-'));
      for (const [file, text] of Object.entries(test.files)) {
        fs.mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
        fs.writeFileSync(path.join(dir, file), text);
      }
      if (/^(?:vite|rollup|rolldown)$/.test(name)) {
        fs.mkdirSync(path.join(dir, 'node_modules'), { recursive: true });
        fs.symlinkSync(find(name), path.join(dir, 'node_modules', name), 'junction');
      }
      if (libraryTools[name]) for (const one of [name, 'typescript']) fs.symlinkSync(fs.realpathSync(path.join(deps[2], 'node_modules', one)), path.join(dir, 'node_modules', one), 'junction');
      if (/^rs(?:build|lib)$/.test(name)) {
        for (const one of ['rsbuild', 'rslib']) {
          fs.mkdirSync(path.join(dir, 'node_modules', `@${one}`), { recursive: true });
          fs.symlinkSync(find(`@${one}/core`), path.join(dir, 'node_modules', `@${one}`, 'core'), 'junction');
        }
      }
      said.push(await (test.use ? test.use(call, dir) : outcome(call, test, dir, said[0])).catch((error) => `threw: ${error.stack}${error.cause ? `\ncause: ${error.cause.code} ${error.cause.stack ?? error.cause}` : ''}`));
      clearTimeout(late);
    }
    if (process.env.RATHKIT_SHOW) console.log(`${title}\n${said[1]}`);
    if (said[0] === said[1] && said[0].trim()) continue;
    failed++;
    console.log(`FAIL ${name}: ${title}\n--- ${name}\n${said[0].slice(0, shownLength)}\n--- Pack\n${said[1].slice(0, shownLength)}`);
  }
}
await page?.close();
server.close();
// (Windows keeps a file that a tool loaded, an addon, until this program ends.)
try { fs.rmSync(work, { recursive: true, force: true, maxRetries: 5 }); } catch (error) { if (process.platform !== 'win32') throw error; }
console.log(failed === 0 ? `all ${count} programs do the same with Pack` : `${failed} of ${count} programs do something else with Pack`);
process.exit(failed === 0 ? 0 : 1);
