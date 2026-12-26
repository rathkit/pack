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
- **Machine:** 11th Gen Intel(R) Core(TM) i7-11850H @ 2.50GHz (8 logical CPUs available to the container, cpuset 2-9), memory limit 12 GB, Linux 6.18.58.1-microsoft-standard-WSL2; WSL2, Docker Desktop 29.10.1, laptop on AC. The machine was idle: the load average was 0.65, 0.96, 0.94 before the run and 1.41, 1.48, 1.79 after it. Node 26.13.0; Rathkit Pack 0.6.0-beta.0 at commit `bba5eb3` (release build, sha256 `63dbe71bbf51`); esbuild 0.28.2, rolldown 1.3.4, @rspack/core 2.3.4, Vite 8.4.0, webpack 5.113.0 (webpack-cli 7.3.1, swc-loader 0.2.7, @swc/core 1.16.22), Bun 1.5.0, Rollup 4.68.9 (node-resolve 16.0.3, commonjs 29.0.3, replace 6.0.3, typescript 12.3.1, terser 1.0.2), Parcel 2 2.16.4, Parcel 3 3.0.0-alpha.4 (an alpha), webpack-dev-server 6.1.0, @rspack/dev-server 2.2.2, TypeScript 5.9.3 (tsc), ts-checker-rspack-plugin 1.9.0, fork-ts-checker-webpack-plugin 9.2.0. Run on 2026-12-26 in the pack-bench container, bench commit `bac3431`, image `beb78e0647b2`; tools started through their own executables; 21 timed runs, outputs on a RAM disk.

