# From tsdown, tsup, unbuild or bunchee

These tools build a library with Rolldown, esbuild or Rollup. With Pack you keep the tool and its configuration, and Pack does the building.

## The command

```sh
rkp exec tsdown   # in place of: tsdown
rkp exec tsup
rkp exec unbuild
rkp exec bunchee
```

## In a program

Put `rkp('tsdown', …)` where the tool's function was. The arguments are the same.

```js
import { rkp } from '@rathkit/pack';

await rkp('tsdown', { entry: ['src/index.ts'], format: ['esm', 'cjs'], dts: true });
await rkp('tsup', { entry: ['src/index.ts'], format: ['esm', 'cjs'], dts: true });
await rkp('unbuild', '.', false, { entries: ['src/index'], declaration: true });
await rkp('bunchee', './src/index.ts', { format: 'esm', dts: true });
```

| Before | After |
| --- | --- |
| `build(options)` of tsdown | `rkp('tsdown', options)` |
| `build(options)` of tsup | `rkp('tsup', options)` |
| `build(folder, stub, config)` of unbuild | `rkp('unbuild', folder, stub, config)` |
| `bundle(file, options)` of bunchee | `rkp('bunchee', file, options)` |

The tool stays installed: its plugins, hooks, report and `exports` of `package.json` are its own work.

## What is different

- Declaration files (`.d.ts`) are made by the tool, with TypeScript and its own bundler. Only the scripts are Pack's.
- tsdown with `watch` and declaration files at once builds with Rolldown.
- The part of a file name that stands for its contents is another one.

## Without the tool

`rkp` builds a library by itself as well:

```sh
rkp bundle src/index.ts --format esm,cjs --outdir dist --dts
```
