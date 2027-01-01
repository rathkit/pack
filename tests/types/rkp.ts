// Calls of `rkp` as TypeScript sees them, with the packages of the tools installed. Checked by tools/check-types.mjs: a line after `@ts-expect-error` has to be
// an error, with the text in quotes, and no other line may be one.
import { rkp } from '@rathkit/pack';

export async function right() {
  const compiler = rkp('webpack', { mode: 'production', entry: './x', module: { rules: [{ test: /\.css$/, use: ['style-loader'] }] } });
  compiler.hooks.done.tap('own', (stats) => stats.hasErrors());
  compiler.run((error, stats) => error?.message ?? stats?.toJson());
  rkp('webpack', { entry: './x' }, (error, stats) => error?.message ?? stats?.hasErrors());
  rkp('webpack', [{ entry: './x' }, { entry: './y' }]).compilers.length;
  rkp('rspack', { entry: './x', experiments: { css: true } }).hooks.done;
  rkp('rspack', [{ entry: './x' }]).compilers.length;
  const { outputFiles, metafile } = await rkp('esbuild', { entryPoints: ['a.ts'], write: false, metafile: true });
  outputFiles[0].text + Object.keys(metafile.inputs);
  const context = await rkp.context('esbuild', { entryPoints: { a: 'a.ts' }, plugins: [{ name: 'own', setup: (build) => build.onEnd((result) => void result.errors) }] });
  await context.serve({ port: 8000 });
  (await rkp.transform('esbuild', 'let a', { loader: 'ts' })).code.length + rkp.transformSync('esbuild', 'let a').map.length;
  (await rkp.formatMessages('esbuild', [{ text: 'a' }], { kind: 'error' })).join() + rkp.analyzeMetafileSync('esbuild', metafile);
  const made = await rkp('vite', { root: '.', build: { write: false, lib: { entry: 'a.ts', formats: ['es', 'umd'], name: 'Own' } }, plugins: [{ name: 'own', configResolved: (config) => void config.base }] });
  if (Array.isArray(made)) made.map(({ output }) => output[0].code);
  const builder = await rkp.createBuilder('vite', { configFile: false });
  await builder.build(builder.environments.client);
  const front = await rkp.createServer('vite', { server: { middlewareMode: true }, appType: 'custom' });
  front.middlewares.use((_req, _res, next) => next());
  await front.transformIndexHtml('/', '<html></html>');
  (await rkp.preview('vite', { preview: { port: 1 } })).printUrls();
  const bundle = await rkp('rollup', { input: 'a.js', plugins: [{ name: 'own', transform: (code, id) => (id ? code : null) }], onwarn: (warning) => void warning.code });
  (await bundle.write({ dir: 'dist', format: 'umd', name: 'Own' })).output[0].exports.join();
  await bundle.close();
  rkp.watch('rollup', { input: 'a.js', output: { file: 'b.js' } }).on('event', (event) => void (event.code === 'BUNDLE_END' && event.result.close()));
  (await (await rkp('rolldown', { input: 'a.ts', platform: 'node' })).generate({ minify: true })).output[0].code.length;
  (await rkp.build('rolldown', { input: 'a.ts', write: false, output: { format: 'cjs' } })).output.length + (await rkp.build('rolldown', [{ input: 'a.ts' }])).length;
  await rkp.watch('rolldown', { input: 'a.ts' }).close();
  (await (await rkp('rsbuild', { cwd: '.', config: { source: { entry: { index: './a.ts' } }, output: { target: 'web' } } })).build()).stats?.hasErrors();
  (await rkp('tsdown', { entry: ['a.ts'], format: ['esm', 'cjs'], dts: true }))[0]!.chunks.length;
  await rkp('tsup', { entry: ['a.ts'], format: 'cjs', splitting: true });
  await rkp('unbuild', '.', false, { entries: ['a'], rollup: { emitCJS: true } });
  (await rkp('bun', { entrypoints: ['a.ts'], outdir: 'dist', target: 'browser', naming: { entry: '[name].[ext]' } })).outputs[0]!.kind === 'entry-point';
  Object.keys((await rkp('ncc', 'a.ts', { externals: ['b'], license: 'l.txt' })).assets).length + (await rkp('ncc', 'a.ts')).code.length;
  (await rkp('parcel', { entries: 'a.html', mode: 'production', defaultTargetOptions: { publicUrl: './' } }).run()).bundleGraph.getBundles()[0]!.filePath.length;
  await (await rkp('parcel', { entries: ['a.html'], targets: { main: { distDir: 'a', context: 'node' } }, serveOptions: { port: 1 } }).watch((_error, event) => void (event?.type === 'buildFailure' && event.diagnostics))).unsubscribe();
  await rkp('farm', { compilation: { input: { index: './index.html' }, output: { targetEnv: 'browser' } }, vitePlugins: [] });
  await rkp.start('farm', { server: { port: 1 } });
  await rkp.watch('farm', { compilation: { sourcemap: true } });
  await rkp.preview('farm');
  rkp('ncc', 'a.ts', { watch: true }).handler(({ err, code }) => void (err?.message ?? code.length));
  await rkp('bunchee', 'a.ts', { format: 'esm', dts: { respectExternal: true } });
  (await (await rkp('rslib', { config: { lib: [{ format: 'esm', dts: true }] } })).build({ lib: ['esm'] })).close();
  (await rkp.transform('swc', 'let a', { jsc: { target: 'es2022', parser: { syntax: 'typescript' } } })).code.length + rkp.minifySync('swc', 'a', { mangle: true }).code.length;
  (await rkp('swc', { entry: 'a.js', output: { name: 'a', path: 'b' }, module: {} })).main.code.length;
  (await rkp.minify('terser', { 'a.js': 'a' }, { toplevel: true, compress: { passes: 2 } })).code?.length;
  rkp.transpileModule('typescript', 'let a: 1', { compilerOptions: { target: 9 }, reportDiagnostics: true }).diagnostics?.length;
  const sheet = rkp.transform('lightningcss', { filename: 'a.css', code: new Uint8Array(), cssModules: true, targets: rkp.browserslistToTargets('lightningcss', ['chrome 80']) });
  sheet.code.length + Object.values(sheet.exports || {})[0].name.length + rkp.bundle('lightningcss', { filename: 'a.css' }).warnings.length;
  (await rkp.bundleAsync('lightningcss', { filename: 'a.css', resolver: { read: () => '' } })).code.length + rkp.transformStyleAttribute('lightningcss', { code: new Uint8Array() }).code.length;
  (await rkp.transform({ code: 'let a: 1', file: 'a.ts', target: 'es2020', sourcemap: 'inline' })).map?.length;
  rkp.minifySync({ code: 'a', topLevel: true }).warnings.join();
  const { files } = await rkp({ entries: 'src/main.ts', outdir: 'dist' });
  const server = await rkp.serve({ entries: 'src/main.ts', port: 5173 });
  return [files.length, server.url];
}

