/** Options for {@link build} and {@link serve}: what the `rkp` command takes as flags. */
export interface Options {
  /** Files to build, or html pages (their module scripts and style sheets are built and the page is written again). */
  entries: string | string[];
  /** Where relative paths are taken from. Default: the current directory. */
  cwd?: string;
  /** esbuild's names, for what `entries` and `cwd` are: file names only (not esbuild's object or `{ in, out }` forms). */
  entryPoints?: string | (string | { in: string; out: string })[] | Record<string, string>;
  absWorkingDir?: string;
  /** Accepted when `true`: this program always bundles. */
  bundle?: true;
  /** `'ascii'` writes other characters as escapes in scripts. The default, `'utf8'`, keeps them as they are. */
  charset?: 'utf8' | 'ascii';
  /** Accepted and ignored: what is reported is in the result's `warnings` and `errors`. */
  logLevel?: 'verbose' | 'debug' | 'info' | 'warning' | 'error' | 'silent';
  color?: boolean;
  logLimit?: number;
  /** Added to the environment of the program (and of plugins). */
  env?: Record<string, string>;
  /** Stops the program when aborted. */
  signal?: AbortSignal;

  /** One output file. A single entry, or entries that share one file. */
  outfile?: string;
  /** A folder of output files (needed for splitting, pages and federation). */
  outdir?: string;
  /** Default `esm`. A page cannot be `cjs`. */
  format?: 'esm' | 'cjs' | 'iife' | 'umd' | 'amd';
  /** The global an `iife` assigns its exports to. */
  globalName?: string;
  /** For an `iife`: the global each external module is read from, `{ react: 'React' }`. */
  globals?: Record<string, string>;
  /** What the default import of an external module is in `cjs`, `umd` and `iife`. `auto` (the default): its `default` if it says `__esModule`, but the whole module for a file that Node runs as an ES module. `default`: always the whole. `compat`: by `__esModule` everywhere. */
  interop?: 'auto' | 'default' | 'compat';
  /** The version of JavaScript the output may use: `es2015` to `es2025`, `esnext` (the default; nothing is rewritten), or engines with versions (`chrome80`, `safari13.1`, `node18`, `firefox78`, `ios14.5`, `edge90`, `opera70`), alone or in a comma-separated list with years: only what one of them lacks is rewritten. Newer syntax is rewritten, or the build stops saying what could not be: BigInt literals cannot be, top-level await only in a single file that exports nothing, and some others are not yet. */
  target?: string;
  /** `true` is whitespace, identifiers and syntax together. */
  minify?: boolean | { whitespace?: boolean; identifiers?: boolean; syntax?: boolean };
  keepNames?: boolean;
  /** `true` is `linked`: a `.map` file and a comment pointing at it. */
  sourcemap?: boolean | 'linked' | 'inline' | 'external';
  /** `false` leaves the original text out of the map. */
  sourcesContent?: boolean;
  /** Code shared by entries and loaded with `import()` goes to files of its own (`esm` only). */
  splitting?: boolean;
  /** `false` keeps everything. Default `true`. */
  treeShaking?: boolean;
  /** `browser` does not treat Node's built-in modules as external. Default `node`. */
  platform?: 'node' | 'browser';
  /** The program is for a server: `import.meta.env.SSR` is true, installed packages stay outside, and no style sheets or copied files are written. */
  ssr?: boolean;
  /** The environment of the Vite config to build (`ssr`, or a name in its `environments`). */
  environment?: string;
  /** Text put before the code of every file: for scripts (a string), or for each kind of file. */
  banner?: string | { js?: string; css?: string };
  /** Text put after the code of every file. */
  footer?: string | { js?: string; css?: string };
  /** Remove every `console.*(...)` call, every `debugger` statement, or every call of the function with this name (`'assert'`, `'log.debug'`), with all that only its arguments need. */
  drop?: Array<'console' | 'debugger' | (string & {})>;
  /** Remove every statement with one of these labels: `DEV: check()`. */
  dropLabels?: string[];
  /** Names whose calls have no effects (`'styled.div'`), as if each carried a `@__PURE__` comment: an unused call is removed, if what it is given has no effects either. */
  pure?: string[];
  /** `external` leaves every package import out of the output (paths and aliases are still bundled). Default `bundle`. */
  packages?: 'external' | 'bundle';
  /** The extensions tried for an import without one, with or without the dot. Default `.tsx .ts .jsx .js .mjs .cjs .mts .cts .json`. */
  resolveExtensions?: string[];
  /** Keep a symbolic link's own path instead of the real file's. */
  preserveSymlinks?: boolean;
  /** Let the build write over one of its own input files (it stops with an error otherwise). */
  allowOverwrite?: boolean;
  /** Plugins: objects with hooks (kept in this process; see `Plugin`), or `{ module }` to load one where the build runs. They come after those of the config file. */
  plugins?: Array<Plugin | PluginModule | Array<Plugin | PluginModule>>;
  /** `serve` only: serve over HTTPS. `true` makes (and keeps) a self-signed certificate for localhost that the browser has to be told to trust; give `{ cert, key }` (PEM files) to use your own, such as one made by mkcert. Needs Node.js. */
  https?: boolean | { cert?: string; key?: string };
  /** `serve` only: replace changed modules in the open page (`import.meta.hot.accept`) instead of reloading it. The modules are a table of functions, not one scope-hoisted program; it does not work with module federation. */
  hmr?: boolean;
  /** With `hmr`: React Fast Refresh, so components keep their state when their module is replaced. On by default when the project has `react` and `react-refresh` installed; `true` requires them, `false` turns it off. */
  reactRefresh?: boolean;
  /** Write declaration files (`.d.ts`) for the entries with the project's own `typescript` package: one for each source file, laid out beside the output. */
  dts?: boolean;
  /** The folder for the declaration files, when not the output folder (implies `dts`). */
  dtsDir?: string;
  /** With `dts`: one `.d.ts` for each entry (named after it) instead of one for each source file: everything the entry reaches by relative imports is merged in, names two files share are told apart, and what comes from a package stays an import. */
  dtsBundle?: boolean;
  /** Write what went into the build and what came out, as JSON in the shape of esbuild's metafile, to this file (the result has it too). */
  metafile?: string;
  /** Specifiers left out of the output: a name (which also names what is inside the package, `react` and `react/jsx-runtime`), or a pattern with one `*` (`@scope/*`, `*.png`). */
  external?: string[];
  /** Conditions of `exports` and `imports` maps, besides the usual ones. */
  conditions?: string[];
  mainFields?: string[];
  /** A name, and anything below it, resolves to a path. */
  alias?: Record<string, string>;
  /** Expressions replaced by values: `{ 'process.env.NODE_ENV': '"production"' }`. */
  define?: Record<string, string>;
  /** How files with an extension are loaded: `{ '.svg': 'dataurl' }` (text, base64, dataurl, binary, file, copy, empty, css, local-css). */
  loader?: Record<string, 'text' | 'base64' | 'dataurl' | 'binary' | 'file' | 'copy' | 'empty' | 'css' | 'local-css'>;
  /** What becomes of the comments that say who wrote code and under what terms (`/*! ... *\/`, `@license`, `@preserve`). Many licenses ask for the notice to go with copies of the code, so choose other than the default for a build you give to others: left out (`none`, the default), put after the code of the file that has it (`eof`), put in `NAME.LEGAL.txt` and named at the end of the file (`linked`), or put in that file without a mention (`external`). */
  legalComments?: 'eof' | 'none' | 'linked' | 'external';
  /** Features the output may use or not, whatever `target` says, by esbuild's names: `{ 'async-await': false }`. */
  supported?: Record<string, boolean>;
  /** Files whose named exports stand in for the globals of the same names (`Buffer`, `process`) in every module that uses one; a file no module needs is not bundled. */
  inject?: string[];
  /** The names of entry files, with `[name]` and `[hash]` filled in (a hash of what is in the file and in the files it loads, so a name changes when anything the file runs does), and folders: `js/[name].[hash]`. Default `[name]`. */
  entryNames?: string;
  /** The names of the other files (shared code, `import()`ed code), with `[name]` and `[hash]`, and folders. Default `[name]-[hash]`. */
  chunkNames?: string;
  /** With `splitting` and `format: 'iife'`: the global that the scripts find one another by. Default `rkpChunks`; two programs of one page need two names. */
  chunkGlobal?: string;
  /** The extension of each kind of output file: `{ '.js': '.mjs' }`. */
  outExtension?: { '.js'?: string; '.css'?: string };
  /** The names of copied files; `[name]`, `[hash]` and `[ext]` (no dot) are filled in. */
  assetNames?: string;
  /** What the classes of CSS modules are called: a pattern with `[local]`, `[name]` and `[hash]`. Default `[hash]_[local]`. */
  cssModuleNames?: string;
  /** What copied files' addresses start with. */
  publicPath?: string;
  jsx?: 'automatic' | 'classic' | 'preserve';
  /** Compile JSX to `jsxDEV` of `<jsxImportSource>/jsx-dev-runtime`, told where each element is written (React's development builds). `tsconfig.json` `"jsx": "react-jsxdev"` does the same. */
  jsxDev?: boolean;
  jsxImportSource?: string;
  jsxFactory?: string;
  jsxFragment?: string;
  decoratorMetadata?: boolean;
  experimentalDecorators?: boolean;
  strictNullChecks?: boolean;
  /** A tsconfig given as text or as an object, used in place of any `tsconfig.json`. */
  tsconfigRaw?: string | Record<string, unknown>;
  /** A `tsconfig.json` to use, or `false` for none. */
  tsconfig?: string | false;
  /** A config file that lists plugins (`rathkit.config.mjs`), or `false` to ignore the one next to the project. */
  config?: string | false;
  /** The mode: `import.meta.env.MODE`, which `.env.[mode]` files are read, and what plugins are told. Default `production` (`development` for `serve`). */
  mode?: string;
  /** Where the `.env` files are. Default: the current directory. */
  envDir?: string;
  /** Names of `.env` files and of the environment that reach `import.meta.env`: those that start with one of these. Default `VITE_`. */
  envPrefix?: string | string[];
  /** `false` reads no `.env` files: `import.meta.env` has only `MODE`, `DEV`, `PROD`, `SSR` and `BASE_URL`. */
  envFiles?: boolean;
  /** Module federation: a JSON file, or the options of a `ModuleFederationPlugin`. */
  federation?: string | Record<string, unknown>;
  /** Names of files in the output keep their original paths in maps and `import.meta.url`. */
  originalPaths?: boolean;
  /** `serve` only: other origins that may load this server's files (federation). */
  corsOrigins?: string[];
  /** `serve` only. */
  port?: number;
  /** `serve` only. */
  host?: string;
}

