# Building: input, resolution and options

Part of the [Rathkit Pack](../README.md) documentation.

```
rkp bundle src/main.ts --outfile dist/app.mjs
```

(`rkp` is the command. The project is Rathkit Pack; the crate is `rathkit-pack` and the npm package is `@rathkit/pack`.)

- Parses ES modules, CommonJS, JSON, TypeScript, JSX and TSX.
- Resolves like Node does (`exports`/`imports` maps with conditions, `node_modules`, `main`
  fields, `sideEffects`) plus the usual bundler extras: `tsconfig.json` `paths` and
  `baseUrl`, `.js` that means `.ts`, `--alias`.
  A build matches a package's `production` export condition and `rkp serve` its `development` one (`--mode` says otherwise;
  `--condition production` or `--condition development` overrides both).
- Options in the style of esbuild's: `--banner:js=TEXT` / `--banner:css=TEXT` (`--banner=TEXT` is for scripts) and the same for
  `--footer`, put around every file of that kind (source maps are moved to match). The `#!` line of an entry stays the first line of its file,
  before the banner, unless the banner starts with one of its own; `--drop:console` (every `console.*(...)` call of the global `console`
  becomes `(void 0)`, arguments included) and `--drop:debugger`; `--packages=external` (every package import is left out of the
  bundle: a name that is not a path, and not made into one by an alias); `--resolve-extensions=.ts,.js`; `--jsx-dev` (JSX to `jsxDEV` of `<import source>/jsx-dev-runtime`, with the file, line and column of each element, as React's development
  builds want; `"jsx": "react-jsxdev"` in a tsconfig does the same); `--tsconfig-raw=JSON` (a tsconfig given as text, used in place of any
  file); `--inject:FILE` (what the file exports stands in for the globals of those names, in every module that uses one and does not
  declare it; a file no module needs is not bundled); `--legal-comments=none|eof|linked|external` (**license comments are left out by default**; see below. These are the comments that say who wrote code and under what terms: `/*! ... */`, `@license`,
  `@preserve`; left out (`none`, the default), put after the code of the file that has them, each once (`eof`), or put in `NAME.LEGAL.txt`, named at the end of the file (`linked`) or not (`external`)); `--entry-names=[name]-[hash]` and `--chunk-names=[name]-[hash]` (templates for the names of the files of entries and of the rest; `[hash]`
  is a hash of what is in the file and in the files it loads, so a name changes when anything the file runs does, which is what
  caching by name needs; `[hash:12]` is a longer one; a name may have folders (`js/[name]`), and must stay in the output folder; `pages/home=src/home.js` as an entry gives its file a name of its own, which `[name]` stands for; one entry is named the same with and without `--splitting`: `[name]` is the entry's file name, and without a template the one file is `bundle.js` when there is no `--splitting`; several entries without `--splitting` share one file, so `[name]` is `bundle` there; `--outfile` names its file itself and ignores the entry template) and `--out-extension:.js=.mjs` (or `.css=`);
  `--pure:NAME` (calls of a name, or of a chain such as `styled.div`, and tagged templates of it, are free of effects, so an unused one
  is removed when what it is given has no effects either); `--preserve-symlinks`; `--depfile=FILE` (JSON, `{"read":[...],"missing":[...]}`: every file the build looked at, and every file it looked for and did not find, so a tool that hashes the inputs of a build can check its list and see what would change the build by appearing; paths are from the working folder with `/` and `..` where needed (a folder ends in `/`), sorted, so the same build in two checkouts of one layout writes the same file. It has the modules, the page, the `tsconfig` chain, `package.json` files used to resolve, `.env*` files, browserslist files, `public/`, the config file and the places searched for each of them, and every file and folder the resolver tried. It does not have what Node does for plugins (the files a config or plugin imports, PostCSS and Sass runs), and when watching it is written again after each build with what that build looked at); `--metafile=FILE` (JSON in the shape of esbuild's metafile: every
  module with what it imports, every file written, named by its path from the working folder (`dist/main.js`; `../shared/lib.js` for a file outside it, so the same build in two checkouts of one layout writes the same metafile; the inputs are named the same way), with its size, its `kind`
  (`entry`, `chunk`, `map`, `asset`, `html`, `public`, `dts`, `legal`, or `exports` for the `package.json` that `--write-exports` changed), and, for scripts
  and style sheets, the modules in it, what it imports and exports and its entry point; the metafile does not list itself;
  `bytesInOutput` is an estimate, the modules' original sizes scaled to the file's size). `--list-files=FILE` writes the path of every file the
  build wrote (the metafile among them, the list itself not), one absolute path to a line; it is what the Node API's `files` is made from. `rkp analyze meta.json --outfile report.html`
  turns a metafile into one HTML page (a treemap by package, the packages and modules of each output with their sizes, what imports a
  module, a filter box; style and script are inline, the page fetches nothing and the metafile is inside it). Without `--outfile` the page
  is on the standard output.
  A word that starts with a dash and is not an option is an error, not a file.
- Pages: `rkp bundle index.html --outdir dist` builds the module scripts the page points at, writes the page again with
  the built files (and their style sheets) in place, runs plugins' `transformIndexHtml` with the built files as `bundle`
  and the entry chunk, and copies `public/`. `<script type="module" src>` tags
  and `<link rel="stylesheet" href>` tags that point at files of the project are built, and the page points at the built files; links to other sites are left as written. The images, icons and media a page names (`<img src>`, `<link rel="icon">`, `<video poster>`, `url()` in `<style>`) are copied under a name with a hash; a file in `public/` stays where it is, and one that is nowhere stays as written (`srcset` and `style=""` attributes are not read). With ES modules (the default) a page's scripts and sheets are separate files and scripts that share code share a file. With `--format iife` everything is one file that the page loads once (the other script and sheet tags are removed). `--format cjs` is an error: a browser cannot load CommonJS.
- Imports of a path with a variable, `import(\`./locales/${name}.js\`)` or `import('./locales/' + name + '.js')`, as
  `@rollup/plugin-dynamic-import-vars` reads them: the path starts with `./` or `../`, a variable stands for one name (never
  crosses a `/`), and the extension is written out after the last variable. Each file that fits becomes an `import()` that the
  chosen path picks among (an unknown path rejects with "Unknown variable dynamic import"), so code splitting makes a file of
  each. Anything else is left as written, with a warning when it looks like it was meant to work; `import(name)` alone and
  package names are left quietly. A file added to a folder starts a build again when watching.
- `import.meta.env`, as Vite makes it: `MODE` (`production` for a build, `development` for `serve`, or `--mode`), `DEV`, `PROD`
  (`--mode development` or `production` decides; any other mode follows the command), `SSR` (false; true with `--ssr`) and `BASE_URL` (`/`, or
  `--public-path`), and the variables of `.env`, `.env.local`, `.env.[mode]` and `.env.[mode].local` in the project folder (or
  `--env-dir`) whose names start with `VITE_` (or `--env-prefix`, which can be given again); the rest of a `.env` file is not put
  in the output. A later file wins, the real environment wins over the files, `--define:import.meta.env.NAME=...` wins over both,
  and `$NAME`, `${NAME}` and `${NAME:-default}` in a value are replaced once the files are merged (not in single quotes).
  `import.meta.env` alone is an object of all of these. `--no-env-files` reads no files; a change to a `.env` file starts a
  build again when watching.
- **Building for a server**, `rkp bundle src/entry-server.js --ssr --outdir dist/server`, as `vite build --ssr`: `import.meta.env.SSR` is true, `process.env.NODE_ENV`
  is read when the program runs, and packages are found by their `node` exports. An installed package that Node can load stays an import; bundled are the packages of
  the same repository (linked ones), those only another package can see, and files Node does not read (`.css`, `.svelte`). `ssr.noExternal` and `ssr.external` of a Vite config change that. Style sheets
  and copied files are not written (the build for the page writes them, and their class names and file names are the same in both), unless the config sets `build.ssrEmitAssets`. With `--outdir` the output is split as with
  `--splitting`. The entry may come from the config (`build.ssr`). `--environment NAME` builds one of the config's `environments` the same way, with its own `input`, `define`, `external` and `resolve`.
- `--target=es5` ... `es2025` (or `esnext`, the default, which rewrites nothing): the version of JavaScript the output may use.
  A target can also name engines with versions, `--target=chrome80,safari13.1,node18` (engines: `chrome`, `edge`, `firefox`, `safari`,
  `ios`, `node`, `opera`, `ie`; years and engines mix), and then only what one of them lacks is rewritten: Chrome 80 has `?.` and `??`
  but not `??=`, private members or top-level await. The versions come from MDN's compatibility tables.
  Syntax newer than it is rewritten, as `--target` does in esbuild: `a ** b` and `**=` (`Math.pow`), `?.`, `??`, `||=` `&&=` `??=`
  (a value used twice goes in a temporary `var` declared once at the top of the file), numeric separators, `catch` without a
  binding, a trailing comma in a call or parameter list, and object spread (`__spreadValues` and `__spreadProps`, which keep getters
  and methods) and object rest (`__objRest`) in a declaration, a function parameter (also of an arrow with an expression body), a `for of`, `catch`
  or an assignment, nested in other patterns or after computed keys (a nested pattern is read after the outer one is done), and class fields, private members (`#x`, private methods and accessors, `#x in o`) and static blocks
  (`__publicField`, and a `WeakMap` or `WeakSet` per private name, as esbuild does), and async functions, methods and arrows (generators run by `__async`, each `await` a `yield`), `for await` loops and async generators (`__forAwait`, `__asyncGenerator`, and `yield*` through `__yieldStar`), and `super` inside an async method or arrow (read and written through accessors made where the `super` is valid). `es5` is the lowest target.
  **es5 and the engines without es2015** (`--target=es5`, `ie11`, `chrome44`): arrow functions (`this` and `arguments` are kept in `_$this` and `_$args`), classes (constructor functions with `__extends`, `super(...)` through `Reflect.construct` where there is one, `super.x`, accessors, static members, fields and static blocks), `let` and `const` (as `var`; a name that two blocks of a function share is renamed, and a loop whose body has a function that captures a binding of the loop gets the body as a function called in each turn), template literals and tagged templates, destructuring and default and rest parameters in every position, spread in arrays, calls and `new`, `for of` (arrays, strings, iterables, array-likes; the iterator is not closed on `break`), shorthand properties, methods and computed keys, binary and octal literals, `\u{...}` escapes, and the helpers and wrappers of the output itself, all written in es5. generators, async functions, async generators and `for await` (a state machine, `__generator`, run by `__async` and `__asyncGenerator`; `yield` and `await` may be in most expressions and statements), private class members (`WeakMap`s, as for es2022), `new.target`, and `for of` that closes its iterator when left early are rewritten too. Stopped with a message that names it: decorators, a `yield` in a default value of a pattern, next to a spread in a call, or in an object with computed keys, a class declared inside a generator, a generator or async function in a loop whose body has a function that captures a binding of the loop, a block-level function used before its declaration (es5 does not hoist it in a block), and `for await` or `yield*` forwarding a `throw` or `return` into the iterable. Engines that have generators but not async functions (Chrome 40 to 54) get the older rewrite, which writes `function*`; library objects (`Promise`, `Symbol`, `WeakMap`) are used as the program does. The ES5 output is checked as es5 by `acorn` (CommonJS and IIFE forms; an ES module cannot be es5). Anything the target cannot have and this
  cannot rewrite stops the build with a message that names it and the target, never passes through: BigInt literals can never be rewritten, and top-level await is rewritten only when the program is one file with nothing exported (an app: the whole program becomes the body of an async function, or of a generator run by `__async` below es2017, with the imports left outside), otherwise it stops the build. Not rewritten either: decorators together with
  class fields, `super` in a private method or a static initializer, a tagged template on a private member, or a `__proto__`
  property after a spread. Regular expression syntax and library functions are not looked at. Checked by running programs as written and rewritten for every target in plain, minified,
  CommonJS and IIFE form, and by parsing each result as the language of its target (`tools/run-target.mjs`).
  **Browserslist**: with no `--target`, the queries of the project are read, from the `BROWSERSLIST` variable, a `.browserslistrc` or `browserslist` file
  (`[production]` sections; `BROWSERSLIST_ENV` or `NODE_ENV` pick one), or the `browserslist` key of `package.json`, looked for from the entry's folder up, and
  `--browserslist='chrome >= 80, ie 11'` gives them on the command line. Only queries that name engines and versions are understood (`ie 11`, `chrome >= 80`,
  `safari 13.1-14`, `not ie <= 11`; the lowest version of each engine counts). `defaults`, `> 0.5%`, `last 2 versions` and the other queries that need usage
  or release data, which this program does not ship, stop `--browserslist` with a message and, when read from the project, give a warning and leave the output not rewritten.
  `--target` wins over browserslist.
  **CSS for older browsers**: a target that names browsers also rewrites what one of them cannot read in a style sheet. Nested rules are written out. `:is()` and `:not()` with a list become
  several rules, `(width >= 600px)` is `(min-width: 600px)`, and `inset`, the logical properties, `overflow` and `display` with two values become the properties they stand for. Colors such as
  `oklch()`, `lab()`, `color-mix()` and `#ff000080` become ones the browsers know, with the wide color kept in a second declaration where it is one. Prefixes (`-webkit-`, `-moz-`, `-ms-`) are added. `var()`
  inside a color, `light-dark()` and colors made from another one stay as they are. A Vite configuration sets the browsers with `build.target` and `build.cssTarget`; without them they are Vite's own default,
  for style sheets only. `--target` comes before the configuration, and that before browserslist.
  **Shorter CSS**: with `--minify`, a target that names browsers (not a year, not only Node) lets the style sheet use shorthands that only newer browsers have, when every browser of the target has them: `inset` (Chrome 87, Firefox 66, Safari 14.1), `margin-inline`, `padding-block` and the other logical ones (the same), `gap` for `row-gap` and `column-gap` (Chrome 84, Firefox 63, Safari 14.1) and `overflow` with two values (Chrome 68, Firefox 61, Safari 13.1). With no browsers named they are not made. The versions are from the MDN compatibility data.
- `--dts` (and `--dts-dir=DIR`, for a folder other than the output's): declaration files for the entries, written with the project's own
  `typescript` package (run by Node; it is an error if it is not installed). With TypeScript 7, the native compiler, its command line writes them, and `--dts-bundle` merges them with a reader of declaration files of our own (version 7 has no JavaScript API to read them with; the files differ from version 5's only in quote style, the order of the export list and a `declare` on JavaScript entries). Module federation's types are written the same way. They are what `tsc --declaration --emitDeclarationOnly`
  writes: one `.d.ts` for each source file the entries reach, laid out from the folder the sources share (so `src/index.ts` becomes
  `dist/index.d.ts` beside `dist/index.js`). With `--dts-bundle` (`dtsBundle: true`) each entry gets one file instead, named after it, with
  everything it reaches by relative imports merged in: two files' declarations with the same name are told apart (`Item`, `Item$1`), the
  imports and exports between the files are gone, what comes from a package stays an import or re-export, `declare global` and module
  augmentations are kept, a default export stays one, and the entry's exports are listed at the end. (Checked against a library with
  those cases and against the declarations of six packages, `rxjs` and `@rspack/core` among them, by compiling consumers.) A JavaScript entry gets its JSDoc types. Type errors are listed and do
  not stop the files being written. In the JS API: `dts: true`, `dtsDir`. Checked by type-checking a consumer against the result
  (`tools/run-dts.mjs`).
- Vite's import forms: `./a.wasm?init` (a function that instantiates the module and resolves to the instance, reading the copied file with
  Node's `fs` in Node and with `fetch` in a browser; a plain `./a.wasm` is the file's address, and ES module integration of
  WebAssembly (`import { add } from './a.wasm'`) is not supported), `./x.svg?raw` (text), `?url` (the copied file's address), `?inline` (a data URL; of a style sheet, its finished text), any other
  query stays on the module name for plugins (`?react`); `import.meta.glob("./dir/*.js", { eager, import, query, base })`
  (literal arguments; `*`, `**`, `?`, `[a-z]`, `{a,b}`, `!` to leave files out; a file added to a listed directory
  starts a new build when watching); workers: `new Worker(new URL("./w.js", import.meta.url))` (the name may also be a path from the root of the
  project or one that a plugin resolves), `./w.js?worker`,
  `?sharedworker`, `?worker&inline` and `?worker&url`. A worker script is built on its own as an ES module (shared
  code is repeated in it) and copied beside the output; workers need an ES module environment.
- Library mode. `--format esm,cjs` writes both in one build (`.mjs` and `.cjs`; with several entries the ES modules share chunks and each
  CommonJS file stands alone), and an entry whose only export is `default` is `module.exports` itself in the CommonJS file (`--exports auto`,
  the default for a list of formats; `--exports named` always writes an `exports` object). The CommonJS files say their names the way Node
  reads them, so `import { name } from "./x.cjs"` works. `--preserve-modules` (with `--preserve-modules-root DIR`, default the folder the
  sources share) writes a file for each module in the folders the sources are in, with every module keeping all its exports; what is bundled
  from `node_modules` goes under `_deps/`. With `--css-imports` each file imports the style sheet of its module, with `--module-names short` a component is `Counter.js` and not `Counter.vue.js`, and `--jsx preserve` keeps JSX as it is written. In CommonJS files the other files of the build are read when a name is used, so files that import one
  another in a circle work. `--write-exports[=FILE]` sets `main`, `module`, `types` and the `exports` map (a subpath for each entry, `.` for
  `index`, with `types`, `import` and `require` conditions) in the `package.json`, keeping its other fields. A file that does not exist is made from the project's `package.json`, which is left as it is. The file need not be the project's own `package.json`: a build that must not change its own inputs (a task runner hashes `package.json`) names a copy in the output folder, for example `rkp bundle src/index.ts --outdir dist --format esm,cjs
  --write-exports=dist/package.json`; the paths in the exports are then relative to that file. The exports name the files after their
  entries, so one entry in one format needs `--entry-names=[name]` (or `--splitting`), else the file is `bundle.js` and the build says so. Checked on a fixture library
  (`tools/run-library.mjs`) and on 38 corpus libraries built in both ways and compared, subpath by subpath and format by format, with the
  release their authors publish (`tools/run-corpus.mjs`, the `library` block of `corpus/projects.json`).
- Links imports across modules (re-exports, `export *`, namespaces, cycles) and reports a
  missing or ambiguous name as an error before anything runs.
- Loaders (`--loader .ext=NAME`): `text`, `base64`, `dataurl`, `binary`, `file` (copied to the output as
  `[name]-[hash].[ext]`; `[ext]` has no dot, and the extension is added when the name has no `[ext]`; see `--asset-names` and `--public-path`), `empty`, `css`, `local-css`. By default
  `.txt .md .html` are text, images, fonts, media, `.pdf` and `.wasm` are files, `.css` is a style sheet and
  `.module.css` has local class names (exported as a default object and as named exports; `composes` within a
  file or `from "./other.module.css"`). In a style sheet `url(/fonts/a.woff2)` is a file of the project (its folder, then `public/`), and stays as written when it is nowhere. A sheet's `@import`s are inlined in order (`@import "x" screen` wraps what
  x holds), `url()` points at the copied files, and each chunk's sheets go to a `.css` file next to its `.js`
  (with `--sourcemap`, a `.css.map` too); `--minify` also shrinks the CSS. A copied file nothing uses is not written.
  Sass, Less and Stylus files (`.scss .sass .less .styl`) are compiled when the project has the compiler installed (`sass` or
  `sass-embedded`, `less`, `stylus`), with no config file; `@use`/`@import` find relative files, packages in `node_modules` and the
  config's aliases, and a `.module.scss` (or `.less`, `.sass`, `.styl`) has local class names like `.module.css`. A PostCSS
  configuration (`postcss.config.*`, `.postcssrc*`, a `postcss` field in `package.json`, or `css.postcss` in the config) runs over
  every style sheet after the compiler, when `postcss` is installed in the project or next to Vite or the plugins; `css.preprocessorOptions`
  (`additionalData`, include paths) are honored. With `--no-config` none of this runs. Style sheet details: `@import` conditions
  (`layer()`, `supports()`, media) nest as `@layer`, `@supports`, `@media` and pass on to what the sheet imports; `@charset` goes first;
  `url()` keeps its `#fragment` and `?query` (`font.eot?#iefix`, `icons.svg#home`), may be written with CSS escapes or a leading `~`,
  and a string in `image-set()` is a file; in `.module.css`, `@value` (also `from`), `:export` and `composes` are supported.
