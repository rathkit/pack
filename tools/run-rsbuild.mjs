// Tests for `rkp bundle --config rsbuild.config.*`: each project is built by Rsbuild and by Pack, and the pages of both are shown in a browser and
// must say the same, with as many style rules in force.
//   node tools/run-rsbuild.mjs          BROWSER=firefox and the like as for the other tools
// Rsbuild is installed apart from the other test packages, because it brings an Rspack of its own:
//   pnpm install --dir test-deps-rsbuild --frozen-lockfile --ignore-scripts          (RATHKIT_RSBUILD_DEPS names another folder)
import { spawn } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { dirname, extname, join } from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { tmpdir } from 'node:os';
import { browserKind, findBrowser, openBrowser } from './lib/browsers.mjs';

const repository = join(dirname(fileURLToPath(import.meta.url)), '..');
const bin = process.env.RATHKIT_PACK_BIN ?? join(repository, 'target', 'release', 'rkp');
const modules = join(process.env.RATHKIT_RSBUILD_DEPS ?? join(repository, 'test-deps-rsbuild'), 'node_modules');
if (!existsSync(modules)) {
  console.log('Rsbuild is not installed: pnpm install --dir test-deps-rsbuild --frozen-lockfile --ignore-scripts');
  process.exit(1);
}
const dir = realpathSync.native(mkdtempSync(join(tmpdir(), 'rsbuild-')));
symlinkSync(realpathSync(modules), join(dir, 'node_modules'), 'junction');
let failed = 0;
let checks = 0;
const check = (name, ok, detail = '') => {
  checks++;
  if (ok) return;
  failed++;
  console.log(`FAIL ${name}${detail ? `: ${detail}` : ''}`);
};
const run = (cwd, command, args, more = {}) => new Promise((done) => {
  const { NODE_ENV: _, ...env } = process.env;
  const child = spawn(command, args, { cwd, env: { ...env, NO_COLOR: '1', ...more } });
  let output = '';
  child.stdout.setEncoding('utf8').on('data', (t) => (output += t));
  child.stderr.setEncoding('utf8').on('data', (t) => (output += t));
  child.on('error', (error) => done({ code: 1, output: String(error) }));
  child.on('close', (code) => done({ code, output }));
});