/** What went into a build and what came out: the shape of esbuild's metafile. `bytesInOutput` is an estimate (the original sizes, scaled to the file's size). */
/** What a hook of a plugin object can call. `resolve` and `load` are asynchronous; the rest answer at once, and the hook waits for the build while they do (the plugin object lives in another thread of the build, so a hook blocks on them). Methods that are not listed here are not available to objects passed to the API: put such a plugin in a config file. */
export interface PluginContext {
  meta: { rollupVersion: string; watchMode: boolean };
  resolve(source: string, importer?: string, options?: { skipSelf?: boolean; isEntry?: boolean; custom?: Record<string, unknown> }): Promise<{ id: string; external: boolean | 'absolute' | 'relative'; moduleSideEffects: boolean | 'no-treeshake'; meta: Record<string, unknown> } | null>;
  load(options: { id: string } | string): Promise<{ id: string; code: string | null }>;
  warn(message: string | { message: string }): void;
  info(message: string | { message: string }): void;
  debug(message: string | { message: string }): void;
  error(message: string | { message: string; code?: string }): never;
  addWatchFile(file: string): void;
  emitFile(file: { type: 'asset'; fileName?: string; name?: string; source: string | Uint8Array } | { type: 'chunk'; id: string; fileName?: string; name?: string; importer?: string }): string;
  getFileName(reference: string): string;
  setAssetSource(reference: string, source: string | Uint8Array): void;
  parse(code: string, options?: Record<string, unknown>): Record<string, unknown>;
  getModuleInfo(id: string): Record<string, unknown> | null;
  getModuleIds(): IterableIterator<string>;
  getWatchFiles(): string[];
}

