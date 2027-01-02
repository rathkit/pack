// Programs that use Vite's functions, for tools/run-in-code.mjs: each is run with `vite` itself and with one whose functions are `rkp(…)`, and has to say
// the same.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { stripVTControlCharacters } from 'node:util';

const files = {
  'index.html': '<!doctype html><html><head><title>a</title></head><body><script type="module" src="/src/main.js"></script></body></html>\n',
  'src/main.js': "import { name } from './name.ts';\nimport './a.css';\nimport image from './big.svg?url';\ndocument.title = [name, import.meta.env.MODE, import.meta.env.VITE_OWN, NAME, image.length > 5].join();\nimport('./lazy.js').then((m) => m.default());\n",
  'src/name.ts': "export const name: string = 'name';\n",
  'src/lazy.js': "export default () => { document.body.append('lazy'); };\n",
  'src/a.css': 'body { color: red }\n',
  'src/big.svg': `<svg xmlns="http://www.w3.org/2000/svg">${'<g/>'.repeat(3000)}</svg>`,
  'src/lib.js': "import path from 'node:path';\nexport const own = (a) => [a, typeof path.join].join();\nexport default 5;\n",
  'src/server.js': "import { name } from './name.ts';\nimport fs from 'node:fs';\nexport const render = () => [name, typeof fs.readFileSync, import.meta.env.SSR].join();\n",
  'src/bad.js': "import './nothing.js';\n",
  'public/robots.txt': 'all\n',
  '.env': 'VITE_OWN=from-env\n',
};
const quiet = { logLevel: 'silent' };
const inside = (dir) => fs.readdirSync(dir, { recursive: true, withFileTypes: true }).filter((one) => one.isFile()).map((one) => path.relative(dir, path.join(one.parentPath, one.name)).replaceAll('\\', '/').replace(/-[\w-]{8}\./, '-HASH.')).filter((name) => !/^rolldown-runtime/.test(name)).sort();
const plain = (name) => name.replace(/-[\w-]{8}\./, '-HASH.');
// (Pack writes a source map for style sheets as well, and Vite a file of helpers for CommonJS. What the files of one build call the things they share is their own.)
const shape = ({ output }) => output.filter((file) => !/\.css\.map$|^rolldown-runtime/.test(file.fileName)).map((file) => [file.type, plain(file.fileName), file.type === 'chunk' ? [file.isEntry, file.isDynamicEntry, file.name, file.isEntry || file.isDynamicEntry ? file.exports : [], file.dynamicImports.map(plain), typeof file.code] : [file.names ?? [], typeof file.source === 'string']]).sort((a, b) => (a[1] < b[1] ? -1 : 1));
const caught = (call) => Promise.resolve().then(call).then(() => 'went well', (error) => Object.assign(error, { message: stripVTControlCharacters(error.message) }));
const run = (dir, text, more = ['--input-type=module']) => { const { stdout, stderr } = spawnSync(process.execPath, [...more, '-e', text], { cwd: dir, encoding: 'utf8' }); return (stdout + stderr.split('\n').filter((line) => /Error/.test(line)).join()).trim(); };
const until = async (true_) => { for (const end = Date.now() + 9000; Date.now() < end; await new Promise((done) => setTimeout(done, 20))) if (true_()) return true; return false; };

