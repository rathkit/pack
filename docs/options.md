# Options

Part of the [Rathkit Pack](../README.md) documentation. Made from `src/help.txt` by `node tools/check-options.mjs --write`: change that file, not this one.

```
rkp bundle ENTRY... --outfile FILE | --outdir DIR [OPTIONS]
rkp serve ENTRY... [OPTIONS]
```

`--name VALUE` can be written `--name=VALUE`. An option that ends in `...` can be given more than once. `rkp bundle --help` prints the same list. The second column is
the name of the option in the JavaScript API (`build({ ... })`, `serve({ ... })`), whose types are in `index.d.ts` of the package.

## What to build

| Option | API | |
|---|---|---|
| `ENTRY...` | `entries` | The files to build, or html pages (their scripts and style sheets are built and the page is written again). `NAME=ENTRY` names the output of an entry: `pages/home=src/home.js`. |
| `--outfile FILE` | `outfile` | One output file, for one entry. |
| `--outdir DIR` | `outdir` | A folder for the output: needed for several entries, pages, `--splitting` and federation. |
| `--format esm\|cjs\|iife\|umd\|amd` | `format` | The module format. Default `esm`. `esm,cjs` writes both for a library. The API takes one. `umd` is for Node, AMD loaders and a plain `<script>`, in one file. |
| `--global-name NAME` | `globalName` | `iife` and `umd`: the global that gets the exports (`site.app` too). |
| `--global SPEC=NAME...` | `globals` | `iife` and `umd`: the global an external module is read from, `react=React`. With `umd` it is guessed when it is not given. |
| `--platform-browser` | `platform` | The program is for browsers: Node's own modules are not left outside. In the API: `platform: 'browser'`. |
| `--target VERSION` | `target` | The oldest JavaScript the output may need: `es2015` to `es2025`, `esnext` (the default: nothing is rewritten), `es5`, or engines as `chrome80,safari14,node18`. |
| `--supported NAME=true\|false...` | `supported` | One feature the output may use or not, whatever the target says, by esbuild's name for it: `async-await=false` rewrites `await` for `zone.js`. |
| `--browserslist QUERIES` |  | The browsers when there is no `--target`, `'chrome >= 80, ie 11'`. Without it, the browserslist of the project is read. |
| `--splitting` | `splitting` | Code that entries share, and code loaded with `import()`, goes to files of its own. With `--format iife` they are plain scripts, for `<script src>`. |
| `--chunk-global NAME` | `chunkGlobal` | With `--splitting` and `--format iife`: the global that the scripts find one another by, `rkpChunks` without it. Two programs of one page need two names. |
| `--watch` |  | Build again when a file changes, until stopped. |

## Size

| Option | API | |
|---|---|---|
| `--minify` | `minify` | Shorten the output: all three of the next. |
| `--minify-whitespace` | `minify` | Leave out spaces, line breaks and comments. In the API: `minify: { whitespace: true }`. |
| `--minify-identifiers` | `minify` | Shorten the names of variables. In the API: `minify: { identifiers: true }`. |
| `--minify-syntax` | `minify` | Write the same thing in fewer characters. In the API: `minify: { syntax: true }`. |
| `--keep-names` | `keepNames` | Do not shorten the names of functions and classes, for a program that reads `.name`. |
| `--no-keep-names` | `keepNames` | Shorten them although the project has decorators (there they are kept by default). |
| `--keep-name NAME...` |  | Do not shorten this name, whatever it belongs to, and give it to nothing else. |
| `--top-level` |  | With `--no-bundle`: what a script declares at its top is used by that script alone, so it may be shortened or left out. |
| `--minify-target LIST` |  | Engines that the minifier may write newer syntax for, as in `--target`, when the sources are not to be rewritten for them. |
| `--no-treeshake` | `treeShaking` | Keep code that is not used. In the API: `treeShaking: false`. |
| `--pure NAME...` | `pure` | Calls of this name have no effect, so an unused one is removed: `styled.div`. |
| `--drop console\|debugger\|NAME...` | `drop` | Remove every `console.*(...)` call, every `debugger` statement, or every call of this function (`assert`, `log.debug`), with all that only its arguments need. |
| `--drop-labels NAME,...` | `dropLabels` | Remove every statement with one of these labels: `DEV: check()`. |
| `--legal-comments WHERE` | `legalComments` | License comments when minifying: `none` (left out, the default), `eof` (at the end of the file), `linked` or `external` (a file beside it, with and without a comment that names it). |
| `--all-comments` |  | Every comment counts as a license comment. |