/** The `server` a plugin object's `configureServer` gets: the middlewares are called with the whole request (body buffered) and write the whole response, and what the `ws` sends reaches the open pages. Other parts of Vite's server (`watcher`, `httpServer`, `moduleGraph`) are not there. */
export interface MiddlewareRequest {
  method?: string;
  url?: string;
  headers: Record<string, string | string[] | undefined>;
  on(event: 'data' | 'end' | 'error', listener: (...args: any[]) => void): unknown;
  [Symbol.asyncIterator](): AsyncIterator<Uint8Array>;
}

export interface MiddlewareResponse {
  statusCode: number;
  setHeader(name: string, value: string | string[]): unknown;
  getHeader(name: string): string | undefined;
  writeHead(status: number, headers?: Record<string, string>): unknown;
  write(chunk: string | Uint8Array): boolean;
  end(chunk?: string | Uint8Array): unknown;
}

export interface DevServer {
  root: string;
  config: { root: string; mode: string; command: string };
  middlewares: {
    use(handler: (req: MiddlewareRequest, res: MiddlewareResponse, next: (error?: unknown) => void) => void | Promise<void>): unknown;
    use(route: string, handler: (req: MiddlewareRequest, res: MiddlewareResponse, next: (error?: unknown) => void) => void | Promise<void>): unknown;
  };
  ws: { send(event: string, data?: unknown): void; send(payload: Record<string, unknown>): void };
}