const svg = (inside) => `<svg xmlns="http://www.w3.org/2000/svg">${inside}</svg>`;
const framework = (name, call = '') => `import { plugin${name} } from '@rsbuild/plugin-${name.toLowerCase()}';\nexport default { plugins: [plugin${name}(${call})], html: { mountId: 'app' } };`;
const base = 'body { color: rgb(1, 2, 3); }\nh1 { font-size: 20px; }\n';
/** The files of each project, and which files its pages are. */
const projects = {
  react: {
    'rsbuild.config.mjs': framework('React'),
    'src/index.jsx': `import { useState, useEffect, lazy, Suspense } from 'react';\nimport { createRoot } from 'react-dom/client';\nimport './index.css';\nconst Later = lazy(() => import('./later'));\nfunction App() { const [n, set] = useState(0); useEffect(() => set(2), []); return <><h1>React {n}</h1><Suspense><Later /></Suspense></>; }\ncreateRoot(document.getElementById('app')).render(<App />);`,
    'src/later.jsx': `import './later.css';\nimport { useEffect } from 'react';\nexport default () => { useEffect(() => { globalThis.ready = true; }); return <p className="later">later</p>; };`,
    'src/later.css': '.later { color: green; }', 'src/index.css': base,
  },
  vue: {
    'rsbuild.config.mjs': framework('Vue'),
    'src/index.js': `import { createApp } from 'vue';\nimport App from './App.vue';\nimport './index.css';\ncreateApp(App).mount('#app');`,
    'src/App.vue': `<script setup lang="ts">\nimport { ref, onMounted } from 'vue';\nconst n = ref<number>(1);\nonMounted(() => { n.value++; setTimeout(() => ((globalThis as any).ready = true)); });\n</script>\n<template><h1>Vue {{ n }}</h1></template>\n<style scoped>h1 { color: rgb(9, 8, 7); }</style>`,
    'src/index.css': base,
  },
  svelte: {
    'rsbuild.config.mjs': framework('Svelte'),
    'src/index.js': `import { mount } from 'svelte';\nimport App from './App.svelte';\nimport './index.css';\nmount(App, { target: document.getElementById('app'), props: { name: 'Svelte' } });`,
    'src/App.svelte': `<script>\nlet { name } = $props();\nlet n = $state(1);\n$effect(() => { n = 2; setTimeout(() => (globalThis.ready = true)); });\n</script>\n<h1>{name} {n}</h1>\n<style>h1 { color: rgb(9, 8, 7); }</style>`,
    'src/index.css': base,
  },
  solid: {
    'rsbuild.config.mjs': framework('Solid'),
    'src/index.jsx': `import { render } from '@solidjs/web';\nimport './index.css';\nrender(() => <h1>Solid {1 + 1}</h1>, document.getElementById('app'));\nglobalThis.ready = true;`,
    'src/index.css': base,
  },
  // What Rsbuild makes of a file by its kind and its query; two pages; Sass; an environment file; the public folder.
  files: {
    'rsbuild.config.mjs': `import { pluginSass } from '@rsbuild/plugin-sass';\nexport default ({ command, envMode }) => ({ plugins: [pluginSass()], source: { entry: { index: './src/index.ts', about: './src/about.ts' }, define: { ASKED: JSON.stringify([command, envMode]) } }, html: { title: ({ entryName }) => 'Page ' + entryName } });`,
    '.env': 'PUBLIC_NAME=from-env', 'public/robots.txt': 'robots',
    'src/index.ts': `import './main.scss';
import styles from './box.module.css';
import cssUrl from './side.css?url';
import cssText from './side.css?inline';
import cssRaw from './side.css?raw';
import textRaw from './note.txt?raw';
import svgUrl from './icon.svg?url';
import svgInline from './icon.svg?inline';
import icon from './icon.svg';
import big from './big.svg';
import { shared } from './shared';
import Work from './work.ts?worker';
declare const ASKED: string[];
const kind = (url: string) => (url.startsWith('data:') ? 'data' : url.replace(/^\\/(static\\/\\w+\\/\\w+)\\.\\w{10}\\./, '$1.HASH.'));
const plain = (css: string) => css.replaceAll(location.origin, '').replace(/\\/static\\S+?\\.svg/g, kind).replace(/\\s|["']|;(?=})/g, '');
const lazy = (await import('./lazy')).default;
const worker = await new Promise((ok) => { const w = new Work(); w.onmessage = (e: MessageEvent) => ok(e.data); w.onerror = () => ok('failed'); w.postMessage(4); });
document.getElementById('root')!.textContent = JSON.stringify({
  cssUrl: kind(cssUrl), sheet: plain(await (await fetch(cssUrl)).text()), cssText: plain(cssText), cssRaw, textRaw, svgUrl: kind(svgUrl), svgInline: kind(svgInline), icon: kind(icon), big: kind(big),
  classes: Object.keys(styles), env: Object.entries(import.meta.env).sort(), asked: ASKED, shared, lazy, worker, robots: await (await fetch('/robots.txt')).text(),
}, null, 1);
(globalThis as any).ready = true;`,
    'src/about.ts': `import { shared } from './shared';\ndocument.getElementById('root')!.textContent = 'about ' + shared + document.title;\n(globalThis as any).ready = true;`,
    'src/shared.ts': `export const shared = 'shared';\nexport const more = '${'x'.repeat(30000)}';`,
    'src/lazy.ts': `import './lazy.css';\nimport { more } from './shared';\nexport default 'lazy ' + more.length;`,
    'src/work.ts': 'onmessage = (e) => postMessage(e.data * 2);',
    'src/main.scss': '$c: rgb(1, 2, 3);\nbody { color: $c; }', 'src/lazy.css': '.lazy { color: red; }', 'src/box.module.css': '.box { color: blue; }',
    'src/side.css': '.side { color: rgb(4, 5, 6); background: url(./big.svg); }', 'src/note.txt': 'a note',
    'src/icon.svg': svg('<rect width="1" height="1"/>'), 'src/big.svg': svg(`<desc>${'y'.repeat(5000)}</desc>`),
  },
  // The hooks a plugin has, and what Rspack's plugins do that Rsbuild adds for its settings.
  hooks: {
    'rsbuild.config.mjs': `import fs from 'node:fs';
const order = [];
const note = (name) => () => { order.push(name); };
const plugin = { name: 'trial', setup(api) {
  api.modifyRsbuildConfig((config, { mergeRsbuildConfig }) => mergeRsbuildConfig(config, { source: { define: { ADDED: '"added"' } } }));
  api.transform({ test: /\\.up$/ }, ({ code }) => 'export default ' + JSON.stringify(code.trim().toUpperCase()) + ';');
  api.resolve(({ resolveData }) => { if (resolveData.request === './a.js') resolveData.request = './b.js'; });
  api.processAssets({ stage: 'additional' }, ({ sources, compilation }) => compilation.emitAsset('new.txt', new sources.RawSource('an asset')));
  api.modifyHTMLTags(({ headTags, bodyTags }) => ({ headTags: [...headTags, { tag: 'meta', attrs: { name: 'trial', content: 'tags' } }], bodyTags }));
  api.modifyHTML((html) => html.replace('</body>', '<i>html</i></body>'));
  api.onBeforeBuild({ order: 'post', handler: note('before, last') });
  for (const name of ['onBeforeCreateCompiler', 'onAfterCreateCompiler', 'onBeforeBuild', 'onBeforeEnvironmentCompile', 'onAfterEnvironmentCompile']) api[name](note(name));
  api.onAfterBuild(({ stats, environments }) => fs.writeFileSync('order-' + process.env.WHO + '.txt', [...order, 'onAfterBuild', !!stats, Object.keys(environments)].join('\\n')));
} };
export default { plugins: [plugin], source: { define: { NAMED: '"defined"' } }, output: { copy: [{ from: './copied', to: 'copies' }] } };`,
    'copied/one.txt': 'a copy',
    'src/index.js': `import word from './word.up';\nimport which from './a.js';\nconst added = await (await fetch('/new.txt')).text() + ' and ' + await (await fetch('/copies/one.txt')).text();\ndocument.getElementById('root').textContent = [word, which, NAMED, ADDED, added, document.querySelector('meta[name=trial]').content, document.querySelector('i').textContent].join(' ');\nglobalThis.ready = true;`,
    'src/word.up': 'shout', 'src/a.js': 'export default "a";', 'src/b.js': 'export default "b";',
  },
  // Two environments, one of them for Node.
  environments: {
    'rsbuild.config.mjs': `export default { environments: { web: { source: { entry: { index: './src/web.js' }, define: { SIDE: '"web"' } } }, node: { source: { entry: { index: './src/node.js' }, define: { SIDE: '"node"' } }, output: { target: 'node' } } } };`,
    'src/web.js': `document.getElementById('root').textContent = SIDE;\nglobalThis.ready = true;`,
    'src/node.js': `import os from 'node:os';\nimport fs from 'fs';\nconsole.log(SIDE, typeof os.cpus, typeof fs.readFileSync, import.meta.env.MODE);`,
  },
};
const pagesOf = { files: ['/', '/about.html'] };

