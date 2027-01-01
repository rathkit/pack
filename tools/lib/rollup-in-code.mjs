// Programs that use the functions of Rollup and Rolldown, for tools/run-in-code.mjs: each is run with the tool itself and with one whose functions are
// `rkp(…)`, and has to say the same.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { stripVTControlCharacters } from 'node:util';

const files = {
  'package.json': '{"type":"module"}',
  'node_modules/dep/package.json': '{"name":"dep","type":"module","exports":"./index.js"}',
  'node_modules/dep/index.js': 'export const d = "dep";\n',
  'src/main.js': "import { a } from './a.js';\nimport { join } from 'node:path';\nimport { d } from 'dep';\nexport const main = () => [a, join('x', 'y').length, d].join();\nexport default main;\nexport const later = () => import('./lazy.js').then((m) => m.default());\n",
  'src/a.js': 'export const a = "a";\nexport const unused = "never used";\n',
  'src/lazy.js': "import { a } from './a.js';\nexport default () => 'lazy' + a;\n",
  'src/one.js': "import { a } from './a.js';\nexport default (b) => a + b;\n",
  'src/bad.js': 'let a = ;\n',
  'src/gone.js': "import './nothing.js';\n",
  'src/wrong.js': "import { z } from './a.js';\nconsole.log(z);\n",
};
const at = (dir, ...names) => path.join(dir, ...names);
const inside = (dir) => fs.readdirSync(dir, { recursive: true, withFileTypes: true }).filter((one) => one.isFile()).map((one) => path.relative(dir, path.join(one.parentPath, one.name)).replaceAll('\\', '/').replace(/-[\w-]{8}\./, '-HASH.')).sort();
const plain = (name) => name.replace(/-[\w-]{8}\./, '-HASH.');
const entries = ({ output }) => output.filter((file) => file.type === 'chunk' && (file.isEntry || file.isDynamicEntry)).map((file) => [plain(file.fileName), file.name, file.isEntry, file.isDynamicEntry, path.basename(file.facadeModuleId), [...file.exports].sort(), !!file.map]).sort();
const run = (dir, text, type = 'module') => { const { stdout, stderr } = spawnSync(process.execPath, [`--input-type=${type}`, '-e', text], { cwd: dir, encoding: 'utf8' }); return (stdout + stderr.split('\n').slice(0, 6).join('\n')).trim(); };
const until = async (true_) => { for (const end = Date.now() + 9000; Date.now() < end; await new Promise((done) => setTimeout(done, 20))) if (true_()) return true; return false; };
const quiet = { onwarn() {} };
const all = "import main, { later } from './out/main.js'; console.log(main(), await later());";

