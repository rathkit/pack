# How Pack is checked

Part of the [Rathkit Pack](../README.md) documentation.

Node, V8 and the TypeScript compiler are the oracles, and nothing here is trusted until it
agrees with them:

| Layer | Oracle | Scale |
|---|---|---|
| JavaScript parser | V8 | 20,000+ real files, plus fuzzed mutants |
| Scope analysis | V8 | 4,590 declaration-pair programs |
| Resolution | `require.resolve`, `import.meta.resolve` | 231,000 requests |
| Linking | Node's own module linker (link only) | 1,100 real closures, 32,000 random programs |
| TypeScript parser | `tsc`'s parser | 12,000 `.d.ts` files, 8,000 source files |
| Bundles | the same program run unbundled | 32 fixtures in nine output modes, 5 code-splitting programs, 6,000+ random multi-module programs, 570 real packages, real libraries doing real work (TypeScript, Prettier, Terser, Babel, React DOM) |
| `--target` | the same program as written (Node has all of it), rewritten for a target in four output forms | 21 programs for 7 years and 6 engines (357 builds), and 1,600+ random programs of optional chains, `??`, logical assignment, `**`, spread and rest in every position, classes with private members, async functions, `for await`, async generators, `super` and top-level await (`tools/fuzz-target.mjs`) |
| Minifier | the same program under other names and spellings (same trees up to the syntax rewrites it is allowed, same literals, every identifier denotes the same binding), and the same output when run | 37,779 real modules; every bundle test above also runs minified; 1,000 random programs built from the constructs the rewrites touch (`tools/fuzz-syntax.mjs`) |
| Output that is not minified | the same file with nothing left out (`RATHKIT_LAYOUT=off`): one syntax tree (`tools/check-plain.mjs`) | 67,903 files of installed packages; each run in CI takes about 4,000 others |
| Plugins | the same program with the plugins' effects, run by Node: virtual modules, aliases, transforms, hooks in order, emitted files and chunks, module info, `this.parse`, esbuild namespaces, webpack loaders with pitch and inline requests, webpack compiler hooks (lifecycle order, assets, stats, child compiler, built-in plugins), Parcel plugins of every kind, source maps through a transform (Node's own stack traces) | 10 programs x 3-4 output modes (`tools/run-plugins.mjs`); `--watch` (`tools/run-watch.mjs`); the ESTree of every `.js` file in a project's `node_modules` against acorn's (`tools/check-estree.mjs`; 223,000 files on the development machine); real packages as listed under "What is covered by tests" |
| Loaders, style sheets | the values a program reads from imported text, base64, data URLs, bytes and copied files; CSS text snapshots; every CSS source map segment leads back to the same token in the source | 3 programs x 7 output modes (`tools/run-loaders.mjs`); every style sheet in a project's `node_modules` maps correctly (76 on the development machine) |
| Defines | the same program run unbundled with the values put in place first, and no dead module left in the bundle | 3 programs x 7 variants x 6 output modes (`tools/run-defines.mjs`) |
| Minifying in pieces | the same bundle minified in one pass (`tools/check-pieces.mjs`: byte for byte, every format, many cuts and few) | every fixture and every package in a real project; source maps for a 1.1 MB NestJS bundle byte for byte |
| Source maps | the other end of every mapping (the token in the generated file is the token in the original, or the identifier the map says was renamed), and Node's own stack traces | 1.3 million mappings in the TypeScript compiler bundle, 20,000 error sites in generated TypeScript/JavaScript/CommonJS programs across 7 output modes, every fixture |
| JSX, decorators, metadata | `tsc`'s own transform | 18 programs in both JSX modes; the standard-decorator ones also as `cjs`, `iife` and unshaken |

The browser checks (development server, `--hmr`, Fast Refresh, Vue, Svelte, federation) run in headless Chromium, Firefox and WebKit
(`BROWSER=firefox node tools/run-hmr.mjs`; the tools drive the browsers with no dependency, `tools/lib/browsers.mjs`). WebKit is Playwright's
Linux build, not Safari, which has not been tried.