const rsbuild = join(realpathSync(modules), '@rsbuild', 'core', 'bin', 'rsbuild.js');
const build = async (name) => {
  const root = join(dir, name);
  for (const [file, text] of Object.entries({ 'package.json': '{ "type": "module" }', 'dist/kept.txt': 'kept', ...projects[name] })) {
    mkdirSync(dirname(join(root, file)), { recursive: true });
    writeFileSync(join(root, file), text);
  }
  process.env.WHO = 'any';
  const pack = (...more) => run(root, bin, ['bundle', '--config', 'rsbuild.config.mjs', '--splitting', '--minify', '--outdir', 'pack', ...more]);
  const own = await run(root, process.execPath, [rsbuild, 'build', '--dist-path', 'own']);
  check(`${name}: Rsbuild builds it`, own.code === 0, own.output);
  const order = join(root, 'order-any.txt');
  const wanted = existsSync(order) ? readFileSync(order, 'utf8') : '';
  if (wanted) rmSync(order);
  if (name === 'environments') {
    const all = await pack();
    check('a config with several environments asks for one', all.code !== 0 && /several environments \(web, node\)/.test(all.output), all.output);
    const node = await pack('--environment', 'node', '--outdir', 'pack-node');
    const said = await Promise.all(['own/index.js', 'pack-node/index.js'].map((file) => run(root, process.execPath, [file])));
    check('the environment for Node', node.code === 0 && said[0].code === 0 && said[0].output === said[1].output, `${node.output}\n${said.map((s) => s.output).join('\n')}`);
  }
  const packed = await (name === 'environments' ? pack('--environment', 'web') : pack());
  check(`${name}: Pack builds it`, packed.code === 0 && !/warning/.test(packed.output), packed.output);
  if (wanted) check('the hooks around a build', existsSync(order) && readFileSync(order, 'utf8') === wanted, `${existsSync(order) && readFileSync(order, 'utf8')}\nwanted ${wanted}`);
  check(`${name}: nothing is deleted`, existsSync(join(root, 'dist/kept.txt')));
  // Rsbuild's own command, with the builds that it asks Rspack for made by Pack.
  if (wanted) rmSync(order, { force: true });
  const through = await run(root, bin, ['exec', 'rsbuild', 'build', '--dist-path', 'exec']);
  check(`${name}: Rsbuild's own command builds it with Pack`, through.code === 0 && !/warn|error/.test(through.output) && existsSync(join(root, 'exec')), through.output);
  if (wanted) check('the hooks around a build of its own command', existsSync(order) && readFileSync(order, 'utf8') === wanted, `${existsSync(order) && readFileSync(order, 'utf8')}\nwanted ${wanted}`);
};