/** What both tools do alike. `make` is `rollup()` or `rolldown()`, `t` has the other functions, `isRollup` says which one it is. */
const programs = {
  'a bundle that is written': async ({ make, isRollup }, dir) => {
    const bundle = await make({ input: at(dir, 'src/main.js'), external: ['dep'], ...quiet });
    const result = await bundle.write({ dir: at(dir, 'out'), sourcemap: true });
    const before = bundle.closed;
    await bundle.close();
    await bundle.close();
    const late = await bundle.generate({}).then(() => 'went well', (error) => [isRollup ? error.code : '', /already closed/.test(error.message)]);
    return [entries(result), before, bundle.closed, late, run(dir, all), fs.existsSync(at(dir, 'out/main.js.map'))];
  },
  'several outputs of one bundle': async ({ make }, dir) => {
    const bundle = await make({ input: at(dir, 'src/one.js'), ...quiet });
    const said = [];
    for (const format of ['es', 'esm', 'cjs', 'iife', 'umd']) {
      const { output } = await bundle.generate({ format, name: 'One', file: at(dir, 'never/one.js') });
      said.push([format, output.length, output[0].fileName, [...output[0].exports]]);
      fs.writeFileSync(at(dir, `one.${format === 'cjs' ? 'cjs' : 'js'}`), output[0].code);
      if (format.startsWith('es')) said.push(run(dir, "import one from './one.js'; console.log(one(1));"));
      else if (format === 'cjs') said.push(run(dir, "console.log(require('./one.cjs')(2))", 'commonjs'));
      else said.push(run(dir, "const vm = require('vm'), c = {}; vm.runInNewContext(require('fs').readFileSync('one.js', 'utf8') + ';this.out = (typeof One === \"undefined\" ? this.One : One)(3)', c); console.log(c.out)", 'commonjs'));
    }
    await Promise.all([bundle.write({ file: at(dir, 'both/a.js') }), bundle.write({ file: at(dir, 'both/b.cjs'), format: 'cjs', exports: 'named' })]);
    return [said, fs.existsSync(at(dir, 'never')), inside(at(dir, 'both')), run(dir, "console.log(Object.keys(require('./both/b.cjs')))", 'commonjs')];
  },
  'names, several entries and texts around': async ({ make, isRollup }, dir) => {
    const bundle = await make({ input: { first: at(dir, 'src/main.js'), 'deep/second': at(dir, 'src/one.js') }, external: /^dep$/, ...quiet });
    const result = await bundle.write({ dir: at(dir, 'out'), entryFileNames: '[name].mjs', chunkFileNames: 'parts/[name].mjs', ...(isRollup ? { banner: '/* first line */', intro: 'const introduced = 1;' } : {}), footer: (chunk) => `/* last of ${chunk.name} */` });
    const text = fs.readFileSync(at(dir, 'out/deep/second.mjs'), 'utf8').trim();
    return [entries(result), fs.existsSync(at(dir, 'out/parts/lazy.mjs')), text.startsWith('/* first line */'), text.endsWith('/* last of deep/second */'), text.includes('const introduced = 1;'), run(dir, "import one from './out/deep/second.mjs'; import { main } from './out/first.mjs'; console.log(one(1), main());")];
  },
  'hooks of plugins': async ({ make, isRollup }, dir) => {
    const said = [];
    const say = (what) => { if (said.at(-1) !== what) said.push(what); };
    const plugin = {
      name: 'own',
      options(options) { say('options'); return { ...options, input: at(dir, 'src/entry.js') }; },
      buildStart() { say('buildStart'); this.emitFile({ type: 'asset', name: 'start.txt', source: 'start' }); },
      resolveId: (id) => (id === 'virtual:own' ? '\0virtual:own' : null),
      load: (id) => (id === '\0virtual:own' ? { code: 'export const own = "own text";', moduleSideEffects: false } : null),
      transform(code, id) { return id.endsWith('a.js') ? { code: code.replace('"a"', '"changed"'), map: null } : null; },
      buildEnd() { say('buildEnd'); },
      outputOptions(options) { say('outputOptions'); return { ...options, footer: '/* from a hook */' }; },
      renderStart() { say('renderStart'); },
      renderChunk(code, chunk) { say('renderChunk'); return { code: `${code}\n/* ${chunk.name} */`, map: null }; },
      generateBundle(options, bundle) {
        say('generateBundle');
        this.emitFile({ type: 'asset', fileName: 'list.json', source: JSON.stringify(Object.keys(bundle).map(plain).sort()) });
        said.push([this.getModuleInfo(at(dir, 'src/entry.js')).importedIds.length, [...this.getModuleIds()].length]);
      },
      writeBundle() { say('writeBundle'); },
      closeBundle() { say('closeBundle'); },
    };
    fs.writeFileSync(at(dir, 'src/entry.js'), "import { own } from 'virtual:own';\nimport { a } from './a.js';\nconsole.log(own, a);\n");
    const bundle = await make({ input: 'replaced', plugins: [Promise.resolve([plugin, null, false])], ...quiet });
    // (Rolldown reads the modules when an output is asked for.)
    said.push(isRollup ? 'made' : '');
    await bundle.generate({ plugins: [{ name: 'of the output', buildStart: () => say('never'), renderChunk: () => void say('renderChunk of the output') }] });
    await bundle.write({ dir: at(dir, 'out') });
    await bundle.close();
    const text = fs.readFileSync(at(dir, 'out/entry.js'), 'utf8');
    return [said, inside(at(dir, 'out')), fs.readFileSync(at(dir, 'out/list.json'), 'utf8'), /from a hook/.test(text), /\/\* entry \*\//.test(text), run(dir, "import './out/entry.js'")];
  },
  'groups of modules': async ({ make, isRollup }, dir) => {
    fs.writeFileSync(at(dir, 'src/two.js'), "import { d } from 'dep';\nimport { a } from './a.js';\nexport const two = d() + a;\n");
    fs.writeFileSync(at(dir, 'node_modules/dep/index.js'), 'export const d = () => ["dep", typeof process].join();\n');
    // (By another name of its folder.)
    fs.symlinkSync(at(dir, 'src'), at(dir, 'linked'), 'junction');
    const said = [];
    const groups = { byFunction: { manualChunks: (id) => (id.includes('node_modules') ? 'vendor' : undefined) }, ...(isRollup ? { byList: { manualChunks: { vendor: ['dep'], own: [at(dir, 'src/a.js')] } }, byLink: { manualChunks: { vendor: ['dep'], own: [at(dir, 'linked/a.js')] } } } : { byGroup: { codeSplitting: { groups: [{ name: 'vendor', test: /node_modules/ }] } } }) };
    for (const [name, output] of Object.entries(groups)) {
      const bundle = await make({ input: [at(dir, 'src/two.js')], external: [], plugins: isRollup ? [{ name: 'finds', resolveId: (id) => (id === 'dep' ? at(dir, 'node_modules/dep/index.js') : null) }] : [], ...quiet });
      const result = await bundle.write({ dir: at(dir, name), ...output });
      said.push(result.output.some((file) => file.name === 'vendor'), result.output.length, run(dir, `import { two } from './${name}/two.js'; console.log(two)`));
    }
    return said;
  },
  'modules that stay files of their own': async ({ make }, dir) => {
    const bundle = await make({ input: at(dir, 'src/main.js'), external: ['dep'], ...quiet });
    await bundle.write({ dir: at(dir, 'out'), preserveModules: true, preserveModulesRoot: at(dir, 'src') });
    // (Rolldown writes the constant of `a.js` where it is used, and the module has nothing left.)
    return [inside(at(dir, 'out')).filter((file) => file !== 'a.js'), run(dir, all)];
  },
  'globals, and a map in the file': async ({ make }, dir) => {
    fs.writeFileSync(at(dir, 'src/uses.js'), "import { d } from 'dep';\nimport thing from 'a-thing';\nexport const uses = () => d + thing;\n");
    const bundle = await make({ input: at(dir, 'src/uses.js'), external: ['dep', 'a-thing'], ...quiet });
    const said = [];
    for (const globals of [{ dep: 'Dep', 'a-thing': 'Thing' }, (id) => ({ dep: 'Dep', 'a-thing': 'Thing' })[id]]) for (const format of ['iife', 'umd']) {
      const { output: [file] } = await bundle.generate({ format, name: 'my.Uses', globals, sourcemap: 'inline' });
      fs.writeFileSync(at(dir, 'uses.cjs'), `${file.code}\n;console.log(my.Uses.uses())`);
      said.push(/sourceMappingURL=data:application\/json/.test(file.code), file.map.sources.length, run(dir, "const vm = require('vm'), c = { Dep: { d: 'd' }, Thing: 'thing', console }; vm.runInNewContext(require('fs').readFileSync('uses.cjs', 'utf8'), c)", 'commonjs'));
    }
    return said;
  },
  'files and entries that plugins add': async ({ make }, dir) => {
    fs.writeFileSync(at(dir, 'src/worker.js'), "import { a } from './a.js';\nconsole.log('worker', a);\n");
    fs.writeFileSync(at(dir, 'src/entry.js'), "import url from 'asset:words';\nimport { readFileSync } from 'node:fs';\nimport worker from 'chunk:worker';\nconsole.log(readFileSync(new URL(url), 'utf8'), new URL(worker).pathname.split('/').pop().replace(/-[\\w-]{8}\\./, '-HASH.'));\n");
    const plugin = {
      name: 'adds',
      resolveId: (id) => (/^(asset|chunk):/.test(id) ? `\0${id}` : null),
      load(id) {
        if (id === '\0asset:words') return `export default import.meta.ROLLUP_FILE_URL_${this.emitFile({ type: 'asset', name: 'words.txt', source: 'some words' })};`;
        if (id === '\0chunk:worker') return `export default import.meta.ROLLUP_FILE_URL_${this.emitFile({ type: 'chunk', id: at(dir, 'src/worker.js'), fileName: 'worker.js' })};`;
        return null;
      },
    };
    const bundle = await make({ input: at(dir, 'src/entry.js'), external: [/^node:/], plugins: [plugin], ...quiet });
    await bundle.write({ dir: at(dir, 'first') });
    await bundle.write({ dir: at(dir, 'second'), assetFileNames: 'other/[name][extname]' });
    return ['first', 'second'].map((name) => [inside(at(dir, name)).filter((file) => !/^a-HASH|^a\.js/.test(file)), run(dir, `import './${name}/entry.js'`), run(dir, `import './${name}/worker.js'`)]);
  },
  'what is left out': async ({ make }, dir) => {
    fs.writeFileSync(at(dir, 'src/effect.js'), "console.log('effect');\nexport const e = 1;\n");
    fs.writeFileSync(at(dir, 'src/entry.js'), "import { e } from './effect.js';\nimport { a } from './a.js';\nconst unused = () => a;\nconsole.log('entry');\n");
    const said = [];
    for (const treeshake of [undefined, true, { moduleSideEffects: false }, { moduleSideEffects: (id) => !id.includes('effect') }, { moduleSideEffects: 'no-external' }, { moduleSideEffects: [at(dir, 'src/a.js')] }]) {
      const bundle = await make({ input: at(dir, 'src/entry.js'), treeshake, ...quiet });
      const { code } = (await bundle.generate({ file: at(dir, 'x.js') })).output[0];
      said.push([/'effect'|"effect"/.test(code), /unused/.test(code), /entry/.test(code)]);
    }
    return said;
  },
  'what goes wrong': async ({ make, isRollup }, dir) => {
    const said = [];
    const attempt = async (title, options, output = {}) => said.push([title, await make({ ...quiet, ...options }).then((bundle) => bundle.generate(output)).then(() => 'went well', (error) => (isRollup ? [error.name, error.code, error.plugin, error.hook, error.id && path.basename(error.id), error.loc?.line, error.loc?.column] : [error instanceof Error, /^Build failed with 1 error/.test(error.message), error.errors?.length, error.errors?.[0].code]))]);
    await attempt('no such file', { input: at(dir, 'src/nope.js') });
    await attempt('syntax', { input: at(dir, 'src/bad.js') });
    await attempt('an import of nothing', { input: at(dir, 'src/gone.js') });
    await attempt('no such export', { input: at(dir, 'src/wrong.js') });
    if (isRollup) await attempt('two files in one', { input: at(dir, 'src/main.js'), external: ['dep'] }, { file: at(dir, 'x.js') });
    const thrown = await make({ input: at(dir, 'src/a.js'), plugins: [{ name: 'throws', transform() { throw new Error('on purpose'); } }] }).then((bundle) => bundle.generate({})).catch((error) => stripVTControlCharacters(error.message));
    return [said, /on purpose/.test(thrown), /\[plugin throws\]/.test(thrown)];
  },
  'the command of the tool': async ({ isRollup, command }, dir) => {
    const name = isRollup ? 'rollup' : 'rolldown';
    fs.writeFileSync(at(dir, `${name}.config.js`), `export default [{ input: 'src/main.js', external: ['dep'], output: [{ dir: 'out', format: 'es' }, { dir: 'cjs', format: 'cjs', entryFileNames: '[name].cjs', sourcemap: true }], plugins: [{ name: 'own', buildStart() { console.error('a hook ran'); } }] }, { input: 'src/one.js', output: { file: 'one/only.js' } }];\n`);
    const call = (...args) => spawnSync(command[0], [...command.slice(1), ...args], { cwd: dir, encoding: 'utf8', env: { ...process.env, NO_COLOR: '1' } });
    const made = call('-c');
    const failed = call('src/bad.js', '-d', 'bad');
    // (How what is shared is divided and called differs.)
    const both = (name) => inside(at(dir, name)).filter((file) => /^(?:main\.c?js|lazy-HASH\.js)(?:\.map)?$/.test(file));
    const printed = call('src/one.js', ...(isRollup ? ['-f', 'cjs'] : ['--format', 'cjs']));
    return [made.status, /a hook ran/.test(made.stderr), both('out'), both('cjs'), inside(at(dir, 'one')), run(dir, all), run(dir, "import one from './one/only.js'; console.log(one(1))"), failed.status, /bad\.js/.test(failed.stderr + failed.stdout), /module\.exports/.test(printed.stdout)];
  },
  'watching': async ({ make, t, isRollup }, dir) => {
    const said = [];
    const plugin = { name: 'own', watchChange: (id, { event }) => void said.push(['watchChange', path.basename(id), event]), closeWatcher: () => void said.push(['closeWatcher']), buildStart() { said.push(['watchMode', this.meta.watchMode]); } };
    // (macOS tells a new watcher of what was written a moment before it.)
    if (process.platform === 'darwin') await new Promise((done) => setTimeout(done, 2000));
    const watcher = t.watch({ input: at(dir, 'src/one.js'), plugins: [plugin], ...quiet, output: { file: at(dir, 'out/one.js') } });
    let ends = 0;
    watcher.on('event', async (event) => {
      said.push([event.code, ...(event.output ?? []).map((file) => path.basename(file)), typeof event.duration]);
      if (event.code === 'BUNDLE_END') await event.result.close();
      if (event.code === 'END') ends++;
    });
    watcher.on('change', (id, { event }) => said.push(['change', path.basename(id), event]));
    watcher.on('restart', () => said.push(['restart']));
    watcher.on('close', () => said.push(['close']));
    const value = () => run(dir, "import one from './out/one.js'; console.log(one('!'));");
    const isFirst = await until(() => ends === 1);
    const first = value();
    // (Time for the watcher to have its files, which Rolldown's gets after the event.)
    const pause = () => new Promise((done) => setTimeout(done, 400));
    await pause();
    fs.writeFileSync(at(dir, 'src/a.js'), 'export const a = "second";\n');
    const isSecond = await until(() => ends === 2);
    const second = value();
    await pause();
    fs.writeFileSync(at(dir, 'src/a.js'), 'export const a = ;\n');
    const isThird = await until(() => ends === 3 || said.some(([code]) => code === 'ERROR'));
    await pause();
    fs.writeFileSync(at(dir, 'src/a.js'), 'export const a = "fixed";\n');
    const isFixed = await until(() => said.filter(([code]) => code === 'BUNDLE_END').length === 3);
    await until(() => said.at(-1)[0] === 'END');
    const third = value();
    await watcher.close();
    // (macOS tells of a file that was made a moment ago as made again when it changes, and Rolldown passes that on.)
    if (process.platform === 'darwin') for (const one of said) if (one[2] === 'create') one[2] = 'update';
    return [isFirst, first, isSecond, second, isThird, isFixed, third, said];
  },
};
const ofRollup = {
  'warnings, and packages that stay outside': async ({ make }, dir) => {
    const warned = [];
    const bundle = await make({ input: at(dir, 'src/main.js'), onwarn: (warning, next) => { warned.push([warning.code, warning.exporter, path.basename(warning.id ?? ''), typeof next]); } });
    const { output } = await bundle.generate({});
    return [warned.filter(([, from]) => from === 'dep'), output[0].imports.includes('dep') || output.some((file) => file.imports?.includes('dep')), bundle.watchFiles.map((file) => path.basename(file)).sort()];
  },
  'the cache of an earlier bundle': async ({ make }, dir) => {
    const seen = [];
    const options = (cache) => ({ input: at(dir, 'src/one.js'), cache, plugins: [{ name: 'own', transform(code, id) { seen.push(path.basename(id)); return null; } }] });
    const first = await make(options());
    seen.push('again');
    await make(options(first.cache));
    seen.push('changed');
    fs.writeFileSync(at(dir, 'src/a.js'), 'export const a = "new";\n');
    const last = await make(options(first.cache));
    return [seen.sort(), /new/.test((await last.generate({})).output.map((file) => file.code).join())];
  },
  'known plugins': async ({ make, load }, dir) => {
    const [resolve, commonjs, json, typescript, replace] = await Promise.all(['@rollup/plugin-node-resolve', '@rollup/plugin-commonjs', '@rollup/plugin-json', 'rollup-plugin-esbuild', '@rollup/plugin-replace'].map(load));
    fs.mkdirSync(at(dir, 'node_modules/old'));
    fs.writeFileSync(at(dir, 'node_modules/old/index.js'), "const inner = require('./inner.js');\nexports.old = () => inner + process.env.NODE_ENV;\n");
    fs.writeFileSync(at(dir, 'node_modules/old/inner.js'), "module.exports = 'inner';\n");
    fs.writeFileSync(at(dir, 'src/data.json'), '{"version":"1.2.3","unused":"not in it"}');
    fs.writeFileSync(at(dir, 'src/typed.ts'), "import { version } from './data.json';\nimport { old } from 'old';\nimport { d } from 'dep';\nexport const typed = (a: string): string => [a, version, old(), d].join();\n");
    const bundle = await make({ input: at(dir, 'src/typed.ts'), plugins: [replace({ preventAssignment: true, values: { 'process.env.NODE_ENV': '"production"' } }), resolve(), commonjs(), json(), typescript({ target: 'es2022', tsconfig: false })], ...quiet });
    const { output } = await bundle.write({ dir: at(dir, 'out') });
    return [output.length, /not in it/.test(output[0].code), run(dir, "import { typed } from './out/typed.js'; console.log(typed('x'))")];
  },
};
Object.assign(ofRollup, {
  'CommonJS with its plugin': async ({ make, load }, dir) => {
    const commonjs = await load('@rollup/plugin-commonjs');
    fs.writeFileSync(at(dir, 'src/d.cjs'), 'exports.v = 9;\n');
    const pairs = [
      ['exports.x = 5;', "import { x } from './c.cjs'; console.log(x);"],
      ["const o = { x: 5 }; module.exports = o; o['z'] = 7;", "import c, { z } from './c.cjs'; console.log(c.x, z);"],
      ['module.exports = { x: 5 };', "import * as n from './c.cjs'; console.log(n.x, n.default.x);"],
      ["const d = require('./d.cjs'); exports.x = d.v;", "import { x } from './c.cjs'; console.log(x);"],
      ['module.exports = function f() { return 3; }; module.exports.helper = 4;', "import f, { helper } from './c.cjs'; console.log(f(), helper);"],
      ["Object.defineProperty(exports, '__esModule', { value: true }); exports.default = () => 'compiled'; exports.other = 1;", "import f, { other } from './c.cjs'; console.log(f(), other);"],
    ];
    const said = [];
    for (const [c, entry] of pairs) {
      fs.writeFileSync(at(dir, 'src/c.cjs'), `${c}\n`);
      fs.writeFileSync(at(dir, 'src/entry.js'), `${entry}\n`);
      const bundle = await make({ input: at(dir, 'src/entry.js'), plugins: [commonjs()], ...quiet });
      await bundle.write({ dir: at(dir, 'out') });
      said.push(run(dir, "import './out/entry.js'"));
    }
    return said;
  },
});
const ofRolldown = {
  'build()': async ({ t }, dir) => {
    fs.writeFileSync(at(dir, 'src/typed.tsx'), "import { d } from 'dep';\nimport data from './data.json';\nconst h = (tag: string) => tag;\nexport const typed = (a: string): string => [a, d, data.version, NAME, <b />].join();\n");
    fs.writeFileSync(at(dir, 'src/data.json'), '{"version":"1.2.3"}');
    const options = { cwd: dir, input: 'src/typed.tsx', transform: { define: { NAME: '"defined"' }, jsx: { runtime: 'classic', pragma: 'h' } } };
    const result = await t.build(options);
    const isWritten = fs.existsSync(at(dir, 'dist/typed.js'));
    const both = await t.build([{ ...options, write: false, output: { format: 'cjs', minify: true } }, { ...options, output: { dir: 'two', minify: false } }]);
    fs.writeFileSync(at(dir, 'typed.cjs'), both[0].output[0].code);
    return [entries(result), isWritten, both.map(entries), inside(at(dir, 'two')), both[0].output[0].code.trim().split('\n').length < 3, run(dir, "import { typed } from './dist/typed.js'; console.log(typed('x'))"), run(dir, "console.log(require('./typed.cjs').typed('y'))", 'commonjs')];
  },
  'texts that are edited in place': async ({ make }, dir) => {
    const own = {
      name: 'own',
      transform(code, id, meta) {
        if (!id.endsWith('a.js')) return null;
        const [{ declaration }] = meta.ast.body;
        const { start, end } = declaration.declarations[0].init;
        meta.magicString.overwrite(start, end, '"edited"');
        return { code: meta.magicString };
      },
      renderChunk: (code, chunk, options, meta) => ({ code: meta.magicString.append(`\n/* ${Object.keys(meta.chunks).length} */`) }),
    };
    const bundle = await make({ input: at(dir, 'src/one.js'), experimental: { nativeMagicString: true }, plugins: [own] });
    const { output: [file] } = await bundle.write({ file: at(dir, 'out/one.js'), sourcemap: true });
    return [/\/\* 1 \*\//.test(file.code), file.map.sources.map((one) => path.basename(one)).includes('one.js'), run(dir, "import one from './out/one.js'; console.log(one(1))")];
  },
  'the environment, and plugins of Rolldown': async ({ make, load }, dir) => {
    const { replacePlugin } = await load('rolldown', './plugins');
    fs.writeFileSync(at(dir, 'src/entry.js'), 'console.log([process.env.NODE_ENV, typeof __OWN__ === "undefined" ? "not replaced" : __OWN__].join());\n');
    const said = [];
    for (const platform of ['browser', 'node', 'neutral', undefined]) for (const output of [{}, { format: 'cjs' }, { minify: true }]) {
      const bundle = await make({ input: at(dir, 'src/entry.js'), platform, plugins: [replacePlugin({ __OWN__: '"replaced"' })] });
      const { code } = (await bundle.generate(output)).output[0];
      said.push([platform, output, /process\.env/.test(code), /['"`]?replaced/.test(code), /production/.test(code), /development/.test(code)]);
    }
    return said;
  },
  'aliases, platforms and files of other kinds': async ({ make }, dir) => {
    fs.writeFileSync(at(dir, 'src/words.txt'), 'words');
    fs.writeFileSync(at(dir, 'src/entry.js'), "import { a } from '@/a.js';\nimport words from './words.txt';\nimport { readFileSync } from 'fs';\nexport default [a, words, typeof readFileSync].join();\n");
    const bundle = await make({ input: at(dir, 'src/entry.js'), platform: 'node', resolve: { alias: { '@': at(dir, 'src') } }, moduleTypes: { '.txt': 'text' } });
    const { output } = await bundle.write({ file: at(dir, 'out/entry.js') });
    return [entries({ output }), run(dir, "import all from './out/entry.js'; console.log(all)")];
  },
};

export const rollupCases = (tool, load) => Object.fromEntries(Object.entries({ ...programs, ...(tool === 'rollup' ? ofRollup : ofRolldown) }).map(([title, program]) => [title, { files, use: async ({ own, command }, dir) => JSON.stringify(await program({ command, make: own[tool], t: own, isRollup: tool === 'rollup', load }, fs.realpathSync.native(dir)), null, 1) }]));
