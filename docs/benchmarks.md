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
- **Machine:** 11th Gen Intel(R) Core(TM) i7-11850H @ 2.50GHz (8 logical CPUs available to the container, cpuset 2-9), memory limit 12 GB, Linux 6.18.58.1-microsoft-standard-WSL2; WSL2, Docker Desktop 29.9.3, laptop on AC. The machine was not idle: the load average was 1.63, 0.74, 0.32 before the run, so every figure is slower than on a quiet machine and the small gaps are noisy. Node 26.13.0; Rathkit Pack 0.5.0-beta.1 at commit `d628460` (release build, sha256 `bef184993a38`); esbuild 0.28.2, rolldown 1.3.4, @rspack/core 2.3.4, Vite 8.4.0, webpack 5.113.0 (webpack-cli 7.3.1, swc-loader 0.2.7, @swc/core 1.16.22), Rollup 4.68.9 (node-resolve 16.0.3, commonjs 29.0.3, replace 6.0.3, typescript 12.3.1, terser 1.0.2), Parcel 2 2.16.4, Parcel 3 3.0.0-alpha.4 (an alpha), webpack-dev-server 6.1.0, @rspack/dev-server 2.2.2, TypeScript 5.9.3 (tsc), ts-checker-rspack-plugin 1.9.0, fork-ts-checker-webpack-plugin 9.2.0. Run on 2026-12-07 in the pack-bench container, bench commit `924530d`, image `813dfab5984b`; tools started through their own executables; 7 timed runs, outputs on a RAM disk.

