# Examples

Each folder is a whole project: copy it, `pnpm install`, `pnpm build`. `tools/run-examples.mjs` builds and runs all of them on every change.

| Folder | What it is | Shows |
|---|---|---|
| [page](page) | A React page | An html entry, TypeScript, CSS modules, an image, a page loaded when needed, a development server with hot updates |
| [library](library) | A package for others to import | ES module and CommonJS output, declaration files, `exports` of package.json |
| [server](server) | A program for Node | Dependencies left outside, `--define`, source maps |
| [script](script) | A build written in JavaScript | `build()`, a plugin, what the result holds, errors |
