# Plugins

Part of the [Rathkit Pack](../README.md) documentation.

- Plugins (`--config FILE`, or `rathkit.config.{mjs,js,cjs}` or a `.parcelrc` next to the project): the config
  lists plugins and a Node process runs them, so nothing is needed when there is no config. All of these work
  together in one build:
  - **Rollup and Vite** plugins: `options`, `buildStart`, `resolveId`, `resolveDynamicImport`, `load`,
    `transform` (with source map chaining), `moduleParsed`, `buildEnd`, `renderChunk`, `generateBundle`,
    `writeBundle`, `closeBundle`, `watchChange`, `closeWatcher`, `resolveFileUrl`, `banner`/`footer`/`intro`/`outro`,
    hook filters, `enforce`, `apply`, and Vite's `config`, `configEnvironment`, `configResolved` and `applyToEnvironment`. Context: `resolve`, `load`,
    `emitFile` (assets, chunks and prebuilt chunks, with `import.meta.ROLLUP_FILE_URL_*`), `getFileName`,
    `getModuleInfo` / `getModuleIds` (import lists, importers, exports), `addWatchFile`, `meta.watchMode`,
    `parse` (the ESTree comes from this bundler's own parser, nothing needs installing), `warn`/`error`.
    `renderChunk` and `generateBundle` get real chunk information (modules, imports, dynamic imports, exports).
    A `[hash]` in a file name is made after `renderChunk`, so the hooks see a stand-in of the same length (`!~0002~!`) in its place.
  - **esbuild** plugins (`setup(build)` with `onResolve`/`onLoad`/`onStart`/`onEnd`, namespaces, `pluginData`,
    `resolveDir`, loaders).
  - **webpack** loaders (`module.rules`: pitching, inline `!!loader!file` and `name!=!loader!file` requests, `raw`, async, `this.getOptions`,
    `this.loadModule`/`importModule`, `type: asset/*`) **and plugins written against the compiler**: a real
    Tapable, `compiler` and `compilation` with the hooks webpack runs in its order (`environment` ... `make`,
    `finishModules`, `seal`, `processAssets` by stage, `emit`, `afterEmit`, `done`), assets (`emitAsset`,
    `updateAsset`, `renameAsset`, `deleteAsset`), `webpack-sources`, stats (`getStats().toJson()`), modules,
    chunks and entrypoints, normal module factory hooks, and child compilers (`createChildCompiler`,
    `runAsChild`). `DefinePlugin`, `EnvironmentPlugin`, `ProvidePlugin`, `BannerPlugin`, `IgnorePlugin`,
    `NormalModuleReplacementPlugin` and `EntryPlugin` are built in (so `webpack` need not be installed; `require('webpack')`
    falls back to this version); `MiniCssExtractPlugin` is done by the bundler's own style sheet pipeline.
  - **Parcel** plugins from `.parcelrc` (or `parcel` in the config): transformers, resolvers, reporters,
    optimizers, validators, compressors, namers and runtimes, with `@parcel/plugin` (the real one, or a small
    stand-in when it is not installed). Parcel's own plugins for JavaScript, CSS, HTML and JSON are what the
    bundler does itself.
  - **What is covered by tests.** Plugin support is claimed only as far as this list goes.
    - Checked in CI on every change: the plugin hooks and contexts above, with small plugins written for the
      purpose (`tools/run-plugins.mjs`, 10 programs); and these real packages, run from `test-deps/`:
      `@rollup/plugin-url`, `@svgr/rollup`, `vite-plugin-svgr`, `rollup-plugin-copy`, webpack's `url-loader`,
      `file-loader` and `@svgr/webpack`, `vite-imagetools`, `vite-plugin-image-optimizer`, `unplugin-fonts` (its style sheet, and the tags it adds to a page in a build and in `serve`), and `vite-plugin-webfont-dl` (downloads from Google Fonts, so it
      is skipped when the network is down) (`tools/run-assets.mjs`), and `@module-federation/vite` and
      `@module-federation/enhanced` (`tools/run-federation.mjs`, in Chromium, Firefox and WebKit).
      `@vitejs/plugin-vue` and `@sveltejs/vite-plugin-svelte`, edited under `--hmr` with no reload (`tools/run-hmr.mjs`, in Chromium, Firefox and WebKit).
    - Tried by hand, not repeated in CI: `@rollup/plugin-json`, `-image`, `-commonjs`, `-node-resolve`, `-babel`,
      `-typescript`; babel-loader; css-loader with style-loader; `copy-webpack-plugin`, `html-webpack-plugin`,
      `mini-css-extract-plugin`, `compression-webpack-plugin`, `webpack-manifest-plugin`,
      `clean-webpack-plugin`; `@parcel/transformer-sass`, `-less`, `-yaml`, `-toml`, `-graphql` and
      `@parcel/compressor-gzip`.
    - Everything else a plugin might do is untested: a plugin not listed may work, and a bug report with
      the plugin's name is welcome.
  - **What Rspack has in Rust.** `builtin:swc-loader` is Pack's own compiler: the JSX settings of its options are used, other options that change a program (`jsc.experimental.plugins`, `jsc.transform.constModules`,
    `env.mode`, a target) are named in a warning. Between other loaders it compiles what it is given. `builtin:lightningcss-loader` leaves a sheet to Pack, and minifies one that a script gets as text.
    Carried out: `CssExtractRspackPlugin`, `HtmlRspackPlugin`, `DefinePlugin`, `ProvidePlugin`, `BannerPlugin`, `IgnorePlugin`, `NormalModuleReplacementPlugin`, `CopyRspackPlugin` (all options but
    `preservePermissions` and `copyPermissions`; copied scripts are not minified). The two minimizers are `--minify`. Any other is named in a warning. Checked by `tools/run-rsbuild.mjs` against Rspack's own build.
  - **Rsbuild.** `rkp bundle --config rsbuild.config.ts --splitting --minify --outdir dist` builds an [Rsbuild](https://rsbuild.rs) project. `@rsbuild/core` of the project (2.x) makes its configuration
    for Rspack, with all its plugins, and that is read as a webpack configuration is. Compiling scripts and minifying are done by Pack, so `builtin:swc-loader` and the settings of the minimizers are not used.
    The names of files, folders for each kind of file, environment files, `html` settings and the public folder are Rsbuild's. Of the plugin API, `transform`, `resolve`, `processAssets`, `modifyHTML`,
    `modifyHTMLTags`, the hooks that change the configuration, and `onBeforeCreateCompiler`, `onAfterCreateCompiler`, `onBeforeBuild`, `onBeforeEnvironmentCompile`, `onAfterEnvironmentCompile`,
    `onAfterBuild` and `onCloseBuild` are called. `--environment NAME` chooses one of several environments, `--mode` is Rsbuild's `--env-mode`, and `--watch` works.
    What is different: the output folder is that of `--outdir` and is not emptied first; the scripts of a page are modules; the minimizers' own options are not read.
    `rkp serve --config rsbuild.config.ts` shows the pages of the configuration, with `server.port`, `host`, `https`, `headers`, `proxy`, `publicDir`, `cors`, `open` and `setup`, and calls the hooks around the
    development server. Changes are sent by Pack's own server: the hot updates of the framework plugins are not used, and a page is reloaded. Other hosts are answered only when `server.allowedHosts` says so;
    a page is found by its name and `index.html` is the page of any other address (`historyApiFallback` and `htmlFallback` are not read).
    Rsbuild's own commands run unchanged with `rkp exec rsbuild build` and `rkp exec rsbuild dev`: Rsbuild does what it always does, all environments, its server and its report of the sizes included,
    and the compilers that it asks `@rspack/core` for are Pack's. In a program of your own, `rkp('rspack', options)` from `@rathkit/pack` takes the place of `rspack(options)`
    ([npm/pack/README.md](../npm/pack/README.md)). The hot updates of Rspack (`HotModuleReplacementPlugin`, React Refresh) are left out there too: a page is reloaded.
    Checked by `tools/run-rsbuild.mjs`, which builds projects with React, Vue, Svelte, Solid and Sass, with file queries, hooks and two environments, with both tools, and compares the pages in a browser.
  - **Rslib.** `rkp bundle --config rslib.config.ts` builds the libraries of an [Rslib](https://rslib.rs) project (1.x), each as the config says: `format` (`esm`, `cjs`, `umd`, `iife`), `bundle`, `source.entry`,
    `autoExternal`, `output.externals`, `target`, `filename.js`, `distPath`, `minify` and `sourceMap`, `autoExtension`, `syntax`, `dts`, `banner`, `footer`, `umdName`, and JSX that is kept. Entries and folders
    are the config's, so none are given on the command line, and there is no `--watch`. What is different: folders are not emptied first; the parts of a Vue component have files of their own; names inside the
    files are others; declarations are written one for each file; `redirect`, `externalHelpers`, `shims`, `exe`, `wasm`, the format `mf`, and functions or patterns in `output.externals` are not supported.
    Checked by `tools/run-rsbuild.mjs`: six libraries of one project have the same files and style sheets as Rslib's, and do the same when used.
  - **Vite's environments.** `--ssr` builds the environment `ssr` and `--environment NAME` another one of the config, one for each command; without either it is `client`.
    Plugins get `this.environment` (`name`, `mode`, `config`), `options.ssr` in `resolveId`, `load` and `transform`, `isSsrBuild`, `configEnvironment` (for the environment that is built)
    and `applyToEnvironment`. Checked by `tools/run-ssr.mjs`. 
    `rkp bundle --app --config vite.config.js`, as `vite build --app`, builds all of them: plugins' `buildApp` hooks and the config's `builder.buildApp` get the `builder` (`environments`, `config`,
    `build(environment)`, which answers with the finished files), and when none of them builds anything every environment is built. The plugins are the same for every build with `builder.sharedConfigBuild`
    or `builder.sharedPlugins`; otherwise each build reads the config again, and only plugins with `sharedDuringBuild` are kept. An environment's `build.outDir`, `sourcemap`, `minify` and input are read from the
    config. Files are
    named as the environment's config says: the keys of an `input` object (`'entries/page': 'src/page.js'`), and `entryFileNames`, `chunkFileNames` and `assetFileNames` of
    `rolldownOptions.output` or `rollupOptions.output`, patterns or functions. This holds with `--environment NAME` too; without either, names are those of the command line.
    `build.manifest` writes Vite's `.vite/manifest.json` (or the file it names): which file each source became, and what that file loads; chunks have `viteMetadata` (`importedCss`,
    `importedAssets`) in `generateBundle` and `writeBundle`. Watching an app is not there. Checked by `tools/run-app.mjs`.
    The config's own `build` settings are those of every environment, but for `ssr`, `ssrEmitAssets` and `outDir`. `base` and `experimental.renderBuiltUrl` give the addresses of copied files,
    in scripts and in sheets, `build.assetsInlineLimit` (4096 bytes when it is not set, or a function) which files are data URLs in what refers to them, `output.paths` the names of external packages, and `publicDir` is copied beside the output of a client environment. In a client's build `import()` of a file with
    style sheets adds them to the page and waits for them first; a sheet the page has already is not loaded again.
    The output of an environment can be a classic script or CommonJS (`output.format`, `output.name`) and one file (`codeSplitting: false`, `inlineDynamicImports`), with all styles in one sheet that nothing
    loads (`build.cssCodeSplit: false`). `codeSplitting.groups` (`name` and `test` of any kind, `priority`, `minSize`, `minShareCount`, `includeDependenciesRecursively`) and `manualChunks` as a function put modules
    in files of their own; `tags: ['$initial']` is what an entry loads at once (with the entry itself, when there is one and `preserveEntrySignatures` lets its file export more); `maxSize`, `minModuleSize`, `maxModuleSize` and `entriesAware` are left out with a warning.
    With a `vite.config` file, plugins get TypeScript and JSX compiled to JavaScript unless they say `enforce: 'pre'`, as in Vite; `oxc: false` or `esbuild: false` turns that off. A module that no plugin
    changes is bundled from its source, so its enums and constants are still written as values. Not compiled for plugins: decorators, a namespace with values, and an enum with a member that is not a constant.
    A worker is built as a program of the page whichever environment starts it, and is named by `worker.rolldownOptions.output.entryFileNames`. With `worker.format: 'es'`
    what it loads with `import()` is in files of its own (`chunkFileNames`); otherwise a worker is one file.
  - **Vite's `handleHotUpdate` and `hotUpdate`** choose what a changed file means for the page: the modules a hook returns are asked for again and sent under `--hmr` (also when their text is the
    same), `[]` leaves the page as it is, and nothing returned means the modules of the file. What a hook leaves out comes with the next update. `server.moduleGraph` has the modules of the last build
    (`getModuleById`, `getModuleByUrl`, `getModulesByFile`, `invalidateModule`, and `importers` and `importedModules` of a module); `isSelfAccepting` is always false. Checked by `tools/run-hot-update.mjs`.
  - Not supported: webpack plugins that
    depend on webpack's own module and chunk graph internals beyond the above (for example `SplitChunksPlugin`
    settings are ignored), Parcel packagers and bundlers (the bundler's own are used).