export function wrong() {
  // @ts-expect-error "production"
  rkp('webpack', { mode: 'prod' });
  // @ts-expect-error 'entrie' does not exist
  rkp('webpack', { entrie: './x' });
  // @ts-expect-error '"webpak"' is not assignable
  rkp('webpak', { entry: './x' });
  // @ts-expect-error 'module' does not exist
  rkp({ entries: 'a', module: {} });
  // @ts-expect-error 'string' is not assignable
  rkp('webpack');
  // @ts-expect-error Did you mean to write 'entryPoints'?
  rkp('esbuild', { entryPoint: ['x'] });
  // @ts-expect-error 'loder' does not exist
  rkp.transform('esbuild', 'let a', { loder: 'ts' });
  // @ts-expect-error 'outdir' does not exist
  rkp('vite', { build: { outdir: 'x' } });
  // @ts-expect-error 'inputs' does not exist
  rkp('rollup', { inputs: 'a.js' });
  // @ts-expect-error 'outdirr' does not exist
  rkp.build('vite', { build: { outdirr: 'a' } });
  // @ts-expect-error 'compilaton' does not exist
  rkp.build('farm', { compilaton: {} });
  // @ts-expect-error 'treeShake' does not exist
  rkp.build('rolldown', { input: 'a.js', treeShake: true });
  // @ts-expect-error 'targt' does not exist
  rkp('rsbuild', { config: { output: { targt: 'web' } } });
  // @ts-expect-error 'outptu' does not exist
  rkp('webpack', { entry: './a.js', outptu: { path: 'b' } });
  // @ts-expect-error 'filname' does not exist
  rkp('rspack', { entry: './a.js', output: { path: 'b', filname: 'c' } });
  // @ts-expect-error Did you mean to write 'bundle'?
  rkp('esbuild', { entryPoints: ['a.js'], bundel: true });
  // @ts-expect-error Did you mean to write 'minify'?
  rkp.transform('esbuild', 'a', { loader: 'ts', minfy: true });
  // @ts-expect-error 'plugin' does not exist
  rkp('vite', { root: '.', plugin: [] });
  // @ts-expect-error 'formt' does not exist
  rkp('tsdown', { entry: 'a.ts', formt: 'esm' });
  // @ts-expect-error 'outDir' does not exist
  rkp('bun', { entrypoints: ['a.ts'], outDir: 'dist' });
  // @ts-expect-error 'minfy' does not exist
  rkp('ncc', 'a.ts', { minfy: true });
  // @ts-expect-error 'publicURL' does not exist
  rkp('parcel', { entries: 'a.html', defaultTargetOptions: { publicURL: '/' } });
  // @ts-expect-error '"nowhere"' is not assignable
  rkp('farm', { compilation: { output: { targetEnv: 'nowhere' } } });
  // @ts-expect-error 'sever' does not exist
  rkp.start('farm', { sever: { port: 1 } });
  // @ts-expect-error 'entri' does not exist
  rkp('tsup', { entri: ['a.ts'] });
  // @ts-expect-error No overload matches this call
  rkp('unbuild', { entries: ['a'] });
  // @ts-expect-error '"es"' is not assignable
  rkp('rslib', { config: { lib: [{ format: 'es' }] } });
  // @ts-expect-error 'mangel' does not exist
  rkp.minify('terser', 'a', { mangel: true });
  // @ts-expect-error 'minfy' does not exist
  rkp.bundle('lightningcss', { filename: 'a.css', minfy: true });
  // @ts-expect-error 'outdir' does not exist
  rkp.transform({ code: 'a', outdir: 'dist' });
  // @ts-expect-error '"webpack"' is not assignable
  rkp.context('webpack', { entry: './x' });
  // @ts-expect-error does not exist on type 'Compiler'
  rkp('webpack', { entry: './x' }).compilers;
}
