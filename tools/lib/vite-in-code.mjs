// Programs that use Vite's functions, for tools/run-in-code.mjs: each is run with `vite` itself and with one whose functions are `rkp(…)`, and has to say
// the same.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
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
    const plugin = { name: 'own', config: (config, env) => void said.push(env.command, env.mode), configResolved: (config) => void said.push(config.base, config.build.outDir, config.root === dir), buildStart: () => void said.push('start'), resolveId: (id) => (id === 'virtual:x' ? '\0x' : undefined), load: (id) => (id === '\0x' ? 'export default "virtual"' : undefined), transform: (code, id) => (/[\\/]name\.ts$/.test(id) ? code.replace(/(['"])name\1/, '"changed"') : undefined), generateBundle(options, bundle) { said.push(options.format, Object.keys(bundle).length); this.emitFile({ type: 'asset', fileName: 'own.txt', source: 'own' }); }, writeBundle: () => void said.push('written'), closeBundle: () => void said.push('closed'), transformIndexHtml: (html) => html.replace('<title>a', '<title>b') };
    await v.build({ root: dir, mode: 'staging', plugins: [plugin], ...quiet });
    const html = fs.readFileSync(path.join(dir, 'from-file/index.html'), 'utf8');
    const script = fs.readdirSync(path.join(dir, 'from-file/assets')).filter((name) => name.endsWith('.js')).map((name) => fs.readFileSync(path.join(dir, 'from-file/assets', name), 'utf8')).join('');
    return [said, /src="\/app\/assets\//.test(html), /<title>b/.test(html), /changed/.test(script), /buildstaging/.test(script), fs.readFileSync(path.join(dir, 'from-file/own.txt'), 'utf8')];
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
};

export const viteCases = (page) => Object.fromEntries(Object.entries(programs).map(([title, program]) => [title, { files, use: async ({ own }, dir) => (await program(own, fs.realpathSync.native(dir), page)).map((one) => JSON.stringify(one)).join('\n').replaceAll(fs.realpathSync.native(dir), 'DIR') }]));
