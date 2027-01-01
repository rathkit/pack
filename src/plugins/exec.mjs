// `rkp exec COMMAND`: loaded before a command of Node's (`astro build`). Whoever imports `vite` gets the real one with two functions that
// Pack answers: `createBuilder` and `build`. The server that `createServer` gives Vitest has its modules made ready by Pack (runner.mjs). Everything else (the dev server, `mergeConfig`, the parsers) is Vite's own.
import fs from 'node:fs';
import * as nodeModule from 'node:module';
import { fileURLToPath } from 'node:url';
import { hook } from './instance.mjs';

if (typeof nodeModule.registerHooks !== 'function') {
  process.stderr.write(`error: rkp exec needs Node.js 22.15 or later, and this is ${process.version}.\n`);
  process.exit(1);
}
const host = new URL('./host.mjs', import.meta.url).href;
const runner = new URL('./runner.mjs', import.meta.url).href;
const angular = new URL('./angular.mjs', import.meta.url).href;

/** What Node loads. Where a command has hooks of `module.register` too, as Storybook does, Node 22.15 gives a CommonJS file without its text, and then refuses that. */
function loaded(url, context, next) {
  try {
    return next(url, context);
  } catch (error) {
    if (error?.code !== 'ERR_INVALID_RETURN_PROPERTY_VALUE' || context.format || !url.startsWith('file:')) throw error;
    return { format: 'commonjs', shortCircuit: true, source: fs.readFileSync(new URL(url)) };
  }
}

/**
 * Before Node 24 a CommonJS file that is imported while there are hooks gets a `require` that fails for ES modules and for Node's own. There it is loaded
 * with the `require` of every other CommonJS file, and the module that is imported has its exports.
 */
const requireFails = Number(process.versions.node.split('.')[0]) < 24;
function asModule(url) {
  const file = fileURLToPath(url);
  const require = nodeModule.createRequire(file);
  // (`import('./config.js?' + Date.now())` asks for the file as it is now.)
  if (url.includes('?')) delete require.cache[file];
  const main = process.argv[1] !== undefined && fs.existsSync(process.argv[1]) && fs.realpathSync(process.argv[1]) === file;
  let names = [];
  if (!main) {
    const own = require(file);
    const parts = own !== null && (typeof own === 'object' || typeof own === 'function') ? Object.entries(Object.getOwnPropertyDescriptors(own)) : [];
    // (A getter only where the file names it in quotes, as Node finds it: those of webpack load a part of webpack each.)
    const text = fs.readFileSync(file, 'utf8');
    names = parts.filter(([name, part]) => part.enumerable && ('value' in part || own.__esModule || text.includes(`"${name}"`) || text.includes(`'${name}'`)) && /^[\p{ID_Start}$_][\p{ID_Continue}$]*$/u.test(name) && name !== 'default').map(([name]) => name);
  }
  return {
    format: 'module',
    shortCircuit: true,
    source: `import * as loader from 'node:module';
const own = ${main ? `loader.Module._load(${JSON.stringify(file)}, null, true)` : `loader.createRequire(${JSON.stringify(file)})(${JSON.stringify(file)})`};
export { own as default, own as 'module.exports' };
${names.map((name, i) => `const own${i} = own[${JSON.stringify(name)}];\nexport { own${i} as ${name} };`).join('\n')}`,
  };
}

