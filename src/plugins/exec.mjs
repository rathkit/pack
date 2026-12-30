// `rkp exec COMMAND`: loaded before a command of Node's (`astro build`). Whoever imports `vite` gets the real one with two functions that
// Pack answers: `createBuilder` and `build`. The server that `createServer` gives Vitest has its modules made ready by Pack (runner.mjs). Everything else (the dev server, `mergeConfig`, the parsers) is Vite's own.
import fs from 'node:fs';
import * as nodeModule from 'node:module';

if (typeof nodeModule.registerHooks !== 'function') {
  process.stderr.write(`error: rkp exec needs Node.js 22.15 or later, and this is ${process.version}.\n`);
  process.exit(1);
}
const host = new URL('./host.mjs', import.meta.url).href;
const runner = new URL('./runner.mjs', import.meta.url).href;
/** What Node loads. Where a command has hooks of `module.register` too, as Storybook does, Node 22.15 gives a CommonJS file without its text, and then refuses that. */
function loaded(url, context, next) {
  try {
    return next(url, context);
  } catch (error) {
    if (error?.code !== 'ERR_INVALID_RETURN_PROPERTY_VALUE' || context.format || !url.startsWith('file:')) throw error;
    return { format: 'commonjs', shortCircuit: true, source: fs.readFileSync(new URL(url)) };
  }
}

nodeModule.registerHooks({
  load(url, context, next) {
    const [file, query] = url.split('?');
    if (query === 'rathkit-real' || !/\/vite\/dist\/node\/index\.js$/.test(file)) return loaded(url, context, next);
    const real = JSON.stringify(`${file}?rathkit-real`);
    return {
      format: 'module',
      shortCircuit: true,
      source: `export * from ${real};
import * as vite from ${real};
let count = 0;
const open = async (config) => (await import(${JSON.stringify(host)} + '?app=' + process.pid + '-' + ++count + '-' + Date.now())).openBuilder(vite, config ?? {});
const forVitest = async (config) => (await import(${JSON.stringify(runner)})).forVitest(config);
export const resolveConfig = async (config, ...rest) => vite.resolveConfig(await forVitest(config), ...rest);
export const createServer = async (config) => {
  const server = await vite.createServer(await forVitest(config));
  (await import(${JSON.stringify(runner)})).attach(server);
  return server;
};
export const createBuilder = (config) => open(config);
export const build = async (config) => {
  if (config?.build?.watch) return vite.build(config);
  const builder = await open(config);
  return builder.build(builder.environments[builder.config.build.ssr ? 'ssr' : 'client']);
};
`,
    };
  },
});
