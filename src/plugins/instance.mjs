// Tools that are made of another one: Rsbuild of Rspack, tsdown of Rolldown, unbuild and bunchee of Rollup, tsup of esbuild. `rkp('rsbuild', options)` and the
// like load the project's own package, with its plugins, hooks and server, in a copy in which the tool below it is Pack.
import fs from 'node:fs';
import * as nodeModule from 'node:module';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const host = new URL('./host.mjs', import.meta.url).href;
const part = (name) => JSON.stringify(new URL(`./${name}.mjs`, import.meta.url).href);
/** What the files of such a copy have behind their address. Who imports the package otherwise, as its plugins do, gets the real one. */
const MARK = '?rathkit-pack';
/** The packages a copy is made of. */
const COPIED = /\/node_modules\/(?:@(?:rsbuild|rslib|farmfe)\/core|tsdown|tsup|unbuild|bunchee)\/(?!node_modules\/)[^?]*\.m?js$/;
/** Those of them that have no function of their own to start from in a command. */
const ABOVE = /\/node_modules\/(?:@farmfe\/core|tsdown|tsup|unbuild|bunchee)\/(?!node_modules\/)[^?]*\.m?js$/;
/** The files that are another tool, and what stands in for them: everything of the real one but these names. */
const BELOW = [
  // (Rspack 2 is an ES module, and Rspack 1 a CommonJS one, whose names Node finds.)
  [/\/@rspack\/core\/dist\/index\.js$/, (real) => `import { rspack as real } from ${real};\nimport { packOf } from ${JSON.stringify(host)};\nexport const rspack = packOf(real, 'rspack');\nexport { rspack as default };`],
  [/\/rolldown\/dist\/index\.mjs$/, (real) => `import * as real from ${real};\nimport { rolldown as pack } from ${part('rollup')};\nimport { besideTypes } from ${part('instance')};\nexport const { rolldown, build, watch } = besideTypes(real, pack);`],
  [/\/rollup\/dist\/es\/rollup\.js$/, (real) => `import * as real from ${real};\nimport { rollup as pack } from ${part('rollup')};\nimport { besideDeclarations } from ${part('instance')};\nexport const { rollup, watch } = besideDeclarations(real, pack);`],
  [/\/@farmfe\/core\/binding\/index\.js$/, (real) => `import { Compiler as Real } from ${real};\nimport { below } from ${part('farm')};\nexport const Compiler = below(Real);`],
  [/\/esbuild\/lib\/main\.js$/, (real) => `import * as real from ${real};\nimport { esbuild as pack } from ${part('esbuild')};\nexport const { build, context, transform, buildSync, transformSync } = pack;\nexport default { ...real, ...pack };`],
];

/** Rollup's functions by Pack, but for declaration files: the plugin for those has Rollup read types as if they were code. That is Rollup's own work. */
export function besideDeclarations(real, pack) {
  const areTypes = (options) => [options?.plugins].flat(9).some((plugin) => plugin?.name === 'dts');
  return { rollup: (options) => (areTypes(options) ? real : pack).rollup(options), watch: (options) => ([options].flat().some(areTypes) ? real : pack).watch(options) };
}

const ofTypes = (plugin) => /^rolldown-plugin-dts:/.test(plugin?.name ?? '');
/** The plugins of a build with the lists in lists and the promises out of them. */
async function pluginsOf(list) {
  const all = [];
  for (const one of [await list].flat(9)) all.push(...(one && typeof one.then === 'function' ? await pluginsOf(one) : one ? [one] : []));
  return all;
}

/**
 * Rolldown's functions by Pack, and declaration files by Rolldown itself: its plugin for them has types read as if they were code. A build that makes both is two:
 * the scripts by Pack, and one of which the declarations are kept.
 */