## Modules

| Option | API | |
|---|---|---|
| `--external NAME...` | `external` | Leave an import as it is: `react` (and `react/jsx-runtime`), or a pattern with one `*`. |
| `--packages external\|bundle` | `packages` | `external` leaves out all installed packages. Default `bundle`. |
| `--alias NAME=PATH...` | `alias` | An import of NAME, and of anything below it, is one of PATH. |
| `--condition NAME...` | `conditions` | One more condition for the `exports` and `imports` of a package.json. |
| `--main-field NAME...` | `mainFields` | The fields of package.json that name a package's file, in order. Default `module`, `main`. |
| `--resolve-extensions LIST` | `resolveExtensions` | The extensions tried for an import without one. Default `.tsx,.ts,.jsx,.js,.mjs,.cjs,.mts,.cts,.json`. |
| `--preserve-symlinks` | `preserveSymlinks` | A symbolic link counts as the file it is, not as the one it points to. |
| `--define KEY=VALUE...` | `define` | Replace an expression by a value: `process.env.NODE_ENV="production"`. |
| `--inject FILE...` | `inject` | What FILE exports stands in for the globals of those names, in the modules that use them. |
| `--loader .EXT=NAME...` | `loader` | How files with this extension are read: as a language (`js`, `jsx`, `ts`, `tsx`, `json`), or as `text`, `base64`, `dataurl`, `binary`, `file`, `copy` (the import stays and leads to a copy of the file: a native addon), `empty`, `css` or `local-css` (CSS modules). `default` undoes one before it. |

## JSX and TypeScript

| Option | API | |
|---|---|---|
| `--jsx automatic\|classic\|preserve` | `jsx` | How JSX is written: imports of `react/jsx-runtime` (the default), calls of `React.createElement`, or as it is, for a library whose users compile it (not with `--minify`). |
| `--jsx-dev` | `jsxDev` | JSX for React's development builds, with the place of each element. |
| `--jsx-import-source NAME` | `jsxImportSource` | The package of the JSX runtime, `preact`. Default `react`. |
| `--jsx-factory NAME` | `jsxFactory` | `classic`: the function that is called, `h`. |
| `--jsx-fragment NAME` | `jsxFragment` | `classic`: what stands for `<>`, `Fragment`. A file can say all of this for itself, in a comment before its first statement: `/** @jsxImportSource preact */`, `@jsx h` (which means `classic`), `@jsxFrag Fragment`, `@jsxRuntime classic`. |
| `--tsconfig FILE` | `tsconfig` | The tsconfig.json to use. Without it, the one of the project. |
| `--no-tsconfig` | `tsconfig` | Use none. In the API: `tsconfig: false`. |
| `--tsconfig-raw JSON` | `tsconfigRaw` | A tsconfig given as text, in place of any file. |
| `--experimental-decorators` | `experimentalDecorators` | TypeScript's older decorators. |
| `--decorator-metadata` | `decoratorMetadata` | Write the types that decorators read (`emitDecoratorMetadata`). |
| `--strict-null-checks` | `strictNullChecks` | What `strictNullChecks` means for the types written for decorators. |
| `--dts` | `dts` | Write declaration files (`.d.ts`) for the entries, with the TypeScript of the project. |
| `--dts-dir DIR` | `dtsDir` | The folder for them. Turns `--dts` on. |
| `--dts-bundle` | `dtsBundle` | One declaration file for each entry, which every setting of TypeScript can read. Turns `--dts` on. |

## Names and what else is written