Reproduce: in [rathkit/pack-bench](https://github.com/rathkit/pack-bench) at commit `bac3431`, build Pack at commit `bba5eb3` with `container/build-pack.sh`, then run `container/run.sh --pack-bin <that binary> -- --work /work --results /results/20261225T223453Z.json --tools rathkit,bun,esbuild,rolldown,rspack,vite,webpack,rollup,parcel2,parcel3 --runs 21 --rebuild --rebuild-modes plain,minify --dev --typecheck`.

## Time (median ms, lower is better)

Plain:

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 102 | 174 | 360 | 641 | 239 | 700 | 1226 | 7648 | 2253 | 597 |
| three.js | 19 | 30 | 60 | 136 | 124 | 193 | 570 | 2347 | 722 | 81 |
| lodash-es | 10 | 16 | 31 | 117 | 118 | 177 | 772 | 3575 | 1063 | 6 |
| React + react-dom/server | 8 | 12 | 17 | 103 | 91 | 164 | 408 | 2154 | 604 | 29 |
| rxjs | 6 | 12 | 19 | 109 | 101 | 160 | 582 | 2882 | 770 | 18 |
| 1,500-module app | 54 | 128 | 482 | 222 | 545 | 293 | 1863 | 5404 | failed | 176 |
| 500-module TypeScript app | 14 | 40 | 51 | 142 | 319 | 217 | 974 | 2151 | 1188 | 65 |
| Preact app (TSX) | 5 | 7 | 8 | 88 | 90 | 149 | 355 | 1886 | 560 | 10 |
| Vue app (render functions) | 9 | 24 | 40 | 149 | 114 | 168 | 610 | 2137 | 683 | 50 |
| Solid app (no JSX) | 6 | 9 | 13 | 91 | 95 | 150 | 378 | 1874 | 542 | 17 |
| Svelte app (precompiled) | 6 | 10 | 13 | 99 | 105 | 159 | 490 | 2219 | 610 | 16 |
| Monorepo-style TypeScript app | 6 | 11 | 18 | 97 | 136 | 163 | 692 | 2006 | 815 | 18 |
| date-fns | 8 | 12 | 25 | 100 | 111 | 164 | 491 | 4034 | 782 | 25 |
| Zod | 8 | 12 | 16 | 107 | 106 | 168 | 527 | 2298 | 628 | 23 |
| D3 | 9 | 13 | 21 | 110 | 99 | 172 | 505 | 2167 | 592 | 23 |

Minified:

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 152 | 158 | 366 | 863 | 1544 | 942 | 18680 | 27126 | 3617 | 1413 |
| three.js | 24 | 31 | 68 | 146 | 276 | 202 | 2531 | 3504 | 869 | 132 |
| lodash-es | 14 | 16 | 32 | 118 | 158 | 181 | 1506 | 4069 | 1108 | 6 |
| React + react-dom/server | 11 | 12 | 17 | 110 | 163 | 169 | 1484 | 2895 | 760 | 61 |
| rxjs | 8 | 12 | 19 | 114 | 150 | 161 | 1460 | 3120 | 808 | 24 |
| 1,500-module app | 58 | 124 | 491 | 223 | 749 | 295 | 4049 | 5475 | failed | 175 |
| 500-module TypeScript app | 18 | 40 | 53 | 143 | 457 | 218 | 3799 | 2899 | 1242 | 67 |
| Preact app (TSX) | 6 | 7 | 8 | 88 | 107 | 149 | 653 | 2100 | 577 | 13 |
| Vue app (render functions) | 14 | 24 | 43 | 168 | 329 | 176 | 3219 | 2683 | 891 | 90 |
| Solid app (no JSX) | 8 | 10 | 14 | 94 | 121 | 152 | 911 | 1990 | 579 | 28 |
| Svelte app (precompiled) | 8 | 10 | 13 | 100 | 128 | 160 | 956 | 2457 | 641 | 20 |
| Monorepo-style TypeScript app | 8 | 11 | 18 | 100 | 224 | 164 | 2606 | 2295 | 829 | 21 |
| date-fns | 10 | 13 | 25 | 102 | 124 | 163 | 777 | 4552 | 800 | 26 |
| Zod | 11 | 12 | 16 | 109 | 141 | 171 | 1243 | 2799 | 677 | 31 |
| D3 | 11 | 13 | 22 | 111 | 143 | 172 | 1295 | 2637 | 664 | 41 |

Minified with a source map:

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 169 | 192 | 529 | 957 | 1795 | 1031 | 19901 | 28170 | 4727 | 1501 |
| three.js | 27 | 34 | 84 | 157 | 316 | 213 | 2706 | 3619 | 1048 | 142 |
| lodash-es | 15 | 18 | 35 | 123 | 168 | 183 | 1573 | 4109 | 1160 | 6 |
| React + react-dom/server | 12 | 13 | 22 | 115 | 177 | 171 | 1566 | 2982 | 871 | 68 |
| rxjs | 8 | 13 | 26 | 120 | 162 | 159 | 1515 | 3126 | 849 | 25 |
| 1,500-module app | 58 | 130 | 498 | 231 | 770 | 305 | 4314 | 5506 | failed | 182 |
| 500-module TypeScript app | 20 | 42 | 56 | 147 | 504 | 219 | 3964 | 2985 | 1404 | 69 |
| Preact app (TSX) | 7 | 7 | 10 | 90 | 108 | 144 | 674 | 2115 | 591 | 15 |
| Vue app (render functions) | 15 | 27 | 86 | 181 | 374 | 184 | 3403 | 2770 | 1065 | 97 |
| Solid app (no JSX) | 9 | 10 | 15 | 98 | 126 | 155 | 960 | 2004 | 600 | 30 |
| Svelte app (precompiled) | 8 | 11 | 14 | 105 | 133 | 164 | 992 | 2455 | 668 | 20 |
| Monorepo-style TypeScript app | 9 | 11 | 20 | 98 | 244 | 161 | 2675 | 2315 | 891 | 22 |
| date-fns | 10 | 13 | 26 | 105 | 127 | 167 | 810 | 4537 | 827 | 27 |
| Zod | 12 | 13 | 19 | 112 | 149 | 168 | 1314 | 2834 | 725 | 36 |
| D3 | 12 | 14 | 23 | 117 | 149 | 173 | 1346 | 2678 | 711 | 46 |

Geometric mean of each tool's time relative to Rathkit Pack, over the workloads each tool built: plain, Bun 1.8x, esbuild 2.9x, rolldown 11.8x, rspack 12.3x, Vite 17.5x, webpack 56.9x, Rollup 247.1x, Parcel 2 79.2x, Parcel 3 3.0x;
minified, Bun 1.3x, esbuild 2.3x, rolldown 9.5x, rspack 15.6x, Vite 13.9x, webpack 132.0x, Rollup 241.0x, Parcel 2 67.4x, Parcel 3 3.2x;
minified with a map, Bun 1.3x, esbuild 2.5x, rolldown 9.1x, rspack 15.3x, Vite 12.9x, webpack 126.8x, Rollup 224.1x, Parcel 2 67.4x, Parcel 3 3.1x.

## Peak memory (MB, minified with a map)

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 114 | 145 | 265 | 422 | 397 | 416 | 2028 | 3053 | 1402 | 398 |
| three.js | 28 | 42 | 60 | 171 | 179 | 187 | 562 | 706 | 569 | 166 |
| lodash-es | 21 | 36 | 57 | 213 | 145 | 232 | 354 | 567 | 533 | 30 |
| React + react-dom/server | 19 | 26 | 29 | 152 | 128 | 172 | 335 | 586 | 507 | 178 |
| rxjs | 14 | 27 | 49 | 205 | 133 | 194 | 336 | 487 | 489 | 78 |
| 1,500-module app | 84 | 211 | 380 | 417 | 345 | 438 | 1098 | 806 | failed | 224 |
| 500-module TypeScript app | 26 | 35 | 55 | 154 | 178 | 179 | 563 | 585 | 580 | 75 |
| Preact app (TSX) | 11 | 18 | 20 | 132 | 115 | 152 | 208 | 438 | 348 | 59 |
| Vue app (render functions) | 18 | 42 | 88 | 239 | 174 | 174 | 560 | 576 | 596 | 213 |
| Solid app (no JSX) | 13 | 21 | 22 | 136 | 120 | 158 | 253 | 418 | 379 | 89 |
| Svelte app (precompiled) | 13 | 23 | 27 | 190 | 125 | 206 | 234 | 463 | 426 | 84 |
| Monorepo-style TypeScript app | 15 | 26 | 34 | 156 | 156 | 181 | 522 | 503 | 529 | 59 |
| date-fns | 15 | 28 | 42 | 181 | 124 | 199 | 204 | 735 | 547 | 77 |
| Zod | 20 | 32 | 42 | 199 | 135 | 220 | 295 | 548 | 460 | 133 |
| D3 | 19 | 32 | 42 | 212 | 134 | 226 | 290 | 552 | 451 | 153 |

## Output size (KB / gzip KB / brotli KB, minified)

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 3357 / 944 / 716 | 3576 / 1016 / 788 | 3515 / 1012 / 786 | 3470 / 969 / 729 | 3405 / 965 / 731 | 4381 / 1051 / 774 | 3467 / 959 / 724 | 3458 / 959 / 725 | 3406 / 965 / 731 | 3425 / 969 / 734 |
| three.js | 492 / 121 / 99 | 521 / 130 / 107 | 517 / 130 / 107 | 513 / 126 / 103 | 519 / 128 / 104 | 600 / 134 / 108 | 524 / 126 / 103 | 506 / 123 / 99 | 519 / 128 / 104 | 617 / 152 / 124 |
| lodash-es | 71 / 24 / 22 | 80 / 29 / 26 | 81 / 30 / 26 | 72 / 26 / 23 | 78 / 29 / 24 | 130 / 32 / 27 | 72 / 25 / 22 | 71 / 24 / 21 | 85 / 29 / 25 | 3 / 1 / 1 |
| React + react-dom/server | 218 / 65 / 38 | 220 / 66 / 37 | 229 / 69 / 39 | 228 / 68 / 40 | 225 / 68 / 39 | 275 / 71 / 40 | 226 / 68 / 40 | 227 / 67 / 40 | 583 / 175 / 78 | 585 / 176 / 80 |
| rxjs | 21 / 6 / 6 | 158 / 34 / 28 | 157 / 34 / 28 | 150 / 27 / 23 | 140 / 28 / 23 | 35 / 8 / 8 | 143 / 28 / 23 | 22 / 7 / 6 | 142 / 27 / 23 | 175 / 39 / 29 |
| 1,500-module app | 0 / 0 / 0 | 92 / 25 / 12 | 92 / 25 / 12 | 77 / 19 / 9 | 1 / 0 / 0 | 151 / 24 / 11 | 80 / 17 / 8 | 3 / 1 / 1 | failed | 406 / 67 / 45 |
| 500-module TypeScript app | 172 / 19 / 10 | 187 / 23 / 11 | 187 / 23 / 12 | 198 / 20 / 10 | 512 / 41 / 19 | 263 / 22 / 11 | 541 / 32 / 16 | 185 / 21 / 10 | 173 / 30 / 14 | 271 / 29 / 18 |
| Preact app (TSX) | 22 / 9 / 8 | 22 / 9 / 8 | 23 / 9 / 9 | 23 / 9 / 8 | 25 / 10 / 9 | 30 / 10 / 9 | 25 / 10 / 9 | 22 / 9 / 8 | 23 / 9 / 9 | 28 / 11 / 10 |
| Vue app (render functions) | 85 / 33 / 30 | 646 / 207 / 174 | 639 / 206 / 174 | 629 / 200 / 167 | 620 / 197 / 166 | 114 / 37 / 33 | 631 / 198 / 167 | 86 / 33 / 30 | 630 / 200 / 168 | 635 / 201 / 170 |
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
| TypeScript compiler | 3.3 | 176 | 164 | 568 | 175 | 591 † | 696 | 3921 † | 52.5 | 5.8 |
| three.js | 2.4 | 48.1 | 109 | 71.0 | 62.4 | 77.3 | 163 | 395 | 19.1 | 4.7 |
| lodash-es | 2.9 | 19.1 | 90.4 | 37.7 | 62.8 | 47.4 | 228 | 213 | 46.5 † | 1.3 † |
| React + react-dom/server | 1.0 | 12.3 | 64.6 | 33.6 | 29.8 | 38.6 † | 86.0 | 147 | 16.9 | 5.4 |
| rxjs | 1.3 | 25.2 | 71.2 | 35.3 | 36.7 | 26.3 | 144 | 100 | 19.3 | 5.0 |
| 1,500-module app | 6.6 | 124 | 511 | 163 | 505 | 187 | 1135 | 1160 | failed | 18.0 |
| 500-module TypeScript app | 2.3 | 56.9 | 102 | 80.6 | 265 | 100 | 459 | 513 | 28.7 | 6.1 |
| Preact app (TSX) | 0.7 | 7.7 | 64.7 | 18.6 | 26.1 | 21.6 | 54.2 | 315 | 10.9 | 2.2 |
| Vue app (render functions) | 2.0 | 28.8 | 87.2 | 79.2 | 49.1 | 45.2 | 176 | 162 | 17.4 | 5.5 |
| Solid app (no JSX) | 1.2 | 10.8 | 70.3 | 22.2 | 30.0 | 25.0 | 75.2 | 42.4 † | 11.7 | 2.3 |
| Svelte app (precompiled) | 0.9 | 11.5 | 70.2 | 26.7 | 40.9 | 26.9 | 111 | 86.2 | 16.1 | 4.9 |
| Monorepo-style TypeScript app | 1.4 | 23.8 | 76.1 | 24.6 | 78.8 | 32.9 | 224 | 397 | 19.8 | 2.8 |
| date-fns | 1.3 | 28.7 | 76.7 | 26.5 | 45.8 | 30.5 | 111 | 99.6 | 16.4 | 3.9 |
| Zod | 1.5 | 27.9 | 74.1 | 31.3 | 40.6 | 33.1 | 140 | 205 | 17.1 | 5.0 |
| D3 | 1.4 | 28.0 | 72.2 | 32.5 | 35.3 | 35.6 | 112 | 199 | 13.0 | 5.5 |

Minified:

| | Rathkit Pack | Bun | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 19.3 | 156 | 126 | 798 | 1467 | 833 † | 18551 | 23736 † | n/a | 1147 |
| three.js | 12.2 | 31.0 | 118 | 74.2 | 206 | 83.5 | 2070 | 1527 | n/a | 82.0 |
| lodash-es | 4.6 | 19.8 | 89.9 | 41.9 | 96.5 | 49.8 | 917 | 684 | n/a | 1.5 † |
| React + react-dom/server | 2.1 | 11.9 | 64.6 | 40.1 | 97.9 | 44.4 † | 1092 | 847 | n/a | 39.6 |
| rxjs | 2.6 | 27.1 | 72.1 | 42.8 | 83.5 | 28.0 | 958 | 309 | n/a | 10.8 |
| 1,500-module app | 16.7 | 121 | 543 | 163 | 663 | 189 | 3337 | 1215 | n/a | 44.8 |
| 500-module TypeScript app | 3.8 | 56.4 | 104 | 82.8 | 394 | 104 | 3171 | 1230 | n/a | 16.3 |
| Preact app (TSX) | 1.9 | 7.6 | 64.8 | 18.2 | 38.6 | 20.3 | 314 | 495 | n/a | 5.8 |
| Vue app (render functions) | 5.1 | 26.9 | 88.5 | 100 | 259 | 54.8 | 2739 | 696 | n/a | 55.5 |
| Solid app (no JSX) | 3.3 | 23.9 | 72.0 | 25.4 | 54.4 | 28.4 | 547 | 121 † | n/a | 15.4 |
| Svelte app (precompiled) | 2.6 | 25.0 | 72.3 | 24.7 | 61.1 | 27.0 | 529 | 288 | n/a | 7.0 |
| Monorepo-style TypeScript app | 2.3 | 23.7 | 76.4 | 26.6 | 166 | 33.1 | 2042 | 663 | n/a | 7.1 |
| date-fns | 3.7 | 27.2 | 75.7 | 27.7 | 57.6 | 30.4 | 356 | 308 | n/a | 5.9 |
| Zod | 3.0 | 27.1 | 73.8 | 33.2 | 75.0 | 34.4 | 785 | 659 | n/a | 17.4 |
| D3 | 5.0 | 28.2 | 72.1 | 36.7 | 75.4 | 39.9 | 840 | 642 | n/a | 23.6 |

Each tool runs in its own watch mode on a writable copy of the project, the first build is waited for, then one file of the project is changed 7 times (each change appends one statement), and the time from writing the file to the output file holding the statement is taken; the median of the 7 is shown.

† The output does not run, or does not print (for a library, export) what the others do, so this time is not comparable with theirs.

## Development server: start and HMR latency (median ms, lower is better)

Start, until the page and every module it imports have been answered:

| | Rathkit Pack | esbuild | rspack | Vite | webpack | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|
| TypeScript compiler | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| three.js | 33.1 | 123 | 206 | 200 | 682 | 880 | 113 |
| lodash-es | 6.9 | 97.9 | 196 | 206 | 897 | 1207 † | 8.1 † |
| React + react-dom/server | 19.0 | 83.1 | 168 | 282 | 545 | 705 | 36.8 |
| rxjs | 8.5 | 82.0 | 155 | 272 | 567 | 829 | 17.3 |
| 1,500-module app | 114 | 557 | 433 | 1545 | 1788 | failed | 209 |
| 500-module TypeScript app | 20.4 | 116 | 337 | 713 | 1139 | 1313 | 74.8 |
| Preact app (TSX) | 8.0 | 66.1 | 156 | 272 | 524 | 650 | 14.9 |
| Vue app (render functions) | 18.0 | 86.6 | 173 | 271 | 591 | 669 | 45.6 |
| Solid app (no JSX) | 8.3 | 66.3 | 155 | 261 | 498 | 633 | 15.6 |
| Svelte app (precompiled) | 11.9 | 75.1 | 164 | 269 | 633 | failed | failed |
| Monorepo-style TypeScript app | 11.2 | 82.4 | 198 | 441 | 813 | 905 | 22.6 |
| date-fns | 14.3 | 85.6 | 171 | 204 | 671 | 933 | 29.9 |
| Zod | 19.4 | 81.3 | 167 | 208 | 649 | 805 | 31.9 |
| D3 | 18.8 | 86.2 | 162 | 211 | 652 | 694 | 32.1 |

HMR latency, from writing a change to a module that accepts it to the update notice (the kind of notice is in the second table):

| | Rathkit Pack | esbuild | rspack | Vite | webpack | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|
| TypeScript compiler | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| three.js | 0.9 | 56.5 | 28.9 | 1.9 | 41.8 | 6.9 | 3.9 |
| lodash-es | 0.8 | 40.0 | 28.9 | 2.0 | 74.9 | 9.3 † | 2.1 † |
| React + react-dom/server | 0.9 | 13.7 | 23.6 | 2.1 | 36.0 | 6.7 | 3.2 |
| rxjs | 0.9 | 18.4 | 22.4 | 2.5 | 39.9 | 8.0 | 3.2 |
| 1,500-module app | 2.0 | 466 | 47.6 | 2.9 | 197 | none | 12.8 |
| 500-module TypeScript app | 1.3 | 53.0 | 27.3 | 15.0 | 68.3 | 9.5 | 4.9 |
| Preact app (TSX) | 0.9 | 12.8 | 21.8 | 1.7 | 38.7 | 7.6 | 2.7 |
| Vue app (render functions) | 1.0 | 13.3 | 22.0 | 1.6 | 38.5 | 7.1 | 3.1 |
| Solid app (no JSX) | 0.9 | 13.7 | 21.1 | 1.6 | 38.9 | 6.9 | 2.6 |
| Svelte app (precompiled) | 1.0 | 18.0 | 22.8 | 1.7 | 41.4 | none | none |
| Monorepo-style TypeScript app | 1.0 | 25.0 | 29.2 | 3.7 | 63.3 | 9.0 | 3.5 |
| date-fns | 0.9 | 23.9 | 24.1 | 2.1 | 48.8 | 8.7 | 3.9 |
| Zod | 1.0 | 22.2 | 23.8 | 2.1 | 44.7 | 7.2 | 4.0 |
| D3 | 1.0 | 18.5 | 23.0 | 2.0 | 37.5 | 7.6 | 3.7 |

Notice kinds: Rathkit Pack hmr; esbuild change; rspack ok/warnings; Vite update; webpack ok/warnings; Parcel 2 update; Parcel 3 update. Without a development server: rolldown (no development server (the rolldown command line has none)); Rollup (no development server).

† The output does not run, or does not print (for a library, export) what the others do, so this time is not comparable with theirs.

Failed: 1,500-module app on Parcel 2 (Parcel 2 stops with an internal assertion error in its bundler); Svelte app (precompiled) on Parcel 2 (Parcel 2 needs the `buffer` polyfill package for a Node global that Svelte's server runtime uses, and package installs are off in the container); Svelte app (precompiled) on Parcel 3 (Parcel 3 needs the `buffer` polyfill package for a Node global that Svelte's server runtime uses, and package installs are off in the container).

Not measured: TypeScript compiler (the TypeScript compiler is a library for Node with no page to serve: it needs fs, path, os and other Node modules, which each tool would have to be set up to stub differently).

## Build plus type check (TypeScript workloads only; wall time and peak memory of every process of the setup)

500-module TypeScript app:

| Tool and setup | Build only (ms) | Build + check (ms) | The check adds (ms) | Memory build only (MB) | Memory build + check (MB) |
|---|---|---|---|---|---|
| `tsc --noEmit` alone | - | 723 | - | - | 239 |
| Rathkit Pack: no type checker | not measured | not measured | - | - | - |
| esbuild: esbuild, then `tsc --noEmit` | 52.6 | 775 | 723 | 52 | 238 |
| rolldown: rolldown, then `tsc --noEmit` | 143 | 854 | 711 | 149 | 242 |
| rspack: ts-checker-rspack-plugin (`async: false`) in the rspack build | 457 | 1019 | 561 | 159 | 467 |
| Vite: `tsc --noEmit`, then `vite build` (the starter template runs `tsc -b && vite build`) | 219 | 932 | 713 | 176 | 241 |
| webpack: fork-ts-checker-webpack-plugin (`async: false`) in the webpack build | 3797 | 4037 | 241 | 532 | 923 |
| Rollup: @rollup/plugin-typescript with checking on (its default), reading the project tsconfig | 2229 | 2405 | 176 | 523 | 524 |
| Parcel 2: Parcel 2, then `tsc --noEmit` | 1238 | 1972 | 735 | 550 | 549 |
| Parcel 3: Parcel 3, then `tsc --noEmit` | 66.7 | 786 | 720 | 71 | 237 |

Preact app (TSX):

| Tool and setup | Build only (ms) | Build + check (ms) | The check adds (ms) | Memory build only (MB) | Memory build + check (MB) |
|---|---|---|---|---|---|
| `tsc --noEmit` alone | - | 484 | - | - | 208 |
| Rathkit Pack: no type checker | not measured | not measured | - | - | - |
| esbuild: esbuild, then `tsc --noEmit` | 8.5 | 493 | 485 | 17 | 208 |
| rolldown: rolldown, then `tsc --noEmit` | 88.8 | 573 | 484 | 130 | 209 |
| rspack: ts-checker-rspack-plugin (`async: false`) in the rspack build | 105 | 763 | 658 | 116 | 395 |
| Vite: `tsc --noEmit`, then `vite build` (the starter template runs `tsc -b && vite build`) | 149 | 636 | 486 | 149 | 208 |
| webpack: fork-ts-checker-webpack-plugin (`async: false`) in the webpack build | 651 | 971 | 320 | 206 | 571 |
| Rollup: @rollup/plugin-typescript with checking on (its default), reading the project tsconfig | 898 | 1056 | 158 | 297 | 314 |
| Parcel 2: Parcel 2, then `tsc --noEmit` | 568 | 1042 | 474 | 338 | 337 |
| Parcel 3: Parcel 3, then `tsc --noEmit` | 13.9 | 498 | 484 | 48 | 208 |

Monorepo-style TypeScript app:

| Tool and setup | Build only (ms) | Build + check (ms) | The check adds (ms) | Memory build only (MB) | Memory build + check (MB) |
|---|---|---|---|---|---|
| `tsc --noEmit` alone | - | 719 | - | - | 232 |
| Rathkit Pack: no type checker | not measured | not measured | - | - | - |
| esbuild: esbuild, then `tsc --noEmit` | 19.1 | 740 | 721 | 33 | 232 |
| rolldown: rolldown, then `tsc --noEmit` | 97.9 | 820 | 722 | 150 | 232 |
| rspack: ts-checker-rspack-plugin (`async: false`) in the rspack build | 226 | 1009 | 783 | 146 | 448 |
| Vite: `tsc --noEmit`, then `vite build` (the starter template runs `tsc -b && vite build`) | 163 | 880 | 717 | 176 | 232 |
| webpack: fork-ts-checker-webpack-plugin (`async: false`) in the webpack build | 2594 | 2813 | 219 | 502 | 892 |
| Rollup: @rollup/plugin-typescript with checking on (its default), reading the project tsconfig | 1345 | 1612 | 267 | 388 | 420 |
| Parcel 2: Parcel 2, then `tsc --noEmit` | 852 | 1562 | 709 | 494 | 502 |
| Parcel 3: Parcel 3, then `tsc --noEmit` | 23.3 | 735 | 711 | 61 | 232 |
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
| Output size, React, plain | rolldown | 1,305 bytes (0.3%); with gzip 2,184 (2.3%); with brotli 1,023 (2.1%) | not known | [#363](https://github.com/rathkit/pack/issues/363) |
| Output size, the Preact app, plain, compressed | Rollup | with gzip 14 bytes; with brotli 3 | not known | [#364](https://github.com/rathkit/pack/issues/364) |
| Output size, the monorepo-style app, plain, brotli | Rollup | a tie at 2,762 bytes | not known | [#364](https://github.com/rathkit/pack/issues/364) |
| Output size, minified, brotli: React, lodash-es, the monorepo-style app and Zod; with a source map also the Svelte app | Bun (React), Rollup (lodash-es, the monorepo-style app, Svelte), rspack (Zod); on the monorepo-style app Bun and Parcel 2 as well | 759, 191, 148 and 5 bytes; Svelte 6 bytes | Pack's rewrites are chosen by gzip size first | [#365](https://github.com/rathkit/pack/issues/365) |
| Style sheets, minified alone (not in the tables above; 156 real files, measured on 2026-12-24) | lightningcss on 2 files and esbuild on 2; with gzip lightningcss on 28 and esbuild on 3 | 5 and 13 bytes in all; with gzip 102 and 14 bytes in all | part of a `transition` list is dropped there, and values of custom properties are rewritten: both can be seen by a page or a script. With gzip the order of the declarations, which no one order wins | [#366](https://github.com/rathkit/pack/issues/366) |
| Memory in watch mode, the TypeScript compiler | Bun | plain 123 against 147 MB, minified 105 against 180 MB | Pack keeps modules, scans and minified pieces for the next rebuild; not measured by part | [#372](https://github.com/rathkit/pack/issues/372) |
| Memory in watch mode, three.js, minified | Bun | 34 against 45 MB | the same | [#372](https://github.com/rathkit/pack/issues/372) |
| Development server memory, the 1,500-module app | Parcel 3 | 119 against 230 MB | the server keeps what the next change is rebuilt from ([#204](https://github.com/rathkit/pack/issues/204) has the parts) | [#361](https://github.com/rathkit/pack/issues/361) |
| Development server memory, three.js | esbuild | 47.6 against 49.7 MB | not known | [#362](https://github.com/rathkit/pack/issues/362) |
