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
- **Machine:** 11th Gen Intel(R) Core(TM) i7-11850H @ 2.50GHz (8 logical CPUs available to the container, cpuset 2-9), memory limit 12 GB, Linux 6.18.58.1-microsoft-standard-WSL2; WSL2, Docker Desktop 29.10.2, laptop on AC. The machine was idle: the load average was 0.03, 0.32, 0.42 before the run and 1.23, 1.2, 1.41 after it. Node 26.13.0; Rathkit Pack 0.8.0-beta.0 at commit `f83b39c` (release build, sha256 `6379c6bbcab0`); esbuild 0.28.2, rolldown 1.3.4, @rspack/core 2.3.4, Vite 8.4.0, webpack 5.113.0 (webpack-cli 7.3.1, swc-loader 0.2.7, @swc/core 1.16.22), Bun 1.5.0, Rollup 4.68.9 (node-resolve 16.0.3, commonjs 29.0.3, replace 6.0.3, typescript 12.3.1, terser 1.0.2), Parcel 2 2.16.4, Parcel 3 3.0.0-alpha.4 (an alpha), webpack-dev-server 6.1.0, @rspack/dev-server 2.2.2, TypeScript 5.9.3 (tsc), ts-checker-rspack-plugin 1.9.0, fork-ts-checker-webpack-plugin 9.2.0. Run on 2026-12-31 in the pack-bench container, bench commit `b6e6f31`, image `f655c9da810c`; tools started through their own executables; 21 timed runs, outputs on a RAM disk.