/** Vite's own command line. It takes `createBuilder` from a file inside Vite: here it gets the one that Pack answers. (`--watch` stays Vite's.) */
function commandLine(file) {
  const text = fs.readFileSync(new URL(file), 'utf8');
  // Vite 8 imports it at the top of the file, older ones where it is used.
  const source = text.replace(/([\w$]+) as createBuilder\b/, '$1 as viteBuilder').replace(/const \{ createBuilder \} = await import\(("[^"]+")\)(?:\.then\(function ?\(n\) ?\{ ?return n\.[\w$]+;? ?\}\))?;/, '');
  if (source === text) {
    process.stderr.write('warning: rkp exec does not know the command line of this version of Vite, whose builds are its own. `rkp bundle --app --config vite.config.js` builds with Pack.\n');
    return text;
  }
  return `${source}
import { createBuilder as packBuilder } from './index.js';
async function createBuilder(config, ...rest) {
  if (config.build?.watch) return ${/ as viteBuilder\b/.test(source) ? 'viteBuilder' : "(await import('./index.js?rathkit-real')).createBuilder"}(config, ...rest);
  const builder = await packBuilder(config);
  builder.runDevTools ??= async () => {};
  return builder;
}
`;
}

/**
 * The commands of Rollup and Rolldown: what builds and watches in them is Pack's. (The configuration is read by the tool itself, and who imports the tool
 * otherwise gets the real one: Vite does, for its own work.)
 */
function rolledCommand(file) {
  const text = fs.readFileSync(new URL(file), 'utf8');
  const part = new URL('./rollup.mjs', import.meta.url);
  let source;
  if (file.endsWith('.mjs')) {
    source = text.replace(/^import \{[^}]*\bas rolldown\b[^}]*\} from "[^"]+";$/m, `import { rolldown as rathkitRolldown } from ${JSON.stringify(part.href)};\nconst { rolldown, watch } = rathkitRolldown;`).replace(/^(import \{[^}]*?)(?:, )?\b[\w$]+ as watch\b([^}]*\} from "[^"]+";)$/m, '$1$2');
  } else {
    source = text.replace(/\brollup(?:_js)?\.(rollup|watch)\((?=inputOptions\b|configs\b)/g, `require(${JSON.stringify(fileURLToPath(part))}).rollup.$1(`);
  }
  if (source === text) process.stderr.write('warning: rkp exec does not know this version of the command, whose builds are its own. `rkp bundle --config FILE` builds with Pack.\n');
  return { format: file.endsWith('.mjs') ? 'module' : 'commonjs', shortCircuit: true, source };
}

// (First, so that what it gives goes through what is below as any file does.)
hook(true);
nodeModule.registerHooks({
  load(url, context, next) {
    const made = answer(url, context, next);
    // (The conditions are a list or a set.)
    return requireFails && made.format === 'commonjs' && url.startsWith('file:') && !url.endsWith('?rathkit-real') && [...(context.conditions ?? [])].includes('import') ? asModule(url) : made;
  },
});

