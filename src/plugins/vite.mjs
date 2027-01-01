// Vite's functions, answered by Pack: for `rkp('vite', config)` of the npm package, and for what imports Vite under `rkp exec` (see exec.mjs). The
// project's own Vite reads and merges the configuration, as it always does; the plugins stay the objects they are, in this process.
import { createRequire } from 'node:module';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const host = new URL('./host.mjs', import.meta.url).href;
let count = 0;

/** The Vite that the project of a configuration has. */
async function viteOf(config) {
  const places = [path.resolve(config?.root ?? '.'), process.cwd()];
  for (const place of places) {
    let file;
    try { file = createRequire(path.join(place, 'package.json')).resolve('vite'); } catch { continue; }
    return import(pathToFileURL(file).href);
  }
  throw new Error(`rkp: Vite is not installed in ${places[0]}: rkp('vite', config) reads the configuration with the project's own`);
}

/** (A copy of the host for each builder: what it knows of a project is its own.) */
const open = async (vite, config, how) => (await import(`${host}?app=${process.pid}-${++count}-${Date.now()}`)).openBuilder(vite, config ?? {}, how);

/** `createBuilder` and `build` of Vite, with `vite` the real one. */
export const packed = (vite) => ({
  createBuilder: (config) => open(vite, config),
  async build(config) {
    const builder = await open(vite, config, { single: true });
    return builder.build(builder.environments[builder.config.build.ssr ? 'ssr' : 'client']);
  },
});

export const vite = {
  build: async (config) => packed(await viteOf(config)).build(config),
  createBuilder: async (config) => packed(await viteOf(config)).createBuilder(config),
};
