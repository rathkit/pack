// Programs that use `createRsbuild` and `createRslib`, for tools/run-in-code.mjs: each is run with the package itself and with `rkp('rsbuild', …)` and
// `rkp('rslib', …)`, and has to say the same.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

const files = {
  'package.json': '{ "name": "own", "version": "1.0.0", "type": "module", "dependencies": { "outside": "1.0.0" } }\n',
  'src/index.js': "import { name } from './name.js';\nimport './a.css';\ndocument.title = [name, process.env.NODE_ENV, MADE].join();\nimport('./lazy.js').then((m) => m.default());\n",
  'src/name.js': "export const name = 'name';\nexport const unused = 'unused-text';\n",
  'src/lazy.js': "export default () => { document.body.append('lazy'); };\n",
  'src/a.css': 'body { color: rgb(1, 2, 3) }\n',
  'src/lib.js': "import out from 'outside';\nexport { name } from './name.js';\nexport default () => [out, MADE].join();\n",
  'node_modules/outside/package.json': '{ "name": "outside", "version": "1.0.0", "main": "index.cjs" }\n',
  'node_modules/outside/index.cjs': "module.exports = 'from-outside';\n",
};
const inside = (dir) => (fs.existsSync(dir) ? fs.readdirSync(dir, { recursive: true, withFileTypes: true }).filter((one) => one.isFile()).map((one) => path.relative(dir, path.join(one.parentPath, one.name)).replaceAll('\\', '/').replace(/\.[0-9a-z]{8,10}\./, '.HASH.')).sort() : []);
const kinds = (list) => [...new Set(list.map((name) => name.replace(/\/[^/]*(\.\w+)$/, '/*$1')))].sort();
const ran = (dir, text) => { const { stdout, stderr } = spawnSync(process.execPath, ['--input-type=module', '-e', text], { cwd: dir, encoding: 'utf8' }); return (stdout + stderr.split('\n').filter((line) => /Error/.test(line)).join()).trim(); };
const config = (more) => ({ logLevel: 'silent', source: { define: { MADE: '"made"' }, entry: { index: './src/index.js' } }, ...more });