| Option | API | |
|---|---|---|
| `--entry-names TEMPLATE` | `entryNames` | The names of entry files, with `[name]` and `[hash]`: `js/[name].[hash]`. Default `[name]`. |
| `--chunk-names TEMPLATE` | `chunkNames` | The names of the other scripts. Default `[name]-[hash]`. |
| `--asset-names TEMPLATE` | `assetNames` | The names of copied files, with `[name]`, `[hash]` and `[ext]` (without a dot). |
| `--css-module-names PATTERN` | `cssModuleNames` | What the classes of CSS modules are called: a pattern with `[local]` (the class), `[name]` (the file) and `[hash]`. By default `[hash]_[local]`. |
| `--out-extension .js=.EXT...` | `outExtension` | Another extension for scripts, or for style sheets with `.css=.EXT`. |
| `--public-path PATH` | `publicPath` | What the addresses of copied files start with, `https://cdn.example.com/`. |
| `--sourcemap[=linked\|inline\|external]` | `sourcemap` | Source maps: a file and a comment that names it (`linked`, the default), in the script, or a file alone. |
| `--no-sources-content` | `sourcesContent` | Leave the original text out of the maps. In the API: `sourcesContent: false`. |
| `--banner[:js\|:css]=TEXT` | `banner` | Text before the code of every script, or of every style sheet. |
| `--footer[:js\|:css]=TEXT` | `footer` | The same, after the code. |
| `--charset utf8\|ascii` | `charset` | `ascii` writes every other character of a script as an escape, for a file that is served without an encoding. Default `utf8`. |
| `--inline-script` |  | Write `</script` in strings so that the code can stand in a page. |
| `--original-paths` | `originalPaths` | `import.meta.url`, `__dirname` and `__filename` are those of the source files. |
| `--allow-overwrite` | `allowOverwrite` | Let the build write over one of the files it reads. |
| `--metafile FILE` | `metafile` | What went in and what came out, as JSON in the shape of esbuild's. `rkp analyze FILE` makes a page of it. |
| `--list-files FILE` |  | The files the build wrote, one absolute path to a line. In the API: the result's `files`. |
| `--depfile FILE` |  | The files the build looked at, as JSON, for a build system that caches. |
| `--no-bundle` |  | Compile each entry by itself: types, JSX, syntax and minifying, with its imports left as they are written. |
| `--stdin FILE` |  | An entry whose text comes from standard input. FILE is its name; it need not exist, and its imports are looked for from there. |

## Libraries

| Option | API | |
|---|---|---|
| `--preserve-modules` |  | One output file for each module. |
| `--preserve-modules-root DIR` |  | The folder their paths start from. Turns `--preserve-modules` on. |
| `--css-imports` |  | With `--preserve-modules`: a file imports the style sheet of its module, which is named after its source (`button.module.scss` is `button_module.css`). Without it nothing imports the sheets. |
| `--module-names full\|short` |  | With `--preserve-modules`: `Counter.vue` is written as `Counter.vue.js` (the default) or as `Counter.js`. |
| `--exports auto\|named` |  | `cjs`, `umd`, `amd`, and `iife` with a global name: with `auto` a single default export is the value itself (`module.exports`), with `named` it is in an object. A list of formats has `auto` when nothing is said. |
| `--interop auto\|default\|compat` | `interop` | `cjs`, `umd`, `iife`: what the default import of an external module is. `auto`: its `default` if it says `__esModule`, but the whole module for a file that Node runs as an ES module. `default`: always the whole. `compat`: by `__esModule` everywhere. |
| `--write-exports[=FILE]` |  | Set `main`, `module`, `types` and `exports` of package.json (or FILE) to what was written. |

## Config files, plugins and environments

| Option | API | |
|---|---|---|
| `--config FILE` | `config` | A config file: `rathkit.config.mjs`, or one of Vite, Rollup or webpack. |
| `--no-config` | `config` | Ignore the config file of the project. In the API: `config: false`. |
| `--mode NAME` | `mode` | `import.meta.env.MODE`, and which `.env.NAME` files are read. Default `production`, and `development` for `serve`. |
| `--env-dir DIR` | `envDir` | Where the `.env` files are. Default: the current folder. |
| `--env-prefix PREFIX...` | `envPrefix` | The names of `.env` files that reach the program start with it. Default `VITE_`. |
| `--no-env-files` | `envFiles` | Read no `.env` files. In the API: `envFiles: false`. |
| `--ssr` | `ssr` | The program is for a server: `import.meta.env.SSR` is true and installed packages stay outside. |
| `--environment NAME` | `environment` | Build this environment of a Vite config. |
| `--app` |  | Build every environment of a Vite config, as `vite build --app` does. |
| `--federation FILE` | `federation` | Module federation: a JSON file with the options of `ModuleFederationPlugin`. The API takes the options too. |
| `--real-federation-plugin` |  | Run the federation plugin of a Vite config itself, instead of reading its options. |

## Development server