export function besideTypes(real, pack) {
  const onlyTypes = {
    name: 'rathkit:only-types',
    generateBundle: { order: 'post', handler(_options, files) { for (const name of Object.keys(files)) if (!/\.d\.[cm]?ts(?:\.map)?$/.test(name)) delete files[name]; } },
  };
  const one = async (options) => {
    const plugins = await pluginsOf(options.plugins);
    if (!plugins.some(ofTypes)) return pack.build({ ...options, plugins });
    if (plugins.some(({ name }) => name === 'rolldown-plugin-dts:dts-only')) return real.build({ ...options, plugins });
    const made = await pack.build({ ...options, plugins: plugins.filter((plugin) => !ofTypes(plugin)) });
    const types = await real.build({ ...options, plugins: [...plugins, onlyTypes] });
    return { ...made, output: [...made.output, ...types.output] };
  };
  return {
    rolldown: pack.rolldown,
    // (One after another: the declarations of a library can be made from the files of the build before.)
    build: async (options) => {
      if (!Array.isArray(options)) return one(options);
      const made = [];
      for (const each of options) made.push(await one(each));
      return made;
    },
    watch: (options) => ([options].flat().some(({ plugins }) => [plugins].flat(9).some(ofTypes)) ? real : pack).watch(options),
  };
}

