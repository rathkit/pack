# Rathkit Pack for coding agents

`rkp` bundles JavaScript, TypeScript, JSX, CSS and html pages. It is one program with no dependencies; nothing else has to be installed for
TypeScript, JSX, CSS modules, minifying or source maps. What is in this package:

- `rkp bundle --help`, `rkp serve --help`: every option, with what it does. `rkp --help`: the commands.
- `client.d.ts`: types for imported images, text and CSS modules, `import.meta.env` and `import.meta.hot`.
- `index.d.ts`: every option, plugin hook and result of the JavaScript API, with comments.
- This file: how to choose, and what is different from other bundlers.

## Set up a project

```
pnpm add -D @rathkit/pack@next        # npm install -D, yarn add -D and bun add -d work too
pnpm exec rkp migrate                 # the project builds with esbuild, Vite, webpack or Rollup: prints the rkp commands for it
pnpm exec rkp migrate --write         # and adds them to the scripts of package.json, under new names
```

Without a bundler there, add scripts to package.json:

| The project is | `build` |
|---|---|
| a page | `rkp bundle index.html --outdir dist --minify --sourcemap --splitting --platform-browser` |
| a page's script | `rkp bundle src/main.ts --outfile dist/app.js --minify --platform-browser` |
| a program for Node | `rkp bundle src/server.ts --outfile dist/server.mjs --packages external --sourcemap` |
| a library | `rkp bundle src/index.ts --outdir dist --format esm,cjs --packages external --dts-bundle --write-exports` |
| a Vite app | `rkp bundle index.html --outdir dist --config vite.config.ts --minify --splitting --platform-browser` |

`dev` for a page is `rkp serve index.html --hmr` (http://localhost:5173, `--port N`), with the same `--loader`, `--define` and other options as the build. `/` leads to
the page, also when it is in a folder. The server runs until it is stopped; for a script that waits until it is up, `--ready-file FILE`. With `react-refresh`
installed, an edited React component keeps its state; without it, the page loads again.

TypeScript needs to know what an import of a picture or a CSS module gives: `"types": ["@rathkit/pack/client"]` in the `compilerOptions` of tsconfig.json.

## Good to know

- **There is no default output folder.** Give `--outfile` (one entry) or `--outdir`; without either, the bundle is printed. An html page needs `--outdir`.
- **The platform is Node unless `--platform-browser` is given**: without it, `node:fs` and the like are left as imports. An html entry is always for a browser; with it the option does no harm.
- **Nothing is minified unless asked**: `--minify`. A script is split only with `--splitting`; an html page always is (what `import()` loads is a file of its own).
- **`import.meta.env.MODE` is `production`** for `rkp bundle`, also without `--minify`; `--mode development` changes it. `rkp serve` is `development`.
- **`process.env.NODE_ENV`** is replaced by the mode in a build for browsers. Anything else: `--define process.env.API=\"https://example.com\"` (the value is JavaScript, so a string has its quotes). In a script of package.json that is `--define process.env.API=\\\"https://example.com\\\"`.
- **Types are not checked**, only removed. Keep `tsc --noEmit`.
- **`--dts` and `--dts-bundle` use the project's own `typescript`**, so that has to be installed. `--dts-bundle` (one file for each entry) works for every setting of the user's TypeScript; `--dts` keeps imports as they are written, and `nodenext` refuses those without an extension.
- **CSS that a script imports** goes to a file beside it; `*.module.css` gives an object of names. `.svg`, `.png` and fonts give an address, `.txt` and `.md` their text, `.json` its value. `--loader .csv=text` says how another extension is read.
- **Config files**: `rathkit.config.mjs`, or the project's `vite.config.*`, `rollup.config.*`, `webpack.config.*` with `--config FILE`. Plugins need Node 22.15 or later; a build without plugins starts no Node.
- **An error is `file:line:column: error: text`** on standard error, and exit code 1. Exit code 2 is a wrong command line.
- **Look at what a build made**: `--metafile meta.json`, then `rkp analyze meta.json --outfile report.html`.

## From JavaScript

```js
import { build, serve } from '@rathkit/pack';

const result = await build({ entries: 'src/main.ts', outdir: 'dist', splitting: true, minify: true, platform: 'browser' });
console.log(result.files, result.warnings); // rejects with a BuildError (`errors`) when the build fails

const server = await serve({ entries: 'index.html', port: 0 });
console.log(server.url);
await server.close();
```

`plugins` takes objects with the hooks of Rollup and Vite (`resolveId`, `load`, `transform`, `generateBundle`, `transformIndexHtml`, ...).

## Check the result

Run the build, look at its exit code, and run what it made: `node dist/server.mjs`, or open the page. Whole projects to copy are at
https://github.com/rathkit/pack/tree/main/examples, and the documentation is at https://github.com/rathkit/pack/tree/main/docs.
