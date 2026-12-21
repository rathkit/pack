# Rathkit Pack

A JavaScript and TypeScript bundler written in Rust, with zero dependencies (not even crates).

> Fast, clean and safe, and easy to move to: plugins written for other bundlers run (what is covered by tests is listed below).

**Status: beta.** It is early: options, output and plugin support can change between 0.x releases (see [CHANGELOG.md](CHANGELOG.md), which also says what the version numbers promise). This describes what exists today and how it is checked. How to check a release: [docs/verifying.md](docs/verifying.md).

Site: <https://rathkit.com>

## Speed

Measured on 15 workloads in three modes (45 cases: the TypeScript compiler, three.js, lodash-es, React, rxjs, date-fns, Zod, D3,
Preact, Vue, Solid and Svelte apps, a monorepo-style TypeScript app, two generated apps; plain, minified, minified with a source map),
with Pack 0.5.0-beta.1 against esbuild, rolldown, rspack, Vite, webpack, Rollup, Parcel 2 and Parcel 3 (an alpha):

- **Build:** in every comparable case (the other tool's output did what the others do) the whole command took less time and less peak
  memory than each other tool.
- **Size:** Pack's output is often not the smallest. Another tool is more than 1% smaller, in raw bytes or gzip, in 13 of the 15
  minified cases and 7 of the 15 plain ones. The largest gap is the generated 1,500-module app, mostly values nothing reads, where
  rspack and Rollup write 1 to 3 KB and Pack writes 80 KB. Against esbuild alone, Pack's minified output is smaller in every case
  (esbuild is smaller in two plain cases, React by gzip and Zod by size).
- **Rebuild in watch mode:** faster than every tool but Parcel 3 in every comparable case, except plain TypeScript compiler against Parcel 2. Parcel 3 is faster on 14 of 14 plain
  workloads (without optimizing, writing larger output) and on 2 of 14 minified.
- **Development server:** it started fastest on 7 of 14 workloads (Parcel 3 on 6 and a tie on the other). HMR latency is higher than Vite's on all
  14, and on most workloads higher than Parcel's; the worst case is 134 ms on the 1,500-module app.

On Linux Pack hears of a change through the kernel's file events; macOS and Windows still poll. The type-check table has no figure
for Pack's own checker yet. The method, the machine, the versions, every table and every case where another tool wins:
[docs/benchmarks.md](docs/benchmarks.md). One machine, one day: run the container recipe in
[rathkit/pack-bench](https://github.com/rathkit/pack-bench) for yours.

Which of esbuild's command line options and JavaScript API options `rkp` has, and which are not done: [docs/esbuild-conformance.md](docs/esbuild-conformance.md).
Coming from another tool: [migration guides](docs/migrate/README.md) for esbuild, Vite, webpack and Rollup, with commands that were run.

## Install

```
pnpm add -D @rathkit/pack@next        # pre-releases are on the next tag
```

The package gives the `rkp` command and a JavaScript API (`import { build } from '@rathkit/pack'`, with the command's flags as options: [npm/pack/README.md](npm/pack/README.md)). Or take a tarball from [the releases](https://github.com/rathkit/pack/releases) (checksums and signatures: [docs/verifying.md](docs/verifying.md)), or `cargo build --release` from source.

## First build

```
rkp bundle src/main.ts --outfile dist/app.mjs
```

`rkp` is the command. The project is Rathkit Pack; the crate is `rathkit-pack` and the npm package is `@rathkit/pack`. `tsconfig.json` is found
automatically. `rkp bundle ENTRY... --watch` builds again when a file changes, and `rkp serve ENTRY...` is a development server.

## What it does

- Parses ES modules, CommonJS, JSON, TypeScript, JSX and TSX; resolves like Node does, plus `tsconfig.json` `paths` and `--alias`.
- Tree-shakes at statement level, writes one scope-hoisted bundle (ESM, CommonJS or IIFE), splits code, and minifies (whitespace, names and
  syntax) with a verifier that checks the minified text.
- Source maps, declaration files (`--dts`), loaders for other file types, HTML pages, CSS, `--target` down to ES5, and library mode that writes
  ESM and CommonJS in one build.
- Plugins written for esbuild, Rollup, Vite, webpack and Parcel, in the same process or through a bridge.
- Watch mode, a development server with hot update, HTTPS, and module federation.
- `rkp migrate` says which of esbuild, Vite, webpack and Rollup a project uses and what to change.

## Where to read more

| Subject | Page |
|---|---|
| Inputs, resolution, targets, declaration files, loaders and library mode | [docs/building.md](docs/building.md) |
| Output: tree shaking, formats, minifying, source maps, JSX | [docs/output.md](docs/output.md) |
| Plugins | [docs/plugins.md](docs/plugins.md) |
| Watch mode, the development server and migration | [docs/watch-and-serve.md](docs/watch-and-serve.md) |
| Module federation | [docs/module-federation.md](docs/module-federation.md) |
| Every command line option | [docs/options.md](docs/options.md) |
| How Pack is checked | [docs/how-it-is-checked.md](docs/how-it-is-checked.md) |
| Known behavior worth knowing | [docs/known-behavior.md](docs/known-behavior.md) |
| What Pack writes and deletes | [docs/files-written.md](docs/files-written.md) |
| Benchmarks, method and results | [docs/benchmarks.md](docs/benchmarks.md) |
| How Pack is built, and where it trails its goals | [docs/architecture.md](docs/architecture.md) |
| The plan | [docs/ROADMAP.md](docs/ROADMAP.md) |

## Requirements

Rust (stable) to build. Node.js **24 or later** is needed only when plugins are used (`--config`, `.parcelrc`, `serve` with
plugin hooks); plain builds never start it. An older Node is refused with a message that says so. The plugin suite,
`--watch` and `serve` are checked on Node 24.0 and 26.12. Plugins may import `webpack`, `tapable`, `webpack-sources` and
`@parcel/*` without installing them: stand-ins answer when the project has none.

## Zero dependencies

`Cargo.toml` has no `[dependencies]`, and `tools/check-zero-deps.mjs` fails the build if one
appears. Unicode tables are generated by `tools/gen-unicode-id.py`, JSON and glob matching are
written here, and the profiler is a small signal-based sampler.

## Community

Questions and discussion happen on [Discord](https://discord.gg/A5VBxgPaex). One person maintains this
project. Issues and Discord posts are answered Monday to Friday; weekends are best-effort. There is no
response-time promise, and it is not a support commitment.

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md). Everyone works from a fork, every commit is signed and carries a DCO sign-off, and the [Code of Conduct](CODE_OF_CONDUCT.md) and [AI policy](AI_POLICY.md) apply. Roles are in [GOVERNANCE.md](GOVERNANCE.md).

## License

Apache License 2.0, see `LICENSE`.