let hooked = false;
/** `commands`: in the process of a command, where every file of these tools is one of a copy. (Rsbuild's and Rslib's commands have Rspack replaced for all.) */
export function hook(commands = false) {
  if (hooked) return;
  hooked = true;
  const isOne = (url) => url?.endsWith(MARK) || (commands && ABOVE.test(url ?? ''));
  const below = (url) => BELOW.find(([file]) => file.test(url));
  nodeModule.registerHooks({
    resolve(specifier, context, next) {
      const found = next(specifier, context);
      // (The copy of the tool below is the real one with some functions of Pack's, so what it imports is the real one.)
      if (!isOne(context.parentURL) || below(context.parentURL.replace(MARK, ''))) return found;
      return (!commands && COPIED.test(found.url)) || below(found.url) ? { ...found, url: found.url + MARK } : found;
    },
    load(url, context, next) {
      const made = url.endsWith(MARK) && below(url.slice(0, -MARK.length));
      // (Of a CommonJS file Node leaves out what is behind the address.)
      if (commands && /\/tsup\/dist\/[^?]*\.js$/.test(url)) {
        // (Asked for when a build starts: Node 22 cannot `require` an ES module while there are hooks.)
        const from = (name) => `import(${part(name)})`;
        const source = fs.readFileSync(new URL(url), 'utf8')
          .replace(/\brequire\(['"]esbuild['"]\)/g, () => `{ ...require('esbuild'), ...Object.fromEntries(['build', 'context', 'transform'].map((name) => [name, async (...args) => (await ${from('esbuild')}).esbuild[name](...args)])) }`)
          .replace(/\brequire\(['"]rollup['"]\)/g, () => `{ ...require('rollup'), rollup: async (options) => (await ${from('instance')}).besideDeclarations(require('rollup'), (await ${from('rollup')}).rollup).rollup(options) }`);
        return { format: 'commonjs', shortCircuit: true, source };
      }
      if (!made) return next(url, context);
      const real = JSON.stringify(url.slice(0, -MARK.length));
      return { format: 'module', shortCircuit: true, source: `export * from ${real};\n${made[1](real)}\n` };
    },
  });
}

/** The file that `import name` of the project loads: looked for from the folder of the build, then from that of the program. */
function entryOf(name, cwd) {
  for (const from of [cwd, process.argv[1] && path.dirname(fs.realpathSync(process.argv[1]))]) {
    for (let dir = from && path.resolve(from); dir; dir = dir === path.dirname(dir) ? null : path.dirname(dir)) {
      const home = path.join(dir, 'node_modules', ...name.split('/'));
      if (!fs.existsSync(path.join(home, 'package.json'))) continue;
      const pick = (value) => (typeof value === 'string' ? value : value && typeof value === 'object' ? pick(value.import ?? value.node ?? value.default) : undefined);
      const { exports: given, main } = JSON.parse(fs.readFileSync(path.join(home, 'package.json'), 'utf8'));
      return fs.realpathSync(path.join(home, pick(given?.['.'] ?? given) ?? main));
    }
  }
  throw new Error(`rkp: ${name} is not installed. Its options and plugins are read with it.`);
}

/** The package `name` of the project, with Pack below it. */
async function copyOf(name, cwd = process.cwd()) {
  const file = entryOf(name, cwd);
  if (isCommonJs(file)) {
    const { esbuild } = await import(new URL('./esbuild.mjs', import.meta.url).href);
    const { rollup } = await import(new URL('./rollup.mjs', import.meta.url).href);
    return commonJsCopy(fs.realpathSync(file), { esbuild: () => esbuild, rollup: (real) => besideDeclarations(real, rollup) });
  }
  hook();
  return import(pathToFileURL(file).href + MARK);
}

function isCommonJs(file) {
  if (!file.endsWith('.js')) return file.endsWith('.cjs');
  for (let dir = path.dirname(file); ; dir = path.dirname(dir)) {
    const about = path.join(dir, 'package.json');
    if (fs.existsSync(about)) return JSON.parse(fs.readFileSync(about, 'utf8')).type !== 'module';
    if (dir === path.dirname(dir)) return true;
  }
}

/** The same for a CommonJS package. (Node leaves out what is behind the address of such a file, so its `require` is answered here.) */
function commonJsCopy(file, below, copies = new Map()) {
  if (copies.has(file)) return copies.get(file).exports;
  const own = new nodeModule.Module(file);
  copies.set(file, own);
  own.filename = file;
  own.paths = nodeModule.Module._nodeModulePaths(path.dirname(file));
  const real = nodeModule.createRequire(file);
  own.require = (name) => {
    if (Object.hasOwn(below, name)) return { ...real(name), ...below[name](real(name)) };
    const found = nodeModule.isBuiltin(name) ? name : real.resolve(name);
    return COPIED.test(pathToFileURL(found).href) ? commonJsCopy(found, below, copies) : real(name);
  };
  own._compile(fs.readFileSync(file, 'utf8'), file);
  own.loaded = true;
  return own.exports;
}

export const rsbuild = { createRsbuild: async (options = {}) => (await copyOf('@rsbuild/core', options.cwd)).createRsbuild(options) };
export const tsdown = { build: async (options = {}) => (await copyOf('tsdown', options.cwd)).build(options) };
export const tsup = { build: async (options) => (await copyOf('tsup')).build(options) };
export const unbuild = { build: async (folder, ...rest) => (await copyOf('unbuild', folder)).build(folder, ...rest) };
const farmOf = (name) => async (options = {}, ...rest) => (await copyOf('@farmfe/core', options.root))[name](options, ...rest);
export const farm = Object.fromEntries(['build', 'start', 'watch', 'preview'].map((name) => [name, farmOf(name)]));
export const bunchee = { bundle: async (file, options = {}) => (await copyOf('bunchee', options.cwd)).bundle(file, options) };

/** Rslib's settings for Rspack are about its own output. What a library is made of is said to Pack instead, as for `rkp bundle --config rslib.config.ts`. */
async function createRslib(options = {}) {
  const cwd = path.resolve(options.cwd ?? process.cwd());
  const core = await import(pathToFileURL(entryOf('@rslib/core', cwd)).href);
  const instance = await core.createRslib(options);
  const build = async ({ watch, ...how } = {}) => {
    if (watch) throw new Error('rkp: `watch` of Rslib is not carried out. Run the build again when a file changes.');
    const { failed, errors, warnings, said } = await (await import(host)).buildLibraries(core, instance.getRslibConfig(), cwd, how);
    if (failed.length > 0) throw new Error(`The build of ${failed.map(({ id }) => id).join(', ')} failed.\n${said.trim()}`);
    return { stats: { hasErrors: () => false, hasWarnings: () => warnings.length > 0, toJson: () => ({ errors, warnings }), toString: () => said.trim() }, close: async () => {} };
  };
  return { ...instance, build };
}
export const rslib = { createRslib };