type Hook<A extends unknown[], R> = ((this: PluginContext, ...args: A) => R | Promise<R>) | { order?: 'pre' | 'post' | null; handler: (this: PluginContext, ...args: A) => R | Promise<R> };

/**
 * A plugin written as an object (Rollup's hooks, Vite's `config`, `configResolved`, `transformIndexHtml`, `handleHotUpdate`), kept in this
 * process: the build calls its hooks across a local socket, so what goes in and out is JSON (bytes as `Buffer`), and a hook can keep state in
 * the plugin as usual. `generateBundle` and `writeBundle` see the files with their `code` and `source`, and what they change in those, or remove, is applied.
 */
export interface Plugin {
  name: string;
  enforce?: 'pre' | 'post';
  apply?: 'build' | 'serve';
  options?: Hook<[Record<string, unknown>], Record<string, unknown> | null | void>;
  buildStart?: Hook<[Record<string, unknown>], void>;
  resolveId?: Hook<[source: string, importer: string | undefined, options: { isEntry: boolean; kind?: string; custom?: Record<string, unknown> }], string | null | void | { id: string; external?: boolean | 'absolute' | 'relative'; moduleSideEffects?: boolean | 'no-treeshake' }>;
  load?: Hook<[id: string], string | null | void | { code: string; map?: unknown }>;
  transform?: Hook<[code: string, id: string], string | null | void | { code: string; map?: unknown }>;
  buildEnd?: Hook<[error?: Error], void>;
  renderChunk?: Hook<[code: string, chunk: Record<string, unknown>, options: Record<string, unknown>], string | null | void | { code: string; map?: unknown }>;
  generateBundle?: Hook<[options: Record<string, unknown>, bundle: Record<string, { type: string; fileName: string; code?: string; source?: string | Uint8Array }>, isWrite: boolean], void>;
  writeBundle?: Hook<[options: Record<string, unknown>, bundle: Record<string, { type: string; fileName: string; code?: string; source?: string | Uint8Array }>], void>;
  closeBundle?: Hook<[], void>;
  watchChange?: Hook<[id: string, change: { event: 'create' | 'update' | 'delete' }], void>;
  banner?: Hook<[chunk: Record<string, unknown>], string>;
  footer?: Hook<[chunk: Record<string, unknown>], string>;
  config?: Hook<[config: Record<string, unknown>, env: { command: string; mode: string }], Record<string, unknown> | null | void>;
  configResolved?: Hook<[config: Record<string, unknown>], void>;
  transformIndexHtml?: Hook<[html: string, context: Record<string, unknown>], string | { html: string; tags: unknown[] } | void>;
  handleHotUpdate?: Hook<[context: Record<string, unknown>], unknown[] | void>;
  configureServer?: Hook<[server: DevServer], (() => void) | void>;
  [hook: string]: unknown;
}

/** A plugin made by a module, loaded where the build runs (so it has everything a config file's plugin has): the module's `export` (default `default`), called with `options` if it is a function. */
export interface PluginModule {
  module: string;
  export?: string;
  options?: unknown;
}

export interface Metafile {
  inputs: Record<string, { bytes: number; imports: Array<{ path: string; kind: string; external?: boolean }>; format?: 'esm' | 'cjs' }>;
  outputs: Record<string, { bytes: number; inputs: Record<string, { bytesInOutput: number }>; imports: Array<{ path: string; kind: string; external?: boolean }>; exports: string[]; entryPoint?: string }>;
}

export interface BuildResult {
  ok: true;
  status: 0;
  /** Every file the build wrote, as absolute paths: the output files, source maps, declaration files, license files, copied files, pages, files copied from `public/`, and the metafile. A file the build writes outside the output folder (`dtsDir`, `writeExports`, the `metafile`) is in the list too. */
  files: string[];
  /** The metafile, when `metafile` was asked for. */
  metafile?: Metafile;
  warnings: string[];
  errors: string[];
  stdout: string;
  stderr: string;
}

/** Thrown by {@link build} and {@link serve} when the program fails: the errors it reported are in `errors`, with their place (`src/main.js:3:1: Cannot find './x.js' ...`), and in `message`. */
export class BuildError extends Error {
  status: number | null;
  errors: string[];
  warnings: string[];
  stdout: string;
  stderr: string;
}

/** Builds. Resolves when the program exits with 0; rejects with a {@link BuildError} otherwise. */
export function build(options: Options): Promise<BuildResult>;

export interface Server {
  /** Where it listens, `http://localhost:5173/`. */
  url: string;
  /** Stops the server and resolves when it has ended. */
  close(): Promise<void>;
}

/** Starts the development server: the build in memory with live reload. Resolves once it is listening. */
export function serve(options: Options): Promise<Server>;

