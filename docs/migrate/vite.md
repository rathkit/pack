# From Vite

The page is the entry, as in Vite: `rkp bundle index.html` builds the module scripts the page points at, writes the page again with
the built files in place, and copies `public/`. A Vite config is read with `--config` for `define`, `resolve.alias` and its plugins
(Vite and Rollup plugins run, `enforce`, `apply`, `config` and `configResolved` among the hooks).

Before (`vite.config.js`; Vite 8.3.5):

```js
import { fileURLToPath } from 'node:url';

export default {
  define: { __APP_VERSION__: '"1.2.3"' },
  resolve: { alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) } },
  build: { outDir: 'dist', sourcemap: true },
};
```

with `vite build` (and `vite` for the server). The page has `<script type="module" src="/src/main.js">`, and the program uses
`import.meta.env.MODE`, `import.meta.env.VITE_API` (from `.env`), `./banner.txt?raw` and `@/label.js`.

After (`rkp` 0.3.0-beta.0), with the same config file and the same sources:

```
rkp bundle index.html --config vite.config.js --outdir dist --minify --sourcemap
```

The built program prints the same line as Vite's: `hello world 42 aliased from a text file 1.2.3 production https://api.example.test`
(run in Node with a stand-in for `document`, as Vite's output wants a page). The page is written with
`<script type="module" src="./main.js">`.

The development server takes the script as its entry, and serves the project's `index.html` with that script pointed at the build in memory:

```
rkp serve src/main.js --config vite.config.js --hmr
```

(Tried: the page came back with `<script type="module" src="/bundle.js">` and the reload client, and `/bundle.js` was the build.)

## In code

A program that calls Vite's `build(config)` can call `rkp('vite', config)` of `@rathkit/pack`, and `rkp.createBuilder('vite', config)` for
`createBuilder(config)`. `createServer` and `preview` have their counterparts as well. Everything else in the program stays. Your project's own Vite reads and merges the configuration, and Pack builds. The files have
the names and folders that Vite gives them, and the result lists the same files. `build.lib`, several outputs, `build.write: false`, `build.ssr`,
`build.watch` and `logLevel` work.

```js
import { rkp } from '@rathkit/pack';

await rkp('vite', { root: 'app', build: { outDir: 'dist' } });
```

What is different:

- A build with several outputs (the formats of a library) is a build for each one. Plugins see all of their hooks once for each.
- A plugin without `enforce` is given a TypeScript or JSX file as it was written. Vite has compiled it by then.
- With `build.sourcemap` there is a source map for each style sheet too.
- A file that several entries share can have another name.
- What a failed build throws has Pack's text, with `id`, `loc` and `errors`.

### The development server

```js
const server = await rkp.createServer('vite', { server: { port: 5173 } });
await server.listen();
server.printUrls();
```

The server is Vite's: its middlewares, its watcher, `server.ws`, `ssrLoadModule` and restarts work as before, also with `middlewareMode`. What the pages
load is bundled by Pack, with the same plugins, and changes are replaced in the open page. What is different:

- The pages are those of `build.rolldownOptions.input`, or `index.html`. Vite itself serves any other page.
- The page loads a bundle and not each module by its address. A module that a program asks for by its address (`/src/main.js`) is made by Vite.
- In `hotUpdate` and in `server.moduleGraph` the modules of the page have `id`, `url`, `file`, `type`, `importers` and `importedModules`. Other fields of
  Vite's modules, such as `transformResult`, are missing.

`rkp.preview('vite', config)` is Vite's own `preview`, which only hands out the built files.

## What is read from `vite.config`, and what is not

Read: `define`, `resolve.alias`, the JSX settings (`esbuild.jsx`, `jsxImportSource`, `jsxFactory` and `jsxFragment`, or `oxc.jsx`), `plugins`, and what plugins' `config` hooks set. Not read, so give them on the command line:

| Vite | `rkp` |
| --- | --- |
| `build.outDir` | `--outdir DIR` (required for a page: it is written next to its scripts) |
| `build.minify` (on by default in Vite) | `--minify` |
| `build.sourcemap` | `--sourcemap`, `--sourcemap=inline` |
| `build.target`, `build.cssTarget` | read from the config when the project is built with it. On the command line `--target=es2020,chrome80`, or a `browserslist` |
| `css.modules` (`generateScopedName`, `localsConvention`, `hashPrefix`, `globalModulePaths`, `scopeBehaviour`) | read from the config. `getJSON` and `exportGlobals` are not used. On the command line `--css-module-names='[name]__[local]'` |
| `base` | `--public-path=/app/` (also `import.meta.env.BASE_URL`). `rkp migrate` takes the value when the config writes it, or names a constant of the config or of a file it imports, or a variable (`process.env.NAME`, `import.meta.env.NAME`, `loadEnv`) that a `.env`, `.env.local`, `.env.production` or `.env.production.local` file of the project sets; when it cannot know, its note names the variable and asks for the value. A `base` of `/` is kept as `--public-path=/`; without a `base`, nothing is added |
| `build.lib` | one `rkp bundle ENTRY --outfile OUTDIR/FILE` for each format, with the file name Vite gives (`fileName`, or the package name; `.js` or `.mjs`, `.cjs`, `.umd.cjs`, `.iife.js`), `--external` for `rollupOptions.external` and `--global` for `output.globals`. `umd` is `--format=umd` with `--global-name`. Several entries are one `--format esm,cjs --outdir` command, named after the entries |
| `build.rollupOptions.input` (several pages) | `rkp bundle index.html about.html ... --outdir dist`. Pages in different folders keep their folders in the output (`dist/nested/index.html`). |
| `build.rollupOptions.input` (scripts) | `rkp bundle src/popup.tsx src/panel.tsx --splitting --outdir dist`. The files are named after the scripts, not by the names in the config. |
| a config in a folder of its own (`demo/vite.config.js`) | `cd demo && rkp bundle index.html --config vite.config.js --outdir dist`: Vite runs in that folder, and `/main.js` in the page is a path of it. |
| `resolve.tsconfigPaths` | `paths` and `baseUrl` of `tsconfig.json` are always read. With a `vite.config` that does not ask for them, an installed package wins over a file that `baseUrl` finds. |
| `mode`, `--mode staging` | `--mode staging` |
| `envDir`, `envPrefix` | `--env-dir DIR`, `--env-prefix PREFIX` |
| `build.lib` | `--format esm,cjs`, see [library mode](../building.md) |
| `server.port`, `server.host`, `server.https` | `--port`, `--host`, `--https` |

## What is different

- **File names.** Output is `dist/main.js`, named after the entry, not `dist/assets/index-HASH.js`. For a hash in the name use
  `--entry-names=[name]-[hash]` (and `--chunk-names=`, `--asset-names=`).
- **Vite's own defaults** (minify, a polyfill for `modulepreload`, CSS code splitting) are not repeated: only what the command line
  names is done.
- **`import.meta.env`**, `import.meta.glob`, `?raw`, `?url`, `?inline`, `?worker`, `?init` for WebAssembly, `.env` files and
  `*.module.css` work as in Vite (see "Vite's import forms" in [building.md](../building.md)).
- **`vite preview`.** Not there; serve the output folder with a static file server.
- **`process.env.NODE_ENV`.** `--platform=browser` makes it `"production"`; `--define:process.env.NODE_ENV='"development"'` changes it.
- **Server builds** (`vite build --ssr src/entry-server.js`) are `rkp bundle src/entry-server.js --ssr --outdir dist/server --config vite.config.js`;
  see "Building for a server" in [building.md](../building.md). The files of `import()` are next to the entry, not in `assets/`. Not there:
  `ssrLoadModule` of the development server, `ssrManifest` and `ssr.target: 'webworker'`.
- **`vite build --app`** is `rkp bundle --app --config vite.config.js`; see "Vite's environments" in [plugins.md](../plugins.md).
- **Plugins.** Those checked in CI are listed in [plugins.md](../plugins.md) (`vite-plugin-svgr`, `vite-imagetools`, `@vitejs/plugin-vue` and
  `@sveltejs/vite-plugin-svelte` under `--hmr`, among them). A plugin not listed may work; a report with its name is welcome.
