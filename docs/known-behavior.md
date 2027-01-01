# Known behavior worth knowing

Part of the [Rathkit Pack](../README.md) documentation.

- **License comments are left out of the output by default.** Many licenses, MIT among them, ask for their notice to go with every
  copy of the code. If you give what you build to others, keep the notices: `--legal-comments=eof` (after the code) or
  `--legal-comments=linked` (in `NAME.LEGAL.txt`, named at the end of the file), or `legalComments` in the JavaScript API; or ship
  the licenses of your dependencies another way. esbuild, Rollup and webpack keep them by default. In output that is not minified,
  such a comment inside code that is copied stays.
- Renaming a top-level function changes its `.name` (class names are preserved).
- A module with a direct `eval` keeps all its declarations and imports, and gets its names first when modules declare the same one.
  Modules are still merged into one scope, so the code `eval` runs does not find an import under another name than the module that
  declares it uses (`import { a as b }`, a default or namespace import), and two such modules that declare one name cannot both keep it.
- A CommonJS module's namespace lists its enumerable keys at run time; Node derives names
  statically.
- The names a CommonJS module gives through `export * from "./file.cjs"` are found when the program runs, for `import * as ns`. For the
  exports of an ES module file (an entry, a chunk loaded with `import()`) they are read from the source, as Node does, so a name computed
  at run time is not among them. When one module has an `export *` of both a CommonJS module and a module outside the bundle, a name imported
  from it that is not known is looked up in the CommonJS module.
- A file is an ES module if it needs module syntax to parse, is `.mjs`, or lives in a
  `"type": "module"` package. CommonJS code ends up strict, because the output is an ES
  module.
- With a single output file, `import()` of a bundled module runs it on first use but does
  not load it from the network.
- A CommonJS entry written as `--format cjs` (or an IIFE with a global name) is its own `module.exports`, not an
  object with a `default`. A package with `"type": "commonjs"` may still use `import` in its `.js` files, as in
  other bundlers.
- `this.parse` shows a string with an unpaired surrogate (`"\ud800"`) as U+FFFD, because strings here are UTF-8.
- Emitted chunk files are written flat (no folders), and need `--format esm`.
- `new URL("./file.png", import.meta.url)` copies the file and points the string at the copy (a script there stays as written; text, JSON, HTML and CSS files are copied as they are). The name may lack
  the `./` (`new URL("x.wasm", import.meta.url)`) when there is such a file beside the module, and may be a template (`` `./img/${name}.png` ``):
  every file it can name is copied. One that no file fits, and any in a server build, stays as written.
  With `--format iife` `import.meta.url` is the address of the script, or of the page when the script is written in it.
- `require.resolve("literal")` becomes the resolved path; `require(variable)` falls back to a
  `createRequire` rooted at the module's original location when `--original-paths` is set,
  and at the bundle otherwise.

The oracles that need outside packages (`acorn`, `typescript`, a project with a `node_modules`) are run by passing their
location (`ACORN_DIR`, `TS_MODULE`, a project path argument); without them `cargo test` skips those comparisons and says so.
The numbers above were measured on the development machine against its own `node_modules`.