const rsbuild = {
  'an app': async (create, dir, page) => {
    const instance = await create({ cwd: dir, config: config() });
    const { stats, close } = await instance.build();
    await close();
    return [stats.hasErrors(), stats.toJson({ all: false, errors: true }).errors, kinds(inside(path.join(dir, 'dist'))), await page(path.join(dir, 'dist'), 'document.title + document.body.innerText.trim() + getComputedStyle(document.body).color', 'lazy')];
  },
  'plugins and hooks of the program': async (create, dir) => {
    const said = [];
    const plugin = {
      name: 'own',
      setup(api) {
        api.modifyRsbuildConfig((given, { mergeRsbuildConfig }) => mergeRsbuildConfig(given, { output: { distPath: { root: 'changed' } } }));
        api.transform({ test: /name\.js$/ }, ({ code, resourcePath }) => { said.push(path.basename(resourcePath)); return code.replace("'name'", "'changed-name'"); });
        for (const hook of ['onBeforeBuild', 'onAfterBuild', 'onBeforeCreateCompiler', 'onAfterCreateCompiler', 'onCloseBuild']) api[hook](() => void said.push(hook));
      },
    };
    const instance = await create({ cwd: dir, config: config({ plugins: [plugin] }) });
    instance.onAfterBuild(({ stats }) => void said.push(['later', stats.hasErrors()]));
    await (await instance.build()).close();
    const all = inside(path.join(dir, 'changed')).filter((name) => name.endsWith('.js'));
    const text = fs.readdirSync(path.join(dir, 'changed/static/js'), { recursive: true, withFileTypes: true }).filter((one) => one.isFile()).map((one) => fs.readFileSync(path.join(one.parentPath, one.name), 'utf8')).join('');
    return [said, all.length > 0, text.includes('changed-name'), text.includes('unused-text'), instance.isPluginExists('own'), instance.getNormalizedConfig().output.distPath.root];
  },
  'an error': async (create, dir) => {
    fs.writeFileSync(path.join(dir, 'src/name.js'), "import './nothing.js';\nexport const name = 1;\n");
    const instance = await create({ cwd: dir, config: config() });
    return [await instance.build().then(() => 'went well', (error) => [error.name, /failed/i.test(error.message)])];
  },
  'the development server': async (create, dir, { visit }) => {
    const instance = await create({ cwd: dir, config: config({ server: { port: 0, host: '127.0.0.1' }, dev: { progressBar: false } }) });
    const { urls, port, server } = await instance.startDevServer();
    const look = await visit(`http://127.0.0.1:${port}/`);
    const first = await look('document.title + document.body.innerText.trim()', 'lazy');
    fs.writeFileSync(path.join(dir, 'src/name.js'), "export const name = 'second';\n");
    const second = await look('document.title', 'second');
    await server.close();
    return [urls.length > 0, first, second];
  },
};
const rslib = {
  'libraries in two formats': async (create, dir) => {
    const instance = await create({ cwd: dir, config: { ...config(), lib: [{ format: 'esm', syntax: 'es2021' }, { format: 'cjs', syntax: 'es2021' }], source: { define: { MADE: '"made"' }, entry: { index: './src/lib.js' } } } });
    const { stats, close } = await instance.build();
    await close();
    const use = (file) => ran(dir, `import own, * as all from './dist/${file}'; console.log(typeof own === 'function' ? own() : own.default(), (all.name ?? own.name))`);
    return [Object.keys(instance).sort(), stats.hasErrors(), inside(path.join(dir, 'dist')), use('index.js'), use('index.cjs')];
  },
  'one of the libraries, with a plugin': async (create, dir) => {
    const said = [];
    const plugin = { name: 'own', setup(api) { api.transform({ test: /name\.js$/ }, ({ code }) => { said.push('asked'); return code.replace("'name'", "'changed-name'"); }); } };
    const instance = await create({ cwd: dir, config: { ...config({ plugins: [plugin] }), lib: [{ format: 'esm', id: 'first' }, { format: 'cjs', id: 'second' }], source: { define: { MADE: '1' }, entry: { index: './src/lib.js' } } } });
    await (await instance.build({ lib: ['second'] })).close();
    return [inside(path.join(dir, 'dist')), said, ran(dir, "import own from './dist/index.cjs'; console.log(own.name)")];
  },
  'files of their own': async (create, dir) => {
    fs.rmSync(path.join(dir, 'src/index.js'));
    const instance = await create({ cwd: dir, config: { ...config(), lib: [{ format: 'esm', bundle: false }], source: { define: { MADE: '1' }, entry: { index: ['./src/lib.js', './src/name.js'] } } } });
    await (await instance.build()).close();
    return [inside(path.join(dir, 'dist')), ran(dir, "import own, { name } from './dist/lib.js'; console.log(own(), name)")];
  },
  'an error': async (create, dir) => {
    fs.writeFileSync(path.join(dir, 'src/name.js'), "import './nothing.js';\nexport const name = 1;\n");
    const instance = await create({ cwd: dir, config: { ...config(), lib: [{ format: 'esm' }], source: { entry: { index: './src/lib.js' } } } });
    return [await instance.build().then(() => 'went well', (error) => [error.name, /failed/i.test(error.message)])];
  },
};
const WITH_A_PAGE = ['an app', 'the development server'];

export const rsbuildCases = (name, page) => Object.fromEntries(Object.entries({ rsbuild, rslib }[name]).map(([title, program]) => [title, {
  files, page: name === 'rsbuild' && WITH_A_PAGE.includes(title),
  use: async ({ own }, dir) => (await program((options) => own.create(options), fs.realpathSync.native(dir), page)).map((one) => JSON.stringify(one)).join('\n'),
}]));