Reproduce: in [rathkit/pack-bench](https://github.com/rathkit/pack-bench) at commit `924530d`, build Pack at commit `d628460` with `container/build-pack.sh`, then run `container/run.sh --pack-bin <that binary> -- --work /work --results /results/20261207T122228Z.json --tools rathkit,esbuild,rolldown,rspack,vite,webpack,rollup,parcel2,parcel3 --rebuild --rebuild-modes plain,minify --dev --typecheck`.

## Time (median ms, lower is better)

Plain:

| | Rathkit Pack | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 187 | 346 | 633 | 236 | 695 | 1217 | 7809 | 2269 | 604 |
| three.js | 39 | 60 | 137 | 123 | 196 | 567 | 2321 | 721 | 83 |
| lodash-es | 19 | 33 | 117 | 125 | 178 | 756 | 3550 | 1065 | 8 |
| React + react-dom/server | 11 | 18 | 104 | 99 | 165 | 403 | 2109 | 603 | 32 |
| rxjs | 10 | 22 | 109 | 106 | 160 | 570 | 2873 | 754 | 20 |
| 1,500-module app | 67 | 485 | 218 | 552 | 289 | 1880 | 5411 | failed | 180 |
| 500-module TypeScript app | 23 | 55 | 140 | 318 | 218 | 973 | 2135 | 1184 | 71 |
| Preact app (TSX) | 5 | 9 | 90 | 93 | 151 | 353 | 1865 | 563 | 12 |
| Vue app (render functions) | 16 | 42 | 147 | 118 | 169 | 603 | 2128 | 683 | 51 |
| Solid app (no JSX) | 9 | 24 | 94 | 98 | 151 | 377 | 1853 | 546 | 17 |
| Svelte app (precompiled) | 10 | 15 | 105 | 109 | 159 | 488 | 2187 | 611 | 20 |
| Monorepo-style TypeScript app | 13 | 20 | 98 | 141 | 164 | 676 | 1957 | 825 | 20 |
| date-fns | 12 | 27 | 103 | 114 | 164 | 488 | 4065 | 781 | 28 |
| Zod | 12 | 17 | 111 | 111 | 169 | 516 | 2284 | 618 | 25 |
| D3 | 13 | 23 | 111 | 104 | 173 | 500 | 2137 | 604 | 26 |

Minified:

| | Rathkit Pack | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 270 | 368 | 866 | 1597 | 943 | 18451 | 27200 | 3670 | 1409 |
| three.js | 45 | 68 | 151 | 277 | 203 | 2513 | 3500 | 849 | 129 |
| lodash-es | 22 | 36 | 119 | 161 | 185 | 1501 | 4046 | 1125 | 7 |
| React + react-dom/server | 15 | 19 | 111 | 168 | 174 | 1465 | 2868 | 755 | 63 |
| rxjs | 13 | 22 | 116 | 153 | 162 | 1471 | 3102 | 824 | 26 |
| 1,500-module app | 72 | 484 | 217 | 749 | 291 | 4057 | 5466 | failed | 173 |
| 500-module TypeScript app | 27 | 54 | 148 | 460 | 221 | 3820 | 2887 | 1262 | 67 |
| Preact app (TSX) | 7 | 9 | 92 | 109 | 158 | 645 | 2079 | 562 | 15 |
| Vue app (render functions) | 21 | 45 | 169 | 338 | 187 | 3199 | 2653 | 885 | 92 |
| Solid app (no JSX) | 11 | 15 | 100 | 126 | 153 | 913 | 1980 | 580 | 30 |
| Svelte app (precompiled) | 11 | 15 | 101 | 131 | 159 | 951 | 2445 | 644 | 21 |
| Monorepo-style TypeScript app | 18 | 21 | 101 | 229 | 168 | 2584 | 2295 | 827 | 23 |
| date-fns | 14 | 27 | 101 | 127 | 167 | 776 | 4499 | 813 | 29 |
| Zod | 15 | 19 | 110 | 144 | 170 | 1254 | 2773 | 681 | 33 |
| D3 | 17 | 24 | 115 | 148 | 177 | 1289 | 2641 | 659 | 45 |

Minified with a source map:

| | Rathkit Pack | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 321 | 535 | 949 | 1770 | 1028 | 19750 | 27957 | 4795 | 1490 |
| three.js | 56 | 87 | 158 | 314 | 214 | 2705 | 3607 | 1055 | 142 |
| lodash-es | 29 | 39 | 129 | 175 | 187 | 1551 | 4086 | 1168 | 7 |
| React + react-dom/server | 21 | 24 | 114 | 181 | 172 | 1527 | 2954 | 871 | 72 |
| rxjs | 16 | 28 | 122 | 165 | 163 | 1516 | 3142 | 833 | 27 |
| 1,500-module app | 87 | 518 | 227 | 775 | 300 | 4231 | 5503 | failed | 179 |
| 500-module TypeScript app | 33 | 56 | 147 | 501 | 219 | 3941 | 2995 | 1438 | 71 |
| Preact app (TSX) | 8 | 11 | 92 | 110 | 147 | 675 | 2090 | 581 | 16 |
| Vue app (render functions) | 25 | 87 | 182 | 372 | 186 | 3380 | 2750 | 1066 | 99 |
| Solid app (no JSX) | 13 | 16 | 98 | 129 | 161 | 960 | 1989 | 599 | 32 |
| Svelte app (precompiled) | 12 | 16 | 107 | 137 | 170 | 989 | 2464 | 668 | 24 |
| Monorepo-style TypeScript app | 17 | 22 | 122 | 266 | 170 | 2663 | 2334 | 888 | 24 |
| date-fns | 15 | 29 | 107 | 128 | 167 | 813 | 4527 | 825 | 29 |
| Zod | 19 | 20 | 113 | 151 | 169 | 1299 | 2823 | 729 | 38 |
| D3 | 20 | 26 | 119 | 154 | 175 | 1338 | 2669 | 685 | 48 |

Geometric mean of each tool's time relative to Rathkit Pack, over the workloads each tool built: plain, esbuild 2.1x, rolldown 7.5x, rspack 8.0x, Vite 11.1x, webpack 35.5x, Rollup 154.5x, Parcel 2 49.1x, Parcel 3 2.1x;
minified, esbuild 1.7x, rolldown 6.4x, rspack 10.5x, Vite 9.3x, webpack 86.9x, Rollup 158.4x, Parcel 2 44.0x, Parcel 3 2.2x;
minified with a map, esbuild 1.7x, rolldown 5.6x, rspack 9.5x, Vite 7.9x, webpack 76.3x, Rollup 135.4x, Parcel 2 40.6x, Parcel 3 2.0x.

## Peak memory (MB, minified with a map)

| | Rathkit Pack | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 192 | 265 | 416 | 398 | 395 | 2019 | 3068 | 1403 | 393 |
| three.js | 43 | 60 | 172 | 177 | 185 | 531 | 708 | 566 | 169 |
| lodash-es | 22 | 56 | 216 | 145 | 231 | 358 | 564 | 539 | 29 |
| React + react-dom/server | 21 | 29 | 149 | 128 | 171 | 334 | 584 | 505 | 170 |
| rxjs | 12 | 49 | 195 | 133 | 190 | 337 | 483 | 488 | 76 |
| 1,500-module app | 96 | 381 | 411 | 344 | 438 | 1102 | 805 | failed | 224 |
| 500-module TypeScript app | 27 | 55 | 152 | 178 | 176 | 562 | 585 | 571 | 71 |
| Preact app (TSX) | 9 | 20 | 135 | 115 | 154 | 208 | 436 | 347 | 58 |
| Vue app (render functions) | 18 | 88 | 239 | 174 | 172 | 560 | 570 | 588 | 205 |
| Solid app (no JSX) | 12 | 22 | 137 | 120 | 156 | 252 | 418 | 377 | 87 |
| Svelte app (precompiled) | 11 | 27 | 183 | 124 | 202 | 235 | 464 | 421 | 84 |
| Monorepo-style TypeScript app | 14 | 34 | 155 | 155 | 178 | 520 | 503 | 524 | 57 |
| date-fns | 13 | 41 | 177 | 124 | 198 | 205 | 735 | 515 | 75 |
| Zod | 20 | 42 | 201 | 135 | 218 | 295 | 546 | 451 | 129 |
| D3 | 20 | 42 | 198 | 133 | 222 | 293 | 553 | 452 | 145 |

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
| TypeScript compiler | 69.9 | 169 | 567 | 184 | 588 † | 699 | 3699 † | 66.2 | 25.2 |
| three.js | 12.5 | 109 | 66.8 | 62.8 | 72.3 | 175 | 391 | 22.3 | 6.7 |
| lodash-es | 14.3 | 91.9 | 37.8 | 58.5 | 48.0 | 240 | 201 | 47.8 † | 3.3 † |
| React + react-dom/server | 8.5 | 65.9 | 36.1 | 29.8 | 37.0 † | 85.6 | 146 | 17.8 | 4.2 |
| rxjs | 6.9 | 72.1 | 36.2 | 39.3 | 28.1 | 144 | 97.8 | 19.6 | 5.4 |
| 1,500-module app | 39.9 | 517 | 163 | 499 | 184 | 1162 | 1135 | failed | 17.3 |
| 500-module TypeScript app | 15.6 | 102 | 79.3 | 256 | 99.4 | 448 | 512 | 30.9 | 6.3 |
| Preact app (TSX) | 3.0 | 65.1 | 18.9 | 28.1 | 22.1 | 55.9 | 310 | 12.5 | 2.7 |
| Vue app (render functions) | 8.7 | 88.1 | 78.3 | 50.0 | 45.1 | 185 | 164 | 21.7 | 6.1 |
| Solid app (no JSX) | 5.2 | 71.5 | 23.3 | 32.3 | 29.7 | 70.9 | 47.6 † | 14.3 | 3.0 |
| Svelte app (precompiled) | 5.4 | 69.1 | 24.8 | 40.8 | 29.5 | 103 | 87.4 | 19.8 | 3.3 |
| Monorepo-style TypeScript app | 8.3 | 75.5 | 27.2 | 81.2 | 32.0 | 220 | 413 | 25.2 | 3.1 |
| date-fns | 9.3 | 78.1 | 28.5 | 50.1 | 30.6 | 104 | 95.8 | 19.6 | 5.3 |
| Zod | 9.3 | 73.0 | 32.7 | 40.7 | 33.3 | 134 | 216 | 19.9 | 6.4 |
| D3 | 9.3 | 70.3 | 38.3 | 37.6 | 38.9 | 117 | 210 | 17.5 | 4.8 |

Minified:

| | Rathkit Pack | esbuild | rolldown | rspack | Vite | webpack | Rollup | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|---|---|
| TypeScript compiler | 67.5 | 125 | 796 | 1485 | 816 † | 18090 | 23187 † | n/a | 1113 |
| three.js | 16.2 | 116 | 74.4 | 202 | 82.4 | 1981 | 1490 | n/a | 78.4 |
| lodash-es | 17.2 | 90.9 | 43.5 | 94.2 | 47.5 | 907 | 667 | n/a | 2.4 † |
| React + react-dom/server | 9.4 | 64.0 | 42.9 | 98.8 | 46.2 † | 1080 | 821 | n/a | 40.6 |
| rxjs | 7.7 | 70.9 | 41.6 | 87.3 | 29.2 | 948 | 293 | n/a | 10.6 |
| 1,500-module app | 42.6 | 535 | 162 | 659 | 183 | 3242 | 1174 | n/a | 44.6 |
| 500-module TypeScript app | 19.3 | 105 | 82.1 | 391 | 100 | 3180 | 1223 | n/a | 15.6 |
| Preact app (TSX) | 4.4 | 65.0 | 19.5 | 39.7 | 21.9 | 298 | 491 | n/a | 7.6 |
| Vue app (render functions) | 9.7 | 89.1 | 99.7 | 266 | 57.5 | 2696 | 666 | n/a | 55.2 |
| Solid app (no JSX) | 6.8 | 72.0 | 26.2 | 56.5 | 29.4 | 537 | 121 † | n/a | 17.5 |
| Svelte app (precompiled) | 8.9 | 71.2 | 27.7 | 61.7 | 30.7 | 517 | 283 | n/a | 9.5 |
| Monorepo-style TypeScript app | 10.1 | 76.2 | 30.1 | 166 | 35.5 | 2026 | 661 | n/a | 10.2 |
| date-fns | 9.5 | 79.5 | 28.9 | 59.5 | 31.7 | 360 | 301 | n/a | 9.0 |
| Zod | 11.1 | 74.1 | 35.6 | 77.5 | 38.0 | 785 | 666 | n/a | 19.5 |
| D3 | 9.6 | 71.0 | 38.8 | 79.6 | 43.4 | 829 | 640 | n/a | 24.8 |

Each tool runs in its own watch mode on a writable copy of the project, the first build is waited for, then one file of the project is changed 7 times (each change appends one statement), and the time from writing the file to the output file holding the statement is taken; the median of the 7 is shown.

† The output does not run, or does not print (for a library, export) what the others do, so this time is not comparable with theirs.

## Development server: start and HMR latency (median ms, lower is better)

Start, until the page and every module it imports have been answered:

| | Rathkit Pack | esbuild | rspack | Vite | webpack | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|
| TypeScript compiler | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| three.js | 73.6 | 121 | 205 | 193 | 684 | 851 | 114 |
| lodash-es | 45.5 | 99.2 | 196 | 205 | 888 | 1179 † | 10.2 † |
| React + react-dom/server | 30.7 | 82.8 | 170 | 275 | 540 | 698 | 37.7 |
| rxjs | 37.1 | 81.9 | 158 | 264 | 566 | 830 | 18.2 |
| 1,500-module app | 306 | 566 | 439 | 1540 | 1792 | failed | 213 |
| 500-module TypeScript app | 46.3 | 117 | 341 | 727 | 1136 | 1307 | 74.4 |
| Preact app (TSX) | 18.0 | 67.4 | 159 | 267 | 519 | 648 | 17.3 |
| Vue app (render functions) | 30.4 | 89.0 | 173 | 268 | 590 | 674 | 47.8 |
| Solid app (no JSX) | 18.3 | 67.9 | 157 | 263 | 496 | 636 | 18.3 |
| Svelte app (precompiled) | 29.9 | 79.2 | 170 | 266 | 635 | failed | failed |
| Monorepo-style TypeScript app | 28.3 | 89.0 | 209 | 442 | 811 | 942 | 24.0 |
| date-fns | 29.9 | 91.1 | 180 | 202 | 676 | 941 | 30.9 |
| Zod | 41.8 | 85.4 | 172 | 205 | 650 | 773 | 34.0 |
| D3 | 41.2 | 91.1 | 170 | 212 | 656 | 731 | 33.0 |

HMR latency, from writing a change to a module that accepts it to the update notice (the kind of notice is in the second table):

| | Rathkit Pack | esbuild | rspack | Vite | webpack | Parcel 2 | Parcel 3 |
|---|---|---|---|---|---|---|---|
| TypeScript compiler | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| three.js | 19.4 | 55.6 | 28.6 | 1.8 | 39.6 | 6.9 | 3.9 |
| lodash-es | 21.2 | 38.1 | 30.0 | 2.1 | 78.2 | 10.2 † | 2.2 † |
| React + react-dom/server | 8.5 | 13.9 | 23.4 | 2.1 | 36.8 | 7.0 | 3.0 |
| rxjs | 9.8 | 18.3 | 22.2 | 1.9 | 40.2 | 8.0 | 2.9 |
| 1,500-module app | 134 | 468 | 47.8 | 3.0 | 198 | none | 12.1 |
| 500-module TypeScript app | 18.4 | 51.2 | 30.1 | 16.5 | 73.5 | 9.0 | 4.5 |
| Preact app (TSX) | 2.4 | 12.1 | 22.1 | 1.7 | 38.7 | 7.5 | 2.9 |
| Vue app (render functions) | 8.9 | 13.6 | 23.8 | 1.4 | 40.1 | 9.0 | 3.8 |
| Solid app (no JSX) | 3.1 | 14.7 | 22.0 | 1.4 | 39.3 | 8.5 | 4.2 |
| Svelte app (precompiled) | 7.7 | 18.0 | 23.8 | 1.6 | 40.8 | none | none |
| Monorepo-style TypeScript app | 9.6 | 25.2 | 29.5 | 4.4 | 67.5 | 9.6 | 4.8 |
| date-fns | 10.1 | 26.6 | 26.4 | 3.6 | 49.9 | 8.7 | 4.2 |
| Zod | 12.8 | 22.8 | 22.8 | 3.8 | 46.3 | 9.0 | 6.6 |
| D3 | 13.1 | 19.7 | 23.0 | 1.8 | 38.0 | 9.4 | 6.5 |

Notice kinds: Rathkit Pack hmr; esbuild change; rspack ok/warnings; Vite update; webpack ok/warnings; Parcel 2 update; Parcel 3 update. Without a development server: rolldown (no development server (the rolldown command line has none)); Rollup (no development server).

† The output does not run, or does not print (for a library, export) what the others do, so this time is not comparable with theirs.

Failed: 1,500-module app on Parcel 2 (Parcel 2 stops with an internal assertion error in its bundler); Svelte app (precompiled) on Parcel 2 (Parcel 2 needs the `buffer` polyfill package for a Node global that Svelte's server runtime uses, and package installs are off in the container); Svelte app (precompiled) on Parcel 3 (Parcel 3 needs the `buffer` polyfill package for a Node global that Svelte's server runtime uses, and package installs are off in the container).

Not measured: TypeScript compiler (the TypeScript compiler is a library for Node with no page to serve: it needs fs, path, os and other Node modules, which each tool would have to be set up to stub differently).

## Build plus type check (TypeScript workloads only; wall time and peak memory of every process of the setup)

500-module TypeScript app:

| Tool and setup | Build only (ms) | Build + check (ms) | The check adds (ms) | Memory build only (MB) | Memory build + check (MB) |
|---|---|---|---|---|---|
| `tsc --noEmit` alone | - | 731 | - | - | 240 |
| Rathkit Pack: no type checker | not measured | not measured | - | - | - |
| esbuild: esbuild, then `tsc --noEmit` | 65.0 | 800 | 735 | 52 | 232 |
| rolldown: rolldown, then `tsc --noEmit` | 156 | 891 | 735 | 150 | 242 |
| rspack: ts-checker-rspack-plugin (`async: false`) in the rspack build | 472 | 1038 | 566 | 159 | 460 |
| Vite: `tsc --noEmit`, then `vite build` (the starter template runs `tsc -b && vite build`) | 237 | 979 | 742 | 177 | 239 |
| webpack: fork-ts-checker-webpack-plugin (`async: false`) in the webpack build | 3839 | 4060 | 221 | 532 | 920 |
| Rollup: @rollup/plugin-typescript with checking on (its default), reading the project tsconfig | 2224 | 2416 | 192 | 522 | 523 |
| Parcel 2: Parcel 2, then `tsc --noEmit` | 1286 | 2026 | 740 | 539 | 538 |
| Parcel 3: Parcel 3, then `tsc --noEmit` | 81.1 | 816 | 735 | 69 | 237 |

Preact app (TSX):

| Tool and setup | Build only (ms) | Build + check (ms) | The check adds (ms) | Memory build only (MB) | Memory build + check (MB) |
|---|---|---|---|---|---|
| `tsc --noEmit` alone | - | 494 | - | - | 208 |
| Rathkit Pack: no type checker | not measured | not measured | - | - | - |
| esbuild: esbuild, then `tsc --noEmit` | 21.4 | 515 | 493 | 17 | 209 |
| rolldown: rolldown, then `tsc --noEmit` | 101 | 600 | 498 | 130 | 208 |
| rspack: ts-checker-rspack-plugin (`async: false`) in the rspack build | 121 | 781 | 660 | 116 | 393 |
| Vite: `tsc --noEmit`, then `vite build` (the starter template runs `tsc -b && vite build`) | 163 | 667 | 504 | 153 | 208 |
| webpack: fork-ts-checker-webpack-plugin (`async: false`) in the webpack build | 672 | 991 | 319 | 205 | 567 |
| Rollup: @rollup/plugin-typescript with checking on (its default), reading the project tsconfig | 932 | 1071 | 139 | 297 | 311 |
| Parcel 2: Parcel 2, then `tsc --noEmit` | 596 | 1101 | 505 | 335 | 335 |
| Parcel 3: Parcel 3, then `tsc --noEmit` | 27.9 | 526 | 498 | 48 | 209 |

Monorepo-style TypeScript app:

| Tool and setup | Build only (ms) | Build + check (ms) | The check adds (ms) | Memory build only (MB) | Memory build + check (MB) |
|---|---|---|---|---|---|
| `tsc --noEmit` alone | - | 735 | - | - | 231 |
| Rathkit Pack: no type checker | not measured | not measured | - | - | - |
| esbuild: esbuild, then `tsc --noEmit` | 40.0 | 781 | 741 | 32 | 231 |
| rolldown: rolldown, then `tsc --noEmit` | 118 | 861 | 743 | 149 | 231 |
| rspack: ts-checker-rspack-plugin (`async: false`) in the rspack build | 247 | 1041 | 793 | 145 | 448 |
| Vite: `tsc --noEmit`, then `vite build` (the starter template runs `tsc -b && vite build`) | 187 | 926 | 740 | 172 | 232 |
| webpack: fork-ts-checker-webpack-plugin (`async: false`) in the webpack build | 2655 | 2839 | 184 | 502 | 892 |
| Rollup: @rollup/plugin-typescript with checking on (its default), reading the project tsconfig | 1380 | 1663 | 283 | 387 | 425 |
| Parcel 2: Parcel 2, then `tsc --noEmit` | 874 | 1622 | 748 | 497 | 489 |
| Parcel 3: Parcel 3, then `tsc --noEmit` | 45.0 | 795 | 750 | 57 | 232 |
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

**Rebuild:** Pack's warm rebuild is 3.0 to 69.9 ms plain and 4.4 to 67.5 ms minified, and is faster than esbuild's, rolldown's,
rspack's, Vite's, webpack's and Rollup's in every comparable case, and than Parcel 2's in every one but the plain TypeScript
compiler (Parcel 2 66.2 against Pack's 69.9 ms). Against Parcel 3, plain, Parcel 3 is faster on all 14 comparable workloads
(2.7 to 25.2 ms against Pack's 3.0 to 69.9); its plain output is not optimized or scope-hoisted and
is 1.2 to 55 times the size of Pack's on those workloads. Minified, Pack is faster on 12 of the 14; Parcel 3 is faster on the
500-module TypeScript app (15.6 against 19.3 ms) and on date-fns (9.0 against 9.5 ms). Some minified leads are small (the
monorepo-style app 10.1 against 10.2 ms, the 1,500-module app 42.6 against 44.6 ms). On Linux Pack hears of a change through the kernel's file events; on macOS and Windows it
polls, so these figures say nothing about those systems.

**Development server:** Pack started fastest on 7 of the 14 served workloads; on the Solid app it tied with Parcel 3 (18.3 ms
each, which is not a first place), and Parcel 3 was faster on rxjs, the 1,500-module app, the Preact app, the monorepo-style app,
Zod and D3. Its HMR latency is 2.4 to 134.3 ms. It is
lower than esbuild's (a live-reload signal, not HMR) and webpack's on all 14, and than rspack's on 13 (rspack is faster on the
1,500-module app). It is higher than Vite's on all 14 (Vite 1.4 to 16.5 ms), than Parcel 3's on 10 of the 12 comparable ones and
than Parcel 2's on 8 of 11. Vite does not bundle, so its start covers the modules of the page only because the measurement asks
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
| Style sheets, minified alone (not in the tables above; 156 real files) | lightningcss on 2 files and esbuild on 2; with gzip lightningcss on 28 and esbuild on 3 | 5 and 13 bytes in all; with gzip 102 and 14 bytes in all (Pack is smaller on 127 and 152 files, by 160 and 22 KB) | part of a `transition` list is dropped there, and values of custom properties are rewritten: both can be seen by a page or a script. With gzip the order of the declarations, which no one order wins | [#23](https://github.com/rathkit/pack/issues/23) |
| Warm rebuild, plain, 14 of 14 workloads | Parcel 3 | 0.3 to 44.7 ms less | partly different work (no optimizing or scope hoisting); not profiled | [#177](https://github.com/rathkit/pack/issues/177) |
| Warm rebuild, plain, the TypeScript compiler | Parcel 2 | 66.2 against 69.9 ms | not established | [#177](https://github.com/rathkit/pack/issues/177) |
| Warm rebuild, minified, the 500-module TypeScript app and date-fns | Parcel 3 | 15.6 against 19.3 ms and 9.0 against 9.5 ms | not established | [#177](https://github.com/rathkit/pack/issues/177) |
| HMR latency, all 14 served workloads | Vite (14), Parcel 3 (10), Parcel 2 (8), rspack (the 1,500-module app) | Vite 1.4 to 16.5 ms against Pack's 2.4 to 134.3 | not established | [#178](https://github.com/rathkit/pack/issues/178) |
| Development server start, 6 of the 14 workloads | Parcel 3 | 0.7 to 92.6 ms less (most on the 1,500-module app: 213 against 306 ms); a tie on the Solid app | not established; Parcel 3 has a persistent cache | [#179](https://github.com/rathkit/pack/issues/179) |
| Development server memory, the 1,500-module app | Parcel 3 | 113 against 253 MB (the other 13 workloads: Pack uses less than every tool but esbuild on three.js, 50 against 48 MB) | by design: the server keeps what the next change is rebuilt from. Measured by phase with `RATHKIT_TIMING=1 rkp serve ... --hmr` on the 1,501 modules (3.3 MB of source): the parsed modules 68 MB, their scans 76 MB (kept for the rebuild), the HMR script of 8.1 MB of text 50 MB, and its source map 52 MB: 246 MB at the first page. Not changed: a smaller resident size would mean parsing again at every change, which is what the 4 ms rebuilds avoid | [#204](https://github.com/rathkit/pack/issues/204) |
