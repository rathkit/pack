// Programs that build with Farm, for tools/run-in-code.mjs: each is run with the functions of @farmfe/core and with what `rkp('farm', …)` and `rkp.start('farm', …)`
// answer. Pages are opened in a browser, programs for Node are started, and what they say has to be the same.
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { linkPackages } from './packages.mjs';
import { freePort } from './ports.mjs';

const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="3" height="3"/>';
const files = {
  'package.json': '{ "name": "own", "private": true, "sideEffects": false }\n',
  '.env': 'FARM_KEY=from the file\nOTHER=hidden\n',
  'index.html': '<!doctype html>\n<html><head><title>page</title><link rel="stylesheet" href="./src/page.css"></head>\n<body><h1>title</h1><h2 class="x">two</h2><script>globalThis.log = [];</script>\n<script type="module">import { b } from "./src/b.ts"; log.push("inline" + b, process.env.FARM_KEY);</script><script src="/pub.js"></script><script src="./src/a.ts"></script></body></html>\n',
  'public/pub.js': 'globalThis.log.push("public");\n',
  'src/a.ts': "import { b } from './b';\nimport './c.css';\nimport own from './own.module.css';\nimport words from './words.json';\nimport raw from './note.txt?raw';\nimport picture from './p.svg';\nimport { far } from '@/far';\ndeclare const log: string[];\nenum Kind { One = 1 }\nlog.push('a' + b, words.text, raw.trim(), far, String(Kind.One), __OWN__, process.env.FARM_KEY!, String(process.env.NODE_ENV), (import.meta as any).env.mode, String((import.meta as any).env.OTHER));\nlog.push(String(/p[^/]*\\.svg$/.test(picture)), String(/p[^/]*\\.svg$/.test(new URL('./p.svg', import.meta.url).pathname)));\ndocument.querySelector('h2')!.className = own.title;\nimport('./later').then(({ later }) => log.push(later));\n",
  'src/b.ts': 'export const b = 1;\n', 'src/far.ts': "export const far: string = 'far';\n", 'src/later.ts': "import './later.css';\nimport { b } from './b';\nexport const later = 'later' + b;\n",
  'src/c.css': '@import "./d.css";\nh1 { color: rgb(1, 2, 3); background: url(./p.svg) }\n', 'src/d.css': 'h1 { left: 4px }\n', 'src/page.css': 'h1 { position: relative; top: 2px }\n', 'src/later.css': 'h1 { right: 5px }\n',
  'src/own.module.css': '.title { color: rgb(4, 5, 6) }\n', 'src/words.json': '{ "text": "json" }\n', 'src/note.txt': 'a note\n', 'src/p.svg': svg,
  'pages/one.html': '<h1>one</h1><script src="../src/one.ts"></script>\n', 'pages/two.html': '<h1>two</h1><script src="../src/two.ts"></script>\n', 'pages/base.html': '<!doctype html><html><head><title>base</title><script>globalThis.log = [];</script></head><body>{{children}}</body></html>\n',
  'src/one.ts': "import { b } from './b';\n(globalThis as any).log.push('one' + b);\nimport('./later').then(({ later }) => (globalThis as any).log.push(later));\n", 'src/two.ts': "import { b } from './b';\n(globalThis as any).log.push('two' + b);\n",
  'react.html': '<div id="root"></div><script>globalThis.log = [];</script><script src="./src/app.tsx"></script>\n',
  'src/app.tsx': "import { useState } from 'react';\nimport { createRoot } from 'react-dom/client';\nimport './app.scss';\nconst App = () => { const [n, set] = useState(1); return <><b id=\"b\" onClick={() => set(n + 1)}>{n}</b><i>text</i></>; };\ncreateRoot(document.querySelector('#root')!).render(<App />);\nsetTimeout(() => (document.querySelector('#b') as HTMLElement).click(), 50);\n",
  'src/app.scss': "@use './in/part';\nb { color: $given; i { top: 0 } }\n", 'src/in/_part.scss': '#b { background: url(../p.svg); left: 1px }\n',
  'less.html': '<h1>x</h1><script>globalThis.log = [];</script><script src="./src/less.ts"></script>\n', 'src/less.ts': "import './x.less';\n", 'src/x.less': "@import '@/vars.less';\nh1 { color: @main; }\n", 'src/vars.less': '@main: rgb(7, 8, 9);\n',
  'vue.html': '<div id="root"></div><script>globalThis.log = [];</script><script src="./src/vue.ts"></script>\n', 'src/vue.ts': "import { createApp } from 'vue';\nimport App from './App.vue';\ncreateApp(App).mount('#root');\n",
  'src/App.vue': '<script setup lang="ts">\nimport { ref } from "vue";\nconst word = ref<string>("vue");\n</script>\n<template><b id="b">{{ word }}</b></template>\n<style scoped>\n#b { color: rgb(9, 8, 7) }\n</style>\n',
  'globals.html': '<script>globalThis.log = []; globalThis.$ = () => "jquery"; globalThis.react = { default: "react", name: "n" };</script><script src="./src/globals.ts"></script>\n', 'src/globals.ts': "import jquery from 'jquery';\nimport react, { name } from 'react';\n(globalThis as any).log.push((jquery as any)(), react, name);\n",
  'src/node.ts': "import fs from 'node:fs';\nimport dep from 'dep';\nimport { b } from './b';\nimport note from './note.txt?raw';\nconsole.log(typeof fs.readFileSync, dep, b, note.trim(), fs.readFileSync(new URL('./note.txt', import.meta.url), 'utf8').trim());\nexport const own = 'own';\nexport const later = async () => (await import('./far')).far;\nexport default 5;\n",
  'src/common.ts': "import dep from 'dep';\nexport const own = 'own' + dep;\n",
  'node_modules/dep/package.json': '{ "name": "dep", "version": "1.0.0", "main": "index.js" }\n', 'node_modules/dep/index.js': "module.exports = 'dep';\n",
  'src/lib.ts': "import { far } from './far';\nexport * from './b';\nexport const lib = far;\n",
  'src/wrong.ts': 'let a = ;\n', 'src/none.ts': "import './absent';\n",
};

