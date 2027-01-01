// `rkp exec ng build`: Angular's builder makes its bundles with `context(options)` and `build(options)` of esbuild, from one file. Here they are
// answered by Pack (see esbuild.mjs), all but the style sheets of components.
import { buildNow, contextOf } from './esbuild.mjs';

const isStyles = (options) => !!options.conditions?.includes('style');

/** esbuild's `context`, with `esbuild` the real one. */
export async function context(esbuild, given, again = true) {
  // The sheets of components are a build each, two for every component, and become text in the scripts: they are not worth a program each. The global one is.
  if (isStyles(given) && Array.isArray(given.entryPoints)) return esbuild.context(given);
  // (A web worker is built while the TypeScript that names it is compiled.)
  return contextOf(given, { again, self: { ...esbuild, buildSync: buildNow }, sheets: isStyles(given) });
}

export async function build(esbuild, options) {
  const one = await context(esbuild, options, false);
  try {
    return await one.rebuild();
  } finally {
    await one.dispose();
  }
}