const programs = {
  'an app': async (v, dir, page) => {
    const result = await v.build({ root: dir, configFile: false, define: { NAME: '"defined"' }, ...quiet });
    return [shape(result), inside(path.join(dir, 'dist')), await page(path.join(dir, 'dist'), 'document.title + document.body.innerText.trim()', 'lazy')];
  },
  'an app in memory': async (v, dir) => {
    const result = await v.build({ root: dir, configFile: false, define: { NAME: '1' }, build: { write: false, minify: false, sourcemap: true }, ...quiet });
    return [shape(result), fs.existsSync(path.join(dir, 'dist')), result.output.filter((file) => file.type === 'chunk').map((file) => [!!file.map, typeof file.map?.mappings])];
  },
  'the configuration of the project, and plugins': async (v, dir) => {
    fs.writeFileSync(path.join(dir, 'vite.config.js'), "export default ({ command, mode }) => ({ base: '/app/', define: { NAME: JSON.stringify(command + mode) }, build: { outDir: 'from-file' } });\n");
    const said = [];
    const plugin = { name: 'own', config: (config, env) => void said.push(env.command, env.mode), configResolved: (config) => void said.push(config.base, config.build.outDir, config.root === dir), buildStart: () => void said.push('start'), resolveId: (id) => (id === 'virtual:x' ? '\0x' : undefined), load: (id) => (id === '\0x' ? 'export default "virtual"' : undefined), transform: (code, id) => (id.endsWith('/name.ts') ? code.replace(/(['"])name\1/, '"changed"') : undefined), generateBundle(options, bundle) { said.push(options.format, Object.keys(bundle).length); this.emitFile({ type: 'asset', fileName: 'own.txt', source: 'own' }); }, writeBundle: () => void said.push('written'), closeBundle: () => void said.push('closed'), transformIndexHtml: (html) => html.replace('<title>a', '<title>b') };
    await v.build({ root: dir, mode: 'staging', plugins: [plugin], ...quiet });
    const html = fs.readFileSync(path.join(dir, 'from-file/index.html'), 'utf8');
    const script = fs.readdirSync(path.join(dir, 'from-file/assets')).filter((name) => name.endsWith('.js')).map((name) => fs.readFileSync(path.join(dir, 'from-file/assets', name), 'utf8')).join('');
    return [said, /src="\/app\/assets\//.test(html), /<title>b/.test(html), /changed/.test(script), /buildstaging/.test(script), fs.readFileSync(path.join(dir, 'from-file/own.txt'), 'utf8')];
  },
  'the names in a CSS module': async (v, dir) => {
    fs.mkdirSync(path.join(dir, 'src/parts'), { recursive: true });
    fs.writeFileSync(path.join(dir, 'src/parts/my-card.module.css'), '@value main-color: red;\n.card-box { composes: base from "../base.module.css"; color: main-color; animation: turn-it 1s }\n.Big_Title2 { top: 0 }\n:global(.left) .card-box { top: 1px }\n@keyframes turn-it { to { top: 0 } }\n');
    fs.writeFileSync(path.join(dir, 'src/base.module.css'), '.base { left: 0 }\n');
    fs.writeFileSync(path.join(dir, 'src/names.js'), "import * as all from './parts/my-card.module.css';\nconsole.log(JSON.stringify(all.default));\n");
    const answers = [];
    const calls = [];
    for (const modules of [{ generateScopedName: '[name]__[local]' }, { generateScopedName: '[folder]-[local]_[hash:base64:5]', localsConvention: 'camelCase' }, { generateScopedName: (name, file, css) => { calls.push([name, path.basename(file), css.length > 10]); return `own-${name}`; }, localsConvention: 'camelCaseOnly' },
      { generateScopedName: '[path][local]', localsConvention: 'dashesOnly' }, { generateScopedName: '[local]', localsConvention: (name) => `${name}!` }, { generateScopedName: '2[local]' }]) {
      const { output } = await v.build({ root: dir, configFile: false, css: { modules }, build: { write: false, minify: false, rollupOptions: { input: path.join(dir, 'src/names.js') } }, ...quiet });
      const css = String(output.find((file) => file.fileName.endsWith('.css')).source);
      const hidden = (whole) => hash(whole.replace(/[\w-]*case-\w{6}/g, 'DIR'));
      const hash = (text) => (/hash/.test(modules.generateScopedName) ? text.replace(/_[\w-]{5}(?![\w-])/g, '_HASH') : text);
      const said = JSON.parse(run(dir, output.find((file) => file.type === 'chunk').code));
      answers.push(Object.entries(said).sort(([a], [b]) => (a < b ? -1 : 1)).map(([name, value]) => [name, hidden(value)]), [...new Set(hidden(css).match(/\.[a-zA-Z_][\w-]*/g))].sort());
    }
    return [...answers, [...new Set(calls.map((one) => one.join()))].sort()];
  },
  'the browsers a style sheet is for': async (v, dir) => {
    fs.writeFileSync(path.join(dir, 'src/a.css'), '.a { & .b { top: 0 } } @media (width >= 600px) { .c { top: 1px } } .d { user-select: none }\n');
    const answers = [];
    for (const build of [{}, { target: 'chrome80' }, { target: 'esnext' }, { target: 'esnext', cssTarget: 'chrome100' }]) {
      const { output } = await v.build({ root: dir, configFile: false, define: { NAME: '1' }, build: { write: false, ...build }, ...quiet });
      const css = String(output.find((file) => file.fileName.endsWith('.css')).source);
      answers.push([/\.a \.b/.test(css), /min-width/.test(css), /-webkit-user-select/.test(css)]);
    }
    return answers;
  },
  'a library in two formats': async (v, dir) => {
    const result = await v.build({ root: dir, configFile: false, publicDir: false, build: { lib: { entry: 'src/lib.js', name: 'Own', formats: ['es', 'cjs'], fileName: 'own' }, rolldownOptions: { external: ['node:path'] } }, ...quiet });
    return [Array.isArray(result), result.map(shape), inside(path.join(dir, 'dist')), run(dir, `import five, { own } from './dist/${fs.existsSync(path.join(dir, 'dist/own.mjs')) ? 'own.mjs' : 'own.js'}'; console.log(own(1), five)`), run(dir, "const own = require('./dist/own.js'); console.log(own.own(2), own.default)", ['--input-type=commonjs'])];
  },
  'a library with a name, styles and the default formats': async (v, dir) => {
    fs.writeFileSync(path.join(dir, 'package.json'), '{"name":"@scope/thing","type":"module"}');
    fs.writeFileSync(path.join(dir, 'src/styled.js'), "import './a.css';\nimport img from './big.svg';\nimport { join } from 'path-like';\nimport * as all from '@x/all-of-it';\nexport const own = () => [join, all.b, img.slice(0, 15)].join();\n");
    const options = (more) => ({ root: dir, configFile: false, publicDir: false, ...quiet, build: { emptyOutDir: false, rolldownOptions: { external: ['path-like', '@x/all-of-it'], output: { globals: { 'path-like': 'PathLike' } } }, ...more } });
    const result = await v.build(options({ lib: { entry: 'src/styled.js', name: 'Thing.own' } }));
    const script = await v.build(options({ outDir: 'script', lib: { entry: 'src/styled.js', name: 'Thing', formats: ['iife'], fileName: (format, name) => `${name}-${format}.js`, cssFileName: 'look' } }));
    const page = (file, name) => run(dir, `const c = { PathLike: { join: 'j' }, _x_all_of_it: { b: 'b' } }; const vm = require('vm'); vm.runInNewContext(require('fs').readFileSync('${file}', 'utf8') + ';this.r = ${name}.own()', c); console.log(c.r)`, ['--input-type=commonjs']);
    return [result.map(shape), inside(path.join(dir, 'dist')), page('dist/thing.umd.cjs', 'Thing.own'), script.map(shape), inside(path.join(dir, 'script')), page('script/styled-iife.js', 'Thing')];
  },
  'a library with two entries': async (v, dir) => {
    const result = await v.build({ root: dir, configFile: false, publicDir: false, ...quiet, build: { lib: { entry: { one: 'src/lib.js', 'deep/two': 'src/server.js' } }, rolldownOptions: { external: /^node:/ } } });
    const wrong = await caught(() => v.build({ root: dir, configFile: false, ...quiet, build: { write: false, lib: { entry: ['src/lib.js', 'src/name.ts'], formats: ['umd'], name: 'A' } } }));
    await v.build({ root: dir, configFile: false, publicDir: false, ...quiet, build: { outDir: 'single', lib: { entry: 'src/lazy.js', name: 'Lazy', formats: ['cjs', 'umd', 'iife'], fileName: 'lazy' } } });
    const nameless = await caught(() => v.build({ root: dir, configFile: false, ...quiet, build: { write: false, lib: { entry: 'src/lib.js' } } }));
    return [result.map(shape), inside(path.join(dir, 'dist')), wrong.message, nameless.message, run(dir, "console.log(typeof require('./single/lazy.js'), typeof require('./single/lazy.umd.js')); const c = {}; for (const f of ['umd', 'iife']) require('vm').runInNewContext(require('fs').readFileSync(`./single/lazy.${f}.js`, 'utf8') + ';this.r = typeof Lazy', c), console.log(c.r)", ['--input-type=commonjs'])];
  },
  'two pages, and two outputs': async (v, dir, page) => {
    fs.mkdirSync(path.join(dir, 'admin'));
    fs.writeFileSync(path.join(dir, 'admin/index.html'), '<!doctype html><html><head><title>a</title></head><body><script type="module" src="./own.js"></script></body></html>\n');
    fs.writeFileSync(path.join(dir, 'admin/own.js'), "import { name } from '../src/name.ts';\ndocument.title = name + location.pathname.length;\nexport const unused = 1;\n");
    const input = { main: path.join(dir, 'index.html'), 'the/admin': path.join(dir, 'admin/index.html') };
    const pages = await v.build({ root: dir, configFile: false, define: { NAME: '1' }, base: './', ...quiet, build: { rolldownOptions: { input } } });
    const outputs = await v.build({ root: dir, configFile: false, publicDir: false, ...quiet, build: { outDir: 'two', minify: false, rolldownOptions: { input: 'src/lazy.js', preserveEntrySignatures: 'strict', output: [{ format: 'es', entryFileNames: '[name].[format].js' }, { format: 'cjs', entryFileNames: '[name].[format].js' }] } } });
    return [shape(pages).filter(([type, name]) => type === 'chunk' || name.endsWith('.html')).map(([type, name, more]) => [type, name, type === 'chunk' && more.slice(0, 4)]), inside(path.join(dir, 'dist')).filter((name) => !name.endsWith('.js')), await page(path.join(dir, 'dist/admin'), 'document.title', 'name'), outputs.map(shape), inside(path.join(dir, 'two'))];
  },
  'for a server': async (v, dir) => {
    const result = await v.build({ root: dir, configFile: false, build: { ssr: 'src/server.js', outDir: 'server' }, ...quiet });
    return [shape(result), inside(path.join(dir, 'server')), run(dir, "import { render } from './server/server.mjs'; console.log(render())")];
  },
  'an error, and a build beside it': async (v, dir) => {
    const one = (input, outDir) => v.build({ root: dir, configFile: false, build: { outDir, rolldownOptions: { input } }, ...quiet });
    const [bad, good] = await Promise.all([caught(() => one('src/bad.js', 'bad')), one('src/lazy.js', 'good')]);
    return [bad instanceof Error, /nothing\.js/.test(bad.message), good.output.length, fs.existsSync(path.join(dir, 'bad'))];
  },
  'a builder': async (v, dir) => {
    const builder = await v.createBuilder({ root: dir, configFile: false, define: { NAME: '1' }, environments: { ssr: { build: { outDir: 'dist/ssr', rolldownOptions: { input: 'src/server.js' } } } }, ...quiet });
    const names = Object.keys(builder.environments);
    await builder.buildApp();
    return [names, builder.config.root === dir, Object.values(builder.environments).map((one) => one.isBuilt), inside(path.join(dir, 'dist')), run(dir, "import { render } from './dist/ssr/server.mjs'; console.log(render())")];
  },
  // (`rollupOptions` and `rolldownOptions` are one setting. A framework says the names of its files by the older name, in a project that says something by the newer.)
  'options of Rollup and of Rolldown together': async (v, dir) => {
    fs.writeFileSync(path.join(dir, 'vite.config.mjs'), "export default { build: { rolldownOptions: { onwarn() {} } } };\n");
    const framework = { name: 'framework', config: () => ({ environments: { client: { build: { rollupOptions: { input: 'src/lazy.js', output: { entryFileNames: 'own/[name].js' } } } }, ssr: { build: { outDir: 'dist/ssr', rollupOptions: { input: 'src/server.js', output: { entryFileNames: 'index.js' } } } } } }) };
    // (How often the hooks are called is not compared: Vite reads the configuration again for each environment.)
    const seen = new Set();
    const later = { name: 'later', config: (config) => { seen.add(['config', typeof config.build.rollupOptions?.onwarn, typeof config.build.rolldownOptions?.onwarn].join()); config.build.rollupOptions = { ...config.build.rollupOptions, treeshake: true }; }, configResolved: ({ build }) => void seen.add(['resolved', typeof build.rollupOptions.onwarn, build.rollupOptions.treeshake, build.rolldownOptions.treeshake].join()) };
    const builder = await v.createBuilder({ root: dir, plugins: [framework, later], ...quiet });
    await builder.buildApp();
    return [[...seen], inside(path.join(dir, 'dist')), run(dir, "import { render } from './dist/ssr/index.js'; console.log(render())")];
  },
  'watching': async (v, dir) => {
    fs.writeFileSync(path.join(dir, 'src/lazy.js'), "document.body.append('lazy');\n");
    const watcher = await v.build({ root: dir, configFile: false, publicDir: false, build: { watch: {}, minify: false, rolldownOptions: { input: 'src/lazy.js', output: { entryFileNames: 'o.js' } } }, ...quiet });
    const events = [];
    watcher.on('event', (event) => { if (events.at(-1) !== event.code) events.push(event.code); if (event.code === 'BUNDLE_END') event.result?.close?.(); });
    const has = (word) => until(() => { try { return fs.readFileSync(path.join(dir, 'dist/o.js'), 'utf8').includes(word); } catch { return false; } });
    const first = await has('lazy');
    await until(() => events.includes('END'));
    fs.writeFileSync(path.join(dir, 'src/lazy.js'), "document.body.append('again');\n");
    const second = await has('again');
    await until(() => events.filter((code) => code === 'END').length > 1);
    await watcher.close();
    return [typeof watcher.on, first, second, events.slice(0, 4)];
  },
  'the development server': async (v, dir, { visit }) => {
    fs.writeFileSync(path.join(dir, 'src/main.js'), "import { name } from './name.ts';\nimport './a.css';\nimport image from './big.svg';\nimport own from 'virtual:own';\nconst show = (value) => { document.title = [value, own, import.meta.env.MODE, import.meta.env.DEV, import.meta.env.VITE_OWN, NAME].join(); };\nshow(name);\nglobalThis.loads = (globalThis.loads ?? 0) + 1;\nimport('./lazy.js').then((m) => m.default());\nfetch(image).then((r) => r.text()).then((text) => { globalThis.image = text.length; });\nfetch('/api/one').then((r) => r.text()).then((text) => { globalThis.api = text; });\nif (import.meta.hot) { import.meta.hot.accept('./name.ts', (m) => show(m.name)); import.meta.hot.on('own:hello', (data) => { globalThis.hello = data; import.meta.hot.send('own:back', data + 1); }); }\n");
    const said = [];
    let back;
    const plugin = {
      name: 'own', configResolved: (config) => void said.push(config.command, config.server.hmr !== false), buildStart: () => void said.push('start'), closeBundle: () => void said.push('end'),
      resolveId: (id) => (id === 'virtual:own' ? '\0own' : null), load: (id) => (id === '\0own' ? "export default 'own'" : null),
      transform: (code, id) => (id.endsWith('lazy.js') ? code.replace('lazy', 'changed') : null),
      transformIndexHtml: (html, { path: url, originalUrl, server }) => html.replace('</body>', `<i>${url} ${originalUrl} ${typeof server.listen}</i></body>`),
      configureServer(server) {
        server.middlewares.use('/api', (req, res) => res.end(`api ${req.url}`));
        server.ws.on('own:back', (data) => { back = data; });
        return () => void server.middlewares.use('/after', (_req, res) => res.end('after'));
      },
      hotUpdate({ file, modules, type }) { if (this.environment.name === 'client') said.push([path.basename(file), modules.map(({ id }) => path.basename(id)), type]); },
    };
    const server = await v.createServer({ root: dir, configFile: false, define: { NAME: '"defined"' }, plugins: [plugin], server: { port: 0, host: '127.0.0.1', headers: { 'x-own': 'yes' } }, ...quiet });
    await server.listen();
    const { port } = server.httpServer.address();
    const at = `http://127.0.0.1:${port}`;
    const get = (url, headers = {}) => new Promise((done) => http.get(at + url, { headers }, async (r) => { let text = ''; for await (const part of r) text += part; done([r.statusCode, r.headers['x-own'], text]); }));
    const look = await visit(`${at}/some/where?a=1`);
    const first = await look("document.title + '|' + document.body.innerText.replace(/\\s+/g, ' ') + '|' + globalThis.image + '|' + globalThis.api + '|' + getComputedStyle(document.body).color", 'changed', 'api /one', '12046');
    await look('globalThis.kept = 1');
    await new Promise((done) => setTimeout(done, 300));
    server.ws.send('own:hello', 7);
    const hello = await look('globalThis.hello', '7');
    await until(() => back);
    fs.writeFileSync(path.join(dir, 'src/name.ts'), "export const name: string = 'second';\n");
    const second = await look("document.title + globalThis.kept + globalThis.loads", 'second');
    fs.writeFileSync(path.join(dir, 'src/a.css'), 'body { color: blue }\n');
    await look('getComputedStyle(document.body).color', '0, 0, 255');
    // (A page that is loaded again for it would do so now.)
    await new Promise((done) => setTimeout(done, 300));
    const style = await look('getComputedStyle(document.body).color + globalThis.kept', '0, 0, 255');
    fs.writeFileSync(path.join(dir, 'src/main.js'), "document.title = 'third';\n");
    const third = await look("document.title + globalThis.kept", 'third');
    const others = [await get('/robots.txt'), (await get('/after'))[2].includes('<i>/index.html /after function</i>'), (await get('/nothing.txt'))[0], (await get('/src/server.js'))[2].includes('render')];
    const { render } = await server.ssrLoadModule('/src/server.js');
    const made = [render(), server.resolvedUrls.local[0] === `${at}/`, server.config.root === dir];
    await server.close();
    return [first, hello, back, second, style, third, others, made, said];
  },
  'what plugins do with the server': async (v, dir, { visit }) => {
    const data = path.join(dir, 'data.txt');
    const other = path.join(dir, 'other.txt');
    fs.writeFileSync(data, 'one');
    fs.writeFileSync(other, 'a');
    fs.writeFileSync(path.join(dir, 'src/main.js'), "import data from 'virtual:data';\nimport { name } from './name.ts';\nimport other from 'virtual:other';\nglobalThis.first ??= data;\ndocument.title = [data, name, other].join();\nif (import.meta.hot) import.meta.hot.accept('virtual:other', (m) => { document.title = [data, name, m.default, globalThis.kept].join(); });\n");
    let server;
    const plugin = {
      name: 'own', resolveId: (id) => (/^virtual:/.test(id) ? `\0${id}` : null), load: (id) => (/^\0virtual:/.test(id) ? `export default ${JSON.stringify(fs.readFileSync(id.endsWith('data') ? data : other, 'utf8'))}` : null),
      configureServer(made) {
        server = made;
        made.watcher.on('change', (file) => {
          if (path.basename(file) !== 'data.txt') return;
          made.moduleGraph.invalidateModule(made.moduleGraph.getModuleById('\0virtual:data'));
          made.ws.send({ type: 'full-reload' });
        });
      },
      handleHotUpdate({ file, server: own }) { if (path.basename(file) === 'other.txt') { const module = own.moduleGraph.getModuleById('\0virtual:other'); own.moduleGraph.invalidateModule(module); return [module]; } },
    };
    await v.createServer({ root: dir, configFile: false, define: { NAME: '1' }, plugins: [plugin], server: { port: 0, host: '127.0.0.1' }, ...quiet });
    await server.listen();
    const look = await visit(`http://127.0.0.1:${server.httpServer.address().port}/`);
    const said = [await look('document.title', 'one,name,a')];
    await look('globalThis.kept = 1');
    await new Promise((done) => setTimeout(done, 300));
    fs.writeFileSync(other, 'b');
    said.push(await look('document.title', ',b'));
    fs.writeFileSync(data, 'two');
    said.push(await look('document.title + globalThis.kept', 'two'));
    fs.writeFileSync(data, 'three');
    await server.reloadModule(server.moduleGraph.getModuleById('\0virtual:data'));
    said.push(await look('document.title', 'three'));
    fs.writeFileSync(path.join(dir, 'src/name.ts'), 'export const name = ;\n');
    await look('String(!!document.querySelector("vite-error-overlay") || /Build error/.test(document.body.innerText))', 'true');
    fs.writeFileSync(path.join(dir, 'src/name.ts'), "export const name = 'good';\n");
    said.push(await look('document.title', 'good'));
    await server.close();
    return said;
  },
  'React with its plugin': async (v, dir, { visit, install }) => {
    if (!install(dir, ['react', 'react-dom', '@vitejs/plugin-react'])) return ['not installed'];
    const { default: react } = await import(pathToFileURL(path.join(fs.realpathSync(path.join(dir, 'node_modules/@vitejs/plugin-react')), 'dist/index.js')).href);
    fs.writeFileSync(path.join(dir, 'src/main.js'), "import { createElement } from 'react';\nimport { createRoot } from 'react-dom/client';\nimport App from './App.tsx';\nconst root = document.createElement('div');\ndocument.body.append(root);\ncreateRoot(root).render(createElement(App));\n");
    const app = (text) => `import { useState } from 'react';\nexport default function App() {\n  const [count, set] = useState<number>(0);\n  return <button onClick={() => set(count + 1)}>${text} {count}</button>;\n}\n`;
    fs.writeFileSync(path.join(dir, 'src/App.tsx'), app('one'));
    const server = await v.createServer({ root: dir, configFile: false, plugins: [react()], server: { port: 0, host: '127.0.0.1' }, ...quiet });
    await server.listen();
    const look = await visit(`http://127.0.0.1:${server.httpServer.address().port}/`);
    const said = [await look('document.body.innerText.trim()', 'one 0')];
    await look("document.querySelector('button').click()");
    said.push(await look('document.body.innerText.trim()', 'one 1'));
    await new Promise((done) => setTimeout(done, 300));
    fs.writeFileSync(path.join(dir, 'src/App.tsx'), app('two'));
    said.push(await look('document.body.innerText.trim()', 'two'));
    await server.close();
    return said;
  },
  'a server as a middleware': async (v, dir, { visit }) => {
    const server = await v.createServer({ root: dir, configFile: false, base: '/app/', appType: 'custom', define: { NAME: '1' }, server: { middlewareMode: true, ws: false }, ...quiet });
    const front = http.createServer((req, res) => server.middlewares(req, res, async () => {
      try {
        const html = await server.transformIndexHtml(req.url, fs.readFileSync(path.join(dir, 'index.html'), 'utf8').replace('</body>', `<b>${(await server.ssrLoadModule('/src/server.js')).render()}</b></body>`));
        res.setHeader('content-type', 'text/html');
        res.end(html);
      } catch (error) { res.statusCode = 500; res.end(error.stack); }
    }));
    await new Promise((done) => front.listen(0, '127.0.0.1', done));
    const look = await visit(`http://127.0.0.1:${front.address().port}/app/`);
    const first = await look("document.title + '|' + document.body.innerText.replace(/\\s+/g, ' ') + '|' + getComputedStyle(document.body).color", 'lazy');
    await server.close();
    front.closeAllConnections();
    front.close();
    return [first, server.httpServer];
  },
  'two servers, a restart and a page that is not named': async (v, dir, { visit }) => {
    fs.writeFileSync(path.join(dir, 'about.html'), '<!doctype html><html><body><script type="module" src="/src/about.ts"></script></body></html>\n');
    fs.writeFileSync(path.join(dir, 'src/about.ts'), "import { name } from './name.ts';\ndocument.title = `about ${name}`;\n");
    fs.writeFileSync(path.join(dir, 'vite.config.js'), "export default { define: { NAME: '\"one\"' }, server: { host: '127.0.0.1' } };\n");
    const open = async () => { const server = await v.createServer({ root: dir, server: { port: 0 }, ...quiet }); await server.listen(); return server; };
    const [one, two] = await Promise.all([open(), open()]);
    const address = (server) => `http://127.0.0.1:${server.httpServer.address().port}/`;
    const title = async (url, word) => (await visit(url))('document.title', word);
    const first = [await title(address(one), 'one'), await title(address(two), 'one'), await title(`${address(one)}about.html`, 'about')];
    await two.close();
    fs.writeFileSync(path.join(dir, 'vite.config.js'), "export default { define: { NAME: '\"other\"' }, server: { host: '127.0.0.1' } };\n");
    await until(() => one.config.define.NAME === '"other"' && one.httpServer.address());
    // (The server that ends may still have taken the page's request.)
    let second = '';
    for (let i = 0; i < 3 && !second.includes('other'); i++) second = await title(address(one), 'other');
    await one.close();
    return [first, second];
  },
  'preview': async (v, dir, { visit }) => {
    await v.build({ root: dir, configFile: false, define: { NAME: '1' }, ...quiet });
    const server = await v.preview({ root: dir, configFile: false, preview: { port: 0, host: '127.0.0.1' }, ...quiet });
    const first = await (await visit(`http://127.0.0.1:${server.httpServer.address().port}/`))('document.title + document.body.innerText.trim()', 'lazy');
    await server.close();
    return [first];
  },
};

// (A server builds nothing before a page asks.)
const WITH_A_PAGE = ['the development server', 'what plugins do with the server', 'React with its plugin', 'a server as a middleware', 'two servers, a restart and a page that is not named', 'preview'];

export const viteCases = (page) => Object.fromEntries(Object.entries(programs).map(([title, program]) => [title, { files, page: WITH_A_PAGE.includes(title), use: async ({ own }, dir) => (await program(own, fs.realpathSync.native(dir), page)).map((one) => JSON.stringify(one)).join('\n').replaceAll(fs.realpathSync.native(dir), 'DIR') }]));