// Rspack's own configuration: its native loaders alone and between others, and the plugins it has in Rust.
const nativeFiles = {
  'package.json': '{ "type": "module" }',
  'rspack.mjs': `import { createRequire } from 'node:module';
import { pathToFileURL } from 'node:url';
const core = createRequire(import.meta.url).resolve('@rsbuild/core/package.json');
export const { rspack } = await import(pathToFileURL(createRequire(core).resolve('@rspack/core')).href);`,
  'rspack.config.mjs': `import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { rspack } from './rspack.mjs';
const here = (file) => fileURLToPath(new URL(file, import.meta.url));
const swc = () => ({ loader: 'builtin:swc-loader', options: { jsc: { parser: { syntax: 'typescript', tsx: true }, transform: { react: { runtime: 'classic', pragma: 'h' } } } } });
export default {
  mode: 'production', entry: './src/main.tsx', target: 'node', resolve: { extensions: ['...', '.ts', '.tsx'] },
  output: { filename: 'main.js', module: true, chunkFormat: 'module' }, experiments: { outputModule: true },
  module: { rules: [
    { test: /\\.tsx?$/, exclude: /marked/, use: [swc()] },
    { test: /marked\\.tsx$/, use: [here('./after.cjs'), swc(), here('./before.cjs')] },
    { test: /\\.shape$/, use: [swc(), here('./shape.cjs')] },
  ] },
  plugins: [
    new rspack.DefinePlugin({ NAMED: '"named"' }),
    new rspack.CopyRspackPlugin({ patterns: [
      'static', { from: 'static/*.txt', to: 'texts/' }, { from: 'static/a.txt', to: 'renamed.txt', transform: (data) => data.toString().toUpperCase() },
      { from: '**/*.json', context: 'static', to: '[path][name].copy[ext]' }, { from: 'static', to: 'some', globOptions: { ignore: ['**/deep/**'], dot: false } },
      { from: 'nowhere', noErrorOnMissing: true }, { from: 'static/b.txt', to: 'a.txt', force: true }, { from: 'static/a.txt', to: ({ absoluteFilename }) => 'made-' + path.basename(absoluteFilename) },
    ] }),
  ],
};`,
  'own.mjs': `import config from './rspack.config.mjs';
import { rspack } from './rspack.mjs';
rspack({ ...config, context: import.meta.dirname, output: { ...config.output, path: import.meta.dirname + '/own' } }, (error, stats) => {
  if (error || stats.hasErrors()) { console.error(error ?? stats.toString()); process.exitCode = 1; }
});`,
  'after.cjs': `module.exports = (code) => code.replace('MARK', /<b>|: string/.test(code) ? 'still a script' : 'compiled');`,
  'before.cjs': `module.exports = (code) => code + '\\nexport const added: string = "added";';`,
  'shape.cjs': `module.exports = (code) => 'export default (p: { n: number }) => <i>{p.n}' + code.trim() + '</i>;';`,
  'src/main.tsx': `import { m, added } from './marked';
import Shape from './a.shape';
declare const NAMED: string;
const h = (t: any, p: any, ...c: any[]): string => (typeof t === 'function' ? t(p) : '<' + t + '>' + c.join('') + '</' + t + '>');
(globalThis as any).h = h;
console.log(<b>{NAMED}</b>, m(), added, <Shape n={3} />);`,
  'src/marked.tsx': `declare const h: any;\nexport const m = (): string => 'MARK' + <b>x</b>;`, 'src/a.shape': 'round',
  'static/a.txt': 'a', 'static/b.txt': 'b', 'static/deep/c.json': '{}', 'static/.dot': 'dot',
};
const native = async () => {
  const root = join(dir, 'native');
  for (const [file, text] of Object.entries(nativeFiles)) {
    mkdirSync(dirname(join(root, file)), { recursive: true });
    writeFileSync(join(root, file), text);
  }
  const own = await run(root, process.execPath, ['own.mjs']);
  check('Rspack builds with its native loaders', own.code === 0, own.output);
  const pack = await run(root, bin, ['bundle', 'src/main.tsx', '--config', 'rspack.config.mjs', '--outdir', 'pack']);
  check('Pack builds with them', pack.code === 0 && !/warning/.test(pack.output), pack.output);
  const said = await Promise.all(['own/main.js', 'pack/main.js'].map((file) => run(root, process.execPath, [file])));
  check('the programs say the same', said[0].code === 0 && said[0].output === said[1].output, said.map((s) => s.output).join('\n'));
  const files = (who) => (existsSync(join(root, who)) ? readdirSync(join(root, who), { recursive: true, withFileTypes: true }) : []).filter((f) => f.isFile() && !f.name.startsWith('main.'))
    .map((f) => join(f.parentPath, f.name)).map((f) => `${f.slice(join(root, who).length + 1).replaceAll('\\', '/')} ${readFileSync(f, 'utf8')}`).sort().join('\n');
  check('the copied files are the same', files('own') !== '' && files('own') === files('pack'), `\n--- Rspack\n${files('own')}\n--- Pack\n${files('pack')}`);
};
// An Rslib config: libraries in all forms, compared by their files and by what a program that uses them says.
const libraryFiles = {
  'package.json': '{ "name": "a-library", "type": "module", "dependencies": { "outside": "1.0.0" }, "peerDependencies": { "react": "*" } }',
  'tsconfig.json': '{ "compilerOptions": { "strict": true, "jsx": "react-jsx", "module": "esnext", "moduleResolution": "bundler", "target": "es2022", "rootDir": "src", "skipLibCheck": true, "types": [] }, "include": ["src"], "exclude": ["src/*.test.ts"] }',
  'rslib.config.mjs': `import { defineConfig } from '@rslib/core';
import { pluginReact } from '@rsbuild/plugin-react';
import { pluginSass } from '@rsbuild/plugin-sass';
const each = { bundle: false, source: { entry: { index: ['./src/**', '!./src/**/*.test.*'] } } };
export default defineConfig({
  output: { target: 'web' },
  plugins: [pluginReact(), pluginSass()],
  lib: [
    { format: 'esm', dts: true, banner: { js: '/* said first */' }, output: { distPath: './own/esm' } },
    { format: 'cjs', output: { distPath: './own/cjs' } },
    { format: 'umd', umdName: 'A.Library', autoExternal: false, output: { distPath: './own/umd', externals: { react: { root: 'React', commonjs: 'react', commonjs2: 'react', amd: 'react' }, 'react/jsx-runtime': { root: ['React', 'runtime'], commonjs: 'react/jsx-runtime', commonjs2: 'react/jsx-runtime', amd: 'react/jsx-runtime' } } } },
    { ...each, format: 'esm', output: { distPath: './own/each' } },
    { ...each, format: 'cjs', output: { distPath: './own/each-cjs' } },
    { ...each, format: 'esm', output: { distPath: './own/kept', filename: { js: '[name].jsx' } },
      tools: { swc: { jsc: { transform: { react: { runtime: 'preserve' } } } }, rspack: { module: { parser: { javascript: { jsx: true } } } } } },
  ],
});`,
  'src/types.d.ts': `declare module '*.scss' { const names: Record<string, string>; export default names; }
declare module 'react' { export type ReactNode = unknown; }
declare module 'react/jsx-runtime' { export namespace JSX { type Element = object; interface ElementChildrenAttribute { children: unknown } interface IntrinsicElements { [name: string]: any } } export const jsx: any, jsxs: any; }`,
  'src/index.tsx': `import './look.scss';
import Button, { small as Small } from './parts/button';
import { twice } from './twice';
export const Page = (p: { n: number }) => <section>don't <Button label="go">{twice(p.n)}</Button><Small /></section>;
export { twice };`,
  'src/parts/button.tsx': `import styles from './button.module.scss';
import type { ReactNode } from 'react';
export default ({ label, children }: { label: string; children: ReactNode }) => <button title={label} className={styles.go}>{children}</button>;
export const small = () => <small className={styles.little}>small</small>;`,
  'src/twice.ts': 'export const twice = (n: number): number => n * 2;', 'src/twice.test.ts': `throw new Error('a test is not part of the library');`,
  'src/look.scss': '$c: rgb(1, 2, 3);\nsection { p { color: $c; } }', 'src/parts/button.module.scss': '.go { color: red; }\n.little { margin: 0; }',
  'node_modules/outside/index.js': '',
  'use.mjs': `import { createRequire } from 'node:module';
import { readFileSync, existsSync } from 'node:fs';
import { registerHooks } from 'node:module';
import vm from 'node:vm';
import { pathToFileURL } from 'node:url';
import * as React from 'react';
import * as Runtime from 'react/jsx-runtime';
import { renderToStaticMarkup } from 'react-dom/server';
// (A sheet that a file imports is noted, and nothing else.)
const seen = [];
registerHooks({ load(url, context, next) { if (!url.endsWith('.css')) return next(url, context); seen.push(url.split('/').pop()); return { format: context.format === 'commonjs' || !context.importAttributes ? 'commonjs' : 'module', source: '', shortCircuit: true }; } });
const [kind, file] = process.argv.slice(2);
const load = {
  import: () => import(pathToFileURL(file).href), require: () => createRequire(import.meta.url)(file),
  global: () => { const all = { React: { ...React, runtime: Runtime } }; all.globalThis = all; all.self = all; vm.runInNewContext(readFileSync(file, 'utf8'), all); return all['A.Library']; },
  amd: () => { let made; const define = (names, make) => { made = make(...names.map((name) => ({ react: React, 'react/jsx-runtime': Runtime })[name])); }; define.amd = {}; const all = { define }; all.globalThis = all; all.self = all; vm.runInNewContext(readFileSync(file, 'utf8'), all); return made; },
};
const library = await load[kind]();
const html = renderToStaticMarkup(React.createElement(library.Page, { n: 4 }));
console.log(Object.keys(library).filter((name) => name !== 'default' && name !== 'module.exports' && name !== '__esModule').sort().join(), html.replace(/class="[\\w-]+"/g, 'class'), seen.join());`,
};
const library = async () => {
  const root = join(dir, 'library');
  for (const [file, text] of Object.entries(libraryFiles)) {
    mkdirSync(dirname(join(root, file)), { recursive: true });
    writeFileSync(join(root, file), text);
  }
  // Rslib 1.1.5 stops on Windows at a style sheet of a library with a file for each module: those are built with Pack alone there.
  const alone = process.platform === 'win32' ? /^(each|each-cjs|kept)\// : /^$/;
  if (process.platform === 'win32') writeFileSync(join(root, 'rslib.config.mjs'), libraryFiles['rslib.config.mjs'].replace(/\],\n\}\);$/, '].filter((library) => library.bundle !== false),\n});'));
  const own = await run(root, process.execPath, [join(realpathSync(modules), '@rslib', 'core', 'bin', 'rslib.js'), 'build']);
  check('Rslib builds the libraries', own.code === 0, own.output);
  writeFileSync(join(root, 'rslib.config.mjs'), libraryFiles['rslib.config.mjs'].replaceAll('./own/', './pack/'));
  const pack = await run(root, bin, ['bundle', '--config', 'rslib.config.mjs']);
  check('Pack builds the libraries', pack.code === 0 && !/warning/.test(pack.output), pack.output);
  const files = (who) => (existsSync(join(root, who)) ? readdirSync(join(root, who), { recursive: true, withFileTypes: true }) : []).filter((f) => f.isFile()).map((f) => join(f.parentPath, f.name).slice(join(root, who).length + 1).replaceAll('\\', '/')).sort();
  const compared = files('pack').filter((f) => !alone.test(f));
  check('the libraries have the same files', files('own').length > 5 && files('own').join() === compared.join() && files('pack').length > 20, `\n--- Rslib\n${files('own').join('\n')}\n--- Pack\n${files('pack').join('\n')}`);
  const read = (file) => (existsSync(join(root, file)) ? readFileSync(join(root, file), 'utf8') : '');
  const rules = (who) => files(who).filter((f) => f.endsWith('.css') && !alone.test(f)).map((f) => `${f} ${read(`${who}/${f}`).replace(/\.[\w-]+ ?\{/g, '.x{').replace(/\s|\/\*.*?\*\//g, '').replaceAll(';}', '}')}`).join('\n');
  check('and the same style sheets', rules('own') === rules('pack'), `\n--- Rslib\n${rules('own')}\n--- Pack\n${rules('pack')}`);
  await Promise.all([['import', 'esm/index.js'], ['require', 'cjs/index.cjs'], ['require', 'umd/index.js'], ['global', 'umd/index.js'], ['amd', 'umd/index.js'], ['import', 'each/index.js'], ['require', 'each-cjs/index.cjs']].map(async ([kind, file]) => {
    // (A package of modules has no `require` for a `.js` file: the copy is one that Node reads as CommonJS.)
    const said = await Promise.all(['own', 'pack'].map((who) => {
      const from = join(root, who, file);
      const to = kind === 'require' && file.endsWith('.js') ? from.replace(/\.js$/, '.copy.cjs') : from;
      try { if (to !== from) copyFileSync(from, to); } catch {} // (A file that is missing is told by the program that uses it.)
      return run(root, process.execPath, ['use.mjs', kind, to]);
    }));
    check(`the library ${file}, by ${kind}`, (alone.test(file) ? said[1].code === 0 && said[1].output !== '' : said[0].code === 0 && said[0].output === said[1].output), `\n--- Rslib\n${said[0].output}\n--- Pack\n${said[1].output}`);
  }));
  check('a banner is the first line', read('pack/esm/index.js').startsWith('/* said first */'), read('pack/esm/index.js').slice(0, 100));
  check('JSX is kept when the library asks for it', /<section>don't <\w+ label="go">/.test(read('pack/kept/index.jsx')) && !/createElement|jsx-runtime/.test(read('pack/kept/index.jsx')), read('pack/kept/index.jsx'));
  const again = await run(root, bin, ['bundle', 'pack/kept/index.jsx', '--outfile', 'again.mjs', '--packages=external']);
  const said = await Promise.all(['own/esm/index.js', 'again.mjs'].map((file) => run(root, process.execPath, ['use.mjs', 'import', join(root, file)])));
  check('and works once it is built', again.code === 0 && said[0].output === said[1].output, `${again.output}\n${said.map((s) => s.output).join('\n')}`);
};
/** The same options given to `rspack()` and to `rkp()` by a program. */
const code = async () => {
  const root = join(dir, 'code');
  const files = {
    'package.json': '{ "type": "module" }', 'src/index.js': `import './a.css';\nimport text from './t.txt';\nimport('./later.js').then((m) => (globalThis.ready = [NAME, text, m.default].join()));`,
    'src/later.js': 'export default 5;', 'src/first.js': 'globalThis.first = 1;', 'src/a.css': 'b { color: red; }', 'src/t.txt': 'text', 'src/bad.js': "import './nothing.js';",
    'use.mjs': `import { createRequire } from 'node:module';
import fs from 'node:fs';
import path from 'node:path';
const [who, from] = process.argv.slice(2);
const b = who === 'rkp' ? (await import(from)).rkp : (await import(from)).rspack;
const say = (name, ...what) => console.log(name, JSON.stringify(what));
const run = (compiler) => new Promise((done, fail) => compiler.run((error, stats) => (error ? fail(error) : done(stats))));
const context = import.meta.dirname;
const one = (more) => ({ mode: 'production', context, entry: './src/later.js', ...more, output: { path: path.join(context, who), ...more?.output } });
const compiler = b(one({
  entry: { main: './src/index.js', two: ['./src/first.js', './src/later.js'] }, output: { filename: 'js/[name].[contenthash:8].js' },
  module: { rules: [{ test: /\\.txt$/, type: 'asset/source' }, { test: /\\.css$/, type: 'css' }] },
  plugins: [new b.DefinePlugin({ NAME: '"name"' }), new b.HtmlRspackPlugin({ title: 'Mine' }), { apply(c) { c.hooks.thisCompilation.tap('mine', (k) => k.hooks.processAssets.tap('mine', () => k.emitAsset('mine.txt', new b.sources.RawSource('mine')))); } }],
}));
const order = [];
for (const name of ['beforeRun', 'run', 'compile', 'thisCompilation', 'make', 'finishMake', 'afterCompile', 'emit', 'afterEmit', 'done', 'afterDone', 'shutdown']) compiler.hooks[name].tap('test', () => void order.push(name));
const stats = await run(compiler);
await new Promise((done) => compiler.close(done));
say('hooks', order);
const json = stats.toJson({ all: true });
say('result', stats.hasErrors(), stats.hasWarnings(), Object.keys(json.entrypoints), stats.compilation.getAssets().map((a) => a.name.replace(/\\.\\w{8}\\./, '.')).filter((name) => /main|two|html|txt/.test(name) && !/two.*css/.test(name)).sort());
say('written', stats.compilation.getAssets().every((a) => fs.existsSync(path.join(context, who, a.name))));
const failing = await run(b(one({ entry: './src/bad.js', mode: 'development' })));
say('an error', failing.hasErrors(), failing.toJson({ all: true }).errors.length, /nothing/.test(failing.toJson({ all: true }).errors[0].message));
await new Promise((done) => b([one({ name: 'a', output: { path: path.join(context, who + '-a') } }), one({ name: 'b', dependencies: ['a'], output: { path: path.join(context, who + '-b') } })], (error, both) => { say('two', !error, both.stats.map((s) => s.compilation.compiler.name), both.toJson({ all: true }).children.map((c) => c.assets.map((a) => a.name))); done(); }));
const watched = path.join(context, 'src', who + '.js');
fs.writeFileSync(watched, 'console.log("first")');
const watcher = b(one({ entry: watched, mode: 'development', output: { path: path.join(context, who + '-w') } }));
// (How often it is told may differ: a file that was just written may be built twice.)
const writes = async (word) => { for (const stop = Date.now() + 8000; Date.now() < stop; await new Promise((done) => setTimeout(done, 20))) if (told > 0 && fs.readFileSync(path.join(context, who + '-w', 'main.js'), 'utf8').includes(word)) return true; return false; };
let told = 0;
let wrong = 0;
const watching = watcher.watch({}, (error, stats) => { told++; if (error || stats.hasErrors()) wrong++; });
const first = await writes('first');
fs.writeFileSync(watched, 'console.log("second")');
say('watched', first, await writes('second'), wrong);
await new Promise((done) => watching.close(done));
await new Promise((done) => watcher.close(done));`,
  };
  for (const [file, text] of Object.entries(files)) {
    mkdirSync(dirname(join(root, file)), { recursive: true });
    writeFileSync(join(root, file), text);
  }
  const core = pathToFileURL(createRequire(realpathSync(join(modules, '@rsbuild', 'core', 'package.json'))).resolve('@rspack/core')).href;
  const own = await run(root, process.execPath, ['use.mjs', 'rspack', core]);
  const pack = await run(root, process.execPath, ['use.mjs', 'rkp', pathToFileURL(join(repository, 'npm', 'pack', 'index.js')).href], { RATHKIT_PACK_BIN: bin });
  check('rkp(options) does in a program what rspack(options) does', own.code === 0 && own.output.includes('watched') && own.output === pack.output, `\n--- rspack\n${own.output}\n--- rkp\n${pack.output}`);
};
const waiting = Object.keys(projects);
await Promise.all([native(), code(), library(), ...[1, 2, 3].map(async () => { for (let name; (name = waiting.shift()); ) await build(name); })]);