/** What is loaded for an address: the file, or what stands in for it. */
function answer(url, context, next) {
  const [file, query] = url.split('?');
  if (/\/vite\/dist\/node\/cli\.js$/.test(file)) return { format: 'module', shortCircuit: true, source: commandLine(file) };
  if (/\/rolldown\/dist\/cli\.mjs$|\/rollup\/dist\/(?:bin\/rollup|shared\/watch-cli\.js)$/.test(file)) return rolledCommand(file);
  if (/\/@angular\/build\/src\/tools\/esbuild\/bundler-context\.js$/.test(file)) {
    const source = fs.readFileSync(new URL(file), 'utf8').replace(/require\("esbuild"\)/, `((real) => ({ ...real, build: async (options) => (await import(${JSON.stringify(angular)})).build(real, options), context: async (options) => (await import(${JSON.stringify(angular)})).context(real, options) }))(require("esbuild"))`);
    return { format: 'commonjs', shortCircuit: true, source };
  }
  // (Loaded when it is called: Node 22 does not give an ES module to `require` while there are hooks. The command waits for a watcher at once.)
  if (/\/@vercel\/ncc\/dist\/ncc\/index\.js$/.test(file)) {
    return {
      format: 'commonjs',
      shortCircuit: true,
      source: `globalThis[Symbol.for('rathkit.guest')] = true;
const load = () => import(${JSON.stringify(new URL('./ncc.mjs', import.meta.url).href)});
module.exports = (input, options = {}) => {
  if (!options.watch) return load().then(({ ncc }) => ncc(input, options));
  const made = load().then(({ ncc }) => ncc(input, options));
  const later = (name) => (...args) => { made.then((watcher) => watcher[name](...args)); };
  return { handler: later('handler'), rebuild: later('rebuild'), close: later('close') };
};`,
    };
  }
  // (The other packages of Parcel need the rest of this one.)
  if (/\/@parcel\/core\/lib\/index\.js$/.test(file)) {
    return {
      format: 'commonjs',
      shortCircuit: true,
      source: `${fs.readFileSync(new URL(file), 'utf8')}
globalThis[Symbol.for('rathkit.guest')] = true;
{
  const load = () => import(${JSON.stringify(new URL('./parcel-core.mjs', import.meta.url).href)});
  const real = module.exports;
  class Parcel {
    #options;
    #made;
    isProfiling = false;
    constructor(options) { this.#options = options; }
    #own() { return (this.#made ??= load().then(({ Parcel: Own }) => new Own(this.#options))); }
    async run() {
      try { return await (await this.#own()).run(); } catch (error) { throw error.diagnostics && real.BuildError ? new real.BuildError(error.diagnostics) : error; }
    }
    async watch(call) { return (await this.#own()).watch(call); }
    async startProfiling() { this.isProfiling = true; }
    async stopProfiling() { this.isProfiling = false; }
    async takeHeapSnapshot() {}
  }
  const own = {};
  for (const name of Object.keys(real)) Object.defineProperty(own, name, { enumerable: true, get: () => (name === 'Parcel' || name === 'default' ? Parcel : real[name]) });
  module.exports = Object.defineProperty(own, '__esModule', { value: true });
}`,
    };
  }
  // (Rspack 2 is an ES module; Rspack 1 and webpack are CommonJS ones.)
  if (query !== 'rathkit-real' && /\/(?:@rspack\/core\/dist|webpack\/lib)\/index\.js$/.test(file)) {
    const tool = file.endsWith('/webpack/lib/index.js') ? 'webpack' : 'rspack';
    const own = `${host}?app=rspack`;
    const text = fs.readFileSync(new URL(file), 'utf8');
    if (!/^export\b/m.test(text)) return { format: 'commonjs', shortCircuit: true, source: `${text}\nglobalThis[Symbol.for('rathkit.guest')] = true;\nmodule.exports = require(${JSON.stringify(fileURLToPath(host))}).packOf(module.exports, ${JSON.stringify(tool)});\n` };
    const real = JSON.stringify(`${file}?rathkit-real`);
    return { format: 'module', shortCircuit: true, source: `export * from ${real};\nimport { rspack as real } from ${real};\nimport { packOf } from ${JSON.stringify(own)};\nexport const rspack = packOf(real, ${JSON.stringify(tool)});\nexport { rspack as default, rspack as 'module.exports' };\n` };
  }
  if (query === 'rathkit-real' || !/\/vite\/dist\/node\/index\.js$/.test(file)) return loaded(url, context, next);
  const real = JSON.stringify(`${file}?rathkit-real`);
  return {
    format: 'module',
    shortCircuit: true,
    source: `export * from ${real};
import * as vite from ${real};
import { packed } from ${JSON.stringify(new URL('./vite.mjs', import.meta.url).href)};
const pack = packed(vite);
const forVitest = async (config) => (await import(${JSON.stringify(runner)})).forVitest(config);
export const resolveConfig = async (config, ...rest) => vite.resolveConfig(await forVitest(config), ...rest);
export const createServer = async (config) => {
  const server = await vite.createServer(await forVitest(config));
  (await import(${JSON.stringify(runner)})).attach(server);
  return server;
};
export const createBuilder = (config) => pack.createBuilder(config);
export const build = (config) => (config?.build?.watch ? vite.build(config) : pack.build(config));
`,
  };
}
