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
- **Machine:** 11th Gen Intel(R) Core(TM) i7-11850H @ 2.50GHz (8 logical CPUs available to the container, cpuset 2-9), memory limit 12 GB, Linux 6.18.58.1-microsoft-standard-WSL2; WSL2, Docker Desktop 29.10.2, laptop on AC. The machine was idle: the load average was 0.13, 0.41, 0.49 before the run and 1.2, 1.86, 2.09 after it. Node 26.13.0; Rathkit Pack 0.7.0-beta.0 at commit `b18a527` (release build, sha256 `95d77772f1ac`); esbuild 0.28.2, rolldown 1.3.4, @rspack/core 2.3.4, Vite 8.4.0, webpack 5.113.0 (webpack-cli 7.3.1, swc-loader 0.2.7, @swc/core 1.16.22), Bun 1.5.0, Rollup 4.68.9 (node-resolve 16.0.3, commonjs 29.0.3, replace 6.0.3, typescript 12.3.1, terser 1.0.2), Parcel 2 2.16.4, Parcel 3 3.0.0-alpha.4 (an alpha), webpack-dev-server 6.1.0, @rspack/dev-server 2.2.2, TypeScript 5.9.3 (tsc), ts-checker-rspack-plugin 1.9.0, fork-ts-checker-webpack-plugin 9.2.0. Run on 2026-12-30 in the pack-bench container, bench commit `28a43bb`, image `9714e1bc169a`; tools started through their own executables; 21 timed runs, outputs on a RAM disk.

