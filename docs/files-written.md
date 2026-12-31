# What Pack writes and deletes

Part of the [Rathkit Pack](../README.md) documentation.

Pack writes the files you ask for, changes the files you point it at, and deletes files of yours in one case only: an app build
empties its output folder first, as Vite does (below). `node tools/run-writes.mjs` checks this section: it
runs each command in a folder of its own (with `HOME`, the cache folder and the temporary folder inside it), compares the whole folder before and
after, and fails if anything appears, changes or goes that is not listed here.

- **`rkp bundle`** writes the file of `--outfile`, or the files in `--outdir`, and what the options ask for next to them: `.map` files
  (`--sourcemap`), `.LEGAL.txt` (`--legal-comments=linked` or `external`), `.d.ts` files (`--dts`; `--dts-dir` names their folder), the file of
  `--metafile` and of `--depfile`, the files of a module federation build (`remoteEntry.js`, `mf-manifest.json`, an `@mf-types` folder and its zip), and, for a page,
  the page, its scripts and style sheets, the images it names and the files of `public/`.
- **`rkp bundle --app`, and `rkp exec` with a framework that builds through Vite's builder, empty the output folder** before they write to it: every file and
  folder in it is deleted, whoever made it. `build.emptyOutDir: false` in the Vite config keeps them. Never deleted are `.git` in that folder and what
  another environment of the same app wrote. A folder outside the project is emptied only with `build.emptyOutDir: true`, and one that holds the project never is.
  (A tool that `rkp exec` starts may delete files itself, as it does without Pack.)
- **Every other build leaves what is in the output folder.** A file that is already there stays unless the build writes a file of the same name. A page build does not
  write the empty stand-in script that a style sheet gets as an entry, so what the build prints, what `--list-files` lists and what the metafile's
  `outputs` holds are the files that are on disk.
- **A build that would write over one of its own input files stops** with an error; `--allow-overwrite` lets it.
- **`--write-exports[=FILE]`** edits `main`, `module`, `types` and `exports` in the `package.json` (or the file named) and keeps its other fields.
- **`rkp migrate`** prints; with `--write` it adds scripts (`build:rkp`, `dev:rkp`) to `package.json` and never changes a script that is there.
  **`rkp analyze`** prints, or writes the page named by `--outfile`.
- **`rkp serve`** writes nothing (but the file of `--ready-file`, and with `bundle --watch` too), and keeps pages in memory. With `--https` it makes a certificate and private key for `localhost` once and keeps
  them (mode 0600) in your cache folder (`$XDG_CACHE_HOME/rathkit/` or `~/.cache/rathkit/` on Linux): the one thing Pack writes outside the project
  without being told a name, besides the minifier cache below.
- **The minifier cache** is on unless `RATHKIT_CACHE=off`; it writes under `$XDG_CACHE_HOME/rathkit/minify` (or `RATHKIT_CACHE_DIR`), keeps that
  folder under 512 MB by removing its oldest entries, and deletes nothing else.
- **Temporary folders.** The HTTPS certificate request, the declarations of a federation build and the optional checker each make a private folder
  in the system's temporary folder and remove it when they are done.
