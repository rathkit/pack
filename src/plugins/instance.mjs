// `rkp('rsbuild', options)` and `rkp('rslib', options)` in place of `createRsbuild` and `createRslib`: the project's own package makes the instance,
// with its plugins, hooks and server, and what compiles in it is Pack.
import fs from 'node:fs';
import * as nodeModule from 'node:module';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const host = new URL('./host.mjs', import.meta.url).href;
/** What the files of the copy that uses Pack have behind their address. Who imports the package otherwise, as its plugins do, gets the real one. */
const MARK = '?rathkit-pack';

let hooked = false;
function hook() {
  if (hooked) return;
  hooked = true;
  nodeModule.registerHooks({
    resolve(specifier, context, next) {
      const found = next(specifier, context);
      // (The copy of Rspack is the real one with one function of Pack's, so what it imports is the real one.)
      return context.parentURL?.endsWith(MARK) && !/\/@rspack\/core\/dist\/index\.js\?/.test(context.parentURL) && /\/@(?:rsbuild|rslib|rspack)\/core\/dist\/[^?]*\.js$/.test(found.url) ? { ...found, url: found.url + MARK } : found;
    },
    load(url, context, next) {
      if (!url.endsWith(MARK) || !/\/@rspack\/core\/dist\/index\.js\?/.test(url)) return next(url, context);
      const real = JSON.stringify(url.slice(0, -MARK.length));
      // (Rspack 2 is an ES module, and Rspack 1 a CommonJS one, whose names Node finds.)
      return { format: 'module', shortCircuit: true, source: `export * from ${real};\nimport { rspack as real } from ${real};\nimport { packOf } from ${JSON.stringify(host)};\nexport const rspack = packOf(real, 'rspack');\nexport { rspack as default };\n` };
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

const made = (name, create) => async (options = {}) => {
  hook();
  const own = await import(pathToFileURL(entryOf(name, options.cwd ?? process.cwd())).href + MARK);
  return own[create](options);
};

export const rsbuild = { createRsbuild: made('@rsbuild/core', 'createRsbuild') };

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
