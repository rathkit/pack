# From Terser, UglifyJS, swc, oxc-minify, csso, Lightning CSS and `ts.transpileModule`

These tools take a text and give one back. In a program, change the call and keep the arguments:

```js
import { rkp } from '@rathkit/pack';

await terser.minify(code, options);           // before
await rkp.minify('terser', code, options);    // after

ts.transpileModule(code, options);                     // before
rkp.transpileModule('typescript', code, options);      // after
```

| Tool | Functions |
| --- | --- |
| `terser` | `minify`, `minify_sync` |
| `uglify-js` | `minify` |
| `swc` | `transform`, `transformSync`, `transformFile`, `transformFileSync`, `minify`, `minifySync`, `bundle` (also as `rkp('swc', options)`) |
| `typescript` | `transpileModule` |
| `oxc-minify` | `minify`, `minifySync` |
| `csso` | `minify` |
| `lightningcss` | `transform`, `transformStyleAttribute`, `bundle`, `bundleAsync`, `browserslistToTargets` |

The options and the answer are those of the tool, and so are their types when it is installed. Node.js 22.15 or later is needed.
`tools/run-in-code.mjs` runs the same programs with each tool and with Pack and compares what the code does.

## What is different

- The text is not the same as the tool's. It does the same when it runs.
- Names at the top of a script are only shortened where the tool does it: with `toplevel` or `module` for Terser.
- Options that say how the work is done, such as `compress.passes`, are accepted and change nothing.
- An option that is not carried out is named once in a warning (code `RATHKIT_OPTION`). One that would change what the code does is an error instead: `plugins` and
  `jsc.paths` of swc, and `transformers` of TypeScript.
- Each call starts the program, which takes a few milliseconds. For many small texts the functions that return a promise can run side by side.

**Terser and UglifyJS.** `mangle.properties` is not carried out (a warning). `nameCache` keeps the names at the top as they are. `format.beautify` leaves the spaces of the source in place and is not a
pretty printer.

**swc.** `.swcrc` is read. The module type `systemjs` is an error. `bundle` reads `spack.config.js` and writes ES modules, as swc does.

**TypeScript.** `transpileModule` finds no type errors, and neither does TypeScript's. When the text does not parse, TypeScript gives back a guess; Pack gives the message in
`diagnostics` with `reportDiagnostics`, and throws it without. The module kind `System` is an error.

**csso.** `usage` is not carried out.

**Lightning CSS.** What `targets` lead to is in [what a target does to style sheets](../building.md). Class names and placeholders have the form that Lightning CSS gives them, with another hash.
`visitor` and `customAtRules` work on its syntax tree and are an error. `include`, `exclude`, `unusedSymbols`, `drafts.customMedia`, `nonStandard.deepSelectorCombinator` and the `dashedIdents`,
`pure`, `grid`, `container` and `customIdents` of `cssModules` are not carried out (a warning). A declaration without a colon, a rule without a selector and a stray bracket are an error, or a
warning with `errorRecovery`. The values of properties are not checked.

## Pack's own functions

```js
const { code, map, warnings } = await rkp.transform({ code: source, file: 'a.ts', target: 'es2020', sourcemap: true });
const small = await rkp.minify({ code: source, file: 'a.mjs' });
```

They take the options of `build` that say something about one text: `format`, `target`, `minify`, `define`, `jsx`, `banner` and others. `transformSync` and `minifySync` wait for
the answer. `file` says what the text is written in, `a.css` too. A text that does not parse is a `BuildError`.

`minify` shortens the names at the top of a file that ends with `.mjs`, or with `format: 'esm'`. In any other script a page may use them, so they stay. `topLevel` says it either way.
