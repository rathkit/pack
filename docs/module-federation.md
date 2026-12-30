# Module federation

Part of the [Rathkit Pack](../README.md) documentation.

- Module federation: an application offers modules to others (`exposes`), takes modules from other applications
  (`remotes`), and agrees with them on one copy of each package they have in common (`shared`). The options are
  those of `ModuleFederationPlugin`; give them as `--federation FILE.json`, as `federation` in `rathkit.config.*`, or
  by putting the plugin from `@module-federation/enhanced/rspack` / `webpack` (or `federation()` from
  `@module-federation/vite`) in the config's `plugins`: the plugin is only read for its options, the bundler does the
  work. It needs the esm format and `--outdir`; the output is split. The runtime that does this is built in
  (`@module-federation/runtime` and `@module-federation/enhanced/runtime` import it, so there is one instance), and
  it speaks the container protocol of webpack, rspack and the Vite plugin. Checked in a browser: a host built here loads a
  remote built by rspack, and a host built by rspack loads a remote built here; a host built here also loads a remote
  built by Vite with `@module-federation/vite`. (`federation()` from that package is not run: its options are read and
  the bundler does the work, so options it has beyond those of `ModuleFederationPlugin` are ignored. As with that plugin,
  the container is then an ES module, which a host names with `type: 'module'`.) The entry can be a page, whose scripts and
  style sheets are built.
  - `exposes` become chunks that the container (`remoteEntry.js`, or an ES module with `library: { type: "module" }`;
    `var`, `window`, `self`, `global`, `this`, `assign`, `commonjs`, `umd`) loads on request, and `mf-manifest.json`
    lists them with the shared packages and their files (`manifest: false` writes none, `manifest.fileName` renames it).
  - `remotes` take `name@url`, `script url`, `{ external, shareScope, type }`, manifest URLs (`.json`), and code:
    `promise <expression>` / `var <expression>` give the container (or a promise of it) and `internal <module>` is a module of
    your application. `remoteType` (or `type` on one remote) says how an entry is loaded: a script that defines a global (the
    default), an ES `module`, `commonjs`, a SystemJS module (`system`), or a script that calls a function named like the
    remote (`jsonp`). `import x from "remote/Button"`, `require` and
    `import()` all work, and named imports need no list of exports. A static import of a remote waits for it to load before the
    importing code runs, and so does any chunk with application code in it.
  - `shared` takes `singleton`, `requiredVersion` (from your `package.json` when not given), `strictVersion`, `eager`,
    `version`, `shareScope`, `import: false` (only consume), and a key ending in `/` for everything below a package
    (`lodash-es/`). `include` / `exclude` (`{ version, request, fallbackVersion }`) leave a copy out of sharing, so this
    application uses its own. `treeShaking` also writes the package with only the exports the application reads, in a file of
    its own (an ES module package; other shared packages it reads are shared as usual), which is used when it has all that is
    read and the full copy is not fetched. While watching, the copy is built again only when a file it is made of changes. Every copy on
    offer is put in the share scope and one is chosen by `shareStrategy` (`version-first`, or `loaded-first`), with npm's
    version range rules (checked against `semver`). A shared package that reads another (React DOM reads React) is loaded
    after it.
  - `runtimePlugins` (`"./plugin.js"` or `["./plugin.js", params]`) run in the runtime with the hooks of the other
    runtimes: `beforeRequest`, `afterResolve`, `onLoad`, `errorLoadRemote`, `beforeLoadShare`, `resolveShare`,
    `loadEntry`, `createScript`, `fetch` and more.
  - `dts`: a remote with TypeScript exposes publishes `@mf-types.zip` (and `@mf-types.d.ts`, the unpacked folder) beside
    its manifest, written with the project's `typescript`; a host with a `tsconfig.json` reads the zip of each remote
    that is up into `@mf-types/` and makes `remote/expose` found by the editor through a folder of the remote's name in
    `node_modules` (not where an installed package has that name). Nothing in the project's settings changes;
    `dts: { consumeTypes: { updateTsConfig: true } }` also adds a `paths` entry per module to `tsconfig.json`. `dts: false`,
    or `generateTypes` / `consumeTypes` set to `false`, turn either half off. While watching, types are written and read
    beside the build.
  - `getPublicPath` (the body of a function that returns the address the container's files are served from) is used for the
    container. `dts.generateTypes` honors `outputDir`, `generateAPITypes`, `additionalFilesToCompile` and `abortOnError` (a type
    error stops the build; by default it is a warning), and `dts.consumeTypes` honors `timeout`, `maxRetries`, `remoteTypeUrls`
    (an object of `{ zip, api }` by remote name) and `abortOnError` (types that cannot be read stop the build). `dev.disableLiveReload`
    stops pages from reloading when a served remote builds again, and `dev.disableHotTypesReload` stops types being read again while
    watching. Settings of how the real plugin is arranged inside webpack or rspack (`runtime`, `implementation`, `async`,
    `virtualRuntimeEntry`, the `treeShaking*` directories, `deleteTypesFolder`) change nothing a program can see and are accepted.
    `generateTypes` also honors `compilerInstance` (`tsc`, or the command of another compiler such as `vue-tsc`, run on a project file
    written for it), `extractThirdParty` (the declarations of the packages the types import travel in the zip, minus `exclude`),
    `extractRemoteTypes` (so do the types this application has read of its own remotes) and `afterGenerate` (a function in
    `rathkit.config.*`, called with the files written; it is run from its source text, so it can use only what it defines). `consumeTypes` also honors
    `family` (4 or 6), `remoteTypesFolder` (the archive's name when a manifest does not say), and `consumeAPITypes` with `runtimePkgs`
    (an `index.d.ts` in the types folder that types `loadRemote`). Unlike the real plugin, where `abortOnError` is on by default, a type
    error or an unreadable remote is a warning unless `abortOnError` is set. `bridge` works as in the real plugin: with
    `@module-federation/bridge-react` installed and not turned off, `react-router-dom` is read through the bridge's router for the
    version of React Router the project has (and cannot be shared). The one setting that is named in a warning is `dts.implementation`,
    since another implementation of the types plugin is not run.
  - `serve` does the same in development: the build is in memory, `remoteEntry.js` and the manifest are served to pages
    of other local dev servers (`--cors-origin ORIGIN` adds other origins), and a change rebuilds the remote and
    reloads the pages of hosts that use it.
  - `@module-federation/vite`'s `federation()` is read for its options by default. With `--real-federation-plugin`
    the plugin itself is run by the plugin layer, and its remote loads in a host built here.
  - A package with `treeShaking` is shared whole (with a warning) when it is CommonJS. `promise`, `var` and `internal`
    addresses are code from the config, used as written. A regular expression in `include` / `exclude` `request` keeps its
    flags. Types read by a host are kept up to date while watching: remotes are asked again (at most every ten seconds), a zip
    that has not changed leaves the files alone, and the folders in `node_modules` are put back after packages are installed.
    Under `nodenext` the types are found from ES and CommonJS projects alike.
