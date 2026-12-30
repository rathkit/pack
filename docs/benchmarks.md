# Benchmarks

Measured, with the method below, on one machine. Other machines, other versions and other inputs give other numbers;
run the container recipe in [rathkit/pack-bench](https://github.com/rathkit/pack-bench) to get your own. Nothing here is a claim about inputs that were not measured.

## Method

- **What is timed:** the whole command from start to exit, start-up included (`/usr/bin/time`), after one warm-up run;
  the median of the timed runs is shown (21 in this run; the line above the tables says how many). Peak memory is the largest
  resident size of the process. Pack's disk cache is off for these builds, so they are cold builds. Each measurement is made by a new
  process of the benchmark program, because one that had been running for hours started every tool more slowly.
- **What is compared:** the same entry, producing one ES module file for Node, with `process.env.NODE_ENV` defined as
  `"production"` in every tool, in three modes: plain, minified, and minified with a source map.
- **Do the outputs work:** each output that can run is run, and what it prints is compared with the first tool's output
  ("same" / "fails" / "DIFFERENT"; a program that prints nothing counts as failed; lodash-es is a library that prints nothing, so
  the names its output exports are compared instead, and an output that exports nothing has failed). esbuild is run with `--platform=node` and is
  given a banner that defines `require`, `__filename` and `__dirname`, so its ES module output can run the CommonJS TypeScript
  compiler and React. Where another bundler "fails" the same way (Vite, Rollup and Parcel 2 on the TypeScript compiler,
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
  the change is taken (the output file's time and size are looked at about every 0.1 ms). The output must then stay unchanged for 50 ms, and the time is that of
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
- **Machine:** 11th Gen Intel(R) Core(TM) i7-11850H @ 2.50GHz (8 logical CPUs available to the container, cpuset 2-9), memory limit 12 GB, Linux 6.18.58.1-microsoft-standard-WSL2; WSL2, Docker Desktop 29.10.2, laptop on AC. The machine was not idle: the load average was 1.09, 0.48, 0.58 before the run, so every figure is slower than on a quiet machine and the small gaps are noisy. Node 26.13.0; Rathkit Pack 0.6.0-beta.0 at commit `8b8090c` (release build, sha256 `48c07758a9d4`); esbuild 0.28.2, rolldown 1.3.4, @rspack/core 2.3.4, Vite 8.4.0, webpack 5.113.0 (webpack-cli 7.3.1, swc-loader 0.2.7, @swc/core 1.16.22), Bun 1.5.0, Rollup 4.68.9 (node-resolve 16.0.3, commonjs 29.0.3, replace 6.0.3, typescript 12.3.1, terser 1.0.2), Parcel 2 2.16.4, Parcel 3 3.0.0-alpha.4 (an alpha), webpack-dev-server 6.1.0, @rspack/dev-server 2.2.2, TypeScript 5.9.3 (tsc), ts-checker-rspack-plugin 1.9.0, fork-ts-checker-webpack-plugin 9.2.0. Run on 2026-12-29 in the pack-bench container, bench commit `28a43bb`, image `747be4841962`; tools started through their own executables; 21 timed runs, outputs on a RAM disk.
- **The load before the run** was what was left of building the benchmark's own container image, which ends just before the first measurement. Before that build
  the load was 0.01.

Reproduce: in [rathkit/pack-bench](https://github.com/rathkit/pack-bench) at commit `28a43bb`, build Pack at commit `8b8090c` with `container/build-pack.sh`, then run `container/run.sh --pack-bin <that binary> -- --work /work --results /results/20261229T181939Z.json --tools rathkit,bun,esbuild,rolldown,rspack,vite,webpack,rollup,parcel2,parcel3 --runs 21 --rebuild --rebuild-modes plain,minify --dev --typecheck`.

## Time (median ms, lower is better)

Plain:

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 77 | 176 | 366 | 646 | 247 | 717 | 1244 | 7728 | 2282 | 597 |
| three.js | 18 | 30 | 60 | 139 | 126 | 197 | 576 | 2379 | 725 | 84 |
| lodash-es | 10 | 17 | 32 | 122 | 122 | 181 | 787 | 3597 | 1082 | 7 |
| React + react-dom/server | 8 | 13 | 17 | 105 | 94 | 168 | 413 | 2169 | 614 | 32 |
| rxjs | 6 | 12 | 19 | 114 | 105 | 164 | 591 | 2896 | 788 | 19 |
| 1,500-module app | 52 | 131 | 488 | 229 | 551 | 300 | 1898 | 5431 | failed | 179 |
| 500-module TypeScript app | 14 | 41 | 53 | 148 | 320 | 222 | 992 | 2177 | 1216 | 67 |
| Preact app (TSX) | 5 | 7 | 8 | 90 | 94 | 152 | 360 | 1885 | 571 | 11 |
| Vue app (render functions) | 9 | 25 | 40 | 153 | 117 | 171 | 610 | 2151 | 695 | 55 |
| Solid app (no JSX) | 6 | 10 | 13 | 96 | 95 | 153 | 379 | 1887 | 554 | 18 |
| Svelte app (precompiled) | 6 | 11 | 13 | 104 | 109 | 163 | 494 | 2227 | 626 | 18 |
| Monorepo-style TypeScript app | 6 | 11 | 19 | 102 | 138 | 166 | 696 | 2014 | 829 | 19 |
| date-fns | 8 | 13 | 25 | 105 | 114 | 167 | 494 | 4082 | 790 | 27 |
| Zod | 8 | 13 | 16 | 111 | 108 | 169 | 534 | 2309 | 637 | 24 |
| D3 | 8 | 13 | 21 | 114 | 102 | 175 | 507 | 2181 | 598 | 24 |

Minified:

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 153 | 162 | 374 | 892 | 1593 | 979 | 19062 | 27281 | 3704 | 1425 |
| three.js | 24 | 31 | 68 | 145 | 278 | 206 | 2538 | 3519 | 876 | 133 |
| lodash-es | 14 | 16 | 33 | 123 | 160 | 183 | 1521 | 4081 | 1123 | 7 |
| React + react-dom/server | 11 | 12 | 18 | 112 | 167 | 174 | 1508 | 2911 | 787 | 63 |
| rxjs | 8 | 12 | 20 | 117 | 155 | 164 | 1479 | 3124 | 835 | 24 |
| 1,500-module app | 56 | 129 | 490 | 228 | 754 | 301 | 4102 | 5537 | failed | 179 |
| 500-module TypeScript app | 18 | 41 | 53 | 145 | 458 | 223 | 3825 | 2926 | 1277 | 68 |
| Preact app (TSX) | 7 | 7 | 8 | 92 | 107 | 152 | 650 | 2118 | 590 | 14 |
| Vue app (render functions) | 15 | 24 | 43 | 169 | 336 | 177 | 3246 | 2703 | 902 | 92 |
| Solid app (no JSX) | 9 | 10 | 14 | 96 | 122 | 154 | 916 | 2010 | 588 | 29 |
| Svelte app (precompiled) | 8 | 11 | 13 | 105 | 129 | 163 | 966 | 2461 | 650 | 20 |
| Monorepo-style TypeScript app | 8 | 11 | 19 | 102 | 228 | 166 | 2594 | 2308 | 852 | 23 |
| date-fns | 10 | 13 | 25 | 105 | 127 | 167 | 786 | 4546 | 803 | 27 |
| Zod | 11 | 12 | 17 | 114 | 141 | 173 | 1248 | 2811 | 698 | 33 |
| D3 | 12 | 14 | 22 | 119 | 145 | 179 | 1292 | 2655 | 670 | 42 |

Minified with a source map:

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 169 | 197 | 534 | 972 | 1803 | 1068 | 20162 | 28344 | 4809 | 1518 |
| three.js | 27 | 34 | 84 | 158 | 319 | 221 | 2779 | 3680 | 1078 | 152 |
| lodash-es | 15 | 18 | 36 | 132 | 174 | 189 | 1578 | 4125 | 1196 | 7 |
| React + react-dom/server | 12 | 13 | 22 | 119 | 182 | 174 | 1582 | 3029 | 895 | 70 |
| rxjs | 9 | 13 | 26 | 124 | 165 | 165 | 1537 | 3156 | 854 | 26 |
| 1,500-module app | 54 | 134 | 501 | 238 | 774 | 305 | 4316 | 5521 | failed | 182 |
| 500-module TypeScript app | 19 | 43 | 57 | 149 | 505 | 228 | 4031 | 3016 | 1454 | 69 |
| Preact app (TSX) | 7 | 7 | 11 | 92 | 111 | 150 | 687 | 2126 | 600 | 16 |
| Vue app (render functions) | 16 | 28 | 87 | 185 | 377 | 190 | 3423 | 2795 | 1101 | 103 |
| Solid app (no JSX) | 9 | 11 | 15 | 100 | 129 | 164 | 989 | 2047 | 633 | 34 |
| Svelte app (precompiled) | 8 | 11 | 15 | 107 | 134 | 168 | 1002 | 2491 | 681 | 22 |
| Monorepo-style TypeScript app | 9 | 12 | 20 | 105 | 249 | 167 | 2700 | 2336 | 900 | 24 |
| date-fns | 11 | 13 | 27 | 110 | 130 | 168 | 821 | 4577 | 837 | 27 |
| Zod | 12 | 14 | 19 | 116 | 151 | 171 | 1314 | 2856 | 743 | 38 |
| D3 | 12 | 14 | 24 | 118 | 152 | 174 | 1352 | 2700 | 729 | 47 |

Geometric mean of each tool's time relative to Rathkit Pack, over the workloads each tool built: plain, Bun 1.9x, esbuild 3.0x, rolldown 12.4x, rspack 12.8x, Vite 18.2x, webpack 58.5x, Rollup 253.1x, Parcel 2 81.9x, Parcel 3 3.2x;
minified, Bun 1.4x, esbuild 2.3x, rolldown 9.7x, rspack 15.7x, Vite 14.0x, webpack 131.5x, Rollup 239.6x, Parcel 2 67.7x, Parcel 3 3.3x;
minified with a map, Bun 1.4x, esbuild 2.6x, rolldown 9.3x, rspack 15.5x, Vite 13.2x, webpack 127.5x, Rollup 224.9x, Parcel 2 68.4x, Parcel 3 3.3x.

## Peak memory (MB, minified with a map)

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 115 | 145 | 265 | 430 | 402 | 416 | 2025 | 3064 | 1398 | 400 |
| three.js | 29 | 42 | 60 | 171 | 179 | 185 | 554 | 706 | 568 | 167 |
| lodash-es | 23 | 36 | 56 | 211 | 145 | 232 | 359 | 569 | 541 | 29 |
| React + react-dom/server | 20 | 26 | 29 | 154 | 131 | 172 | 335 | 585 | 508 | 186 |
| rxjs | 15 | 27 | 49 | 195 | 133 | 190 | 337 | 484 | 485 | 78 |
| 1,500-module app | 86 | 212 | 381 | 417 | 350 | 442 | 1108 | 805 | failed | 228 |
| 500-module TypeScript app | 27 | 35 | 55 | 155 | 179 | 179 | 565 | 586 | 578 | 73 |
| Preact app (TSX) | 12 | 18 | 21 | 132 | 115 | 154 | 209 | 437 | 349 | 59 |
| Vue app (render functions) | 20 | 42 | 88 | 240 | 175 | 172 | 560 | 579 | 592 | 213 |
| Solid app (no JSX) | 14 | 21 | 22 | 136 | 120 | 158 | 253 | 419 | 379 | 89 |
| Svelte app (precompiled) | 14 | 23 | 27 | 186 | 125 | 202 | 236 | 463 | 424 | 84 |
| Monorepo-style TypeScript app | 17 | 26 | 34 | 152 | 155 | 179 | 520 | 506 | 530 | 57 |
| date-fns | 17 | 27 | 41 | 181 | 124 | 199 | 204 | 738 | 523 | 75 |
| Zod | 21 | 32 | 42 | 203 | 135 | 223 | 295 | 548 | 457 | 133 |
| D3 | 20 | 32 | 42 | 200 | 134 | 220 | 291 | 552 | 453 | 147 |

## Output size (KB / gzip KB / brotli KB, minified)

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 3356 / 944 / 716 | 3576 / 1016 / 788 | 3515 / 1012 / 786 | 3470 / 969 / 729 | 3405 / 965 / 731 | 4381 / 1051 / 774 | 3467 / 959 / 724 | 3458 / 959 / 725 | 3406 / 965 / 731 | 3425 / 969 / 734 |
| three.js | 492 / 121 / 99 | 521 / 130 / 107 | 517 / 130 / 107 | 513 / 126 / 103 | 519 / 128 / 104 | 600 / 134 / 108 | 524 / 126 / 103 | 506 / 123 / 99 | 519 / 128 / 104 | 617 / 152 / 124 |
| lodash-es | 70 / 24 / 21 | 80 / 29 / 26 | 81 / 30 / 26 | 72 / 26 / 23 | 78 / 29 / 24 | 130 / 32 / 27 | 72 / 25 / 22 | 71 / 24 / 21 | 85 / 29 / 25 | 3 / 1 / 1 |
| React + react-dom/server | 218 / 65 / 35 | 220 / 66 / 37 | 229 / 69 / 39 | 228 / 68 / 40 | 225 / 68 / 39 | 275 / 71 / 40 | 226 / 68 / 40 | 227 / 67 / 40 | 583 / 175 / 78 | 585 / 176 / 80 |
| rxjs | 21 / 6 / 6 | 158 / 34 / 28 | 157 / 34 / 28 | 150 / 27 / 23 | 140 / 28 / 23 | 35 / 8 / 8 | 143 / 28 / 23 | 22 / 7 / 6 | 142 / 27 / 23 | 175 / 39 / 29 |
| 1,500-module app | 0 / 0 / 0 | 92 / 25 / 12 | 92 / 25 / 12 | 77 / 19 / 9 | 1 / 0 / 0 | 151 / 24 / 11 | 80 / 17 / 8 | 3 / 1 / 1 | failed | 406 / 67 / 45 |
| 500-module TypeScript app | 172 / 19 / 10 | 187 / 23 / 11 | 187 / 23 / 12 | 198 / 20 / 10 | 512 / 41 / 19 | 263 / 22 / 11 | 541 / 32 / 16 | 185 / 21 / 10 | 173 / 30 / 14 | 271 / 29 / 18 |
| Preact app (TSX) | 22 / 9 / 8 | 22 / 9 / 8 | 23 / 9 / 9 | 23 / 9 / 8 | 25 / 10 / 9 | 30 / 10 / 9 | 25 / 10 / 9 | 22 / 9 / 8 | 23 / 9 / 9 | 28 / 11 / 10 |
| Vue app (render functions) | 84 / 33 / 30 | 646 / 207 / 174 | 639 / 206 / 174 | 629 / 200 / 167 | 620 / 197 / 166 | 114 / 37 / 33 | 631 / 198 / 167 | 86 / 33 / 30 | 630 / 200 / 168 | 635 / 201 / 170 |
| Solid app (no JSX) | 43 / 14 / 13 | 50 / 15 / 14 | 49 / 15 / 14 | 49 / 15 / 13 | 44 / 14 / 13 | 63 / 16 / 15 | 48 / 15 / 13 | 3 / 1 / 1 | 44 / 14 / 13 | 66 / 20 / 17 |
| Svelte app (precompiled) | 23 / 9 / 8 | 27 / 10 / 9 | 27 / 10 / 9 | 24 / 9 / 8 | 25 / 9 / 9 | 32 / 10 / 9 | 25 / 9 / 8 | 24 / 9 / 8 | 24 / 9 / 8 | 98 / 31 / 27 |
| Monorepo-style TypeScript app | 59 / 5 / 3 | 59 / 5 / 3 | 60 / 5 / 3 | 63 / 5 / 3 | 340 / 13 / 7 | 99 / 6 / 4 | 348 / 13 / 7 | 59 / 5 / 3 | 62 / 5 / 3 | 142 / 16 / 10 |
| date-fns | 25 / 8 / 7 | 28 / 9 / 8 | 28 / 9 / 8 | 27 / 8 / 7 | 26 / 8 / 7 | 40 / 10 / 9 | 27 / 8 / 7 | 26 / 8 / 7 | 26 / 8 / 7 | 47 / 13 / 12 |
| Zod | 88 / 25 / 22 | 94 / 27 / 24 | 99 / 29 / 26 | 96 / 26 / 23 | 89 / 25 / 22 | 120 / 29 / 25 | 94 / 26 / 23 | 92 / 26 / 23 | 141 / 37 / 32 | 501 / 102 / 82 |
| D3 | 79 / 29 / 24 | 99 / 34 / 29 | 98 / 34 / 29 | 89 / 30 / 26 | 90 / 31 / 26 | 114 / 33 / 28 | 93 / 32 / 27 | 88 / 30 / 25 | 122 / 41 / 34 | 292 / 94 / 79 |

## Does the output run and print the same? (plain)

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | same | same | same | same | same | fails | same | fails | fails | same |
| three.js | - | - | - | - | - | - | - | - | - | - |
| lodash-es | same | same | same | same | same | same | same | same | fails | fails |
| React + react-dom/server | same | same | same | same | same | fails | same | same | same | same |
| rxjs | same | same | same | same | same | same | same | same | same | same |
| 1,500-module app | same | same | same | same | same | same | same | same | failed | same |
| 500-module TypeScript app | same | same | same | same | same | same | same | same | same | same |
| Preact app (TSX) | same | same | same | same | same | same | same | same | same | same |
| Vue app (render functions) | same | same | same | same | same | same | same | same | same | same |
| Solid app (no JSX) | same | same | same | same | same | same | same | DIFFERENT | same | same |
| Svelte app (precompiled) | same | same | same | same | same | same | same | same | same | same |
| Monorepo-style TypeScript app | same | same | same | same | same | same | same | same | same | same |
| date-fns | same | same | same | same | same | same | same | same | same | same |
| Zod | same | same | same | same | same | same | same | same | same | same |
| D3 | same | same | same | same | same | same | same | same | same | same |

## Warm rebuild in watch mode (median ms, lower is better)

Plain:

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 3.1 | 183 | 172 | 566 | 178 | 596 † | 723 | 3875 † | 56.1 | 5.6 |
| three.js | 1.7 | 47.6 | 111 | 68.1 | 63.8 | 79.0 | 175 | 397 | 22.3 | 6.3 |
| lodash-es | 2.9 | 26.8 | 91.1 | 41.8 | 65.1 | 49.8 | 251 | 211 | 46.0 † | 1.4 † |
| React + react-dom/server | 1.5 | 27.3 | 65.1 | 36.7 | 30.4 | 39.6 † | 95.5 | 149 | 15.9 | 5.7 |
| rxjs | 1.4 | 13.2 | 74.1 | 36.4 | 41.4 | 26.2 | 146 | 102 | 19.7 | 5.8 |
| 1,500-module app | 4.8 | 138 | 537 | 166 | 511 | 193 | 1137 | 1138 | failed | 14.9 |
| 500-module TypeScript app | 2.4 | 44.4 | 106 | 84.2 | 265 | 104 | 463 | 519 | 24.2 | 5.9 |
| Preact app (TSX) | 0.7 | 7.9 | 66.7 | 18.6 | 27.1 | 20.5 | 55.2 | 316 | 11.1 | 2.1 |
| Vue app (render functions) | 1.4 | 42.8 | 90.1 | 73.6 | 51.4 | 46.0 | 178 | 167 | 16.9 | 5.3 |
| Solid app (no JSX) | 1.1 | 10.4 | 71.1 | 22.9 | 30.9 | 26.1 | 71.6 | 42.9 † | 11.8 | 4.5 |
| Svelte app (precompiled) | 1.1 | 24.1 | 70.1 | 26.2 | 41.5 | 27.3 | 108 | 88.8 | 15.1 | 2.9 |
| Monorepo-style TypeScript app | 1.4 | 23.8 | 74.4 | 26.6 | 80.9 | 32.1 | 215 | 411 | 19.9 | 3.2 |
| date-fns | 1.4 | 14.3 | 78.7 | 30.9 | 47.8 | 31.2 | 103 | 98.5 | 16.9 | 3.3 |
| Zod | 1.5 | 26.8 | 76.2 | 32.5 | 43.5 | 34.5 | 135 | 217 | 16.6 | 5.8 |
| D3 | 1.2 | 13.5 | 72.7 | 33.1 | 35.1 | 35.7 | 118 | 199 | 14.2 | 4.9 |

Minified:

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 21.2 | 166 | 126 | 798 | 1471 | 832 † | 18651 | 23723 † | n/a | 1156 |
| three.js | 8.8 | 33.9 | 119 | 75.6 | 202 | 86.1 | 2042 | 1531 | n/a | 77.0 |
| lodash-es | 4.8 | 19.6 | 89.3 | 44.7 | 96.0 | 53.0 | 909 | 678 | n/a | 1.5 † |
| React + react-dom/server | 1.9 | 16.2 | 65.2 | 41.9 | 98.1 | 47.4 † | 1123 | 836 | n/a | 39.5 |
| rxjs | 2.7 | 13.8 | 73.0 | 40.9 | 86.8 | 29.7 | 949 | 314 | n/a | 12.2 |
| 1,500-module app | 15.1 | 139 | 539 | 166 | 686 | 190 | 3254 | 1184 | n/a | 41.9 |
| 500-module TypeScript app | 4.3 | 44.7 | 105 | 86.8 | 399 | 108 | 3242 | 1233 | n/a | 16.5 |
| Preact app (TSX) | 1.9 | 7.9 | 65.4 | 21.3 | 39.8 | 21.3 | 305 | 497 | n/a | 5.8 |
| Vue app (render functions) | 4.2 | 27.1 | 87.2 | 101 | 266 | 57.7 | 2765 | 684 | n/a | 56.3 |
| Solid app (no JSX) | 3.2 | 10.8 | 73.0 | 26.9 | 55.0 | 29.4 | 556 | 125 † | n/a | 15.3 |
| Svelte app (precompiled) | 2.8 | 23.7 | 71.2 | 27.0 | 61.4 | 30.5 | 525 | 300 | n/a | 7.1 |
| Monorepo-style TypeScript app | 2.4 | 11.9 | 78.1 | 26.5 | 166 | 32.7 | 2060 | 661 | n/a | 10.4 |
| date-fns | 3.6 | 26.1 | 76.0 | 27.8 | 59.4 | 32.6 | 358 | 304 | n/a | 6.0 |
| Zod | 3.2 | 25.0 | 75.0 | 33.4 | 78.2 | 36.9 | 797 | 660 | n/a | 18.0 |
| D3 | 5.0 | 27.0 | 73.7 | 37.3 | 75.7 | 41.5 | 843 | 670 | n/a | 24.6 |

Each tool runs in its own watch mode on a writable copy of the project, the first build is waited for, then one file of the project is changed 7 times (each change appends one statement), and the time from writing the file to the output file holding the statement is taken; the median of the 7 is shown.

† The output does not run, or does not print (for a library, export) what the others do, so this time is not comparable with theirs.

## Development server: start and HMR latency (median ms, lower is better)

Start, until the page and every module it imports have been answered:

| | Rathkit Pack | esbuild | rspack | Vite | webpack | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|
| TypeScript compiler | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| three.js | 24.8 | 124 | 208 | 205 | 688 | 890 | 115 |
| lodash-es | 6.9 | 100 | 201 | 212 | 906 | 1234 † | 8.6 † |
| React + react-dom/server | 13.2 | 83.5 | 170 | 286 | 553 | 718 | 35.8 |
| rxjs | 8.2 | 82.1 | 160 | 276 | 573 | 843 | 18.1 |
| 1,500-module app | 62.8 | 561 | 437 | 1584 | 1813 | failed | 212 |
| 500-module TypeScript app | 15.9 | 117 | 342 | 731 | 1166 | 1352 | 73.0 |
| Preact app (TSX) | 6.8 | 66.6 | 156 | 277 | 526 | 656 | 14.7 |
| Vue app (render functions) | 14.0 | 87.4 | 175 | 276 | 595 | 678 | 45.1 |
| Solid app (no JSX) | 7.3 | 67.4 | 161 | 269 | 500 | 647 | 17.2 |
| Svelte app (precompiled) | 9.9 | 75.8 | 167 | 276 | 635 | failed | failed |
| Monorepo-style TypeScript app | 10.2 | 83.3 | 202 | 439 | 821 | 934 | 22.5 |
| date-fns | 12.7 | 85.5 | 177 | 208 | 675 | 938 | 29.5 |
| Zod | 14.1 | 82.8 | 169 | 214 | 652 | 775 | 32.4 |
| D3 | 14.5 | 86.5 | 166 | 214 | 656 | 698 | 33.5 |

HMR latency, from writing a change to a module that accepts it to the update notice (the kind of notice is in the second table):

| | Rathkit Pack | esbuild | rspack | Vite | webpack | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|
| TypeScript compiler | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| three.js | 0.8 | 56.4 | 28.2 | 1.9 | 41.6 | 7.0 | 4.1 |
| lodash-es | 0.7 | 41.8 | 30.7 | 2.1 | 74.5 | 10.1 † | 2.0 † |
| React + react-dom/server | 0.8 | 14.4 | 23.2 | 2.1 | 38.7 | 6.7 | 3.1 |
| rxjs | 0.9 | 19.5 | 22.9 | 2.0 | 40.2 | 8.1 | 3.6 |
| 1,500-module app | 1.8 | 474 | 43.0 | 3.0 | 197 | none | 12.5 |
| 500-module TypeScript app | 1.2 | 51.2 | 28.6 | 15.1 | 70.7 | 9.3 | 4.7 |
| Preact app (TSX) | 0.9 | 12.3 | 23.6 | 1.9 | 37.8 | 7.3 | 2.8 |
| Vue app (render functions) | 0.9 | 13.1 | 23.1 | 1.6 | 40.1 | 7.4 | 3.3 |
| Solid app (no JSX) | 0.9 | 13.7 | 21.8 | 1.7 | 39.3 | 7.1 | 2.8 |
| Svelte app (precompiled) | 0.9 | 18.7 | 23.4 | 1.9 | 42.1 | none | none |
| Monorepo-style TypeScript app | 0.9 | 23.6 | 32.0 | 4.2 | 63.3 | 9.4 | 3.9 |
| date-fns | 0.9 | 25.1 | 24.7 | 2.3 | 49.1 | 8.3 | 3.8 |
| Zod | 0.9 | 21.6 | 24.7 | 2.0 | 43.2 | 7.2 | 4.0 |
| D3 | 0.9 | 19.5 | 23.3 | 2.0 | 37.8 | 7.5 | 3.5 |

Notice kinds: Rathkit Pack hmr; esbuild change; rspack ok/warnings; Vite update; webpack ok/warnings; Parcel 2 update; Parcel 3 update. Without a development server: rolldown (no development server (the rolldown command line has none)); Rollup (no development server).

† The output does not run, or does not print (for a library, export) what the others do, so this time is not comparable with theirs.

Failed: 1,500-module app on Parcel 2 (Parcel 2 stops with an internal assertion error in its bundler); Svelte app (precompiled) on Parcel 2 (Parcel 2 needs the `buffer` polyfill package for a Node global that Svelte's server runtime uses, and package installs are off in the container); Svelte app (precompiled) on Parcel 3 (Parcel 3 needs the `buffer` polyfill package for a Node global that Svelte's server runtime uses, and package installs are off in the container).

Not measured: TypeScript compiler (the TypeScript compiler is a library for Node with no page to serve: it needs fs, path, os and other Node modules, which each tool would have to be set up to stub differently).

## Build plus type check (TypeScript workloads only; wall time and peak memory of every process of the setup)

500-module TypeScript app:

| Tool and setup | Build only (ms) | Build + check (ms) | The check adds (ms) | Memory build only (MB) | Memory build + check (MB) |
|---|---|---|---|---|---|
| `tsc --noEmit` alone | - | 719 | - | - | 239 |
| Rathkit Pack: no type checker | not measured | not measured | - | - | - |
| esbuild: esbuild, then `tsc --noEmit` | 54.5 | 776 | 721 | 52 | 238 |
| rolldown: rolldown, then `tsc --noEmit` | 145 | 861 | 716 | 149 | 235 |
| rspack: ts-checker-rspack-plugin (`async: false`) in the rspack build | 460 | 1032 | 572 | 159 | 471 |
| Vite: `tsc --noEmit`, then `vite build` (the starter template runs `tsc -b && vite build`) | 223 | 946 | 724 | 176 | 235 |
| webpack: fork-ts-checker-webpack-plugin (`async: false`) in the webpack build | 3832 | 4083 | 251 | 532 | 959 |
| Rollup: @rollup/plugin-typescript with checking on (its default), reading the project tsconfig | 2224 | 2421 | 197 | 525 | 525 |
| Parcel 2: Parcel 2, then `tsc --noEmit` | 1275 | 2007 | 732 | 549 | 548 |
| Parcel 3: Parcel 3, then `tsc --noEmit` | 67.7 | 801 | 733 | 71 | 238 |

Preact app (TSX):

| Tool and setup | Build only (ms) | Build + check (ms) | The check adds (ms) | Memory build only (MB) | Memory build + check (MB) |
|---|---|---|---|---|---|
| `tsc --noEmit` alone | - | 487 | - | - | 209 |
| Rathkit Pack: no type checker | not measured | not measured | - | - | - |
| esbuild: esbuild, then `tsc --noEmit` | 8.4 | 496 | 488 | 17 | 209 |
| rolldown: rolldown, then `tsc --noEmit` | 91.8 | 577 | 486 | 131 | 208 |
| rspack: ts-checker-rspack-plugin (`async: false`) in the rspack build | 109 | 763 | 654 | 116 | 394 |
| Vite: `tsc --noEmit`, then `vite build` (the starter template runs `tsc -b && vite build`) | 153 | 642 | 489 | 150 | 207 |
| webpack: fork-ts-checker-webpack-plugin (`async: false`) in the webpack build | 651 | 972 | 321 | 207 | 571 |
| Rollup: @rollup/plugin-typescript with checking on (its default), reading the project tsconfig | 914 | 1051 | 137 | 296 | 311 |
| Parcel 2: Parcel 2, then `tsc --noEmit` | 588 | 1062 | 474 | 338 | 338 |
| Parcel 3: Parcel 3, then `tsc --noEmit` | 14.7 | 502 | 487 | 48 | 209 |

Monorepo-style TypeScript app:

| Tool and setup | Build only (ms) | Build + check (ms) | The check adds (ms) | Memory build only (MB) | Memory build + check (MB) |
|---|---|---|---|---|---|
| `tsc --noEmit` alone | - | 721 | - | - | 231 |
| Rathkit Pack: no type checker | not measured | not measured | - | - | - |
| esbuild: esbuild, then `tsc --noEmit` | 19.4 | 743 | 724 | 32 | 232 |
| rolldown: rolldown, then `tsc --noEmit` | 101 | 820 | 719 | 149 | 234 |
| rspack: ts-checker-rspack-plugin (`async: false`) in the rspack build | 230 | 1015 | 784 | 146 | 449 |
| Vite: `tsc --noEmit`, then `vite build` (the starter template runs `tsc -b && vite build`) | 166 | 889 | 723 | 176 | 232 |
| webpack: fork-ts-checker-webpack-plugin (`async: false`) in the webpack build | 2599 | 2823 | 224 | 503 | 893 |
| Rollup: @rollup/plugin-typescript with checking on (its default), reading the project tsconfig | 1344 | 1623 | 279 | 390 | 421 |
| Parcel 2: Parcel 2, then `tsc --noEmit` | 844 | 1582 | 738 | 497 | 502 |
| Parcel 3: Parcel 3, then `tsc --noEmit` | 22.5 | 746 | 723 | 57 | 239 |
<!-- pack-bench:end -->

**About this run.** An earlier full run on the same day was not published. The benchmark had three faults that grew with the length of
a run: its own process became slower at starting programs, dead processes slowed the memory sampler beside the development servers,
and some servers were given ports that Node's `fetch` refuses to open. All three were fixed for every tool (pack-bench `bac3431`), and the whole
benchmark was run again.

**Earlier published runs** cannot be compared with this one case by case. Builds before 2026-12-24 used Pack's disk cache, which
made Pack look faster than a cold build is; rebuilds were looked at every 2 ms and included the time to read the output; and a server's
start was tried every 5 ms, not every 1 ms. Runs made before pack-bench `0e16149` also timed Parcel 3's minified rebuild without
minifying and a rebuild at the first sight of the change, and did not run rebuilt outputs.

Different tools pick different package entry points (rxjs has an ES and a CommonJS build), which moves sizes. A case is compared only
where the other tool's output did what the others do.

**Build time and memory:** in every comparable case (15 workloads, three modes) Rathkit Pack took less time and less peak memory than
each other tool. The closest minified cases are the TypeScript compiler against Bun (151.7 against 157.6 ms, 101.7 against 104.5 MB)
and, with a source map, the Preact app against Bun (6.9 against 7.1 ms).

**Output size, minified:** Pack's output is the smallest on all 15 workloads, in bytes and with gzip. Many of the margins are small: with
gzip the next tool is within 1% on six workloads (23 bytes on Zod, 7 on the monorepo-style app). With brotli Pack is the smallest on
11 of 15. The 1,500-module app is mostly code that nothing reads: Pack writes only its result (22 bytes), rspack 860 bytes, Rollup 2.7 KB and the others 79 KB or
more, so it weighs heavily in any average over the workloads. Without it, Rollup's minified output is on average 3.5% larger than
Pack's (2.1% with gzip), and Bun's and esbuild's 44 to 45% (39 to 41%).

**Output size, plain:** Pack's output is the smallest in bytes on 14 of 15 workloads, with gzip on 13 and with brotli on 12.

**Rebuild:** Pack's warm rebuild is 0.7 to 6.6 ms plain and 1.9 to 19.4 ms minified, and faster than every other tool's in every
comparable case. Parcel 3's plain output is not optimized or scope-hoisted, so its plain rebuild does less work. On Linux Pack hears of a change through the kernel's file events; on macOS and Windows it
polls, so these figures say nothing about those systems.

**Development server:** Pack started fastest on all 14 served workloads (7 to 114 ms) and its HMR latency is the lowest on all 14 (0.8 to
2.0 ms). The notices differ in kind (see the method). Vite does not bundle, so its start covers the modules of the page only because
the measurement asks for all of them. None of this was run in a browser. The TypeScript compiler has no development-server figure for
any tool, for the reason in the method.

**Build plus type check:** Rathkit Pack's own checker (`rkp check`, stage 1) is not measured in this table, so its row has no
figure. `tsc --noEmit` alone takes 0.48 to 0.72 s on these three workloads and 208 to 239 MB. Where a checker runs in the build,
the check adds time on top of the build for every tool; the rows show how much.

## Where another tool wins

Every kind of case in the run above in which another tool took less time or memory than Pack or wrote less, however small the difference (a tie
counts), with what is known about the reason and the issue that follows it.

| Where | Who is better | By how much | Reason | Issue |
|---|---|---|---|---|
| Style sheets, minified alone (not in the tables above; 156 real files, measured on 2026-12-27) | another tool on 4 files: 3 with gzip, 1 in bytes | a few bytes each | part of a `transition` list is dropped there, or the value of a custom property is rewritten: a page or a script can see both | [#366](https://github.com/rathkit/pack/issues/366), closed with these four as exceptions |
