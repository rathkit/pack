// Programs that build a library with tsdown, tsup, unbuild, bunchee or ncc, for tools/run-in-code.mjs: each is run with the tool itself and with `rkp(tool, …)`,
// and the files and what they do have to be the same.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

const files = {
  'package.json': `${JSON.stringify({ name: 'own', version: '1.0.0', type: 'module', main: './dist/index.cjs', exports: { '.': './dist/index.js' }, dependencies: { outside: '1.0.0' }, devDependencies: { inside: '1.0.0' } })}\n`,
  'tsconfig.json': '{ "compilerOptions": { "strict": true, "target": "es2022", "module": "esnext", "moduleResolution": "bundler", "skipLibCheck": true } }\n',
  'src/index.ts': "import path from 'node:path';\nimport outside from 'outside';\nimport { inside } from 'inside';\nimport { help, type Words } from './help';\nexport type { Words };\nexport const own = (words: Words): string => help({ text: path.posix.join('x', words.text) }) + outside + inside;\nexport default class Own { name = 'own'; }\nexport const lazy = () => import('./lazy');\n",
  'src/help.ts': "export interface Words { text: string }\nexport const help = (words: Words): string => `helped ${words.text} `;\nexport const unused = 'unused-text';\n",
  'src/lazy.ts': 'export const later: number = 5;\n',
  'src/second.ts': "import { help } from './help';\nexport const second = (): string => help({ text: 'second' });\n",
  'node_modules/outside/package.json': '{ "name": "outside", "version": "1.0.0", "main": "index.cjs", "types": "index.d.ts" }\n',
  'node_modules/outside/index.cjs': "module.exports = 'outside ';\n",
  'node_modules/outside/index.d.ts': 'declare const text: string;\nexport default text;\n',
  'node_modules/inside/package.json': '{ "name": "inside", "version": "1.0.0", "type": "module", "exports": { "types": "./index.d.ts", "default": "./index.js" } }\n',
  'node_modules/inside/index.js': "export const inside = 'inside';\n",
  'node_modules/inside/index.d.ts': 'export declare const inside: string;\n',
};
const inside = (dir) => (fs.existsSync(dir) ? fs.readdirSync(dir, { recursive: true, withFileTypes: true }).filter((one) => one.isFile()).map((one) => path.relative(dir, path.join(one.parentPath, one.name)).replaceAll('\\', '/')).sort() : []);
/** The names without the part that stands for what a file holds. */
const plain = (names) => names.map((name) => name.replace(/[-.][0-9A-Za-z_-]{8}(?=\.)/, '-HASH')).sort();
const read = (dir, name) => fs.readFileSync(path.join(dir, 'dist', name), 'utf8');
/** What the scripts of the library do, what is outside of them, and what the declarations say. */
const look = (dir) => {
  const names = inside(path.join(dir, 'dist'));
  const said = names.filter((name) => /^(?:index|second)\.[cm]?js$/.test(name)).map((name) => {
    const { stdout, stderr } = spawnSync(process.execPath, ['--input-type=module', '-e', `import * as all from './dist/${name}'; ${name.startsWith('second') ? 'console.log(all.second())' : "const made = all.own ? all : all.default; let Own = made.default; while (typeof Own === 'object') Own = Own.default; console.log(JSON.stringify([made.own({ text: 'y' }), (await made.lazy()).later, new Own().name]))"}`], { cwd: dir, encoding: 'utf8' });
    return [name, stdout.trim() || stderr.split('\n').find((line) => /Error/.test(line)), /['"]outside['"]/.test(read(dir, name)), names.some((one) => one.endsWith('js') && read(dir, one).includes('unused-text'))];
  });
  const types = names.filter((name) => /\.d\.[cm]?ts$/.test(name)).map((name) => [name.replace(/-[\w-]{8}(?=\.)/, '-HASH'), read(dir, name).includes('interface Words') || read(dir, name).includes('Words')]);
  return [plain(names), said, types];
};
/** Runs in the folder of the library: two of the tools have no option for it. */
const there = async (dir, run) => {
  const before = process.cwd();
  const { log, warn, info, error } = console;
  process.chdir(dir);
  Object.assign(console, { log() {}, warn() {}, info() {}, error() {} });
  try { return await run(); } finally { Object.assign(console, { log, warn, info, error }); process.chdir(before); }
};
const withPlugin = (said) => ({
  name: 'own',
  buildStart(options) { said.push(['input', typeof options.input, Array.isArray(options.input)]); },
  transform(code, id) { if (/help\.ts$/.test(id)) { said.push('asked'); return code.replace('helped', 'changed'); } return null; },
});

const tsdown = {
  'a library in two formats, with declarations': async (build, dir) => {
    const made = await build({ cwd: dir, entry: ['src/index.ts', 'src/second.ts'], format: ['esm', 'cjs'], dts: true, sourcemap: true, logLevel: 'silent', config: false });
    return [made.map((one) => [one.config.format, one.chunks.map(({ type, fileName }) => `${type} ${plain([fileName])[0]}`).sort()]), ...look(dir)];
  },
  'a plugin, hooks and smaller files': async (build, dir) => {
    const said = [];
    await build({ cwd: dir, entry: { index: 'src/index.ts' }, format: 'esm', dts: false, minify: true, logLevel: 'silent', config: false, plugins: [withPlugin(said)], hooks: { 'build:done': ({ chunks }) => { said.push(chunks.length); } } });
    return [said, read(dir, inside(path.join(dir, 'dist')).find((name) => /^index\.m?js$/.test(name))).split('\n').length < 9, ...look(dir)];
  },
  'the configuration of the project': async (build, dir) => {
    fs.writeFileSync(path.join(dir, 'tsdown.config.mjs'), "export default { entry: ['src/second.ts'], format: ['cjs'], outDir: 'dist', logLevel: 'silent', dts: false };\n");
    // (Node 22 does not read TypeScript, and then tsdown asks for a package that reads it, for any configuration.)
    await there(dir, () => build({ cwd: dir, configLoader: 'native' }));
    return look(dir);
  },
  'an error': async (build, dir) => {
    fs.writeFileSync(path.join(dir, 'src/help.ts'), "import './nothing.js';\nexport const help = 1;\n");
    return [await build({ cwd: dir, entry: ['src/index.ts'], dts: false, logLevel: 'silent', config: false }).then(() => 'went well', (error) => /nothing\.js/.test(error.message))];
  },
};
// (esbuild works in the folder that the process was in when it was loaded.)
const at = (dir, ...names) => Object.fromEntries(names.map((name) => [name, path.join(dir, 'src', `${name}.ts`)]));
const tsup = {
  'a library in two formats, with declarations': async (build, dir) => {
    await there(dir, () => build({ entry: at(dir, 'index', 'second'), format: ['esm', 'cjs'], dts: true, sourcemap: true, silent: true, config: false, outDir: path.join(dir, 'dist'), clean: true }));
    return look(dir);
  },
  'plugins of esbuild, and smaller files': async (build, dir) => {
    const said = [];
    const plugin = { name: 'own', setup(api) { api.onLoad({ filter: /help\.ts$/ }, async ({ path: file }) => { said.push('asked'); return { contents: (await fs.promises.readFile(file, 'utf8')).replace('helped', 'changed'), loader: 'ts' }; }); } };
    await there(dir, () => build({ entry: at(dir, 'index'), format: ['cjs'], minify: true, silent: true, config: false, outDir: path.join(dir, 'dist'), esbuildPlugins: [plugin], onSuccess: async () => { said.push('success'); } }));
    return [said, ...look(dir)];
  },
  'an older target and a name on the page': async (build, dir) => {
    await there(dir, () => build({ entry: at(dir, 'second'), format: ['iife'], globalName: 'own', target: 'es2017', silent: true, config: false, outDir: path.join(dir, 'dist') }));
    const names = inside(path.join(dir, 'dist'));
    return [names, new Function(`${read(dir, names[0])}; return own.second()`)()];
  },
  'an error': async (build, dir) => {
    fs.writeFileSync(path.join(dir, 'src/help.ts'), "import './nothing.js';\nexport const help = 1;\n");
    return [await there(dir, () => build({ entry: at(dir, 'index'), silent: true, config: false, outDir: path.join(dir, 'dist') })).then(() => 'went well', () => 'an error')];
  },
};
const unbuild = {
  'a library in two formats, with declarations': async (build, dir) => {
    await there(dir, () => build(dir, false, { entries: ['src/index', 'src/second'], declaration: 'compatible', rollup: { emitCJS: true, inlineDependencies: true }, failOnWarn: false }));
    return look(dir);
  },
  'hooks, and smaller files': async (build, dir) => {
    const said = [];
    await there(dir, () => build(dir, false, { entries: ['src/index'], declaration: false, rollup: { inlineDependencies: true, esbuild: { minify: true } }, failOnWarn: false, hooks: { 'rollup:options': (_context, options) => { options.plugins.push(withPlugin(said)); }, 'build:done': () => { said.push('done'); } } }));
    return [said, ...look(dir)];
  },
};
const bunchee = {
  'a module with declarations': async (bundle, dir) => {
    await there(dir, () => bundle(path.join(dir, 'src/index.ts'), { cwd: dir, dts: true, format: 'esm', file: 'dist/index.js', clean: false }));
    return look(dir);
  },
  'what package.json asks for': async (bundle, dir) => {
    fs.writeFileSync(path.join(dir, 'package.json'), `${JSON.stringify({ name: 'own', version: '1.0.0', type: 'module', dependencies: { outside: '1' }, exports: { '.': { import: './dist/index.js', require: './dist/index.cjs' } } })}\n`);
    await there(dir, () => bundle('', { cwd: dir, minify: true }));
    return look(dir);
  },
};

/** The command of each tool, with the configuration it reads: `rkp exec tsup` in place of `tsup`. */
const commands = {
  tsdown: { 'tsdown.config.mjs': "export default { entry: ['src/index.ts'], format: ['esm', 'cjs'], dts: true };\n" },
  tsup: { 'tsup.config.js': "export default { entry: ['src/index.ts'], format: ['esm', 'cjs'], dts: true };\n" },
  unbuild: { 'build.config.mjs': "export default { entries: ['src/index'], declaration: true, rollup: { emitCJS: true, inlineDependencies: true }, failOnWarn: false };\n" },
  bunchee: { 'package.json': `${JSON.stringify({ name: 'own', version: '1.0.0', type: 'module', dependencies: { outside: '1' }, exports: { '.': { types: './dist/index.d.ts', import: './dist/index.js', require: './dist/index.cjs' } } })}\n` },
};
const ofCommand = (name) => async ([program, ...rest], dir) => {
  const args = name === 'tsdown' ? [...rest, '--config-loader', 'native'] : rest;
  for (const [file, text] of Object.entries(commands[name])) fs.writeFileSync(path.join(dir, file), text);
  const { status, stdout, stderr } = spawnSync(program, args, { cwd: dir, encoding: 'utf8' });
  if (status !== 0) throw new Error(`${status}: ${stdout}${stderr}`);
  return look(dir);
};

export const libraryTools = { tsdown: 'build', tsup: 'build', unbuild: 'build', bunchee: 'bundle' };
export const libraryCases = (name) => Object.fromEntries(Object.entries({ tsdown, tsup, unbuild, bunchee }[name]).concat([['the command', null]]).map(([title, program]) => [title, {
  files, node: true,
  use: async ({ own, command }, dir) => {
    const place = fs.realpathSync.native(dir);
    return (await (program ? program((...args) => own[libraryTools[name]](...args), place) : ofCommand(name)(command, place))).map((one) => JSON.stringify(one)).join('\n');
  },
}]));