export interface RunResult {
  status: number | null;
  signal: string | null;
  stdout: string;
  stderr: string;
}

/** Starts the program with the command line arguments `rkp` takes. A failed run is not an error: look at `status`. */
export function run(args: string[], options?: { cwd?: string; env?: Record<string, string>; signal?: AbortSignal }): Promise<RunResult>;

// The options and results of other tools are typed by their own packages, as the project has them installed. Without a package they are `any`.
// (The comments keep a missing package from being an error of a project that checks declaration files.)

/** The options of `@vercel/ncc`, which has no types of its own. */
export interface NccOptions {
  /** Packages that stay outside, or what is asked for in place of each. A key like `/^name/` is a pattern. */
  externals?: string[] | Record<string, string>;
  /** Only files below this folder are taken along. */
  filterAssetBase?: string;
  minify?: boolean;
  sourceMap?: boolean;
  /** With a map: errors name the places in the sources. On unless it is `false`. */
  sourceMapRegister?: boolean;
  /** What the names in the map start with: `../`. */
  sourceMapBasePrefix?: string;
  /** Scripts that are taken along as files are put together too. */
  assetBuilds?: boolean;
  watch?: boolean;
  /** The file for the licenses of all packages. */
  license?: string;
  target?: string;
  v8cache?: boolean;
  /** An ES module. By default it is what the entry is. */
  esm?: boolean;
  filename?: string;
  mainFields?: string[];
  /** These change nothing here. */
  cache?: string | false;
  quiet?: boolean;
  debugLog?: boolean;
  transpileOnly?: boolean;
  production?: boolean;
}

export interface NccResult {
  code: string;
  map: string | undefined;
  /** The files that belong beside the program. */
  assets: Record<string, { source: Uint8Array | string; permissions: number }>;
  symlinks: Record<string, string>;
  stats: { toJson(): { modules: { name: string; identifier: string; size: number }[] } };
}

export interface NccWatcher {
  handler(call: (answer: NccResult & { err?: Error }) => void): void;
  rebuild(call: () => void): void;
  close(): void;
}

/** What comes after the name of each tool in `rkp(tool, …)`: the first argument of the tool's own function. */
export interface ToolOptions {
  // @ts-ignore
  webpack: import('webpack').Configuration | import('webpack').MultiConfiguration;
  // @ts-ignore
  rspack: import('@rspack/core').Configuration | import('@rspack/core').MultiRspackOptions;
  // @ts-ignore
  esbuild: import('esbuild').BuildOptions;
  // @ts-ignore
  vite: import('vite').InlineConfig;
  // @ts-ignore
  rollup: import('rollup').RollupOptions;
  // @ts-ignore
  rolldown: import('rolldown').InputOptions;
  // @ts-ignore
  rsbuild: NonNullable<Parameters<typeof import('@rsbuild/core').createRsbuild>[0]>;
  // @ts-ignore
  rslib: NonNullable<Parameters<typeof import('@rslib/core').createRslib>[0]>;
  // @ts-ignore
  tsdown: import('tsdown').InlineConfig;
  // @ts-ignore
  tsup: Parameters<typeof import('tsup').build>[0];
  /** The folder of the project. */
  unbuild: string;
  /** The entry file; `''` for what `package.json` asks for. */
  // @ts-ignore
  bun: import('bun').BuildConfig;
  ncc: string;
  // @ts-ignore
  parcel: ConstructorParameters<typeof import('@parcel/core').Parcel>[0];
  // @ts-ignore
  farm: NonNullable<Parameters<typeof import('@farmfe/core').build>[0]>;
  bunchee: string;
  // @ts-ignore
  swc: NonNullable<Parameters<typeof import('@swc/core').bundle>[0]>;
}

/** The arguments after that one. */
export interface ToolRest {
  // @ts-ignore
  webpack: [callback?: (error: Error | null, stats?: import('webpack').Stats & import('webpack').MultiStats) => void];
  // @ts-ignore
  rspack: [callback?: (error: Error | null, stats?: import('@rspack/core').Stats & import('@rspack/core').MultiStats) => void];
  esbuild: [];
  vite: [];
  rollup: [];
  rolldown: [];
  rsbuild: [];
  rslib: [];
  tsdown: [];
  tsup: [];
  // @ts-ignore
  unbuild: Parameters<typeof import('unbuild').build> extends [unknown, ...infer Rest] ? Rest : never;
  // @ts-ignore
  bunchee: Parameters<typeof import('bunchee').bundle> extends [unknown, ...infer Rest] ? Rest : never;
  bun: [];
  ncc: [options?: NccOptions];
  parcel: [];
  farm: [];
  swc: [];
}

