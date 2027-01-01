'use strict';
// The tools whose functions `rkp(tool, …)` takes the place of. A name is here when the same program does the same with the tool and with Pack
// (tools/run-in-code.mjs in the repository). Design: docs/design/rkp-in-code.md.

/** Functions that a part of the program has under these names, each found when it is called. */
const all = (part, names) => Object.fromEntries(names.map((name) => [name, (...args) => part()[name](...args)]));

/**
 * name → `main`, the build function that `rkp(name, …)` stands for; `functions`, each called as `rkp.NAME(name, …)`; and `only`, options that no other
 * tool here and Pack itself do not have, to say which name is missing when they are given without one.
 */
exports.tools = (load) => {
  const esbuild = all(() => load('esbuild').esbuild, ['build', 'context', 'transform', 'formatMessages', 'analyzeMetafile', 'buildSync', 'transformSync', 'formatMessagesSync', 'analyzeMetafileSync']);
  const vite = all(() => load('vite').vite, ['build', 'createBuilder', 'createServer', 'preview']);
  const rolldown = all(() => load('rollup').rolldown, ['build', 'watch']);
  /** A tool that has no build function: its functions work on a text. */
  const text = (name, names) => ({ functions: all(() => load('text')[name], names), only: [] });
  /** A tool that is made of another one, which is Pack there: `parts` have what stands in for that one. */
  const above = (name, create, ...parts) => ({ main: (...args) => { for (const part of parts) load(part); return load('instance')[name][create](...args); }, functions: {}, only: [] });
  const swc = text('swc', ['bundle', 'transform', 'transformSync', 'transformFile', 'transformFileSync', 'minify', 'minifySync']);
  return {
    webpack: { main: (...args) => load('host').tools.webpack(...args), functions: {}, only: ['module', 'optimization', 'output', 'devServer', 'devtool', 'experiments', 'resolve', 'entry', 'externals', 'performance'] },
    rspack: { main: (...args) => load('host').tools.rspack(...args), functions: {}, only: [] },
    esbuild: { main: esbuild.build, functions: esbuild, only: ['outbase', 'stdin', 'write', 'mangleProps', 'reserveProps', 'dropLabels', 'nodePaths', 'sourceRoot', 'logOverride', 'absPaths'] },
    vite: { main: vite.build, functions: vite, only: ['server', 'preview', 'ssr', 'optimizeDeps', 'build', 'css', 'oxc', 'configFile', 'environments', 'base'] },
    rollup: { main: (...args) => load('rollup').rollup.rollup(...args), functions: all(() => load('rollup').rollup, ['watch']), only: ['input', 'treeshake', 'onwarn'] },
    rolldown: { main: (...args) => load('rollup').rolldown.rolldown(...args), functions: rolldown, only: [] },
    rsbuild: above('rsbuild', 'createRsbuild'),
    rslib: above('rslib', 'createRslib'),
    tsdown: above('tsdown', 'build', 'rollup'),
    tsup: above('tsup', 'build', 'esbuild', 'rollup'),
    unbuild: above('unbuild', 'build', 'esbuild', 'rollup'),
    bunchee: above('bunchee', 'bundle', 'rollup'),
    bun: { main: (...args) => { load('esbuild'); return load('bun').bun.build(...args); }, functions: {}, only: ['entrypoints', 'naming'] },
    ncc: { main: (...args) => { load('esbuild'); return load('ncc').ncc(...args); }, functions: {}, only: ['filterAssetBase', 'sourceMapRegister', 'sourceMapBasePrefix', 'assetBuilds', 'v8cache'] },
    parcel: { main: (...args) => { load('esbuild'); load('ncc'); if (args[0]?.serveOptions) load('parcel-server'); return load('parcel-core').parcel(...args); }, functions: {}, only: ['defaultTargetOptions', 'defaultConfig', 'shouldDisableCache', 'serveOptions', 'hmrOptions', 'additionalReporters', 'shouldContentHash'] },
    farm: { ...above('farm', 'build', 'esbuild', 'farm'), functions: Object.fromEntries(['build', 'start', 'watch', 'preview'].map((name) => [name, above('farm', name, 'esbuild', 'farm').main])), only: ['compilation', 'vitePlugins'] },
    terser: text('terser', ['minify', 'minify_sync']),
    'uglify-js': text('uglify', ['minify']),
    swc: { ...swc, main: swc.functions.bundle },
    typescript: text('typescript', ['transpileModule']),
    'oxc-minify': text('oxc', ['minify', 'minifySync']),
    csso: text('csso', ['minify']),
    lightningcss: text('lightningcss', ['transform', 'transformStyleAttribute', 'bundle', 'bundleAsync', 'browserslistToTargets']),
  };
};