```
cargo test                                    # unit tests and the Node comparisons
TS_MODULE=/path/to/typescript cargo test      # also the comparisons against tsc
node tools/run-fixtures.mjs                   # bundle fixtures vs Node
node tools/run-plugins.mjs                    # Rollup, Vite, esbuild, webpack and Parcel plugins through the host
node tools/run-watch.mjs                      # --watch: rebuilds, plugin hooks, restart on config change, Ctrl-C
node tools/run-proxy.mjs                      # server.proxy of a Vite config: rules, streams, WebSockets, other sites kept out
node tools/run-serve-config.mjs               # server.* of a Vite config: port, host, https, headers, allowedHosts, cors, overlay, open
node tools/run-serve-pages.mjs                # html pages as entries of the development server, and that the npm launcher stops it
node tools/run-rebuild.mjs                    # a rebuild that keeps what it can writes what a fresh build writes
node tools/run-serve.mjs                      # serve: pages, middlewares, html hooks, css swaps, reloads, errors
node tools/run-federation.mjs                 # module federation in a browser (BROWSER=chromium|firefox|webkit): our host and remote, rspack's, dev servers, types
node tools/test-federation-runtime.mjs        # the federation runtime without a browser
node tools/diff-semver.mjs                    # the runtime's version ranges vs npm's semver
node tools/check-estree.mjs DIR...            # the ESTree of every .js file against acorn's (needs acorn; ACORN_DIR)
node tools/run-loaders.mjs                    # loaders and style sheets (UPDATE_SNAPSHOTS=1 rewrites the CSS snapshots)
node tools/run-defines.mjs                    # --define vs the values set in Node
node tools/test-npm-wrapper.mjs                 # the npm launcher and platform packages
node tools/check-options.mjs                  # the list of options (src/help.txt) against the parser, the API's types and docs/options.md
node tools/check-types.mjs                    # the types of rkp(tool, …) with each TypeScript, and in a project without the tools
node tools/run-scripts.mjs                    # pages of plain scripts (--format iife --splitting) in a browser
node tools/run-bun.mjs                        # `rkp('bun', options)` against `Bun.build`, in Bun and in Node (needs test-deps-libraries)
node tools/run-css-engines.mjs                # style sheets written for older browsers look the same as the originals, in a browser
node tools/run-in-code.mjs                    # rkp('webpack', …), rkp('rspack', …), rkp('esbuild', …), rkp('vite', …), rkp('rollup', …), rkp('rolldown', …) and rkp.minify('terser', …) and the like against the tools themselves: what the files do, in a browser and Node
node tools/run-commands.mjs                   # rkp exec webpack|rspack build|serve against the commands themselves
node tools/run-examples.mjs                   # the projects of examples/ build and run, and what npm/pack/AGENTS.md states holds
node tools/scan-secrets.mjs [--history]         # secrets in the files, or in every commit ever (the values are not printed)
node tools/check-denylist.mjs [--history]     # the private word list (RATHKIT_DENYLIST) against the files, or every commit
node tools/run-assets.mjs                     # image, font and SVG plugins (url, svgr, file-loader, copy) run for real
node tools/run-css.mjs                        # Sass, Less, Stylus, PostCSS and CSS modules with the real compilers, no config file
node tools/run-sourcemaps.mjs                 # stack traces through source maps vs the original positions
node tools/check-pieces.mjs                    # minifying in pieces vs in one pass (add --packages PROJECT for every package)
node tools/check-sourcemap.mjs OUT.js         # one bundle's map against both ends
python3 tools/fuzz-bundle.py --seed 1         # random programs vs Node
node tools/fuzz-target.mjs --seed 1            # random programs using what --target rewrites, as written vs rewritten for a target
node tools/diff-packages.mjs PROJECT          # every package in PROJECT/node_modules
node tools/diff-real.mjs PROJECT              # real library workloads
```