Reproduce: in [rathkit/pack-bench](https://github.com/rathkit/pack-bench) at commit `28a43bb`, build Pack at commit `b18a527` with `container/build-pack.sh`, then run `container/run.sh --pack-bin <that binary> -- --work /work --results /results/20261230T033602Z.json --tools rathkit,bun,esbuild,rolldown,rspack,vite,webpack,rollup,parcel2,parcel3 --runs 21 --rebuild --rebuild-modes plain,minify --dev --typecheck`.

## Time (median ms, lower is better)

Plain:

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 77 | 173 | 366 | 634 | 244 | 709 | 1250 | 7760 | 2332 | 611 |
| three.js | 17 | 30 | 60 | 136 | 125 | 197 | 571 | 2372 | 728 | 86 |
| lodash-es | 10 | 17 | 32 | 122 | 122 | 182 | 785 | 3606 | 1083 | 7 |
| React + react-dom/server | 8 | 12 | 17 | 105 | 94 | 166 | 407 | 2164 | 613 | 31 |
| rxjs | 6 | 12 | 19 | 112 | 104 | 162 | 586 | 2889 | 774 | 18 |
| 1,500-module app | 51 | 132 | 487 | 232 | 549 | 295 | 1894 | 5427 | failed | 182 |
| 500-module TypeScript app | 14 | 41 | 52 | 145 | 318 | 222 | 994 | 2175 | 1228 | 67 |
| Preact app (TSX) | 5 | 7 | 8 | 88 | 93 | 154 | 360 | 1881 | 570 | 11 |
| Vue app (render functions) | 9 | 25 | 40 | 148 | 116 | 170 | 611 | 2143 | 694 | 55 |
| Solid app (no JSX) | 6 | 10 | 13 | 96 | 97 | 154 | 383 | 1875 | 556 | 17 |
| Svelte app (precompiled) | 6 | 11 | 13 | 105 | 107 | 162 | 490 | 2243 | 621 | 18 |
| Monorepo-style TypeScript app | 6 | 11 | 19 | 100 | 138 | 165 | 698 | 2008 | 830 | 19 |
| date-fns | 8 | 13 | 25 | 104 | 114 | 166 | 500 | 4086 | 801 | 27 |
| Zod | 8 | 13 | 16 | 112 | 108 | 172 | 529 | 2310 | 636 | 24 |
| D3 | 8 | 13 | 21 | 113 | 103 | 175 | 507 | 2176 | 603 | 24 |

Minified:

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 152 | 162 | 371 | 870 | 1586 | 956 | 18956 | 27453 | 3711 | 1411 |
| three.js | 24 | 31 | 68 | 146 | 279 | 204 | 2538 | 3539 | 873 | 132 |
| lodash-es | 14 | 17 | 32 | 122 | 158 | 184 | 1511 | 4083 | 1133 | 7 |
| React + react-dom/server | 11 | 12 | 17 | 112 | 168 | 173 | 1492 | 2917 | 793 | 65 |
| rxjs | 8 | 12 | 20 | 120 | 154 | 165 | 1468 | 3122 | 818 | 24 |
| 1,500-module app | 55 | 128 | 492 | 228 | 759 | 302 | 4109 | 5507 | failed | 178 |
| 500-module TypeScript app | 17 | 42 | 54 | 145 | 458 | 223 | 3847 | 2919 | 1276 | 68 |
| Preact app (TSX) | 6 | 7 | 8 | 91 | 108 | 153 | 654 | 2110 | 585 | 14 |
| Vue app (render functions) | 14 | 24 | 43 | 170 | 332 | 179 | 3238 | 2716 | 900 | 91 |
| Solid app (no JSX) | 9 | 10 | 14 | 97 | 124 | 156 | 918 | 2007 | 595 | 29 |
| Svelte app (precompiled) | 8 | 11 | 13 | 105 | 131 | 163 | 959 | 2466 | 651 | 21 |
| Monorepo-style TypeScript app | 8 | 11 | 19 | 104 | 229 | 166 | 2602 | 2306 | 842 | 22 |
| date-fns | 10 | 13 | 26 | 107 | 128 | 167 | 785 | 4572 | 805 | 27 |
| Zod | 11 | 13 | 17 | 115 | 145 | 174 | 1260 | 2853 | 700 | 34 |
| D3 | 12 | 14 | 23 | 119 | 147 | 180 | 1301 | 2668 | 670 | 43 |

Minified with a source map:

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 169 | 198 | 532 | 960 | 1818 | 1023 | 19997 | 28413 | 4836 | 1517 |
| three.js | 27 | 34 | 85 | 158 | 314 | 217 | 2731 | 3648 | 1078 | 150 |
| lodash-es | 15 | 18 | 36 | 130 | 174 | 188 | 1578 | 4116 | 1186 | 7 |
| React + react-dom/server | 12 | 13 | 22 | 116 | 181 | 173 | 1580 | 2999 | 897 | 71 |
| rxjs | 9 | 13 | 26 | 125 | 167 | 162 | 1534 | 3152 | 881 | 26 |
| 1,500-module app | 55 | 135 | 504 | 240 | 772 | 309 | 4330 | 5516 | failed | 185 |
| 500-module TypeScript app | 19 | 43 | 57 | 148 | 507 | 224 | 3964 | 3017 | 1463 | 70 |
| Preact app (TSX) | 7 | 8 | 11 | 93 | 110 | 148 | 684 | 2127 | 601 | 15 |
| Vue app (render functions) | 16 | 28 | 86 | 183 | 378 | 188 | 3417 | 2792 | 1097 | 104 |
| Solid app (no JSX) | 9 | 11 | 16 | 100 | 128 | 161 | 973 | 2005 | 625 | 33 |
| Svelte app (precompiled) | 9 | 11 | 15 | 108 | 134 | 167 | 1002 | 2476 | 687 | 22 |
| Monorepo-style TypeScript app | 9 | 12 | 20 | 104 | 252 | 166 | 2692 | 2344 | 904 | 23 |
| date-fns | 11 | 14 | 27 | 111 | 130 | 166 | 820 | 4593 | 837 | 29 |
| Zod | 12 | 14 | 19 | 118 | 151 | 170 | 1322 | 2867 | 744 | 38 |
| D3 | 13 | 15 | 24 | 119 | 152 | 177 | 1345 | 2688 | 732 | 48 |

Geometric mean of each tool's time relative to Rathkit Pack, over the workloads each tool built: plain, Bun 1.9x, esbuild 3.0x, rolldown 12.4x, rspack 12.8x, Vite 18.2x, webpack 58.5x, Rollup 253.5x, Parcel 2 82.2x, Parcel 3 3.2x;
minified, Bun 1.4x, esbuild 2.3x, rolldown 9.7x, rspack 15.7x, Vite 14.0x, webpack 131.6x, Rollup 240.3x, Parcel 2 67.6x, Parcel 3 3.3x;
minified with a map, Bun 1.4x, esbuild 2.6x, rolldown 9.3x, rspack 15.4x, Vite 13.0x, webpack 126.6x, Rollup 223.6x, Parcel 2 68.4x, Parcel 3 3.3x.

## Peak memory (MB, minified with a map)

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 115 | 141 | 265 | 428 | 404 | 408 | 2026 | 3095 | 1400 | 394 |
| three.js | 30 | 42 | 60 | 171 | 178 | 185 | 562 | 706 | 567 | 173 |
| lodash-es | 23 | 36 | 57 | 210 | 146 | 228 | 356 | 568 | 535 | 30 |
| React + react-dom/server | 20 | 26 | 29 | 153 | 130 | 172 | 335 | 583 | 505 | 183 |
| rxjs | 15 | 27 | 49 | 198 | 134 | 195 | 337 | 485 | 486 | 78 |
| 1,500-module app | 86 | 211 | 381 | 417 | 345 | 452 | 1098 | 806 | failed | 224 |
| 500-module TypeScript app | 27 | 35 | 56 | 154 | 178 | 181 | 563 | 586 | 578 | 73 |
| Preact app (TSX) | 12 | 18 | 20 | 134 | 115 | 154 | 209 | 439 | 348 | 59 |
| Vue app (render functions) | 20 | 42 | 88 | 242 | 176 | 172 | 559 | 577 | 588 | 205 |
| Solid app (no JSX) | 14 | 21 | 22 | 138 | 120 | 159 | 253 | 418 | 382 | 87 |
| Svelte app (precompiled) | 14 | 23 | 27 | 182 | 124 | 202 | 235 | 466 | 428 | 84 |
| Monorepo-style TypeScript app | 17 | 26 | 34 | 154 | 157 | 180 | 521 | 504 | 529 | 57 |
| date-fns | 17 | 28 | 42 | 182 | 124 | 199 | 204 | 736 | 522 | 77 |
| Zod | 21 | 32 | 42 | 207 | 135 | 224 | 296 | 547 | 453 | 131 |
| D3 | 20 | 32 | 42 | 204 | 134 | 230 | 292 | 552 | 452 | 151 |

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
| TypeScript compiler | 3.1 | 189 | 165 | 562 | 179 | 588 † | 713 | 3836 † | 54.5 | 5.3 |
| three.js | 1.7 | 33.6 | 111 | 68.8 | 61.9 | 75.7 | 173 | 398 | 23.0 | 6.4 |
| lodash-es | 3.0 | 19.1 | 92.6 | 40.1 | 61.6 | 48.5 | 247 | 208 | 46.7 † | 1.3 † |
| React + react-dom/server | 1.5 | 25.5 | 67.3 | 35.5 | 30.5 | 40.0 † | 88.5 | 148 | 15.2 | 4.9 |
| rxjs | 1.2 | 13.2 | 74.1 | 33.2 | 39.4 | 27.8 | 152 | 103 | 18.9 | 2.9 |
| 1,500-module app | 5.0 | 138 | 549 | 164 | 515 | 189 | 1138 | 1167 | failed | 16.1 |
| 500-module TypeScript app | 2.5 | 60.1 | 104 | 82.5 | 267 | 103 | 453 | 520 | 30.4 | 6.2 |
| Preact app (TSX) | 0.7 | 21.3 | 64.9 | 18.6 | 27.6 | 21.4 | 50.7 | 317 | 11.8 | 2.2 |
| Vue app (render functions) | 1.4 | 41.8 | 85.5 | 77.5 | 51.8 | 45.4 | 182 | 164 | 18.8 | 6.3 |
| Solid app (no JSX) | 1.1 | 23.7 | 70.4 | 23.7 | 30.3 | 28.5 | 73.8 | 42.3 † | 12.2 | 2.3 |
| Svelte app (precompiled) | 1.0 | 23.8 | 70.2 | 25.8 | 42.5 | 29.8 | 110 | 88.7 | 14.8 | 2.9 |
| Monorepo-style TypeScript app | 1.3 | 13.2 | 76.3 | 27.8 | 79.2 | 32.3 | 221 | 411 | 22.8 | 4.3 |
| date-fns | 1.3 | 27.8 | 78.9 | 28.7 | 48.9 | 30.6 | 106 | 96.6 | 17.5 | 3.2 |
| Zod | 1.4 | 15.1 | 73.3 | 32.5 | 42.1 | 34.2 | 134 | 202 | 19.4 | 5.3 |
| D3 | 1.4 | 17.5 | 71.5 | 34.1 | 37.0 | 38.3 | 112 | 200 | 14.8 | 5.0 |

Minified:

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 21.5 | 170 | 124 | 815 | 1471 | 836 † | 18670 | 23893 † | n/a | 1120 |
| three.js | 9.0 | 42.7 | 119 | 78.2 | 205 | 86.3 | 2086 | 1531 | n/a | 82.7 |
| lodash-es | 4.7 | 19.6 | 93.0 | 43.2 | 95.1 | 49.4 | 898 | 681 | n/a | 1.6 † |
| React + react-dom/server | 1.9 | 24.8 | 64.8 | 42.0 | 97.9 | 48.1 † | 1089 | 844 | n/a | 41.3 |
| rxjs | 2.6 | 27.0 | 71.7 | 40.2 | 85.3 | 30.0 | 948 | 299 | n/a | 11.0 |
| 1,500-module app | 15.2 | 134 | 537 | 167 | 672 | 195 | 3255 | 1187 | n/a | 42.6 |
| 500-module TypeScript app | 4.4 | 56.3 | 105 | 86.6 | 396 | 108 | 3242 | 1259 | n/a | 15.6 |
| Preact app (TSX) | 1.9 | 8.1 | 65.0 | 18.3 | 39.7 | 20.8 | 326 | 500 | n/a | 6.1 |
| Vue app (render functions) | 3.9 | 38.7 | 87.7 | 97.1 | 264 | 58.3 | 2697 | 678 | n/a | 55.8 |
| Solid app (no JSX) | 3.2 | 24.8 | 72.9 | 26.0 | 53.7 | 28.9 | 548 | 121 † | n/a | 15.6 |
| Svelte app (precompiled) | 2.7 | 25.1 | 72.2 | 29.7 | 63.2 | 30.0 | 529 | 296 | n/a | 7.7 |
| Monorepo-style TypeScript app | 2.4 | 12.2 | 77.0 | 28.7 | 164 | 34.8 | 2039 | 675 | n/a | 7.4 |
| date-fns | 3.5 | 14.0 | 77.2 | 27.6 | 59.0 | 31.1 | 346 | 304 | n/a | 6.0 |
| Zod | 3.0 | 29.4 | 76.7 | 34.9 | 75.7 | 37.0 | 791 | 667 | n/a | 18.2 |
| D3 | 4.8 | 27.3 | 70.5 | 38.1 | 74.7 | 41.1 | 841 | 648 | n/a | 22.9 |

Each tool runs in its own watch mode on a writable copy of the project, the first build is waited for, then one file of the project is changed 7 times (each change appends one statement), and the time from writing the file to the output file holding the statement is taken; the median of the 7 is shown.

† The output does not run, or does not print (for a library, export) what the others do, so this time is not comparable with theirs.

## Development server: start and HMR latency (median ms, lower is better)

Start, until the page and every module it imports have been answered:

| | Rathkit Pack | esbuild | rspack | Vite | webpack | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|
| TypeScript compiler | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| three.js | 23.6 | 125 | 210 | 204 | 689 | 885 | 113 |
| lodash-es | 6.8 | 105 | 219 | 211 | 909 | 1222 † | 9.3 † |
| React + react-dom/server | 12.6 | 84.1 | 172 | 288 | 554 | 716 | 35.7 |
| rxjs | 8.4 | 81.7 | 160 | 277 | 571 | 836 | 17.9 |
| 1,500-module app | 63.0 | 560 | 440 | 1588 | 1815 | failed | 211 |
| 500-module TypeScript app | 15.8 | 118 | 342 | 726 | 1160 | 1362 | 73.2 |
| Preact app (TSX) | 6.9 | 67.0 | 157 | 277 | 531 | 658 | 15.1 |
| Vue app (render functions) | 13.8 | 86.8 | 176 | 275 | 593 | 702 | 45.3 |
| Solid app (no JSX) | 7.7 | 66.9 | 156 | 269 | 500 | 651 | 16.4 |
| Svelte app (precompiled) | 9.7 | 75.9 | 167 | 273 | 635 | failed | failed |
| Monorepo-style TypeScript app | 10.0 | 84.0 | 202 | 432 | 820 | 931 | 22.7 |
| date-fns | 12.4 | 86.9 | 175 | 208 | 674 | 936 | 30.0 |
| Zod | 14.4 | 82.3 | 170 | 213 | 653 | 783 | 32.4 |
| D3 | 14.6 | 86.9 | 167 | 214 | 655 | 704 | 33.8 |

HMR latency, from writing a change to a module that accepts it to the update notice (the kind of notice is in the second table):

| | Rathkit Pack | esbuild | rspack | Vite | webpack | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|
| TypeScript compiler | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| three.js | 0.8 | 56.5 | 28.4 | 2.0 | 45.1 | 7.0 | 4.5 |
| lodash-es | 0.8 | 40.3 | 31.3 | 2.3 | 73.4 | 10.1 † | 2.0 † |
| React + react-dom/server | 0.8 | 13.7 | 23.6 | 2.3 | 39.4 | 7.1 | 3.3 |
| rxjs | 0.9 | 19.1 | 23.3 | 2.0 | 40.3 | 8.2 | 3.3 |
| 1,500-module app | 1.7 | 473 | 46.0 | 3.0 | 203 | none | 12.6 |
| 500-module TypeScript app | 1.2 | 51.0 | 29.0 | 14.9 | 74.3 | 9.3 | 5.0 |
| Preact app (TSX) | 0.9 | 12.9 | 22.2 | 1.7 | 41.6 | 7.3 | 2.8 |
| Vue app (render functions) | 0.9 | 14.4 | 23.4 | 1.5 | 40.1 | 7.2 | 3.5 |
| Solid app (no JSX) | 0.9 | 14.3 | 21.4 | 1.6 | 39.2 | 7.0 | 2.8 |
| Svelte app (precompiled) | 0.9 | 18.8 | 23.9 | 1.8 | 41.6 | none | none |
| Monorepo-style TypeScript app | 1.0 | 24.5 | 30.5 | 4.1 | 66.1 | 9.6 | 4.2 |
| date-fns | 0.9 | 24.6 | 24.5 | 2.0 | 48.4 | 8.3 | 4.0 |
| Zod | 0.9 | 23.4 | 25.2 | 1.9 | 43.7 | 8.0 | 4.0 |
| D3 | 1.0 | 20.9 | 22.7 | 2.0 | 39.2 | 7.6 | 3.3 |

Notice kinds: Rathkit Pack hmr; esbuild change; rspack ok/warnings; Vite update; webpack ok/warnings; Parcel 2 update; Parcel 3 update. Without a development server: rolldown (no development server (the rolldown command line has none)); Rollup (no development server).

† The output does not run, or does not print (for a library, export) what the others do, so this time is not comparable with theirs.

Failed: 1,500-module app on Parcel 2 (Parcel 2 stops with an internal assertion error in its bundler); Svelte app (precompiled) on Parcel 2 (Parcel 2 needs the `buffer` polyfill package for a Node global that Svelte's server runtime uses, and package installs are off in the container); Svelte app (precompiled) on Parcel 3 (Parcel 3 needs the `buffer` polyfill package for a Node global that Svelte's server runtime uses, and package installs are off in the container).

Not measured: TypeScript compiler (the TypeScript compiler is a library for Node with no page to serve: it needs fs, path, os and other Node modules, which each tool would have to be set up to stub differently).

## Build plus type check (TypeScript workloads only; wall time and peak memory of every process of the setup)

500-module TypeScript app:

| Tool and setup | Build only (ms) | Build + check (ms) | The check adds (ms) | Memory build only (MB) | Memory build + check (MB) |
|---|---|---|---|---|---|
| `tsc --noEmit` alone | - | 726 | - | - | 239 |
| Rathkit Pack: no type checker | not measured | not measured | - | - | - |
| esbuild: esbuild, then `tsc --noEmit` | 53.7 | 778 | 724 | 52 | 239 |
| rolldown: rolldown, then `tsc --noEmit` | 146 | 869 | 723 | 161 | 237 |
| rspack: ts-checker-rspack-plugin (`async: false`) in the rspack build | 459 | 1028 | 570 | 160 | 468 |
| Vite: `tsc --noEmit`, then `vite build` (the starter template runs `tsc -b && vite build`) | 222 | 944 | 722 | 176 | 237 |
| webpack: fork-ts-checker-webpack-plugin (`async: false`) in the webpack build | 3842 | 4101 | 259 | 534 | 927 |
| Rollup: @rollup/plugin-typescript with checking on (its default), reading the project tsconfig | 2240 | 2419 | 180 | 523 | 524 |
| Parcel 2: Parcel 2, then `tsc --noEmit` | 1280 | 2021 | 740 | 545 | 546 |
| Parcel 3: Parcel 3, then `tsc --noEmit` | 68.2 | 793 | 725 | 69 | 240 |

Preact app (TSX):

| Tool and setup | Build only (ms) | Build + check (ms) | The check adds (ms) | Memory build only (MB) | Memory build + check (MB) |
|---|---|---|---|---|---|
| `tsc --noEmit` alone | - | 486 | - | - | 208 |
| Rathkit Pack: no type checker | not measured | not measured | - | - | - |
| esbuild: esbuild, then `tsc --noEmit` | 8.4 | 497 | 488 | 17 | 208 |
| rolldown: rolldown, then `tsc --noEmit` | 92.2 | 581 | 489 | 130 | 208 |
| rspack: ts-checker-rspack-plugin (`async: false`) in the rspack build | 108 | 766 | 658 | 116 | 394 |
| Vite: `tsc --noEmit`, then `vite build` (the starter template runs `tsc -b && vite build`) | 153 | 641 | 489 | 152 | 209 |
| webpack: fork-ts-checker-webpack-plugin (`async: false`) in the webpack build | 653 | 980 | 327 | 207 | 570 |
| Rollup: @rollup/plugin-typescript with checking on (its default), reading the project tsconfig | 907 | 1057 | 150 | 299 | 313 |
| Parcel 2: Parcel 2, then `tsc --noEmit` | 587 | 1078 | 491 | 338 | 338 |
| Parcel 3: Parcel 3, then `tsc --noEmit` | 15.4 | 504 | 489 | 48 | 209 |

Monorepo-style TypeScript app:

| Tool and setup | Build only (ms) | Build + check (ms) | The check adds (ms) | Memory build only (MB) | Memory build + check (MB) |
|---|---|---|---|---|---|
| `tsc --noEmit` alone | - | 721 | - | - | 236 |
| Rathkit Pack: no type checker | not measured | not measured | - | - | - |
| esbuild: esbuild, then `tsc --noEmit` | 19.2 | 739 | 720 | 32 | 232 |
| rolldown: rolldown, then `tsc --noEmit` | 102 | 823 | 721 | 149 | 232 |
| rspack: ts-checker-rspack-plugin (`async: false`) in the rspack build | 228 | 1011 | 783 | 146 | 448 |
| Vite: `tsc --noEmit`, then `vite build` (the starter template runs `tsc -b && vite build`) | 165 | 895 | 730 | 176 | 232 |
| webpack: fork-ts-checker-webpack-plugin (`async: false`) in the webpack build | 2621 | 2852 | 232 | 506 | 893 |
| Rollup: @rollup/plugin-typescript with checking on (its default), reading the project tsconfig | 1348 | 1622 | 274 | 389 | 423 |
| Parcel 2: Parcel 2, then `tsc --noEmit` | 852 | 1594 | 742 | 496 | 500 |
| Parcel 3: Parcel 3, then `tsc --noEmit` | 22.4 | 740 | 718 | 57 | 233 |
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
| The first build in watch mode, minified (in the results file, field `start` of `rebuild`; not in the tables above; one measurement per tool and workload) | Bun on 3 of 15 workloads: TypeScript compiler, Solid app, Zod | 155.3 ms and 157.7, 9.7 and 10.7, 14.8 and 15.7 | not known yet. In a run a day earlier it was 6 workloads (React, Solid, the monorepo-style app, date-fns, Zod, D3), so part of it is noise | [#416](https://github.com/rathkit/pack/issues/416) |
| The first build in watch mode, plain (as above) | Bun on 2 of 15 workloads: React, Solid app; esbuild and Parcel 3 on the Solid app | Bun 13.0 ms and 14.0, 10.7 and 19.7; esbuild 18.0 and Parcel 3 18.1, and 19.7 | not known yet; none a day earlier | [#416](https://github.com/rathkit/pack/issues/416) |
| Style sheets, minified alone (not in the tables above; 156 real files, measured on 2026-12-27) | another tool on 4 files: 3 with gzip, 1 in bytes | a few bytes each | part of a `transition` list is dropped there, or the value of a custom property is rewritten: a page or a script can see both | [#366](https://github.com/rathkit/pack/issues/366), closed with these four as exceptions |
