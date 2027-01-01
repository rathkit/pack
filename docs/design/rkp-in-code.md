# Design: `rkp(tool, …)`, Pack in place of another tool in code

Status: **approved** by the owner on 2026-12-31. Nothing here is released. It changes what [#53](https://github.com/rathkit/pack/issues/53) builds and
gives [#459](https://github.com/rathkit/pack/issues/459), [#461](https://github.com/rathkit/pack/issues/461), #54 to #58, #106 and #107 one shape.

## Why

Pack is to replace every comparable tool, on the command line and in code. Someone with a program that calls webpack, Vite or esbuild should be
able to put Pack in its place first, see that it works, and move to Pack's own options later, when it suits them.

```js
import { rkp } from '@rathkit/pack';

webpack(options);            // before
rkp('webpack', options);     // Pack, with webpack's options: the stage in between
rkp({ entries: 'src/main.ts', outdir: 'dist' }); // Pack's own options: done
```

A search for the names of the tools shows what is still to be moved.

## The rule

**Keep the call as it is, change the name of the function, and put the name of the tool first.** What follows the name is what the tool's own function
takes, in the same order. Everything around the call stays: the options, the plugins, and the code that uses the result.

```js
webpack(options, callback);           rkp('webpack', options, callback);
build(folder, stub, options);         rkp('unbuild', folder, stub, options);
ncc(file, options);                   rkp('ncc', file, options);
```

- **The first argument decides.** A string is the name of a tool, and an object is Pack's own options. Pack's own functions never take a string first, so
  the two cannot be mistaken for each other.
- The names are a fixed list. TypeScript checks the name and then the arguments after it, and so does the program: an unknown name is a `TypeError`
  that lists the known ones.
- **Pack never guesses the tool.** `{ mode: 'production' }` is right for both Vite and webpack, and they return different things. If options without a
  name look like another tool's, the error says what to write: "`entryPoints` is an option of esbuild: `rkp('esbuild', options)`".
- The result is what the tool returns: a compiler, a promise, or a plain value where the tool has no promise.
- Plugins come from where they came from: `new webpack.DefinePlugin(…)` stays as it is.

## The functions

`rkp(tool, …)` is the tool's main build function. **Every other function keeps its own name**, with `rkp.` before it and the tool first:

```js
createServer(options);                rkp.createServer('vite', options);
formatMessages(messages, options);    rkp.formatMessages('esbuild', messages, options);
```

| Tool | Main function | The others |
| --- | --- | --- |
| `webpack`, `rspack` | `webpack()`, `rspack()` | |
| `vite` | `build()` | `createServer`, `createBuilder`, `preview` |
| `rollup` | `rollup()` | `watch` |
| `rolldown` | `rolldown()` | `build`, `watch` |
| `esbuild` | `build()` | `context`, `transform`, `formatMessages`, `analyzeMetafile`, and `buildSync`, `transformSync`, `formatMessagesSync`, `analyzeMetafileSync` |
| `swc` | `bundle()` | `transform`, `transformFile`, `minify`, and `transformSync`, `transformFileSync`, `minifySync` |
| `typescript` | none | `transpileModule` |
| `farm` | `build()` | `start`, `watch`, `preview` |
| `terser` | none | `minify`, `minify_sync` |
| `uglify-js`, `csso` | none | `minify` (both return a plain value) |
| `oxc-minify` | none | `minify`, `minifySync` (the file name comes before the code) |
| `lightningcss` | none | `transform` (the code is one of the options), `transformStyleAttribute`, `bundle`, `bundleAsync`, `browserslistToTargets` |

The main function has its own name too: `rkp.build('vite', options)` is `rkp('vite', options)`. For Rolldown the two differ, as they do in Rolldown:

- `rkp('rolldown', options)` is `rolldown(options)`. It returns a bundle, and `write()` or `generate()` on it make the output, as often as wanted, with different output options.
- `rkp.build('rolldown', options)` is `build(options)`. It takes the output options along, writes the files at once unless `write: false`, and returns the output.

A function that a tool does not have is a type error with that tool's name: `rkp.context('webpack', options)`.

Helpers that build nothing, such as `defineConfig` and `mergeConfig`, stay with the tool.

Pack's own functions take an object: `rkp(options)` is today's `build(options)`, and `rkp.serve(options)` is today's `serve(options)`. Both old exports
stay. `rkp.transform({ code, … })` and `rkp.minify({ code, … })` are new. Source code is a string too, and would look like a name if it came first.

### Minifiers

A minifier gets code, and nothing about the rest of the program. Pack's minifier has to follow the defaults of each tool, above all which names it may
change: Terser keeps the names at the top of a script unless `toplevel` or `module` is set. Options that say how the work is done (`compress.passes`) are accepted
and change nothing. The output is not the same text as the tool's, and does the same.

Left out: minifiers for HTML (html-minifier-terser, `@minify-html/node`) and clean-css, which takes its options in a constructor.

## The list

| Name | The call today | The result |
| --- | --- | --- |
| `webpack` | `webpack(options, callback?)` | a compiler, or a multi-compiler for a list |
| `rspack` | `rspack(options, callback?)` | the same |
| `vite` | `build(options)` | a promise of the output, or of a watcher |
| `rollup` | `rollup(options)` | a promise of a bundle with `write` and `generate` |
| `rolldown` | `rolldown(options)` | the same. Its `build(options)` is `rkp.build('rolldown', options)` |
| `esbuild` | `build(options)` | a promise of the build result |
| `parcel` | `new Parcel(options)` | an object with `run` and `watch`; `new` goes |
| `bun` | `Bun.build(options)` | a promise of the build output |
| `swc` | `bundle(options)` | a promise of the output for each entry |
| `rsbuild` | `createRsbuild(options)` | a promise of an instance with `build` and the rest |
| `rslib` | `createRslib(options)` | the same |
| `farm` | `build(options)` | a promise |
| `tsup` | `build(options)` | a promise |
| `tsdown` | `build(options)` | a promise of its handle |
| `unbuild` | `build(folder, stub, options)` | a promise |
| `bunchee` | `bundle(file, options)` | a promise |
| `ncc` | `ncc(file, options)` | a promise of `{ code, map, assets }`; with `watch` an object with handlers |

`typescript`, `terser`, `uglify-js`, `oxc-minify`, `csso` and `lightningcss` have no build function, or none that is their main one: they are names for the functions above only.

**A name is added when it works.** The list in a release holds only tools and functions that pass the check below.

Left out:

- Utoopack, Mako, microbundle, Browserify and Metro: smaller, older, or for another purpose.
- Snowpack: its last release was in 2021.
- Task runners, such as Gulp.
- Tools without a function to call, only a command: those are for `rkp exec`.

## Types

The options and results are typed by the tool's own package, which the project has installed already. They fit the installed version, and Pack has no
copy that grows old. Without the package the options of that tool are not checked, and nothing fails.

`index.d.ts` has a table with the arguments of each tool, and one signature that looks the tool up in it: the name comes first and decides the rest. A trial with TypeScript 5.9 and the real types
of webpack, Vite, Rollup, esbuild and unbuild gave these errors, and typed the callback of webpack:

| Mistake | Error |
| --- | --- |
| `rkp('esbuild', { entryPoint: ['x'] })` | 'entryPoint' does not exist in type 'BuildOptions'. Did you mean to write 'entryPoints'? |
| `rkp('webpack', { mode: 'prod' })` | Type '"prod"' is not assignable to type '"production" \| "none" \| "development" \| undefined' |
| `rkp('esbiuld', options)` | '"esbiuld"' is not assignable to parameter of type 'keyof Tools' |
| `rkp('unbuild', '.', 'no')` | 'string' is not assignable to parameter of type 'boolean' |
| `rkp({ entryPoints: ['x'] })` | 'entryPoints' does not exist in type 'PackOptions' |

One signature for each tool was tried too, with the name last. It answers every one of the first three with "No overload matches this call" and a remark about the last tool of the list.

Not solved in the trial: esbuild's result depends on its options, and after `write: false` the type should know that `outputFiles` is there. With the
table it says that it may be missing.

## What Pack does with an option it does not have

- It changes nothing in the output (the look of a progress bar): ignored, and listed in the documentation.
- It would change the output: a warning that names the option, as with configuration files today.

## Scripts in the page

webpack and Rspack write scripts for a plain `<script src>`. Pack writes ES modules, and a page of one's own would need `<script type="module">`. **That
breaks the rule**, so `rkp('webpack', options)` and `rkp('rspack', options)` have to write files that work from a plain tag, unless the options ask for modules. How to
do that with lazy chunks is not looked into yet, and comes first in the plan.

## What stays with other tools

**Type checking.** `rkp.transpileModule('typescript', code, options)` makes JavaScript of TypeScript. It does not find type errors, and neither does
`transpileModule`. `tsc --noEmit` stays until Pack has a type checker (#78).

**The package of the tool.** It gives the types and the plugins, and Pack reads the configuration of Rsbuild and Rslib with it. It can go once the options are Pack's own.
The documentation says for each tool whether a build works without it.

## How each tool is checked

One program for each tool, run twice: with the tool, and with only the call changed. Compared are the files and what they do, the result
and the code that uses it, a build with an error, plugins, and watching where the tool has it. The types are checked with a file of right and wrong calls for each tool.

The documentation has one table: the tool, the call before and after, and what is different.

## Approaches

1. **A name as the first argument: chosen.** One function, one list, and one place for the name, however many arguments the tool takes. The types of the
   rest follow from it. The name marks what is still to be moved.
2. A name as the last argument. It moves with the number of arguments, a callback has to come after it, and optional arguments before it have to be filled in.
3. A function for each tool, `rkp.webpack(options)`. As exact, but a second way to do the same, and the function changes again at the end of the move.
4. Finding out from the options. Nothing to write, but some options fit two tools, and a wrong guess builds the wrong thing.

## Order

All of it is for **0.9.0-beta.0**, which is released when every step is done. Each step is a pull request or more of its own.

1. The function, its types and errors, with `rspack` and `webpack`, and scripts for a plain tag. Much of it exists on two branches that are not merged. (#53, #459)
2. `vite`, `rollup`, `rolldown` and `esbuild`, with all their functions. (#461, #106, #107)
3. `transform`, `transpileModule` and `minify`: `swc`, `typescript`, `terser`, `uglify-js`, `oxc-minify`, `csso`, `lightningcss`.
4. `rsbuild` and `rslib`, whose configurations Pack reads already.
5. `tsup`, `tsdown`, `unbuild` and `bunchee` (#54), and `ncc`.
6. `parcel`, `farm` and `bun`. (#56, #57, #58)

`rkp exec` stays for tools whose code cannot be edited.

## Who decided what

Decided by the owner: one `rkp` function for all tools; an optional, strictly typed name, as the first argument; a finite list, as wide as sensible; the smaller or older tools left out; both
build functions of Rolldown; counterparts for `createBuilder`, `preview`, `formatMessages` and `analyzeMetafile`; `minify`; all of it in 0.9.0-beta.0.

Proposed here: no guessing without a name; the other functions keep their names; one object for Pack's own `transform` and `minify`; which minifiers; Snowpack left out; types from the
tools' packages; a name only when its check passes; plain scripts for webpack and Rspack; the order.
