# @rathkit/pack

**Beta.** Rathkit Pack is a JavaScript and TypeScript bundler written in Rust with no dependencies. This package
starts the program for your platform, from the command line (`rkp`) or from JavaScript. It has no dependencies, runs
nothing when installed, and lists only the platform packages as optional dependencies, so a package manager installs
the one that fits.

```
pnpm add -D @rathkit/pack@next
```

Versions with a suffix such as `0.2.0-beta.0` are published under the `next` tag, never `latest`.

`pnpm exec rkp bundle --help` lists every option. [AGENTS.md](AGENTS.md) says how to set up each kind of project and what differs from other bundlers, for coding
agents and for people in a hurry; whole projects are in [examples](https://github.com/rathkit/pack/tree/main/examples).

## Command line

```
pnpm exec rkp bundle src/main.ts --outfile dist/app.mjs --minify
```

or in `package.json`: `"build": "rkp bundle src/main.ts --outfile dist/app.mjs"`. The exit code and the output are the
program's.

## From JavaScript

The same program, started with options in place of flags:

```js
import { build, serve } from '@rathkit/pack';

const result = await build({
  entries: 'src/main.ts',
  outfile: 'dist/app.mjs',
  minify: true,
  sourcemap: true,
  define: { 'process.env.NODE_ENV': '"production"' },
  loader: { '.svg': 'dataurl' },
});
console.log(result.files); // every file written (absolute paths): outputs, maps, declarations, pages, copied files, the metafile

const server = await serve({ entries: 'src/main.ts', port: 5173 });
console.log(server.url); // http://localhost:5173/
await server.close();
```

- `build(options)` resolves when the program succeeds (with the files written and any warnings) and rejects with a
  `BuildError` otherwise; its `errors` are what the program reported. An option that does not exist is a `TypeError`.
- `serve(options)` starts the development server and resolves once it listens.
- `run(args)` starts the program with command line arguments; a failed run resolves, with its `status`.
- `binaryPath()` and `version()` say which program and which version.
- The options are the command's flags: entries (files, or html pages), `outfile` / `outdir`, `format`, `minify`,
  `sourcemap`, `splitting`, `external`, `alias`, `define`, `loader`, `platform`, `jsx`, `tsconfig`, `config`,
  `federation` (a file, or the options as an object) and the rest. They are typed in `index.d.ts`.
- Plugins are options: `plugins` takes plugin objects (Rollup and Vite style hooks, with the context methods and a
  `configureServer` subset), `{ module, export, options }` descriptors, or a config file (`config`), which the program
  reads. Hooks run in your process; the program talks to them over a socket.
- The development server: `hmr: true` swaps changed modules in a running page (React Fast Refresh when `react` and
  `react-refresh` are installed; `reactRefresh: false` turns it off), and `https: true` serves HTTP/2 with a certificate
  made for the machine.
- Declarations: `dts: true` writes `.d.ts` files, `dtsDir` says where, and `dtsBundle: true` merges an entry's
  declarations into one file.
- `target` is a year (`es2020`, `esnext`) or engines (`chrome80,safari14,node18`); syntax an engine lacks is lowered.

### In place of `rspack(options)`

A program that calls Rspack calls Pack instead, with the same options:

```js
import { rkp } from '@rathkit/pack'; // was: import { rspack } from '@rspack/core';

const compiler = rkp({ mode: 'production', entry: './src/index.js', output: { path: `${import.meta.dirname}/dist` } });
compiler.run((error, stats) => {
  console.log(error ?? stats.toString());
  compiler.close(() => {});
});
```

The compiler has `run`, `watch`, `close` and the `hooks` that plugins use, and a list of configurations works too. Plugins are those of
`@rspack/core`, or the same names here (`new rkp.DefinePlugin({ … })`). Scripts are ES modules, so a page needs `<script type="module">`, as the pages of
`HtmlRspackPlugin` have. A tool that calls Rspack itself, such as Rsbuild, is run with `rkp exec rsbuild build`.

Node 22.15 or later is needed when a config lists plugins, and for `rkp(options)`.

What works and what is tested: https://github.com/rathkit/pack#readme. How to check a release:
https://github.com/rathkit/pack/blob/main/docs/verifying.md.

Builds: linux-x64 and linux-arm64 (glibc and musl, so Alpine too), darwin-x64, darwin-arm64, win32-x64. They are not
signed with an operating-system key.