/** What the tool's own function returns for the options `O`. */
export interface ToolResults<O> {
  // @ts-ignore
  webpack: O extends readonly unknown[] ? import('webpack').MultiCompiler : import('webpack').Compiler;
  // @ts-ignore
  rspack: O extends readonly unknown[] ? import('@rspack/core').MultiCompiler : import('@rspack/core').Compiler;
  // @ts-ignore
  esbuild: Promise<import('esbuild').BuildResult<O>>;
  // @ts-ignore
  vite: ReturnType<typeof import('vite').build>;
  // @ts-ignore
  rollup: Promise<import('rollup').RollupBuild>;
  // @ts-ignore
  rolldown: Promise<import('rolldown').RolldownBuild>;
  // @ts-ignore
  rsbuild: ReturnType<typeof import('@rsbuild/core').createRsbuild>;
  // @ts-ignore
  rslib: ReturnType<typeof import('@rslib/core').createRslib>;
  // @ts-ignore
  tsdown: Promise<O extends { watch: true | string | readonly string[] } ? import('tsdown').TsdownHandle : import('tsdown').TsdownBundle[]>;
  // @ts-ignore
  tsup: ReturnType<typeof import('tsup').build>;
  // @ts-ignore
  unbuild: ReturnType<typeof import('unbuild').build>;
  // @ts-ignore
  bunchee: ReturnType<typeof import('bunchee').bundle>;
  // @ts-ignore
  bun: Promise<import('bun').BuildOutput>;
  ncc: Promise<NccResult>;
  // @ts-ignore
  parcel: import('@parcel/core').Parcel;
  // @ts-ignore
  farm: ReturnType<typeof import('@farmfe/core').build>;
  // @ts-ignore
  swc: ReturnType<typeof import('@swc/core').bundle>;
}

/** `O` with no option that `All` does not have. (A type that is inferred takes a misspelled name in otherwise.) */
export type Known<O, All> = O & All & { [K in Exclude<keyof O, keyof All>]: never };

/** The tools that `rkp(tool, …)` takes the place of. */
export type Tool = keyof ToolOptions;

export interface Rkp {
  /**
   * Another tool's options: `rkp('webpack', options, callback)` in place of `webpack(options, callback)`. Everything else in the program stays. Needs
   * Node.js 22.15 or later.
   */
  <O extends ToolOptions['esbuild']>(tool: 'esbuild', options: Known<O, ToolOptions['esbuild']>): ToolResults<O>['esbuild'];
  <T extends 'webpack' | 'rspack'>(tool: T, options: Extract<ToolOptions[T], readonly unknown[]>, ...rest: ToolRest[T]): ToolResults<[]>[T];
  (tool: 'tsdown', options: ToolOptions['tsdown'] & { watch: true | string | string[] }): ToolResults<{ watch: true }>['tsdown'];
  (tool: 'ncc', file: string, options: NccOptions & { watch: true }): NccWatcher;
  <T extends Tool>(tool: T, options: ToolOptions[T], ...rest: ToolRest[T]): ToolResults<{}>[T];
  /** Pack's own options: the same as {@link build}. */
  (options: Options): Promise<BuildResult>;
  /** The same as {@link build}. */
  build(options: Options): Promise<BuildResult>;
  /** The same as {@link serve}. */
  serve(options: Options): Promise<Server>;
}

/** The functions of esbuild: `rkp.transform('esbuild', code, options)` in place of `esbuild.transform(code, options)`. */
export interface Rkp {
  // @ts-ignore
  build<O extends import('esbuild').BuildOptions>(tool: 'esbuild', options: Known<O, import('esbuild').BuildOptions>): Promise<import('esbuild').BuildResult<O>>;
  // @ts-ignore
  buildSync<O extends import('esbuild').BuildOptions>(tool: 'esbuild', options: Known<O, import('esbuild').BuildOptions>): import('esbuild').BuildResult<O>;
  // @ts-ignore
  context<O extends import('esbuild').BuildOptions>(tool: 'esbuild', options: Known<O, import('esbuild').BuildOptions>): Promise<import('esbuild').BuildContext<O>>;
  // @ts-ignore
  formatMessages(tool: 'esbuild', messages: import('esbuild').PartialMessage[], options: import('esbuild').FormatMessagesOptions): Promise<string[]>;
  // @ts-ignore
  formatMessagesSync(tool: 'esbuild', messages: import('esbuild').PartialMessage[], options: import('esbuild').FormatMessagesOptions): string[];
  // @ts-ignore
  analyzeMetafile(tool: 'esbuild', metafile: import('esbuild').Metafile | string, options?: import('esbuild').AnalyzeMetafileOptions): Promise<string>;
  // @ts-ignore
  analyzeMetafileSync(tool: 'esbuild', metafile: import('esbuild').Metafile | string, options?: import('esbuild').AnalyzeMetafileOptions): string;
}