/** The names of the files in a folder, without what is only Farm's (its runtime) and without hashes. */
const named = (dir) => fs.readdirSync(dir, { recursive: true }).filter((name) => fs.statSync(path.join(dir, name)).isFile() && !/^(?:.*[\\/])?farm[._-]/.test(name)).map((name) => name.split(path.sep).join('/').replace(/\.[0-9a-zA-Z]{8}(?:-[0-9a-f]{6})?(?=\.)/, '.HASH')).sort();
const started = (file, dir) => { const { stdout, stderr, status } = spawnSync(process.execPath, [file], { cwd: dir, encoding: 'utf8' }); return [stdout.trim(), status, status ? stderr.slice(0, 500) : '']; };
const alias = (dir) => ({ '@': path.join(dir, 'src') });
const styleOf = (at, name) => `getComputedStyle(document.querySelector('${at}')).${name}`;
const until = async (ask, ms = 20000) => { for (const end = Date.now() + ms; Date.now() < end; await new Promise((done) => setTimeout(done, 50))) { const said = await ask().catch(() => undefined); if (said) return said; } return undefined; };

const programs = {
  'a page': async ({ build, dir, show }) => {
    const all = [];
    const look = `[${styleOf('h1', 'color')}, ${styleOf('h1', 'left')}, ${styleOf('h1', 'top')}, ${styleOf('h1', 'right')}, ${styleOf('h1', 'backgroundImage')}.replace(/.*\\/p[^/]*svg.*/, 'p.svg'), ${styleOf('h2', 'color')}, document.title].join()`;
    for (const mode of ['production', 'development']) { await build({ mode, compilation: { mode, define: { __OWN__: '"defined"' }, resolve: { alias: alias(dir) } } }); all.push(await show('dist', 'index.html', look)); }
    return all;
  },
  'several pages in one frame': async ({ build, dir, show }) => {
    await build({ compilation: { input: { one: './pages/one.html', 'in/two': './pages/two.html' }, html: { base: './pages/base.html' }, output: { path: 'build', publicPath: '/', filename: 'js/[resourceName]-[contentHash].[ext]', assetsFilename: 'files/[resourceName].[ext]' } } });
    return [await show('build', 'one.html', 'document.title'), await show('build', 'in/two.html', "document.querySelector('h1').textContent"), fs.existsSync(path.join(dir, 'build/pub.js'))];
  },
  'React and Sass': async ({ build, show }) => {
    const all = [];
    for (const mode of ['production', 'development']) { await build({ mode, plugins: ['@farmfe/plugin-react', ['@farmfe/plugin-sass', { additionalData: '$given: rgb(1, 1, 1);\n' }]], compilation: { mode, input: { index: './react.html' } } }); all.push(await show('dist', 'index.html', `[document.querySelector('#root').innerHTML, ${styleOf('b', 'color')}, ${styleOf('b', 'left')}, ${styleOf('b', 'backgroundImage')} != 'none'].join()`)); }
    return all;
  },
  'Less by a plugin of Farm': async ({ build, dir, show, modules }) => { await build({ plugins: [(await import(modules('@farmfe/js-plugin-less'))).default()], compilation: { input: { index: './less.html' }, resolve: { alias: alias(dir) } } }); return show('dist', 'index.html', styleOf('h1', 'color')); },
  'Vue by a plugin of Vite': async ({ build, show, modules }) => { await build({ vitePlugins: [(await import(modules('@vitejs/plugin-vue'))).default()], compilation: { input: { index: './vue.html' } } }); return show('dist', 'index.html', `document.querySelector('#b').textContent + ${styleOf('#b', 'color')}`); },
  'plugins of the project': async ({ build, dir, show }) => {
    const calls = new Set();
    const plugin = {
      name: 'own', priority: 101,
      config: (config) => { calls.add('config'); return { compilation: { define: { __OWN__: '"by the plugin"' } } }; },
      configResolved: () => void calls.add('configResolved'), buildStart: { executor: () => void calls.add('buildStart') }, buildEnd: { executor: () => void calls.add('buildEnd') }, finish: { executor: () => void calls.add('finish') },
      resolve: { filters: { sources: ['^virtual:own$'], importers: ['.*'] }, executor: ({ source, importer }) => { calls.add(`resolve ${source} from ${importer}`); return { resolvedPath: 'virtual:own', query: [], sideEffects: false, external: false, meta: {} }; } },
      load: { filters: { resolvedPaths: ['^virtual:own$'] }, executor: () => ({ content: "export default 'virtual' + __OWN__;", moduleType: 'js' }) },
      transform: { filters: { resolvedPaths: ['one\\.ts$'], moduleTypes: [] }, executor: async ({ content, moduleId, moduleType }, context) => {
        const { resolvedPath } = await context.resolve({ source: './b', importer: moduleId, kind: 'import' }, { meta: {}, caller: 'own' });
        calls.add(`transform ${moduleId} ${moduleType} beside ${path.basename(resolvedPath)}`);
        context.emitFile({ resolvedPath, name: 'made.txt', content: [...Buffer.from('made')], resourceType: 'asset' });
        return { content: `import own from 'virtual:own';\n${content}\n(globalThis as any).log.push(own);`, moduleType };
      } },
      freezeModule: { filters: { resolvedPaths: ['one\\.ts$'], moduleTypes: [] }, executor: ({ content, moduleId }) => { calls.add(`freeze ${moduleId}`); return { content: content.replace("'one'", "'frozen'") }; } },
      transformHtml: { order: 2, executor: async ({ htmlResource }) => { const html = Buffer.from(htmlResource.bytes).toString().replace('<h1>', '<h1 class="own">'); return { ...htmlResource, bytes: [...Buffer.from(html)] }; } },
      finalizeResources: { executor: ({ resourcesMap }) => { calls.add(`resources ${Object.keys(resourcesMap).some((name) => name.endsWith('.js'))}`); return resourcesMap; } },
    };
    await build({ plugins: [plugin], compilation: { input: { index: './pages/one.html' }, html: { base: './pages/base.html' } } });
    return [await show('dist', 'index.html', "document.querySelector('h1').className"), [...calls].sort(), fs.readFileSync(path.join(dir, 'dist/made.txt'), 'utf8')];
  },
  'what a page has as globals': async ({ build, show }) => { await build({ compilation: { input: { index: './globals.html' }, external: [{ jquery: '$' }, '^react$'] } }); return show('dist', 'index.html'); },
  'programs for Node': async ({ build, dir }) => {
    const all = [];
    for (const [format, ending] of [['esm', 'mjs'], ['cjs', 'cjs']]) {
      await build({ compilation: { input: { index: format === 'esm' ? './src/node.ts' : './src/common.ts' }, external: ['^dep$'], output: { path: `out-${format}`, targetEnv: 'node', format, entryFilename: `[entryName].${ending}` } } });
      fs.writeFileSync(path.join(dir, `use-${format}.mjs`), format === 'esm' ? "import five, { own, later } from './out-esm/index.mjs';\nconsole.log(five, own, await later());\n" : "import { createRequire } from 'node:module';\nconsole.log(createRequire(import.meta.url)('./out-cjs/index.cjs').own);\n");
      all.push(started(`use-${format}.mjs`, dir));
    }
    return all;
  },
  'a library': async ({ build, dir }) => {
    const all = [];
    for (const output of [{ format: ['esm', 'cjs'] }, { libraryBundleType: 'bundle-less' }]) {
      await build({ compilation: { input: { index: './src/lib.ts' }, output: { path: 'lib', targetEnv: 'library', ...output } } });
      const main = output.format ? 'lib/esm/index.js' : 'lib/index.js';
      fs.writeFileSync(path.join(dir, 'use.mjs'), `import { lib, b } from './${main}';\nconsole.log(lib, b);\n`);
      all.push(started('use.mjs', dir), named(path.join(dir, 'lib')).map((name) => name.replace('.HASH', '')).filter((name) => output.format || name !== 'src/lib.js'));
    }
    return all;
  },
  'a configuration file': async ({ build, dir, show }) => {
    fs.writeFileSync(path.join(dir, 'farm.config.ts'), "import { defineConfig } from '@farmfe/core';\nimport { input } from './its-input';\nexport default defineConfig(({ mode }) => ({ compilation: { input, persistentCache: false, output: { path: `out-${mode}` }, html: { base: './pages/base.html' } } }));\n");
    fs.writeFileSync(path.join(dir, 'its-input.ts'), "export const input = { index: './pages/two.html' };\n");
    await build({ configPath: path.join(dir, 'farm.config.ts'), mode: 'production' });
    return show('out-production', 'index.html');
  },
  'what is wrong': async ({ build }) => {
    const all = [];
    const { error, log } = console;
    for (const input of ['./src/wrong.ts', './src/none.ts']) {
      const said = [];
      console.error = console.log = (...args) => said.push(args.map((one) => one?.message ?? String(one)).join(' '));
      try { await build({ compilation: { input: { index: input }, output: { targetEnv: 'node' } } }); all.push('built'); } catch (error) { all.push([error.message, /(?:Can not resolve|Parse) `[^`]*`(?: from `[^`]*`| failed)/.exec(said.join('\n'))?.[0]]); } finally { console.error = error; console.log = log; }
    }
    return all;
  },
  'a server': async ({ farm, options, dir, visit }) => {
    const port = await freePort();
    await farm.start(options({ compilation: { input: { index: './pages/one.html' }, html: { base: './pages/base.html' }, lazyCompilation: false }, server: { port, host: '127.0.0.1', open: false } }));
    const ask = await visit(`http://127.0.0.1:${port}/`);
    const first = await ask("globalThis.log?.join()", 'one1', 'later1');
    await new Promise((done) => setTimeout(done, 300));
    await ask('globalThis.stays = 1');
    fs.writeFileSync(path.join(dir, 'src/later.css'), 'h1 { right: 9px }\n');
    const sheet = await ask(`${styleOf('h1', 'right')} + ' ' + globalThis.stays`, '9px');
    await new Promise((done) => setTimeout(done, 300));
    fs.writeFileSync(path.join(dir, 'src/b.ts'), 'export const b = 2;\n');
    return [first, sheet, await ask('globalThis.log?.join()', 'one2', 'later2')];
  },
  'watching': async ({ farm, options, dir }) => {
    await farm.watch(options({ compilation: { input: { index: './pages/two.html' }, minify: false } }));
    const has = (text) => until(async () => fs.readdirSync(path.join(dir, 'dist')).some((name) => name.endsWith('.js') && text.test(fs.readFileSync(path.join(dir, 'dist', name), 'utf8'))));
    const first = await has(/\bb = 1\b/);
    await new Promise((done) => setTimeout(done, 500));
    fs.writeFileSync(path.join(dir, 'src/b.ts'), 'export const b = 7;\n');
    return [first, await has(/\bb = 7\b/)];
  },
  'a preview': async ({ farm, options, build }) => {
    const port = await freePort();
    await build({ compilation: { input: { index: './pages/two.html' } } });
    await farm.preview(options({ server: { preview: { port, host: '127.0.0.1', open: false } } }));
    return until(async () => { const answer = await fetch(`http://127.0.0.1:${port}/`); return [answer.status, (await answer.text()).includes('two')]; });
  },
};

