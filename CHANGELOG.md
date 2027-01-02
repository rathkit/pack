# Changelog

All notable changes to Rathkit Pack are listed here, newest first. The notes of each GitHub
Release are the section of its version.

## Versions

Rathkit Pack follows [Semantic Versioning](https://semver.org) with the usual 0.x reading:
**while the major version is 0, any release may change options, output and plugin support**.
A change that breaks a documented option or flag is listed under "Changed" or "Removed" with the
version in which it happened, and the minor number is raised for it (0.1 to 0.2); patch releases
fix bugs only. Versions with a suffix (`-alpha.N`, `-beta.N`) are published as pre-releases, never as the
latest release, and promise nothing but what the README says is tested.

What an alpha or beta does promise, and checks on every change (`tools/check-promises.mjs`): no dependencies and no install
scripts in any package, a build that needs no network, provenance and checksums on every release. It promises nothing
about stability.

## 0.9.0-beta.0 - 2027-01-02

Pack takes the place of other tools in your own programs, not only on the command line: write `rkp('webpack', options)` where `webpack(options)` was, and the rest of the program stays.
This works for webpack, Rspack, esbuild, Vite, Rollup, Rolldown, Rsbuild, Rslib, tsdown, tsup, unbuild, bunchee, Parcel, Farm, `Bun.build` and ncc, and for the minifiers and compilers Terser, UglifyJS, swc,
oxc-minify, csso, Lightning CSS and TypeScript's `transpileModule`. Each has the types of the tool that is installed. CSS is rewritten for older browsers.

### Added

- `rkp('webpack', options, callback)` replaces `webpack(options, callback)` in a program, and `rkp('rspack', …)` replaces `rspack(…)`: the same options, the same kind of compiler, and the types of the tool that is installed. `rkp(options)` takes Pack's own options, as `build` does.
- `rkp('esbuild', options)` replaces `build(options)` of esbuild, and `rkp.transform('esbuild', code, options)` its `transform`. So do `context`, `formatMessages`, `analyzeMetafile` and the functions that end in `Sync`. The options, the results and the messages are esbuild's. What is different is listed in `docs/esbuild-conformance.md`.
- `rkp('vite', config)` replaces `build(config)` of Vite, and `rkp.createBuilder('vite', config)` its `createBuilder`. Your project's own Vite reads the configuration. Libraries in several formats, builds in memory, builds for a server and watching work. What is different is listed in `docs/migrate/vite.md`.
- `rkp.createServer('vite', config)` and `rkp.preview('vite', config)` replace `createServer` and `preview` of Vite. The server is Vite's, and what the pages load is bundled by Pack with the same plugins. Hot updates, `middlewareMode` and `ssrLoadModule` work.
- `rkp('rollup', options)` replaces `rollup(options)` and `rkp('rolldown', options)` replaces `rolldown(options)`: a bundle with `generate`, `write` and `close`, and with the hooks of your plugins in their order. `rkp.watch` replaces `watch` of both, and `rkp.build('rolldown', options)` replaces `build` of Rolldown. What is different is listed in `docs/migrate/rollup.md`.
- `treeshake.moduleSideEffects` in a Rollup, Rolldown or Vite configuration.
- `--format umd` and `--format amd`, for a library that Node, an AMD loader and a plain `<script>` can load. `rkp migrate` writes them for a Rollup or Vite library.
- `--no-bundle` compiles each file by itself and leaves its imports as they are. `--stdin FILE` reads the text of an entry from standard input.
- `--loader` takes `js`, `jsx`, `ts`, `tsx`, `json`, `global-css` and `default`, for files with other endings.
- `rkp exec rollup` and `rkp exec rolldown` run those commands with the builds made by Pack.
- Plugins for Rolldown get `meta.magicString` and `meta.ast`, and can return the edited text as `code`.
- `rkp exec webpack build`, `rkp exec webpack serve`, `rkp exec rspack build` and `rkp exec rspack serve` run those commands with the builds made by Pack.
- `--splitting` works with `--format cjs` and `--format iife`. With `iife` the files are plain scripts that find one another by a global (`--chunk-global`), so a page needs no `type="module"`.
- `rkp exec rsbuild build` and `rkp exec rsbuild dev` run Rsbuild's own commands with the builds made by Pack.
- `rkp serve --config rsbuild.config.ts` shows the pages of an Rsbuild project, with its server settings, middlewares, proxy rules and hooks.
- `rkp bundle --config rslib.config.ts` builds the libraries of an Rslib project. What is different is listed in `docs/plugins.md`.
- `--jsx preserve` keeps JSX as it is written, for libraries whose users compile it.
- `--css-imports`, with `--preserve-modules`: each file imports the style sheet of its module. `--module-names short`: `Counter.vue` is written as `Counter.js`.
- `builtin:swc-loader`, `builtin:lightningcss-loader`, `CssExtractRspackPlugin` and `CopyRspackPlugin` in the configuration of Rspack. The loaders failed the build, and the plugins were skipped with a warning.
- `rkp bundle --config rsbuild.config.ts` builds Rsbuild projects: their settings, their plugins and the framework plugins for React, Vue, Svelte and Solid. What is different is listed in `docs/plugins.md`.
- `rkp('parcel', options)` replaces `new Parcel(options)` of `@parcel/core`, and `rkp exec parcel` its command: pages, targets, libraries, `.env` files, `.parcelrc`, `run()`, `watch()` and the development server. What is different is in [the guide](docs/migrate/parcel.md).
- `rkp('farm', config)` replaces `build(config)` of `@farmfe/core`, `rkp.start`, `rkp.watch` and `rkp.preview` its other functions, and `rkp exec farm` its command: pages, libraries, plugins written in JavaScript, and the development server. What is different is in [the guide](docs/migrate/farm.md).
- In `rkp('webpack', …)` and `rkp('rspack', …)`, imports with the same `webpackChunkName` are in one file, and each module runs when it is asked for. An `import()` with `webpackMode: "eager"` gets no file.
- `rkp('ncc', file, options)` replaces `ncc(file, options)` of `@vercel/ncc`, and `rkp exec ncc build` its command: a program in one file, with the files it reads by their place and its native addons beside it.
- `rkp('bun', options)` replaces `Bun.build(options)`, in Bun and in Node: entries, pages, splitting, names, maps, plugins, `define`, `env`, `features`, `files` and the rest. Executables, bytecode and declaration files are not made.
- `--external ./src/big.js`, a file of the project, leaves that file outside, and the output imports it from where it is.
- `--drop NAME` removes the calls of a function, and `--drop-labels` the statements with a label (API: `drop`, `dropLabels`, also in `rkp('esbuild', …)`, where `dropLabels` had no effect).
- `rkp('tsdown', options)`, `rkp('tsup', options)`, `rkp('unbuild', …)` and `rkp('bunchee', …)` replace the build functions of those tools, and `rkp exec tsdown` and the others their commands.
- `--loader .EXT=copy` copies a file to the output and keeps the import, which then leads to the copy: for native addons (`.node`), for example.
- `rkp('rsbuild', options)` and `rkp('rslib', options)` replace `createRsbuild` and `createRslib` in a program, with the plugins, hooks and development server of the project.
- `rkp.minify` replaces `minify` of Terser, UglifyJS, swc, `oxc-minify` and csso: `rkp.minify('terser', code, options)`. `rkp.transform('swc', code, options)` replaces `transform` of swc, and `rkp.transpileModule('typescript', code, options)` replaces `ts.transpileModule`. What is different is in [the guide](docs/migrate/text-tools.md).
- CSS for older browsers. A target that names browsers (`--target chrome80,safari13`, a browserslist, or `build.target` and `build.cssTarget` of a Vite configuration) rewrites nested rules, `:is()`, media ranges,
  logical properties, `inset`, new colors and `image-set()`, and adds prefixes. Without a target in the configuration Vite's default browsers are used for style sheets. See [building](docs/building.md).
- `rkp.transform('lightningcss', options)` replaces `transform` of Lightning CSS, and so do `bundle`, `bundleAsync`, `transformStyleAttribute` and `browserslistToTargets`.
- `--css-module-names '[name]__[local]'` (API: `cssModuleNames`) says what the classes of CSS modules are called. `css.modules` of a Vite configuration is read for it, and `module.generator['css/module']` of webpack and Rspack.
- `rkp.transform({ code, file: 'a.ts' })` and `rkp.minify({ code })` compile and minify one text with Pack's own options. `transformSync` and `minifySync` wait for the answer.
- `--interop auto|default|compat` (API: `interop`) says what the default import of an external module is, and `output.interop` of a Rollup or Rolldown configuration is read.
- `--keep-name`, `--top-level`, `--minify-target`, `--all-comments`, `--charset ascii` and `--inline-script`. See the [options](docs/options.md).

### Changed

- Builds with plugins are faster: answers of the plugins that are ready together are sent in one write, and the `environment` of a plugin context is made only when a plugin asks for it. A project
  of 2,000 modules with four plugins builds in 194 ms instead of 264.
- Plugins are asked about all imports of a module at the same time, as in Rollup, and not one after another. With this a rebuild of `ng serve` takes 0.19 s instead of 0.21.
- Plugins with filters (those of esbuild, and `filter` of Rollup's hooks) are not asked about imports that none of the filters matches.
- In a rebuild with plugins, a module whose loaded text is what it was is not sent to the program again, and plugins are asked to load all files that a module brings in at once.
  With this and the change before, a rebuild of `ng serve` takes 0.132 s instead of 0.155, on the same small application. That is as long as with
  Angular's own build (a median of 0.135 s for both, in ten runs of each).
- In `cjs`, `umd` and `iife` output the default import of an external module that says `__esModule` is its `default`. Until now it was the whole module. Files that Node runs as ES modules (`.mjs`, or a package with `"type": "module"`) still get the whole module, as in Node. `--interop default` gives the old result.
- Class fields of TypeScript files follow `useDefineForClassFields`, and without it the `target` in `tsconfig.json`, as in TypeScript. With a target older than `es2022` they are assigned in the constructor, after the parameter properties. Until now such a field was set before them, so `url = this.service.url` failed when `service` was a parameter property.

### Fixed

- With `--splitting`, `require()` of an ES module whose own imports are in another file failed with `init_… is not defined`.
- `new URL('./note.txt', import.meta.url)` copies the file and points at the copy, as for pictures. So it does for Markdown, HTML, CSS and JSON. Until now the address stayed as written, and led nowhere from the output.
- `url()` in a Sass or Less file that another one imports is looked for beside the file it is written in, when it is there. Until now only beside the importing one.
- A plugin that answers `moduleSideEffects: true` keeps a module whose package says `"sideEffects": false`.
- What `require()` gives of an ES module says `__esModule`, as with webpack and esbuild. Until now CommonJS code that looks at it (`m.__esModule ? m.default : m`, what Babel and TypeScript write) got the whole module where it wanted its `default`.
- `const { NAME } = process.env` gets what `--define:process.env.NAME=…` says.
- With `--packages external`, plugins are asked before a name is left outside, so `virtual:x` and an alias such as `@/x` are found.
- Settings that a project gives as `rolldownOptions` and a plugin as `rollupOptions`, or the other way around, are merged, as in Vite. Only one of the two was used.
- A file that was changed twice within a few milliseconds, to a text of the same length, could stay as it was in a rebuild that a program asks for (`context.rebuild()` of esbuild). File times do not tell the two apart.
- On macOS, `rkp.transform` and `rkp.minify` of a tool whose function does not wait, and `buildSync` of esbuild with `stdin`, could hang for good, in one of some thousand calls: Node stops in the middle of handing the text over. They hand it over as a file now.
- A file with an error is reported once. What other files import from it is no longer called missing.
- In the place of esbuild, Bun, tsup and others built on them, `require('x')` and `import('x')` of something that is nowhere fail the build, unless the program catches the error. Until now this was a warning, as it still is in Pack's own commands.
- A package that a plugin leaves outside under another name had its old name in `require()` and `import()`.
- Two different files with one name in the output (`--asset-names '[name]'` with `a/logo.svg` and `b/logo.svg`) were written over each other. That is an error now.
- Scripts that Rsbuild's, webpack's and Rspack's commands have Pack write carried a loader for style sheets that nothing loads later, and exports that nothing can read. A small script with a style sheet is 46 bytes, and was 675. A file that is loaded later is about 135 bytes smaller.
- `let a, b;` and other declarations of several names at the top of an ES module stayed `let` or `const` with `--target es5`.
- What only a call of `console` used stayed in the bundle with `--drop console`.
- An entry without imports and exports had the wrapper of a CommonJS file around it: a file of 20 bytes became one of 300.
- On Windows a source map named files on another drive than the output with a path that leads nowhere. They have their whole path.
- Style sheets are as small with `--sourcemap` as without. Until now some of the shortening was left out when a map was asked for.
- A source map had no place for the rule after an address in quotes (`url("a.png")`).
- A CommonJS file says its export names in a way that Node finds, so `import { name } from './file.cjs'` works, also when minified. Until now only `--exports auto` did that, and not with `--minify`.
- A misspelled option beside a right one is a type error: `rkp('vite', { root: '.', plugin: [] })`.
- `buildStart` of a Rollup plugin was given an `input` with names inside a list.
- `source.define` of an Rslib configuration was left out of CommonJS libraries.
- A CSS module exports the names of its `@keyframes`, so a script can set `style.animation`. Under webpack and Rspack every name is a named export, `card-box` too.
- `composes: name from global` in a CSS module exported the name with the prefix of a local class when the sheet had a class of that name.
- With a target that does not know colors of eight digits (Internet Explorer 11, Chrome 61), `rgba(255, 0, 0, .5)` was shortened to `#ff000080`.
- With `--minify`, names inside `with (object) { … }` were shortened or replaced by their value, although the object may have a property of that name. They stay as they are written.
- `--no-bundle` and `rkp.transform('esbuild', …)` without a format: a script that starts with `"use strict"` keeps it.
- Two words could become one where the source has no space between them, as code that was minified before often has none: `return"production"===process.env.NODE_ENV?x:y` became `returnx`. It happened with definitions, type casts (`return<T>x`), JSX, lowered syntax and members of a namespace, mostly without `--minify`.
- `rkp serve --hmr`: a style sheet that a plugin's `handleHotUpdate` names, or that changes together with another file, is swapped in the page. The page was loaded again.
- `rkp exec` passes a signal to stop on to the command that it runs.
- A page of `rkp serve` that loaded while a file changed could miss the change, and stayed as it was until the next one. It now hears of it when it connects.
- A file that a plugin resolves with `moduleSideEffects: false` is left out when nothing of it is used. It stayed unless the plugin loaded it as well.
- Plugins see the files that they gave with `this.emitFile` while modules were read in the `bundle` of `generateBundle`, as with Rollup.
- In an `iife`, a variable of the program could hide the global that an external module is read from.
- With a Vite configuration on Windows, plugins get the ids of modules with `/`, as Vite gives them. A plugin that looked for `/src/` in an id found nothing.
- `rkp serve` shows the page that a plugin of the configuration makes (`HtmlWebpackPlugin`, `HtmlRspackPlugin`), and not one of its own; with several entries, each page loads its own script. `publicDir` of a Vite config is used.
- webpack's `done` and `afterEmit` hooks are called under `rkp serve`.
- `--preserve-modules` with a webpack configuration for Vue: the files for the parts of a component had the whole request of their loaders in the name, which could be longer than a file system allows.
- With a webpack or Rspack configuration that makes its page (`HtmlWebpackPlugin`, `HtmlRspackPlugin`), a chunk that is loaded later brings its style sheets with it. They were written, and nothing loaded them.
- The page gets the style sheets of its scripts also when sheets and scripts are named by different patterns.
- Loaders get the source map of the loader before them (`resolve-url-loader` after `sass-loader` needs it), and `output.publicPath` of the configuration when `--public-path` is not given.
- `rkp bundle --app` with `--list-files`, `--metafile` or `--depfile`: the file tells of all environments. It had only the one built last, and not the files copied from `public/`.
- A webpack configuration with `mini-css-extract-plugin` and a template for the names of the output (`--entry-names=[name]-[hash]`), or with `--preserve-modules`: the build failed at the first style sheet.
- webpack loaders and rules:
  - Requests that give the module a name (`App.vue.ts!=!loader!App.vue`), which newer versions of the Vue and Svelte loaders make, are understood.
  - Rules that a plugin adds are used. Those of `VueLoaderPlugin` were not.
  - A rule with `with: { type: 'text' }` is used for imports that have the attribute, and not for all. Rules for `new URL()` only (`dependency: 'url'`) and for data URLs (`mimetype`) are not used for imports.
  - A loader that puts another loader into a request no longer loses the options of that one when they are an object.
  - Style sheets extracted with the loaders of Rspack and Rslib go through Pack's own style sheets, as with `mini-css-extract-plugin`.
- Rspack's own `DefinePlugin`, `ProvidePlugin`, `BannerPlugin`, `IgnorePlugin` and `NormalModuleReplacementPlugin` in an `rspack.config.js` are carried out. They did nothing, without a warning, and `BannerPlugin` failed the build.
- Plugins get the attributes of an import (`with { type: 'text' }`) in `resolveId`. They were always empty.
- A component (`App.vue`) in a package with `"type": "module"` that imports CommonJS with `__esModule` gets its `default`, as in webpack. Node's rule is for JavaScript and TypeScript files.
- The `#!` line of an entry was left out of the output.
- `--target es5`: generators and async functions gave code that does not parse for `for (var name in object)`, for a `let` without a value in a loop, and for some statements without a `;`.
- `--no-bundle --minify` of a script removed `"use strict"` from functions, so `this` was the global object in them.
- Decorators with `experimentalDecorators` were left in the code of a class in a function, in a namespace, or in a file without `import` and `export`.
- With `--target es5`, a parameter property of a class with a parent was set on the wrong object, and a constructor that did not end with `;` gave code that does not parse.

## 0.8.0-beta.0 - 2026-12-31

Tools that are built on a bundler run on Pack: Vitest, Storybook and Angular, each with `rkp exec` before the command it has now. Plugins of esbuild and Vite work in more cases, and
`@rathkit/nx-plugin` gets generators in a release of its own.

In the container benchmark of this release (pack-bench `published/2026-12-31-f83b39c-b6e6f31.json`, [docs/benchmarks.md](docs/benchmarks.md)) Pack is first on every
workload in build time and memory (plain, minified and with a source map), size in bytes, with gzip and with brotli, first build, rebuild time and memory in watch mode, and
start, update and memory of the development server. Outputs of other tools that do not work are not compared. The first build in
watch mode, where 0.7.0-beta.0 was behind in some cases, is close in two: the TypeScript compiler with `--minify` (155 ms, Bun 158) and Zod with `--minify` (11.4 ms, Bun 11.8).

Against the published run of 0.7.0-beta.0:

- The first build in watch mode takes a fifth less time in the median. It is now timed seven times, not once, so the two runs are not measured alike.
- Builds take as long as before (0.3% more in the median, where the other tools took 1% less). Slowest against before: lodash-es plain, 10.7 ms instead of 10.3.
- Of the 30 rebuilds 14 are faster. Six are slower by more than 5%, each by 0.1 to 0.3 ms.
- Minifying the TypeScript compiler takes 98 MB instead of 103. Watching it with `--minify` takes 98 MB instead of 91.

The corpus run of this version (run 52881196990) builds and checks all 68 projects.

### Added

- `rkp exec vitest` runs Vitest with the project's modules made ready by Pack, all that the tests need in one go. Vitest, its configuration and the plugins stay as they are
  ([#44](https://github.com/rathkit/pack/issues/44)).
- `--supported:NAME=true|false` (`supported` in the API) says of one feature whether the output may use it, whatever the target says: `--supported:async-await=false` rewrites `await` for `zone.js`.
- `rkp exec storybook build` builds a Storybook that uses its Vite builder ([#43](https://github.com/rathkit/pack/issues/43)).
- `rkp exec ng build` and `rkp exec ng serve` build Angular applications (the `application` builder) with Pack in place of esbuild ([#45](https://github.com/rathkit/pack/issues/45)).
  Angular still compiles the templates, and the style sheets of components stay with esbuild.
- Pages of a Vite config may come from plugins: `resolveId` and `load` are asked for a page, `transformIndexHtml` hooks with the order `pre` run before its scripts are looked for,
  and a script of a page may be a module of a plugin.

### Changed

- `--watch` with plugins reads a module again only when a plugin gives another text for it, and a build whose plugins do not look at the finished files no longer hands them over.
- In the metafile, the file of an `import()` has an `entryPoint`, as in esbuild.
- A build with `--splitting` and `--sourcemap` that writes many chunks is faster: for the map of each chunk, Pack looked at the modules of all chunks. Of 1,500 small chunks it takes 0.29 s
  instead of 0.61 s.
- The first build after `--watch` starts is nearly as fast as a build without it. What it keeps for the next build was worked out on one core; now it is shared out, as in a build
  ([#416](https://github.com/rathkit/pack/issues/416)).
- `--minify` is much faster on long rows of functions that are each called once, by the one before: 50,000 modules of that kind take 1.4 s instead of 3.7 s, and 630 MB instead of 840 with a
  source map. The output is the same ([#420](https://github.com/rathkit/pack/issues/420)).
- `--minify` of a big program takes less memory (the TypeScript compiler 96 MB instead of 101), and its first build with `--watch` is about 4% faster: less of it is parsed twice, and memory is
  no longer given back to the system before the output is written, unless a source map still has to be made ([#416](https://github.com/rathkit/pack/issues/416)).

### Fixed

- Plugins of esbuild ([#439](https://github.com/rathkit/pack/issues/439)): `build.resolve()` works again (it always failed in 0.7.0-beta.0), passes on `pluginData`, `namespace` and `resolveDir`, asks
  every plugin and gives the `sideEffects` of the package. `contents` may be bytes for a loader that reads text, `pluginData` of one plugin reaches the others, and a namespace may have colons.
- A file that says in a comment how its JSX is compiled (`/** @jsxImportSource @emotion/react */`, `@jsx`, `@jsxFrag`, `@jsxRuntime`) is compiled that way. The comments were ignored, without a
  warning ([#422](https://github.com/rathkit/pack/issues/422)).
- TypeScript in code without semicolons: a class field named `get`, `set` or `static` that only has a type (`get!: number`) was written as a syntax error, and `--minify` stopped
  ([#425](https://github.com/rathkit/pack/issues/425)).
- Code without semicolons in `rkp serve --hmr`: a call of an imported function was read as a call of the line before, when that line ends with JSX or a comment stands between the two
  ([#426](https://github.com/rathkit/pack/issues/426)).
- An error in a function called through its module (`(0, x.y)()`) is shown by source maps where the name of the function is, not a few columns after it.
- What a plugin's `config` hook writes into the config it is given is no longer lost. Only what it returned was used.
- `resolve.alias` given as an object no longer stops working when a plugin adds an alias.
- `rkp bundle --app` and `rkp exec`: without an input the page of the project (`index.html`) is built, and a build of pages that finds none fails instead of writing nothing. Pages are
  written at their place in the project, their scripts are named like Vite's (`assets/name-hash.js`), and `build.copyPublicDir: false` is followed.
- Plugins' `renderStart`, `banner`, `footer`, `intro` and `outro` hooks are called ([#431](https://github.com/rathkit/pack/issues/431)).
- `rkp bundle --app` and `rkp exec` empty an output folder in the project before they write to it, as Vite does, unless `build.emptyOutDir` is `false`. What the app's other
  environments write there stays, and so does `.git` ([#430](https://github.com/rathkit/pack/issues/430)).
- `rkp exec vite build` builds with Pack. It was Vite's own build, and nothing said so ([#432](https://github.com/rathkit/pack/issues/432)).
- `rkp serve` works with the current `@vitejs/plugin-react`, and in a project that has this plugin but not the `react-refresh` package an edited component keeps its state: the copy inside
  the plugin is used ([#433](https://github.com/rathkit/pack/issues/433)).
- `rkp bundle --app` writes to the `build.outDir` of the config, which was ignored unless an environment had one of its own. `--dts` writes the declarations beside the output when the
  `tsconfig.json` has a `rootDir` ([#434](https://github.com/rathkit/pack/issues/434)).
- Module federation ([#436](https://github.com/rathkit/pack/issues/436)): a page can be the entry of a host or a remote, with `rkp bundle` and `rkp serve`. A shared package that reads another one
  (React DOM reads React) works when a host takes the copy of a remote; it stopped with "was read before it was loaded". With the options of `@module-federation/vite` the container is an ES
  module, as that plugin writes it, and no longer a script (`library: { type: 'var' }` gives a script). A host that is served reloads when such a remote changes.

## 0.7.1-beta.0 - 2026-12-30

**Update if you use `--minify` with 0.6.0-beta.0 or 0.7.0-beta.0.** It could write a program that does something else, without a message. This version is 0.7.0-beta.0 with that fixed, and
nothing else is changed.

### Fixed

- **A value read before an assignment could be lost** ([#437](https://github.com/rathkit/pack/issues/437)), since 0.6.0-beta.0. With a variable that is declared without a value and assigned in
  one place (`let current;`), `const previous = current; current = next; return previous;` returned the new value. The TypeScript compiler has one such place, in its formatter.
- **Output that does not parse**, since 0.6.0-beta.0: a call in an expression (`if (a) told(a)`) of a function that comes to nothing (`hook?.()` where `hook` is always `null`) left an
  operator with nothing after it.
- The build stopped (`is not a char boundary`) when a function was moved whose name starts with a letter outside ASCII, as Angular's own names do (`ɵ`).

`tools/run-bindings.mjs` compares 3,080 small programs with their minified form on every change. 0.7.0-beta.0 got 168 of them wrong.

## 0.7.0-beta.0 - 2026-12-29

Pack builds whole apps of Vite's frameworks: SvelteKit and React Router with `rkp bundle --app`, Astro and Nuxt with `rkp exec`. `rkp serve` serves html pages and follows the
server settings of a Vite config, and the minifier leaves out more of what a program never uses.

**Update if you use `--minify` or `--sourcemap`.** Three bugs of 0.6.0-beta.0 are fixed:

- `--minify` could write a syntax error, `let f=k=>k?1:2;,g=1`, after an arrow function that ends with an `if` whose `else` returns.
- `--minify` could write a syntax error for two `if`s in a row with the same body, when that body ends with an `if` and a `return`.
- `--sourcemap` stopped the build of a program with characters from U+E000 to U+E003 (`express` has them through `iconv-lite`, icon fonts do too), or lost U+E002 from what was written.

In the container benchmark of this release (pack-bench `published/2026-12-30-b18a527-28a43bb.json`, [docs/benchmarks.md](docs/benchmarks.md)) Pack is first on every
workload in build time and memory (plain, minified and with a source map), size in bytes, with gzip and with brotli, rebuild time and memory in watch mode, and
start, update and memory of the development server. It is not first in the first build after watch mode starts: Bun was ahead on 3 of 15 workloads minified and on 2 plain, esbuild and Parcel 3 on 1 plain
([#416](https://github.com/rathkit/pack/issues/416)).

Against the published run of 0.6.0-beta.0, beside which the other tools' builds were about 2% slower this time:

- Pack's builds were 1% slower in the median. TypeScript builds in 77 ms instead of 102. Slower by 5% or more: the Solid app minified (8.9 ms instead of 8.3), the Svelte app plain
  (6.1 instead of 5.6) and with a source map (8.5 instead of 8.1), and rxjs with a source map (8.8 instead of 8.4).
- Of the 30 rebuilds 17 are faster and 13 slower, 7 of them by more than 5%: six by 0.1 to 0.6 ms, and TypeScript with `--minify` by 2.2 (21.5 ms).
- A build takes 1 to 1.5 MB more memory in most cases, because the program itself is larger. The development server takes a fifth less.

This section was corrected on 2026-12-30: the benchmark was run again on the released commit, and the first build in watch mode was missing.

The corpus run of this version (run 52579627905) builds and checks all 68 projects.

### Added

- `rkp serve` takes html pages, as `rkp bundle` does: `rkp serve index.html --hmr`. The page was taken for a text file, and its scripts were served as they were written.
  An address that is no file shows the page, for a router in it, and an edited page loads again.
- `@rathkit/pack/client`: types for imported pictures, text, CSS modules and workers, `import.meta.env` and `import.meta.hot`.
- `rkp --help`, `rkp bundle --help` and `rkp serve --help` print the commands and every option with what it does. An option that does not exist names the one that was probably meant.
- `AGENTS.md` in the npm package: how to set up each kind of project and what differs from other bundlers, for coding agents. `examples/` has whole projects.
- Every option with a value can be written `--name=VALUE`, and `--name:VALUE` if it can be given more than once. `--alias`, `--define`, `--loader`, `--environment` and 11 others took only some of the forms.
- `rkp serve` reads `port`, `strictPort`, `host`, `https`, `headers`, `allowedHosts`, `cors`, `hmr.overlay` and `open` of `server` in a Vite config, and has `--open`.
- `rkp serve` reads `server.proxy` of a Vite config: requests are passed on to another server, with event streams, WebSockets, `rewrite`, `bypass` and `configure`. It was left out without a word.
- `--ssr` builds a program for a server, as `vite build --ssr` does: `import.meta.env.SSR` is true, installed packages stay outside the bundle (`ssr.noExternal` and `ssr.external` change that), and class names and file names are those of the build for the page. `--environment NAME` builds an environment of a Vite config, and plugins get `this.environment`, `options.ssr`, `isSsrBuild` and `applyToEnvironment`.
- `--app` builds every environment of a Vite config in one command, as `vite build --app` does: plugins' `buildApp` hooks decide the order and see the files of each build, and the plugins can be shared by all of them.
- Output names may have folders (`--entry-names=js/[name].[hash]`), an entry can be given a name (`pages/home=src/home.js`, and `entryPoints: { name: file }` in the JavaScript API), and an environment of a Vite config names its files by its `input` keys, `entryFileNames`, `chunkFileNames` and `assetFileNames`.
- `build.manifest` of a Vite config writes `.vite/manifest.json` for the environments that `--app` or `--environment` builds, and plugins see `chunk.viteMetadata`.
- Builds of an environment (`--app`, `--environment`) take more of a Vite config: the config's own `build` settings, `base`, `publicDir`,
  `experimental.renderBuiltUrl` and `output.paths`. A lazy page's style sheets are loaded before the page runs. A SvelteKit app with adapter-node builds
  with `rkp bundle --app --config vite.config.js` and runs, in one script as well (`bundleStrategy` `single` and `inline`) and with a service worker.
- An environment of a Vite config decides how its output is cut into files: `output.format` and `output.name`, `codeSplitting: false`, groups of modules (`codeSplitting.groups`, or `manualChunks` as a function),
  `build.cssCodeSplit: false` and `build.cssMinify`.
- Images, fonts and other files under 4 KB are written into the scripts and style sheets of a Vite app as data URLs, as `build.assetsInlineLimit` has it (a number or a function), which saves a request for each.
- `--global-name` takes a name with dots (`site.app`).
- `import(/* @vite-ignore */ path)` is left alone without a warning, as is one with `/* webpackIgnore: true */`.
- `./w.js?worker` in code for a server is built as a program of the page, the same file in both builds, and `worker.rolldownOptions.output.entryFileNames` of a Vite config names it. `new Worker(new URL(...))` there stays as written, as in Vite.
- `new URL()` and `new Worker(new URL())` find a file named without `./` (`new URL("x.wasm", import.meta.url)`), a worker by a path from the root of the project or one that a plugin resolves, and every file that a template can name
  (`` new URL(`./img/${name}.png`, import.meta.url) ``).
- Under `rkp serve --hmr`, the modules a Vite plugin returns from `handleHotUpdate` or `hotUpdate` are the ones swapped in the page, and `server.moduleGraph` has the modules of the last build (it was empty). A module that accepts two changed modules has its callback called once.
- A React Router app in framework mode builds with `rkp bundle --app --config vite.config.ts` and runs. Vite plugins get TypeScript and JSX as JavaScript, as Vite gives it to them, unless they say `enforce: 'pre'`
  (or the config says `oxc: false`); a module that none of them changes is still bundled from its source. A `config` hook gets what the hooks before it returned, and an entry can have a query (`app/root.tsx?route`).
- `rkp exec COMMAND` runs a framework's own command and does the bundling that it asks Vite for: `rkp exec astro build` builds an Astro app, as static pages or with a server. The command is the one in
  `node_modules/.bin`, and everything else it uses of Vite is the project's own. `rkp exec nuxt build` builds a Nuxt app; the last step, which packs the server, is Nuxt's own.
- `./part.css?inline` is the text of the finished style sheet, as in Vite: the sheets it imports are in it, and the files it points to are data URLs. It was a data URL of the file.
- `outputOptions` hooks of plugins are run for the environments of a Vite config, `generateBundle`, `renderChunk` and `writeBundle` get the config's output options, and `codeSplitting.groups` knows the tag `$initial`. A group takes what its modules use, not all that an index file they import passes on. The only entry of an app goes in the file of its `$initial` group, which then says what is loaded later (Nuxt prefetches that), unless `preserveEntrySignatures` forbids the file to export more.
- `renderChunk` hooks get all the chunks of the output as `meta.chunks`, as in Rollup; it was empty. Nuxt's files import the entry as `#entry` with it.

### Changed

- The released programs are compiled with a profile of real builds, which takes 3 to 7% off the processor time of a build.
- Plugins, `rkp serve` with plugins and `rkp exec` run on Node 22.15 and later; they needed 24.
- With `--splitting`, a CommonJS or JSON file that only `import()` loads gets a file of its own, as an ES module does. It was part of the file with the `import()`, so a library or data that a program loads when it needs it was loaded at the start.
- With `worker.format: 'es'` in a Vite config, what a worker loads with `import()` is in files of its own, named by `worker.rolldownOptions.output.chunkFileNames`. A worker was always one file. Inline workers still are.
- The files of an environment of a Vite config that names none are named as Vite names them: `assets/[name]-[hash]` for chunks, workers, style sheets and copied files.
- Hooks of plugins run in the order they ask for (`order: 'pre'` and `'post'`). That was so for hooks of the config only. With a Vite config, a `resolveId` hook that comes last is asked only for what Pack did not find.
- `this.resolve` of a package that a server build leaves to the server says it is external.
- Groups of modules in a Vite config take style sheets too.
- A source map that a plugin returns from `load` is followed when another plugin changes the module, and `{ mappings: '' }` names no source.
- `import.meta.hot` is `undefined` in a build, as in Vite, so what is only for the development server is left out.
- Minified output of several files (`--splitting`) has constants written as their values, as output of one file did: `if (DEV)` around a flag of another module is decided in every file, and what it leaves out is gone.
- A constant that a module imports (`false`, `true`, `null`; Svelte's `DEV` and `BROWSER` are two) decides what the module uses, so `if (DEV) { report() }`
  does not keep `report`, nor does it in output that is not minified.
- An assignment to a variable of a module that nothing reads (`encode = (data) => format(data)` in a function that sets up a library) is left
  out, with all that only it uses. So is one in a function that nothing calls.
- A `let` or `const` that nothing assigns after its declaration (`let invalid = false` in a component that never sets it) decides what is used in the same way, in any scope.
- So does a variable that only functions nothing calls assign: Svelte's flags for its asynchronous and older modes, in a program that turns neither on.
- A module that `import()` loads has only what its exports and its effects use, as an entry has. Everything in it was kept.
- A call of a function that does nothing or only makes a value, whose result nothing takes, is left out inside functions too, with all that its arguments use:
  `onMount(() => { ... })` in a build for a server, where `onMount` is empty. Constants that a library declares with `var` are followed as those with `const` are.
- With `--minify`, more text is written with its characters and not their escapes: Latin text with accents of several blocks, and short Chinese, Japanese and Korean words.
- What comes after a statement that always leaves (`if (!DEV) return;` in a finished program) is left out of the function, with all that only it uses, also in output that is not minified: Svelte without minifying is 1% smaller with gzip.
- A class that nothing uses is left out also when it has a member named with a symbol (`[Symbol.iterator]() {}`) or extends `URL`, `EventTarget` or another class that browsers and servers have, and so is the
  call of a `const make = () => ({ ... })` whose result nothing uses, as that of a `function` was.
- Output that is not minified leaves out more of what means nothing: parentheses that change nothing (`(a = b), (c = d)`), the second name of `{ a: a }`, the semicolon in `{ return a; }`, what types leave behind (`constructor( a,  b)`),
  and the line breaks inside objects, lists of variables and short bodies of an `if` or a loop when nothing in them needs a line of its own (a function of several lines and a comment that stays do). The program is the same. React is
  2.2% smaller (2.8% with gzip and with brotli), date-fns and tsapp500 2.1%, zod 1.9%, monorepo 1.2%, three.js 1.0%; no measured workload has more bytes.
- The layout of long files is worked out by several threads, and that of modules that are not in the output not at all: a plain build of TypeScript is 22% faster, three.js 13%, Vue 12%, React 6%. That of Preact takes 0.2 ms longer (4%).
- A function that is in a minified bundle twice, because two builds of one library are in it, gets the same names in both, so that it compresses to almost nothing the second time: React with its server renderers is 6.2% smaller with brotli
  (36,182 bytes instead of 38,592; gzip and bytes are the same).
- Short names are handed out with the letters in a better order: 125 of 200 packages are smaller with gzip and 33 are larger, by 0.02% on average.
- `--minify` writes more constants of the top level where they are read: `-1`, `0 / 0` (`NaN`), `1 / 0` and what is worked out from another constant (`MAX - 1`), as it did for `7` and `1 << 4`. lodash is 84 bytes smaller with gzip.
- A function that another module only hands on (`[make].map(...)`, `use(make)`) stays with the module that declares it. It was moved next to that use, where it cannot be written in place.
- In a bundle of many small modules the short names follow the order of the modules, which compresses better: the monorepo app is 6.6% smaller with brotli and tsapp500 2.3% (0.5% and 0.1% with gzip).
- `--minify` writes a string in brackets (`map['[object Array]']`) with double quotes like the others, so that equal strings are equal text: 33 of 200 packages are smaller with gzip and none is larger; lodash is 100 bytes smaller with
  brotli.
- What the files of one minified build take from each other goes by names of one or two letters (`export { t as a }`), as the names inside the files do. What an entry point or `import()` gives keeps its names, and so do
  `--preserve-modules` and output that is not minified.
- `"name" in ns`, where `ns` is `import * as ns`, is written as `true` or `false` when the bundle knows, and does not keep every export of the module. reka-ui asks Vue so: a small Nuxt UI app is 4% smaller with gzip, with the next change.
- A call of a function that only makes a value (`const useData = makeUseData()`) goes with a name nothing reads also when the function has parameters with a plain default (`options = {}`) or its body has a block in it.
- `--minify` writes four more things shorter: `!!a` in a condition is `a`, `(new A(b)).c` is `new A(b).c`, a class field that is given `undefined` has no value,
  and a constant in a template is part of its text (`` `<!--${"[?"}${n}-->` ``). 46 of 200 packages are smaller with gzip and one is 2 bytes larger.
- `--minify` leaves out the `break` that ends a `switch` and the `continue` that ends a loop, and writes `a ? a : b` as `a || b` and `!(a === b)` as `a !== b`.
- `--minify` writes strings beside each other as one wherever they are in a sum (`x + "a" + "b"`), and a string constant is written into the sums that read it where that is no longer.
- `--minify` turns a test for no bits around where that is shorter: `if ((a.flags & 16) === 0) b()` is `a.flags&16||b()`, and `(a.flags & 16) === 0 ? b : c` is `a.flags&16?c:b`, also when the mask is several numbers (`16 | 2`).
- `--minify` writes a second name (`var castRest = baseRest`) as the first, and declares a constant that several modules have once. lodash is smaller than any other tool's again, by every measure.
- The development server makes a source map when the browser asks for it (its developer tools are open), and not with every build. It takes less memory (three.js 38 MB instead of 49, an app of 1,500 modules 180 MB instead of
  222) and starts sooner (three.js 29 ms instead of 37, React 16 instead of 20).
- `--minify` writes text with the characters it is made of (`"\u064A\u0645\u0643"` is `"يمك"`, `inv\xe1lida` is `inválida`), in strings and in templates that no tag reads. What cannot be seen, and tables of characters, stay escapes.
  A search page with its texts in 40 languages is 17% smaller (1.8% with gzip, 1.9% with brotli). Programs without such text are the same.
- The development server with `--hmr` writes each module as soon as it is read, on several threads, and keeps the finished modules for the next build in place of what they were made from. An app of 1,500 modules takes 98 MB instead of 180,
  starts in 69 ms instead of 93, and has its new script 30 ms after a change instead of 53. The update for the page is sent sooner too (three.js 0.9 ms instead of 1.2).
- `--watch` takes less memory, above all with `--minify`: at most 93 MB for TypeScript instead of 180, and 34 MB for three.js instead of 45. The first rebuild of TypeScript takes 21 ms instead of 78, and each rebuild of
  three.js 8 ms instead of 12.
- Minified style sheets leave out more that means nothing: the spaces around `*` and `/` (`calc(2*var(--x))`), a zero blur or spread of a shadow, and `0%` and `100%` at the ends of a gradient. Of 156 real style sheets
  68 are smaller and none is larger.
- The declarations of a rule in a minified style sheet are put in the order that is smallest with gzip, where that changes nothing on the page: what sets a part of the same (`margin` and `margin-top`) keeps its order. A script that
  lists the declarations of a rule sees them in that order. Files up to 64 KB, without a source map. 124 of 156 real style sheets are smaller with gzip, none is larger.
- `--minify` writes fonts in style sheets shorter: names without single quotes as it did without double ones, `U+0460-052F` as `U+460-52F`, `U+1F00-1FFF` as
  `U+1F??`, and `src` with no space before `format()` and with one kind of quotes.
- A line height in a minified style sheet has no more digits than browsers keep of it: `1.4285714286` is `1.42857143`.
- What a build takes from a module that stays outside it (`--external`, `--packages=external`) is one `import` statement where it can be. There was one for the module
  and one more for every name.
- Each file of a build of several files has only the helper functions it uses. One that any file needed was in all of them.
- Of a JSON file that a program only imports, the bundle has what the program reads: `import pkg from "./package.json"` and `pkg.version` is `"1.2.3"`, also
  with `import { version }` and `import * as pkg`. It had the whole file and a CommonJS wrapper, which is left out for a file that is used whole too.
- A variable that only code left out of the bundle would change is its first value, and what it decides goes with it. In a page made with Svelte nothing sets
  a custom renderer, so the code for one is not in the bundle.

### Fixed

- A program that has characters from U+E000 to U+E003 (icon fonts, and packages with tables of encodings: `express` through `iconv-lite`) stopped a build with `--sourcemap`, or lost
  the character U+E002 in what was written. Such files had no positions in the map either.
- A config in TypeScript that Node does not read itself (one with an `enum`, or any before Node 22.18) is bundled first, as one with imports without an extension was. It was an error.
- The `rkp` command of the npm package passes on the signals it gets: when it was stopped, `rkp serve` went on and kept its port.
- The `errors` and `warnings` of `build()` hold the messages that name a file and a line, which were left out: a build that failed on a missing import had no errors in its `BuildError`.
- `rkp serve --https` on Node 22: a request for a WebSocket no longer ends the process that speaks TLS.
- `rkp serve --hmr`: `import.meta.hot.invalidate()` hands an update on to what imports the module. It ran the module itself again, without end when it was called from `accept`, as Vite's guide shows it.
  `prune()` calls its callback when nothing imports the module any more, and `decline()` has no effect, as in Vite; it made the page reload.
- `rkp serve`: a port that another program has at `127.0.0.1` or at `[::1]` alone is an error. The server went up at the other of the two addresses, so a browser could reach either program.
- `rkp serve` no longer gives certificates and keys of the project's folder (`server.key`, `cert.pem`) to pages of its own.
- `import("./data.json", { with: { type: "json" } })` was left as written, with a path that is not in the output. It loads the file from the bundle, as without the second argument.
- `codeSplitting.groups` of a Vite config takes every module that a group's test fits, also one that only one entry reaches.
- `this.resolve` finds a file whose path has a query (`./page.vue?macro=true`).
- A server build names the file of an installed package that has no `exports` (`import "pkg/dir"` becomes `pkg/dir/index.js`), which Node needs.
- The files that a worker copies have one address, from the worker's own folder. The same worker could be written twice, and one of the two looked for its files in a folder that was not there.
- In a script that is no ES module (`--format iife`) `import.meta.url` is the address of the script. It was `undefined`, so `new URL("./logo.png", import.meta.url)` stopped the script with an error.
- With `--watch` and in `rkp serve`, a file that was written or added within about a millisecond (15 on Windows) of the first build reading it could be missed until its next change.
- When two plugins changed one file, the source map of the two together led to wrong lines, and a plugin that asked for it (`getCombinedSourcemap()`) could get places below zero, which some readers refuse. Maps now go back through every plugin to the lines as written.
- A `[hash]` in `--entry-names` or `--chunk-names` is one of the finished file and of the files it loads. It was one of the sources, so a file
  that exported more, or a script whose style sheet had changed, could keep its name, and a browser could run the old file with the new page (#393).
- That hash is made after the `renderChunk` hooks of plugins. A file that only a hook had changed kept its name (#405).
- `--minify` could write a `;` too many, a syntax error, after an arrow function that ends with an `if` whose `else` returns:
  `const f = k => { if (k) { return 1 } else { return 2 } }; const g = 1;` became `let f=k=>k?1:2;,g=1`.
- `--minify` could write a syntax error for two `if`s in a row with the same body, when that body ends with an `if` and a `return`
  (`if (a) { if (p) return f(1); return f(); } if (b) { if (p) return f(1); return f(); }`).
- `--minify` left out the parentheses around `void 0` and `1/0` where a function that returns `undefined` or `Infinity` was called in a sum or for
  a property: `f() ** 2` became `void 0**2`, a syntax error, and `2 / f()` became `2/1/0`.
- A string with half of a surrogate pair (`"\ud83d"`) was read as U+FFFD, and what was worked out from it was wrong: `"\ud83d" === "\ude00"` came to `true`, and `"\ud83d" + "\ude00"` to two U+FFFD with `--minify`. Such a string now stays as
  it is written.
- `--minify` with the automatic JSX runtime left out the declaration of a `Fragment` that is a constant (`export const Fragment = "F"`), and the bundle ended with a `ReferenceError`.
- A module that starts lazily (`import()` in a build of one file, `require()` of an ES module) runs the CommonJS modules it imports, in their
  order, before its own code. `import "./setup.cjs"` in such a module was in the bundle and never ran.
- `export *` of a CommonJS module or of one outside the bundle passes its names on: `import * as ns`, `import()` and the exports of an entry
  left them out without a word.
- `--minify` stopped with "octal escapes are not allowed" at a constant made of a string that ends in `\0` and one that begins with a digit.
- `rkp migrate` for a Vite app in a folder of its own (`demo/vite.config.js`) prints commands that run in that folder, as Vite does (`cd demo && rkp bundle ...`). Before, the page's `/main.js` was looked for in the project's folder.
- `rkp migrate` reads scripts in `build.rollupOptions.input` of a Vite config, and prints no command for an `index.html` that is not there.
- An import in an installed package is the installed package, not a file of the project that `baseUrl` of `tsconfig.json` finds under the same name (`mobx` and a `mobx.jsx`). With a `vite.config` this holds for the project's own files too, because Vite does not read `baseUrl`.
- The JSX settings of a Vite config (`esbuild: { jsx, jsxImportSource, jsxFactory, jsxFragment }`, or `oxc.jsx`) are read, and win over `tsconfig.json`. A page whose two files disagreed was built with the wrong one and stopped with `h is not defined`.
- Modules that stay outside a build are loaded in the order the program loads them. One that a deeper module imports could come after one that the entry imports later.
- A field `__proto__` in a JSON file is a field. It was made the prototype of the object.

## 0.6.0-beta.0 - 2026-12-26

In the container benchmark of this release (pack-bench `published/2026-12-25-bba5eb3-bac3431.json`, [docs/benchmarks.md](docs/benchmarks.md)) Pack is first on
every workload in minified build time and memory, minified size in bytes and with gzip, rebuild time (plain and minified), development server start and hot
update. Another tool is ahead with brotli on 4 of 15 minified workloads, on the plain size of React and (compressed) Preact, and on memory in watch mode or the
development server on three of the biggest inputs; each has an issue in the list there.

The corpus run of this version (run 51907147114) builds and checks 61 of the 63 projects. The other two, `preact` and `signals`, fail in the step that builds from what `rkp migrate` wrote.

### Changed

- The texts of the sources of a source map are written to disk while the bundle is minified, in a build with `--outfile` that no plugin, metafile or banner needs the map of. They go to a file beside the map, which takes the place of the old one when the build has succeeded.
- The segments of a source map are written while they are traced, without a second pass over them, and where the lines of the sources begin is found before the minifier starts: three.js builds 3% faster with a map.
- Source maps that come with modules are read in fewer steps: rxjs builds 2% faster with a map.
- The text of big CommonJS modules is written by several threads: TypeScript builds 2% faster with a map.
- A big minified build takes a little less memory (3% for the TypeScript compiler).
- A big minified build takes another 6% less memory (the TypeScript compiler).
- Minified output is smaller: a function called once with a body of several statements is written where it is called in more places, `a || (a = b)` is `a ||= b` where the target has it, `typeof a === "string"` is `"string"==typeof a`, guards with the same jump are one, and a `var` that means the same as a `let` is one where most are. Over 200 npm packages, gzip is 0.16% smaller for the browser and 0.1% for Node.js.
- Minified output is smaller: `a == null ? void 0 : a.b` is `a?.b`, and `a != null ? a : b` is `a ?? b`, for a target that has both (es2020). The minified TypeScript compiler is 24 KB smaller.
- The minifier's second look at its own text reads less around what it looks for: TypeScript builds about 3% faster.
- Watch mode: a rebuild of a big minified bundle that writes one piece again no longer gives memory back that the next edit needs.
- Watch mode: a rebuild writes a big output only from the first byte that changed, so a page or server that reads it meanwhile does not get half a file, and long texts are copied by several threads: an unminified TypeScript rebuild takes 3 ms instead of 4.5.
- Minified style sheets are smaller: zero lengths of single sides without a unit, `grid-area` and `grid-template` from their longhands, prefixed spellings and `@-webkit-keyframes` left out where the plain one follows, neighboring blocks with one condition joined, shorter selectors (`:first-child`, `:hover` for `*:hover`), times, `flex` and `transform-origin`, a `calc()` of plain numbers worked out, four sides made one shorthand with other declarations between them, `inset` and the like inside `@layer`, and no line breaks between sheets or at the end.
- Large style sheets build faster: the time no longer grows with the square of the number of parentheses in a sheet.
- The Alpine (musl) build takes about half the time or less it did on several processors: threads no longer wait for one lock to get memory.
- A source map lists its sources in the order the modules have in the bundle. (Before, the order in which the minified code first used them.)
- Threads that write modules for a bundle with a source map no longer wait for each other at every piece: zod, lodash and d3 build 2% faster with a map.
- The text of the ES modules of a bundle is written by several threads: lodash builds 3% faster, zod 2%, d3 and three.js 1%.
- Output that is not minified no longer has the parts of a condition with a known answer: `process.env.NODE_ENV !== "production" ? check(a) : a` is `a` in a production build. The server-rendered Vue app is 4% smaller.
- The positions of a source map take about an eighth less work: zod builds 2% faster with a map.
- Source maps cost less: the memory for the texts of the sources is asked for in one go, and maps that came with many modules are read on several threads, and the positions of a small bundle are traced on several too. With a map, rxjs builds 6% faster and three.js 4%.
- Threads that read many small files wait much less for each other: lodash builds 9% faster, date-fns and rxjs 7%.
- A thread without work waits up to a millisecond for the next step before it sleeps, and offers its processor to others while it does: zod, d3, date-fns and react build 3% faster, solid, three.js and lodash 2%, and four builds at once 5 to 12%.
- The memory a file is read into is touched before the read, so that a reader does not wait for threads that are being started: zod builds 2% faster, preact 1%.
- The Linux builds for glibc load no library but the C library: libgcc is linked in, and `**` between constants is worked out by code of our own. `rkp` starts 0.1 ms sooner.
- `a ** b` between the numbers of an `enum` follows JavaScript where C differs: `1 ** Infinity` is `NaN`.
- What the names in a file mean is looked up on several threads from 4,000 references on, not 50,000: three.js builds 2% faster, react 1%.
- Finding the parameters that have one value at every call takes fewer steps: lodash builds 2% faster, d3 and date-fns 1%.
- The top-level names of a bundle are chosen without a copy of every name in its modules, and the exports of a long package index are looked up on several threads: lodash and date-fns build 1% faster.
- A thread that finds no more files to read helps to parse a big one: react builds 3% faster, d3 and zod 1 to 2%.
- The files a package index names with `export ... from` are read while the index itself is still being parsed: lodash and date-fns build 1% faster.
- A minified build without a source map gives back the text of its modules before the chunks are minified: 9 MB less for TypeScript's compiler.
- A bundle of more than 4 MB is minified in more and smaller pieces. TypeScript's compiler builds 5% faster, with 8 MB less memory and at a slightly smaller gzip size.
- The biggest pieces of a bundle are minified first, by the size they have after functions are moved between them: d3 builds 7% faster, react 4%.
- A bundle of 16 to 24 KB is minified in pieces on several threads, as bigger ones are. A small Preact app builds 20% faster, at the same gzip size.
- A big file is parsed on several threads from its first statement on, and the threads that parsed its segments put them in place, which one did alone; one of 2 MB or more is read and checked on several threads too. TypeScript's compiler, react and d3 build 4 to 6% faster.
- A minified build of 1 MB of source or more drops the syntax trees of the modules before the minifier makes its own: TypeScript's compiler needs 127 MB where it needed 171, three.js 29 MB where it needed 35 (and 1 ms more).
- The minifier drops the syntax tree of each piece of a bundle as soon as the piece is written, on the thread that wrote it, where all were dropped at the end by one: TypeScript's compiler builds 2 to 3% faster.
- A big file is read into memory that is asked for in one go, what it imports is looked for on several threads, and unused CommonJS exports and functions used once are found in fewer passes: a minified build of react takes 10.9 ms where it took 11.9 and three.js 24.4 where it took 25.4.
- A very big function inside a CommonJS module (256 KB or more, such as the type checker of TypeScript) is minified in pieces side by side, as the module around it was, and a function used once goes to the piece of the function that uses it there too. The text of a very long piece is written on several threads.
- Tables that several threads need are made before those threads start, where the first to ask made one and the others waited: which objects nothing writes, and what a module that is taken whole exports. Two or three big modules are split up side by side, where that began at four: three.js builds 7% faster.
- A package that is linked into several folders, as pnpm does, has its `package.json` read and parsed once, where it was once for each link: 100 reads for the 30 packages of d3.
- The files of a program are read in the order they were found while few are waiting, so that a big one is not begun last: zod builds 4% faster.
- Memory is handed back to the system once, after the files are read, and only in a build that is not minified. It was handed back after each big file, and a minified build asked for it again right after. TypeScript builds 2% faster.
- In a bundle that is minified in pieces, a function that is used once goes to the piece of the function that uses it wherever that one goes, however long the chain is, and one that is used as a value or with `new` goes too: the output of 200 packages is 0.01 to 0.02% smaller with gzip, with pieces of a third of the size.
- Which functions can move between pieces is known from the scans of the modules, where every piece was parsed for it; the second look at what was written reads only the statements the first pass left something in.
- The threads of a build look for the next step for up to 0.2 ms before they sleep, and programs from 48 KB use them where only larger ones did. A build uses 15 to 25% more processor time for it, and ends sooner.
- What a package's name leads to is looked up once for each folder that asks, and the real path of a folder is made from that of the one above it: d3 follows 244 links where it followed 949, and a workspace of 245 files builds in 9 ms where it took 10.
- Looking for unused CommonJS exports goes straight to the uses of `require` and finds what is around them close by, where it made a table of a whole module: 1.8 to 0.6 ms on react.
- On 64-bit Linux `rkp` has an allocator of its own for small blocks (`src/alloc.rs`), made for a program that is over in milliseconds: the threads of a build cut them from one region, whose pages are asked for 128 KB at a time. Builds of ten of eleven benchmark programs are 2 to 12% faster and take up to 2.5 MB more memory at their peak.
- One big JavaScript file is parsed, its names are looked up, its statements are scanned and what the minifier does with a very long function is decided on several threads, with the same result as before. A build of the TypeScript compiler (9 MB in one file) takes about a third less time.
- A bundle from 24 KB is minified in pieces side by side, where only one from 96 KB was: small projects build 10 to 20% faster. A piece now knows which names of the other pieces never change, so it writes a value where it is read as often as one pass over the whole text does, which also makes the output of big bundles a little smaller.
- What a big JavaScript file imports at its top is read beside it, not after it, comments are skipped eight bytes at a time, and the statements of a big module are looked at on several threads: three.js builds in 50 ms where it took 60.
- The threads of a build are started once and used for every step, where each step started its own: seven of the eight benchmark libraries build 3 to 10% faster (react 21.2 to 19.1 ms), with no more memory.
- A file with many imports, such as the index of a package, hands them to the other threads as it finds them, not after the last one, and the threads wait less for each other: the 641 files of lodash-es are read in 5.5 ms where they took 6.6.
- A minified build looks for constant parameters, top-level constants and unused CommonJS exports at the same time, and for the last one it builds only the tables a module needs: 1 to 3 ms less on three.js, zod and react, 13 ms on TypeScript.
- A big CommonJS module that is one function called behind a condition (`"production" !== process.env.NODE_ENV && (function () { ... })()`, the development files of React) is minified in pieces side by side, as one without the condition was. A development build of react takes 38 ms where it took 57, and is 0.9% smaller with gzip.
- A source map costs a minified build less: 5 to 15% more time on the libraries measured (three.js, zod, lodash, d3, react, date-fns, rxjs and TypeScript), where it was up to 22%. The source texts are written beside the minifier, and the threads that trace the positions write the segments too, each taking over the numbers from the one before. The maps are the same byte for byte.
- Watching: what tree shaking kept is taken from the last build when the statements of the files that changed declare and use the same names. A plain rebuild of a project of 501 modules takes 3.7 ms, from 4.3 ms.
- Watching with the output beside the sources (`rkp bundle main.js --outfile bundle.js --watch`): the output that a build writes over itself is no longer taken for a new file, after which every import was looked up again. A rebuild of a project of 501 modules takes 4.1 ms this way, from 9.5 ms.
- Watching: where imports lead is taken from the last build when no file that changed imports or exports anything else. A plain rebuild of the monorepo benchmark takes 2.4 ms, from 3.2 ms.
- Watching: the names given to what modules declare are taken from the last build when everything they are made from is the same, which it is after most edits.
- Linking, tree shaking and the bundler look things up with the fast hasher everywhere, and the search for CommonJS exports nothing reads is left out when a program has no CommonJS module. A minified rebuild of a project of 501 modules takes 8.0 ms, from 9.5 ms.
- Watching with `--minify`: the second round of moving functions between pieces keeps what it read of each piece from the last build, as the first does, and threads are started only for pieces that have work. A rebuild takes 2 to 4 ms less (datefns 9.0 to 7.0 ms, a project of 501 modules 13.6 to 9.6 ms).
- Watching: the text of a module is kept with its scan and written again only when a name in it changed, and names are given out faster. After an edit in a project of 501 modules (no source map) the time to write the bundle is 0.2 ms, from 1.7 ms.
- Watching: a module that imports others keeps its scan when something it reaches changes in a way it cannot read (the body of an ES module, not its imports and exports), where it was scanned again for any change in anything it reached. On a 501-module project the rebuild after an edit scans one module instead of about 250 (3.1 ms to 0.4 ms of a 9 ms rebuild).
- Minified style sheets: `@layer a;@layer b;` is written `@layer a,b;`, a later block of a layer goes into the first block of that layer (or takes the place of the statement that only named it), a layer whose rules are all empty is written as a statement, and `flex-direction` with `flex-wrap` is written `flex-flow`. On 156 self-contained real style sheets the bytes that lightningcss writes fewer fell from 1,636 to 754.
- `rkp serve --hmr` answers the first page and script before the source map is made (a map asked for sooner waits for it): the first page is ready 3 to 5 ms sooner on a build of a hundred modules or more.
- Minifying: a function written where it is called whose body is empty (`(a => {})(g());`) is only its arguments, `g();`, with the arguments still run in order. A spread, a default value or a method of the function (`.call`) keeps the call.
- `--watch` with `--minify` cuts a bundle of 16 KB or more into pieces (a run that is not watched cuts from 96 KB), so a change minifies only the piece it is in: a minified rebuild of a small project is 15 to 25 percent faster (preact 7.3 to 5.3 ms, svelte 9.3 to 7.2, a monorepo 10.1 to 7.7). The text of a watched build can be up to one percent larger than a single run writes.
- Package `exports` and `imports` now match the `production` condition in a build and `development` in `rkp serve`, or whichever `--mode` says, as webpack and Vite do. A package with a `development` file for the dev server is now loaded from it, and one with a `production` file (`esm-env`) leaves its development warnings out of a build. `--condition production` or `--condition development` overrides this.
- `rkp serve --hmr` builds a large program on several threads (the scan, the module table and the parts tree shaking would cut), as a bundle does. The served script and source map are unchanged.
- `rkp serve --hmr`: a change inside a module is sent to the page as soon as that module is built, before the rest of the build.
- `rkp serve --hmr` starts faster: a module that a package without side effects only passes on is read when something asks for a name of it (a page that takes one function of lodash-es starts in half the time), connections stay open between requests, and the first build does not wait for the port to open.
  A change to what the module imports or exports, a style sheet, a program that uses top-level await or a build with plugins
  waits for the build, as before.
- A watch rebuild that shakes the tree keeps what it worked out for a large module while everything it can reach is unchanged, instead of splitting it into statements and checking them for effects again.
- A watch rebuild keeps the scan of a large module that imports others while everything it can reach is unchanged (before, only a module with no imports kept it). In a browser build of the TypeScript compiler, whose Node built-ins are empty modules, 9 MB was scanned again on every save.
- `rkp serve`: a page or file asked for during the first build is answered when the build is done. Before, the page came back naming the source file, which a browser could not run.
- Minified strings are written with double quotes unless single quotes need fewer escapes, so a program has one kind of quote where it can. Same bytes, smaller when compressed.
- **License comments are left out of the output by default** (`--legal-comments=none`; before, `eof` put them after the code). Many licenses ask for their notice to go with copies of the code: for a build you give to others, pass `--legal-comments=eof` or `--legal-comments=linked` (`legalComments` in the JavaScript API), or ship the licenses another way. `rkp migrate` says so for esbuild, webpack and Rollup projects. On the benchmark workloads the minified output of React is 984 bytes smaller, TypeScript 812, Vue 623 and three.js 93.
- The minifier cache is on by default (`RATHKIT_CACHE=off`, `0`, `false` or `no` turns it off). A warm minified build writes the same bytes as a cold one and is 9% to 32% faster on the eight workloads measured; the first build, which fills the cache, takes 0% to 13% longer. It writes under `$XDG_CACHE_HOME/rathkit/minify` (or `RATHKIT_CACHE_DIR`) and keeps the folder under 512 MB.
- The minifier leaves out names declared inside a function that nothing reads (a `const`, `let` or `var` with an initializer that has no effect, a function, a class), and then the names only those read. Vue 94,887 to 94,568 bytes and TypeScript 3,545,980 to 3,545,815 on the benchmark workloads; the other thirteen are unchanged.
- The minifier writes a value where it is read, when the next statement reads it once and nothing that could show the move happens first (`const t = f(); g(t)` is `g(f())`; getters, assignments, calls and anything that could be told apart by its order keep it where it was). TypeScript 3,544,992 to 3,538,997 bytes, three.js 524,517 to 524,226, zod 95,094 to 94,871, lodash 76,471 to 76,304 on the benchmark workloads; none is larger, every output runs and prints what the source does, and the build time is the same.
- A `return;`, `return undefined;` or `return void 0;` that ends the body of a function is not written: it does what the end of the body does. TypeScript 3,538,997 to 3,537,453 bytes, zod 94,871 to 94,844, date-fns 27,222 to 27,208 on the benchmark workloads; none is larger, every output runs and prints what the source does.
- A property of an object that no code in the bundle writes, passes on, spreads or exports is the value it was given: `config.debug` is `false` where `config = { debug: false }` is only read. The branches it decides go, with what only they use (RxJS 24,480 to 24,247 bytes). A `var` in code that never runs goes with that code when nothing else mentions the name (24,247 to 24,112). An object whose every read was folded is no longer kept, and a statement that is a plain value (`null;`, what `null && f()` comes to) is not written (24,112 to 23,974).
- A property written to an object that nothing that stays reads is not written: `vShow.getSSRProps = ...` where `vShow` is not used goes, with the object and what only the written values use. It holds for a function, a class without accessors, and an object, array or function a `const`, `let` or `var` is given and never assigned again, in the same module, at the top of the module or inside a function. Vue 94,524 to 89,684 bytes, d3 95,989 to 92,275, three.js 526,314 to 524,610.
- A name inside a function that is written once and given a value that folds (`const mode = 'fast'`, `var h = null`) decides the conditions it is read in, and is left out when the folds were all its reads. A `var` of a literal that is read once is no longer written where it is read when the reader is a function declaration (it is there from the start and may run before the declaration does).
- A parameter that is an object at every call (or passed nothing) has the properties that are the same in every call as values: `options?.representation` is `'date'` where every caller writes `{ representation: 'date' }`. Not for a parameter the function changes, returns or hands to code that is not followed. date-fns 27,745 to 27,297 bytes, d3 92,275 to 92,091.
- A call of a function of another module that only makes a value is left out when nothing reads its result, as a call within one module already was, and so is a call of a function that only returns arithmetic on its parameters when every argument is a number or a string. On the benchmark's 1,500-module app the minified output goes from 82,280 to 116 bytes and the plain output from 129,032 to 174; the other fourteen workloads are unchanged.
- The branch behind a condition that is always falsy or always truthy is left out where the value itself is not known (`if (x && false)`), and a method written in a settings object may be called without the object's other properties becoming unknown, when the method uses neither `this` nor `super`. RxJS goes from 23,875 to 23,382 bytes minified; the other fourteen workloads are unchanged.

### Fixed

- Watch mode and the development server on Linux could miss the content of a new file when it was written while the build ran that the file's appearance had started: the output kept what the file had held before, until the next change. A new file now also takes one rebuild in most cases, where it often took two.
- CommonJS modules without a `"use strict"` of their own: a function declared in a block and called outside it (`if (a) { function f() {} } f()`) is there in every bundle. It was missing in ES module output, in any bundle that also holds an ES module, and in every minified bundle. `if (a) function f() {}` without braces is written with them; without, ES module output did not parse.
- Minified `cjs` and `iife` bundles of such modules: a function in a block no longer gets the short name of a variable that the function around it reads.
- Minified: `catch (e) { var e = 1; use(e) }` keeps the assignment, which sets the parameter `e`.
- `--watch` and the dev server: a file removed right after the first build that read it is noticed. The import it had taken (`./a` finding a new `a.ts` before `a.js`) kept its text in the output until another file was added or removed.
- `rkp serve`: a page asked for in the moment between the server starting to listen and its first build starting was answered from the source files. It waits for the build now.
- `rkp serve` ended with "Address already in use" when its configuration file changed. It starts again at the address it had, and open pages reload.
- A call of a function that a direct `eval` in its module can replace is no longer left out: the output threw a `ReferenceError` or lost what the replacement did.
- A module with a direct `eval` keeps the declarations and imports that only the evaluated code refers to (the output threw a `ReferenceError`), and its names are no longer the ones changed when another module declares the same name (the `eval` read the other module's value). The README says what `eval` still cannot find in a bundle.

## 0.5.0-beta.2 - 2026-12-08

A patch of 0.5.0-beta.1: one fix, nothing else.

### Fixed

- A build with more than 256 KB of source and a `--target` that rewrites syntax with temporary variables could write code that reads variables it never declares (`ReferenceError: __rk0 is not defined`). In every release since 0.4.0-beta.0.

The corpus run of this version (run 48124755026) builds and checks 59 of the 63 projects, the same four as in 0.5.0-beta.1 and for the same reasons: `tanstack-query-basic` and `tanstack-query-simple` do not install (pnpm 11's supply-chain policy stops on `solid-js@1.9.20`), and the command `rkp migrate` prints for `preact` and `signals` does not build (their Vite configs use `__dirname` paths that migrate does not follow). A local run of the benchmark found every output the same size as in 0.5.0-beta.1 and the times within run-to-run noise.

## 0.5.0-beta.1 - 2026-12-06

A patch of 0.5.0-beta.0: one fix, nothing else.

The corpus run of this version (run 47109279698) builds and checks 59 of the 63 projects, the same four as in 0.5.0-beta.0 and for the same reasons: `tanstack-query-basic` and `tanstack-query-simple` do not install (pnpm 11's supply-chain policy stops on `solid-js@1.9.20`), and the command `rkp migrate` prints for `preact` and `signals` does not build (their Vite configs use `__dirname` paths that migrate does not follow). No time benchmark was run for this patch, which changes the writing of one punctuation mark.

### Fixed

- The minifier wrote a `;` before a closing `)`, `]` or `,` where a block arrow function became an expression, so the output of some real code (postcss's `container.js`, and so postcss and autoprefixer) was not valid JavaScript (`SyntaxError: missing ) after argument list`).

## 0.5.0-beta.0 - 2026-11-24

### Changed

- The metafile names files outside the working folder with `..` (`../shared/lib.js`) instead of absolute paths, so the same build in two checkouts of one layout writes the same metafile. Its `outputs` are named from the working folder (`dist/main.js`, not `main.js`), list every file the build wrote, and give each a `kind`.
- `build().files` lists every file the build wrote (source maps, declarations, license files, copied files, pages, the metafile) as absolute paths.
- Minified CSS is smaller: longhands are written as their shorthand, hex alpha colors are used, `transparent` is `#0000`, equal values are shorter (`flex`, `transition`, `border`, times, `translate`, `background`), and a rule repeated later in the same list is dropped.
- Faster builds of big graphs: tree shaking finds enums and builds its symbol maps on all cores (the shake phase of the 1,500-module benchmark app is about 40% faster), and dependency discovery wakes a helper thread only for files the busy workers will not take (the graph phase of that app is about 14% faster on 16 cores).
- `--write-exports=FILE` is documented with its copy workflow, and its errors say what to do.

### Added

- `rkp migrate` finds a config file in a subfolder (one a package.json script names, or one found by searching two levels down), not only in the project root.
- `rkp migrate` runs a Rollup config whose input or output is built in code (in Node's permission model, reads only) to read its exact values, and prints a command for each output. `--no-run` turns it off.
- `rkp migrate` names the lines of an esbuild API script that change (the import, the `build()` calls that stay the same, the calls and options `@rathkit/pack` does not have).
- `rkp migrate` follows a Vite `base` to a constant or a `.env` variable and writes `--public-path`, maps `build.lib` to a command for each format, and maps a multi-page `rollupOptions.input` to several entries, pages that share a file name included.
- `--list-files=FILE` writes the files a build wrote, one per line.
- `--ready-file=FILE` for `rkp serve` and `--watch` says when the server or the watcher is up, and `--port=N` sets the port of the server; the ready lines are documented.

### Fixed

- A page that links a style sheet which its script also imports stopped with `no built style sheet`; it builds now, with the sheet written once. A page build no longer prints (or lists in the Node API) the empty script of a style sheet it deleted.
- A page build could leave a script's style sheet unlinked when its name ended another sheet's name.
- Pages with the same file name in different folders (`index.html` and `nested/index.html`) are written at their own places in the output folder instead of one overwriting the other.
- `rkp migrate` no longer prints a pattern of `rollupOptions.input` (`pages/**/*.html`) as a page, and finds the page beside a Vite config that is in a folder (`demo/vite.config.js` and `demo/index.html`).
- `--entry-names` was ignored for the one file of a build with a single entry and no `--splitting`; the names are now the same with and without `--splitting`.

### Known gaps

- CSS minification does not merge rules that are not next to each other or reorder declarations (`#23`): on 9 of the 15 corpus style sheets Pack is 2 to 25 gzip bytes above the smallest other tool.
- Function inlining across modules (`#126`) and dead-parameter removal (`#127`) are not done: measured on the benchmark workloads they gain nothing in gzip size, and a constant table across the pieces of a big minified bundle (about 2% raw and 4% gzip on lodash-es) is not built yet.
- `--write-exports` still needs a file that exists, and `rkp serve` and `--watch` have no `--json` stream of events (`#134`, `#136`).
- A depfile (every file a build read, including files probed and not found; `#131`) is not in this release.
- The corpus run of this release (run 45353352139) builds and checks 59 of the 63 projects. `tanstack-query-basic` and `tanstack-query-simple` do not install, because pnpm 11's supply-chain policy stops on `solid-js@1.9.20` ("high-risk trust downgrade"): that is the package's publication, not a Pack failure, and the two projects built in the corpus of 0.4.0-beta.0. For `preact` and `signals` the command that `rkp migrate` prints does not build: their Vite configs are in a folder (`demo/`, `extension/`) and set a root with `__dirname`, or name their entries with `resolve(__dirname, ...)`, which migrate does not follow (it says so in a note). The commands it prints for the other 28 projects that it has a command for build, and it finds nothing to say about the remaining 31.
- On the container benchmark of this release (docs/benchmarks.md), Pack is ahead of esbuild on time and memory in all 45 build cases, as in 0.4.0-beta.0, and no case that Pack won on time became a loss or a tie. The machine measured every tool 3 to 5% slower on that day than on the day of the 0.4.0-beta.0 run (esbuild 5%, Pack 5%); run back to back in one session, the 0.4.0-beta.0 build and this one differ by -1.6% (geometric mean over 30 cases of plain and minified builds), and the 1,500-module app builds about 17% faster.

## 0.4.0-beta.0 - 2026-11-19

### Changed

- Smaller minified output. A namespace path such as `ns.a.b`, where `a` is a namespace a module re-exports (`export * as a`), is folded to the
  binding it names across modules, and a call of a function that only returns a value is dropped when its result is unused. The minifier writes a
  `const` that is read once where it is read, drops an `else` after a branch that always leaves, and lets `export default x` alias a variable that is
  initialized once. In the pack-bench container, minified Zod is about 6.4 KB smaller than with 0.3.0-beta.0 (gzip about 1.9 KB), D3 3.9 KB, the TypeScript compiler
  2.0 KB, Solid 0.6 KB and lodash-es 0.8 KB, with the same behavior on all 15 workloads.
- Smaller minified style sheets (without a source map): `#ffffff` is `#fff`, `0.5` is `.5`, trailing zeros and `0px` go where a length is certain, the `bold`
  and `normal` weights are 700 and 400, `rgb(r,g,b)` is written in hex, `rotateZ`, `skewX` and a mirroring `matrix` are shorter, quotes come off font names
  that are plain words, duplicate parts of `margin`, `padding` and similar shorthands are dropped, the space before `!important`, after `@media` and around
  `~` and `+` goes, `::before` is `:before` (also `after`, `first-line` and `first-letter`) and `[a="b"]` is `[a=b]`. Custom properties, strings and `url()`
  are left as written. A rule that follows one with the same selector is one rule, and one with the same body joins its selector list when both selectors are
  of the kind every browser reads. A quoted `url()` that holds a `)` no longer ends the scan early. The minified text of style sheets is different from before.
- Faster builds of big bundles: the modules of a bundle of 256 KB of source or more are scanned on all cores (the output is the same for every number of
  cores), and a source map's line tables and inline-map lookups are made on all cores, so a map adds 15% to a minified build of lodash-es instead of 39%. The scan keeps the records of the modules it is working on, which costs a
  little memory on mid-size bundles: the peak of React server rendering with a source map goes from 19.3 to 19.9 MB on four cores (3%; 10% on a hosted CI runner).
- Less memory: a one-shot build drops the per-module scans and used-name sets before the minifier starts, finds repeated requests through an index
  instead of a quadratic scan, and runs on a 1 GB stack so that deeply nested generated files do not overflow it. `docs/memory.md` states the bound and
  `tools/run-worstcase.mjs` (50,000-module graphs in four shapes, a 16 MB module and a barrel of 5,000 re-exports) checks it on Linux. `RATHKIT_TIMING`
  prints the resident and peak size of each phase.

- An unknown `--format` (`umd`, `amd`, `system` or a misspelling) is an error that lists the formats that exist; it was read as `esm` and built without a word.
- `--external` takes one `*` anywhere in the name (`@scope/*`, `*.png`), and a package name also covers its subpaths (`react/jsx-runtime`). A build that would
  write over one of its own inputs stops, as esbuild's does; `--allow-overwrite` lets it.

- webpack configs: `resolve.extensions`, `devtool`, `output.publicPath` and `optimization.minimizer` are read and honored, the hooks of `RealContentHashPlugin` and
  chunk group iterables exist for subresource-integrity style plugins, and more `output.*` defaults are present for plugins that read them.
- webpack `optimization.splitChunks.cacheGroups` now decide the chunk layout (with `--splitting`). `test` (a RegExp, a string or a function, all run in the plugin host
  in one call), `name`, `chunks` (`initial`, `async`, `all`), `priority`, `minChunks`, `minSize` and `enforce` are followed: a group with a `name` makes one file with that
  name, one without makes a file for each set of entries and lazy chunks that need its modules. An entry, or a module `import()` loads, never leaves its own file. A group
  that would make chunks that import each other is given up with a warning that names it. Only the groups a config lists apply (webpack's implicit `defaultVendors` and
  `default` do not), and a build without cache groups writes the same bytes as before. `maxSize` and the other size-splitting settings, `runtimeChunk`, `moduleIds` and
  `chunkIds` do not apply to Pack's output (`docs/webpack-conformance.md` says why).
- Plugin host, Rollup and Vite plugins: `getModuleInfo(id)` is known while transform hooks run, so `@rollup/plugin-commonjs` runs; an `options` hook that replaces
  `input` is honored for the entries and for `buildStart` (`@rollup/plugin-multi-entry`); a chunk's `modules` leaves out modules that were shaken out entirely, as Rollup's
  does (`rollup-plugin-import-css` and `rollup-plugin-styles` decide what to emit from it); config hooks get a config with `build`, `server`, `preview` and
  `optimizeDeps`, and `build.rollupOptions.external` from a config hook is honored; the resolved config has `preview`, `createResolver` and the plugin list; a hook filter
  given as a glob matches as a glob; and a loaded module whose code opens with an assignment is not read as the file's own type (`vite-plugin-wasm`).

- The minified text of a bundle no longer depends on the number of cores. A bundle of 96 KB of text or more is cut into 32 pieces on every machine; it was cut by the
  number of threads, and not at all on one core, so the same bundle gave a different text on one, two, four and sixteen cores (lodash-es was 1.6 KB smaller on one core, three.js
  differed at every count). A machine of eight threads writes what it wrote before, so the benchmark figures stand; others may see a few bytes of difference from
  0.3.0-beta.0.

### Added

- An optional cache for the minifier, off unless `RATHKIT_CACHE=on` (or `1`, `true`, `yes`): a one-shot minified build keeps what the minifier made of each chunk of 16 KB
  or more, so a warm build skips that step (TypeScript's 9 MB bundle builds about a third faster) and writes byte for byte what a cold build writes. An
  entry holds the chunk's text, the settings, the layout and the program that made it next to the answer, and a hit needs every one to match; a missing,
  cut short, damaged or stale entry is ignored and written again, and a folder that cannot be written is not an error. The folder is `RATHKIT_CACHE_DIR`, else
  `$XDG_CACHE_HOME/rathkit/minify` or `~/.cache/rathkit/minify`, kept under 512 MB. Watch mode and the dev server do not use it.

- `rkp analyze meta.json [--outfile report.html]` reads a metafile (`--metafile=FILE`) and writes one self-contained HTML page: a treemap by package, the packages
  and modules of each output with their sizes, what imports a module, and a filter box. It fetches nothing and needs no server.
- `rkp migrate [DIR] [--write]` finds the build tool of a project (esbuild, Vite, webpack, rspack or Rollup) and prints the equivalent rkp commands, with notes on
  what does not carry over. `--write` adds `build:rkp` and `dev:rkp` to the scripts of `package.json` and never changes a script that is there. Run on the 63 corpus
  projects, it found the tool of all 34 that have one, and every command it printed that can run builds the project (`docs/migrate/corpus-check.md`).
- Migration guides from esbuild, Vite, webpack and Rollup (`docs/migrate/`), each starting from a small project of the tool and checked in CI (`tools/run-migrate.mjs`).
- esbuild's spellings of options are read (`--outfile=FILE`, `--external:NAME`, `--alias:A=B`, `--conditions=a,b`, `--main-fields=a,b`, `--platform=`,
  `--jsx=transform|automatic`, `--tree-shaking=`, `--sources-content=`, `--bundle`, `--charset=utf8`, `--log-level`, `--color`, `--log-limit`), and the npm API accepts
  `entryPoints`, `absWorkingDir`, `bundle: true`, `charset: 'utf8'`, `logLevel`, `color`, `logLimit` and `allowOverwrite`. `docs/esbuild-conformance.md` lists every esbuild
  option with its status and a probe that CI runs (`tools/run-esbuild-conformance.mjs`, 114 probes).

- Conformance tables with a fixture for each supported row, built with the real packages: `docs/webpack-conformance.md` (configuration options, the plugins that ship with
  webpack, the 30 most used loaders and plugins, the `SplitChunksPlugin` settings and the plugins that read the compilation; 75 fixtures) and
  `docs/rollup-vite-conformance.md` (53 Rollup and 50 Vite plugins; 103 fixtures). They run in CI (`tools/run-webpack-conformance.mjs`,
  `tools/run-rollup-vite-conformance.mjs`).

- The README states what Pack writes, changes and deletes ("What Pack writes and deletes"), and `tools/run-writes.mjs` checks it in CI on Linux: it runs each command in a sandbox
  with its own home, cache and temporary folders, compares the whole folder before and after, and fails on anything unstated. One thing is written outside the project
  without a name: `rkp serve --https` keeps a certificate and key for `localhost` in the user cache folder.

### Known gaps

- Source maps still add 20 to 25% to a minified build on the TypeScript compiler, three.js, React, rxjs, Zod and the 500-module TypeScript app (#25).
- CSS minification does not build shorthands from longhands, merge rules that are not next to each other, or change `rgba()` to hex (#23).
- The cache does not make the development server or watch mode start faster; their time is in parsing and scanning (#26).
- A bundle of 96 KB of text or more is minified in pieces, and a constant declared at the top level of a piece is not written at its one read, because
  another piece may read it. A whole-bundle count of reads would allow it; lodash-es is about 1.6 KB larger without it.
- Of esbuild's options, the ones Pack does not support are listed in `docs/esbuild-conformance.md`; among them are the formats `umd`, `amd` and `system`.
- `SplitChunksPlugin`: `chunks` and `name` as functions, `filename`, `reuseExistingChunk`, the request limits (`maxAsyncRequests`, `maxInitialRequests`) and webpack's implicit
  default groups are not followed; the modules a group takes run before the rest of the chunk they came from (webpack keeps the original order); the Windows path form of a group's `test` is written but only Linux ran it. The other gaps of the webpack, Rollup and
  Vite plugin tables are listed in `docs/webpack-conformance.md` and `docs/rollup-vite-conformance.md`.
- On the container benchmark of this release (docs/benchmarks.md), Pack is ahead of esbuild on time and memory in all 45 build cases, on minified size and gzip in all 30 minified
  cases, on warm rebuild in all 30 cases and on HMR latency in all 14. Against the other tools, one time win of 0.3.0-beta.0 is gone: the warm minified rebuild of D3 is 9.7 ms for Pack,
  as before, and 7.7 ms for Parcel 3, which was 9.9 ms in that run (Parcel 3's own runs vary by that much). Builds of very small projects take about 1 ms longer than with 0.3.0-beta.0 (date-fns
  minified 14 to 15 ms, the monorepo plain 11 to 12 ms; esbuild takes 27 and 21 ms): the output-size work above costs 0.3 to 0.4 ms of it, and a check that the build does not overwrite
  its own input cost 1.2 ms more until it was narrowed before this release.

## 0.3.0-beta.0 - 2026-11-16

### Changed

- Faster builds of mid-size programs, most of all with `--minify --sourcemap`: the tree shaker reads the modules side by side, a bundle
  from 96 KB of text is minified in pieces (it was 192 KB; the names inside a piece are chosen apart, so a bundle of that size can come out
  a few bytes different, with the same behavior), and on Linux with glibc the allocator takes the heap in steps of 2 MB and keeps what it took
  instead of asking the system for 128 KB at a time. Peak memory is unchanged.
- Watch mode and the development server hear of a change at once on Linux (inotify, called through the C library, no dependency)
  instead of at the next 80 ms poll and a 40 ms wait; the change is taken after a 4 ms quiet spell. A build keeps, for every module
  whose file did not change, the places its imports were found, so a warm rebuild looks nothing up again for them. Elsewhere
  (macOS, Windows, or when inotify has no watch left) the files are polled as before; FSEvents, kqueue and `ReadDirectoryChangesW`
  need a run loop or overlapped I/O that cannot be had without a dependency.
- `rkp serve --hmr` tells the page of a module update as soon as the modules are written, before the source map and the other files of the
  build are made (the files wait for the build, so a page that loads then does not get the code from before), and a watcher starts a
  build at once when the writer of a changed file has closed it instead of waiting 4 ms for quiet. The wait for file events lasts until
  the next full look, and a signal ends it through a pipe. When a build is run again (watch, serve), the scan of a module that imports
  nothing from the bundle (a CommonJS library, a big vendored file) and the pieces a big bundle is minified in are kept for the next
  build and used when nothing they depend on changed, which takes the warm minified rebuild of the TypeScript compiler from over a hundred
  milliseconds to a few tens. The output is the same as that of a build from nothing (`tests/rebuild.rs`, `tools/run-rebuild.mjs`).

### Known gaps

- Pack does not read `base` from a Vite configuration; its default public path is `./`.
- On the container benchmark of this release (docs/benchmarks.md), Pack is ahead of esbuild on time and memory in all 45 build cases, on minified size in every
  minified case, on warm rebuild in all 30 cases and on HMR latency in all 14. esbuild is still smaller in two plain cases (React by gzip, Zod by size). Vite's
  HMR is faster everywhere and Parcel's on most workloads; Parcel 3 has the lower warm rebuild on half the cases. macOS and Windows still poll for file events.

### Added

- Style sheets without a configuration file: when a project has a `postcss.config.*`, a `postcss` field in `package.json`, or a Sass, Less or Stylus
  package installed, those are run for style sheets only (JavaScript modules are not sent through the plugin host); `--no-config` turns it off.
  `@import` conditions, `url()` with a `#fragment` or `?query`, `@charset`, and `@value` and `:export` in CSS modules are handled. The corpus has
  apps for Sass, Less, PostCSS and CSS modules, and one that builds with no configuration at all.
- An optional type checker, `rkp-check`, installed apart from `rkp` (which stays byte for byte the same with or without it), and `rkp check` to run it.
  This is stage 1 only: it reports TypeScript 5.9.3's scanner errors and nothing else, and a run with no diagnostics says so. See `docs/typechecker.md`.
- `--target=es5`, and engines without es2015 (`ie11`, `chrome44`): arrow functions, classes, `let` and `const`, templates, destructuring, default and
  rest parameters, spread, `for of` (closing its iterator), new object literal forms, private members, `new.target`, generators, async functions,
  async generators and `for await` (a state machine) and the output's own helpers are written as es5. A browserslist input: `--target` defaults to the queries of the project (`.browserslistrc`, `package.json`, `BROWSERSLIST`) or of
  `--browserslist`, for the queries that name engines and versions.
- Library mode: `--format esm,cjs` writes both formats in one build, `--exports auto|named` chooses how a CommonJS entry hands out its exports, `--preserve-modules`
  (and `--preserve-modules-root`) writes one file for each module, and `--write-exports` sets `main`, `module`, `types` and `exports` in the `package.json`.
  The corpus libraries are built in both ways and compared with the releases their authors publish.
- `--dts-bundle` and the types of module federation work with TypeScript 7: its command line writes the declarations and a reader of our own merges them.

- Smaller minified output: unused declarators of a shared declaration are dropped, more built-in reads count as pure, private names get short names,
  and `else if` chains, trailing guards, `typeof` comparisons and nullish checks are written shorter. On the 15-workload benchmark Pack's minified
  output is smaller than esbuild's on Preact, Svelte and date-fns; it is still larger on Solid (+1.7%) and Zod (+0.4%), though smaller when gzipped.

### Fixed

- `@vitejs/plugin-legacy` no longer fails the page with "No corresponding legacy polyfill chunk": it builds a second SystemJS bundle in a second Rollup pass, which Pack does not run, so its plugins are skipped with a warning, `import.meta.env.LEGACY` is `false`, and `--target es5` (or a browserslist query) lowers the syntax of the one bundle.
- `--dts-bundle` follows a re-export written with a `.ts` extension (`export { A } from './a.ts'`), which it left out.

## 0.2.0-beta.0 - 2026-11-11

The first beta: measured and gated. The benchmark suite has 15 workloads with warm-rebuild, development server and type-check
measurements, CI fails on a regression in output size or peak memory, and the corpus has 60 projects.

### Added

- The benchmark ([rathkit/pack-bench](https://github.com/rathkit/pack-bench), figures in [docs/benchmarks.md](docs/benchmarks.md)) has
  15 workloads (Preact, Vue, Solid and Svelte apps, a monorepo-style TypeScript app, date-fns, Zod and D3 beside the original seven)
  and times warm rebuilds in each tool's watch mode, development server start and HMR, and build plus type check for the
  TypeScript workloads. Pack took the least memory in all 45 build cases and less time than every tool but esbuild and Parcel 3, which
  were faster in 3 cases each. In watch mode a Pack rebuild is not the fastest, and HMR notices a change in 85 to 318 ms because it
  polls; both are listed as gaps. There is no type-check figure for Pack, which has no checker yet. Against the previous published run, Pack's medians on the seven original workloads moved by -3% to +12% with
  identical output and memory, and Pack is still ahead of esbuild in each of them.
- The corpus grew from 24 to 60 pinned projects (`corpus/projects.json`): more libraries (unjs, pmndrs, nanostores, chalk, d3,
  preact and others), and Vue, Solid, Preact, React and Svelte apps, among them Vue apps with UnoCSS and Sass, Redux and
  Material UI templates, and folders of larger repositories. All 60 build, and the apps load in a browser without errors.
- Sass finds a package by its name, as Vite does: `@use 'element-plus/theme-chalk/src/index.scss'` is looked for in the
  `node_modules` folders above the file. A leading `~` works too.
- CI checks the output size and the peak memory of the bundler against a stored baseline (`tests/baseline.json`, `tools/check-baseline.mjs`):
  five workloads built plain, minified and minified with a source map; a figure that grows past its tolerance fails the build. Time is
  checked by the maintainer before a release ([docs/RELEASING.md](docs/RELEASING.md)).

### Fixed

- `export default function() {}` (no space after `function`) in a module that another module imports by name was written as
  `functioncluster_default () {}`, which does not parse. Found building d3-hierarchy.
- A Vite configuration that reads `__dirname`, `__filename` or `require` at load time (as most written for CommonJS do) is
  bundled with their values instead of failing with "is not defined in ES module scope". Found building vitesse-lite.
- The style block of a single-file component (`App.vue?vue&type=style&index=0&lang.scss`) is compiled as Sass, Less or
  Stylus by the language its query names, not left as source for the style sheet reader.

## 0.1.0-alpha.2 - 2026-11-09

Every npm package and the crate are now listed, with the binaries, in the signed `SHA256SUMS` of the release, and the `npm` and
`crates` jobs of the workflow stop unless what they publish matches it; `tools/approve-release.mjs` makes the same check before the
owner approves ([docs/RELEASING.md](docs/RELEASING.md), [docs/verifying.md](docs/verifying.md)).

### Added

- `--dts` and `--dts-dir` work with TypeScript 7, which has no JavaScript API: its command line writes the declarations. `--dts-bundle`
  still needs TypeScript 5 or 6 and says so.
- The browser checks of the repository (the development server and `--hmr` with React, Vue and Svelte, and module federation) run in Firefox and
  WebKit as well as Chromium (`BROWSER=firefox` or `webkit`); the three are driven with no dependency of ours and are run in CI on Ubuntu 24.04.
- Less, Sass (`sass-embedded` or `sass`) and Stylus files are compiled when the compiler is installed in the project, as Vite does,
  and read as style sheets (including `.module.scss`). This applies to builds that use a configuration file, since the
  compilers run in the plugin host; a project that lists its own plugin for one of these languages keeps it.

### Fixed

- Watch mode finds a file that changed while the build that first saw it was running.
- The self-signed certificate of the HTTPS dev server has a serial number that is a valid DER integer.
- On Windows, a path is written as a file URL with `--original-paths`, a name that starts with a slash stays rooted, and the
  in-memory modules of a build, the metafile and module federation compare paths without the platform's separators.
- In a page build, the dev server and `--platform-browser`, `process.env.NODE_ENV` is a constant (`production` for a build, `development`
  for the server, or the environment's `NODE_ENV`; `--define` wins), as in Vite. Those outputs also no longer start with
  `import ... from "node:module"` or `"node:url"` (the `require` and `__dirname` shims), which a browser cannot load and which
  stopped every chunk of a page that had any CommonJS code in it.
- In a page build, a Node built-in (`crypto`, `fs`, `node:path`, ...) that no plugin supplies is an empty module, as in Vite, so a library that
  reaches for `crypto` when it is there no longer leaves `import "crypto"` in a script a browser cannot load. A program for Node keeps the import.
- In a page build (and `--platform-browser`), the `browser` condition of `exports`, the `browser` field as an entry, and the object form of
  a package's `browser` field (`"./lib/node.js": "./lib/web.js"`, `"fs": false`) are followed, as in Vite; axios and many other packages need it
  to keep their Node code out of a page.
- When the build is split into chunks, a member read through a namespace import (`import * as N from "pkg"; N.make()`) whose declaration is
  behind files of re-exports (`export * from`) is kept; it was left out of every chunk (naive-ui's `createDiscreteApi`).
- Code written without semicolons: a name that the bundle writes as `(0, x.y)` or `(x)` (a CommonJS import) no longer joins the line before it
  as a call (`const a = f()` followed by a line `useEffect(...)` became `f()(0, ...)`); the `;` the author left out is written.
- A dynamic import with a variable may start with an alias (`import(\`@/layouts/${name}/index.vue\`)`, as Vue's `defineAsyncComponent` is
  usually written), and the variable may be in the name of a folder (`${name}/index.vue`), not only in the last name; the extension must still be written out.
- A build driven by a `webpack.config.*` or `rspack.config.*` names the chunk of the default entry `main.js`, as webpack and Rspack do, not
  `bundle.js`, so a page template that says `<script src="./main.js">` finds it.
- Rspack's `HtmlRspackPlugin` (from `@rspack/core`) works: the compiler takes Rspack's built-in plugins through `__internal__registerBuiltinPlugin`,
  and writes the page (the template with `<%= htmlWebpackPlugin.options.title %>`, `meta`, `base`, `inject`, `scriptLoading`, `filename`) with a
  `<script>` and `<link>` for each initial chunk. Another built-in plugin is named in a warning.
- A JSX spread child (`<List>{...items}</List>`) builds in the automatic runtime (`children: [...items]`).
- A decorator on a class field uses the output's names for what it refers to (it kept the source name when the bundler had renamed an
  import, as with Lit's `@property`).
- A script may import a file of `public/` by its address (`import icons from '/icons.svg'`, which a Vue template with `<use href="/icons.svg#a">`
  becomes): the project folder is tried, then `public/`, when no such file is on the disk.
- `import.meta.glob` patterns may start with an alias (`@/views/**/*.vue`), from `--alias` or the configuration's `resolve.alias`
  when it maps a name to a path.
- A configuration file that imports another file without its extension (`./config/options`, usual in a TypeScript `vite.config.ts`)
  is bundled first, as Vite does, when Node cannot follow the import.
- A part of a file that a plugin names by language (`Page.vue?vue&type=script&lang.ts`) is read as that language, so the
  TypeScript in a Vue `<script setup lang="ts">` block builds.
- A TypeScript function overload signature inside another function is removed from the output (it was left as a
  bodiless `function f(obj)`, a syntax error).
- In a TypeScript file, `export { Draft } from "./x"` of a name that module does not export is taken to be a type and left out
  of the output, as `tsc` and esbuild do, and no longer an error.

## 0.1.0-alpha.1 - 2026-11-01

The program is the same as in 0.1.0-alpha.0. This is the first release whose npm packages and crate were published by the
release workflow, with provenance: check them as [docs/verifying.md](docs/verifying.md) describes.

## 0.1.0-alpha.0 - 2026-10-31

First release.

The registries only accept trusted publishing from a package that already exists, so the npm packages and the crate of this
first version were published by hand, **without provenance**. Their files are the ones attached to this release: compare them
with `SHA256SUMS` as [docs/verifying.md](docs/verifying.md) describes. Every later release is published by the release workflow, with provenance.

### Added

- A bundler for JavaScript, TypeScript, JSX, JSON and CSS with no dependencies (not even crates):
  module graph, linking, tree shaking, code splitting, minifying, source maps, defines, loaders
  (text, base64, data URL, binary, file, empty, CSS and local CSS) and `?raw`, `?url` and `?inline`
  import suffixes.
- Plugins: Rollup and Vite plugins, esbuild plugins, webpack loaders and compiler plugins, and
  Parcel plugins, run by a Node 24 or later process. What is covered by tests is listed in the README.
- Module federation: containers, remotes, shared packages, the manifest, generated and consumed
  types, runtime plugins and development servers, compatible with the containers rspack and
  Vite build (tested in Chromium).
- `--watch` and `serve` (a development server with live reload). Stopping `--watch` cleanly with Ctrl-C is tested on
  Linux and macOS only.
- Release files: one tarball per platform, `SHA256SUMS`, an SBOM that lists zero components, and
  Sigstore signatures. The binaries are not signed with an operating-system key; see
  [docs/verifying.md](docs/verifying.md).
- The command is `rkp`. `rkp --version`.
- Pages: `rkp bundle index.html --outdir dist` builds the module scripts and linked style sheets a page names, copies the
  images and media it names and `public/`, rewrites the page, and runs plugins' `transformIndexHtml` on it (ES modules, or
  one file with `--format iife`).
- `--banner`, `--footer`, `--drop:console`, `--drop:debugger`, `--packages=external`, `--resolve-extensions`,
  `--preserve-symlinks`, `--pure`, `--metafile`, `--entry-names`, `--chunk-names`, `--out-extension`, `--legal-comments`, `--inject`, `--jsx-dev`, `--tsconfig-raw`; an unknown option is an error.
- Module federation: `getPublicPath`, `dts` `outputDir`, `generateAPITypes`, `additionalFilesToCompile`, `abortOnError`, `timeout`, `maxRetries`, `remoteTypeUrls` and `dev.disableLiveReload` / `disableHotTypesReload` are used; what is not carried out is named in a warning.
- Module federation: `compilerInstance`, `extractThirdParty`, `extractRemoteTypes`, `afterGenerate`, `family`, `remoteTypesFolder`, `consumeAPITypes`, `runtimePkgs` and the router `bridge` are carried out; only `dts.implementation` is named in a warning.
- `--target`: object rest is rewritten wherever it is (nested in other patterns, after computed keys, in assignments and `catch`); a return on an async generator suspended in `yield*` ends it; an async arrow with a rewritten body (`??`, `?.`) no longer gets its wrapper twice.
- `--target` takes engines with versions (`chrome80`, `safari13.1`, `node18`, `firefox78`, `ios14.5`, `edge90`, `opera70`), alone or with years in a comma-separated list; only what one of them lacks is rewritten. Class fields, private members and static blocks are rewritten together when an engine lacks any of them.
- `--target`: top-level await is rewritten for targets that lack it when the program is one file with nothing exported (the whole program becomes an async function, or a generator run by `__async` below es2017).
- JS API: `plugins` takes plugin objects (their hooks run in the calling process, across a local socket; `emitFile`, `parse`, `getModuleInfo` and the other context methods that answer at once work, and `configureServer` gets middlewares and `ws.send`) and `{ module }` descriptors.
- `rkp serve --https` (with `--https-cert` and `--https-key`, or a self-signed certificate it makes and keeps): TLS (HTTP/2, or HTTP/1.1 for clients that ask for it) through a Node.js proxy in front of the dev server.
- `rkp serve --hmr`: changed modules are replaced in the open page (`import.meta.hot.accept`, `dispose`, `data`, `decline`, `invalidate`), with the page reloading only when a change reaches an entry nothing accepts; top-level await and decorators work, and React Fast Refresh keeps the state of components (when `react-refresh` is installed).
- Plugins: Vue (`@vitejs/plugin-vue`) and Svelte 5 (`@sveltejs/vite-plugin-svelte`) work, including under `--hmr`; hooks written as objects with a `handler`, `configEnvironment`, the `serve` command, and `lang.<ext>` queries (`?vue&type=style&lang.css`) are understood.
- A normal bundle no longer breaks when a module declares a top-level name the helpers use (lodash-es declares `Symbol`).
- Tested in headless Chromium only: the development server, `--hmr` and federation have not been tried in Firefox or Safari.
- The development server (and the HTTPS proxy) answers on both loopback addresses when the host is `localhost`; before, it listened on the first address `localhost` resolved to, so `http://127.0.0.1:PORT` was refused on machines where that is `::1`.
- A hook of a plugin object that calls a blocking context method (`emitFile`, `parse`, `getModuleInfo`, ...) could wait forever on a machine with few cores; the answer is now awaited without that race.
- JSX: a space between two elements on one line (`<a/> <b/>`) is kept, as Babel and esbuild keep it.
- `--dts-bundle`: one merged `.d.ts` for each entry instead of one for each source file.
- `--dts` and `--dts-dir`: declaration files for the entries, written with the project's `typescript` (JS API `dts`, `dtsDir`).
- `--target=es2015` to `es2025`: `**`, `?.`, `??`, logical assignment, numeric separators, optional `catch` and trailing commas
  and object spread and rest (in declarations, parameters and `for of`), class fields, private members and static blocks are
  async functions (below es2017), `for await` and async generators (below es2018) are rewritten for targets that lack them; what cannot be rewritten stops the build and is named.
- `import.meta.env` with `MODE`, `DEV`, `PROD`, `SSR`, `BASE_URL` and the `VITE_` variables of `.env` files (`--mode`, `--env-dir`,
  `--env-prefix`, `--no-env-files`).
- Dynamic imports with a variable in the path (`import(`./locales/${name}.js`)`), with the rules of Rollup's plugin for them.
- `./a.wasm?init` instantiates a WebAssembly module (a function, as Vite's).
- `import.meta.glob`, and workers (`new Worker(new URL(...))`, `?worker`, `?sharedworker`, with `&inline` and `&url`).
- Builds for linux (x64 and arm64, glibc and musl), macOS (arm64 and x64) and Windows (x64). The unit tests that use fake
  Unix paths run on Unix only; each release build bundles and runs a program with the binary it made.
- A JavaScript API in `@rathkit/pack`: `build(options)`, `serve(options)`, `run(args)`, with types.
- npm packages: `@rathkit/pack` (a launcher) and one package per platform, published with provenance on the `next` tag.