Reproduce: in [rathkit/pack-bench](https://github.com/rathkit/pack-bench) at commit `b6e6f31`, build Pack at commit `f83b39c` with `container/build-pack.sh`, then run `container/run.sh --pack-bin <that binary> -- --work /work --results /results/20261231T031708Z.json --tools rathkit,bun,esbuild,rolldown,rspack,vite,webpack,rollup,parcel2,parcel3 --runs 21 --rebuild --rebuild-modes plain,minify --dev --typecheck`.

## Time (median ms, lower is better)

Plain:

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 76 | 175 | 362 | 640 | 242 | 700 | 1230 | 7638 | 2264 | 610 |
| three.js | 17 | 30 | 60 | 137 | 125 | 193 | 567 | 2331 | 716 | 85 |
| lodash-es | 11 | 17 | 32 | 119 | 120 | 179 | 767 | 3547 | 1065 | 7 |
| React + react-dom/server | 8 | 12 | 17 | 102 | 93 | 164 | 405 | 2132 | 608 | 32 |
| rxjs | 6 | 12 | 20 | 113 | 102 | 162 | 581 | 2879 | 774 | 19 |
| 1,500-module app | 52 | 130 | 484 | 230 | 549 | 294 | 1848 | 5390 | failed | 183 |
| 500-module TypeScript app | 14 | 41 | 53 | 144 | 317 | 217 | 980 | 2136 | 1206 | 67 |
| Preact app (TSX) | 5 | 7 | 8 | 88 | 92 | 150 | 354 | 1854 | 561 | 12 |
| Vue app (render functions) | 9 | 24 | 40 | 149 | 115 | 168 | 605 | 2107 | 687 | 55 |
| Solid app (no JSX) | 6 | 10 | 13 | 92 | 96 | 150 | 379 | 1863 | 546 | 18 |
| Svelte app (precompiled) | 6 | 11 | 13 | 101 | 106 | 160 | 485 | 2197 | 620 | 18 |
| Monorepo-style TypeScript app | 6 | 11 | 19 | 100 | 138 | 164 | 686 | 1988 | 818 | 19 |
| date-fns | 8 | 13 | 25 | 101 | 112 | 166 | 489 | 4014 | 781 | 26 |
| Zod | 8 | 12 | 16 | 107 | 106 | 169 | 524 | 2284 | 630 | 24 |
| D3 | 8 | 14 | 22 | 110 | 102 | 172 | 504 | 2141 | 593 | 23 |

Minified:

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 151 | 161 | 371 | 872 | 1548 | 957 | 18961 | 27196 | 3641 | 1417 |
| three.js | 24 | 31 | 68 | 144 | 273 | 200 | 2487 | 3468 | 861 | 133 |
| lodash-es | 14 | 17 | 32 | 120 | 157 | 180 | 1486 | 4037 | 1115 | 7 |
| React + react-dom/server | 10 | 12 | 17 | 110 | 167 | 171 | 1478 | 2866 | 784 | 64 |
| rxjs | 8 | 12 | 20 | 116 | 152 | 161 | 1460 | 3101 | 815 | 25 |
| 1,500-module app | 55 | 128 | 485 | 226 | 745 | 295 | 4013 | 5494 | failed | 179 |
| 500-module TypeScript app | 17 | 42 | 53 | 143 | 453 | 218 | 3770 | 2885 | 1250 | 69 |
| Preact app (TSX) | 6 | 7 | 8 | 92 | 108 | 152 | 647 | 2082 | 566 | 15 |
| Vue app (render functions) | 15 | 24 | 44 | 169 | 332 | 178 | 3199 | 2661 | 891 | 91 |
| Solid app (no JSX) | 9 | 10 | 14 | 95 | 122 | 152 | 906 | 1966 | 582 | 29 |
| Svelte app (precompiled) | 8 | 11 | 14 | 102 | 129 | 161 | 950 | 2431 | 643 | 21 |
| Monorepo-style TypeScript app | 8 | 11 | 19 | 101 | 224 | 164 | 2572 | 2275 | 839 | 22 |
| date-fns | 10 | 13 | 25 | 105 | 125 | 165 | 776 | 4486 | 805 | 28 |
| Zod | 11 | 13 | 17 | 111 | 143 | 170 | 1235 | 2765 | 684 | 33 |
| D3 | 11 | 14 | 22 | 117 | 142 | 176 | 1273 | 2624 | 663 | 43 |

Minified with a source map:

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 169 | 197 | 534 | 962 | 1779 | 1040 | 20211 | 28326 | 4817 | 1505 |
| three.js | 27 | 34 | 84 | 155 | 313 | 214 | 2677 | 3596 | 1059 | 149 |
| lodash-es | 15 | 18 | 36 | 127 | 170 | 187 | 1565 | 4078 | 1175 | 7 |
| React + react-dom/server | 12 | 14 | 22 | 117 | 180 | 173 | 1573 | 2979 | 890 | 71 |
| rxjs | 9 | 13 | 26 | 120 | 165 | 160 | 1518 | 3116 | 853 | 26 |
| 1,500-module app | 55 | 132 | 493 | 238 | 766 | 306 | 4268 | 5477 | failed | 183 |
| 500-module TypeScript app | 20 | 44 | 58 | 149 | 504 | 220 | 3907 | 2966 | 1428 | 70 |
| Preact app (TSX) | 7 | 8 | 11 | 92 | 110 | 147 | 677 | 2106 | 598 | 16 |
| Vue app (render functions) | 16 | 27 | 86 | 180 | 373 | 185 | 3360 | 2737 | 1083 | 104 |
| Solid app (no JSX) | 9 | 11 | 15 | 97 | 128 | 159 | 960 | 1976 | 608 | 32 |
| Svelte app (precompiled) | 8 | 11 | 15 | 105 | 135 | 167 | 989 | 2455 | 678 | 22 |
| Monorepo-style TypeScript app | 9 | 12 | 21 | 104 | 248 | 163 | 2654 | 2318 | 893 | 23 |
| date-fns | 11 | 13 | 27 | 105 | 128 | 165 | 809 | 4523 | 810 | 29 |
| Zod | 12 | 14 | 19 | 115 | 150 | 169 | 1298 | 2809 | 734 | 39 |
| D3 | 13 | 15 | 24 | 116 | 153 | 173 | 1335 | 2667 | 719 | 47 |

Geometric mean of each tool's time relative to Rathkit Pack, over the workloads each tool built: plain, Bun 1.9x, esbuild 3.1x, rolldown 12.2x, rspack 12.7x, Vite 17.9x, webpack 57.6x, Rollup 249.3x, Parcel 2 80.8x, Parcel 3 3.2x;
minified, Bun 1.4x, esbuild 2.4x, rolldown 9.5x, rspack 15.5x, Vite 13.8x, webpack 129.6x, Rollup 236.4x, Parcel 2 66.6x, Parcel 3 3.3x;
minified with a map, Bun 1.4x, esbuild 2.6x, rolldown 9.0x, rspack 15.2x, Vite 12.8x, webpack 124.2x, Rollup 219.4x, Parcel 2 66.8x, Parcel 3 3.2x.

## Peak memory (MB, minified with a map)

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 109 | 142 | 265 | 422 | 410 | 407 | 2019 | 3061 | 1397 | 395 |
| three.js | 29 | 42 | 60 | 172 | 180 | 187 | 553 | 706 | 568 | 163 |
| lodash-es | 23 | 35 | 57 | 210 | 145 | 231 | 354 | 569 | 536 | 30 |
| React + react-dom/server | 20 | 25 | 29 | 153 | 130 | 173 | 334 | 584 | 510 | 187 |
| rxjs | 16 | 27 | 49 | 201 | 133 | 196 | 337 | 486 | 486 | 80 |
| 1,500-module app | 86 | 211 | 381 | 418 | 345 | 441 | 1100 | 806 | failed | 225 |
| 500-module TypeScript app | 28 | 35 | 55 | 155 | 179 | 182 | 562 | 586 | 576 | 75 |
| Preact app (TSX) | 12 | 18 | 20 | 136 | 115 | 154 | 210 | 440 | 349 | 59 |
| Vue app (render functions) | 20 | 41 | 88 | 244 | 176 | 172 | 559 | 572 | 596 | 209 |
| Solid app (no JSX) | 14 | 21 | 22 | 135 | 120 | 158 | 253 | 418 | 381 | 89 |
| Svelte app (precompiled) | 14 | 23 | 27 | 186 | 125 | 206 | 236 | 466 | 423 | 84 |
| Monorepo-style TypeScript app | 17 | 26 | 34 | 157 | 155 | 178 | 520 | 503 | 531 | 59 |
| date-fns | 17 | 27 | 42 | 179 | 124 | 199 | 205 | 743 | 512 | 75 |
| Zod | 21 | 32 | 42 | 203 | 135 | 218 | 296 | 551 | 459 | 133 |
| D3 | 20 | 32 | 41 | 206 | 134 | 228 | 291 | 553 | 453 | 153 |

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
| TypeScript compiler | 2.9 | 177 | 165 | 559 | 183 | 584 † | 700 | 3760 † | 51.7 | 6.2 |
| three.js | 1.6 | 44.9 | 109 | 70.2 | 59.2 | 76.9 | 170 | 383 | 20.5 | 6.9 |
| lodash-es | 3.1 | 27.6 | 91.1 | 44.4 | 61.2 | 48.1 | 235 | 207 | 46.7 † | 1.3 † |
| React + react-dom/server | 1.4 | 26.8 | 66.4 | 34.0 | 30.1 | 38.5 † | 86.1 | 144 | 16.3 | 5.2 |
| rxjs | 1.3 | 13.3 | 74.0 | 35.2 | 39.9 | 28.3 | 139 | 98.0 | 19.7 | 5.5 |
| 1,500-module app | 4.8 | 135 | 516 | 167 | 502 | 186 | 1130 | 1141 | failed | 12.1 |
| 500-module TypeScript app | 2.3 | 56.7 | 105 | 83.1 | 264 | 100 | 449 | 525 | 29.2 | 6.7 |
| Preact app (TSX) | 0.9 | 8.7 | 65.4 | 18.5 | 26.9 | 19.5 | 49.9 | 320 | 10.1 | 2.2 |
| Vue app (render functions) | 1.5 | 39.3 | 87.3 | 76.2 | 54.0 | 44.6 | 178 | 165 | 16.3 | 6.5 |
| Solid app (no JSX) | 1.1 | 24.9 | 71.1 | 24.0 | 30.6 | 26.4 | 73.4 | 40.7 † | 12.0 | 2.2 |
| Svelte app (precompiled) | 1.1 | 26.2 | 71.6 | 25.4 | 42.9 | 27.8 | 104 | 84.3 | 15.2 | 4.0 |
| Monorepo-style TypeScript app | 1.4 | 26.2 | 77.0 | 26.0 | 78.0 | 32.2 | 215 | 409 | 20.1 | 5.1 |
| date-fns | 1.3 | 15.0 | 78.6 | 25.8 | 48.1 | 31.9 | 97.0 | 92.9 | 16.4 | 5.5 |
| Zod | 1.4 | 27.3 | 74.5 | 30.5 | 42.5 | 32.7 | 134 | 201 | 15.2 | 6.1 |
| D3 | 1.3 | 14.1 | 75.2 | 34.0 | 35.6 | 36.8 | 109 | 198 | 13.1 | 5.4 |

Minified:

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 21.0 | 170 | 129 | 806 | 1452 | 821 † | 18305 | 23690 † | n/a | 1123 |
| three.js | 8.8 | 33.4 | 118 | 77.0 | 198 | 85.0 | 2026 | 1500 | n/a | 80.6 |
| lodash-es | 5.0 | 34.1 | 92.2 | 43.6 | 96.0 | 49.3 | 874 | 664 | n/a | 1.6 † |
| React + react-dom/server | 1.9 | 24.8 | 66.9 | 41.2 | 98.9 | 46.6 † | 1070 | 818 | n/a | 41.3 |
| rxjs | 2.6 | 13.4 | 73.9 | 40.2 | 88.5 | 27.6 | 978 | 299 | n/a | 10.3 |
| 1,500-module app | 14.7 | 125 | 520 | 165 | 671 | 188 | 3206 | 1294 | n/a | 43.4 |
| 500-module TypeScript app | 4.4 | 54.0 | 104 | 86.2 | 395 | 102 | 3235 | 1220 | n/a | 15.8 |
| Preact app (TSX) | 1.9 | 19.6 | 65.0 | 18.5 | 39.8 | 20.5 | 312 | 491 | n/a | 6.3 |
| Vue app (render functions) | 4.0 | 25.6 | 89.1 | 99.7 | 259 | 56.3 | 2673 | 666 | n/a | 55.8 |
| Solid app (no JSX) | 3.5 | 24.8 | 73.3 | 26.1 | 54.7 | 28.5 | 538 | 122 † | n/a | 15.7 |
| Svelte app (precompiled) | 2.8 | 28.1 | 71.0 | 29.2 | 61.9 | 29.4 | 534 | 289 | n/a | 7.2 |
| Monorepo-style TypeScript app | 2.5 | 11.6 | 78.3 | 27.8 | 164 | 34.3 | 2018 | 657 | n/a | 7.5 |
| date-fns | 3.4 | 27.7 | 77.3 | 30.4 | 58.5 | 31.2 | 351 | 296 | n/a | 6.4 |
| Zod | 3.0 | 26.2 | 73.7 | 34.7 | 75.4 | 35.6 | 783 | 649 | n/a | 15.3 |
| D3 | 4.8 | 13.7 | 71.9 | 37.0 | 75.9 | 40.8 | 870 | 637 | n/a | 22.2 |

Each tool runs in its own watch mode on a writable copy of the project, the first build is waited for, then one file of the project is changed 7 times (each change appends one statement), and the time from writing the file to the output file holding the statement is taken; the median of the 7 is shown.

† The output does not run, or does not print (for a library, export) what the others do, so this time is not comparable with theirs.

## First build in watch mode (median ms, lower is better)

From starting the tool in its watch mode to its first complete output; 7 times each, the tools in turn, each time on a new copy of the project.

Plain:

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 87.8 | 179 | 372 | 633 | 239 | 703 † | 1224 | 6787 † | 1883 | 591 |
| three.js | 19.6 | 32.8 | 71.3 | 132 | 117 | 193 | 560 | 1301 | 693 | 85.0 |
| lodash-es | 13.1 | 18.9 | 47.1 | 140 | 112 | 211 | 765 | 2506 | 1059 † | 7.0 † |
| React + react-dom/server | 8.0 | 13.0 | 26.9 | 96.6 | 84.6 | 155 † | 400 | 1061 | 600 | 35.0 |
| rxjs | 6.6 | 12.1 | 31.5 | 111 | 94.2 | 160 | 567 | 1791 | 712 | 20.4 |
| 1,500-module app | 54.6 | 144 | 509 | 288 | 555 | 365 | 1878 | 4915 | failed | 196 |
| 500-module TypeScript app | 16.5 | 44.6 | 64.8 | 160 | 317 | 237 | 981 | 1781 | 1173 | 72.9 |
| Preact app (TSX) | 4.8 | 7.4 | 11.4 | 79.6 | 81.7 | 140 | 343 | 790 | 565 | 10.7 |
| Vue app (render functions) | 10.6 | 28.9 | 54.8 | 146 | 108 | 165 | 592 | 1050 | 651 | 58.0 |
| Solid app (no JSX) | 5.7 | 10.5 | 18.4 | 86.0 | 85.6 | 145 | 373 | 764 † | 573 | 19.8 |
| Svelte app (precompiled) | 5.6 | 10.6 | 21.2 | 95.2 | 94.2 | 152 | 476 | 1117 | 622 | 18.5 |
| Monorepo-style TypeScript app | 7.0 | 11.5 | 27.9 | 104 | 128 | 163 | 669 | 1406 | 785 | 21.0 |
| date-fns | 7.3 | 13.3 | 33.6 | 107 | 99.4 | 169 | 488 | 2951 | 815 | 27.5 |
| Zod | 8.7 | 13.3 | 27.9 | 103 | 96.8 | 162 | 515 | 1215 | 640 | 26.0 |
| D3 | 8.9 | 13.0 | 32.3 | 101 | 89.6 | 162 | 499 | 1099 | 592 | 26.3 |

Minified:

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 155 | 158 | 383 | 847 | 1527 | 975 † | 19001 | 26753 † | n/a | 1430 |
| three.js | 24.6 | 30.0 | 76.0 | 136 | 263 | 198 | 2496 | 2452 | n/a | 130 |
| lodash-es | 14.8 | 17.3 | 45.9 | 146 | 149 | 207 | 1501 | 2977 | n/a | 6.2 † |
| React + react-dom/server | 9.7 | 11.5 | 24.2 | 102 | 154 | 162 † | 1476 | 1821 | n/a | 66.4 |
| rxjs | 8.3 | 11.9 | 30.4 | 119 | 141 | 162 | 1441 | 2007 | n/a | 24.6 |
| 1,500-module app | 59.2 | 142 | 514 | 285 | 747 | 364 | 4038 | 5000 | n/a | 188 |
| 500-module TypeScript app | 18.7 | 43.7 | 64.6 | 160 | 452 | 234 | 3829 | 2495 | n/a | 72.3 |
| Preact app (TSX) | 6.1 | 7.3 | 11.7 | 82.7 | 94.8 | 142 | 645 | 998 | n/a | 15.9 |
| Vue app (render functions) | 14.4 | 26.8 | 57.3 | 163 | 322 | 171 | 3185 | 1594 | n/a | 95.5 |
| Solid app (no JSX) | 8.2 | 10.0 | 19.0 | 86.9 | 109 | 146 | 900 | 869 † | n/a | 29.6 |
| Svelte app (precompiled) | 7.6 | 10.6 | 22.7 | 98.7 | 116 | 157 | 946 | 1353 | n/a | 19.3 |
| Monorepo-style TypeScript app | 8.3 | 10.9 | 29.8 | 102 | 219 | 164 | 2610 | 1712 | n/a | 22.3 |
| date-fns | 10.3 | 13.4 | 33.8 | 111 | 112 | 169 | 769 | 3157 | n/a | 27.4 |
| Zod | 11.4 | 11.8 | 28.4 | 104 | 132 | 165 | 1218 | 1707 | n/a | 33.8 |
| D3 | 11.5 | 13.4 | 32.5 | 108 | 130 | 170 | 1276 | 1560 | n/a | 40.5 |

## Development server: start and HMR latency (median ms, lower is better)

Start, until the page and every module it imports have been answered:

| | Rathkit Pack | esbuild | rspack | Vite | webpack | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|
| TypeScript compiler | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| three.js | 23.3 | 123 | 207 | 201 | 680 | 871 | 114 |
| lodash-es | 6.1 | 99.9 | 198 | 207 | 891 | 1205 † | 8.6 † |
| React + react-dom/server | 12.8 | 84.6 | 168 | 285 | 541 | 708 | 36.3 |
| rxjs | 8.1 | 82.4 | 159 | 275 | 565 | 822 | 17.0 |
| 1,500-module app | 60.7 | 553 | 430 | 1558 | 1777 | failed | 211 |
| 500-module TypeScript app | 15.8 | 117 | 338 | 721 | 1144 | 1328 | 73.1 |
| Preact app (TSX) | 7.2 | 66.7 | 156 | 272 | 524 | 657 | 15.0 |
| Vue app (render functions) | 13.8 | 87.3 | 175 | 272 | 585 | 667 | 45.0 |
| Solid app (no JSX) | 7.5 | 67.4 | 156 | 266 | 497 | 634 | 16.4 |
| Svelte app (precompiled) | 10.0 | 76.4 | 165 | 271 | 628 | failed | failed |
| Monorepo-style TypeScript app | 10.0 | 84.6 | 201 | 436 | 810 | 920 | 21.9 |
| date-fns | 12.8 | 86.6 | 172 | 205 | 662 | 926 | 30.2 |
| Zod | 14.2 | 82.3 | 166 | 210 | 643 | 761 | 31.7 |
| D3 | 14.3 | 87.3 | 164 | 210 | 646 | 698 | 32.9 |

HMR latency, from writing a change to a module that accepts it to the update notice (the kind of notice is in the second table):

| | Rathkit Pack | esbuild | rspack | Vite | webpack | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|
| TypeScript compiler | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| three.js | 0.8 | 56.3 | 27.5 | 2.0 | 39.8 | 7.1 | 4.0 |
| lodash-es | 0.8 | 39.4 | 29.1 | 2.1 | 76.9 | 11.2 † | 2.3 † |
| React + react-dom/server | 0.8 | 15.1 | 23.6 | 2.1 | 37.8 | 6.9 | 3.3 |
| rxjs | 0.9 | 19.9 | 23.4 | 2.0 | 39.9 | 8.2 | 2.9 |
| 1,500-module app | 1.7 | 476 | 48.3 | 3.1 | 193 | none | 12.6 |
| 500-module TypeScript app | 1.1 | 50.4 | 28.3 | 15.0 | 70.0 | 9.8 | 4.6 |
| Preact app (TSX) | 0.9 | 12.7 | 22.1 | 1.7 | 38.2 | 7.4 | 2.6 |
| Vue app (render functions) | 0.9 | 14.4 | 22.8 | 1.5 | 38.4 | 7.0 | 3.3 |
| Solid app (no JSX) | 0.9 | 13.7 | 21.9 | 1.5 | 38.4 | 6.9 | 2.6 |
| Svelte app (precompiled) | 0.9 | 19.1 | 23.3 | 1.9 | 40.4 | none | none |
| Monorepo-style TypeScript app | 0.9 | 23.8 | 29.6 | 4.1 | 63.5 | 8.6 | 3.9 |
| date-fns | 0.9 | 25.5 | 23.8 | 2.1 | 48.8 | 8.9 | 4.1 |
| Zod | 0.8 | 24.0 | 23.5 | 2.2 | 44.3 | 6.9 | 4.1 |
| D3 | 1.0 | 17.5 | 23.0 | 2.1 | 39.8 | 7.4 | 3.6 |

Notice kinds: Rathkit Pack hmr; esbuild change; rspack ok/warnings; Vite update; webpack ok/warnings; Parcel 2 update; Parcel 3 update. Without a development server: rolldown (no development server (the rolldown command line has none)); Rollup (no development server).

† The output does not run, or does not print (for a library, export) what the others do, so this time is not comparable with theirs.

Failed: 1,500-module app on Parcel 2 (Parcel 2 stops with an internal assertion error in its bundler); Svelte app (precompiled) on Parcel 2 (Parcel 2 needs the `buffer` polyfill package for a Node global that Svelte's server runtime uses, and package installs are off in the container); Svelte app (precompiled) on Parcel 3 (Parcel 3 needs the `buffer` polyfill package for a Node global that Svelte's server runtime uses, and package installs are off in the container).

Not measured: TypeScript compiler (the TypeScript compiler is a library for Node with no page to serve: it needs fs, path, os and other Node modules, which each tool would have to be set up to stub differently).

## Build plus type check (TypeScript workloads only; wall time and peak memory of every process of the setup)

500-module TypeScript app:

| Tool and setup | Build only (ms) | Build + check (ms) | The check adds (ms) | Memory build only (MB) | Memory build + check (MB) |
|---|---|---|---|---|---|
| `tsc --noEmit` alone | - | 714 | - | - | 238 |
| Rathkit Pack: no type checker | not measured | not measured | - | - | - |
| esbuild: esbuild, then `tsc --noEmit` | 53.9 | 765 | 711 | 52 | 238 |
| rolldown: rolldown, then `tsc --noEmit` | 144 | 850 | 706 | 149 | 238 |
| rspack: ts-checker-rspack-plugin (`async: false`) in the rspack build | 457 | 1016 | 559 | 160 | 464 |
| Vite: `tsc --noEmit`, then `vite build` (the starter template runs `tsc -b && vite build`) | 218 | 938 | 720 | 175 | 238 |
| webpack: fork-ts-checker-webpack-plugin (`async: false`) in the webpack build | 3786 | 3994 | 209 | 533 | 923 |
| Rollup: @rollup/plugin-typescript with checking on (its default), reading the project tsconfig | 2248 | 2382 | 134 | 524 | 524 |
| Parcel 2: Parcel 2, then `tsc --noEmit` | 1256 | 1976 | 720 | 547 | 549 |
| Parcel 3: Parcel 3, then `tsc --noEmit` | 68.6 | 788 | 720 | 73 | 235 |

Preact app (TSX):

| Tool and setup | Build only (ms) | Build + check (ms) | The check adds (ms) | Memory build only (MB) | Memory build + check (MB) |
|---|---|---|---|---|---|
| `tsc --noEmit` alone | - | 480 | - | - | 208 |
| Rathkit Pack: no type checker | not measured | not measured | - | - | - |
| esbuild: esbuild, then `tsc --noEmit` | 8.6 | 486 | 477 | 17 | 209 |
| rolldown: rolldown, then `tsc --noEmit` | 91.4 | 570 | 478 | 129 | 209 |
| rspack: ts-checker-rspack-plugin (`async: false`) in the rspack build | 106 | 753 | 646 | 116 | 395 |
| Vite: `tsc --noEmit`, then `vite build` (the starter template runs `tsc -b && vite build`) | 151 | 632 | 482 | 150 | 209 |
| webpack: fork-ts-checker-webpack-plugin (`async: false`) in the webpack build | 646 | 966 | 321 | 206 | 574 |
| Rollup: @rollup/plugin-typescript with checking on (its default), reading the project tsconfig | 901 | 1047 | 147 | 297 | 312 |
| Parcel 2: Parcel 2, then `tsc --noEmit` | 579 | 1069 | 490 | 338 | 338 |
| Parcel 3: Parcel 3, then `tsc --noEmit` | 14.4 | 495 | 480 | 48 | 209 |

Monorepo-style TypeScript app:

| Tool and setup | Build only (ms) | Build + check (ms) | The check adds (ms) | Memory build only (MB) | Memory build + check (MB) |
|---|---|---|---|---|---|
| `tsc --noEmit` alone | - | 709 | - | - | 232 |
| Rathkit Pack: no type checker | not measured | not measured | - | - | - |
| esbuild: esbuild, then `tsc --noEmit` | 20.0 | 732 | 712 | 32 | 232 |
| rolldown: rolldown, then `tsc --noEmit` | 98.7 | 810 | 711 | 150 | 238 |
| rspack: ts-checker-rspack-plugin (`async: false`) in the rspack build | 226 | 999 | 773 | 146 | 448 |
| Vite: `tsc --noEmit`, then `vite build` (the starter template runs `tsc -b && vite build`) | 164 | 876 | 712 | 176 | 232 |
| webpack: fork-ts-checker-webpack-plugin (`async: false`) in the webpack build | 2565 | 2786 | 222 | 504 | 894 |
| Rollup: @rollup/plugin-typescript with checking on (its default), reading the project tsconfig | 1334 | 1613 | 279 | 388 | 417 |
| Parcel 2: Parcel 2, then `tsc --noEmit` | 850 | 1570 | 719 | 499 | 501 |
| Parcel 3: Parcel 3, then `tsc --noEmit` | 22.8 | 736 | 714 | 57 | 232 |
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