| Option | API | |
|---|---|---|
| `--port N` | `port` | The port. Default 5173. `0` is any free one. |
| `--host HOST` | `host` | The address to listen on. Default `localhost`. `0.0.0.0` is every address of the machine. |
| `--open[=/PAGE]` |  | Open the page in a browser. |
| `--hmr` | `hmr` | Replace changed modules in the open page, instead of loading it again. |
| `--react-refresh` | `reactRefresh` | `--hmr`: React components keep their state. On when the project has `react-refresh` or a React plugin of Vite. |
| `--no-react-refresh` | `reactRefresh` | Turn that off. |
| `--https` | `https` | Serve over HTTPS, with a certificate made for this machine. |
| `--https-cert FILE` | `https` | A certificate of your own (PEM). In the API: `https: { cert, key }`. |
| `--https-key FILE` | `https` | Its key. |
| `--cors-origin ORIGIN...` | `corsOrigins` | Another site that may read what the server has. |
| `--ready-file FILE` |  | Written once the server listens (or `--watch` watches) and the first build is done. |

## JavaScript API only

| Option | API | |
|---|---|---|
|  | `cwd` | Where relative paths start. Default: the current folder. |
|  | `plugins` | Plugin objects with hooks as in Rollup and Vite, or `{ module, export, options }`. See docs/plugins.md. |
|  | `env` | Added to the environment of the program and of plugins. |
|  | `signal` | An `AbortSignal` that stops the program. |
|  | `entryPoints` | esbuild's name of `entries`. |
|  | `absWorkingDir` | esbuild's name of `cwd`. |
|  | `bundle` | Taken when `true`: this program always bundles. |
|  | `logLevel` | Taken, and has no effect: warnings and errors are in the result. |
|  | `color` | The same. |
|  | `logLimit` | The same. |

## Other commands

- `rkp exec COMMAND` runs a command of the project (from `node_modules/.bin`, or a JavaScript file) and answers its calls of Vite's `build` and `createBuilder`: `rkp exec astro build`.
  It is for frameworks that start Vite themselves and have no Vite config to build from. The rest of `vite` is the installed one, development servers included, and `build` with `watch`
  is left to it. It ends with the exit code of the command.
- `rkp exec vite build` is `rkp bundle --app` with the options of Vite's command line. (`--watch` is left to Vite.)
- `rkp exec webpack build`, `webpack serve`, `rspack build` and `rspack serve` run those commands with the builds made by rkp.
- `rkp exec rollup -c` and `rkp exec rolldown -c` run those commands, with `--watch` too, and the builds are made by rkp.
- `rkp exec rsbuild build` and `rkp exec rsbuild dev` run Rsbuild's own commands, with the builds that they ask `@rspack/core` for made by rkp.
- `rkp exec storybook build` builds a Storybook that uses its Vite builder. (`rkp exec storybook dev` runs too, with Vite's server; the webpack builder is left as it is.)
- `rkp exec ng build` and `rkp exec ng serve` build Angular applications (the `application` builder) with rkp in place of esbuild. Angular compiles the templates; the style sheets of components stay with esbuild.
- `rkp exec vitest` runs Vitest with the project's modules and test files made ready by Pack, together, where Vite does them one by one. The configuration, the plugins, mocks and
  reports stay Vitest's. Vite still makes a module that a plugin of the project changes, that uses `import.meta.glob`, or that mocks (`vi.mock` and the like), and all of them
  with coverage, in browser mode, or where Vite's dependency optimizer is on for tests. A test on the text of a function (`fn.toString()`) sees it as it was written, not as
  Vite prints it.
- `rkp migrate [DIR] [--write] [--no-run]` finds the bundler a project uses and prints the `rkp` commands that replace it; `--write` adds them to the scripts of package.json.
- `rkp analyze META.json [--outfile REPORT.html]` makes a page that shows what is in a build, from what `--metafile` wrote.
- `rkp check FILE.ts...` runs the optional checker, if it is installed; it finds some mistakes in types and does not replace `tsc` ([typechecker.md](typechecker.md)).

## tsconfig.json

It is found automatically and supplies `paths`, `baseUrl`, `jsx`, `jsxImportSource`, `jsxFactory`, `jsxFragmentFactory`, `experimentalDecorators`,
`emitDecoratorMetadata` and `strictNullChecks`, following `extends`. A name that `baseUrl` finds in the project comes before an installed
package of that name, except in the files of installed packages themselves and with a `vite.config` (Vite does not read `baseUrl`).

Development commands (`--estree FILE`, which prints a file as ESTree JSON, `--globals FILE`, `--graph`, ...) are listed by running the program with no arguments.
