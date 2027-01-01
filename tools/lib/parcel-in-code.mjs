// Programs that build with Parcel, for tools/run-in-code.mjs: each is run with `Parcel` of @parcel/core and with what `rkp('parcel', …)` answers. Pages are
// opened in a browser, programs for Node are started, and what they say has to be the same.
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { createServer, get } from 'node:http';
import path from 'node:path';
import { freePort } from './ports.mjs';

const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="3" height="3"/>';
const files = {
  'pnpm-lock.yaml': '', 'package.json': '{ "name": "own", "private": true, "dependencies": { "dep": "1" } }\n',
  'src/index.html': '<!doctype html>\n<html><head>\n<title>page</title><link rel="icon" href="p.svg"><link rel="stylesheet" href="./a.css">\n<style>@import "./b.css"; h1 { top: 1px }</style></head>\n<body><!-- a comment -->\n<h1>title</h1>\n<img id="p" src="./p.svg" srcset="p.svg 1x, q.svg 2x" alt="a &amp; b">\n<a id="other" href="other/two.html#part">two</a><a id="out" href="https://example.com/">out</a><a id="later" href="/later">later</a>\n<script type="module" src="a.js"></script>\n<script type="module">import { b } from "./b.js"; log.push("inline" + b);</script>\n</body></html>\n',
  'src/other/two.html': '<!doctype html><title>two</title><body><p>two</p><img src="../p.svg"><script type="module" src="../a.js"></script>',
  'src/plain.html': '<!doctype html><title>plain</title><body><script src="plain.js"></script><script>log.push(typeof fromPlain);</script>',
  'src/static.html': '<!doctype html><title>static</title><body><p>nothing else</p>',
  'src/plain.js': "var fromPlain = 1;\nlog.push('plain' + this.fromPlain);\n",
  'src/a.js': "import { b } from './b.js';\nimport './c.css';\nimport words from './words.json';\nlog.push('a' + b, words.text);\nlog.push(new URL(new URL('p.svg', import.meta.url)).pathname.endsWith('.svg'));\nimport('./later.js').then((m) => log.push(m.default + b));\n",
  'src/b.js': 'export const b = 1;\nexport const unused = 2;\n', 'src/later.js': "import { b } from './b.js';\nexport default 'later' + b;\n", 'src/words.json': '{ "text": "words" }',
  'src/a.css': '@import "./b.css";\nbody { color: rgb(1, 2, 3); background: url(./p.svg) }\n', 'src/b.css': 'h1 { left: 2px }\n', 'src/c.css': 'h1 { color: rgb(4, 5, 6) }\n', 'src/p.svg': svg, 'src/q.svg': svg.replace('3', '4'),
  'src/env.js': "let { FROM_FILE, NOWHERE } = process.env;\nlog.push([process.env.NODE_ENV, process.env.BOTH, typeof process.env.NOWHERE, FROM_FILE, typeof NOWHERE, process.browser].join());\nif (process.env.NODE_ENV === 'production') log.push('production');\nif (module.hot) module.hot.accept();\n",
  'src/env.html': '<!doctype html><body><script type="module" src="env.js"></script>', '.env': 'FROM_FILE=file\nBOTH=plain\n', '.env.local': 'BOTH="local $FROM_FILE"\n',
  'src/schemes.js': "import fs from 'fs';\nimport u from 'url:./t.txt';\nimport t from 'bundle-text:./c.css';\nimport d from 'data-url:./t.txt';\nimport { b } from '/src/b.js';\nimport { b as c } from '~/src/b.js';\nimport { b as e } from 'aliased';\nimport nothing from 'off';\nlog.push(/t\\.\\w+\\.txt/.test(u) || u, t.includes('color'), decodeURIComponent(d.split(',')[1]), b + c + e, JSON.stringify(nothing));\nlog.push(fs.readFileSync(__dirname + '/t.txt', 'utf8'));\n",
  'src/schemes.html': '<!doctype html><body><script type="module" src="schemes.js"></script>', 'src/t.txt': 'the text',
  'src/jsx.html': '<!doctype html><body><script type="module" src="jsx.tsx"></script>', 'src/jsx.tsx': "/** @jsx h */\nconst h = (name: string, props: { id?: string } | null, ...inside: unknown[]) => [name, props?.id, inside];\nenum Kind { A, B }\nlog.push(JSON.stringify(<b id=\"x\">{Kind.B}</b>));\ndeclare const log: unknown[];\n",
  'src/react.html': '<!doctype html><body><script type="module" src="react.jsx"></script>', 'src/react.jsx': "const Part = ({ word }) => <><b className=\"x\">{word}</b></>;\nlog.push(JSON.stringify((<Part word=\"jsx\" />).type({ word: 'made' })));\n",
  'node_modules/react/package.json': '{ "name": "react", "version": "18.3.1" }', 'node_modules/react/index.js': "exports.Fragment = 'fragment';\nexports.createElement = (type, props, ...children) => ({ type, by: 'createElement' });\n",
  'node_modules/react/jsx-runtime.js': "exports.Fragment = 'fragment';\nexports.jsx = exports.jsxs = (type, { children, ...props }) => ({ type, props, children });\n", 'node_modules/react/jsx-dev-runtime.js': "exports.Fragment = 'fragment';\nexports.jsxDEV = (type, { children, ...props }) => ({ type, props, children });\n",
  'src/worker.html': '<!doctype html><body><script type="module" src="worker-of.js"></script>', 'src/worker-of.js': "const worker = new Worker(new URL('./worker.js', import.meta.url), { type: 'module' });\nworker.onmessage = ({ data }) => log.push(data);\n", 'src/worker.js': "import { b } from './b.js';\npostMessage('worker' + b);\n",
  'src/modules.html': '<!doctype html><body><script type="module" src="modules.js"></script>', 'src/modules.js': "import * as names from './m.module.css';\nimport { box } from './m.module.css';\nlog.push(names.box === box, /box/.test(box));\nconst div = document.body.appendChild(document.createElement('div'));\ndiv.className = box;\nlog.push(getComputedStyle(div).color);\n", 'src/m.module.css': '.box { color: rgb(7, 8, 9) }\n',
  'src/data.html': '<!doctype html><body><script type="module" src="data.js"></script>', 'src/data.js': "import toml from './d.toml';\nimport yaml from './d.yaml';\nlog.push(JSON.stringify([toml, yaml]));\n", 'src/d.toml': 'a = 1\n[b]\nc = "x"\n', 'src/d.yaml': 'a: 1\nb: [x, 2]\n',
  'src/node.js': "import fs from 'fs';\nimport dep from 'dep';\nimport { b } from './b.js';\nconsole.log(typeof fs.readFileSync, dep.v, b, process.env.NODE_ENV, typeof process.env.FROM_FILE);\nimport('./later.js').then((m) => console.log(m.default));\nexport const own = b;\n",
  'src/wrong.js': "import { a } from './b.js';\nconst x = ;\n", 'src/absent.js': "import './none.js';\n",
  'lib/package.json': '{ "name": "lib", "version": "1.0.0", "source": "src/index.ts", "main": "dist/main.cjs", "module": "dist/module.js", "types": "dist/types.d.ts", "dependencies": { "dep": "1" } }\n', 'lib/src/index.ts': "import dep from 'dep';\nimport { two } from './two';\nexport const sum = (a: number): number => a + two + dep.v;\nexport interface Shape { a: number }\n", 'lib/src/two.ts': 'export const two = 2;\n',
  'lib/tsconfig.json': '{ "compilerOptions": { "strict": true, "module": "esnext", "moduleResolution": "bundler", "target": "es2022" } }\n',
  'node_modules/dep/package.json': '{ "name": "dep", "version": "1.0.0" }\n', 'node_modules/dep/index.js': 'exports.v = 3;\n', 'node_modules/dep/index.d.ts': 'declare const dep: { v: number };\nexport default dep;\n',
  'src/app.html': '<!doctype html><html><head><link rel="manifest" href="app.webmanifest"></head><body><video src="t.txt" poster="p.svg"></video><svg><use href="q.svg#a"></use></svg><script src="old.js" async></script></body></html>',
  'src/app.webmanifest': '{ "name": "app", "icons": [{ "src": "p.svg", "sizes": "3x3" }] }', 'src/old.js': "log.push('old');\nimport('./later.js').then(function (m) { log.push(m.default); });\n",
  'src/strict.html': '<!doctype html><script src="a.js"></script>',
  'src/more.html': '<!doctype html><body><script type="module" src="more.js"></script>', 'src/more.js': "import { b } from './b.js';\nPromise.all([import('./later.js'), import('./lazy-css.js')]).then((all) => log.push(b, ...all.map((one) => one.default), getComputedStyle(document.body).color));\n", 'src/lazy-css.js': "import './a.css';\nexport default 'styled';\n",
  'styles/index.html': '<!doctype html><body><p><b>x</b></p><style>p b { left: 7px }</style><script type="module" src="a.js"></script>',
  'styles/a.js': "import './s.scss';\nconst { color, top, left } = getComputedStyle(document.querySelector('b'));\nlog.push(color, top, left);\n", 'styles/s.scss': "@use 'part';\n$c: rgb(9, 8, 7);\np { b { color: $c } }\n", 'styles/_part.scss': 'b { right: 1px }\n',
  'styles/.postcssrc': '{ "plugins": { "./own-postcss.js": { "top": "4px" } } }', 'styles/own-postcss.js': "module.exports = ({ top }) => ({ postcssPlugin: 'own', Declaration(one) { if (one.prop === 'color') one.cloneAfter({ prop: 'top', value: top }); } });\nmodule.exports.postcss = true;\n",
  'styles/package.json': '{ "name": "styled" }', 'styles/pnpm-lock.yaml': '',
  'babel/index.html': '<!doctype html><body><script type="module" src="a.js"></script>', 'babel/a.js': 'log.push(NAMED);\n', 'babel/package.json': '{ "name": "with-babel" }', 'babel/pnpm-lock.yaml': '', 'babel/.babelrc': '{ "plugins": ["./own.js"] }',
  'babel/own.js': "module.exports = ({ types }) => ({ visitor: { Identifier(path) { if (path.node.name === 'NAMED') path.replaceWith(types.stringLiteral('by babel')); } } });\n",
  'flow/index.html': '<!doctype html><body><script type="module" src="a.js"></script>', 'flow/a.js': "// @flow\ntype Words = {| text: string |};\nconst say = (words: Words): string => words.text;\nlog.push(say({ text: 'flow' }));\n", 'flow/package.json': '{ "name": "typed", "devDependencies": { "flow-bin": "1" } }', 'flow/pnpm-lock.yaml': '',
  'vue/index.html': '<!doctype html><body><div id="app"></div><script type="module" src="a.js"></script>', 'vue/a.js': "import { createApp } from 'vue';\nimport App from './App.vue';\ncreateApp(App).mount('#app');\nlog.push(document.querySelector('#app').innerHTML.replace(/ data-v-\\w+=\"\"/g, ''), getComputedStyle(document.querySelector('b')).color);\n",
  'vue/App.vue': "<template><b>{{ word }}</b></template>\n<script>\nexport default { data: () => ({ word: 'vue' }) };\n</script>\n<style scoped>\nb { color: rgb(3, 2, 1) }\n</style>\n", 'vue/package.json': '{ "name": "with-vue", "dependencies": { "vue": "3" } }', 'vue/pnpm-lock.yaml': '',
  'plugin/.parcelrc': '{ "extends": "@parcel/config-default", "transformers": { "*.up": ["./up.js"] }, "reporters": ["...", "./report.js"] }\n', 'plugin/package.json': '{ "name": "plugged" }', 'plugin/pnpm-lock.yaml': '',
  'plugin/up.js': "const { Transformer } = require('@parcel/plugin');\nmodule.exports = new Transformer({ async transform({ asset }) { asset.setCode('export default ' + JSON.stringify((await asset.getCode()).trim().toUpperCase())); asset.type = 'js'; return [asset]; } });\n",
  'plugin/report.js': "const { Reporter } = require('@parcel/plugin');\nconst fs = require('fs');\nmodule.exports = new Reporter({ report({ event, options }) { if (event.type === 'buildSuccess') fs.writeFileSync(options.projectRoot + '/report.txt', event.bundleGraph.getBundles().map((bundle) => bundle.type).sort().join()); } });\n",
  'plugin/index.html': '<!doctype html><body><script type="module" src="a.js"></script>', 'plugin/a.js': "import text from './a.up';\nlog.push(text);\n", 'plugin/a.up': 'louder\n',
};
const inside = (dir) => (fs.existsSync(dir) ? fs.readdirSync(dir, { recursive: true, withFileTypes: true }).filter((one) => one.isFile()).map((one) => path.relative(dir, path.join(one.parentPath, one.name)).replaceAll('\\', '/')).sort() : []);
/** The names without what is made of the contents. Files that are told apart by it only are counted. */
const named = (dir) => inside(dir).filter((name) => !name.endsWith('.map')).map((name) => name.replace(/\.[0-9a-zA-Z]{8}(?=\.)/, '.HASH'));
const started = (file, cwd) => { const { stdout, stderr } = spawnSync(process.execPath, [file], { cwd, encoding: 'utf8' }); return [stdout, stderr.split('\n').filter((line) => /Error/.test(line))]; };
const fetched = (port, at, headers = {}) => new Promise((done, failed) => { get({ host: '127.0.0.1', port, path: at, headers: { host: `localhost:${port}`, ...headers } }, (response) => { let text = ''; response.on('data', (part) => { text += part; }).on('end', () => done({ status: response.statusCode, type: response.headers['content-type']?.split(';')[0], text })); }).on('error', failed); });