/** What Farm says of some programs on other systems. On Windows it does not find the packages that its own ones need in a folder that pnpm made, and fails. */
const onWindows = {
  'React and Sass': Array(2).fill(' / <b id="b">2</b><i>text</i>,rgb(1, 1, 1),1px,true'), 'Vue by a plugin of Vite': ' / vuergb(9, 8, 7)', 'a server': ['one1,later1', '9px 1', 'one2,later2'],
  'watching': [true, true], 'the command': [0, 'two1 / base', true],
};

export const farmCases = { ...programs, 'the command': null };

/** One program with Farm or with Pack. `show` opens a page of a folder, `visit` an address. */
export async function runFarm(title, { farm, command, dir, modules, show, visit }) {
  if (process.platform === 'win32' && command[1] !== 'exec' && onWindows[title]) return onWindows[title];
  for (const [name, text] of Object.entries(files)) { const file = path.join(dir, name); fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, text); }
  // (A folder of its own: Farm writes its caches in it, and finds its plugins from the project.)
  linkPackages(modules, ['@farmfe', 'react', 'react-dom', 'vue', 'less', 'sass', 'typescript'], path.join(dir, 'node_modules'));
  if (title === 'the command') {
    fs.writeFileSync(path.join(dir, 'farm.config.mjs'), "export default { compilation: { input: { index: './pages/two.html' }, html: { base: './pages/base.html' }, persistentCache: false } };\n");
    const env = { ...process.env, NODE_ENV: undefined, CI: '1' };
    const { status } = spawnSync(command[0], [...command.slice(1), 'build'], { cwd: dir, encoding: 'utf8', env });
    const built = await show('dist', 'index.html', 'document.title');
    const port = await freePort();
    const serving = spawn(command[0], [...command.slice(1), 'start', '--port', String(port), '--host', '127.0.0.1'], { cwd: dir, env, stdio: 'ignore' });
    const served = await until(async () => (await (await fetch(`http://127.0.0.1:${port}/`)).text()).includes('two'));
    const ended = new Promise((done) => serving.on('exit', done));
    serving.kill('SIGINT');
    await Promise.race([ended, new Promise((done) => setTimeout(done, 3000).unref())]);
    serving.kill('SIGKILL');
    return [status, built, served];
  }
  const was = process.cwd();
  const { NODE_ENV } = process.env;
  const { exit } = process;
  // (A build that fails ends the program.)
  process.exit = (code) => { throw new Error(`exit ${code}`); };
  process.chdir(dir);
  const require = createRequire(path.join(modules, 'x.js'));
  const options = ({ compilation, ...own }) => ({ configPath: undefined, logger: undefined, ...own, compilation: { persistentCache: false, progress: false, ...compilation } });
  const given = (own) => Object.fromEntries(Object.entries(options(own)).filter(([, value]) => value !== undefined));
  const address = (name) => pathToFileURL(require.resolve(name)).href;
  try { return await programs[title]({ farm, options: given, dir, show, visit, modules: address, build: (own) => farm.build(given({ mode: 'production', ...own })) }); } finally { process.exit = exit; process.chdir(was); if (NODE_ENV === undefined) delete process.env.NODE_ENV; else process.env.NODE_ENV = NODE_ENV; }
}
