# Watch mode, the development server and migration

Part of the [Rathkit Pack](../README.md) documentation.

- `--watch` builds again when a file the build read changes (and plugins' `addWatchFile` files): plugins hear it. On Linux it hears of changes through file events (inotify); elsewhere it polls the files every 80 ms.
  through `watchChange`, a changed config starts everything again, and Ctrl-C ends it cleanly. Modules whose files
  did not change are kept between builds (no reading, parsing or scanning again; without plugins).
  With `--minify` a bundle of 16 KB or more is cut into pieces, so that a change minifies only the piece it is in and keeps the others; a
  build that is run once cuts one under 24 KB into other pieces. The text of a watched, minified build can therefore be up to one percent larger than the one
  a single run writes for the same files (the second look at a whole small bundle costs more than the bytes it saves in a rebuild).
- **Telling a tool that the server or the watcher is up.** These are stable and are tested:
  - `rkp serve` prints `rkp serving at URL` as one line on the standard output when it is listening (`http://HOST:PORT/`, or `https://` with
    `--https`). `--port 0` (or `--port=0`) asks the system for a free port, and `PORT` in that line is the one it got.
  - `bundle --watch` and `rkp serve` print `watching N files (Ctrl-C to stop)` on the standard error after every build, so it says when the next
    change will be seen; `N` changes, so match on `watching `, not on the whole line.
  - `--ready-file=FILE` (for `--watch` and `serve`) is written once, when the first build is over and the server is listening (or the files are
    watched), as one line of JSON: `{"event":"ready","url":"http://localhost:5173/","port":5173,"ok":true,"watching":12}`. It is written whole
    (a file beside it is renamed into place), so a reader never sees half of it. `url` and `port` are there for `serve` only; `ok` is whether the
    first build worked (the watcher is up either way, waiting for the fix). An old file of that name is removed when the command starts, and a
    config change that starts the command again writes it again. It is not removed when the command ends. Without it, a tool can wait for the
    line above or probe the port.
- `rkp migrate [DIR] [--write] [--no-run]` says which of esbuild, Vite, webpack and Rollup a project uses (a config file in the root, in a subfolder that a script names (`rollup -c build/rollup.config.js`) or two levels down, a dependency, a
  package.json script that runs `esbuild`, or a file that imports it) and prints the `rkp` commands that do the same build, with notes
  on what does not carry over, as in [docs/migrate/](migrate/README.md). The config files are read as text for the plain strings the
  commands need (`outDir`, `entry`, `output.file`, `format`): what is not a plain string is left to `--config` (a Vite `base` that is a constant, or a variable a `.env` file sets, is followed; `build.lib` and several pages in `rollupOptions.input` get library and multi-page commands), which reads the file
  for real. A Rollup config (JavaScript) whose input or output is not a plain string (a function, a list built in code) is run in Node's
  permission model (no writes, no child processes, 20 seconds at most) to read the exact values, one command for each output; if it cannot
  be run (a plugin is not installed, Node is too old, it needs to write) the text is used as before, and `--no-run` never runs it. `--write` adds the commands to the `scripts` of package.json as `build:rkp` and `dev:rkp` (`build:rkp-vite`, ... when there
  are several tools; an esbuild script `x` becomes `x:rkp`), and never changes a script that is there.
- `rkp serve ENTRY... [--port N] [--host H]` is a development server with the same options as `bundle`.
  An ENTRY can be an html page, as for `bundle`: the scripts and style sheets it names are built, and `/` leads to the first page when that is in a folder. An
  address that is no file shows that page, so a router in it can answer. With scripts as entries, `/` is the project's `index.html`, or else an empty page with
  `<div id="app">` and `<div id="root">`.
  The build stays in memory (a source map is made when the browser asks for it) and is served over HTTP, together with your `index.html` (its entry
  `<script src>` is pointed at the built file; the style sheets and the reload client are added), `public/` and
  the project's files. A rebuild tells open pages: style sheet edits are swapped in place, anything else reloads
  the page, and build errors show as an overlay that goes away when the build is fixed. Vite plugins take part
  through `configureServer` (connect-style `server.middlewares`, `server.ws.send`, `server.watcher`),
  `transformIndexHtml` (strings, `{ html, tags }`, `order`), `handleHotUpdate` and `hotUpdate` (returning `[]` stops the
  reload; with `--hmr` the modules returned are the ones the page gets; `server.ws.send` events reach `import.meta.hot.on`). `import.meta.hot` exists
  (`on`, `off`, `send`, `dispose`, `invalidate`, `data`; `accept` is accepted and unused). Replacing single
  modules in a running page is not possible in this mode: the output is one scope-hoisted program, so scripts reload.
  With `--hmr` (`rkp serve ... --hmr`; `hmr: true` in the JS API) the modules are a table of functions instead
  (nothing is renamed, shaken or minified), and a rebuild sends the page only the modules whose text changed:
  `import.meta.hot.accept()` (a module accepts its own new version), `accept("./dep", (mod) => ...)` and
  `accept(["./a", "./b"], ([a, b]) => ...)` (an importer accepts the new version of what it imports), `dispose(data => ...)`,
  `prune(data => ...)` (nothing imports the module any more), `data` (kept between versions), `decline()` (no effect) and `invalidate()` (the update goes on to what imports the module) work as in Vite. A change walks up the importers to the
  modules that accept it, those run again, and the page reloads when it reaches an entry that nothing accepts or when a file
  that is not a module changes; style sheets are swapped as before. What an importer reads from a replaced ES module is
  the new bindings (its exports object is the same one). React Fast Refresh is built in, and on when the project has `react` and
  `react-refresh`, or one of Vite's plugins for React (they have a copy), installed (`--react-refresh` asks for it and says so if the package is missing, `--no-react-refresh` turns it off): modules
  of the project that use React register their components and the hooks of their functions as Babel's `react-refresh` plugin does,
  the page gets the runtime of the project's own package before its scripts, and a module whose exports are all components is
  replaced in place with the state of its components kept (a change to the hooks of a component, or `// @refresh reset`, starts its state again). A module that
  also exports something that is not a component is replaced with the modules that import it. Top-level await works (a module that awaits, and the ones that import it, run as async functions, and an update
  of one is applied when it has run), as do decorators, enums and namespaces. `--hmr` does not work with module federation (it
  says so), and keeps CommonJS packages as they are, so a package's own code is not replaced when it changes.
  A module that a package without side effects (`sideEffects` in its package.json) only passes on (`export { map } from "./map.js"`) is not read until
  something asks for a name of it, so an error in one that nothing uses is not reported. This is off with plugins.
- When its configuration file changes, the server starts again at the address it had: requests made meanwhile wait for it, and open pages reload.
- Plugins in the JS API: `build({ plugins: [...] })` and `serve({ plugins: [...] })` take plugin objects (Rollup's hooks,
  and Vite's `config`, `configResolved`, `transformIndexHtml`, `handleHotUpdate`), which stay in your process: the plugin host
  calls their hooks across a local socket, so what goes in and out is JSON (bytes as `Buffer`), a plugin keeps its own state as
  usual, and `generateBundle` / `writeBundle` can change the `code` and `source` of the files or remove them. A hook's `this` has
  `resolve` and `load` (asynchronous, as in Rollup), and `emitFile`, `getFileName`, `setAssetSource`, `parse`, `getModuleInfo`,
  `getModuleIds`, `getWatchFiles`, `warn`, `info`, `debug`, `error` and `addWatchFile`. The ones that answer at once make the hook wait
  for the build (the objects are held by a worker thread of your process, and the hook blocks on a shared flag while it asks).
  `configureServer(server)` gets `middlewares.use` (the whole request, body buffered, goes to your process and the whole response comes
  back), `ws.send`, `config` and `root`. Other methods and the rest of Vite's server (`watcher`, `httpServer`, `moduleGraph`) are not there
  and say so: such a plugin goes in a config file, where it runs in the host itself. `{ module, export, options }` loads a plugin from a module where the build runs, with
  everything a config file's plugin has. These come after the plugins of the config file, which still applies.
- `server` of a Vite config says how the server runs, where the command line does not: `port` (the next free one is taken when it is in use, unless
  `strictPort` is set; with `https` it is that port or an error), `host` (`true` is every address), `https` (`cert` and `key` as names of files), `headers` (put on every answer of the
  server's own), `allowedHosts` (host names beside `localhost` and addresses that are answered; `.example.com` takes in what is under it, `true` is any; it counts with
  `https` too), `cors` (origins by name, or `true`), `hmr.overlay` (`false`: a build error goes to the browser's console) and `open` (`true` or a page; `--open` on the command
  line, and the environment variable `BROWSER` names the program, or is `none`). Files that start with a dot, certificates and keys (`.pem`, `.key`, `.crt`, `.cer`,
  `.der`, `.p12`, `.pfx`) outside `public/` are not served.
- `server.proxy` of a Vite config passes requests on to another server, as in Vite: a key is what an address starts with, or a pattern when it starts
  with `^`, and the first rule that fits is taken. A rule is a target (`'/api': 'http://localhost:3000'`) or an object with `target`,
  `changeOrigin`, `rewrite`, `bypass`, `configure` (with the events `proxyReq`, `proxyRes`, `proxyReqWs`, `open` and `error`), `ws`, `rewriteWsOrigin`, `secure`,
  `headers`, `auth`, `xfwd`, `prependPath`, `ignorePath`, `method`, `agent`, `localAddress`, `timeout`, `proxyTimeout`, `autoRewrite`, `hostRewrite`,
  `protocolRewrite`, `cookieDomainRewrite`, `cookiePathRewrite` and `selfHandleResponse`. Plugins can add rules in their `config` hook, and their
  middlewares see a request first. Answers go on while they come in, so event streams and WebSockets work, with `--https` too. A request that the server
  would refuse (from another site, or under a foreign host name) is not passed on. A target that cannot be reached is a 500 and a message.
- `rkp serve ... --https` (`https: true` in the JS API) serves over HTTPS: a Node.js process (so Node is needed, as for
  plugins) speaks TLS on the public port and passes requests, event streams included, to the dev server on the loopback.
  By default a self-signed certificate for `localhost`, `127.0.0.1`, `::1` (and `--host`, when it is a name or address) is
  made and kept in the cache folder (`$XDG_CACHE_HOME/rathkit` or `~/.cache/rathkit`; `RATHKIT_CERT_DIR` changes it),
  valid for a year and made again when it is about to end; the browser asks you to trust it once. `--https-cert FILE
  --https-key FILE` (PEM; `https: { cert, key }`) use your own, such as one from mkcert. Browsers get HTTP/2 (the many module requests share one connection, and the event stream is a
  stream of it); other clients stay on HTTP/1.1.

## What a Vite user expects of the development server, and what checks it

| | Checked by |
|---|---|
| `server.proxy`: rules, event streams, WebSockets, over HTTP and HTTPS | `tools/run-proxy.mjs` |
| `server.port`, `strictPort`, `host`, `headers`, `allowedHosts`, `cors`, `open` | `tools/run-serve-config.mjs` |
| HTTPS, with a certificate of its own or a given one | `tools/run-https.mjs`, `tools/run-serve-config.mjs` |
| Middlewares of plugins (`configureServer`), `transformIndexHtml` | `tools/run-serve.mjs` |
| `handleHotUpdate` and `hotUpdate`, `server.moduleGraph` | `tools/run-hot-update.mjs` |
| `import.meta.hot`: `accept`, `dispose`, `prune`, `data`, `decline`, `invalidate` | `tools/run-hmr.mjs` |
| The error overlay: shown over a page that goes on, and gone with the fix | `tools/run-hmr.mjs`, in a browser |
| React Fast Refresh, and hot updates of Vue and Svelte components | `tools/run-hmr.mjs`, in a browser |
| A changed config: the server starts again at the same address | `tools/run-serve.mjs` |
| Html pages as entries, several of them, in folders, with a router | `tools/run-serve-pages.mjs` |