/** `use({ Parcel, dir, show, config })`: `show(folder, page, expression)` opens a page of a folder and answers its `log`, with what the expression gives. */
const programs = {
  'a page': async ({ build, dir, show }) => {
    const { type, bundleGraph, buildTime } = await build({ entries: 'src/index.html', mode: 'production' });
    const look = "[getComputedStyle(document.body).color, getComputedStyle(document.querySelector('h1')).color, getComputedStyle(document.querySelector('h1')).left, getComputedStyle(document.querySelector('h1')).top, document.querySelector('#p').naturalWidth, document.querySelector('#p').alt, document.querySelector('#other').getAttribute('href'), document.querySelector('#later').getAttribute('href'), document.querySelector('#out').href, document.title].join('|')";
    return [type, typeof buildTime, bundleGraph.getBundles().filter((bundle) => bundle.needsStableName).map((bundle) => [bundle.name, bundle.type]).sort(), await show('dist', 'index.html', look), await show('dist', 'other/two.html', 'document.title'), named(path.join(dir, 'dist')).filter((name) => /\.(?:html|svg)$/.test(name))];
  },
  'a page for development': async ({ build, show }) => { await build({ entries: 'src/index.html' }); return show('dist', 'index.html', 'getComputedStyle(document.body).color'); },
  'scripts that are no modules, and pages without any': async ({ build, show }) => {
    await build({ entries: ['src/plain.html', 'src/static.html'], mode: 'production' });
    return [await show('dist', 'plain.html'), await show('dist', 'static.html', "document.querySelector('p').textContent")];
  },
  'a public address': async ({ build, dir, show }) => {
    await build({ entries: 'src/index.html', defaultTargetOptions: { publicUrl: '/sub/', distDir: 'dist/sub', sourceMaps: false } });
    return [await show('dist', 'sub/index.html', "document.querySelector('#p').naturalWidth"), inside(path.join(dir, 'dist')).some((name) => name.endsWith('.map'))];
  },
  'the environment': async ({ build, show }) => {
    const all = [];
    for (const options of [{}, { mode: 'production' }, { env: { NODE_ENV: 'production', BOTH: 'given' } }]) { await build({ entries: 'src/env.html', env: { NODE_ENV: options.mode ?? 'development' }, ...options }); all.push(await show('dist', 'env.html')); }
    return all;
  },
  'ways to name a file': async ({ build, dir, show }) => {
    fs.writeFileSync(path.join(dir, 'package.json'), '{ "name": "own", "alias": { "aliased": "./src/b.js", "off": false } }');
    await build({ entries: 'src/schemes.html' });
    return show('dist', 'schemes.html');
  },
  'TypeScript and JSX': async ({ build, show }) => { await build({ entries: 'src/jsx.html' }); return show('dist', 'jsx.html'); },
  'React without an import': async ({ build, dir, show }) => {
    const all = [];
    for (const [range, mode] of [['^18.0.0', 'production'], ['^18.0.0', 'development']]) {
      fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify({ name: 'own', dependencies: { react: range } }));
      await build({ entries: 'src/react.html', mode });
      all.push(await show('dist', 'react.html'));
    }
    return all;
  },
  'a worker': async ({ build, show }) => { await build({ entries: 'src/worker.html', mode: 'production' }); return show('dist', 'worker.html'); },
  'CSS modules': async ({ build, show }) => { await build({ entries: 'src/modules.html', mode: 'production' }); return show('dist', 'modules.html'); },
  'TOML and YAML': async ({ build, show }) => { await build({ entries: 'src/data.html' }); return show('dist', 'data.html'); },
  'scripts as entries': async ({ build, dir, show }) => {
    await build({ entries: ['src/a.js', 'src/env.js'], mode: 'production', defaultTargetOptions: { distDir: 'out' } });
    fs.writeFileSync(path.join(dir, 'out', 'own.html'), '<!doctype html><body><h1>x</h1><link rel="stylesheet" href="a.css"><script src="a.js"></script><script src="env.js"></script>');
    return [await show('out', 'own.html', "getComputedStyle(document.querySelector('h1')).color"), named(path.join(dir, 'out')).filter((name) => !/HASH/.test(name))];
  },
  'what else a page names': async ({ build, dir, show }) => {
    await build({ entries: 'src/app.html' });
    const html = fs.readFileSync(path.join(dir, 'dist/app.html'), 'utf8');
    const name = /rel="?manifest"? href="?\/?([^" >]+)/.exec(html)[1];
    const { icons } = JSON.parse(fs.readFileSync(path.join(dir, 'dist', name), 'utf8'));
    return [await show('dist', 'app.html', "[document.querySelector('video').getAttribute('src'), document.querySelector('video').poster, document.querySelector('use').getAttribute('href')].map((one) => one.replace(/^.*\\/|\\.[0-9a-zA-Z]{8}(?=\\.)/g, '')).join()"), fs.existsSync(path.join(dir, 'dist', icons[0].src)), path.extname(name)];
  },
  'files that are loaded later': async ({ build, show }) => {
    const all = [];
    for (const mode of ['production', 'development']) { await build({ entries: ['src/more.html', 'src/index.html'], mode }); all.push(await show('dist', 'more.html')); }
    return all;
  },
  'programs for Node': async ({ build, dir }) => {
    const env = { NODE_ENV: 'development' };
    await build({ entries: 'src/node.js', env, targets: { one: { distDir: 'one', context: 'node' }, two: { distDir: 'two', context: 'node', includeNodeModules: true, distEntry: 'named.js' }, three: { distDir: 'three', context: 'node', outputFormat: 'esmodule', isLibrary: true } } });
    fs.writeFileSync(path.join(dir, 'three/package.json'), '{ "type": "module" }');
    fs.writeFileSync(path.join(dir, 'use.mjs'), "import { own } from './three/node.js';\nconsole.log(own);\n");
    return [started('one/node.js', dir), started('two/named.js', dir), started('use.mjs', dir), /require\(["']dep["']\)/.test(fs.readFileSync(path.join(dir, 'one/node.js'), 'utf8'))];
  },
  'a library': async ({ build, dir }) => {
    const { bundleGraph } = await build({ entries: 'lib', mode: 'production' });
    fs.writeFileSync(path.join(dir, 'use.cjs'), "const { sum } = require('./lib/dist/main.cjs'); console.log(sum(1), Object.keys(require('./lib/dist/main.cjs')).join());\n");
    fs.writeFileSync(path.join(dir, 'lib/dist/package.json'), '{ "type": "module" }');
    fs.writeFileSync(path.join(dir, 'use.mjs'), "import { sum } from './lib/dist/module.js'; console.log(sum(1));\n");
    return [bundleGraph.getBundles().map((bundle) => [bundle.target.name, bundle.name, bundle.env.outputFormat]).sort(), named(path.join(dir, 'lib/dist')), started('use.cjs', dir), started('use.mjs', dir), ['Shape', 'sum'].every((name) => fs.readFileSync(path.join(dir, 'lib/dist/types.d.ts'), 'utf8').includes(name))];
  },
  'plugins of the project': async ({ build, dir, show }) => {
    await build({ entries: path.join(dir, 'plugin/index.html'), defaultTargetOptions: { distDir: path.join(dir, 'dist') } });
    return [await show('dist', 'index.html'), fs.readFileSync(path.join(dir, 'plugin/report.txt'), 'utf8')];
  },
  'Sass and PostCSS': async ({ build, dir, show }) => { await build({ entries: path.join(dir, 'styles/index.html'), defaultTargetOptions: { distDir: path.join(dir, 'dist') } }); return show('dist', 'index.html'); },
  'Babel': async ({ build, dir, show }) => { await build({ entries: path.join(dir, 'babel/index.html'), defaultTargetOptions: { distDir: path.join(dir, 'dist') } }); return show('dist', 'index.html'); },
  'Flow': async ({ build, dir, show }) => { await build({ entries: path.join(dir, 'flow/index.html'), defaultTargetOptions: { distDir: path.join(dir, 'dist') } }); return show('dist', 'index.html'); },
  'Vue': async ({ build, dir, show }) => { await build({ entries: path.join(dir, 'vue/index.html'), mode: 'production', env: { NODE_ENV: 'production' }, defaultTargetOptions: { distDir: path.join(dir, 'dist') } }); return show('dist', 'index.html'); },
  'what is wrong': async ({ build, dir }) => {
    const all = [];
    for (const options of [{ entries: 'src/wrong.js' }, { entries: 'src/absent.js' }, { entries: 'src/none.js' }, { entries: 'src/strict.html' }, { entries: 'src/a.js', targets: ['nope'] }, { entries: 'src/a.js', targets: { one: {} } }]) {
      try { await build(options); all.push('built'); } catch (error) { all.push([error.name, error.diagnostics?.length > 0, ...(/wrong/.test(options.entries) ? [error.diagnostics[0].codeFrames[0].codeHighlights[0].start.line] : [error.diagnostics?.[0].message.replaceAll('\\', '/').replaceAll(dir.replaceAll('\\', '/'), '')])]); }
    }
    return all;
  },
  'watching': async ({ Parcel, options, dir, show }) => {
    const events = [];
    let tell;
    const next = () => new Promise((done) => { tell = done; });
    let waits = next();
    const { unsubscribe } = await new Parcel(options({ entries: 'src/index.html' })).watch((error, event) => { events.push([error ?? null, event.type, event.diagnostics?.length, [...new Set(event.changedAssets?.values().map((asset) => path.basename(asset.filePath)).filter((name) => name === 'b.js') ?? [])]]); tell(); });
    const write = async (text) => { await waits; waits = next(); await new Promise((done) => setTimeout(done, 300)); fs.writeFileSync(path.join(dir, 'src/b.js'), text); };
    await write('export const b = 5;\n');
    await write('export const b = ;\n');
    await write('export const b = 7;\n');
    await waits;
    const seen = await show('dist', 'index.html');
    await unsubscribe();
    return [events, seen];
  },
  'a server': async ({ Parcel, options, dir }) => {
    const port = await freePort();
    const behind = createServer((request, response) => response.end(`behind ${request.url}`));
    await new Promise((done) => behind.listen(0, '127.0.0.1', done));
    fs.writeFileSync(path.join(dir, '.proxyrc'), JSON.stringify({ '/api': { target: `http://127.0.0.1:${behind.address().port}/`, pathRewrite: { '^/api': '' } } }));
    let tell;
    let waits = new Promise((done) => { tell = done; });
    const { unsubscribe } = await new Parcel(options({ entries: 'src/index.html', serveOptions: { port }, hmrOptions: { port } })).watch(() => tell());
    await waits;
    const say = async (at) => { const { status, type, text } = await fetched(port, at); return [at, status, type, text.includes('<h1>title</h1>')]; };
    const passed = (await fetched(port, '/api/one?x=1')).text;
    const first = [passed, await say('/'), await say('/index.html'), await say('/an/address'), await say('/other/two.html'), await say('/none.js')];
    waits = new Promise((done) => { tell = done; });
    await new Promise((done) => setTimeout(done, 300));
    fs.writeFileSync(path.join(dir, 'src/index.html'), files['src/index.html'].replace('title</h1>', 'changed</h1>'));
    await waits;
    const { text } = await fetched(port, '/');
    await unsubscribe();
    behind.close();
    return [first, text.includes('changed</h1>'), await fetched(port, '/').then(() => 'still there', () => 'ended')];
  },
};

export const parcelCases = { ...programs, 'the command': null };

/** One program with Parcel or with Pack. `open(folder, page, expression)` is the browser's side. */
export async function runParcel(title, { Parcel, command, dir, modules, config, show }) {
  for (const [name, text] of Object.entries(files)) { const file = path.join(dir, name); fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, text); }
  // (Parcel looks for its plugins from the project.)
  for (const at of [dir, ...['plugin', 'styles', 'babel', 'flow', 'vue'].map((name) => path.join(dir, name))]) { fs.mkdirSync(path.join(at, 'node_modules'), { recursive: true }); fs.symlinkSync(path.join(modules, '@parcel'), path.join(at, 'node_modules', '@parcel'), 'junction'); }
  for (const name of ['typescript', 'vue', 'postcss', '@babel']) fs.symlinkSync(path.join(modules, name), path.join(dir, 'node_modules', name), 'junction');
  if (title === 'the command') {
    const call = (...args) => { const { status, stdout, stderr } = spawnSync(command[0], [...command.slice(1), ...args], { cwd: dir, encoding: 'utf8', env: { ...process.env, NODE_ENV: undefined, CI: '1' } }); return [status, /Built in/.test(stdout), /index\.html/.test(stdout), /none\.js/.test(stdout + stderr)]; };
    const one = call('build', 'src/index.html', '--no-cache');
    const port = await freePort();
    const serving = spawn(command[0], [...command.slice(1), 'serve', 'src/index.html', '--no-cache', '--port', String(port)], { cwd: dir, env: { ...process.env, NODE_ENV: undefined }, stdio: 'ignore' });
    let served;
    for (const end = Date.now() + 20000; !served && Date.now() < end; await new Promise((done) => setTimeout(done, 100))) served = await fetched(port, '/').catch(() => undefined);
    const ended = new Promise((done) => serving.on('exit', done));
    serving.kill('SIGINT');
    await Promise.race([ended, new Promise((done) => setTimeout(done, 3000).unref())]);
    serving.kill('SIGKILL');
    return [one, await show('dist', 'index.html', 'document.title'), served?.text.includes('<h1>title</h1>'), call('build', 'src/none.js', '--no-cache').filter((_, at) => at !== 2)];
  }
  const was = process.cwd();
  process.chdir(dir);
  const options = (own) => ({ defaultConfig: config, shouldDisableCache: true, logLevel: 'none', ...own });
  try { return await programs[title]({ Parcel, options, dir, show, build: (own) => new Parcel(options(own)).run() }); } catch (error) { throw error.diagnostics ? Object.assign(new Error(), { stack: JSON.stringify(error.diagnostics, null, 1) }) : error; } finally { process.chdir(was); }
}
