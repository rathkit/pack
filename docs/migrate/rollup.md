# From Rollup

Rollup's own plugins for the usual work are what `rkp` does itself: `@rollup/plugin-node-resolve` (it resolves like Node, with
`exports` maps and conditions), `@rollup/plugin-commonjs` (CommonJS is read), `@rollup/plugin-replace` (`--define`), `@rollup/plugin-terser`
(`--minify`), `@rollup/plugin-json`, `@rollup/plugin-alias` (`--alias`) and `@rollup/plugin-typescript` (TypeScript is read). Your own plugins, and the
ones for what `rkp` does not do, stay: Rollup plugin hooks (`resolveId`, `load`, `transform`, `renderChunk`, `generateBundle`, `emitFile`
and the rest of the list in [plugins.md](../plugins.md)) run from `rathkit.config.mjs`.

Before (`rollup.config.mjs`; Rollup 4.67.5 with the four plugins named; `rollup -c`):

```js
import path from 'node:path';
import { nodeResolve } from '@rollup/plugin-node-resolve';
import commonjs from '@rollup/plugin-commonjs';
import replace from '@rollup/plugin-replace';
import terser from '@rollup/plugin-terser';

const text = { name: 'text', transform: (code, id) => (id.endsWith('.txt') ? `export default ${JSON.stringify(code)};` : null) };
const at = { name: 'at', resolveId: (source) => (source.startsWith('@/') ? path.resolve('src', source.slice(2)) : null) };

export default {
  input: 'src/main.js',
  output: { file: 'dist/main.js', format: 'es', sourcemap: true },
  plugins: [
    at,
    text,
    nodeResolve(),
    commonjs(),
    replace({ preventAssignment: true, values: { __APP_VERSION__: '"1.2.3"', 'process.env.NODE_ENV': '"production"' } }),
    terser(),
  ],
};
```

After (`rkp` 0.3.0-beta.0). The config keeps the two plugins of the project's own (`rathkit.config.mjs` is found by name):

```js
import path from 'node:path';

// Only what rkp does not do itself: node-resolve, commonjs, replace and terser are built in.
const text = { name: 'text', transform: (code, id) => (id.endsWith('.txt') ? `export default ${JSON.stringify(code)};` : null) };
const at = { name: 'at', resolveId: (source) => (source.startsWith('@/') ? path.resolve('src', source.slice(2)) : null) };

export default { plugins: [at, text] };
```

and the options of Rollup's `output` and of the replaced values go on the command line:

```
rkp bundle src/main.js --outfile dist/main.js --define:__APP_VERSION__='"1.2.3"' --platform=browser --minify --sourcemap
```

Both programs print `hello world 42 aliased from a text file 1.2.3 production`. (The `rkp` file was 361 bytes and the Rollup and terser file 267
on this small program: not a benchmark, and not claimed to be smaller.)

## In code

A program that calls `rollup(options)` or `rolldown(options)` can call `rkp('rollup', options)` or `rkp('rolldown', options)` of `@rathkit/pack`. Everything else
in the program stays:

```js
import { rkp } from '@rathkit/pack';

const bundle = await rkp('rollup', { input: 'src/main.js', plugins: [own()] });
await bundle.write({ dir: 'dist', format: 'es' });
await bundle.write({ file: 'dist/main.cjs', format: 'cjs' });
await bundle.close();
```

| Rollup, Rolldown | With Pack |
| --- | --- |
| `rollup(options)` | `rkp('rollup', options)` |
| `watch(options)` of Rollup | `rkp.watch('rollup', options)` |
| `rolldown(options)` | `rkp('rolldown', options)` |
| `build(options)` of Rolldown | `rkp.build('rolldown', options)` |
| `watch(options)` of Rolldown | `rkp.watch('rolldown', options)` |

The hooks of your plugins run in the order that the tool has. With Rollup the modules are read once, and each output is made from that. Rolldown reads them for
each output. As with Rollup, a package that no plugin finds stays outside, with a warning.

What is different:

- `format: 'system'` stops with an error. `interop` as a function, `extend`, `noConflict`, `sanitizeFileName`, `context`, `moduleContext`, `shimMissingExports`, `inject` and the
  `sourcemap…` options other than `sourcemap` and `sourcemapExcludeSources` have no effect, and a warning says so.
