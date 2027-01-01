# From `Bun.build`

`rkp('bun', options)` takes the place of `Bun.build(options)`. The options and the answer are the same. The program can run in Bun or in Node.

```js
import { rkp } from '@rathkit/pack';

const { success, outputs, logs } = await rkp('bun', {
  entrypoints: ['./src/index.tsx'],
  outdir: './dist',
  splitting: true,
  minify: true,
});
```

Each output is a `Blob` with `path`, `kind`, `loader`, `hash` and `sourcemap`. A build that fails rejects with an `AggregateError`, or answers `success: false` with `throw: false`.

## What works

- Scripts, style sheets and HTML pages as entries; `splitting`, `naming`, `root`, `publicPath`, `sourcemap`, `format`, `target`.
- `define`, `env`, `development`, `drop`, `dropLabels`, `features`, `jsx`, `tsconfig`, `loader`, `conditions`, `external`, `packages`.
- `files` (modules that are not on the disk) and `metafile`.
- Plugins: `onStart`, `onResolve`, `onLoad`, `onEnd`, `onDispose` and `resolve`.

## What is different

- `compile`, `bytecode`, `check` and `reactCompiler` stop the build with an error. `dts` has no effect, and a warning says so: Pack writes declaration files with `rkp({ entries, outdir, dts: true })`.
- A chunk is called `name-HASH.js`, and not `chunk-HASH.js`, when it is the code of one `import()`.
- TOML, YAML and JSON5 files are read by Bun, and so the program has to run in Bun. The same goes for what Bun has in place of Node's modules (`node:path`, `node:crypto`) when the target is a browser.
- Plugins that are compiled (`onBeforeParse`) are not run.

The command `bun build` is a program of its own, and `rkp exec` cannot put Pack in it. Use `rkp bundle`.
