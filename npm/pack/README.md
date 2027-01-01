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

### In place of `webpack(options)`, `rspack(options)` or esbuild's `build(options)`

Put the tool's name first and leave everything else as it is:

```js
import { rkp } from '@rathkit/pack';

webpack(options, callback); // before
rkp('webpack', options, callback); // after
```

`rkp('rspack', …)`, `rkp('esbuild', …)`, `rkp('vite', …)`, `rkp('rollup', …)` and `rkp('rolldown', …)` do the same for those. With webpack and Rspack you get the same kind of compiler back (`run`, `watch`, `close`, `hooks`), with the types of the
`webpack` or `@rspack/core` that your project has. The files are plain scripts, CommonJS or ES modules, as your configuration asks.

The commands work too: `rkp exec webpack build`, `rkp exec webpack serve`, `rkp exec rspack build`, `rkp exec rspack serve`, `rkp exec rollup -c`, `rkp exec rolldown -c`.

esbuild's other functions keep their names: `rkp.transform('esbuild', code, options)`, and so on for `context`, `formatMessages`, `analyzeMetafile`, `buildSync`,
`transformSync`, `formatMessagesSync` and `analyzeMetafileSync`.

`rkp('vite', config)` is `build(config)` of Vite, and `rkp.createBuilder`, `rkp.createServer` and `rkp.preview` take the place of its other functions.
Your project's own Vite reads the configuration, and the files have the names Vite gives them.

`rkp('rollup', options)` and `rkp('rolldown', options)` return a bundle with `generate`, `write` and `close`. `rkp.watch` takes the place of `watch` of both, and
`rkp.build('rolldown', options)` that of Rolldown's `build`.

`rkp('rsbuild', options)` and `rkp('rslib', options)` stand for `createRsbuild` and `createRslib`. Your project's own package makes the instance, with your plugins, hooks and
server, and Pack compiles. `watch` of Rslib's `build` is not carried out.

`rkp('tsdown', options)`, `rkp('tsup', options)`, `rkp('unbuild', folder, stub, config)` and `rkp('bunchee', file, options)` build a library as the tool does, and so
do `rkp exec tsdown` and the others. Declaration files are made by the tool.

`rkp('bun', options)` is `Bun.build(options)`, for a program that runs in Bun or in Node. It does not make executables (`compile`), bytecode or declaration files, and has no `check` and
no React Compiler. TOML, YAML and JSON5 files, and what Bun has for Node's modules in a browser, need the program to run in Bun.

`rkp('ncc', file, options)` is `ncc(file, options)` of `@vercel/ncc`: a program for Node in one file, with the files it reads by their place (`path.join(__dirname, 'a.txt')`) and its native
addons beside it. `rkp exec ncc build` runs its command. Types are not checked.

`rkp('parcel', options)` is `new Parcel(options)` of `@parcel/core`: an object with `run` and `watch`, and with a development server where `serveOptions` asks for one. Your `.parcelrc`,
targets and `.env` files are read. `rkp exec parcel` runs its commands. What is different is in
[the guide](https://github.com/rathkit/pack/blob/main/docs/migrate/parcel.md).

`rkp('farm', config)` is `build(config)` of `@farmfe/core`, and `rkp.start`, `rkp.watch` and `rkp.preview` are the others. `rkp exec farm` runs its commands. Farm reads your configuration, and Pack
compiles. Plugins written in Rust for Farm do not run, except those for React and Sass: see [the guide](https://github.com/rathkit/pack/blob/main/docs/migrate/farm.md).

Tools that work on a text have their functions too: `rkp.minify('terser', code, options)`, and the same for `uglify-js`, `swc`, `oxc-minify` and `csso`;
`rkp.transform('swc', code, options)`; `rkp.transform('lightningcss', options)`; and `rkp.transpileModule('typescript', code, options)`. Pack's own are `rkp.transform({ code, file: 'a.ts' })` and
`rkp.minify({ code })`.

This is meant for the move. Without a name, `rkp(options)` takes Pack's own options and is the same as `build(options)`.

What is different with webpack and Rspack:

- A change reloads the page. Hot updates that keep its state do not work yet.
- License comments are in `main.js.LEGAL.txt`, not `main.js.LICENSE.txt`.
- `lazyCompilation` does nothing: every file is built before it is asked for.

With esbuild, `mangleProps`, `ignoreAnnotations` and [a few other options](https://github.com/rathkit/pack/blob/main/docs/esbuild-conformance.md) have no effect, and a warning names them.

This, and a config that lists plugins, needs Node 22.15 or later.

What works and what is tested: https://github.com/rathkit/pack#readme. How to check a release:
https://github.com/rathkit/pack/blob/main/docs/verifying.md.

Builds: linux-x64 and linux-arm64 (glibc and musl, so Alpine too), darwin-x64, darwin-arm64, win32-x64. They are not
signed with an operating-system key.