/** What `rkp.build` takes and answers. (One signature for these tools: of several that do not fit, TypeScript explains the last one, whichever tool was named.) */
export interface ToolBuilds {
  // @ts-ignore
  rolldown: { options: import('rolldown').BuildOptions; result: Promise<import('rolldown').RolldownOutput> };
  // @ts-ignore
  vite: { options: import('vite').InlineConfig; result: ReturnType<typeof import('vite').build> };
  // @ts-ignore
  farm: { options: NonNullable<Parameters<typeof import('@farmfe/core').build>[0]>; result: ReturnType<typeof import('@farmfe/core').build> };
}

/** The functions of Vite: `rkp.createServer('vite', config)` in place of `createServer(config)`. */
export interface Rkp {
  build<T extends keyof ToolBuilds>(tool: T, config?: ToolBuilds[T]['options']): ToolBuilds[T]['result'];
  // @ts-ignore
  createBuilder(tool: 'vite', config?: import('vite').InlineConfig): Promise<import('vite').ViteBuilder>;
  // @ts-ignore
  createServer(tool: 'vite', config?: import('vite').InlineConfig | import('vite').ResolvedConfig): Promise<import('vite').ViteDevServer>;
  // @ts-ignore
  preview(tool: 'vite', config?: import('vite').InlineConfig): Promise<import('vite').PreviewServer>;
}

/** The functions of Rollup and Rolldown: `rkp.watch('rollup', options)` in place of `watch(options)`. */
export interface Rkp {
  // @ts-ignore
  watch(tool: 'rollup', options: import('rollup').RollupWatchOptions | import('rollup').RollupWatchOptions[]): import('rollup').RollupWatcher;
  // @ts-ignore
  watch(tool: 'rolldown', options: import('rolldown').WatchOptions | import('rolldown').WatchOptions[]): import('rolldown').RolldownWatcher;
  // @ts-ignore
  build(tool: 'rolldown', options: import('rolldown').BuildOptions[]): Promise<import('rolldown').RolldownOutput[]>;
}

/** What `transform` of a tool takes as its options. */
export interface TransformOptionsOf {
  // @ts-ignore
  esbuild: import('esbuild').TransformOptions;
  // @ts-ignore
  swc: import('@swc/core').Options;
}
/** What it returns for the options `O`. */
export interface TransformResults<O> {
  // @ts-ignore
  esbuild: import('esbuild').TransformResult<O>;
  // @ts-ignore
  swc: import('@swc/core').Output;
}
/** What `minify` of a tool takes. */
export interface MinifyArguments {
  // @ts-ignore
  terser: [files: string | string[] | Record<string, string>, options?: import('terser').MinifyOptions];
  // @ts-ignore
  'uglify-js': [files: string | string[] | Record<string, string>, options?: import('uglify-js').MinifyOptions];
  // @ts-ignore
  swc: [code: string | Record<string, string>, options?: import('@swc/core').JsMinifyOptions];
  // @ts-ignore
  'oxc-minify': [file: string, code: string, options?: import('oxc-minify').MinifyOptions];
  // @ts-ignore
  csso: [css: string, options?: import('csso').MinifyOptions & import('csso').CompressOptions];
}
/** What it returns. (`minify` of UglifyJS and csso does not return a promise.) */
export interface MinifyResults {
  // @ts-ignore
  terser: Promise<import('terser').MinifyOutput>;
  // @ts-ignore
  'uglify-js': import('uglify-js').MinifyOutput;
  // @ts-ignore
  swc: Promise<import('@swc/core').Output>;
  // @ts-ignore
  'oxc-minify': Promise<import('oxc-minify').MinifyResult>;
  // @ts-ignore
  csso: import('csso').Result;
}

