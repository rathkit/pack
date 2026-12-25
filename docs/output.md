# Output: tree shaking, formats, minifying and source maps

Part of the [Rathkit Pack](../README.md) documentation.

- Tree-shakes at statement level, honoring `"sideEffects": false`.
- `--define KEY=VALUE` (also `--define:KEY=VALUE`) replaces a global name, a chain such as
  `process.env.NODE_ENV`, or `import.meta.env.X` with a constant, another name or an expression.
  Branches that follow (`if`, `?:`, `&&`, `||`, `??` on constants) are left out, with the modules only
  they `require()` or `import()`: React DOM's server renderer goes from 600 KB to 234 KB minified
  with `--define process.env.NODE_ENV='"production"'`. Assignments to a defined expression and
  `const { NODE_ENV } = process.env` are left alone, as in other bundlers. Imports used only in a
  dead branch are dropped with it. Without `--minify` the condition goes too: `NODE_ENV === "production" ? a : b` is written as `a`.
- Emits one ES module with all modules' top-level code in a single scope (scope hoisting).
  Names are deconflicted; ES modules loaded by `import()` or `require()` start lazily;
  CommonJS modules run on first use.
- Output formats: `--format esm|cjs|iife` (`--global-name`, and `--global SPEC=Name` for
  externals in an IIFE), and `--splitting --outdir DIR` for ES modules, which splits shared
  code and `import()` targets into their own chunks.
- TypeScript is erased by editing the original text: types, `as`, `satisfies`, `!`,
  overloads, `abstract`, `declare`, `import type`. Enums, namespaces, parameter properties,
  `import x = require()` and `export =` become JavaScript. Decorators work in both kinds:
  standard (TC39) decorators and `accessor` members by default, and TypeScript's legacy
  decorators with `emitDecoratorMetadata` when `experimentalDecorators` is on, so NestJS-style
  dependency injection runs. A member of an enum whose value is a constant (`Color.Red`,
  `Color["Red"]`, also through imports and re-exports) is written as that value, and an enum
  nothing else reads is dropped. As TypeScript requires, members are taken to be read-only.
- `--minify` removes whitespace and comments, gives local bindings short names, scope by
  scope and most-used first, and writes the program shorter (`--minify-whitespace`,
  `--minify-identifiers` and `--minify-syntax` do one each; the last always writes compactly).
  The syntax part: `!0`/`!1`/`void 0` for `true`/`false`/`undefined`, the shortest spelling of
  numbers (`1e3`, `.5`), `a.b` for `a["b"]` and unquoted keys, `new X` for `new X()`, no braces
  around a single statement (never where an `else` would move), joined `var`/`let`/`const`,
  `() => x` for `() => { return x; }`, `return` for `return undefined`, and only the branch
  that runs of `if (true)`/`true ? a : b` (kept when the dropped code declares a `var`).
  A big bundle is cut between top-level statements and the pieces are parsed, renamed and
  written on all cores (only the top-level names are chosen for the bundle as a whole); the
  text is the same as one pass writes, except that declarations are not joined across a cut.
  A bundle that is one huge module is one piece. `RATHKIT_FRAGMENTS=off` turns the cutting off.
  What the minifier made of a chunk is kept between runs (a one-shot build; not `--watch` or the dev server), so the same chunk
  is not minified twice: a warm minified build is 26% faster on TypeScript's 9 MB, 32% on React, 9% to 16% on the other six workloads measured (three.js, lodash, rxjs, d3, zod, date-fns), with the same bytes as a cold build; the first build, which fills the cache, takes 0% to 13% longer. An entry holds the chunk's text, the settings and the
  program that made it next to the answer, and a hit needs all of them to match, so the output is byte for byte what a cold build writes; a
  file that is missing, cut short, damaged or from another version is ignored and written again. The folder is `RATHKIT_CACHE_DIR`,
  else `$XDG_CACHE_HOME/rathkit/minify` or `~/.cache/rathkit/minify` (`%LOCALAPPDATA%\rathkit\minify` on Windows), kept under 512 MB
  (oldest entries go first); it is on unless `RATHKIT_CACHE=off` is set (it writes outside the project, in your cache folder), and deleting the folder is always safe.
  Exported names, imported names, properties and globals never change, nor do bindings that
  a direct `eval` can see. `--keep-names` leaves functions, classes and variables that name an
  anonymous function alone, so their `.name` stays. It is on by itself when decorators are
  enabled (frameworks like Nest read class names at run time; `--no-keep-names` overrides).
- `--sourcemap` writes a version 3 source map beside each output file (`--sourcemap=inline` puts
  it in the file, `=external` leaves out the comment that points to it). It maps through
  TypeScript erasure, lowering, scope hoisting and `--minify`, back to the original files
  (TypeScript stays TypeScript), records the original name of every renamed identifier, and
  counts columns in UTF-16 units like engines do. A file that ships its own map (a trailing
  `sourceMappingURL` comment, inline or beside it) is traced on to what it was built from, and
  sources under `node_modules` are listed in `x_google_ignoreList`. The original text is embedded unless
  `--no-sources-content`. `node --enable-source-maps` and browser tools show original frames.
- JSX compiles to the automatic runtime (`react/jsx-runtime`) or the classic factory.