// The names of the output: a folder for each kind of file, chunks that are loaded later apart from the others.
{
  const names = (who) => (existsSync(join(dir, 'react', who)) ? readdirSync(join(dir, 'react', who), { recursive: true }) : []).map(String).map((f) => f.replaceAll('\\', '/')).filter((f) => /^static\/.*\.(js|css)$/.test(f));
  const folders = (who) => [...new Set(names(who).map((f) => dirname(f)))].sort().join(' ');
  check('files are in the same folders', folders('own') !== '' && folders('own') === folders('pack'), `${folders('own')} | ${folders('pack')}`);
  check('and have a hash of the same length', names('pack').length > 0 && names('pack').every((f) => /\.\w{10}\.(js|css)$/.test(f)), names('pack').join(' '));
}

const kind = browserKind();
const browser = findBrowser(kind);
if (!browser) console.log(`rsbuild: no ${kind} browser found (see tools/lib/browsers.mjs); the pages are not compared`);
const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml' };
let served = '';
const server = createServer((request, response) => {
  const name = decodeURIComponent(request.url.split('?')[0]);
  const file = join(served, name === '/' ? 'index.html' : name);
  if (!file.startsWith(served) || !existsSync(file)) return response.writeHead(404).end();
  response.writeHead(200, { 'content-type': types[extname(file)] ?? 'text/plain', 'cache-control': 'no-store' }).end(readFileSync(file));
});
await new Promise((done) => server.listen(0, '127.0.0.1', done));
const show = browser ? await openBrowser(kind, browser) : null;
const errors = [];
show?.onEvent((e) => {
  if (e.url?.endsWith('/favicon.ico')) return; // some browsers ask for one
  if (e.type === 'exception' || (e.type === 'console' && e.level === 'error') || (e.type === 'response' && e.status >= 400)) errors.push(JSON.stringify(e).slice(0, 400));
});
const state = `(() => { if (!globalThis.ready) return null; const h = document.querySelector('h1');
  return [document.title, document.body.innerText, getComputedStyle(document.body).color, h && getComputedStyle(h).color + getComputedStyle(h).fontSize, [...document.styleSheets].reduce((n, s) => n + s.cssRules.length, 0) + ' rules'].join('\\n'); })()`;
