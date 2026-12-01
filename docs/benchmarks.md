# Benchmarks

Measured, with the method below, on one machine. Other machines, other versions and other inputs give other numbers;
run the container recipe in [rathkit/pack-bench](https://github.com/rathkit/pack-bench) to get your own. Nothing here is a claim about inputs that were not measured.

## Method

- **What is timed:** the whole command from start to exit, start-up included (`/usr/bin/time`), after one warm-up run;
  the median of 7 runs is shown. Peak memory is the largest resident size of the process.
- **What is compared:** the same entry, producing one ES module file for Node, with `process.env.NODE_ENV` defined as
  `"production"` in every tool, in three modes: plain, minified, and minified with a source map.
- **Do the outputs work:** each output that can run is run, and what it prints is compared with the first tool's output
  ("same" / "fails" / "DIFFERENT"; a program that prints nothing counts as failed; lodash-es is a library that prints nothing, so
  the names its output exports are compared instead, and an output that exports nothing has failed). esbuild is run with `--platform=node` and is
  given a banner that defines `require`, `__filename` and `__dirname`, so its ES module output can run the CommonJS TypeScript
  compiler and React. Where another bundler "fails" the same way (rolldown, Vite, Rollup and Parcel 2 on the TypeScript compiler,
  Vite on React, Parcel 2 and 3 on lodash-es; Rollup's Solid output differs) or does not finish (Parcel 2 on the 1,500-module app:
  an internal assertion error in all three modes), its figures for that case are not compared.
- **Parcel:** Parcel 2 and Parcel 3 are built from the `targets` in pack-bench's `package.json` (Node, ES module, node_modules
  included). Parcel 2 is run without its disk cache. Parcel 3 is run as its native executable, so its time has no Node
  start-up in it. Without `--optimize` Parcel does not minify and does not scope-hoist, so its plain build is not the same
  kind of build as the others.
- **webpack and Rollup:** webpack runs in production mode with `swc-loader` for TypeScript and its own default minimizer
  (terser). Rollup runs with node-resolve, commonjs, replace (the `NODE_ENV` define), `@rollup/plugin-typescript` and, for
  the minified cases, `@rollup/plugin-terser`, because Rollup has no minifier of its own, so their minified times partly
  measure terser. Neither type-checks (`swc-loader` only strips types; the Rollup plugin runs with `noCheck`), and neither
  does any other tool in the table.
- **Other tools** are used with the options listed in pack-bench's `run.mjs` (for rspack, a config with `builtin:swc-loader` for
  TypeScript; for Vite, library mode), not tuned beyond that. A better configuration of any of them may do better.
