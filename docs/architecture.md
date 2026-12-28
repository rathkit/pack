# Architecture: how Pack gets its speed, memory use and size

This page describes Pack's own design. It says what each stage of a build does, why it is built that way, and where to find it in the code.
Comparisons with other tools are not here: they are on the site's `/kit/pack/` page and in [benchmarks.md](benchmarks.md), with versions and method.

A build is a short pipeline. Each stage has one module (or a few) and one question it answers.

| Stage | Question | Code |
|---|---|---|
| Graph | Which files does the program reach, and what do they import? | `src/graph.rs`, `src/resolve.rs`, `src/parser/` |
| Link | Which declaration does each import really name? | `src/link.rs` |
| Shake | Which modules and which top-level statements does the bundle need? | `src/shake.rs`, `src/purity.rs`, `src/cjs_exports.rs`, `src/frozen.rs` |
| Write | How is the code of all kept modules laid out in each output file? | `src/bundle.rs`, `src/bundle/` |
| Minify | What is the shortest text that does the same? | `src/minify.rs`, `src/minify/fragments.rs`, `src/compress.rs` |
| Watch | What must be done again when a file changes? | `src/watch.rs`, `src/cache.rs` |

`RATHKIT_TIMING=1 rkp bundle ...` prints the time and the resident and peak memory after each stage.

## Graph

Starting from the entry points, Pack reads each file, parses it, and resolves each import the way Node does (`exports` and `imports` maps with
conditions, `node_modules`, `main` fields) plus the bundler extras (`tsconfig.json` `paths`, aliases). Files are parsed on several threads
(`src/par.rs`, which keeps the results in the order of the work, so a build is the same on one core or sixteen). The parser is written for this
job: it produces a flat arena of nodes with spans into the source text (`src/ast.rs`) instead of copying text, and TypeScript is removed by editing
the original text rather than by printing a new tree, so the bytes that are not types are never re-written.

Why it makes the build fast: every later stage works on spans of the original text and on integer ids, so a module costs little memory
and nothing is formatted until the output is written.

## Link

`import { x } from "./a"` may name something `a` declares, something `a` re-exports, or something that comes through `export *`. Linking
(`src/link.rs`) follows those chains once, with cycles handled, so that later stages see each import as a reference to one declaration. It
reports an import of something that does not exist at build time.

## Shake

An ES module's top level is split into parts, one per statement. A part records what it declares, what it reads and whether running it can
change anything (`src/purity.rs`). The shaker starts from what the entry points use and keeps the parts they reach. A statement that only
defines something nobody reads goes; a statement that might have an effect stays, because dropping it would change the program.

Beyond statements, three passes look for code that is present but cannot matter:

- Objects that nothing writes (`src/frozen.rs`): a settings object that every module only reads as `config.debug` is replaced by the values
  it holds at the places that read them.
- Constants and parameters (`src/topconst.rs`, `src/paramconst.rs`): a constant of a module is written as its value where it is read, and a
  parameter that has the same value at every call is read as that value (the parameter and the arguments stay; only the reads change).
- Exports of CommonJS modules (`src/cjs_exports.rs`): where every read of a module's exports is a read of a name, the `exports.x = ...`
  statements for the other names are cut. Any use it does not understand (the exports object passed on or read whole, `this` in an exported
  function, `import()`, a namespace import) keeps everything.

Why it makes the output small: the size of a bundle is mostly decided here, by how much code is proven unreachable, before any text is written.

## Write

The kept modules are laid out in execution order in one scope (scope hoisting, `src/bundle.rs`), so an ES module has no wrapper of its own
unless it has to start lazily. A CommonJS module becomes a function that runs on first use. Code splitting, formats (`esm`, `cjs`, `iife`), source
maps and the lowering to older targets (`src/bundle/lower*.rs`) are decided here. The text of each module is copied from the source with edits
applied (renamed bindings, removed statements), which is why writing is cheap.

## Minify

The minifier reads the bundle that was just written (`src/minify.rs`). It parses it again, because the scopes and tokens of the written text
are what it names and shortens. Two things make it fast and small:

- Pieces (`src/minify/fragments.rs`). A bundle is a list of top-level statements, so it is cut between statements and each piece is parsed,
  analyzed and written on its own thread. Only the top-level names are shared, so they are chosen once for the whole bundle between the
  analysis and the writing. A bundle too small to gain from threads is minified in one pass.
- Rewrites that make the text shorter and are checked (`src/compress.rs`): folding of constants and built-in checks, `if` chains into
  conditionals, joined statements, inlined single-use values, shorter forms of the same operation. Every rewrite has a test that runs the
  program under Node, and `rkp --minify-verify` re-parses the output and compares the shape of the original and the result.

A minified style sheet is worked on as text (`src/css.rs`, `src/css_fold.rs`). At the end the declarations of its rules are put in the order that is smallest
with gzip (`src/css_order.rs`): a few orders are tried and measured with the size zlib would make of them (`src/gzip_size.rs`). Work is counted in bytes, so the
output is the same on every machine.

## Watch and rebuild

`src/watch.rs` hears of a change through the kernel's file events on Linux (macOS and Windows poll). A rebuild reuses the modules that did not
change: the graph keeps each module's scan (with `--hmr` the finished module instead), and when a build is run again (watch, serve) the minifier keeps the pieces of the last bundle, keyed by
their text and the names they share (`keep_pieces` in `src/minify/fragments.rs`), so a piece that comes out the same is not parsed and written again.
A chunk the minifier has seen before is also kept on disk between runs, keyed by its whole text and settings (`src/cache.rs`).
Between the builds of a watching run, minified, of a program of 1 MB or more, a module of 128 KB or more has no syntax tree: `bundle_once` lets it go before
the minifier runs, what later builds ask of the module is kept beside it (`Memo` in `src/graph.rs`), and anything else has it parsed again (`Tree`). A rebuild writes the same bytes as a cold build; `tools/check-rebuild.mjs` checks that.

## Memory

Peak memory is bounded, and `tools/run-worstcase.mjs` fails when it is not ([memory.md](memory.md)). What keeps it down: once the chunks' text is
made, the per-module scans are dropped before the minifier runs (unless the build is kept for a rebuild), and the arena stores nodes as small
integers. The numbers are in [benchmarks.md](benchmarks.md).

On 64-bit Linux the program (not the library) has an allocator of its own for blocks up to 512 bytes (`src/alloc.rs`); bigger ones and all other
systems use the system's. A freed block goes to a list of the thread that frees it, and a list of 4 KB to all threads, so that a server that
rebuilds for hours finds its blocks again. Its tests count what is taken from the system over thousands of rounds: a change there that loses a few
bytes for each thread shows only in a long watch session.

A run that builds again and again tells glibc to keep what is freed, which saves the page faults (`keep_freed_memory` in `src/watch.rs`). With a
file of 1 MB or more in the program, `--watch` gives it back instead (`big_file`): the buffers of such a file would add up in the heap of each thread.

## Where Pack trails its goals

In the published run of 0.6.0-beta.0 Pack is first on every workload of the site's charts of time, memory, minified size, gzip size, rebuilds and the
development server. What is left:

- Size: brotli on four minified workloads, and React and Preact without minifying: [#363](https://github.com/rathkit/pack/issues/363),
  [#364](https://github.com/rathkit/pack/issues/364) and [#365](https://github.com/rathkit/pack/issues/365). A few style sheets: [#366](https://github.com/rathkit/pack/issues/366).

Every loss, with its figures, is listed in [benchmarks.md](benchmarks.md#where-another-tool-wins).