for (const name of show ? Object.keys(projects) : []) {
  for (const page of pagesOf[name] ?? ['/']) {
    const said = [];
    for (const who of ['own', 'pack', 'exec']) {
      served = join(dir, name, who);
      errors.length = 0;
      await show.navigate(`http://127.0.0.1:${server.address().port}${page}`);
      let got = null;
      for (const stop = Date.now() + 10000; Date.now() < stop && got === null; await new Promise((r) => setTimeout(r, 30))) got = await show.evaluate(state).catch(() => null);
      said.push(got === null ? `nothing\n${errors.join('\n')}` : got);
      check(`${name}${page}: the page of ${who} works`, got !== null && errors.length === 0, errors.join('\n'));
    }
    check(`${name}${page}: the pages are the same`, said[0] === said[1], `\n--- Rsbuild\n${said[0]}\n--- Pack\n${said[1]}`);
    check(`${name}${page}: the page of its own command is the same`, said[0] === said[2], `\n--- Rsbuild\n${said[0]}\n--- rkp exec\n${said[2]}`);
  }
}

// The development server: the same pages as Rsbuild's own, a change that reaches the page, and the settings and hooks of the server.
const ports = await Promise.all(Array.from({ length: 3 * Object.keys(projects).length + 2 }, () => new Promise((done) => { const s = createServer().listen(0, '127.0.0.1', () => { const { port } = s.address(); s.close(() => done(port)); }); })));
const started = [];
const start = async (cwd, command, args, port) => {
  const { NODE_ENV: _, ...env } = process.env;
  const child = spawn(command, args, { cwd, env: { ...env, NO_COLOR: '1' } });
  const own = { child, port, output: '', closed: new Promise((done) => child.once('close', done)) };
  for (const stream of [child.stdout, child.stderr]) stream.setEncoding('utf8').on('data', (text) => (own.output += text));
  started.push(own);
  for (const stop = Date.now() + 20000; Date.now() < stop && child.exitCode === null; await new Promise((r) => setTimeout(r, 50))) {
    const answer = await fetch(`http://localhost:${port}/`, { headers: { accept: 'text/html' } }).catch(() => null);
    if (answer?.ok && (await answer.text()).includes('<script')) break;
  }
  return own;
};
const serving = new Map();
await Promise.all(Object.keys(projects).map(async (name) => {
  const chosen = name === 'environments' ? ['--environment', 'web'] : [];
  const [a, b, c] = [ports.pop(), ports.pop(), ports.pop()];
  // (Not at the same time: hooks of a project write the same file.)
  const own = await start(join(dir, name), process.execPath, [rsbuild, 'dev', '--port', String(a), ...chosen], a);
  const pack = await start(join(dir, name), bin, ['serve', '--config', 'rsbuild.config.mjs', '--port', String(b), ...chosen], b);
  serving.set(name, [own, pack, await start(join(dir, name), bin, ['exec', 'rsbuild', 'dev', '--port', String(c), ...chosen], c)]);
}));
const seen = async (expression, wanted = (value) => value !== null) => {
  let got = null;
  for (const stop = Date.now() + 10000; Date.now() < stop && !wanted(got); await new Promise((r) => setTimeout(r, 30))) got = await show.evaluate(expression).catch(() => null);
  return got;
};
for (const name of show ? Object.keys(projects) : []) {
  for (const page of pagesOf[name] ?? ['/']) {
    const said = [];
    for (const { port, output } of serving.get(name)) {
      errors.length = 0;
      await show.navigate(`http://localhost:${port}${page}`);
      said.push((await seen(state)) ?? `nothing\n${errors.join('\n')}\n${output}`);
    }
    check(`${name}${page}: the pages of the development servers are the same`, !said[0].startsWith('nothing') && said.every((one) => one.replaceAll('rgb(4,5,6)', '#040506') === said[0]), `\n--- Rsbuild\n${said[0]}\n--- Pack\n${said[1]}\n--- rkp exec\n${said[2]}`);
  }
  const style = Object.keys(projects[name]).find((file) => projects[name][file] === base);
  if (!style) continue;
  for (const [who, wanted] of [['rkp exec', '3, 2, 1'], ['rkp serve', '4, 2, 1']]) {
    const { port, output } = serving.get(name)[who === 'rkp exec' ? 2 : 1];
    if (who === 'rkp serve') await show.navigate(`http://localhost:${port}/`), await seen(state);
    writeFileSync(join(dir, name, style), base.replace('1, 2, 3', wanted));
    const color = await seen('getComputedStyle(document.body).color', (value) => value === `rgb(${wanted})`);
    check(`${name}: a change reaches the page of ${who}`, color === `rgb(${wanted})`, `${color}\n${output}`);
  }
}
{
  const root = join(dir, 'server');
  const [target, given] = [ports.pop(), ports.pop()];
  const behind = createServer((request, response) => response.writeHead(200, { 'content-type': 'text/plain' }).end(`${request.url} ${request.headers['x-added']}`)).listen(target, '127.0.0.1');
  const files = {
    'package.json': '{ "type": "module" }', 'src/index.js': 'globalThis.ready = true;', 'static/one.txt': 'one', 'public/two.txt': 'two',
    'rsbuild.config.mjs': `const plugin = { name: 'trial', setup(api) {
  api.modifyRsbuildConfig((config, { mergeRsbuildConfig }) => mergeRsbuildConfig(config, { server: { headers: { 'x-plugin': 'yes' } } }));
  for (const name of ['onBeforeBuild', 'onAfterBuild', 'onAfterDevCompile', 'onCloseDevServer']) api[name](() => console.log('CALLED ' + name));
  api.onAfterStartDevServer(({ port, routes }) => console.log('CALLED started ' + port + ' ' + JSON.stringify(routes)));
  api.onBeforeStartDevServer(({ server }) => { server.middlewares.use('/of-plugin', (_, response) => response.end('plugin')); return () => console.log('CALLED after'); });
} };
export default { plugins: [plugin], server: { port: ${given}, headers: { 'x-own': 'own' }, publicDir: [{ name: 'static' }, { name: 'public' }], setup: ({ server, action }) => { server.middlewares.use('/of-setup', (_, response) => response.end(action)); },
  proxy: [{ pathFilter: ['/api', '/more'], target: 'http://127.0.0.1:${target}', pathRewrite: { '^/api': '/real' }, on: { proxyReq: (request) => request.setHeader('x-added', 'added') } }] } };`,
  };
  for (const [file, text] of Object.entries(files)) {
    mkdirSync(dirname(join(root, file)), { recursive: true });
    writeFileSync(join(root, file), text);
  }
  const own = await start(root, bin, ['serve', '--config', 'rsbuild.config.mjs'], given);
  const get = async (path) => { const answer = await fetch(`http://localhost:${given}${path}`).catch(() => null); return answer ? `${answer.status} ${answer.headers.get('x-own')} ${answer.headers.get('x-plugin')} ${await answer.text()}` : 'no answer'; };
  for (const [path, wanted] of [['/one.txt', '200 own yes one'], ['/two.txt', '200 own yes two'], ['/of-setup', '200 null null dev'], ['/of-plugin', '200 null null plugin'], ['/api/x', '200 null null /real/x added'], ['/more/y', '200 null null /more/y added']]) {
    const got = await get(path);
    check(`the server's ${path}`, got === wanted, `${got}\n${own.output}`);
  }
  own.child.kill('SIGINT');
  await own.closed;
  const called = own.output.match(/CALLED .*/g) ?? [];
  // (A process on Windows is ended without being told.)
  const wanted = ['CALLED after', `CALLED started ${given} [{"entryName":"index","pathname":"/"}]`, 'CALLED onAfterDevCompile', ...(process.platform === 'win32' ? [] : ['CALLED onCloseDevServer'])];
  check('the hooks around the server', called.join('\n') === wanted.join('\n'), own.output);
  behind.close();
}
for (const { child } of started) child.kill();
await Promise.all(started.map(({ closed }) => closed));
await show?.close();
server.close();
console.log(failed ? `${failed} of ${checks} checks failed (${dir})` : `all ${checks} Rsbuild checks pass`);
if (!failed) try { rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch {} // Windows may still hold a file of a process that just ended
process.exit(failed ? 1 : 0);