- The `augmentChunkHash` hook is not called, and the code of a single module in `chunk.modules` is `null`.
- `intro` and `outro` of an `iife`, `umd` or `amd` file are written outside the function.
- `bundle.cache` is for another `rkp('rollup', …)` in the same process. It cannot be written to a file.
- JSON, TypeScript and CommonJS files are read without a plugin. With a plugin for them, the plugin does it, except for `@rollup/plugin-commonjs`, which is left out.
- Errors have the codes of the tool. The text of a syntax error is Pack's.

Of Rolldown's own parts:

- `meta.ast` and `meta.magicString` in a hook are made by the Rolldown that your project has, when the plugin asks for them.
- `process.env.NODE_ENV` has the value that Rolldown gives it: `"development"`, or `"production"` with `minify`, unless the platform is `node` or `neutral`.
- `transform.plugins` (styled-components), `experimental.chunkImportMap` and plugins that are compiled into Rolldown and have no hooks to call
  (`bundleAnalyzerPlugin`) have no effect, and a warning says so. `replacePlugin` works.

## The command

`rkp exec` runs the command of either tool with its builds made by Pack. It reads the same configuration file and takes the same arguments:

```sh
rkp exec rollup -c
rkp exec rollup -c --watch
rkp exec rolldown -c
```

The report at the end is the tool's own. `rkp bundle --config rollup.config.js` builds without the tool's command.

## Options

| Rollup | `rkp` |
| --- | --- |
| `input` | the entries after `bundle` (several are fine) |
| `output.file`, `output.dir` | `--outfile FILE`, `--outdir DIR` |
| `output.format` `es`, `cjs`, `iife`, `umd`, `amd` | `--format esm`, `cjs`, `iife`, `umd`, `amd`; a list (`--format esm,cjs`) writes both |
| `output.format` `system` | not done: an error |
| `output.globals` | `--global SPEC=NAME` |
| `output.name` | `--global-name NAME` |
| `output.sourcemap` | `--sourcemap`, `--sourcemap=inline` |
| `output.entryFileNames`, `chunkFileNames`, `assetFileNames` | `--entry-names`, `--chunk-names`, `--asset-names` (`[name]`, `[hash]`, `[ext]`) |
| `output.banner`, `footer`, `intro`, `outro` | `--banner:js=`, `--footer:js=`; the hooks of a plugin |
| `output.preserveModules`, `preserveModulesRoot` | `--preserve-modules`, `--preserve-modules-root DIR` |
| `output.exports` | `--exports auto\|named` |
| `external` | `--external:NAME` (a name covers what is inside the package; one `*` is allowed) |
| `treeshake: false` | `--no-treeshake` |
| `watch` / `rollup -w` | `--watch` |
| `output.manualChunks` | no flag; the one of a configuration file is used |

## License comments

`rkp` leaves license comments (`/*! ... */`, `//!`, `@license`, `@preserve`) out by default. Rollup with its usual minifier keeps them. Many licenses ask
for their notice to go with copies of the code, so for a build you give to others add `--legal-comments=eof` (after the code) or
`--legal-comments=linked` (in `NAME.LEGAL.txt`), or ship the licenses another way.

## What is different

- **`umd`.** An external module without a `--global` is read from a global with its name, each character that a name cannot have as `_`: `react-dom` is
  `react_dom`, as Rolldown guesses it. Rollup guesses `reactDom`.
- **`@rollup/plugin-commonjs` in the config.** It is left out, since Pack reads CommonJS itself: you can take it out of the config too. A default import of a
  compiled package (`__esModule`) is its `default`, as with the plugin. `@rollup/plugin-node-resolve`, `-terser` and `-replace` load and run, but
  are redundant (replace with `--define` to avoid one more dependency).
- **Library mode.** `--format esm,cjs`, `--write-exports` (sets `main`, `module`, `types` and the `exports` map in `package.json`) and
  `--dts` for declaration files replace the usual `rollup-plugin-dts` and a hand-written `exports` map.

`rkp migrate` reads a config for the plain strings in its text. When the input or the output is not one (a list built by a function, a path built with `path.join`), it runs the config in Node's permission model (reads only: no file writes, no child processes; `--no-run` turns that off) and prints one command for each output of the list, as `build:rkp`, `build:rkp-2`, and so on. A `umd` output becomes `--format=iife --global-name=NAME`, and the note says so.

A config that is a function of other values (`module.exports = (config) => ...`) is read through the scripts beside it that call it: each call with a plain `input` and `fileName` gives a command, and a call whose names are made in a loop does not. A project with no config that builds from package.json (`source`, `main`, `module`, `exports`, as microbundle does, in the package and in the packages of a workspace) gets one command for each file those fields name; `unpkg` and other umd files get a note.