/** More functions of tools that work on a text: `rkp.transpileModule('typescript', code, options)` in place of `ts.transpileModule(code, options)`. */
export interface Rkp {
  // @ts-ignore
  bundle(tool: 'swc', options?: Parameters<typeof import('@swc/core').bundle>[0]): ReturnType<typeof import('@swc/core').bundle>;
  // @ts-ignore
  transformFile(tool: 'swc', file: string, options?: import('@swc/core').Options): Promise<import('@swc/core').Output>;
  // @ts-ignore
  transformFileSync(tool: 'swc', file: string, options?: import('@swc/core').Options): import('@swc/core').Output;
  /** In place of `transform(options)` of Lightning CSS: the sheet is `options.code`. */
  // @ts-ignore
  transform(tool: 'lightningcss', options: import('lightningcss').TransformOptions<import('lightningcss').CustomAtRules>): import('lightningcss').TransformResult;
  // @ts-ignore
  transformStyleAttribute(tool: 'lightningcss', options: import('lightningcss').TransformAttributeOptions): import('lightningcss').TransformAttributeResult;
  // @ts-ignore
  bundle(tool: 'lightningcss', options: import('lightningcss').BundleOptions<import('lightningcss').CustomAtRules>): import('lightningcss').TransformResult;
  // @ts-ignore
  bundleAsync(tool: 'lightningcss', options: import('lightningcss').BundleAsyncOptions<import('lightningcss').CustomAtRules>): Promise<import('lightningcss').TransformResult>;
  // @ts-ignore
  browserslistToTargets(tool: 'lightningcss', browserslist: string[]): import('lightningcss').Targets;
  // @ts-ignore
  transpileModule(tool: 'typescript', code: string, options: import('typescript').TranspileOptions): import('typescript').TranspileOutput;
  // @ts-ignore
  minify_sync(tool: 'terser', ...rest: MinifyArguments['terser']): import('terser').MinifyOutput;
}

/** What {@link Rkp.transform} takes when no tool is named: one text, and the options of {@link build} that say something about it. */
export interface TextOptions
  extends Pick<
    Options,
    'format' | 'target' | 'minify' | 'keepNames' | 'sourcesContent' | 'charset' | 'banner' | 'footer' | 'drop' | 'pure' | 'define' | 'globalName' | 'interop' | 'jsx' | 'jsxDev' | 'jsxImportSource' | 'jsxFactory' | 'jsxFragment' | 'decoratorMetadata' | 'experimentalDecorators' | 'strictNullChecks' | 'tsconfigRaw' | 'supported'
  > {
  /** The text. Its imports stay as they are. */
  code: string;
  /** What the text is called: the ending says what it is written in (`a.ts`, `a.tsx`, `a.css`), and messages and source maps have the name. Default `input.js`. */
  file?: string;
  /** `true` gives the map as `map`, `'inline'` puts it at the end of the code. */
  sourcemap?: boolean | 'inline';
  legalComments?: 'eof' | 'none';
  /** Shorten the names at the top of the text too. On for an ES module (a file that ends with `.mjs` or `.mts`, or `format: 'esm'`), off for anything else, where a page may use them. */
  topLevel?: boolean;
}
export interface TextResult {
  code: string;
  /** The source map, as JSON. */
  map?: string;
  warnings: string[];
}
/**
 * With an object: Pack's own functions for one text, which reject with, or throw, a {@link BuildError}. With the name of a tool first: that tool's function,
 * `rkp.minify('terser', code, options)` in place of `terser.minify(code, options)`.
 */
export interface Rkp {
  transform(options: TextOptions): Promise<TextResult>;
  transform<T extends keyof TransformOptionsOf, O extends TransformOptionsOf[T]>(tool: T, code: string | (T extends 'esbuild' ? Uint8Array : never), options?: Known<O, TransformOptionsOf[T]>): Promise<TransformResults<O>[T]>;
  transformSync(options: TextOptions): TextResult;
  transformSync<T extends keyof TransformOptionsOf, O extends TransformOptionsOf[T]>(tool: T, code: string | (T extends 'esbuild' ? Uint8Array : never), options?: Known<O, TransformOptionsOf[T]>): TransformResults<O>[T];
  /** {@link Rkp.transform} with `minify: true`. */
  minify(options: TextOptions): Promise<TextResult>;
  minify<T extends keyof MinifyArguments>(tool: T, ...rest: MinifyArguments[T]): MinifyResults[T];
  minifySync(options: TextOptions): TextResult;
  minifySync<T extends 'swc' | 'oxc-minify'>(tool: T, ...rest: MinifyArguments[T]): Awaited<MinifyResults[T]>;
}

/** The functions of Farm: `rkp.start('farm', options)` in place of `start(options)`. */
export interface Rkp {
  // @ts-ignore
  start(tool: 'farm', options?: Parameters<typeof import('@farmfe/core').start>[0]): ReturnType<typeof import('@farmfe/core').start>;
  // @ts-ignore
  watch(tool: 'farm', options?: Parameters<typeof import('@farmfe/core').watch>[0]): ReturnType<typeof import('@farmfe/core').watch>;
  // @ts-ignore
  preview(tool: 'farm', options?: Parameters<typeof import('@farmfe/core').preview>[0]): ReturnType<typeof import('@farmfe/core').preview>;
}
export const rkp: Rkp;

/** The path of the program for this platform (`RATHKIT_PACK_BIN` overrides it). Throws when there is none. */
export function binaryPath(): string;

/** The version of the program. */
export function version(): string;