- **Workloads (15):** the TypeScript 5.9 compiler (one 9 MB CommonJS file), three.js (a few classes), lodash-es (`export *`),
  React with react-dom/server, an rxjs pipeline, a Preact app (TSX, hooks and context), a Vue 3 app (render functions, so no
  compiler plugin), a Solid app (no JSX, so no compiler plugin), a Svelte 5 app (its components compiled to server code by Svelte's
  own compiler when the container image is built, so the compiler's time is not measured), a monorepo-style TypeScript app (four
  workspace packages linked into `node_modules/@mono` that name their TypeScript source in `exports`, and one app), date-fns, Zod,
  D3, and two generated apps (1,500 JavaScript modules and 500 TypeScript modules, pack-bench's `generate.mjs`). The framework
  apps were written for pack-bench, small programs that use the framework as an application does; they are not open-source
  applications taken from elsewhere, and the Vue, Solid and Svelte ones are server-rendered programs that the tools bundle for
  Node. three.js needs a browser, so it is timed but not run. Pack and Vite are given the `node` export condition for the Solid app (the other
  tools add it for a Node build). Parcel 2 is run with its `packageExports` resolver option on, because without it it cannot
  resolve packages that only have `exports`.
- **Warm rebuild:** each tool is run in its own watch mode on a writable copy of the project, in plain and in minified mode. The
  first build is waited for, then one project file is changed 7 times and the time from writing the file to the output holding
  the change is taken (the output file is polled every 2 ms). The output must then stay unchanged for 50 ms, and the time is that of
  its last change, so a tool that writes its output in pieces is timed to the last piece. The last output is run and compared as in
  the build table, and a time whose output does not do what the others do is marked and not compared. The median is shown. Parcel 3
  minifies in watch mode only when it is given `--optimize`, so the minified rebuild is run with it; its watch builds still use
  development package exports, so some of its watch outputs are a few percent larger than its build's. Each tool uses its default watcher. Pack hears
  of a change through the file events of the kernel on Linux (inotify) and starts the build as soon as the writer has closed the
  file, or after 4 ms without news; where there are no events (macOS, Windows) it polls the files its build read every 80 ms and
  waits 40 ms more for writes to settle, which is up to 120 ms of its figure. Pack keeps the modules of the last build whose files
  did not change, the scan of a module that imports nothing from the bundle, and the pieces a big bundle is minified in, so a warm
  rebuild does the work that the change needs. esbuild scans for changes in rounds, so its times vary more (the minimum and the
  median are in the results file); the others use the operating system's file events. Parcel 2 builds in development mode when it watches and has no minified watch mode.
- **Server start and HMR latency:** for the tools that have a development server (Pack `serve --hmr`, esbuild `--serve`, Vite,
  webpack with webpack-dev-server, rspack `serve`, Parcel 2 and 3 `serve`); rolldown and Rollup have none. No browser is used. A
  page load is imitated by asking for the page, the scripts it names and (for Vite, which does not bundle) every module they
  import, six requests at a time; the server has started when all are answered. HMR latency is from writing a change to a module
  that already accepts its own update to the update notice on the tool's own event channel (a WebSocket, or server-sent events);
  what the page then does with it is not measured, the served code is not run, and the notices differ in kind (the table says which). Pack's notice is the
  update itself: it holds the code of each module that changed, and it is sent as soon as the modules are written, before the build's
  files (the source map is the longest part) are finished. esbuild's `change` notice only says that a rebuild finished; the page then
  fetches the output to get the change, which is not in the figure. So the cells compare an update that a page can apply with a
  signal that it has to ask for. Pack is given the workload's `tsconfig.json` where the build is. The TypeScript compiler is
  not served: it is a library for Node with no page, it needs `fs`, `path`, `os` and other Node modules, and each tool would have to be
  set up to stub them in its own way, so its cells say n/a. Parcel's development copy gets the same `packageExports` resolver option the
  build uses. webpack and rspack leave `node:` imports as empty externals (webpack cannot read them for a browser target, and Svelte's
  server runtime names one), and their `warnings` notice, which they send instead of `ok` when a rebuild has warnings, counts as the
  update, because the development server's client applies the update after either.
- **Build plus type check (a separate table, TypeScript workloads only):** each tool is set up the way it is commonly used: a separate
  `tsc --noEmit` (esbuild, rolldown, Parcel 2 and 3; Vite's starter template runs `tsc -b` before `vite build`), the checker plugin
  of its own bundler (`ts-checker-rspack-plugin` for rspack, `fork-ts-checker-webpack-plugin` for webpack, both with `async: false`,
  their default in a production build, so the build waits for the check), or `@rollup/plugin-typescript` with checking on (its
  default; it reports type errors as warnings). The build is the minified one. Wall time is from the start of the first process to the
  exit of the last; peak memory is the largest sum of the resident sizes of every process of the setup at one moment (sampled every
  10 ms, and never less than the kernel's peak for the largest process), so it counts shared pages once per process and is an upper
  bound. The build-only column uses the same inputs and the project's own tsconfig, so the difference is the cost of the check.
  Rathkit Pack's own checker (`rkp check`, stage 1) is not measured here, so its row has no figure. Each plugin setup was first tried on a deliberate type error to
  confirm that it reports it.
<!-- pack-bench:begin -->
- **Machine:** 11th Gen Intel(R) Core(TM) i7-11850H @ 2.50GHz (8 logical CPUs available to the container, cpuset 2-9), memory limit 12 GB, Linux 6.18.58.1-microsoft-standard-WSL2; WSL2, Docker Desktop 29.9.3, laptop on AC. The machine was not idle: the load average was 1.62, 0.71, 0.56 before the run, so every figure is slower than on a quiet machine and the small gaps are noisy. Node 26.13.0; Rathkit Pack 0.5.0-beta.0 at commit `8d71f3c` (release build, sha256 `251ea2902d26`); esbuild 0.28.2, rolldown 1.3.4, @rspack/core 2.3.4, Vite 8.4.0, webpack 5.113.0 (webpack-cli 7.3.1, swc-loader 0.2.7, @swc/core 1.16.22), Rollup 4.68.9 (node-resolve 16.0.3, commonjs 29.0.3, replace 6.0.3, typescript 12.3.1, terser 1.0.2), Parcel 2 2.16.4, Parcel 3 3.0.0-alpha.4 (an alpha), webpack-dev-server 6.1.0, @rspack/dev-server 2.2.2, TypeScript 5.9.3 (tsc), ts-checker-rspack-plugin 1.9.0, fork-ts-checker-webpack-plugin 9.2.0. Run on 2026-12-01 in the pack-bench container, bench commit `0e16149`, image `cb27f43d2554`; tools started through their own executables; 7 timed runs, outputs on a RAM disk.

Reproduce: in [rathkit/pack-bench](https://github.com/rathkit/pack-bench) at commit `0e16149`, build Pack at commit `8d71f3c` with `container/build-pack.sh`, then run `container/run.sh --pack-bin <that binary> -- --work /work --results /results/20261130T232948Z.json --tools rathkit,esbuild,rolldown,rspack,vite,webpack,rollup,parcel2,parcel3 --rebuild --rebuild-modes plain,minify --dev --typecheck`.

## Time (median ms, lower is better)

Plain:

| | Rathkit Pack | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 174 | 347 | 649 | 233 | 694 | 1240 | 7534 | 2210 | 582 |
| three.js | 40 | 61 | 134 | 123 | 194 | 568 | 2347 | 723 | 89 |
| lodash-es | 18 | 34 | 117 | 121 | 181 | 766 | 3555 | 1074 | 7 |
| React + react-dom/server | 10 | 18 | 104 | 94 | 165 | 404 | 2120 | 599 | 32 |
| rxjs | 11 | 22 | 113 | 103 | 162 | 583 | 2857 | 758 | 20 |
| 1,500-module app | 68 | 490 | 216 | 557 | 294 | 1868 | 5404 | failed | 182 |
| 500-module TypeScript app | 24 | 54 | 144 | 322 | 224 | 972 | 2144 | 1215 | 68 |
| Preact app (TSX) | 5 | 9 | 92 | 95 | 151 | 357 | 1891 | 574 | 12 |
| Vue app (render functions) | 17 | 42 | 148 | 117 | 172 | 610 | 2139 | 689 | 54 |
| Solid app (no JSX) | 8 | 14 | 92 | 98 | 150 | 377 | 1854 | 546 | 19 |
| Svelte app (precompiled) | 9 | 15 | 104 | 109 | 159 | 485 | 2225 | 615 | 20 |
| Monorepo-style TypeScript app | 11 | 21 | 99 | 139 | 166 | 680 | 1979 | 827 | 20 |
| date-fns | 12 | 27 | 105 | 117 | 170 | 490 | 4033 | 808 | 30 |
| Zod | 12 | 19 | 107 | 110 | 169 | 529 | 2287 | 631 | 26 |
| D3 | 14 | 23 | 108 | 104 | 177 | 507 | 2149 | 595 | 26 |

Minified:

| | Rathkit Pack | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 260 | 368 | 848 | 1542 | 936 | 18362 | 26781 | 3637 | 1425 |
| three.js | 45 | 68 | 145 | 273 | 204 | 2540 | 3505 | 865 | 130 |
| lodash-es | 21 | 34 | 121 | 162 | 183 | 1515 | 4069 | 1131 | 8 |
| React + react-dom/server | 16 | 19 | 113 | 168 | 175 | 1466 | 2897 | 774 | 63 |
| rxjs | 13 | 22 | 117 | 155 | 168 | 1473 | 3121 | 814 | 26 |
| 1,500-module app | 71 | 492 | 217 | 758 | 294 | 4081 | 5496 | failed | 172 |
| 500-module TypeScript app | 28 | 57 | 147 | 461 | 223 | 3836 | 2914 | 1252 | 70 |
| Preact app (TSX) | 7 | 9 | 89 | 109 | 154 | 649 | 2096 | 586 | 16 |
| Vue app (render functions) | 21 | 45 | 167 | 338 | 184 | 3238 | 2687 | 893 | 90 |
| Solid app (no JSX) | 11 | 15 | 98 | 124 | 155 | 915 | 1995 | 584 | 30 |
| Svelte app (precompiled) | 11 | 15 | 102 | 129 | 161 | 959 | 2451 | 647 | 21 |
| Monorepo-style TypeScript app | 15 | 21 | 99 | 228 | 166 | 2591 | 2298 | 854 | 24 |
| date-fns | 15 | 27 | 104 | 127 | 166 | 777 | 4535 | 874 | 30 |
| Zod | 15 | 19 | 109 | 143 | 172 | 1248 | 2804 | 680 | 33 |
| D3 | 17 | 25 | 115 | 147 | 176 | 1300 | 2650 | 664 | 46 |

Minified with a source map:

| | Rathkit Pack | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 316 | 533 | 941 | 1784 | 1016 | 19728 | 27930 | 4723 | 1487 |
| three.js | 57 | 86 | 162 | 312 | 216 | 2724 | 3615 | 1060 | 145 |
| lodash-es | 28 | 38 | 125 | 172 | 184 | 1571 | 4096 | 1183 | 7 |
| React + react-dom/server | 22 | 24 | 117 | 181 | 174 | 1559 | 2964 | 879 | 67 |
| rxjs | 15 | 29 | 121 | 165 | 161 | 1526 | 3151 | 851 | 28 |
| 1,500-module app | 87 | 510 | 228 | 771 | 302 | 4292 | 5493 | failed | 178 |
| 500-module TypeScript app | 35 | 60 | 152 | 509 | 224 | 3956 | 2986 | 1449 | 73 |
| Preact app (TSX) | 8 | 12 | 94 | 112 | 149 | 679 | 2138 | 580 | 16 |
| Vue app (render functions) | 25 | 90 | 181 | 378 | 187 | 3407 | 2781 | 1082 | 100 |
| Solid app (no JSX) | 13 | 16 | 98 | 128 | 162 | 975 | 2020 | 611 | 33 |
| Svelte app (precompiled) | 12 | 16 | 106 | 134 | 168 | 991 | 2469 | 684 | 23 |
| Monorepo-style TypeScript app | 20 | 22 | 104 | 252 | 166 | 2691 | 2345 | 887 | 25 |
| date-fns | 17 | 29 | 117 | 135 | 183 | 866 | 4610 | 827 | 29 |
| Zod | 19 | 21 | 114 | 152 | 173 | 1318 | 2826 | 730 | 37 |
| D3 | 21 | 25 | 119 | 154 | 177 | 1348 | 2693 | 705 | 47 |

Geometric mean of each tool's time relative to Rathkit Pack, over the workloads each tool built: plain, esbuild 2.0x, rolldown 7.7x, rspack 8.1x, Vite 11.4x, webpack 36.4x, Rollup 157.4x, Parcel 2 50.4x, Parcel 3 2.1x;
minified, esbuild 1.7x, rolldown 6.4x, rspack 10.5x, Vite 9.4x, webpack 87.4x, Rollup 159.4x, Parcel 2 44.6x, Parcel 3 2.3x;
minified with a map, esbuild 1.6x, rolldown 5.5x, rspack 9.2x, Vite 7.8x, webpack 74.8x, Rollup 131.9x, Parcel 2 39.5x, Parcel 3 1.9x.

## Peak memory (MB, minified with a map)

| | Rathkit Pack | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 191 | 265 | 420 | 396 | 410 | 2019 | 3052 | 1382 | 399 |
| three.js | 42 | 60 | 170 | 177 | 187 | 531 | 706 | 566 | 173 |
| lodash-es | 21 | 56 | 208 | 145 | 230 | 359 | 565 | 535 | 31 |
| React + react-dom/server | 21 | 29 | 153 | 131 | 170 | 333 | 585 | 501 | 174 |
| rxjs | 11 | 49 | 201 | 132 | 190 | 337 | 480 | 484 | 78 |
| 1,500-module app | 95 | 380 | 411 | 347 | 435 | 1097 | 805 | failed | 222 |
| 500-module TypeScript app | 26 | 55 | 153 | 177 | 179 | 561 | 585 | 572 | 73 |
| Preact app (TSX) | 9 | 20 | 132 | 115 | 154 | 208 | 438 | 349 | 58 |
| Vue app (render functions) | 18 | 88 | 236 | 176 | 172 | 559 | 570 | 583 | 208 |
| Solid app (no JSX) | 11 | 22 | 136 | 120 | 154 | 253 | 417 | 378 | 85 |
| Svelte app (precompiled) | 11 | 27 | 185 | 124 | 206 | 236 | 466 | 419 | 84 |
| Monorepo-style TypeScript app | 13 | 33 | 152 | 156 | 178 | 520 | 500 | 523 | 59 |
| date-fns | 13 | 41 | 180 | 123 | 198 | 205 | 744 | 562 | 75 |
| Zod | 19 | 42 | 205 | 134 | 220 | 294 | 547 | 457 | 129 |
| D3 | 19 | 41 | 198 | 134 | 222 | 292 | 554 | 453 | 145 |

## Output size (KB / gzip KB, minified)

| | Rathkit Pack | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 3466 / 975 | 3515 / 1012 | 3470 / 969 | 3405 / 965 | 4381 / 1051 | 3467 / 959 | 3458 / 959 | 3406 / 965 | 3425 / 969 |
| three.js | 514 / 128 | 517 / 130 | 513 / 126 | 519 / 128 | 600 / 134 | 524 / 126 | 506 / 123 | 519 / 128 | 617 / 152 |
| lodash-es | 75 / 26 | 81 / 30 | 72 / 26 | 78 / 29 | 130 / 32 | 72 / 25 | 71 / 24 | 85 / 29 | 3 / 1 |
| React + react-dom/server | 227 / 68 | 229 / 69 | 228 / 68 | 225 / 68 | 275 / 71 | 226 / 68 | 227 / 67 | 583 / 175 | 585 / 176 |
| rxjs | 24 / 7 | 157 / 34 | 150 / 27 | 140 / 28 | 35 / 8 | 143 / 28 | 22 / 7 | 142 / 27 | 175 / 39 |
| 1,500-module app | 80 / 20 | 92 / 25 | 77 / 19 | 1 / 0 | 151 / 24 | 80 / 17 | 3 / 1 | failed | 406 / 67 |
| 500-module TypeScript app | 172 / 20 | 187 / 23 | 198 / 20 | 512 / 41 | 263 / 22 | 541 / 32 | 185 / 21 | 173 / 30 | 271 / 29 |
| Preact app (TSX) | 22 / 9 | 23 / 9 | 23 / 9 | 25 / 10 | 30 / 10 | 25 / 10 | 22 / 9 | 23 / 9 | 28 / 11 |
| Vue app (render functions) | 94 / 36 | 639 / 206 | 629 / 200 | 620 / 197 | 114 / 37 | 631 / 198 | 86 / 33 | 630 / 200 | 635 / 201 |
| Solid app (no JSX) | 48 / 15 | 49 / 15 | 49 / 15 | 44 / 14 | 63 / 16 | 48 / 15 | 3 / 1 | 44 / 14 | 66 / 20 |
| Svelte app (precompiled) | 27 / 10 | 27 / 10 | 24 / 9 | 25 / 9 | 32 / 10 | 25 / 9 | 24 / 9 | 24 / 9 | 98 / 31 |
| Monorepo-style TypeScript app | 59 / 5 | 60 / 5 | 63 / 5 | 340 / 13 | 99 / 6 | 348 / 13 | 59 / 5 | 62 / 5 | 142 / 16 |
| date-fns | 27 / 9 | 28 / 9 | 27 / 8 | 26 / 8 | 40 / 10 | 27 / 8 | 26 / 8 | 26 / 8 | 47 / 13 |
| Zod | 93 / 26 | 99 / 29 | 96 / 26 | 89 / 25 | 120 / 29 | 94 / 26 | 92 / 26 | 141 / 37 | 501 / 102 |
| D3 | 94 / 31 | 98 / 34 | 89 / 30 | 90 / 31 | 114 / 33 | 93 / 32 | 88 / 30 | 122 / 41 | 292 / 94 |

## Does the output run and print the same? (plain)

| | Rathkit Pack | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | same | same | same | same | fails | same | fails | fails | same |
| three.js | - | - | - | - | - | - | - | - | - |
| lodash-es | same | same | same | same | same | same | same | fails | fails |
| React + react-dom/server | same | same | same | same | fails | same | same | same | same |
| rxjs | same | same | same | same | same | same | same | same | same |
| 1,500-module app | same | same | same | same | same | same | same | failed | same |
| 500-module TypeScript app | same | same | same | same | same | same | same | same | same |
| Preact app (TSX) | same | same | same | same | same | same | same | same | same |
| Vue app (render functions) | same | same | same | same | same | same | same | same | same |
| Solid app (no JSX) | same | same | same | same | same | same | DIFFERENT | same | same |
| Svelte app (precompiled) | same | same | same | same | same | same | same | same | same |
| Monorepo-style TypeScript app | same | same | same | same | same | same | same | same | same |
| date-fns | same | same | same | same | same | same | same | same | same |
| Zod | same | same | same | same | same | same | same | same | same |
| D3 | same | same | same | same | same | same | same | same | same |

## Warm rebuild in watch mode (median ms, lower is better)

Plain:

| | Rathkit Pack | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 63.0 | 165 | 577 | 197 | 615 † | 730 | 4029 † | 66.0 | 17.4 |
| three.js | 12.4 | 108 | 66.8 | 62.3 | 75.4 | 164 | 392 | 23.2 | 7.2 |
| lodash-es | 15.6 | 92.5 | 42.0 | 60.7 | 48.0 | 248 | 208 | 47.9 † | 2.7 † |
| React + react-dom/server | 5.3 | 66.6 | 33.8 | 28.4 | 38.9 † | 87.8 | 144 | 18.0 | 4.5 |
| rxjs | 6.5 | 71.6 | 36.7 | 40.5 | 28.9 | 150 | 98.9 | 21.2 | 3.8 |
| 1,500-module app | 39.9 | 529 | 164 | 502 | 184 | 1163 | 1116 | failed | 21.1 |
| 500-module TypeScript app | 16.9 | 102 | 80.4 | 260 | 98.6 | 450 | 517 | 29.5 | 5.4 |
| Preact app (TSX) | 3.3 | 64.6 | 19.6 | 28.0 | 20.7 | 55.0 | 313 | 13.2 | 2.7 |
| Vue app (render functions) | 7.9 | 85.2 | 77.2 | 51.3 | 46.4 | 182 | 171 | 21.0 | 5.4 |
| Solid app (no JSX) | 4.6 | 70.2 | 24.5 | 31.2 | 28.3 | 73.1 | 43.5 † | 14.3 | 2.9 |
| Svelte app (precompiled) | 4.9 | 71.0 | 27.6 | 41.4 | 29.5 | 105 | 90.6 | 18.1 | 5.3 |
| Monorepo-style TypeScript app | 8.9 | 77.1 | 29.2 | 81.1 | 31.5 | 217 | 413 | 26.5 | 2.9 |
| date-fns | 8.5 | 79.0 | 26.0 | 47.6 | 31.9 | 102 | 99.5 | 16.9 | 5.0 |
| Zod | 9.1 | 75.6 | 31.5 | 40.8 | 35.6 | 138 | 208 | 19.8 | 7.3 |
| D3 | 7.9 | 69.6 | 36.6 | 38.3 | 40.0 | 112 | 207 | 14.3 | 3.5 |

Minified:

| | Rathkit Pack | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 69.6 | 127 | 793 | 1451 | 826 † | 17941 | 23337 † | n/a | 1127 |
| three.js | 16.4 | 119 | 75.0 | 203 | 83.0 | 2027 | 1488 | n/a | 78.7 |
| lodash-es | 16.7 | 90.8 | 41.9 | 96.6 | 49.6 | 892 | 674 | n/a | 2.6 † |
| React + react-dom/server | 9.1 | 65.6 | 42.1 | 97.9 | 46.8 † | 1185 | 834 | n/a | 41.1 |
| rxjs | 9.3 | 71.9 | 41.0 | 89.3 | 29.7 | 947 | 297 | n/a | 12.2 |
| 1,500-module app | 43.7 | 535 | 162 | 684 | 188 | 3264 | 1179 | n/a | 45.1 |
| 500-module TypeScript app | 20.3 | 105 | 82.6 | 399 | 102 | 3239 | 1223 | n/a | 15.2 |
| Preact app (TSX) | 4.1 | 65.8 | 19.4 | 41.6 | 22.2 | 304 | 490 | n/a | 7.5 |
| Vue app (render functions) | 9.7 | 87.6 | 101 | 269 | 56.8 | 2687 | 665 | n/a | 54.7 |
| Solid app (no JSX) | 8.1 | 70.7 | 25.9 | 56.0 | 29.8 | 554 | 123 † | n/a | 16.6 |
| Svelte app (precompiled) | 9.0 | 69.5 | 27.7 | 62.8 | 30.0 | 529 | 293 | n/a | 9.9 |
| Monorepo-style TypeScript app | 9.5 | 74.0 | 29.5 | 168 | 36.4 | 2038 | 669 | n/a | 9.7 |
| date-fns | 8.7 | 75.2 | 29.5 | 60.4 | 32.5 | 353 | 304 | n/a | 9.6 |
| Zod | 10.5 | 76.3 | 31.9 | 77.4 | 36.6 | 809 | 657 | n/a | 20.0 |
| D3 | 9.8 | 70.3 | 40.9 | 79.4 | 41.2 | 835 | 666 | n/a | 24.0 |

Each tool runs in its own watch mode on a writable copy of the project, the first build is waited for, then one file of the project is changed 7 times (each change appends one statement), and the time from writing the file to the output file holding the statement is taken; the median of the 7 is shown.

† The output does not run, or does not print (for a library, export) what the others do, so this time is not comparable with theirs.

## Development server: start and HMR latency (median ms, lower is better)

Start, until the page and every module it imports have been answered:

| | Rathkit Pack | esbuild | rspack | Vite | webpack | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|
| TypeScript compiler | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| three.js | 75.4 | 121 | 207 | 195 | 690 | 861 | 111 |
| lodash-es | 44.7 | 99.5 | 200 | 204 | 901 | 1207 † | 9.8 † |
| React + react-dom/server | 30.7 | 83.2 | 170 | 278 | 552 | 708 | 37.9 |
| rxjs | 31.9 | 81.5 | 160 | 266 | 573 | 837 | 19.1 |
| 1,500-module app | 302 | 578 | 444 | 1546 | 1801 | failed | 212 |
| 500-module TypeScript app | 46.8 | 119 | 343 | 723 | 1140 | 1323 | 73.4 |
| Preact app (TSX) | 17.8 | 67.1 | 159 | 270 | 520 | 648 | 17.1 |
| Vue app (render functions) | 30.9 | 88.9 | 176 | 267 | 597 | 693 | 47.5 |
| Solid app (no JSX) | 18.5 | 67.9 | 159 | 263 | 499 | 637 | 18.5 |
| Svelte app (precompiled) | 30.5 | 79.5 | 172 | 270 | 638 | failed | failed |
| Monorepo-style TypeScript app | 28.8 | 89.9 | 209 | 455 | 818 | 935 | 22.6 |
| date-fns | 30.2 | 90.2 | 178 | 203 | 674 | 934 | 30.4 |
| Zod | 41.3 | 84.2 | 172 | 206 | 656 | 769 | 32.3 |
| D3 | 41.6 | 91.2 | 170 | 213 | 657 | 711 | 32.9 |

HMR latency, from writing a change to a module that accepts it to the update notice (the kind of notice is in the second table):

| | Rathkit Pack | esbuild | rspack | Vite | webpack | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|
| TypeScript compiler | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| three.js | 19.7 | 57.1 | 27.6 | 1.9 | 42.4 | 6.7 | 3.9 |
| lodash-es | 20.9 | 39.6 | 30.4 | 2.0 | 73.9 | 10.1 † | 2.1 † |
| React + react-dom/server | 8.5 | 15.3 | 23.9 | 2.2 | 37.6 | 6.8 | 3.2 |
| rxjs | 10.0 | 19.8 | 23.5 | 2.0 | 40.9 | 8.3 | 3.0 |
| 1,500-module app | 140 | 473 | 44.9 | 3.0 | 205 | none | 11.8 |
| 500-module TypeScript app | 18.2 | 53.5 | 29.3 | 14.7 | 70.7 | 9.3 | 4.5 |
| Preact app (TSX) | 2.6 | 10.8 | 22.4 | 2.4 | 39.8 | 6.9 | 3.2 |
| Vue app (render functions) | 9.0 | 14.2 | 23.1 | 2.3 | 40.4 | 8.0 | 3.3 |
| Solid app (no JSX) | 5.0 | 11.8 | 23.2 | 1.5 | 39.0 | 7.5 | 2.5 |
| Svelte app (precompiled) | 9.1 | 19.7 | 24.0 | 1.7 | 41.9 | none | none |
| Monorepo-style TypeScript app | 9.6 | 25.9 | 29.5 | 4.1 | 66.4 | 9.1 | 3.8 |
| date-fns | 10.0 | 29.9 | 23.5 | 4.7 | 49.1 | 8.8 | 3.9 |
| Zod | 12.7 | 27.1 | 23.7 | 1.9 | 42.9 | 9.0 | 4.0 |
| D3 | 12.7 | 20.4 | 23.3 | 1.9 | 39.9 | 9.4 | 3.5 |

Notice kinds: Rathkit Pack hmr; esbuild change; rspack ok/warnings; Vite update; webpack ok/warnings; Parcel 2 update; Parcel 3 update. Without a development server: rolldown (no development server (the rolldown command line has none)); Rollup (no development server).

† The output does not run, or does not print (for a library, export) what the others do, so this time is not comparable with theirs.

Failed: 1,500-module app on Parcel 2 (Parcel 2 stops with an internal assertion error in its bundler); Svelte app (precompiled) on Parcel 2 (Parcel 2 needs the `buffer` polyfill package for a Node global that Svelte's server runtime uses, and package installs are off in the container); Svelte app (precompiled) on Parcel 3 (Parcel 3 needs the `buffer` polyfill package for a Node global that Svelte's server runtime uses, and package installs are off in the container).

Not measured: TypeScript compiler (the TypeScript compiler is a library for Node with no page to serve: it needs fs, path, os and other Node modules, which each tool would have to be set up to stub differently).

## Build plus type check (TypeScript workloads only; wall time and peak memory of every process of the setup)

500-module TypeScript app:

| Tool and setup | Build only (ms) | Build + check (ms) | The check adds (ms) | Memory build only (MB) | Memory build + check (MB) |
|---|---|---|---|---|---|
| `tsc --noEmit` alone | - | 739 | - | - | 236 |
| Rathkit Pack: no type checker | not measured | not measured | - | - | - |
| esbuild: esbuild, then `tsc --noEmit` | 67.2 | 798 | 731 | 51 | 237 |
| rolldown: rolldown, then `tsc --noEmit` | 157 | 909 | 752 | 149 | 236 |
| rspack: ts-checker-rspack-plugin (`async: false`) in the rspack build | 480 | 1046 | 566 | 158 | 465 |
| Vite: `tsc --noEmit`, then `vite build` (the starter template runs `tsc -b && vite build`) | 232 | 968 | 736 | 176 | 234 |
| webpack: fork-ts-checker-webpack-plugin (`async: false`) in the webpack build | 3895 | 4120 | 225 | 533 | 921 |
| Rollup: @rollup/plugin-typescript with checking on (its default), reading the project tsconfig | 2257 | 2434 | 177 | 523 | 524 |
| Parcel 2: Parcel 2, then `tsc --noEmit` | 1289 | 1998 | 709 | 543 | 545 |
| Parcel 3: Parcel 3, then `tsc --noEmit` | 81.4 | 823 | 741 | 71 | 233 |

Preact app (TSX):

| Tool and setup | Build only (ms) | Build + check (ms) | The check adds (ms) | Memory build only (MB) | Memory build + check (MB) |
|---|---|---|---|---|---|
| `tsc --noEmit` alone | - | 496 | - | - | 209 |
| Rathkit Pack: no type checker | not measured | not measured | - | - | - |
| esbuild: esbuild, then `tsc --noEmit` | 22.2 | 519 | 497 | 17 | 208 |
| rolldown: rolldown, then `tsc --noEmit` | 105 | 601 | 496 | 130 | 208 |
| rspack: ts-checker-rspack-plugin (`async: false`) in the rspack build | 122 | 783 | 661 | 116 | 393 |
| Vite: `tsc --noEmit`, then `vite build` (the starter template runs `tsc -b && vite build`) | 167 | 671 | 504 | 149 | 208 |
| webpack: fork-ts-checker-webpack-plugin (`async: false`) in the webpack build | 672 | 1004 | 332 | 205 | 571 |
| Rollup: @rollup/plugin-typescript with checking on (its default), reading the project tsconfig | 940 | 1081 | 141 | 300 | 311 |
| Parcel 2: Parcel 2, then `tsc --noEmit` | 577 | 1106 | 529 | 335 | 336 |
| Parcel 3: Parcel 3, then `tsc --noEmit` | 28.2 | 532 | 504 | 48 | 208 |

Monorepo-style TypeScript app:

| Tool and setup | Build only (ms) | Build + check (ms) | The check adds (ms) | Memory build only (MB) | Memory build + check (MB) |
|---|---|---|---|---|---|
| `tsc --noEmit` alone | - | 740 | - | - | 231 |
| Rathkit Pack: no type checker | not measured | not measured | - | - | - |
| esbuild: esbuild, then `tsc --noEmit` | 40.1 | 775 | 734 | 32 | 231 |
| rolldown: rolldown, then `tsc --noEmit` | 120 | 874 | 754 | 147 | 232 |
| rspack: ts-checker-rspack-plugin (`async: false`) in the rspack build | 243 | 1042 | 799 | 146 | 448 |
| Vite: `tsc --noEmit`, then `vite build` (the starter template runs `tsc -b && vite build`) | 188 | 944 | 755 | 173 | 231 |
| webpack: fork-ts-checker-webpack-plugin (`async: false`) in the webpack build | 2665 | 2866 | 200 | 499 | 890 |
| Rollup: @rollup/plugin-typescript with checking on (its default), reading the project tsconfig | 1385 | 1652 | 267 | 388 | 416 |
| Parcel 2: Parcel 2, then `tsc --noEmit` | 893 | 1631 | 739 | 492 | 489 |
| Parcel 3: Parcel 3, then `tsc --noEmit` | 45.2 | 786 | 740 | 57 | 231 |
<!-- pack-bench:end -->

**About this run.** The load reading in the line above the tables (1.62 over one minute) was taken just before measuring, and
pack-bench builds its container image right before that. A log taken once a minute on the host showed no other container,
compiler or headless browser while the run went. The generated warning stays as the harness wrote it.

**Earlier published runs.** Runs made before pack-bench `0e16149` timed Parcel 3's minified rebuild without minifying, timed a
rebuild at the first sight of the change (before a tool that writes in pieces had finished), did not run rebuilt outputs, and
started Pack's development server on the Preact app without its `tsconfig.json`. Their rebuild and development-server figures
for those cases should not be used.

The 1,500-module app is mostly values that nothing reads. rspack and Rollup remove nearly all of it (1 to 3 KB written, and the
output prints the same), where Pack writes 80 KB minified: that is dead code Pack keeps
([#190](https://github.com/rathkit/pack/issues/190)). Different tools pick different package entry points (rxjs has an ES and a
CommonJS build), which also moves sizes.

**Build time and memory:** in every comparable case (15 workloads, three modes, every tool whose output did what the others do),
Rathkit Pack took less time and less peak memory than each other tool.

**Output size:** against esbuild, Pack's output is no larger, in raw bytes and in gzip, in 43 of the 45 cases, including every
minified case; esbuild is smaller on plain React by gzip (105 against 108 KB) and on plain Zod by size (199 against 204 KB).
Against all the tools together Pack is behind in more cases than it leads: another tool is more than 1% smaller, in raw bytes or
gzip, in 7 of the 15 plain cases and 13 of the 15 minified cases. Leaving the 1,500-module app aside, the largest minified gap is
14% (Svelte app, Rollup, gzip) and the largest plain gap 20% (Vue app, Vite).

**Rebuild:** Pack's warm rebuild is 3.3 to 63.0 ms plain and 4.1 to 69.6 ms minified, and is faster than esbuild's, rolldown's,
rspack's, Vite's, webpack's, Rollup's and Parcel 2's in every comparable case. Against Parcel 3, plain, Parcel 3 is faster on 13
of the 14 comparable workloads (2.7 to 21.1 ms against Pack's 3.3 to 63.0); its plain output is not optimized or scope-hoisted and
is 1.2 to 55 times the size of Pack's on those workloads. Minified, Pack is faster on 13 of the 14; Parcel 3 is faster on the
500-module TypeScript app (15.2 against 20.3 ms). Some minified leads are small (the 1,500-module app 43.7 against 45.1 ms, the
monorepo-style app 9.5 against 9.7 ms). On Linux Pack hears of a change through the kernel's file events; on macOS and Windows it
polls, so these figures say nothing about those systems.

**Development server:** Pack started fastest on 8 of the 14 served workloads (on two of them by less than 1%); Parcel 3 was
faster on rxjs, the 1,500-module app, the Preact app, the monorepo-style app, Zod and D3. Its HMR latency is 2.6 to 139.6 ms. It is
lower than esbuild's (a live-reload signal, not HMR) and webpack's on all 14, and than rspack's on 13 (rspack is faster on the
1,500-module app). It is higher than Vite's on all 14 (Vite 1.5 to 14.7 ms), than Parcel 3's on 11 of the 12 comparable ones and
than Parcel 2's on 9 of 11. Vite does not bundle, so its start covers the modules of the page only because the measurement asks
for all of them. None of this was run in a browser. The TypeScript compiler has no development-server figure for any tool, for the
reason in the method.

**Build plus type check:** Rathkit Pack's own checker (`rkp check`, stage 1) is not measured in this table, so its row has no
figure. `tsc --noEmit` alone takes 0.50 to 0.74 s on these three workloads and 209 to 236 MB. Where a checker runs in the build,
the check adds time on top of the build for every tool; the rows show how much.

## Where another tool wins

Every kind of case in the run above in which another tool took less time or memory than Pack (by more than 3%) or wrote less (by
more than 1%), with what is known about the reason and the issue that follows it.

| Where | Who is better | By how much | Reason | Issue |
|---|---|---|---|---|
| Build time and peak memory, all 45 cases | none | Pack is first in every comparable case | | |
| Output size, the 1,500-module app, all three modes | rspack and Rollup; rolldown by 4% minified | minified: 0.9 and 2.7 KB against 80 KB | dead code is kept: values and calls that nothing reads | [#190](https://github.com/rathkit/pack/issues/190) |
| Output size, other workloads: 6 of 14 plain and 12 of 14 minified | Rollup, rolldown, rspack, webpack, Vite, Parcel 2 and 3, esbuild, by workload | minified up to 14%, plain up to 20% | not confirmed per case; likely dead code kept, functions inlined across modules and unused parameters removed | [#190](https://github.com/rathkit/pack/issues/190), [#126](https://github.com/rathkit/pack/issues/126), [#127](https://github.com/rathkit/pack/issues/127) |
| Style sheets, minified alone (not in the tables above) | lightningcss, by up to 2% on 23 of 64 real files | declarations merged across rules; with no browser target, `inset`, `margin-inline` and two-value `overflow` | those shorthands are left out on purpose (support gaps) | [#23](https://github.com/rathkit/pack/issues/23) |
| Warm rebuild, plain, 13 of 14 workloads | Parcel 3 | 0.6 to 45.6 ms less | partly different work (no optimizing or scope hoisting); not profiled | [#177](https://github.com/rathkit/pack/issues/177) |
| Warm rebuild, minified, the 500-module TypeScript app | Parcel 3 | 15.2 against 20.3 ms | not established | [#177](https://github.com/rathkit/pack/issues/177) |
| Peak memory in watch mode, plain, the 1,500-module app | Parcel 3 | 90 against 93 MB | not established | [#177](https://github.com/rathkit/pack/issues/177) |
| HMR latency, all 14 served workloads | Vite (14), Parcel 3 (11), Parcel 2 (9), rspack (the 1,500-module app) | Vite 1.5 to 14.7 ms against Pack's 2.6 to 139.6 | not established | [#178](https://github.com/rathkit/pack/issues/178) |
| Development server start, 6 of the 14 workloads | Parcel 3 | 0.7 to 90 ms less (most on the 1,500-module app: 212 against 302 ms) | not established; Parcel 3 has a persistent cache | [#179](https://github.com/rathkit/pack/issues/179) |
| Development server memory, the 1,500-module app | Parcel 3 | 117 against 238 MB | not established | [#204](https://github.com/rathkit/pack/issues/204) |
