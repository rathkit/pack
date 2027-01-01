# Rsbuild and Rslib on Pack: what a trial found

This is the report of [#49](https://github.com/rathkit/pack/issues/49), made on 2026-12-31 with Rsbuild 2.4.0, Rslib 1.1.5 and Rspack 2.4.0. It
decides how [#50](https://github.com/rathkit/pack/issues/50) to [#53](https://github.com/rathkit/pack/issues/53) are done. Nothing of
this is in a release yet: `rkp` does not read `rsbuild.config.*` or `rslib.config.*` by itself.

## What was tried

The example projects of the two repositories (`rsbuild` at 062d7dd, `rslib` at 27c3000), without Storybook and the module federation pair, each
built by its own tool and by `rkp bundle` with a small adapter. The pages of both builds were opened in a browser and their content compared.
The libraries of both builds were imported in Node and a component of each was rendered where that is possible.

**Rsbuild.** `createRsbuild().initConfigs()` gives the Rspack configuration that Rsbuild makes. The adapter takes out of it what Pack does
itself (`builtin:swc-loader`, `builtin:lightningcss-loader`, the CSS extract plugin), turns the names of the output and the JSX settings into
options of `rkp`, and leaves the rest as it is.

| Example | Same page as Rsbuild's | JavaScript and CSS, gzip: Rsbuild | Pack |
| --- | --- | --- | --- |
| lit | yes | 6,095 | 6,083 |
| preact | yes | 4,899 | 4,879 |
| react | yes | 69,285 | 68,332 |
| solid | yes | 12,758 | 10,323 |
| svelte | yes | 17,244 | 10,415 |
| vanilla | yes | 378 | 368 |
| vue | yes | 25,892 | 24,511 |
| node | runs, prints the same first lines | 624 | 76 |

(All scripts and style sheets of a build in one gzip stream, `gzip -9`. Why the differences for solid and svelte are so large was not looked into. Rsbuild
writes license comments to files of their own, which are not counted; Pack leaves them out by default.)

**Rslib.** The configuration it makes for Rspack is about Rspack's inside: one file for each module is done with functions in `externals`.
Pack has that itself, so the adapter reads the libraries (`lib`) of Rslib's own configuration, and makes one `rkp bundle` of each.

| Example | Result |
| --- | --- |
| express-plugin (esm, cjs, declarations) | same exports |
| react-component-bundle, react-component-bundle-false | renders the same |
| react-component-umd | renders the same as a script; not the loaders for AMD and CommonJS that UMD has as well |
| preact-component-bundle-false | same exports |
| vue-component-bundle | renders the same |
| solid-component-bundle-false | the compiled library builds; the one that keeps JSX does not work: Pack has no `jsx: preserve` |
| vue-component-bundleless | fails: the names of the files for the parts of a component are too long |

**Plugins.** With Rsbuild's internal plugin left in, a plugin's `api.transform`, `api.processAssets`, `api.modifyHTML` and
`api.modifyHTMLTags` work as they are.

## What did not work in the trial

What is marked #50, #51 and #52 was done after it: `docs/plugins.md` says what works now.

| | For |
| --- | --- |
| `api.resolve`, `api.onAfterBuild` and the other hooks around a build | #50 |
| `output.copy` (`CopyRspackPlugin`) | #51 |
| scripts of a page are always modules (the adapter sets `scriptLoading: 'module'`) | #50 |
| shared chunks a page starts with are named by `chunkFilename`, not by `filename` | #50 |
| `?url`, `?inline`, `?raw` and `?worker` of Rsbuild: its loaders were taken out, Pack's own rules used, not compared | #50 |
| UMD, `jsx: preserve`, names of the parts of components with one file for each module | #52 |

Not tried: the development server and hot updates, module federation, more than one environment, `output.legalComments`, source maps, and speed.

## Found in Pack

Errors in the support for webpack's configuration, with or without Rsbuild. All are fixed for 0.9.0:

- `mini-css-extract-plugin` with `--entry-names` or `--preserve-modules` failed at the first style sheet.
- Rules that a plugin adds (`VueLoaderPlugin`), `with` in rules, and requests with a name (`a.vue.ts!=!loader!a.vue`) were not understood.
- Plugins never got the attributes of an import.
- Rspack's own `DefinePlugin`, `ProvidePlugin`, `BannerPlugin`, `IgnorePlugin` and `NormalModuleReplacementPlugin` in an
  `rspack.config.js` did nothing without a warning, or failed the build.

## Decision

1. **#50: read `rsbuild.config.*` through Rsbuild's own `initConfigs()`.** Rsbuild's plugins make a configuration, and Pack's webpack support takes
   it. That is far less to write and to keep up with than a plugin interface of our own, and plugins that change the configuration work with no
   further work.
2. **#51 as planned.** Each of Rspack's native loaders and plugins is either Pack's own work (compiling, CSS, minifying) or small (`copy`, `define`).
3. **#52: read `rslib.config.*` directly**, as options of `rkp bundle`. The configuration it makes for Rspack is no use here.
4. **#53, a stand-in for `@rspack/core`: yes.** Pack is to replace the tools it is compared with, without changes to a project, from the command line and in
   code. `rkp exec rsbuild build` and `rkp exec rsbuild dev` run Rsbuild's own commands with compilers that Pack builds for, and `rkp('rspack', options)`
   replaces `rspack(options)` in a program. (The first answer was "not now", as the first two points reach all the examples.)
