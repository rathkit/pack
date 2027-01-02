// The plugin host: runs bundler plugins (Rollup/Vite, esbuild, webpack loaders) for rathkit-pack.
//
// rathkit-pack starts this file with Node and talks to it over stdin/stdout, one JSON message per
// line. A message with a `method` is a request and is answered by a message with the same `id` and
// either `result` or `error`; both sides can ask. Everything the plugins print goes to stderr.
//
// Plugins are normalized to one shape, Rollup's: hooks `resolveId`, `load`, `transform`,
// `buildStart`, `buildEnd`, `renderChunk`, `generateBundle`, `writeBundle`, `closeBundle`. An esbuild
// plugin (`setup(build)`) and webpack `module.rules` loaders become plugins of that shape here.
import { pathToFileURL, fileURLToPath } from 'node:url';
import * as nodeModule from 'node:module';

const { createRequire } = nodeModule;

// Node 22.15 is the oldest release with `module.registerHooks`, which this host needs for the stand-ins of webpack and Parcel; it has `require()` of ES
// modules too. A clear message beats a failure somewhere inside a plugin. (What is asked is whether it is there: Node 23.0 to 23.4 do not have it. In a program that runs in Bun, `rkp('bun', options)` needs none of them.)
if (typeof nodeModule.registerHooks !== 'function' && !(process.versions.bun && globalThis[Symbol.for('rathkit.guest')])) {
  process.stderr.write(`error: plugins need Node.js 22.15 or later, and this is ${process.version}. Install a newer Node, or set RATHKIT_NODE to one.\n`);
  process.exit(1);
}
import os from 'node:os';
import path from 'node:path';
import fs from 'node:fs';
import crypto from 'node:crypto';
import net from 'node:net';
import readline from 'node:readline';
import { spawn, spawnSync } from 'node:child_process';
import { Worker, MessageChannel, receiveMessageOnPort } from 'node:worker_threads';
import { Readable } from 'node:stream';

// ---- transport ---------------------------------------------------------------------------------

// `rkp bundle --app` builds several environments with one set of plugins: each build is a program of its own that talks to a copy of this
// module (`?build=N`) over a local socket, and the copies share this process, and so the plugins and what they keep.
const HOSTED = Symbol.for('rathkit.hosted-builds');
/** Where the number of environments built so far is kept. */
const BUILDS = Symbol.for('rathkit.builds');
const hosted = globalThis[HOSTED]?.get(new URL(import.meta.url).searchParams.get('build')) ?? null;
// `rkp exec` loads a copy (`?app=N`) into the process of a framework, for a builder of Vite's that the framework asked for.
// (`rkp(options)` of the package does too, in the process of a program. It says so in this process, as a `require` has no address.)
const guest = !hosted && (new URL(import.meta.url).searchParams.has('app') || !!globalThis[Symbol.for('rathkit.guest')]);
const ownSource = process.env.RATHKIT_APP && !hosted && !guest ? fs.readFileSync(fileURLToPath(import.meta.url)) : null;

const realWrite = hosted ? hosted.socket.write.bind(hosted.socket) : process.stdout.write.bind(process.stdout);
if (!hosted && !guest) {
  process.stdout.write = (...args) => process.stderr.write(...args);
  for (const name of ['log', 'info', 'debug']) console[name] = (...args) => console.error(...args);
}

/** What is to be sent. Answers that are ready together go in one write: a write costs more than most answers. */
let unsent = '';
const sendUnsent = () => {
  const text = unsent;
  unsent = '';
  if (text) realWrite(text);
};
if (!hosted && !guest) process.on('exit', sendUnsent);
const send = (message) => {
  if (!guest) {
    if (!unsent) process.nextTick(sendUnsent);
    unsent += JSON.stringify(message) + '\n';
    return true;
  }
  // Nobody is at the other end: what would be printed there is printed here.
  if (message.log && message.log !== 'debug') console[message.log === 'error' ? 'error' : message.log === 'warn' ? 'warn' : 'log'](message.message);
  else if (message.method) waiting.get(message.id)?.reject(new Error(`${message.method} is not there outside a build`));
  return true;
};
const waiting = new Map();

/**
 * Vite writes the ids of modules with `/` on Windows too, and its plugins look for that. With one of its configs, every path that comes in from the
 * program is written so, and every one that goes out as the system writes it. (Only what begins with a drive is a path there, `C:`.)
 */
const DRIVE = /^\0?[a-z]:[\\/][^\n]*$/i;
const rewritten = (value, from, to) => {
  if (typeof value === 'string') return DRIVE.test(value) ? value.replace(/^[^?]*/, (file) => file.replaceAll(from, to)) : value;
  if (Array.isArray(value)) return value.map((one) => rewritten(one, from, to));
  if (!value || Object.getPrototypeOf(value) !== Object.prototype) return value;
  return Object.fromEntries(Object.entries(value).map(([key, one]) => [rewritten(key, from, to), key === 'code' ? one : rewritten(one, from, to)]));
};
const windows = process.platform === 'win32';
const inward = (value) => (windows && isVite ? rewritten(value, '\\', '/') : value);
const outward = (value) => (windows && isVite ? rewritten(value, '/', '\\') : value);
/** The requests whose answers are paths. */
const ANSWERS_WITH_PATHS = ['resolveId', 'emittedChunks', 'watchFiles', 'hotUpdate'];
let nextId = 1;
const ask = (method, params) =>
  new Promise((resolve, reject) => {
    const id = `h${nextId++}`;
    waiting.set(id, { resolve, reject });
    send({ id, method, params: outward(params) });
  });
const log = (level, message, extra = {}) => send({ log: level, message: String(message), ...extra });

// ---- state -------------------------------------------------------------------------------------

let root = process.cwd();
let cli = {};
/** What the addresses that loaders write begin with. (Builds that share this process have one each.) */
let publicPathGiven = hosted?.compiler ? undefined : process.env.RATHKIT_PUBLIC_PATH;
let plugins = [];
let configOptions = {};
let resolveExtras = { conditions: [], mainFields: [] };
let configPath;
/** Vite's environment of this build: `client` for a page, `ssr` or another one of the config for a server. `options` is what the config says about it. */
let environment = { name: 'client', server: false, options: {} };
/** What is read of a Vite config with what the plugins' `config` hooks add to it. */
const MERGED = ['ssr', 'environments', 'build', 'builder', 'experimental', 'base', 'publicDir', 'logLevel', 'worker', 'server', 'css'];
let settings = {};
/** Plugins in the order a hook of theirs asks for (`order: 'pre'` or `'post'`). */
const inHookOrder = (list, name) => {
  const place = (plugin) => ({ pre: 0, post: 2 })[plugin[name]?.order] ?? 1;
  return [...list].sort((a, b) => place(a) - place(b));
};
/**
 * A bundle of Rollup is read once and written as often as wanted, each time by a program of its own: what the plugins said while it was read.
 * (`isRead`: this build only writes. It has copies of what plugins may add to.)
 */
const memory = hosted?.memory;
const fromReading = (name, make, copy = (kept) => kept) => (memory?.isRead ? copy(memory[name]) : memory ? (memory[name] ??= make()) : make());
const emitted = fromReading('emitted', () => new Map(), (kept) => new Map([...kept].map(([reference, file]) => [reference, { ...file }]))); // reference -> { fileName, source, owner }
const emittedChunks = fromReading('emittedChunks', () => [], (kept) => kept.map((chunk) => ({ ...chunk }))); // { reference, id, importer, fileName, owner, resolved }
const usedChunkNames = fromReading('usedChunkNames', () => new Set(), (kept) => new Set(kept));
/** Modules whose `moduleParsed` has run in this build, as each was read. */
const parsedEarly = fromReading('parsedEarly', () => new Set());
const watchDeps = fromReading('watchDeps', () => new Map()); // watched file -> ids of the modules that asked for it
let watchMode = false;
const moduleInfo = fromReading('moduleInfo', () => new Map()); // id -> info
const watchFiles = fromReading('watchFiles', () => new Set());
let outputOptionsSeen = {};
let outputGiven = {};
/** The output options hooks read: those of the config, with what this build does about each file's name. */
const outputFor = (options) => {
  const { paths: _, cssFileName: _css, ...given } = outputGiven;
  const names = cli.splitting ? '[name]-[hash].js' : '[name].js';
  return { ...given, entryFileNames: patterns.entry ?? names, chunkFileNames: patterns.chunk ?? names, assetFileNames: cli.assetFileNames ?? 'assets/[name]-[hash][extname]', ...options, ...(hosted?.unwritten ? { dir: hosted.unwritten } : {}) };
};


// The input the `options` hooks left (what `buildStart` is given).
let optionsInput;
const HOOKS = ['resolveId', 'resolveDynamicImport', 'load', 'transform', 'moduleParsed', 'buildStart', 'buildEnd', 'renderChunk', 'generateBundle', 'writeBundle', 'closeBundle', 'closeWatcher', 'watchChange', 'resolveFileUrl', 'renderStart', 'banner', 'footer', 'intro', 'outro'];

const toArray = (v) => (v === undefined || v === null || v === false ? [] : Array.isArray(v) ? v : [v]);
/** `resolve.alias`, an object or a list, as a list. */
const aliasList = (alias) => (Array.isArray(alias) ? alias : Object.entries(alias ?? {}).map(([find, replacement]) => ({ find, replacement })));
const flatten = (list) => toArray(list).flatMap((item) => (Array.isArray(item) ? flatten(item) : [item])).filter(Boolean);
const handlerOf = (hook) => (typeof hook === 'function' ? hook : hook && typeof hook.handler === 'function' ? hook.handler : null);

// Rollup 4 / Vite 6 hook filters: { id, code } each a string, RegExp, or { include, exclude }.
// A filter string with glob characters (`**/*.glsl`, `*.{js,ts}`) is a glob, matched against the path as written and relative to the project; any other string is a part of the id.
const globs = new Map();
const globOf = (pattern) => {
  if (!globs.has(pattern)) {
    let source = '';
    let depth = 0;
    for (let i = 0; i < pattern.length; i++) {
      const c = pattern[i];
      if (c === '*' && pattern[i + 1] === '*') {
        const slash = pattern[i + 2] === '/';
        source += slash ? '(?:.*/)?' : '.*';
        i += slash ? 2 : 1;
      } else if (c === '*') source += '[^/]*';
      else if (c === '?') source += '[^/]';
      else if (c === '{') (depth++, (source += '(?:'));
      else if (c === '}' && depth > 0) (depth--, (source += ')'));
      else if (c === ',' && depth > 0) source += '|';
      else source += c.replace(/[.+^$()|[\]\\]/g, '\\$&');
    }
    globs.set(pattern, new RegExp(`^${source}$`));
  }
  return globs.get(pattern);
};
const matchesFilter = (filter, value) => {
  if (filter === undefined || filter === null) return true;
  const relative = path.isAbsolute(value) ? path.relative(root, value).split(path.sep).join('/') : value;
  const test = (pattern) => (pattern instanceof RegExp ? ((pattern.lastIndex = 0), pattern.test(value)) : typeof pattern === 'string' ? (/[*?{]/.test(pattern) ? globOf(pattern).test(value) || globOf(pattern).test(relative) : value.includes(pattern) || value === pattern) : false);
  if (typeof filter === 'string' || filter instanceof RegExp || Array.isArray(filter)) return toArray(filter).some(test);
  const include = toArray(filter.include);
  const exclude = toArray(filter.exclude);
  if (exclude.some(test)) return false;
  return include.length === 0 || include.some(test);
};

const fileNameOf = (name, source, pattern = 'assets/[name]-[hash][extname]') => {
  const ext = path.extname(name);
  const base = path.basename(name, ext);
  const hash = crypto.createHash('sha256').update(source).digest('hex').slice(0, 8);
  if (typeof pattern === 'function') pattern = pattern({ type: 'asset', name, names: [name], originalFileName: null, originalFileNames: [], source });
  return pattern.replace('[name]', base).replace(/\[hash(?::\d+)?\]/, hash).replace('[extname]', ext).replace('[ext]', ext.slice(1));
};

// ---- the plugin context ------------------------------------------------------------------------

/** `skips`: the `this.resolve` calls that led here, each with the plugin that made it (see `resolveId`). */
const createContext = (plugin, owner = 'build', skips = []) => {
  let surroundings;
  const context = {
    get meta() {
      return { rollupVersion: '4.40.0', watchMode, rathkit: true };
    },
    debug: (m) => log('debug', typeof m === 'function' ? m() : m?.message ?? m),
    info: (m) => log('info', typeof m === 'function' ? m() : m?.message ?? m),
    warn: (m) => log('warn', `[${plugin.name}] ${typeof m === 'function' ? m().message ?? m() : m?.message ?? m}`),
    error: (m) => {
      const e = typeof m === 'string' ? new Error(m) : Object.assign(new Error(m?.message ?? String(m)), m);
      e.plugin = plugin.name;
      throw e;
    },
    resolve: async (source, importer, options = {}) => {
      const skipSelf = options.skipSelf !== false;
      // As in Rollup, a plugin that comes back to a question of its own gets no answer, and goes on without.
      if (skipSelf && skips.some((s) => s.plugin === plugin && s.source === source && s.importer === importer)) return null;
      const skip = skipSelf ? [...skips, { plugin, source, importer }] : skips;
      const result = await resolveId(source, importer, { isEntry: !!options.isEntry, kind: options.kind ?? 'import-statement', custom: options.custom, attributes: options.attributes ?? {} }, skip);
      if (!result) return null;
      return { id: result.id, external: result.external ?? false, moduleSideEffects: result.moduleSideEffects ?? true, meta: result.meta ?? {}, syntheticNamedExports: false, attributes: {}, resolvedBy: result.resolvedBy ?? 'rathkit' };
    },
    load: async (options) => {
      const id = typeof options === 'string' ? options : options.id;
      const loaded = await cachedLoad(id);
      let code = loaded?.code ?? null;
      if (code === null && !loaded?.bytes && !id.startsWith('\0') && fs.existsSync(id)) code = await fs.promises.readFile(id, 'utf8');
      let transformed = null;
      if (code !== null) transformed = await cachedTransform(code, id, loaded?.moduleType);
      return moduleInfoFor(id, { code: transformed?.code ?? code });
    },
    emitFile: (file) => {
      if (file.type === 'chunk') {
        // Chunk names are decided now, so `getFileName` and `import.meta.ROLLUP_FILE_URL_` can use them at once.
        // A name made from a virtual module's id (`\0virtual:x`) may hold characters a file name cannot, as in Rollup's default sanitizeFileName.
        const sanitize = (name) => name.replace(/[\u0000-\u001f"#$%&*+,:;<=>?[\]^`{|}\u007f]/g, '_');
        const wanted = sanitize(file.fileName && !/(^|\/)\.{0,2}(\/|$)|\\/.test(file.fileName) ? file.fileName : path.basename(file.fileName ?? `${file.name ?? path.basename(file.id, path.extname(file.id))}.js`));
        if (file.fileName && wanted !== file.fileName) log('warn', `[${plugin.name}] the chunk file name ${file.fileName} is written as ${wanted}`);
        let fileName = wanted;
        for (let n = 2; usedChunkNames.has(fileName); n++) fileName = wanted.replace(/(\.js)?$/, `-${n}$1`);
        usedChunkNames.add(fileName);
        const reference = `ref${emitted.size + 1}`;
        emitted.set(reference, { fileName, name: file.name, owner, chunk: true });
        emittedChunks.push({ reference, id: file.id, importer: file.importer, fileName, owner, resolved: null });
        return reference;
      }
      if (file.type === 'prebuilt-chunk') {
        const reference = `ref${emitted.size + 1}`;
        emitted.set(reference, { fileName: file.fileName, source: file.code, name: file.name, owner, prebuilt: true });
        return reference;
      }
      const source = file.source ?? '';
      const fileName = file.fileName ?? fileNameOf(file.name ?? 'asset', source, cli.assetFileNames);
      const reference = `ref${emitted.size + 1}`;
      emitted.set(reference, { fileName, source, name: file.name, owner, explicit: file.fileName !== undefined, needsSource: file.source === undefined });
      return reference;
    },
    setAssetSource: (reference, source) => {
      const file = emitted.get(reference);
      if (file) {
        file.source = source;
        if (file.needsSource && !file.explicit) file.fileName = fileNameOf(file.name ?? 'asset', source, cli.assetFileNames);
      }
    },
    getFileName: (reference) => {
      const file = emitted.get(reference);
      if (!file) throw new Error(`Unknown file reference ${reference}`);
      return file.fileName;
    },
    getModuleInfo: (id) => moduleInfo.get(id) ?? null,
    getModuleIds: () => moduleInfo.keys(),
    addWatchFile: (file) => {
      const id = inward(file);
      watchFiles.add(id);
      if (owner !== 'build') {
        if (!watchDeps.has(id)) watchDeps.set(id, new Set());
        watchDeps.get(id).add(owner);
      }
    },
    getWatchFiles: () => [...watchFiles],
    parse: (code, options) => parseModule(code, options),
    cache: { get: () => undefined, set: () => {}, has: () => false, delete: () => false },
    // Made when it is asked for: few plugins do, and it holds the whole config.
    get environment() {
      return (surroundings ??= environmentOf());
    },
    set environment(value) {
      surroundings = value;
    },
  };
  return context;
};

// `this.parse` is synchronous, so it cannot ask the bundler over the message channel; it runs the
// bundler's own parser (`--estree`) as a child process and reads the ESTree it prints.
const parsed = new Map();
// A worker owns one long-lived `rkp --estree-server` process; the main thread asks it a question and
// waits for the answer with Atomics.wait, so plugins can call `this.parse` as the synchronous function it is.
const SERVER_WORKER = `
const { workerData, parentPort } = require('node:worker_threads');
const { spawn } = require('node:child_process');
const { exe, port, signal } = workerData;
const child = spawn(exe, ['--estree-server'], { stdio: ['pipe', 'pipe', 'inherit'] });
let pending = Buffer.alloc(0);
child.stdout.on('data', (chunk) => {
  pending = Buffer.concat([pending, chunk]);
  const newline = pending.indexOf(10);
  if (newline < 0) return;
  const length = Number(pending.subarray(0, newline).toString());
  if (pending.length < newline + 1 + length) return;
  const text = pending.subarray(newline + 1, newline + 1 + length).toString('utf8');
  pending = pending.subarray(newline + 1 + length);
  port.postMessage(text);
  Atomics.store(signal, 0, 1);
  Atomics.notify(signal, 0);
});
child.on('exit', () => {
  port.postMessage(JSON.stringify({ error: 'the parser process stopped', pos: 0 }));
  Atomics.store(signal, 0, 1);
  Atomics.notify(signal, 0);
});
parentPort.on('message', ({ kind, code }) => {
  const bytes = Buffer.from(code, 'utf8');
  child.stdin.write(kind + ' ' + bytes.length + '\\n');
  child.stdin.write(bytes);
});
`;
let parseServer = null;
/** One question to the parser process: `kind` is 'm' (module first), 's' (script first) or 'g' (free variables). */
const askParser = (kind, code) => {
  const exe = process.env.RATHKIT_EXE;
  if (!exe) throw new Error('this.parse() needs the rathkit-pack program, which started this host');
  if (!parseServer) {
    const signal = new Int32Array(new SharedArrayBuffer(4));
    const { port1, port2 } = new MessageChannel();
    const worker = new Worker(SERVER_WORKER, { eval: true, workerData: { exe, port: port2, signal }, transferList: [port2] });
    worker.unref();
    parseServer = { worker, signal, port: port1 };
  }
  const { worker, signal, port } = parseServer;
  Atomics.store(signal, 0, 0);
  worker.postMessage({ kind, code });
  Atomics.wait(signal, 0, 0);
  return receiveMessageOnPort(port).message;
};

export const parseModule = (code, options = {}) => {
  const script = !!options.allowReturnOutsideFunction || options.sourceType === 'script';
  if (options.jsx) throw new Error('this.parse() does not read JSX');
  const key = `${script ? 's' : 'm'}${code}`;
  const hit = parsed.get(key);
  if (hit) return structuredClone(hit);
  let tree;
  try {
    tree = JSON.parse(askParser(script ? 's' : 'm', code));
  } catch (error) {
    throw new Error(`this.parse() failed: ${error.message}`);
  }
  if (tree.error) {
    // Line and column of the failure, as Rollup and acorn report it.
    const before = code.slice(0, tree.pos);
    const line = before.split('\n').length;
    const error = new SyntaxError(`${tree.error} (${line}:${tree.pos - before.lastIndexOf('\n') - 1})`);
    error.pos = tree.pos;
    error.loc = { line, column: tree.pos - before.lastIndexOf('\n') - 1 };
    error.code = 'PARSE_ERROR';
    throw error;
  }
  if (parsed.size > 64) parsed.delete(parsed.keys().next().value);
  parsed.set(key, tree);
  return structuredClone(tree);
};

const environmentOf = () => {
  if (hosted) return hosted.target;
  const config = viteConfig();
  return { name: environment.name, mode: cli.serve ? 'dev' : 'build', config, logger: config.logger, plugins, getTopLevelConfig: () => config };
};

/** `rollupOptions` is another name of `rolldownOptions`, as in Vite's own configurations: what is written to the one is in the other. */
const linkOptions = (section) => (section.rolldownOptions ? Object.defineProperty(section, 'rollupOptions', { get: () => section.rolldownOptions, set: (value) => { section.rolldownOptions = value; }, configurable: true, enumerable: true }) : section);

/** Vite's `mergeConfig` for plain data: objects are merged, lists are joined, and anything else replaces what was there. */
const mergeSettings = (a, b) => {
  if (b === undefined || b === null) return a;
  if (a === undefined || a === null) return b;
  if (Array.isArray(a) || Array.isArray(b)) return a === true || b === true ? true : [...toArray(a), ...toArray(b)];
  const plain = (v) => Object.prototype.toString.call(v) === '[object Object]';
  if (!plain(a) || !plain(b)) return b;
  const merged = { ...a };
  // (Two names of one setting: one side may say it by the older, the other by the newer.)
  const isLinked = a.rolldownOptions || b.rolldownOptions;
  for (const key of Object.keys(b)) if (!isLinked || !/^roll(?:up|down)Options$/.test(key)) merged[key] = mergeSettings(merged[key], b[key]);
  if (!isLinked) return merged;
  merged.rolldownOptions = mergeSettings(a.rolldownOptions ?? a.rollupOptions, b.rolldownOptions ?? b.rollupOptions);
  return linkOptions(merged);
};

const viteConfig = () => {
  const config = resolvedSettings();
  // Every environment, with settings of its own (`client` and `ssr` are always there, as in Vite); the one that is built has those of the build.
  config.environments = Object.fromEntries([...new Set(['client', 'ssr', ...Object.keys(settings.environments ?? {}), environment.name])].map((name) => {
    const built = name === environment.name;
    const options = built ? environment.options : settings.environments?.[name] ?? {};
    const consumer = built ? config.consumer : options.consumer ?? (name === 'client' ? 'client' : 'server');
    const build = { ...config.build, ssr: consumer === 'server', ...(options.build ?? {}), emitAssets: options.build?.emitAssets ?? consumer === 'client' };
    return [name, { consumer, define: options.define ?? {}, resolve: { ...config.resolve, ...(built ? {} : options.resolve ?? {}) }, build }];
  }));
  return config;
};

const resolvedSettings = () => ({
  root,
  mode: cli.mode ?? 'production',
  command: cli.serve ? 'serve' : 'build',
  isProduction: (cli.mode ?? 'production') === 'production',
  base: settings.base ?? wp.config?.base ?? '/',
  build: { sourcemap: !!cli.sourcemap, minify: !!cli.minify, target: 'esnext', outDir: cli.outdir ?? 'dist', assetsDir: 'assets', assetsInlineLimit: 4096, cssCodeSplit: true, modulePreload: true, manifest: false, ssrManifest: false, write: true, emptyOutDir: null, copyPublicDir: true, lib: false, rollupOptions: {}, rolldownOptions: {}, ssr: environment.server, emitAssets: !environment.server || environment.options.build?.emitAssets === true },
  define: configOptions.define ?? {},
  resolve: { alias: configOptions.alias ?? [], conditions: [...resolveExtras.conditions], mainFields: [...resolveExtras.mainFields], external: environment.options.resolve?.external ?? [], noExternal: environment.options.resolve?.noExternal ?? [], extensions: ['.mjs', '.js', '.mts', '.ts', '.jsx', '.tsx', '.json'] },
  plugins: [],
  env: { MODE: cli.mode ?? 'production', DEV: (cli.mode ?? 'production') !== 'production', PROD: (cli.mode ?? 'production') === 'production', BASE_URL: '/', SSR: environment.server },
  optimizeDeps: { force: false, include: [], exclude: [], extensions: [] },
  // Files Vite would turn into a URL by default (a plugin asks before it loads a file as text).
  assetsInclude: (file) => /\.(?:png|jpe?g|gif|svg|webp|avif|ico|bmp|woff2?|ttf|otf|eot|mp4|webm|ogg|mp3|wav|flac|aac|pdf)(?:[?#].*)?$/i.test(String(file)),
  consumer: environment.server ? 'server' : 'client',
  preview: {},
  experimental: settings.experimental ?? {},
  builder: settings.builder,
  logLevel: settings.logLevel,
  configFile: configPath,
  inlineConfig: { root, mode: cli.mode ?? 'production', configFile: configPath },
  ssr: settings.ssr ?? {},
  server: { hmr: true, ...settings.server, middlewareMode: false },
  logger: { info: (m) => log('info', m), warn: (m) => log('warn', m), warnOnce: (m) => log('warn', m), error: (m) => log('error', m), clearScreen() {}, hasWarned: false },
  css: {},
  esbuild: {},
  // Vite's resolver for a plugin's own use (what @tailwindcss/vite follows `@import` with).
  createResolver: () => async (id, importer) => {
    const result = await resolveId(id, importer, { isEntry: false, kind: 'import-statement', attributes: {} }, null);
    return result && !result.external ? result.id : undefined;
  },
  cacheDir: path.join(root, 'node_modules/.rathkit'),
  publicDir: settings.publicDir === false ? '' : path.resolve(root, settings.publicDir ?? 'public'),
});

const moduleInfoFor = (id, extra = {}) => {
  // The same object as before, changed: a plugin that kept it sees what is learned later, as with Rollup's.
  const info = moduleInfo.get(id) ?? { id, code: null, ast: null, isEntry: false, isExternal: false, isIncluded: true, importers: [], dynamicImporters: [], importedIds: [], dynamicallyImportedIds: [], importedIdResolutions: [], dynamicallyImportedIdResolutions: [], meta: {}, moduleSideEffects: true, syntheticNamedExports: false, attributes: {}, exports: [], exportedBindings: null, hasDefaultExport: null };
  Object.assign(info, extra);
  moduleInfo.set(id, info);
  return info;
};

// ---- file references ---------------------------------------------------------------------------

const FILE_URL = /import\.meta\.ROLLUP_(?:FILE|ASSET|CHUNK)_URL_([A-Za-z0-9_$]+)|__VITE_ASSET__([A-Za-z0-9_$]+?)__(?:\$_(.*?)__)?/g;

/** `import.meta.ROLLUP_FILE_URL_<reference>` becomes the address of the emitted file (or what `resolveFileUrl` says). */
const replaceFileUrls = async (code, id) => {
  if (typeof code !== 'string' || !(code.includes('import.meta.ROLLUP_') || code.includes('__VITE_ASSET__'))) return code;
  let out = '';
  let last = 0;
  for (const match of code.matchAll(FILE_URL)) {
    // Vite's own asset plugin turns `__VITE_ASSET__<reference>__` (what its plugins write for an emitted file) into the file's address.
    if (match[2] !== undefined) {
      const asset = emitted.get(match[2]);
      if (!asset) throw new Error(`Plugin error - Unable to get file name for unknown file "${match[2]}".`);
      out += code.slice(last, match.index) + (publicPathGiven ?? '') + asset.fileName + (match[3] ?? '');
      last = match.index + match[0].length;
      continue;
    }
    const file = emitted.get(match[1]);
    if (!file) throw new Error(`Plugin error - Unable to get file name for unknown file "${match[1]}".`);
    let replacement;
    for (const plugin of hooksOf('resolveFileUrl')) {
      const result = await callHook(plugin, 'resolveFileUrl', [{ chunkId: '', fileName: file.fileName, format: cli.format ?? 'es', moduleId: id, referenceId: match[1], relativePath: file.fileName }]);
      if (result !== null && result !== undefined) {
        replacement = result;
        break;
      }
    }
    replacement ??= `new URL(${JSON.stringify(file.fileName)}, import.meta.url).href`;
    out += code.slice(last, match.index) + replacement;
    last = match.index + match[0].length;
  }
  return out + code.slice(last);
};

// ---- calling hooks -----------------------------------------------------------------------------

const hookLists = new Map();
/** The plugins with this hook, in the order they are asked. */
const hooksOf = (name) => {
  const known = hookLists.get(name);
  if (known?.of === plugins && known.count === plugins.length) return known.list;
  const list = inHookOrder(plugins.filter((p) => handlerOf(p[name])), name);
  hookLists.set(name, { of: plugins, count: plugins.length, list });
  return list;
};
/** Whether this hook runs before (-1) or after (1) Vite's own steps, which are those of a plugin with no `enforce` and no `order`; 0 is the project's place among them. */
const placeOf = (plugin, name) => ({ pre: -1, post: 1 })[plugin[name]?.order] ?? ({ pre: -1, post: 1 })[plugin.enforce] ?? 0;

const debug = !!process.env.RATHKIT_PLUGIN_DEBUG;
const callHook = async (plugin, name, args, context = createContext(plugin)) => {
  const hook = plugin[name];
  const fn = handlerOf(hook);
  if (debug) console.error(`[host] ${plugin.name}.${name}(${typeof args[0] === 'string' ? JSON.stringify(args[0].slice(0, 70)) : ''}${typeof args[1] === 'string' ? ', ' + JSON.stringify(args[1].slice(-60)) : ''})`);
  try {
    return await fn.apply(context, args);
  } catch (error) {
    if (error && typeof error === 'object') {
      error.plugin ??= plugin.name;
      error.hook ??= name;
    }
    hosted?.rolled?.failed(error);
    throw error;
  }
};

/** The answers to the program, for the builds that write what another one read. */
const resolveCache = fromReading('resolveCache', () => new Map());

/** The bundler's own resolution. In a server build, a package that is left to the server is external under its name, as Vite's resolver says. */
async function ownResolution(source, importer, options) {
  const found = await ask('defaultResolve', { source, importer: importer ?? null, kind: options.kind, isEntry: !!options.isEntry });
  if (!found?.package || options.isEntry) return found;
  const rule = await handlers.serverPackage({ name: source });
  const left = rule === 'external' || (rule !== 'bundle' && (found.package === 'installed' || (found.package === 'linked' && rule === 'linked')));
  return left ? { id: found.name, external: true } : found;
}

/** Whether a `resolveId` hook of the plugin may run for `source`: what its filters say, which is the same each time. */
const mayResolve = (plugin, source) => (plugin.mayResolve ? plugin.mayResolve(source) : !plugin.resolveId.filter || matchesFilter(plugin.resolveId.filter.id, source));

/** `skip`: plugins that are not asked, each about one import: those that are waiting for this answer. */
async function resolveId(source, importer, options, skip) {
  const skips = skip ?? [];
  const isSkipped = (plugin) => skips.some((s) => s.plugin === plugin && s.source === source && s.importer === importer);
  if (options.kind === 'dynamic-import') {
    for (const plugin of hooksOf('resolveDynamicImport')) {
      if (isSkipped(plugin)) continue;
      const result = await callHook(plugin, 'resolveDynamicImport', [source, importer], createContext(plugin, 'build', skips));
      if (result === null || result === undefined) continue;
      if (result === false) return { id: source, external: true, resolvedBy: plugin.name };
      const object = typeof result === 'string' ? { id: inward(result) } : { ...result, id: inward(result.id) };
      return { ...object, resolvedBy: plugin.name };
    }
  }
  // Vite's own resolution comes before the plugins that ask to be last, which are asked about what it did not find.
  let found;
  for (const plugin of hooksOf('resolveId')) {
    if (isSkipped(plugin)) continue;
    if (!mayResolve(plugin, source)) continue;
    if (isVite && placeOf(plugin, 'resolveId') > 0 && found === undefined) {
      found = await ownResolution(source, importer, options);
      if (found) break;
    }
    const result = await callHook(plugin, 'resolveId', [source, importer, { ...options, ssr: environment.server }], createContext(plugin, 'build', skips));
    if (result === null || result === undefined) continue;
    if (result === false) return { id: source, external: true, resolvedBy: plugin.name };
    const object = typeof result === 'string' ? { id: inward(result) } : { ...result, id: inward(result.id) };
    if (object.external === 'relative' && importer) object.id = path.resolve(path.dirname(importer), object.id);
    if (object.external === 'absolute' || object.external === 'relative') object.external = true;
    if (object.moduleSideEffects !== undefined || object.meta || object.resolveDir) {
      moduleInfoFor(object.id, { moduleSideEffects: object.moduleSideEffects ?? true, meta: object.meta ?? {} });
    }
    return { ...object, resolvedBy: plugin.name };
  }
  if (options.onlyPlugins) return null;
  // Nobody claimed it: the bundler's own resolution, as Rollup's default.
  found ??= await ownResolution(source, importer, options);
  if (!found) return null;
  return { ...found, resolvedBy: 'rathkit' };
}

async function loadModule(id) {
  for (const plugin of hooksOf('load')) {
    const hook = plugin.load;
    if (hook.filter && !matchesFilter(hook.filter.id, id)) continue;
    const result = await callHook(plugin, 'load', [id, { ssr: environment.server }], createContext(plugin, id));
    if (debug && result) console.error(`[host]   ${JSON.stringify(id.slice(-45))} -> ${JSON.stringify(typeof result === 'string' ? result : result.code ?? '').slice(0, 300)}`);
    if (result === null || result === undefined) continue;
    const object = typeof result === 'string' ? { code: result } : result;
    if (object.moduleSideEffects !== undefined || object.meta) moduleInfoFor(id, { moduleSideEffects: object.moduleSideEffects ?? true, meta: object.meta ?? {} });
    return object;
  }
  return null;
}

// ---- source maps -------------------------------------------------------------------------------

const B64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
const B64_INDEX = new Map([...B64].map((c, i) => [c, i]));

const decodeMappings = (mappings) => {
  // Only the column of the output starts again with each line; the rest goes on from the line before.
  let source = 0, srcLine = 0, srcColumn = 0, name = 0;
  return mappings.split(';').map((line) => {
    const segments = [];
    let column = 0;
    for (const raw of line.split(',')) {
      if (!raw) continue;
      const numbers = [];
      let value = 0, shift = 0;
      for (const ch of raw) {
        const digit = B64_INDEX.get(ch);
        value |= (digit & 31) << shift;
        if (digit & 32) shift += 5;
        else {
          numbers.push(value & 1 ? -(value >> 1) : value >> 1);
          value = 0;
          shift = 0;
        }
      }
      column += numbers[0];
      if (numbers.length === 1) segments.push([column]);
      else {
        source += numbers[1];
        srcLine += numbers[2];
        srcColumn += numbers[3];
        if (numbers.length >= 5) {
          name += numbers[4];
          segments.push([column, source, srcLine, srcColumn, name]);
        } else segments.push([column, source, srcLine, srcColumn]);
      }
    }
    return segments;
  });
};

const encodeVlq = (n) => {
  let v = n < 0 ? (-n << 1) | 1 : n << 1;
  let out = '';
  do {
    let digit = v & 31;
    v >>>= 5;
    if (v > 0) digit |= 32;
    out += B64[digit];
  } while (v > 0);
  return out;
};

const encodeMappings = (lines) => {
  let source = 0, srcLine = 0, srcColumn = 0, name = 0;
  return lines
    .map((segments) => {
      let column = 0;
      return segments
        .map((s) => {
          let out = encodeVlq(s[0] - column);
          column = s[0];
          if (s.length > 1) {
            out += encodeVlq(s[1] - source) + encodeVlq(s[2] - srcLine) + encodeVlq(s[3] - srcColumn);
            source = s[1];
            srcLine = s[2];
            srcColumn = s[3];
            if (s.length > 4) {
              out += encodeVlq(s[4] - name);
              name = s[4];
            }
          }
          return out;
        })
        .join(',');
    })
    .join(';');
};

const parseMap = (map) => (map === null || map === undefined || map === '' ? null : typeof map === 'string' ? JSON.parse(map) : map);

/** The map from `outer`'s output back through `inner` (the map of the text `outer` read). */
const composeMaps = (outer, inner) => {
  outer = parseMap(outer);
  inner = parseMap(inner);
  if (!inner) return outer;
  if (!outer) return inner;
  const innerLines = decodeMappings(inner.mappings ?? '');
  const sources = [...(inner.sources ?? [])];
  const contents = [...(inner.sourcesContent ?? [])];
  const names = [...(inner.names ?? [])];
  const lines = decodeMappings(outer.mappings ?? '').map((segments) =>
    segments.map((s) => {
      if (s.length < 4) return s;
      // The outer map's source is the inner map's output: find where that came from.
      const candidates = innerLines[s[2]] ?? [];
      let found = null;
      for (const c of candidates) {
        if (c[0] <= s[3]) found = c;
        else break;
      }
      if (!found || found.length < 4) return [s[0]];
      const result = [s[0], found[1], found[2], found[3]];
      if (found.length > 4) result.push(found[4]);
      else if (s.length > 4) {
        const n = outer.names?.[s[4]];
        if (n !== undefined) {
          let at = names.indexOf(n);
          if (at < 0) names.push(n), (at = names.length - 1);
          result.push(at);
        }
      }
      return result;
    }),
  );
  return { version: 3, file: outer.file, sources, sourcesContent: contents.length ? contents : undefined, names, mappings: encodeMappings(lines) };
};

// ---- esbuild plugins ---------------------------------------------------------------------------

const NAMESPACE_PREFIX = '\0ns:';
// (A namespace may have colons of its own: `angular:styles/global`.)
const idOf = (namespace, p) => (!namespace || namespace === 'file' ? p : `${NAMESPACE_PREFIX}${namespace.replace(/[%:]/g, encodeURIComponent)}:${p}`);
const splitId = (id) => {
  if (id.startsWith(NAMESPACE_PREFIX)) {
    const rest = id.slice(NAMESPACE_PREFIX.length);
    const colon = rest.indexOf(':');
    return { namespace: decodeURIComponent(rest.slice(0, colon)), path: rest.slice(colon + 1) };
  }
  return { namespace: 'file', path: id };
};

const esbuildKinds = { 'import-statement': 'import-statement', 'require-call': 'require-call', 'dynamic-import': 'dynamic-import', 'require-resolve': 'require-resolve' };

// What the callbacks said of a module, for whichever plugin is asked next: id -> the `pluginData`, and the folder that its own imports start from.
const pluginData = new Map();
const resolveDirs = new Map();
const adaptEsbuild = async (plugin) => {
  const onStart = [], onEnd = [], onResolve = [], onLoad = [], onDispose = [];
  const initialOptions = {
    entryPoints: cli.entries ?? [], bundle: true, outdir: cli.outdir, outfile: cli.outfile, format: cli.format === 'es' ? 'esm' : (cli.format ?? 'esm'), platform: cli.platformBrowser ? 'browser' : 'node',
    minify: !!cli.minify, minifyWhitespace: !!cli.minify, minifyIdentifiers: !!cli.minify, minifySyntax: !!cli.minify, sourcemap: !!cli.sourcemap, define: configOptions.define ?? {},
    external: cli.external ?? [], loader: Object.fromEntries((cli.loaders ?? []).map(([e, l]) => [e, l])), plugins: [], absWorkingDir: root, write: true, metafile: false, splitting: !!cli.splitting,
  };
  const build = {
    initialOptions,
    esbuild: { version: '0.25.0' },
    onStart: (cb) => onStart.push(cb),
    onEnd: (cb) => onEnd.push(cb),
    onDispose: (cb) => onDispose.push(cb),
    onResolve: (options, cb) => onResolve.push({ filter: options.filter, namespace: options.namespace, cb }),
    onLoad: (options, cb) => onLoad.push({ filter: options.filter, namespace: options.namespace, cb }),
    resolve: async (p, options = {}) => {
      // (As in esbuild every plugin is asked, this one too: `pluginData` is how it knows its own question.)
      const result = await resolveId(p, options.importer || path.join(options.resolveDir ?? root, 'noop.js'), { isEntry: options.kind === 'entry-point', kind: options.kind ?? 'import-statement', attributes: options.with, asked: options });
      if (!result) return { path: '', external: false, errors: [{ text: `Could not resolve "${p}"` }], warnings: [], namespace: '', suffix: '', pluginData: undefined, sideEffects: true, watchFiles: [], watchDirs: [] };
      const split = splitId(result.id);
      return { path: split.path, namespace: split.namespace, external: !!result.external, errors: [], warnings: [], suffix: '', pluginData: pluginData.get(result.id), sideEffects: result.sideEffects !== false && result.moduleSideEffects !== false, watchFiles: [], watchDirs: [] };
    },
    context: undefined,
  };
  await plugin.setup(build);
  const test = (filter, text) => (filter ? ((filter.lastIndex = 0), filter.test(text)) : true);
  const adapted = {
    name: plugin.name ?? 'esbuild-plugin',
    __onEnd: onEnd,
    __onDispose: onDispose,
    ...(onStart.length && {
      async buildStart() {
        for (const cb of onStart) {
          const result = await cb();
          for (const w of result?.warnings ?? []) log('warn', `[${plugin.name}] ${w.text}`);
          if (result?.errors?.length) throw new Error(`[${plugin.name}] ${result.errors.map((e) => e.text).join('\n')}`);
        }
      },
    }),
    ...(onResolve.length && {
      // (Whatever the namespace: that of the importer may be another next time.)
      mayResolve: (source) => onResolve.some(({ filter }) => test(filter, source)),
      async resolveId(source, importer, options) {
        const importerSplit = importer ? splitId(importer) : { namespace: 'file', path: '' };
        const { asked } = options;
        const from = asked ? { importer: asked.importer ?? '', namespace: asked.namespace ?? 'file' } : { importer: importerSplit.path, namespace: importerSplit.namespace };
        const resolveDir = asked?.resolveDir ?? (importer ? (resolveDirs.get(importer) ?? path.dirname(importerSplit.path)) : root);
        for (const { filter, namespace, cb } of onResolve) {
          if (namespace && namespace !== from.namespace && importer) continue;
          if (!test(filter, source)) continue;
          const result = await cb({ path: source, ...from, resolveDir, kind: options.isEntry ? 'entry-point' : esbuildKinds[options.kind] ?? 'import-statement', pluginData: asked ? asked.pluginData : importer ? pluginData.get(importer) : undefined, with: options.attributes ?? {} });
          if (!result) continue;
          for (const w of result.warnings ?? []) log('warn', `[${plugin.name}] ${w.text}`);
          if (result.errors?.length) throw new Error(`[${plugin.name}] ${result.errors.map((e) => e.text).join('\n')}`);
          if (result.path === undefined || result.path === '') {
            if (result.external) return { id: source, external: true };
            continue;
          }
          const id = result.external ? result.path : idOf(result.namespace, result.path);
          if (result.pluginData !== undefined) pluginData.set(id, result.pluginData);
          if (result.namespace && result.namespace !== 'file' && importer) resolveDirs.set(id, resolveDir);
          return { id, external: !!result.external, moduleSideEffects: result.sideEffects === false ? false : result.mustRun || undefined };
        }
        return null;
      },
    }),
    ...(onLoad.length && {
      async load(id) {
        const { namespace, path: file } = splitId(id);
        for (const { filter, namespace: ns, cb } of onLoad) {
          if (ns && ns !== namespace) continue;
          if (!test(filter, file)) continue;
          const result = await cb({ path: file, namespace, suffix: '', pluginData: pluginData.get(id), with: {} });
          if (!result) continue;
          for (const w of result.warnings ?? []) log('warn', `[${plugin.name}] ${w.text}`);
          if (result.errors?.length) throw new Error(`[${plugin.name}] ${result.errors.map((e) => e.text).join('\n')}`);
          if (result.pluginData !== undefined) pluginData.set(id, result.pluginData);
          if (result.contents === undefined) continue;
          if (result.resolveDir) resolveDirs.set(id, result.resolveDir);
          // (Bytes that a loader reads as text are that text.)
          const isText = typeof result.contents === 'string' || /^(?:[jt]sx?|json|css|local-css|global-css|text)$/.test(result.loader ?? (namespace === 'file' ? '' : 'js'));
          const bytes = isText ? null : Buffer.from(result.contents);
          return { code: bytes ? undefined : typeof result.contents === 'string' ? result.contents : Buffer.from(result.contents).toString('utf8'), bytes: bytes ? bytes.toString('base64') : undefined, moduleType: result.loader ?? (namespace === 'file' ? undefined : 'js'), resolveDir: result.resolveDir };
        }
        return null;
      },
    }),
    async closeBundle() {
      for (const cb of onEnd) await cb({ errors: [], warnings: [], outputFiles: undefined, metafile: undefined, mangleCache: undefined });
      for (const cb of onDispose) await cb();
    },
  };
  return adapted;
};

// ---- webpack loaders ---------------------------------------------------------------------------

const testRule = (test, resource) => {
  if (test === undefined) return true;
  if (test instanceof RegExp) return ((test.lastIndex = 0), test.test(resource));
  if (typeof test === 'string') return resource.startsWith(test);
  if (typeof test === 'function') return !!test(resource);
  if (Array.isArray(test)) return test.some((t) => testRule(t, resource));
  if (test && typeof test === 'object') {
    if (test.and) return test.and.every((t) => testRule(t, resource));
    if (test.or) return test.or.some((t) => testRule(t, resource));
    if (test.not) return !testRule(test.not, resource);
  }
  return false;
};

const normalizeUse = (rule) => {
  const uses = [];
  const add = (u) => {
    if (typeof u === 'string') {
      // "loader?query" shorthand and "a!b" chains.
      for (const part of u.split('!').filter(Boolean)) {
        const [loader, query] = part.split('?');
        uses.push({ loader, options: query ? Object.fromEntries(new URLSearchParams(query)) : undefined });
      }
    } else if (typeof u === 'function') toArray(u({ resource: '' })).forEach(add);
    else if (u && typeof u === 'object') uses.push({ loader: u.loader, options: u.options });
  };
  toArray(rule.use ?? rule.loader).forEach(add);
  if (rule.loader && rule.options !== undefined && uses.length === 1) uses[0].options = rule.options;
  return uses;
};

const loaderModules = new Map();
/** Loaders that Rspack has in Rust, by their request. */
const builtinLoaders = {
  'builtin:lightningcss-loader'(source) {
    if (!this.getOptions()?.minify) return source;
    return ask('minifySheet', { code: String(source) });
  },
  // As the last one it leaves the script to the bundler (see `kindOfScript`); another loader after it is given JavaScript.
  async 'builtin:swc-loader'(source) {
    const callback = this.async();
    if (this.loaderIndex === 0) return callback(null, source);
    const compiled = await ask('compile', { code: String(source), id: this.resourcePath });
    callback(null, compiled ? compiled.code : source, compiled?.map ? JSON.parse(compiled.map) : null);
  },
};

const loadLoader = async (request, context) => {
  if (Object.hasOwn(builtinLoaders, request)) return { fn: builtinLoaders[request], file: request };
  if (request.startsWith('builtin:')) throw new Error(`Rspack's ${request} is not supported`);
  const key = `${context}\0${request}`;
  if (!loaderModules.has(key)) {
    const req = createRequire(path.join(context, 'noop.js'));
    const file = request.startsWith('.') || path.isAbsolute(request) ? path.resolve(context, request) : req.resolve(request);
    const mod = await import(pathToFileURL(file).href);
    const fn = typeof mod.default === 'function' ? mod.default : typeof mod === 'function' ? mod : mod.default?.default ?? mod;
    // CommonJS loaders: `module.exports = function`, with `.pitch` / `.raw` properties on it.
    const resolved = { fn: typeof fn === 'function' ? fn : mod.default, pitch: mod.pitch ?? fn?.pitch, raw: mod.raw ?? fn?.raw ?? mod.default?.raw, file };
    // A loader that only pitches (thread-loader) has no normal function: it passes the content on.
    if (typeof resolved.fn !== 'function' && typeof resolved.pitch !== 'function') throw new Error(`Loader ${request} does not export a function`);
    loaderModules.set(key, resolved);
  }
  return loaderModules.get(key);
};

// Enough of webpack's compiler and compilation for loaders that read options and make hashes from them.
const hashAdapter = (algorithm = 'sha256') => {
  const name = /^md4$/i.test(algorithm) ? 'sha256' : algorithm; // md4 is gone from modern OpenSSL
  const hash = crypto.createHash(name);
  const wrapper = { update: (data, enc) => (hash.update(data, enc), wrapper), digest: (enc) => hash.digest(enc) };
  return wrapper;
};
const webpackOutput = () => ({ path: path.resolve(root, cli.outdir ?? 'dist'), publicPath: 'auto', filename: '[name].js', hashFunction: 'sha256', hashDigest: 'hex', hashDigestLength: 20, hashSalt: undefined, uniqueName: '', environment: {}, module: false });
const optionsOf = (options) => {
  if (typeof options !== 'string') return options ?? {};
  const text = options.replace(/^\?/, '');
  if (text.startsWith('{')) return JSON.parse(text);
  return Object.fromEntries(new URLSearchParams(text));
};

/**
 * A request is text, and the options of a loader an object: `loader??NAME` stands for the options with that name, as in webpack. The name
 * says where the options are in the rules, so that it is the same in every build.
 */
const namedOptions = new Map();
const optionNames = new WeakMap();
const nameOptions = (options, name) => {
  if (!options || typeof options !== 'object' || optionNames.has(options)) return;
  name = typeof options.ident === 'string' ? options.ident : name;
  optionNames.set(options, name);
  namedOptions.set(name, options);
};
const nameRuleOptions = (list, at) =>
  list.forEach((rule, i) => {
    if (!rule || typeof rule !== 'object') return;
    const here = `${at}[${i}]`;
    nameOptions(rule.options, here);
    if (typeof rule.use !== 'function') toArray(rule.use).forEach((use, j) => nameOptions(use?.options, `${here}.use[${j}]`));
    for (const key of ['rules', 'oneOf']) if (rule[key]) nameRuleOptions(flatten(rule[key]), `${here}.${key}`);
  });
/** What a loader's options are in a request. */
const optionsInRequest = (options) => {
  if (typeof options === 'string') return options;
  if (!options || !Object.keys(options).length) return '';
  // (Options that a function made are not in the rules: their content names them.)
  if (!optionNames.has(options)) nameOptions(options, `made-${crypto.createHash('sha256').update(JSON.stringify(options, (_, v) => (typeof v === 'function' || v instanceof RegExp ? String(v) : v))).digest('hex').slice(0, 16)}`);
  return `??${optionNames.get(options)}`;
};
const optionsOfRequest = (text) => (text?.startsWith('??') && namedOptions.get(text.slice(2))) || text;

/** webpack's loader-runner: pitching loaders left to right, then normal loaders right to left. */
const runLoaders = async (resource, query, uses) => {
  const dir = path.dirname(resource);
  const loaders = [];
  for (const u of uses) loaders.push({ ...(await loadLoader(u.loader, root)), options: u.options, request: u.loader, data: {} });
  const dependencies = [];
  const contextDependencies = [];
  const missingDependencies = [];
  const moduleShim = new NormalModule(resource + query);
  moduleShim.loaders = loaders.map((l) => ({ loader: l.file, options: l.options, ident: undefined, type: undefined }));
  const requestOf = (from) => [...loaders.slice(from).map((l) => l.file + optionsInRequest(l.options)), resource + query].join('!');
  // What the running loader looks at is `state`; the context is one object for the whole chain, as in webpack,
  // so that what plugins add to it (through NormalModule's `loader` hook) is there for every loader.
  const state = { i: 0, done: null, flags: { async: false } };
  const loaderObjects = loaders.map((l) => ({ path: l.file, request: l.file + optionsInRequest(l.options), query: typeof l.options === 'string' ? l.options : '', options: l.options, ident: undefined, normal: l.fn, pitch: l.pitch, raw: l.raw, data: l.data, pitchExecuted: false, normalExecuted: false }));
  const compilation = getCompilation();
  const warn = (e) => {
    log('warn', `[${loaders[state.i]?.request}] ${e?.message ?? e}`);
    compilation.warnings.push(e instanceof Error ? e : new WebpackError(String(e)));
  };
  const fail = (e) => {
    log('error', `[${loaders[state.i]?.request}] ${e?.message ?? e}`);
    compilation.errors.push(e instanceof Error ? e : new WebpackError(String(e)));
  };
  const context = {
    version: 2, resource: resource + query, resourcePath: resource, resourceQuery: query, resourceFragment: '', context: dir, rootContext: root,
    get request() { return requestOf(state.i); },
    get remainingRequest() { return requestOf(state.i + 1); },
    get currentRequest() { return requestOf(state.i); },
    get previousRequest() { return loaders.slice(0, state.i).map((l) => l.file).join('!'); },
    loaders: loaderObjects,
    mode: cli.mode ?? 'production', target: 'web', sourceMap: !!cli.sourcemap, hot: false,
    get loaderIndex() { return state.i; },
    get data() { return loaders[state.i].data; },
    get query() { return loaders[state.i].options ?? ''; },
    webpack: true,
    _compiler: getCompiler(), _compilation: compilation, _module: moduleShim,
    async: () => ((state.flags.async = true), state.done),
    callback: (...args) => state.done(...args),
    cacheable: () => {},
    getOptions: () => optionsOf(loaders[state.i].options),
    addDependency: (f) => dependencies.push(f),
    addContextDependency: (f) => contextDependencies.push(f),
    addMissingDependency: (f) => missingDependencies.push(f),
    addBuildDependency: () => {}, // build dependencies are for webpack's persistent cache, which a build here has none of
    getDependencies: () => dependencies,
    getContextDependencies: () => contextDependencies,
    getMissingDependencies: () => missingDependencies,
    clearDependencies: () => (dependencies.length = 0),
    emitWarning: warn,
    emitError: fail,
    emitFile: (name, source, map, assetInfo) => {
      compilation.emitAsset(name, source instanceof Source ? source : new RawSource(source), assetInfo);
      emitted.set(`ref${emitted.size + 1}`, { fileName: name, source: Buffer.isBuffer(source) ? source : sourceText(source), explicit: true, owner: resource });
    },
    getLogger: (name) => quietLogger(name ?? loaders[state.i].request),
    resolve: (ctx, request, callback) => {
      resolveId(request, path.join(ctx, 'noop.js'), { kind: 'import-statement' }, null).then((r) => callback(null, r?.id), callback);
    },
    getResolve: () => async (ctx, request) => {
      if (process.env.RATHKIT_PLUGIN_DEBUG) console.error('[host] getResolve', JSON.stringify(ctx), JSON.stringify(request));
      return (await resolveId(request, path.join(ctx, 'noop.js'), { kind: 'import-statement' }, null))?.id;
    },
    loadModule: (request, callback) => {
      importModuleText(request, resource).then((m) => callback(null, m.code, null, m), callback);
    },
    importModule: (request, options, callback) => {
      const promise = importModuleValue(request, resource);
      if (typeof options === 'function') callback = options;
      return callback ? void promise.then((v) => callback(null, v), callback) : promise;
    },
    utils: { contextify: (c, r) => contextify(c, r), absolutify: (c, r) => path.resolve(c, r), createHash: hashAdapter },
    fs,
  };
  NormalModule.getCompilationHooks(compilation).loader.call(context, moduleShim);
  const call = (i, fn, args) =>
    new Promise((resolve, reject) => {
      state.i = i;
      state.flags = { async: false };
      let finished = false;
      const done = (err, ...values) => {
        if (finished) return;
        finished = true;
        err ? reject(err) : resolve(values);
      };
      state.done = done;
      try {
        const out = fn.apply(context, args);
        if (state.flags.async) return;
        if (out && typeof out.then === 'function') out.then((v) => done(null, v), done);
        else done(null, out);
      } catch (e) {
        done(e);
      }
    });
  // Pitching: a loader whose pitch returns something ends the descent; the loaders before it run on that.
  let content;
  let start = loaders.length - 1;
  for (let i = 0; i < loaders.length; i++) {
    if (typeof loaders[i].pitch !== 'function') continue;
    loaderObjects[i].pitchExecuted = true;
    const [value] = await call(i, loaders[i].pitch, [requestOf(i + 1), loaders.slice(0, i).map((l) => l.file).join('!'), loaders[i].data]);
    if (value !== undefined) {
      content = typeof value === 'string' || Buffer.isBuffer(value) ? value : String(value);
      start = i - 1;
      break;
    }
  }
  if (content === undefined) content = await fs.promises.readFile(resource);
  // (A loader is given the source map and what else the one before it had to say.)
  let map = null, meta;
  for (let i = start; i >= 0; i--) {
    const loader = loaders[i];
    loaderObjects[i].normalExecuted = true;
    const asBuffer = Buffer.isBuffer(content) ? content : Buffer.from(content);
    const input = loader.raw ? asBuffer : asBuffer.toString('utf8');
    if (typeof loader.fn !== 'function') continue;
    const [out, ...more] = await call(i, loader.fn, [input, map, meta]);
    [map = null, meta] = more;
    content = out === undefined ? input : out;
  }
  for (const file of dependencies) watchFiles.add(file);
  let code = Buffer.isBuffer(content) ? content.toString('utf8') : String(content);
  // file-loader and url-loader write `__webpack_public_path__ + "name"`; webpack's runtime provides it, so here it is the public path.
  if (code.includes('__webpack_public_path__') && !/\b(var|let|const)\s+__webpack_public_path__/.test(code)) code = `var __webpack_public_path__ = ${JSON.stringify(publicPathGiven ?? '')};\n` + code;
  return { code, dependencies, content };
};

/** `this.loadModule` / `this.importModule`: the module as the build would see it, loaded and transformed. */
const importModuleText = async (request, from) => {
  const resolved = await resolveId(request, from, { kind: 'import-statement' }, null);
  if (!resolved) throw new Error(`Can't resolve '${request}' in '${path.dirname(from)}'`);
  const loaded = await cachedLoad(resolved.id);
  let code = loaded?.code ?? (fs.existsSync(resolved.id.split('?')[0]) ? await fs.promises.readFile(resolved.id.split('?')[0], 'utf8') : '');
  const transformed = await cachedTransform(code, resolved.id, loaded?.moduleType);
  return { id: resolved.id, code: transformed?.code ?? code };
};

/** The exports of a module, made by running it: a small CommonJS evaluation of what the build produced for it. */
const importModuleValue = async (request, from) => {
  const m = await importModuleText(request, from);
  const { code } = await ask('bundleEntry', { entry: m.id, globalName: 'RESULT' });
  const module = { exports: {} };
  new Function('module', 'exports', 'require', '__filename', '__dirname', code)(module, module.exports, createRequire(m.id), m.id.split('?')[0], path.dirname(m.id.split('?')[0]));
  return module.exports;
};

const contextify = (context, request) => {
  const split = (r) => r.split('!').map((part) => {
    const [file, ...q] = part.split('?');
    if (!path.isAbsolute(file)) return part;
    const relative = path.relative(context, file);
    // On Windows a file on another drive has no relative path: path.relative gives it back absolute, and it stays as it was.
    if (path.isAbsolute(relative)) return part;
    let rel = relative.split(path.sep).join('/');
    if (!rel.startsWith('.')) rel = './' + rel;
    return [rel, ...q].join('?');
  });
  return split(request).join('!');
};

const INLINE_MARK = '__rk=';
const encodeInline = (data) => Buffer.from(JSON.stringify(data)).toString('base64url');
const decodeInline = (text) => JSON.parse(Buffer.from(text, 'base64url').toString('utf8'));

/** `!!css-loader!./a.css` style requests: resolved here, loaded by the loaders it names. */
const resolveInlineRequest = async (request, importer) => {
  // A module made up to be run (see extractStyleSheet) imports relative to the file it was made from.
  if (importer && evalStore.has(importer)) importer = path.join(evalStore.get(importer).dir, 'noop.js');
  // `./a.vue.css!=!loader!./a.vue`: the module is to be treated as a file of the first name (webpack's `matchResource`).
  const named = /^([^!]+)!=!(.*)$/s.exec(request);
  if (named) request = named[2];
  const m = /^(!!|-!|!)?(.*)$/s.exec(request);
  const prefix = m[1] ?? '';
  const parts = m[2].split('!');
  const resourceSpec = parts.pop();
  const dir = importer ? path.dirname(importer) : root;
  const loaders = [];
  for (const part of parts.filter(Boolean)) {
    const [spec, ...q] = part.split('?');
    const req = createRequire(path.join(dir, 'noop.js'));
    const alias = wp.config?.resolveLoader?.alias?.[spec];
    const file = typeof alias === 'string' ? alias : spec.startsWith('builtin:') ? spec : spec.startsWith('.') || path.isAbsolute(spec) ? path.resolve(dir, spec) : req.resolve(spec);
    loaders.push({ loader: file, options: q.length ? '?' + q.join('?') : undefined });
  }
  const resolved = await resolveId(resourceSpec, importer, { kind: 'import-statement', onlyPlugins: false }, null);
  if (!resolved || resolved.external) return null;
  const joiner = resolved.id.includes('?') ? '&' : '?';
  return { id: `${resolved.id}${joiner}${INLINE_MARK}${encodeInline({ prefix, loaders, as: named ? (path.isAbsolute(named[1]) ? named[1] : path.resolve(dir, named[1])) : undefined })}` };
};

/** What a rule asks of the import's attributes (`with: { type: 'text' }`): one that the import does not have is an empty text. */
const attributesMatch = (wanted, attributes) => Object.entries(wanted).every(([key, test]) => testRule(test, attributes?.[key] ?? ''));

const ruleMatches = (rule, resource, query, nested = false, attributes = undefined) => {
  // `mimetype` is about data URLs, and `dependency: 'url'` about `new URL()`: neither is a file that is imported.
  if (rule.mimetype !== undefined || (rule.dependency !== undefined && !testRule(rule.dependency, 'esm') && !testRule(rule.dependency, 'commonjs'))) return false;
  const wanted = rule.with ?? rule.assert;
  if (wanted && !attributesMatch(wanted, attributes)) return false;
  if (rule.resource !== undefined) return testRule(rule.resource, resource) && (rule.resourceQuery === undefined || testRule(rule.resourceQuery, query));
  const conditions = rule.test !== undefined || rule.include !== undefined || rule.exclude !== undefined || rule.resourceQuery !== undefined || wanted !== undefined;
  // A rule nested in `rules` or `oneOf` with no condition of its own matches; at the top, one with only `oneOf` or `rules` does.
  if (!conditions && !nested && !rule.oneOf && !rule.rules) return false;
  if (rule.test !== undefined && !testRule(rule.test, resource)) return false;
  if (rule.include !== undefined && !testRule(rule.include, resource)) return false;
  if (rule.exclude !== undefined && testRule(rule.exclude, resource)) return false;
  if (rule.resourceQuery !== undefined && !testRule(rule.resourceQuery, query)) return false;
  return true;
};

/** The rules that apply to a file, in order: a rule, then the rules nested in it (`rules`: all that match; `oneOf`: the first that matches). */
const matchRules = (list, resource, query, attributes) => {
  const out = [];
  const visit = (rule, nested) => {
    if (!ruleMatches(rule, resource, query, nested, attributes)) return;
    out.push(rule);
    // (Rspack: the rules after this one match another name.)
    if (typeof rule.as === 'string') resource = rule.as.replaceAll('[resource-path]', () => resource);
    for (const child of flatten(rule.rules ?? [])) visit(child, true);
    if (rule.oneOf) {
      const first = flatten(rule.oneOf).find((child) => ruleMatches(child, resource, query, true, attributes));
      if (first) visit(first, true);
    }
  };
  for (const rule of list) visit(rule, false);
  return out;
};

const evalStore = new Map(); // id -> { code, dir }: modules made up to be run once

/**
 * The output of css-loader (JavaScript that builds a list of style sheet pieces) is run once, and the pieces
 * become a style sheet module of the bundler: the CSS text, and `export default { classes }`.
 */
const extractStyleSheet = async (code, resource) => {
  const id = `\0rk-eval:${evalStore.size + 1}`;
  evalStore.set(id, { code, dir: path.dirname(resource) });
  const built = await ask('bundleEntry', { entry: id, globalName: '' });
  const compilation = getCompilation();
  for (const asset of built.assets) compilation.emitAsset(asset.name, new RawSource(Buffer.from(asset.data, 'base64')));
  const module = { exports: {} };
  new Function('module', 'exports', 'require', '__filename', '__dirname', built.code)(module, module.exports, createRequire(resource), resource, path.dirname(resource));
  const exported = module.exports.default ?? module.exports;
  const items = Array.isArray(exported) ? exported : [];
  const wrap = (item) => {
    let css = String(item[1] ?? '');
    const [, , media, , supports, layer] = item;
    if (media) css = `@media ${media} {\n${css}\n}`;
    if (supports) css = `@supports ${supports} {\n${css}\n}`;
    if (layer !== undefined && layer !== null) css = `@layer${layer ? ' ' + layer : ''} {\n${css}\n}`;
    return css;
  };
  // css-loader keeps class names on the list (`.locals`), or as named exports with `modules.namedExport`.
  let locals = exported.locals ?? module.exports.locals;
  if (!locals) locals = Object.fromEntries(Object.entries(module.exports).filter(([k, v]) => k !== 'default' && k !== '__esModule' && typeof v === 'string'));
  const names = Object.keys(locals);
  const face = [`export default ${JSON.stringify(locals)};`, ...names.filter((n) => /^[A-Za-z_$][\w$]*$/.test(n) && n !== 'default').map((n) => `export var ${n} = ${JSON.stringify(locals[n])};`)].join('\n');
  // css-loader (webpack 5 style) wrote each `url()` as the file URL of the asset; the bundler wants plain paths,
  // relative to the sheet, so that it can copy the files and write their new addresses.
  const relativeUrls = (css) => css.replace(/url\(\s*(["']?)(file:\/\/[^)"']+)\1\s*\)/g, (whole, quote, href) => {
    let file;
    try {
      file = fileURLToPath(href.replace(/[?#].*$/, ''));
    } catch {
      return whole;
    }
    const suffix = (href.match(/[?#].*$/) ?? [''])[0];
    let rel = path.relative(path.dirname(resource), file).split(path.sep).join('/');
    if (!rel.startsWith('.')) rel = './' + rel;
    return `url(${quote}${rel}${suffix}${quote})`;
  });
  return { code: relativeUrls(items.map(wrap).join('\n')), moduleType: 'css', jsFace: names.length ? face : 'export {};' };
};


const MIME_TYPES = { txt: 'text/plain', html: 'text/html', htm: 'text/html', css: 'text/css', js: 'text/javascript', mjs: 'text/javascript', json: 'application/json', xml: 'application/xml', svg: 'image/svg+xml', png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', gif: 'image/gif', webp: 'image/webp', avif: 'image/avif', ico: 'image/x-icon', bmp: 'image/bmp', woff: 'font/woff', woff2: 'font/woff2', ttf: 'font/ttf', otf: 'font/otf', eot: 'application/vnd.ms-fontobject', mp3: 'audio/mpeg', wav: 'audio/wav', ogg: 'audio/ogg', mp4: 'video/mp4', webm: 'video/webm', wasm: 'application/wasm', pdf: 'application/pdf', md: 'text/markdown' };

/**
 * `type: "asset" | "asset/resource" | "asset/inline" | "asset/source"` of a webpack rule: the file (or what the rule's loaders made of it)
 * is a file of the output, a data URL, or a string. Returns the JavaScript of the module: `module.exports` is the URL, as in webpack.
 */
const assetModule = (type, rule, resource, query, content, outputOptions) => {
  const bytes = Buffer.isBuffer(content) ? content : Buffer.from(String(content));
  const ext = path.extname(resource);
  const dataUrl = () => {
    const generator = rule.generator?.dataUrl;
    if (typeof generator === 'function') return String(generator(bytes, { filename: resource, module: null }));
    const mimetype = (generator && generator.mimetype) || MIME_TYPES[ext.slice(1).toLowerCase()] || 'application/octet-stream';
    const encoding = generator && generator.encoding === false ? false : 'base64';
    return `data:${mimetype}${encoding ? ';base64' : ''},${encoding ? bytes.toString('base64') : encodeURIComponent(bytes.toString('utf8'))}`;
  };
  if (type === 'asset/source') return `module.exports = ${JSON.stringify(bytes.toString('utf8'))};\n`;
  if (type === 'asset/inline') return `module.exports = ${JSON.stringify(dataUrl())};\n`;
  if (type === 'asset') {
    const condition = rule.parser?.dataUrlCondition;
    const inline = typeof condition === 'function' ? condition(bytes, { filename: resource, module: null }) : bytes.length <= (typeof condition?.maxSize === 'number' ? condition.maxSize : 8096);
    if (inline) return `module.exports = ${JSON.stringify(dataUrl())};\n`;
  }
  // A file of the output. The name is webpack's template: [name], [base], [ext] (with its dot), [path], [hash], [contenthash], [query].
  const template = rule.generator?.filename ?? outputOptions?.assetModuleFilename ?? '[hash][ext][query]';
  const resolved = typeof template === 'function' ? template({ filename: resource, module: null }) : template;
  const hash = crypto.createHash('sha256').update(bytes).digest('hex').slice(0, outputOptions?.hashDigestLength ?? 20);
  const relative = path.relative(root, path.dirname(resource)).split(path.sep).join('/');
  const fileName = resolved
    .replace(/\[name\]/g, path.basename(resource, ext)).replace(/\[base\]/g, path.basename(resource)).replace(/\[ext\]/g, ext)
    .replace(/\[path\]/g, relative ? relative + '/' : '').replace(/\[(?:content)?hash(?::\d+)?\]/g, (m) => hash.slice(0, +(/:(\d+)/.exec(m)?.[1] ?? hash.length))).replace(/\[query\]/g, query);
  const compilation = getCompilation();
  compilation.emitAsset(fileName, new RawSource(bytes), { sourceFilename: path.relative(root, resource) });
  emitted.set(`ref${emitted.size + 1}`, { fileName, source: bytes, explicit: true, owner: resource });
  const configured = typeof wp.config?.output?.publicPath === 'string' && wp.config.output.publicPath !== 'auto' ? wp.config.output.publicPath : undefined;
  const publicPath = rule.generator?.publicPath ?? configured;
  return `var __webpack_public_path__ = ${JSON.stringify(publicPath ?? publicPathGiven ?? '')};\nmodule.exports = __webpack_public_path__ + ${JSON.stringify(fileName)};\n`;
};

/** What loaders make is a script, whatever it was made from; the name says whether it may have types or JSX in it. */
const scriptKind = (file) => ({ '.ts': 'ts', '.mts': 'ts', '.cts': 'ts', '.tsx': 'tsx', '.jsx': 'jsx' })[path.extname(file).toLowerCase()] ?? 'js';

/** What the loaders `uses` made of a file is: a script that is still to be compiled when Rspack's compiler is the last of them. */
const kindOfScript = (uses, file) => {
  if (uses[0]?.loader !== 'builtin:swc-loader') return 'js';
  const syntax = optionsOf(uses[0].options)?.jsc?.parser;
  const kind = scriptKind(file);
  // (A file of another kind that a loader made a script of: SVGR's components are JSX.)
  return kind === 'js' ? (syntax?.syntax === 'typescript' ? (syntax.tsx === false ? 'ts' : 'tsx') : 'jsx') : kind;
};

const EXTRACTS = /(?:mini-css-extract-plugin[\\/]dist[\\/]loader|@rspack[\\/]core[\\/]dist[\\/]cssExtractLoader|@rslib[\\/]core[\\/]dist[\\/]libCssExtractLoader)\.js$|^builtin:css-extract-loader$/;

const adaptWebpackRules = (rules) => {
  let list = [], asksAttributes = false, taken = null;
  const asks = (rule) => !!rule && (rule.with !== undefined || rule.assert !== undefined || flatten([rule.rules ?? [], rule.oneOf ?? []]).some(asks));
  // Plugins put rules of their own in the compiler's options (vue-loader's): the list is the one that is there when a module is asked for.
  const refresh = () => {
    const now = (wp.active && getCompiler().options.module?.rules) || rules;
    if (now === taken) return;
    taken = now;
    list = flatten(now);
    nameRuleOptions(list, 'ruleSet');
    asksAttributes = list.some(asks);
  };
  return {
    name: 'webpack-loaders',
    async resolveId(source, importer, options) {
      if (evalStore.has(source)) return { id: source };
      if (source.startsWith('\0')) return null;
      refresh();
      if (asksAttributes && !source.includes('!') && Object.keys(options?.attributes ?? {}).length) {
        const resolved = await this.resolve(source, importer, { ...options, skipSelf: true });
        if (!resolved || resolved.external) return resolved;
        return { ...resolved, id: `${resolved.id}${resolved.id.includes('?') ? '&' : '?'}${INLINE_MARK}${encodeInline({ attributes: options.attributes })}` };
      }
      if (!source.includes('!')) return null;
      return resolveInlineRequest(source, importer);
    },
    async load(id) {
      if (evalStore.has(id)) return { code: evalStore.get(id).code, resolveDir: evalStore.get(id).dir, moduleType: 'js' };
      if (id.startsWith('\0')) return null;
      let inline = null;
      const markAt = id.lastIndexOf(INLINE_MARK);
      if (markAt > 0 && (id[markAt - 1] === '?' || id[markAt - 1] === '&')) {
        inline = decodeInline(id.slice(markAt + INLINE_MARK.length));
        id = id.slice(0, markAt - 1);
      }
      const queryAt = id.indexOf('?');
      const resource = queryAt < 0 ? id : id.slice(0, queryAt);
      const query = queryAt < 0 ? '' : id.slice(queryAt);
      if (!path.isAbsolute(resource) || !fs.existsSync(resource)) return null;
      refresh();
      const asAt = inline?.as?.indexOf('?') ?? -1;
      const asFile = !inline?.as ? resource : asAt < 0 ? inline.as : inline.as.slice(0, asAt);
      const matched = matchRules(list, asFile, !inline?.as ? query : asAt < 0 ? '' : inline.as.slice(asAt), inline?.attributes);
      const pre = matched.filter((r) => r.enforce === 'pre'), post = matched.filter((r) => r.enforce === 'post'), normal = matched.filter((r) => !r.enforce);
      let uses;
      if (inline?.loaders) {
        const mine = inline.loaders.map((l) => ({ ...l, options: optionsOfRequest(l.options) }));
        if (inline.prefix === '!!') uses = mine;
        else if (inline.prefix === '-!') uses = [...post.flatMap(normalizeUse), ...mine];
        else if (inline.prefix === '!') uses = [...post.flatMap(normalizeUse), ...mine, ...pre.flatMap(normalizeUse)];
        // (With a name of its own the rules' loaders come after those of the request, as in webpack.)
        else if (inline.as) uses = [...post.flatMap(normalizeUse), ...normal.flatMap(normalizeUse), ...mine, ...pre.flatMap(normalizeUse)];
        else uses = [...post.flatMap(normalizeUse), ...mine, ...normal.flatMap(normalizeUse), ...pre.flatMap(normalizeUse)];
      } else uses = [...post, ...normal, ...pre].flatMap(normalizeUse);
      // A rule with a `type` of asset modules turns the file, or what its loaders made of it, into a URL, a data URL or a string.
      const assetRule = [...pre, ...normal, ...post].reverse().find((r) => typeof r.type === 'string' && r.type.startsWith('asset'));
      if (assetRule && !inline?.loaders) {
        const content = uses.length ? (await runLoaders(resource, query, uses)).content : await fs.promises.readFile(resource);
        return { code: assetModule(assetRule.type, assetRule, resource, query, content, getCompilation().outputOptions), moduleType: 'js' };
      }
      if (uses.length === 0) return null;
      // mini-css-extract-plugin's loader, and those of Rspack and Rslib, need webpack's module graph; the style sheet goes through this bundler's own instead.
      if (EXTRACTS.test(uses[0].loader)) {
        const rest = uses.slice(1);
        if (rest.length === 0) return { code: await fs.promises.readFile(resource, 'utf8'), moduleType: 'css' };
        const { code } = await runLoaders(resource, query, rest);
        return extractStyleSheet(code, resource);
      }
      let { code } = await runLoaders(resource, query, uses);
      // The files that css-loader refers to with `new URL()` are imported, which gives the address the rules say they have. (Such a module is
      // often run in the build, with `importModule`: there it would be about a file of this disk.)
      if (code.includes('___CSS_LOADER_URL_IMPORT_')) code = code.replace(/^(?:var|const) (___CSS_LOADER_URL_IMPORT_\d+___) = new URL\(("(?!data:)(?:[^"\\]|\\.)*"), import\.meta\.url\);$/gm, 'import $1 from $2;');
      // What the loaders of a request with a name made is a file of that name (`App.vue.ts`).
      return { code, moduleType: inline?.as ? scriptKind(asFile) : kindOfScript(uses, asFile) };
    },
  };
};

// ---- loading the config and the plugins --------------------------------------------------------

const definitionsOf = (definitions, prefix = '') =>
  Object.entries(definitions ?? {}).flatMap(([key, value]) =>
    value && typeof value === 'object' && !(value instanceof RegExp) ? definitionsOf(value, `${prefix}${key}.`) : [[`${prefix}${key}`, typeof value === 'string' ? value : JSON.stringify(value)]],
  );

/**
 * Looks for a PostCSS configuration the way `postcss-load-config` does (which is what Vite uses): from the project's folder up, stopping
 * at the first folder that is the top of a repository or workspace. Returns `{ file, config }` or null.
 */
const findPostcssConfig = async (projectRoot) => {
  const names = ['package.json', '.postcssrc', '.postcssrc.json', '.postcssrc.js', '.postcssrc.cjs', '.postcssrc.mjs', '.postcssrc.ts', '.postcssrc.cts', '.postcssrc.mts', 'postcss.config.js', 'postcss.config.cjs', 'postcss.config.mjs', 'postcss.config.ts', 'postcss.config.cts', 'postcss.config.mts'];
  for (let dir = projectRoot; ; dir = path.dirname(dir)) {
    for (const name of names) {
      const file = path.join(dir, name);
      let text;
      try {
        text = fs.readFileSync(file, 'utf8'); // one read, no check first: the file may change in between
      } catch {
        continue; // missing, or a folder
      }
      if (name === 'package.json') {
        let field;
        try {
          field = JSON.parse(text).postcss;
        } catch {}
        if (field && typeof field === 'object') return { file, config: field };
        continue;
      }
      if (name === '.postcssrc' || name.endsWith('.json')) {
        try {
          return { file, config: JSON.parse(text) };
        } catch (error) {
          // `.postcssrc` without an extension may be YAML, which is not read here
          throw new Error(`Cannot read ${file} as JSON: ${error.message}`);
        }
      }
      try {
        const mod = await import(`${pathToFileURL(file).href}?t=${Date.now()}`);
        return { file, config: mod.default ?? mod };
      } catch (error) {
        throw new Error(`Cannot load ${file}: ${error.message}`);
      }
    }
    if (['.git', 'pnpm-workspace.yaml', 'lerna.json'].some((marker) => fs.existsSync(path.join(dir, marker))) || path.dirname(dir) === dir || dir === os.homedir()) return null;
  }
};

/** Builds the PostCSS plugin list and options from a configuration (a function of the context, or an object), as `postcss-load-config` does. */
const loadPostcssPlugins = async (found, ctx) => {
  const req = nodeModule.createRequire(found.file);
  const load = async (name) => {
    const url = req.resolve(name);
    const mod = await import(pathToFileURL(url).href);
    return mod.default ?? mod;
  };
  let config = found.config;
  if (typeof config === 'function') config = await config(ctx);
  else config = { ...config, ...ctx };
  config ??= {};
  let list = [];
  if (Array.isArray(config.plugins)) list = config.plugins.filter(Boolean);
  else {
    list = await Promise.all(
      Object.entries(config.plugins ?? {})
        .filter(([, options]) => options !== false)
        .map(async ([name, options]) => {
          try {
            const plugin = await load(name);
            return options === null || options === undefined || Object.keys(options).length === 0 ? plugin : plugin(options);
          } catch (error) {
            throw new Error(`Loading PostCSS plugin ${name} failed: ${error.message}\n\n(@${found.file})`);
          }
        }),
    );
  }
  list = list.map((plugin, i) => {
    if (plugin?.default) plugin = plugin.default;
    if (plugin?.postcss === true) plugin = plugin();
    else if (plugin?.postcss) plugin = plugin.postcss;
    if (!(typeof plugin === 'function' || (typeof plugin === 'object' && (plugin?.postcssPlugin || Array.isArray(plugin?.plugins))))) throw new TypeError(`Invalid PostCSS plugin found at plugins[${i}]\n\n(@${found.file})`);
    return plugin;
  });
  const options = { ...config };
  delete options.plugins;
  for (const key of ['parser', 'syntax', 'stringifier']) {
    if (typeof options[key] === 'string') options[key] = await load(options[key]);
  }
  return { plugins: list, options };
};

/**
 * What a style sheet at `from` names as `address`, as the sheet at `to` has to name it that `from` was put in. Null when it can stay: nothing of that name is
 * beside `from` (some write the path for the sheet that imports theirs), or it is no path.
 */
const addressFrom = (address, from, to) => {
  if (!address || path.dirname(from) === path.dirname(to) || /^(?:[a-z][\w+.-]*:|[/#~@$])/i.test(address)) return null;
  const [, bare, rest] = /^([^?#]*)(.*)$/s.exec(address);
  const place = path.resolve(path.dirname(from), bare);
  // (`./@{name}.png` of Less: the folder is what can be looked at.)
  const open = bare.indexOf('@{');
  if (!fs.existsSync(open < 0 ? place : path.resolve(path.dirname(from), bare.slice(0, open).replace(/[^/]*$/, '') || '.'))) return null;
  const moved = path.relative(path.dirname(to), place).split(path.sep).join('/');
  return (moved.startsWith('.') ? moved : `./${moved}`) + rest;
};

/** The sheet that Sass made of `file` and what it imports, with each `url()` as `file` has to name it. Sass leaves them as they were written. */
const withMovedAddresses = (css, map, file) => {
  const from = (map?.sources ?? []).map((source) => (source.startsWith('file:') ? fileURLToPath(source) : null));
  if (!css.includes('url(') || from.every((source) => !source || path.dirname(source) === path.dirname(file))) return css;
  const lines = decodeMappings(map.mappings);
  return css.split('\n').map((line, nth) => line.replace(/\burl\(\s*(?:"([^"\\]*)"|'([^'\\]*)'|([^\s"'()\\]+))\s*\)/g, (all, double, single, bare, at) => {
    const source = from[lines[nth]?.findLast(([column, source]) => column <= at && source !== undefined)?.[1]];
    const moved = source && addressFrom(double ?? single ?? bare, source, file);
    return moved ? `url(${/[\s"'()]/.test(moved) || bare === undefined ? JSON.stringify(moved) : moved})` : all;
  })).join('\n');
};

/**
 * Style sheets, as Vite handles them. Less, Sass and Stylus files are compiled to CSS when the project has the compiler installed (`less`,
 * `sass-embedded` or `sass`, `stylus`); then PostCSS runs over every style sheet when the project has a PostCSS configuration (a config file, a
 * `postcss` field in `package.json`, or `css.postcss` in the config) and `postcss` is installed. `css.preprocessorOptions` of the config
 * (`additionalData`, include paths) are honored. Returns null when there is nothing to do. `compiling` is false when the project lists a plugin
 * of its own for these languages.
 */
const stylePlugin = async (projectRoot, cssConfig = {}, mode = 'production', compiling = true, isMade = false) => {
  const req = nodeModule.createRequire(path.join(projectRoot, 'noop.js'));
  const load = (names) => {
    for (const name of names) {
      try {
        return req(name);
      } catch {}
    }
    return null;
  };
  const compilers = {
    less: { test: /\.less$/, names: ['less'] },
    sass: { test: /\.(scss|sass)$/, names: ['sass-embedded', 'sass'] },
    stylus: { test: /\.(styl|stylus)$/, names: ['stylus'] },
  };
  const available = compiling ? Object.fromEntries(Object.entries(compilers).map(([k, v]) => [k, load(v.names)]).filter(([, m]) => m)) : {};
  // PostCSS: the inline configuration of the config file, or a file found from the project's folder.
  let postcssSetup = null;
  let postcssModule = null;
  {
    const inline = cssConfig?.postcss;
    let found = null;
    if (inline && typeof inline === 'object') found = { file: path.join(projectRoot, 'rathkit.config.mjs'), config: inline };
    else found = await findPostcssConfig(typeof inline === 'string' ? path.resolve(projectRoot, inline) : projectRoot);
    if (found) {
      postcssModule = load(['postcss']);
      // Not a dependency of the project itself: Vite and the plugins depend on it, so it is looked for where they are installed.
      if (!postcssModule) {
        const fromConfig = found.config && typeof found.config === 'object' && !Array.isArray(found.config.plugins) ? Object.keys(found.config.plugins ?? {}) : [];
        const creq = nodeModule.createRequire(found.file);
        for (const holder of ['vite', ...fromConfig]) {
          try {
            postcssModule = nodeModule.createRequire(creq.resolve(holder))('postcss');
            break;
          } catch {}
        }
      }
      if (!postcssModule) log('warn', `${path.relative(projectRoot, found.file) || found.file} configures PostCSS, but the package postcss is not installed in this project, so style sheets are not processed by it`);
      else {
        postcssModule = postcssModule.default ?? postcssModule;
        const ctx = { cwd: projectRoot, env: process.env.NODE_ENV || (mode === 'development' ? 'development' : 'production') };
        postcssSetup = await loadPostcssPlugins(found, ctx);
        if (!postcssSetup.plugins.length && !postcssSetup.options.parser) postcssSetup = null;
      }
    }
  }
  if (!Object.keys(available).length && !postcssSetup) return null;
  const preprocessorOptions = cssConfig?.preprocessorOptions ?? {};
  const optionsFor = (kind) => (kind === 'sass' ? { ...(preprocessorOptions.sass ?? {}), ...(preprocessorOptions.scss ?? {}) } : (preprocessorOptions[kind] ?? (kind === 'stylus' ? preprocessorOptions.styl : undefined) ?? {}));
  const withData = async (code, file, options) => {
    const data = options.additionalData;
    if (!data) return code;
    if (typeof data === 'function') {
      const out = await data(code, file);
      return typeof out === 'string' ? out : out.content;
    }
    return `${data}${code}`;
  };
  const rest = (options) => {
    const { additionalData, api, ...others } = options;
    return others;
  };
  const compile = {
    async less(code, file, named, resolve) {
      const options = optionsFor('less');
      const less = available.less.default ?? available.less;
      const { paths = [], plugins = [], ...others } = rest(options);
      // An `@import` is looked for with the bundler's resolver first, as Vite does, so aliases (`~/styles/vars.less`, `@/theme`) and packages work.
      const aliases = {
        install(lessInstance, pluginManager) {
          class AliasManager extends lessInstance.FileManager {
            supports() {
              return true;
            }
            async loadFile(filename, currentDirectory, loadOptions, environment) {
              const importer = path.join(currentDirectory || path.dirname(file), 'import.less');
              for (const candidate of path.extname(filename) ? [filename] : [`${filename}.less`, filename]) {
                const found = await resolve(candidate, importer);
                if (found && fs.existsSync(found)) return super.loadFile(found, currentDirectory, loadOptions, environment);
              }
              return super.loadFile(filename, currentDirectory, loadOptions, environment);
            }
          }
          pluginManager.addFileManager(new AliasManager());
          if (others.rewriteUrls || others.relativeUrls) return;
          // (A sheet names its pictures from where it is, as for Sass below.)
          const visitor = new lessInstance.visitors.Visitor({
            visitUrl({ value, _fileInfo }) {
              const moved = typeof value?.value === 'string' && _fileInfo?.filename && addressFrom(value.value, path.resolve(_fileInfo.filename), file);
              if (moved) value.value = moved;
            },
          });
          pluginManager.addVisitor({ isPreEvalVisitor: true, run: (root) => visitor.visit(root) });
        },
      };
      const out = await less.render(await withData(code, file, options), { ...others, plugins: [aliases, ...plugins], filename: file, paths: [path.dirname(file), ...paths] });
      return { css: out.css, deps: out.imports };
    },
    async sass(code, file, named = file, resolve) {
      const options = optionsFor('sass');
      const sass = available.sass;
      // A name that is not a relative path is looked for in the `node_modules` folders above the file (a leading `~` is the old way to say so),
      // as Vite does: `@use 'element-plus/theme-chalk/src/index.scss'`. Sass adds the extension and the partial's underscore itself.
      const packages = {
        async findFileUrl(url) {
          if (/^(\.|\/|[a-z][a-z0-9+.-]*:)/i.test(url) && !url.startsWith('~')) return null;
          const name = url.replace(/^~/, '');
          // `~/styles/x` is an alias of the config, not a package named "": it goes to the alias lookup below.
          const parts = name.split('/');
          const first = name.startsWith('@') ? parts.slice(0, 2).join('/') : parts[0];
          for (let dir = path.dirname(file); first; dir = path.dirname(dir)) {
            const base = path.join(dir, 'node_modules');
            if (fs.existsSync(path.join(base, first))) return pathToFileURL(path.join(base, name));
            if (path.dirname(dir) === dir) break;
          }
          // Not in a package: an alias of the config (`@use '@/styles/vars'`).
          for (const candidate of [url, name]) {
            const found = await resolve(candidate, file);
            if (found && path.isAbsolute(found) && fs.existsSync(found)) return pathToFileURL(found);
          }
          return null;
        },
      };
      const { loadPaths = [], includePaths = [], importers = [], ...others } = rest(options);
      const out = await sass.compileStringAsync(await withData(code, file, options), { ...others, url: pathToFileURL(file), syntax: named.endsWith('.sass') ? 'indented' : 'scss', loadPaths: [path.dirname(file), ...loadPaths, ...includePaths], importers: [packages, ...importers], sourceMap: true });
      return { css: withMovedAddresses(out.css, out.sourceMap, file), deps: (out.loadedUrls ?? []).filter((u) => u.protocol === 'file:').map(fileURLToPath) };
    },
    async stylus(code, file) {
      const options = optionsFor('stylus');
      const stylus = available.stylus.default ?? available.stylus;
      const style = stylus(await withData(code, file, options)).set('filename', file);
      for (const [key, value] of Object.entries(rest(options))) {
        if (key === 'define') for (const [k, v] of Object.entries(value)) style.define(k, v);
        else if (key === 'use') for (const fn of toArray(value)) style.use(fn);
        else style.set(key, value);
      }
      const css = await new Promise((resolve, reject) => style.render((error, text) => (error ? reject(error) : resolve(text))));
      return { css, deps: style.deps() };
    },
  };
  return {
    name: 'rathkit:style-sheets',
    transform: {
      // (No other module is asked about: that would have it compiled first, before the plugins with `enforce: 'pre'` that read JSX themselves.)
      filter: { id: /\.(?:css|pcss|postcss|less|scss|sass|styl|stylus)(?:\?|$)|[?&]lang\.(?:[\w-]+\.)?(?:css|pcss|postcss|less|scss|sass|styl|stylus)$/i },
      async handler(code, id) {
        const file = id.split('?')[0];
        // The style block of a component (`App.vue?vue&type=style&index=0&lang.scss`) names its language at the end of the query.
        const lang = /[?&]lang\.([\w.]+)$/.exec(id);
        const named = lang ? `${file}.${lang[1]}` : file;
        const kind = Object.entries(compilers).find(([k, { test }]) => available[k] && test.test(named))?.[0] ?? null;
        // (Or a plugin of Parcel's has made CSS of it already.)
        const isStyle = kind || isMade || /\.(css|pcss|postcss)$/i.test(named);
        if (!isStyle) return null;
        if (!kind && !postcssSetup) return null;
        let text = code;
        if (kind) {
          const resolve = async (source, importer) => {
            try {
              const r = await this.resolve(source, importer, { skipSelf: true });
              return r && !r.external ? r.id.split('?')[0] : null;
            } catch {
              return null;
            }
          };
          const { css, deps } = await compile[kind](code, file, named, resolve);
          for (const dep of deps) if (dep !== file) this.addWatchFile(dep);
          text = css;
        }
        if (postcssSetup) {
          const { plugins, options } = postcssSetup;
          const result = await postcssModule(plugins).process(text, { ...options, to: file, from: file, map: false });
          for (const warning of result.warnings()) this.warn(`${warning.plugin ? `${warning.plugin}: ` : ''}${warning.text}`);
          for (const message of result.messages) if (message.type === 'dependency' && message.file) this.addWatchFile(message.file);
          text = result.css;
        }
        // A file read as CSS already keeps its extension's loader (`.module.css` has local names); what was compiled says which it is.
        if (!kind) return { code: text };
        return { code: text, moduleType: /\.module\.[\w]+$/i.test(named) ? 'local-css' : 'css' };
      },
    },
  };
};

const externalPlugin = (external) => {
  const tests = toArray(external);
  return {
    name: 'external',
    resolveId(source, importer, options) {
      for (const t of tests) {
        const hit = typeof t === 'function' ? t(source, importer, !!options.isEntry) : t instanceof RegExp ? ((t.lastIndex = 0), t.test(source)) : t === source;
        if (hit) return { id: source, external: true };
      }
      return null;
    },
  };
};

/**
 * webpack's `externals`: a string, a RegExp, an object (`{ request: value }`), a function (`({ context, request }, callback)`, the older
 * `(context, request, callback)`, or one that returns a promise) or an array of these. A request an entry matches is left out of the
 * bundle and imported as written; the global or module type an entry names for it (`{ react: 'React' }`, `commonjs lodash`) is not used.
 *
 * With `page` (a build in place of webpack's own, see compiler.mjs) a global is a module that has it as its exports. `page.type` is what a name without a
 * type is, and `page.loaded` are the modules that the library's own wrapper gets.
 */
const webpackExternalsPlugin = (externals, page = null) => {
  const tests = flatten(toArray(externals));
  // What an entry answers is `true`, or the module to import in place of the request: `commonjs lodash`, `module lodash`, `node-commonjs fs`
  // (a type and a name), or a name. A global (`var jQuery`, or a bare name where the type is `var`, as for a page) is not carried out: the request is imported.
  const answer = (value, source) => {
    if (value === undefined || value === false) return null;
    if (page) return globalOf(value, source);
    const text = Array.isArray(value) ? value[0] : value;
    if (typeof text !== 'string') return source;
    const typed = /^(commonjs2?|commonjs-module|commonjs-static|node-commonjs|module|import|module-import|promise|script|umd2?|amd|system|var|window|self|global|this|assign|jsonp)\s+(.+)$/.exec(text);
    if (typed) return /^(commonjs2?|commonjs-module|commonjs-static|node-commonjs|module|import|module-import)$/.test(typed[1]) && !typed[2].includes(' ') ? typed[2] : source;
    return !cli.platformBrowser && /^[@\w./:-]+$/.test(text) ? text : source;
  };
  const globalOf = (value, source) => {
    if (page.loaded.has(source)) return source;
    const list = toArray(value === true ? source : value && typeof value === 'object' && !Array.isArray(value) ? value[page.type] ?? value.root ?? value.commonjs2 ?? value.commonjs ?? source : value);
    const [, type = page.type, first] = /^(?:(commonjs2?|commonjs-module|commonjs-static|node-commonjs|module|import|module-import|promise|script|umd2?|amd|system|var|window|self|global|this|assign|jsonp)\s+)?([^]+)$/.exec(String(list[0]));
    const rest = list.slice(1).map((name) => `[${JSON.stringify(name)}]`).join('');
    if (/commonjs|^module|^import/.test(type)) return rest ? { code: `module.exports = require(${JSON.stringify(first)})${rest};` } : first;
    if (/^(?:window|self|global|this)$/.test(type)) return { code: `module.exports = ${type === 'global' || type === 'this' ? 'globalThis' : type}[${JSON.stringify(first)}]${rest};` };
    if (type === 'promise') return { code: `export default await (${first});` };
    if (/^(?:script|system|jsonp)$/.test(type)) throw new Error(`externals: the type "${type}" of "${source}" is not supported`);
    return { code: `module.exports = ${first}${rest};` };
  };
  const made = new Map();
  const decide = async (test, source, importer) => {
    const context = importer ? path.dirname(importer) : root;
    const matched = () => (page ? globalOf(source, source) : source);
    if (typeof test === 'string') return test === source ? matched() : null;
    if (test instanceof RegExp) return (test.lastIndex = 0), test.test(source) ? matched() : null;
    if (typeof test === 'function') {
      return new Promise((resolve, reject) => {
        const done = (error, value) => (error ? reject(error) : resolve(answer(value, source)));
        // Three parameters: the older form that takes the context and the request; otherwise the object form, which may also give a promise.
        const out = test.length >= 3 ? test(context, source, done) : test({ context, request: source, contextInfo: { issuer: importer ?? '', compiler: '' }, getResolve: () => async (ctx, request) => (await resolveId(request, path.join(ctx, 'noop.js'), { kind: 'import-statement' }, null))?.id }, done);
        if (out && typeof out.then === 'function') out.then((value) => resolve(answer(value, source)), reject);
      });
    }
    if (test && typeof test === 'object' && Object.prototype.hasOwnProperty.call(test, source)) return answer(test[source], source);
    return null;
  };
  return {
    name: 'webpack-externals',
    async resolveId(source, importer, options) {
      if (options.isEntry || source.startsWith('\0')) return null;
      for (const test of tests) {
        const id = await decide(test, source, importer);
        if (id?.code) {
          made.set(`\0external:${source}`, id.code);
          return `\0external:${source}`;
        }
        if (id) return { id, external: true };
      }
      return null;
    },
    load: (id) => (made.has(id) ? { code: made.get(id), moduleType: 'js' } : null),
  };
};

/** webpack's `resolve.modules`: directories (absolute) searched for a bare request before `node_modules`. */
const modulesPlugin = (dirs) => ({
  name: 'webpack-resolve-modules',
  async resolveId(source, importer, options) {
    if (!source || source.startsWith('.') || source.startsWith('\0') || path.isAbsolute(source) || /^[a-z][a-z0-9+.-]*:/i.test(source)) return null;
    for (const dir of dirs) {
      const resolved = await this.resolve(path.join(dir, source), importer, { ...options, skipSelf: true });
      if (resolved && !resolved.external) return resolved;
    }
    return null;
  },
});

/** webpack's `devtool` as a source map mode of the bundler; `eval` kinds make none (the bundler has no eval wrapper). */
const devtoolMode = (devtool) => {
  if (typeof devtool !== 'string' || !devtool || /^eval(?!-.*source-map)/.test(devtool) || devtool === 'eval') return null;
  if (!/source-map/.test(devtool)) return null;
  if (/^inline-/.test(devtool)) return 'inline';
  if (/^hidden-/.test(devtool)) return 'external';
  return 'linked';
};

/** webpack's `entry`: a path, a list of them, an object of them (or of `{ import }`), or a function that gives one of these. Names are not kept. */
const webpackEntries = (entry, context) => {
  if (!entry || typeof entry === 'function') return undefined;
  const base = typeof context === 'string' ? path.resolve(root, context) : root;
  const paths = (value) => (typeof value === 'string' ? [value] : Array.isArray(value) ? value.flatMap(paths) : value && typeof value === 'object' && value.import ? paths(value.import) : value && typeof value === 'object' && !(value instanceof RegExp) ? Object.values(value).flatMap(paths) : []);
  return paths(entry).map((p) => (p.startsWith('.') ? path.resolve(base, p) : p));
};

/** The name of each of those files: that of its entry (an entry of several files has it for the last one, which is its own). */
const webpackEntryNames = (entry) => (entry && typeof entry === 'object' && !Array.isArray(entry)
  ? Object.entries(entry).flatMap(([name, value]) => webpackEntries({ [name]: value }).map((_, i, all) => (i === all.length - 1 ? name : `${name}-${i + 1}`))) : []);

const aliasPlugin = (alias) => {
  const entries = Array.isArray(alias) ? alias : Object.entries(alias ?? {}).map(([find, replacement]) => ({ find, replacement }));
  return {
    name: 'alias',
    async resolveId(source, importer, options) {
      for (const { find, replacement } of entries) {
        let target = null;
        if (find instanceof RegExp) {
          if (find.test(source)) target = source.replace(find, replacement);
        } else if (typeof find === 'string' && find.endsWith('$')) {
          // webpack's `name$`: that request only, not the ones below it.
          if (source === find.slice(0, -1)) target = replacement;
        } else if (source === find || source.startsWith(find + '/')) target = replacement + source.slice(find.length);
        if (target === null || target === source) continue;
        const resolved = await this.resolve(target, importer, { ...options, skipSelf: true });
        return resolved ?? { id: target };
      }
      return null;
    },
  };
};

/**
 * `vite/modulepreload-polyfill`, which Vite makes itself: a framework imports it first in its client entry. A browser that does not know
 * `<link rel="modulepreload">` fetches those files as soon as the links are there. A server has no links, and gets an empty module.
 */
const preloadPolyfillPlugin = () => {
  const id = 'vite/modulepreload-polyfill';
  return {
    name: 'rathkit:modulepreload-polyfill',
    resolveId: (source) => (source === id ? `\0${id}.js` : null),
    load(loaded) {
      if (loaded !== `\0${id}.js`) return null;
      if (environment.server || (environment.options.build?.modulePreload ?? settings.build?.modulePreload)?.polyfill === false) return { code: '', moduleSideEffects: false };
      return PRELOAD_POLYFILL;
    },
  };
};

/** The texts around a chunk, in the order they are asked for. */
const WRAPPERS = ['banner', 'intro', 'outro', 'footer'];
const bannerPlugin = (output, list) => {
  // The config's text, then that of each plugin with a hook of the name (a function, or the text itself).
  const text = async (name, chunk) => {
    const value = output?.[name];
    const parts = [typeof value === 'function' ? await value(chunk) : value];
    for (const plugin of inHookOrder(list, name)) parts.push(handlerOf(plugin[name]) ? await callHook(plugin, name, [chunk]) : plugin[name]);
    return parts.filter((part) => typeof part === 'string' && part !== '').join('\n');
  };
  return {
    name: 'output-wrappers',
    async renderChunk(code, chunk) {
      const [banner, intro, outro, footer] = await Promise.all(WRAPPERS.map((name) => text(name, chunk)));
      if (!banner && !intro && !outro && !footer) return null;
      const parts = [banner, intro, code, outro, footer].filter((p) => p !== '');
      return { code: parts.join('\n'), map: null };
    },
  };
};

const isWebpackPlugin = (raw) => {
  if (typeof raw === 'function') return true;
  if (!raw || typeof raw !== 'object' || typeof raw.apply !== 'function') return false;
  // A class instance with `apply(compiler)` (it may have a `setup` of its own), or a plain object that is not a Rollup/Vite/esbuild plugin (those have a name, hooks or `setup`).
  if (Object.getPrototypeOf(raw) !== Object.prototype) return raw.apply.length <= 1;
  if (typeof raw.setup === 'function') return false;
  return raw.name === undefined && !HOOKS.some((h) => handlerOf(raw[h]));
};

/** The options of a module federation plugin (webpack's, rspack's or Vite's), which the bundler carries out itself. */
let federationOptions = null;
const federationOf = (raw) => {
  if (!raw || typeof raw !== 'object' || process.env.RATHKIT_REAL_FEDERATION_PLUGIN) return null;
  if (raw.__federationOptions) return raw.__federationOptions;
  const options = raw._options;
  if (options && typeof options === 'object' && typeof options.name === 'string' && (raw.constructor?.name === 'ModuleFederationPlugin' || options.exposes || options.remotes || options.shared)) return options;
  return null;
};

const normalizePlugin = async (raw) => {
  if (!raw || (typeof raw !== 'object' && typeof raw !== 'function')) return [];
  const federation = federationOf(raw);
  if (federation) {
    federationOptions = federation;
    return [];
  }
  // (A webpack plugin may have a `setup` of its own; esbuild's have no `apply`.)
  if (typeof raw === 'object' && typeof raw.setup === 'function' && typeof raw.apply !== 'function' && !HOOKS.some((h) => raw[h])) return [await adaptEsbuild(raw)];
  if (isWebpackPlugin(raw)) {
    // The ones that ship with webpack are done here; the rest apply to the compiler of webpack.mjs.
    const kind = raw?.constructor?.name;
    // Style sheets are extracted by the bundler itself; the plugin only marks that the config wants them in files.
    if (kind === 'MiniCssExtractPlugin') return [];
    if (NOOP_PLUGINS.includes(kind)) return [];
    const builtIn = builtInPlugin(raw);
    wp.plugins.push(builtIn ?? raw);
    return [];
  }
  // Vite's `apply`: only for the build.
  const command = cli.serve ? 'serve' : 'build';
  if ((typeof raw.apply === 'string' && raw.apply !== command) || (typeof raw.apply === 'function' && !raw.apply({}, { command, mode: cli.mode ?? 'production', isSsrBuild: !!cli.ssr }))) return [];
  return [raw];
};

const orderPlugins = (list) => [...list.filter((p) => p.enforce === 'pre'), ...list.filter((p) => !p.enforce), ...list.filter((p) => p.enforce === 'post')];

/** Bundles a configuration file with this program (packages stay external) and imports the result, or returns null if that cannot be done. */
async function importBundled(file) {
  const exe = process.env.RATHKIT_EXE;
  if (!exe) return null;
  const dir = path.dirname(file);
  // Next to the file, so the packages it names are found from where it is.
  const out = path.join(dir, `.rkp-config-${process.pid}-${Date.now()}.mjs`);
  const here = pathToFileURL(file).href;
  const args = ['bundle', file, '--format', 'esm', '--packages', 'external', '--outfile', out, '--no-config',
    `--define:import.meta.url=${JSON.stringify(here)}`, `--define:import.meta.dirname=${JSON.stringify(dir)}`, `--define:import.meta.filename=${JSON.stringify(file)}`,
    // `__dirname` is each file's own folder (a config that imports `./config/theme.ts`, which reads a file next to itself).
    '--original-paths'];
  const built = spawnSync(exe, args, { cwd: dir, encoding: 'utf8' });
  if (built.status !== 0) return null;
  try {
    return { module: await import(pathToFileURL(out).href) };
  } finally {
    try { fs.unlinkSync(out); } catch {}
  }
}

async function init(params) {
  if (process.env.RATHKIT_PLUGIN_DEBUG) console.error('[host] init', params.config);
  root = params.root;
  cli = params.cli ?? {};
  configPath = params.config ? path.resolve(root, params.config) : undefined;
  isVite = !!configPath && /^vite\.config\./.test(path.basename(configPath));
  compilesFirst = isVite;
  // As Vite does before it reads the config: what a config loads may set it otherwise, and the builds of an app inherit it.
  if (compilesFirst && !guest && !hosted) process.env.NODE_ENV ||= cli.serve ? 'development' : 'production';
  if (!hosted && !guest) installWebpackShims();
  for (const entry of cli.entries ?? []) usedChunkNames.add(`${path.basename(entry, path.extname(entry))}.js`);
  let config = hosted?.shared?.config ?? hosted?.object ?? params.object ?? {};
  const parcelrcOnly = params.config && /\.parcelrc$/.test(params.config);
  if (/^rsbuild\.config\./.test(path.basename(configPath ?? '')) && !params.object && !hosted) {
    process.env.NODE_ENV ||= cli.serve || cli.mode === 'development' ? 'development' : 'production';
    config = await rsbuildConfig(configPath);
  } else if (RSLIB_CONFIG.test(path.basename(configPath ?? ''))) {
    process.env.NODE_ENV ||= 'production';
    if (cli.app) return resolveRslib(configPath);
    config = await rslibConfig(configPath, Number(process.env.RATHKIT_RSLIB));
  } else if (params.config && !params.object && !hosted?.object && !parcelrcOnly && !hosted?.shared) {
    // (A build of an app that shares nothing has a config, and plugins, of its own.)
    const url = pathToFileURL(path.resolve(root, params.config)).href + (hosted ? `?build=${hosted.key}` : '');
    let mod;
    try {
      mod = await import(url);
    } catch (error) {
      // Node cannot follow imports without an extension or of a folder, which a TypeScript config often has; Vite bundles the config
      // to get around that, and so does this.
      // A configuration written for CommonJS (`__dirname`, `require`) fails the same way in an ES module, and bundling gives it the values.
      // Node before 22.18 does not read TypeScript by itself, and later ones only what is JavaScript without its types (no `enum`).
      const needsBundling = ['ERR_MODULE_NOT_FOUND', 'ERR_UNSUPPORTED_DIR_IMPORT', 'ERR_UNKNOWN_FILE_EXTENSION', 'ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX'].includes(error?.code)
        || (error instanceof ReferenceError && /\b(__dirname|__filename|require) is not defined/.test(error.message));
      const bundled = needsBundling ? await importBundled(path.resolve(root, params.config)) : null;
      if (!bundled) throw new Error(`Cannot load ${params.config}: ${error.message}`);
      mod = bundled.module;
    }
    config = mod.default ?? mod;
    if (typeof config === 'function') config = await config({ command: cli.serve ? 'serve' : 'build', mode: cli.mode ?? 'production', isSsrBuild: !!cli.ssr }, {});
    config = await config;
    if (Array.isArray(config)) config = config[0] ?? {};
  }
  if (!config.rsbuild && !config.rslib && usesNative(config)) config = withoutNative(config);
  configOptions = { define: { ...(config.define ?? {}) }, alias: config.resolve?.alias ?? config.alias };
  // webpack's `mode` sets `process.env.NODE_ENV` (`optimization.nodeEnv` names another value, or false for none).
  {
    const nodeEnv = config.optimization?.nodeEnv ?? (config.mode === 'development' || config.mode === 'production' ? config.mode : undefined);
    if (typeof nodeEnv === 'string' && !('process.env.NODE_ENV' in configOptions.define)) configOptions.define['process.env.NODE_ENV'] = JSON.stringify(nodeEnv);
  }
  wp.config = config;
  // webpack's `output.publicPath` is what its loaders write addresses with, unless the command line says another; Rspack has a second name for it.
  if (hosted?.compiler || (configPath && /^(?:webpack|rspack|rsbuild)\./.test(path.basename(configPath)))) {
    const { publicPath } = config.output ?? {};
    // (`./` is what the program has when nothing is said.)
    if (typeof publicPath === 'string' && publicPath !== 'auto' && ['', './', undefined].includes(publicPathGiven)) publicPathGiven = publicPath;
    if (hosted?.compiler || !/^webpack\./.test(path.basename(configPath))) configOptions.define['import.meta.rspackPublicPath'] ??= JSON.stringify(publicPathGiven ?? '');
    // (Known when the files are put together: see wpSeal.)
    for (const name of ['import.meta.rspackHash', '__webpack_hash__']) configOptions.define[name] ??= JSON.stringify(HASH_STANDS);
  }
  if (config.oxc === false || config.esbuild === false) compilesFirst = false;
  let list = hosted?.shared ? [...hosted.shared.list] : [];
  if (!hosted?.shared) for (const raw of flatten(await Promise.all(flatten(config.plugins ?? [])))) list.push(...(await normalizePlugin(raw)));
  // A plugin with `sharedDuringBuild` is the same one in every build of an app.
  if (hosted && !hosted.shared) list = list.map((plugin) => (plugin.sharedDuringBuild && hosted.list.find((other) => other.name === plugin.name)) || plugin);
  // @vitejs/plugin-legacy builds a second, SystemJS bundle in a second Rollup pass and then looks up that bundle's polyfill chunks when it writes the
  // page; Pack builds one pass, so its plugins would fail the page with "No corresponding legacy polyfill chunk". They are left out, `import.meta.env.LEGACY`
  // is false (the modern bundle), and old browsers are served by `--target es5` or a browserslist query, which lower the syntax in the one bundle.
  if (list.some((p) => /^vite:legacy-/.test(p?.name ?? ''))) {
    list = list.filter((p) => !/^vite:legacy-/.test(p?.name ?? ''));
    configOptions.define = { 'import.meta.env.LEGACY': 'false', ...configOptions.define };
    process.stderr.write('warning: @vitejs/plugin-legacy builds no separate nomodule bundle or polyfill chunks with Pack; the plugin is skipped. Use --target es5 (or a browserslist query) to lower the syntax of the one bundle.\n');
  }
  if (!hosted?.shared) list = orderPlugins(list);
  // Vite config hooks may add definitions, aliases, and the conditions and package.json fields modules are resolved by. A hook is a function, or
  // an object with a `handler` (and an `order`).
  const command = cli.serve ? 'serve' : 'build';
  const mode = cli.mode || (cli.serve ? 'development' : 'production');
  resolveExtras = { conditions: [], mainFields: [] };
  settings = Object.fromEntries(MERGED.map((key) => [key, config[key]]));
  const takeResolve = (resolve) => {
    if (!resolve) return;
    for (const c of toArray(resolve.conditions ?? [])) if (!resolveExtras.conditions.includes(c)) resolveExtras.conditions.push(c);
    for (const f of toArray(resolve.mainFields ?? [])) if (!resolveExtras.mainFields.includes(f)) resolveExtras.mainFields.push(f);
  };
  // What `config` hooks ask to leave out of the bundle (`build.rollupOptions.external`; vite-plugin-externalize-deps does).
  const hookExternals = [...(hosted?.shared?.hookExternals ?? [])];
  if (hosted?.shared) ({ settings, configOptions } = { settings: hosted.shared.settings, configOptions: { ...hosted.shared.configOptions } });
  for (const plugin of hosted?.shared ? [] : inHookOrder(list, 'config')) {
    const hook = handlerOf(plugin.config);
    if (hook) {
      // (Vite hands its hooks a config that has the sections the command line fills in; plugins write to them without checking.)
      // What the hooks before it returned is in it: a plugin may wrap the `builder.buildApp` of another (React Router does).
      const so = { ...config, ...Object.fromEntries(MERGED.filter((key) => settings[key] !== undefined).map((key) => [key, settings[key]])) };
      const { define, alias } = configOptions;
      const resolve = { ...(config.resolve ?? {}), ...(alias ? { alias } : {}) };
      const given = { ...so, root, ...(define && Object.keys(define).length ? { define: { ...define } } : {}), ...(config.resolve || alias ? { resolve } : {}), build: linkOptions({ ...(so.build ?? {}) }), server: { ...(so.server ?? {}) }, preview: { ...(config.preview ?? {}) }, optimizeDeps: { ...(config.optimizeDeps ?? {}), esbuildOptions: { ...(config.optimizeDeps?.esbuildOptions ?? {}) } } };
      const { conditions, mainFields } = resolve;
      const returned = await hook.call(createContext(plugin), given, { command, mode, isSsrBuild: !!cli.ssr });
      // A hook may write to the config it is given, instead of returning what it changes or as well (Storybook sets the page to build this way).
      for (const key of MERGED) if (settings[key] !== undefined || (given[key] !== undefined && (typeof given[key] !== 'object' || Object.keys(given[key] ?? {}).length > 0))) settings[key] = given[key];
      if (given.define) configOptions.define = given.define;
      if (given.resolve) {
        if (given.resolve.alias) configOptions.alias = given.resolve.alias;
        takeResolve({ conditions: given.resolve.conditions === conditions ? [] : given.resolve.conditions, mainFields: given.resolve.mainFields === mainFields ? [] : given.resolve.mainFields });
      }
      if (returned) for (const key of MERGED) settings[key] = mergeSettings(settings[key], returned[key]);
      if (returned?.define) configOptions.define = { ...configOptions.define, ...returned.define };
      if (returned?.resolve?.alias) configOptions.alias = [...aliasList(configOptions.alias), ...aliasList(returned.resolve.alias)];
      takeResolve(returned?.resolve);
      const external = returned?.build?.rollupOptions?.external ?? returned?.build?.rolldownOptions?.external;
      if (external) hookExternals.push(...toArray(external));
    }
  }
  // Vite's environments: `client` is that of a page, `ssr` that of a server, and a config may name others (a server unless `consumer` says `client`).
  const environmentNamed = async (name) => {
    const known = settings.environments?.[name];
    // `ssr.external`, `ssr.noExternal` and `ssr.resolve` are the older way to say it for the environment `ssr`.
    const older = name === 'ssr' ? { resolve: { ...(settings.ssr?.resolve ?? {}), external: settings.ssr?.external, noExternal: settings.ssr?.noExternal }, build: { emitAssets: settings.build?.ssrEmitAssets } } : {};
    // (As in Vite, `build` of the config is that of every environment, which may have more to say.)
    const { ssr: _entry, ssrEmitAssets: _emit, outDir, ...shared } = settings.build ?? {};
    // (The folder of a single build is that of the command line. An app has none there.)
    if (cli.app && outDir !== undefined) shared.outDir = outDir;
    let options = mergeSettings({ build: shared }, mergeSettings(older, known ?? {}));
    if ((options.consumer ?? name) === 'client') options.resolve = { ...(config.resolve ?? {}), ...(options.resolve ?? {}) };
    options.define ??= {};
    const webworker = name === 'ssr' && settings.ssr?.target === 'webworker';
    for (const plugin of inHookOrder(list, 'configEnvironment')) {
      const hook = handlerOf(plugin.configEnvironment);
      if (!hook) continue;
      const returned = await hook.call(createContext(plugin), name, options, { command, mode, isSsrBuild: !!cli.ssr, isSsrTargetWebworker: webworker });
      if (returned) options = mergeSettings(options, returned);
    }
    return { name, server: (options.consumer ?? (name === 'client' ? 'client' : 'server')) === 'server', options };
  };
  if (cli.app) return resolveApp({ config, list, hookExternals, environmentNamed });
  {
    const name = cli.environment ?? (cli.ssr ? 'ssr' : 'client');
    if (cli.environment && !settings.environments?.[name] && name !== 'client' && name !== 'ssr') throw new Error(`The config has no environment "${name}" (it has ${['client', 'ssr', ...Object.keys(settings.environments ?? {}).filter((n) => n !== 'client' && n !== 'ssr')].join(', ')})`);
    environment = hosted?.shared ? { ...hosted.environment, options: { ...hosted.environment.options, define: hosted.target.config.define } } : await environmentNamed(name);
    const { options } = environment;
    if (name === 'ssr' && settings.ssr?.target === 'webworker') process.stderr.write("warning: ssr.target 'webworker' is not supported: the output is for Node\n");
    configOptions.define = { ...configOptions.define, ...options.define };
    const swap = (list2) => [...new Set(toArray(list2 ?? []).map((c) => (c === 'development|production' ? mode : c)))];
    // (The conditions and fields of the config itself are for the browser; a server has its own.)
    if (environment.server) resolveExtras = { conditions: [], mainFields: [] };
    // webpack's `resolve.conditionNames` (`import`, `require` and `default` are picked by the request here, so they are not extra ones).
    else takeResolve({ conditions: toArray(config.resolve?.conditionNames).filter((c) => typeof c === 'string' && !['import', 'require', 'default', '...'].includes(c)) });
    takeResolve({ conditions: swap(options.resolve?.conditions), mainFields: options.resolve?.mainFields });
  }
  // One resolved config for all of them, with the plugin list (plugins look each other up in it, and some add a plugin to it:
  // vite-plugin-compression2 adds the one that compresses the bundle); what is added runs like the others.
  const resolvedConfig = hosted?.shared ? hosted.shared.resolved : viteConfig();
  if (!hosted?.shared) resolvedConfig.plugins = [...list];
  for (const plugin of hosted?.shared ? [] : inHookOrder(list, 'configResolved')) {
    const hook = handlerOf(plugin.configResolved);
    if (hook) await hook.call(createContext(plugin), resolvedConfig);
  }
  if (!hosted?.shared) for (const added of resolvedConfig.plugins.slice(list.length)) list.push(...(await normalizePlugin(added)));
  // `applyToEnvironment` leaves a plugin out of an environment, or puts others in its place. Its hooks for the server and the page are for all of them.
  {
    const applied = [];
    for (const plugin of list) {
      const answer = typeof plugin.applyToEnvironment === 'function' ? await plugin.applyToEnvironment(environmentOf()) : true;
      if (answer === true) applied.push(plugin);
      else {
        const { name, configureServer, transformIndexHtml, handleHotUpdate } = plugin;
        if (configureServer || transformIndexHtml || handleHotUpdate) applied.push({ name, configureServer, transformIndexHtml, handleHotUpdate });
        if (answer) for (const other of flatten(await Promise.all(flatten([answer])))) applied.push(...(await normalizePlugin(other)));
      }
    }
    list = applied;
  }
  // Parcel plugins: a `.parcelrc` (given as the config, or found at the root), or `parcel` in the config.
  const parcelPlugins = [];
  {
    const rc = parcelrcOnly ? path.resolve(root, params.config) : typeof config.parcel === 'string' ? path.resolve(root, config.parcel) : config.parcel === undefined && fs.existsSync(path.join(root, '.parcelrc')) ? path.join(root, '.parcelrc') : null;
    try {
      if (rc || (config.parcel && typeof config.parcel === 'object')) {
        parcel.config = rc ? readParcelConfig(rc) : parcelConfigFrom(config.parcel, root);
        const pipelines = await loadPipelines();
        const any = Object.values(pipelines).some((v) => (Array.isArray(v) ? v.length : Object.keys(v).length));
        if (any) {
          parcel.active = true;
          parcelPlugins.push(parcelAdapter(pipelines));
        }
      }
    } catch (error) {
      throw new Error(`Cannot read the Parcel configuration: ${error.message}`);
    }
  }
  const pre = [];
  if (hookExternals.length) pre.push(externalPlugin(hookExternals));
  {
    const external = environment.options.build?.rolldownOptions?.external ?? environment.options.build?.rollupOptions?.external;
    if (external) pre.push(externalPlugin(external));
  }
  if (config.external || config.build?.rollupOptions?.external) pre.push(externalPlugin(config.external ?? config.build.rollupOptions.external));
  if (config.externals && !config.external) pre.push(webpackExternalsPlugin(config.externals, hosted?.compiler ? pageOf(config) : null));
  {
    const dirs = toArray(config.resolve?.modules).filter((d) => typeof d === 'string' && path.isAbsolute(d));
    if (dirs.length) pre.push(modulesPlugin(dirs));
  }
  if (configOptions.alias && (Array.isArray(configOptions.alias) ? configOptions.alias.length : Object.keys(configOptions.alias).length)) pre.push(aliasPlugin(configOptions.alias));
  const rules = config.module?.rules;
  const post = [];
  if (isVite) pre.push(preloadPolyfillPlugin());
  // Webpack plugins may ask for modules with inline loaders (`loader.js!./template.html`) even without rules.
  if (rules || wp.plugins.length) post.push(adaptWebpackRules(rules ?? []));
  const output = config.output ? toArray(config.output)[0] : config.build?.rollupOptions?.output ? toArray(config.build.rollupOptions.output)[0] : null;
  // `options` hooks may change the input options: `external`, and the plugin list itself (the CommonJS
  // plugin adds a resolver that way).
  // (A server build has an entry of its own: `build.ssr`, or the input of its environment. Astro's plugins add to it.)
  const own = environment.options;
  const ownInput = own.build?.rolldownOptions?.input ?? own.build?.rollupOptions?.input ?? own.input ?? (environment.name === 'ssr' && typeof settings.build?.ssr === 'string' ? settings.build.ssr : undefined);
  const firstInput = ownInput ?? config.input ?? cli.entries ?? [];
  let inputOptions = { input: firstInput, external: config.external ?? [], plugins: list };
  const firstExternal = inputOptions.external;
  for (const plugin of [...list]) {
    const fn = handlerOf(plugin.options);
    if (fn) {
      const returned = await fn.call(createContext(plugin), inputOptions);
      if (returned && typeof returned === 'object') inputOptions = returned;
    }
  }
  list = flatten(inputOptions.plugins);
  optionsInput = inputOptions.input;
  if (WRAPPERS.some((name) => output?.[name] || list.some((plugin) => plugin[name]))) post.push(bannerPlugin(output, list));
  const externals = inputOptions.external !== firstExternal ? toArray(inputOptions.external) : [];
  // Plugins written for webpack's compiler get one together; they are applied once, before the first build.
  const compilerPlugins = [];
  // (A webpack config that only lists minimizers, terser-webpack-plugin for example, needs the compiler as well.)
  if (hosted?.compiler || wp.plugins.length || toArray(config.optimization?.minimizer ?? []).some((m) => m && m !== '...')) {
    wp.active = true;
    await wpInit();
    compilerPlugins.push(wpAdapter());
    if (wp.provide) compilerPlugins.push(provideAdapter());
    if (hosted?.compiler) compilerPlugins.push(resourceAdapter(), devClientAdapter());
  }
  // A project that lists its own plugin for these languages keeps it; otherwise Less, Sass and Stylus are compiled when installed.
  // (so does a webpack rule that names sass-loader, less-loader or stylus-loader.)
  const ruleLoaders = flatten(rules ?? []).flatMap(function expand(r) { return [r, ...flatten(r.rules ?? []).flatMap(expand), ...flatten(r.oneOf ?? []).flatMap(expand)]; }).flatMap((r) => normalizeUse(r).map((u) => String(u.loader ?? '')));
  const ownPreprocessor = [...pre, ...list, ...post].some((plugin) => /less|sass|scss|stylus/i.test(plugin?.name ?? '')) || ruleLoaders.some((l) => /(?:^|[\\/])(?:sass|less|stylus)-loader(?:[\\/]|$)/.test(l));
  // (Plugins of esbuild's do that themselves.)
  const preprocessors = hosted?.object && !hosted.compiler && !config.rslib && !config.styles ? null : await stylePlugin(root, config.css ?? {}, cli.mode, !ownPreprocessor && config.styles?.compiled !== false, config.styles?.compiled === false);
  // (Where a plugin of Parcel's compiles a sheet, PostCSS gets what it made.)
  const late = preprocessors && config.styles?.compiled === false;
  plugins = [...(externals.length ? [externalPlugin(externals)] : []), ...(preprocessors && !late ? [preprocessors] : []), ...pre, ...compilerPlugins, ...parcelPlugins, ...(late ? [preprocessors] : []), ...list, ...post];
  // (Rollup's plugin for CommonJS turns such modules into ES modules with names that only Rollup can look up. The program reads CommonJS itself.)
  const isForCommonjs = (plugin) => plugin.name === 'commonjs' && handlerOf(plugin.transform);
  const readsCommonjs = plugins.some(isForCommonjs);
  plugins = plugins.filter((plugin) => !isForCommonjs(plugin));
  if (hosted?.collector) plugins.push(hosted.collector);
  const { manifest } = environment.options.build ?? {};
  // An environment of a Vite config is built (`--environment NAME`, or `--ssr`, which is `ssr`): its files are named and referred to as the config says.
  const named = !!(cli.environment || cli.ssr);
  if (named && (manifest ?? settings.build?.manifest)) plugins.push(manifestPlugin(manifest ?? settings.build.manifest));
  const hooks = {};
  shaking = config.treeshake;
  if (shakingRule() !== undefined) plugins.push(shakingPlugin);
  for (const name of HOOKS) hooks[name] = hooksOf(name).length > 0;
  hooks.transform = hooksOf('transform').length > 0;
  // (what asks for the graph of the build: the development server's hooks read it as `server.moduleGraph`)
  hooks.moduleGraph = !!cli.serve && ['handleHotUpdate', 'hotUpdate', 'configureServer'].some((name) => hooksOf(name).length > 0);
  // (an `options` hook may have replaced the input, as @rollup/plugin-multi-entry does)
  const input = inputOptions.input !== firstInput ? inputOptions.input : ownInput ?? config.input ?? config.build?.rollupOptions?.input ?? config.build?.lib?.entry ?? webpackEntries(config.entry, config.context)
    // (The build of an app's pages starts from the page of the project when nothing is said, as in Vite.)
    ?? (hosted && !environment.server && !(hosted.mayBeNone && !fs.existsSync(path.join(root, 'index.html'))) ? 'index.html' : undefined);
  startsFromPage = !environment.server && Object.values(typeof input === 'string' ? [input] : input ?? []).some((file) => typeof file === 'string' && /\.html$/i.test(file));
  // How an environment's output is cut into files. (Settings of the config as a whole are among the environment's.)
  let ownOutput = hosted?.output ?? [own.build?.rolldownOptions?.output ?? own.build?.rollupOptions?.output].flat()[0] ?? {};
  watchMode ||= !!hosted?.watch;
  // (A plugin may say more about it: Nuxt puts what every page needs in one file this way.)
  if (named) for (const plugin of hooksOf('outputOptions')) ownOutput = (await callHook(plugin, 'outputOptions', [ownOutput])) ?? ownOutput;
  inlineLimit = () => own.build?.assetsInlineLimit ?? settings.build?.assetsInlineLimit ?? 4096;
  const workerOutput = [(settings.worker ?? config.worker)?.rolldownOptions?.output ?? (settings.worker ?? config.worker)?.rollupOptions?.output].flat()[0];
  const workerNames = () => (typeof workerOutput?.entryFileNames === 'string' ? workerOutput.entryFileNames : inAssets('.js') ?? null);
  // (Vite cuts a worker into files only when the config says that workers are ES modules.)
  const workerChunks = () => ((settings.worker ?? config.worker)?.format !== 'es' || workerOutput?.codeSplitting === false || workerOutput?.inlineDynamicImports === true ? null
    : typeof workerOutput?.chunkFileNames === 'string' ? workerOutput.chunkFileNames : inAssets('.js') ?? 'assets/[name]-[hash].js');
  const oneFile = named && (ownOutput.codeSplitting === false || ownOutput.inlineDynamicImports === true);
  if (named && !oneFile) readCodeGroups(ownOutput);
  // (who is given the finished files; the hooks of a page are given them beside the page)
  hooks.wholeBundle = hooks.generateBundle || hooks.writeBundle || plugins.some((p) => p.transformIndexHtml);
  hooks.moduleGraph ||= codeGroups.some((g) => g.tags?.length > 0);
  // (`watchFiles` of a bundle of Rollup are its modules.)
  hooks.moduleGraph ||= !!memory;
  federationOptions ??= config.federation ?? config.moduleFederation ?? null;
  return {
    // Functions and promises cannot be carried out of the host (a regular expression goes as its source and flags); what is left is plain data.
    federation: federationOptions ? JSON.parse(JSON.stringify(federationOptions, (key, value) => (typeof value === 'function' && key === 'afterGenerate' ? String(value) : typeof value === 'function' || value instanceof Promise ? undefined : value instanceof RegExp ? { __regexp: value.source, flags: value.flags } : value))) : null,
    plugins: plugins.map((p) => p.name ?? 'anonymous'),
    styleOnly: !params.config,
    serve: !cli.serve ? null : hosted?.dev ? { ...serverSettings({ hmr: settings.server?.hmr, publicDirs: [] }), behind: hosted.dev.open({ send, moduleGraph, transformIndexHtml }) } : serverSettings(settings.server),
    server: environment.server,
    markedDefault: readsCommonjs || config.markedDefault === true,
    emitAssets: environment.server && own.build?.emitAssets === true,
    packageRules: environment.server && (own.resolve?.external === true || own.resolve?.noExternal === true || toArray(own.resolve?.external ?? []).length + toArray(own.resolve?.noExternal ?? []).length > 0),
    hooks,
    define: Object.entries(configOptions.define).map(([k, v]) => [k, typeof v === 'string' ? v : JSON.stringify(v)]),
    // Aliases that are a name and a path (what `import.meta.glob` patterns need); the others (patterns, functions) work through the plugin.
    aliases: aliasList(configOptions.alias)
      .filter((a) => typeof a?.find === 'string' && typeof a.replacement === 'string' && path.isAbsolute(a.replacement)).map((a) => [a.find, a.replacement]),
    conditions: resolveExtras.conditions,
    mainFields: resolveExtras.mainFields,
    jsx: config.native?.jsx ?? jsxSettings(config),
    targets: isVite && !cli.serve && !environment.server ? buildTargets({ ...settings.build, ...own.build }) : null,
    extensions: Array.isArray(config.resolve?.extensions) ? config.resolve.extensions.filter((e) => typeof e === 'string') : [],
    sourcemap: devtoolMode(config.devtool),
    groupsTakeAll: codeGroups.length > 0,
    splitGroups: codeGroups.length > 0 ? codeGroups.map((g) => g.spec) : readSplitGroups(config, config.mode ?? cli.mode ?? 'production'),
    output: named ? { format: { es: 'esm', esm: 'esm', module: 'esm', cjs: 'cjs', commonjs: 'cjs', iife: 'iife', umd: 'umd', amd: 'amd' }[ownOutput.format] ?? null, name: typeof ownOutput.name === 'string' ? ownOutput.name : null, oneFile, defaultAlone: !!hosted?.target && !hosted.compiler && ownOutput.exports !== 'named', unreadEntries: hosted?.rolled ? own.build.rolldownOptions.preserveEntrySignatures === false : !!hosted?.target && !hosted.compiler && !environment.server && !own.build?.lib && !(own.build?.rolldownOptions?.preserveEntrySignatures ?? own.build?.rollupOptions?.preserveEntrySignatures), globals: typeof ownOutput.globals === 'function' ? Object.fromEntries(toArray(own.build?.rolldownOptions?.external ?? own.build?.rollupOptions?.external).filter((name) => typeof name === 'string').map((name) => [name, ownOutput.globals(name)])) : ownOutput.globals ?? null, oneSheet: own.build?.cssCodeSplit === false || !!hosted?.output?.cssFileName, cssMinify: own.build?.cssMinify === undefined ? (environment.server ? true : null) : !!own.build.cssMinify, workerNames: workerNames(), workerChunks: workerChunks(), workerMinify: hosted?.minifyWorkers ?? null } : null,
    // (An app's pages and lazy files have the addresses that the `base` of its Vite config gives them.)
    publicPath: typeof config.output?.publicPath === 'string' && config.output.publicPath !== 'auto' ? config.output.publicPath : hosted?.target && !hosted.compiler && !environment.server ? settings.base ?? '/' : null,
    input: input ? (typeof input === 'string' ? [input] : Array.isArray(input) ? input : Object.values(input)) : [],
    // The names of an environment's files are those its config gives: the keys of the input, and the patterns of the output.
    inputNames: config.rsbuild ? webpackEntryNames(config.entry) : named && input && typeof input === 'object' && !Array.isArray(input) ? Object.keys(input).map((name) => name.replace(/[\u0000-\u001f"#$%&*+,:;<=>?[\]^`{|}\u007f]/g, '_')) : [],
    names: named ? namePatterns(ownOutput) : config.rsbuild?.names ?? null,
    forBrowser: config.rsbuild?.platform === 'browser',
    buildsUrls: named,
    // (What makes the page puts the sheets of its first scripts in it. The others are loaded with their chunks.)
    loadsSheets: named || config.loadsSheets === true || config.rsbuild?.platform === 'browser' || wp.plugins.some((plugin) => /^Html(?:Rspack|Webpack|Bundler)Plugin$/.test(plugin?.constructor?.name ?? '')),
    // (All of them in a library, which has no pages to serve files to.)
    inlineLimit: !named ? 0 : own.build?.lib ? 1e9 : typeof inlineLimit() === 'function' ? 4096 : Number(inlineLimit()) || 0,
    namesClasses: !!(classNaming = isVite ? classNamesOf(settings.css, settings.root ?? process.cwd()) : generatorNames(config)),
    exportsEveryName: !isVite && !!classNaming,
    asksInline: named && !own.build?.lib && typeof inlineLimit() === 'function',
  };
}

/** Vite's `build.manifest`: which file each source became, and what it loads, as JSON in `.vite/manifest.json` (or the name given). */
function manifestPlugin(given) {
  const fileName = given === true ? '.vite/manifest.json' : given;
  const isStyle = (file) => /\.(?:css|scss|sass|less|styl|stylus|pcss|postcss)$/i.test(file);
  return {
    name: 'rathkit:manifest',
    generateBundle(_options, bundle) {
      const sourceOf = (file) => path.relative(root, file).split(path.sep).join('/').replaceAll('\0', '');
      const keyOf = (chunk) => (chunk.facadeModuleId ? sourceOf(chunk.facadeModuleId) : `_${path.posix.basename(chunk.fileName)}`);
      const keys = (files) => files.filter((file) => bundle[file]?.type === 'chunk').map((file) => keyOf(bundle[file]));
      const manifest = {};
      for (const item of Object.values(bundle)) {
        if (item.type !== 'chunk') {
          if (item.originalFileName) manifest[sourceOf(item.originalFileName)] = { file: item.fileName, src: sourceOf(item.originalFileName) };
          continue;
        }
        const css = [...item.viteMetadata.importedCss];
        const assets = [...item.viteMetadata.importedAssets];
        const src = item.facadeModuleId ? sourceOf(item.facadeModuleId) : undefined;
        if (src && item.isEntry && css.length === 1 && isStyle(src)) {
          manifest[src] = { file: css[0], name: item.name, names: [`${path.posix.basename(item.name)}.css`], src, isEntry: true };
          continue;
        }
        const entry = { file: item.fileName, name: item.name, src };
        if (item.isEntry) entry.isEntry = true;
        if (item.isDynamicEntry) entry.isDynamicEntry = true;
        for (const [key, list] of Object.entries({ imports: keys(item.imports), dynamicImports: keys(item.dynamicImports), css, assets })) if (list.length > 0) entry[key] = list;
        manifest[keyOf(item)] = entry;
        // The sheet of a chunk that no source stands for has a line of its own.
        if (!src) for (const file of css) if (bundle[file]) manifest[`_${path.posix.basename(file)}`] = { file, src: `_${path.posix.basename(file)}` };
      }
      const sorted = Object.fromEntries(Object.entries(manifest).sort(([a], [b]) => (a < b ? -1 : 1)));
      this.emitFile({ type: 'asset', fileName, source: JSON.stringify(sorted, undefined, 2) });
    },
  };
}

/** `entryFileNames`, `chunkFileNames` and `assetFileNames` of the environment that is built; a function is asked for each file (`fileName`). */
let patterns = {};
const inAssets = (extension) => (cli.environment ? path.posix.join(environment.options.build?.assetsDir ?? 'assets', `[name]-[hash]${extension}`) : undefined);
/** The entry is a page: its scripts are named like the other files of an app. */
let startsFromPage = false;
const rollupFormat = (output) => ({ esm: 'es', module: 'es', commonjs: 'cjs' })[output.format] ?? output.format ?? 'es';
function namePatterns(output) {
  // (The files of an app are where Vite has them: servers let browsers keep what is in `assets` for good.)
  const chunk = output.chunkFileNames ?? inAssets('.js');
  patterns = { entry: output.entryFileNames ?? (startsFromPage ? inAssets('.js') : undefined), chunk, asset: output.assetFileNames ?? inAssets('[extname]'), paths: output.paths };
  if (patterns.asset) cli.assetFileNames = patterns.asset;
  // (The files that plugins gave while the modules were read have the names of this output.)
  if (memory?.isRead) for (const file of emitted.values()) if (!file.chunk && !file.prebuilt && !file.explicit && file.source !== undefined) file.fileName = fileNameOf(file.name ?? 'asset', file.source, cli.assetFileNames);
  outputGiven = output;
  const text = (value) => (typeof value === 'string' ? value.replaceAll('[format]', rollupFormat(output)) : null);
  return { css: output.cssFileName, entry: text(patterns.entry), chunk: text(patterns.chunk), asset: text(patterns.asset), asks: [patterns.entry, patterns.chunk, patterns.asset].some((value) => typeof value === 'function') };
}

/**
 * Rolldown's `output.codeSplitting.groups` (and `advancedChunks`, its older name), or Rollup's `output.manualChunks` as a function, as the bundler's
 * chunk groups. A group whose `name` is a function is one group for each name it gives.
 */
let codeGroups = [];
function readCodeGroups(output) {
  codeGroups = [];
  const settings = typeof output.codeSplitting === 'object' ? output.codeSplitting : output.advancedChunks;
  const add = (group) => {
    const at = codeGroups.length;
    const number = (key, otherwise) => (typeof (group[key] ?? settings?.[key]) === 'number' ? group[key] ?? settings[key] : otherwise);
    // (The tag `$initial`: what an entry loads at once.)
    codeGroups.push({ ...group, spec: { key: typeof group.name === 'string' ? group.name : `group ${at + 1}`, name: typeof group.name === 'string' ? group.name : null, chunks: group.tags?.includes('$initial') ? 'initial' : 'all', priority: group.priority ?? 0, minChunks: number('minShareCount', 1), minSize: number('minSize', 0), enforce: false } });
    const left = ['maxSize', 'maxModuleSize', 'minModuleSize', 'entriesAware'].filter((key) => (group[key] ?? settings?.[key]) !== undefined);
    if (left.length > 0) console.error(`warning: output.codeSplitting: ${left.join(', ')} of the group '${codeGroups[at].spec.key}' ${left.length > 1 ? 'are' : 'is'} not supported and left out`);
  };
  if (settings) for (const group of settings.groups ?? []) add(group);
  else if (typeof output.manualChunks === 'function') {
    const context = { getModuleInfo: (id) => moduleInfo.get(id) ?? null, getModuleIds: () => moduleInfo.keys() };
    add({ name: (id) => output.manualChunks(id, context) });
  } else if (output.manualChunks) console.error('warning: output.manualChunks is only supported as a function; it is left out');
}

/** Whether the file of an entry may export more than the entry does (`preserveEntrySignatures`), with Vite's defaults. */
function mayExportMore() {
  const build = environment.options?.build ?? {};
  const given = (build.rolldownOptions ?? build.rollupOptions)?.preserveEntrySignatures;
  return given === undefined ? !build.lib : given === false || given === 'allow-extension';
}

/** The groups that the modules of `paths` are in, and all the groups there are now (a function may have named more). */
function matchCodeGroups(paths) {
  const groups = codeGroups.map((g) => ({ ...g.spec, name: typeof g.name === 'string' ? g.name : null }));
  const matches = paths.map(() => []);
  codeGroups.forEach(({ test, name }, g) => {
    const named = new Map();
    paths.forEach((path, index) => {
      // (A pattern is written with `/`. A function is given the id that its tool has: with `\` on Windows, but for Vite.)
      const id = path.replaceAll('\\', '/');
      if (test instanceof RegExp) test.lastIndex = 0;
      if (test !== undefined && test !== null && !(typeof test === 'function' ? test(id) : test instanceof RegExp ? test.test(id) : id.includes(test))) return;
      if (typeof name === 'string') return void matches[index].push(g);
      const given = name(isVite ? id : path, { getModuleInfo: (of) => moduleInfo.get(of) ?? null });
      if (typeof given !== 'string') return;
      if (!named.has(given)) named.set(given, groups.push({ ...groups[g], key: given, name: given }) - 1);
      matches[index].push(named.get(given));
    });
  });
  return { groups, matches: matches.flatMap((list, index) => (list.length > 0 ? [[index, list]] : [])), withImports: codeGroups.every((g) => g.includeDependenciesRecursively !== false), takesEntry: mayExportMore() };
}

/** The browsers that Vite writes for when its config says nothing, or `baseline-widely-available`. */
const WIDELY_AVAILABLE = ['chrome111', 'edge111', 'firefox114', 'safari16.4', 'ios16.4'];

/** `build.target` and `build.cssTarget` of a Vite config, as `--target` takes them. */
function buildTargets(build) {
  const list = (target) => (target === false ? ['esnext'] : toArray(target ?? 'baseline-widely-available').flatMap((one) => (one === 'baseline-widely-available' || one === 'modules' ? WIDELY_AVAILABLE : [String(one)])));
  const js = build.target === undefined ? null : list(build.target).join();
  return { js, css: list(build.cssTarget ?? build.target).join(), byDefault: build.target === undefined && build.cssTarget === undefined };
}

/** `css.modules` of a Vite config (and `css.lightningcss.cssModules`): what classes are called in the page, and by which names scripts find them. Null without any of it. */
function classNamesOf(css, root, base = process.cwd(), kept = /[^a-zA-Z0-9\-_\u00A0-\uFFFF]/g) {
  const modules = css?.modules;
  const lightning = css?.transformer === 'lightningcss' ? css.lightningcss?.cssModules : null;
  const digest = (text, length, form = 'hex') => crypto.createHash('md5').update(text).digest(form === 'hex' ? 'hex' : 'base64url').slice(0, length);
  const word = (name) => name.replace(kept, '-').replace(/^((-?[0-9])|--)/, '_$1');
  const camel = (name) => name.replace(/^[^\p{L}\p{N}]+|[^\p{L}\p{N}]+$/gu, '').split(/[^\p{L}\p{N}]+|(?<=\p{Ll})(?=\p{Lu})|(?<=\p{L})(?=\p{N})|(?<=\p{N})(?=\p{L})|(?<=\p{Lu})(?=\p{Lu}\p{Ll})/u).map((part, i) => (i === 0 ? part.toLowerCase() : part[0].toUpperCase() + part.slice(1).toLowerCase())).join('');
  const dashes = (name) => name.replace(/-+(\w)/g, (_, letter) => letter.toUpperCase());
  if (lightning?.pattern) {
    const fill = (name, file, text) => lightning.pattern.replaceAll('[local]', () => name).replaceAll('[name]', () => path.parse(file).name.replaceAll('.', '-')).replaceAll('[content-hash]', () => digest(text, 6)).replaceAll('[hash]', () => digest(path.relative(root, file), 6));
    return { name: (name, file, text) => word(fill(name, file, text)), exported: (name) => [name] };
  }
  if (!modules || css.transformer === 'lightningcss') return null;
  const { generateScopedName: given, localsConvention: convention, hashPrefix = '', globalModulePaths = [], scopeBehaviour } = modules;
  if (!given && !convention && !globalModulePaths.length && scopeBehaviour !== 'global') return null;
  const isGlobal = (file) => scopeBehaviour === 'global' || globalModulePaths.some((test) => file.match(test));
  const filled = (name, file) => {
    const { name: stem, ext, dir } = path.parse(file);
    const from = path.relative(base, dir).replaceAll('\\', '/').replace(/\.\.(\/)?/g, '_$1');
    return word(given.replace(/\[local\]/gi, () => name)
      .replace(/\[(?:[^:\]]+:)?(?:hash|contenthash)(?::([a-z]+\d*(?:safe)?))?(?::(\d+))?\]/gi, (_, form = 'hex', length = 32) => digest(`${hashPrefix}${path.relative(base, file)}\0${name}`, Number(length), form))
      .replace(/\[ext\]/gi, () => ext.slice(1)).replace(/\[name\]/gi, () => stem).replace(/\[path\]/gi, () => from && `${from}/`).replace(/\[folder\]/gi, () => path.basename(from)).replace(/\[query\]/gi, ''));
  };
  return {
    name: (name, file, text) => (isGlobal(file) ? name : typeof given === 'function' ? given(name, file, text) : given ? filled(name, file) : `_${name}_${digest(`${hashPrefix}${path.relative(root, file)}`, 5, 'base64')}`),
    exported: (name, scoped, file) => ({ all: [name, camel(name), dashes(name)], camelCase: [name, camel(name)], camelCaseOnly: [camel(name)], dashes: [name, dashes(name)], dashesOnly: [dashes(name)] })[convention] ?? (typeof convention === 'function' ? toArray(convention(name, scoped, file)) : [name]),
  };
}

/** The same of webpack and Rspack, for sheets of the types `css/module` and `css/auto`: `module.generator`. */
function generatorNames(config) {
  const all = config.module?.generator;
  const { localIdentName, exportsConvention, localIdentHashSalt } = { ...all?.css, ...all?.['css/auto'], ...all?.['css/module'] };
  const convention = typeof exportsConvention === 'string' ? exportsConvention.replace(/-(\w)/g, (_, letter) => letter.toUpperCase()) : exportsConvention;
  const pattern = typeof localIdentName === 'string' ? localIdentName.replaceAll('[uniqueName]', () => config.output?.uniqueName ?? '').replace(/\[(?:id|fullhash|modulehash)((?::\w+)*)\]/g, (_, rest) => `[hash${rest || ':hex:8'}]`) : undefined;
  // (A sheet that is one of these types without any of it is asked about too: its names are all exports.)
  const typed = (rules) => toArray(rules ?? []).some((rule) => rule && (/^css\//.test(rule.type ?? '') || typed(rule.oneOf) || typed(rule.rules)));
  if (!pattern && !convention && !typed(config.module?.rules) && config.experiments?.css !== true) return null;
  return classNamesOf({ modules: { generateScopedName: pattern ?? '[hash:base64:5]_[local]', localsConvention: convention === 'asIs' ? undefined : convention, hashPrefix: localIdentHashSalt } }, config.context ?? process.cwd(), config.context, /[\s\0]/g);
}

/** How a Vite config has JSX compiled: `esbuild: { jsx, jsxImportSource, jsxFactory, jsxFragment }`, or `oxc: { jsx: { runtime, importSource, pragma, pragmaFrag } }`. */
function jsxSettings(config) {
  const esbuild = config.esbuild || {};
  const oxc = typeof config.oxc?.jsx === 'object' ? config.oxc.jsx ?? {} : {};
  const text = (...values) => values.find((v) => typeof v === 'string' && v) ?? null;
  return {
    mode: { automatic: 'automatic', transform: 'classic', classic: 'classic' }[text(oxc.runtime, esbuild.jsx)] ?? null,
    importSource: text(oxc.importSource, esbuild.jsxImportSource),
    factory: text(oxc.pragma, esbuild.jsxFactory),
    fragment: text(oxc.pragmaFrag, esbuild.jsxFragment),
  };
}

// ---- requests from rkp ----------------------------------------------------------------

/** Vite's `build.assetsInlineLimit` for the environment that is built. */
let inlineLimit = () => 0;
/** What a Vite config says of the names in CSS modules (`classNamesOf`). */
let classNaming = null;

/** The chunks of the output, by file name: what `renderChunk` hooks get as `meta.chunks`. */
let renderedChunks = {};

const encodeCode = (code) => (typeof code === 'string' ? code : code === undefined || code === null ? '' : Buffer.from(code).toString('utf8'));


// Plugins may ask for a module (this.load) before the bundler gets to it; both see the same work.
const loadCache = fromReading('loadCache', () => new Map());
/** The text of each module as the program got it last, with a number of its own (`again`: when more builds follow). */
const sentTexts = new Map();
let sentCount = 0;
const cachedLoad = (id) => {
  if (!loadCache.has(id)) loadCache.set(id, loadModule(id));
  return loadCache.get(id);
};
const transformCache = fromReading('transformCache', () => new Map());
const cachedTransform = (code, id, moduleType) => {
  moduleType = moduleType ?? null;
  const cached = transformCache.get(id);
  if (cached && cached.code === code && cached.moduleType === moduleType) return cached.promise;
  const promise = transformModule(code, id, moduleType);
  transformCache.set(id, { code, moduleType, promise });
  return promise;
};

/** (A style sheet that is imported for itself is wanted, whatever its package says.) */
const isSheet = (id) => /\.(?:css|less|sass|scss|styl|stylus|pcss|postcss)(?:$|\?)/.test(id);
/** Vite keeps every style sheet that is imported for itself, whatever a plugin said of its side effects (Nuxt says there are none). */
const staysAsSheet = (id) => isVite && /\.(?:css|less|sass|scss|styl|stylus|pcss|postcss)(?:$|\?)/.test(id) && !/\.module\.\w+(?:$|\?)|[?&](?:inline|raw|url)\b/.test(id);

/** Whether plugins without `enforce: 'pre'` get TypeScript and JSX compiled, as in Vite (its config may say `oxc: false`). */
let compilesFirst = false;
/** The config is one of Vite's, whose own steps run between the plugins. */
let isVite = false;

/** What Rolldown calls the type of a file nobody gave one. (Its own plugins, that of React for one, take nothing else than a name.) */
const typeByName = (id) => {
  const extension = /\.(\w+)$/.exec(id.split('?')[0])?.[1].toLowerCase();
  return { jsx: 'jsx', ts: 'ts', mts: 'ts', cts: 'ts', tsx: 'tsx', json: 'json', css: 'css', txt: 'text' }[extension] ?? 'js';
};

/** What a hook returned, when its code is one of the texts that can be edited in place (`meta.magicString` of Rolldown). */
function written(result, id) {
  const text = typeof result?.generateMap === 'function' ? result : typeof result?.code?.generateMap === 'function' ? result.code : null;
  if (!text) return result;
  return { map: text.generateMap({ hires: true, source: id, includeContent: true }), ...(text === result ? {} : result), code: text.toString() };
}

async function transformModule(code, id, moduleType) {
  // Rollup knows the module (`getModuleInfo`) while its transform hooks run; @rollup/plugin-commonjs reads its `meta`.
  if (!moduleInfo.has(id)) moduleInfoFor(id, { id });
  let current = code;
  let changed = false;
  const loaded = await loadCache.get(id);
  const maps = loaded?.map && loaded.code === code ? [parseMap(loaded.map)] : [];
  let type = moduleType;
  // The compiled module is for the plugins: when none of them changes it, the bundler goes on with the source.
  let toCompile = compilesFirst && [id, id.split('?')[0]].some((name) => /\.(?:m?ts|[jt]sx)$/.test(name)) && (moduleType === null || /^[jt]sx?$/.test(moduleType));
  let source = null;
  for (const plugin of hooksOf('transform')) {
    const hook = plugin.transform;
    if (toCompile && placeOf(plugin, 'transform') >= 0 && (!hook.filter || matchesFilter(hook.filter.id, id))) {
      toCompile = false;
      const compiled = await ask('compile', { code: current, id });
      if (compiled) {
        source = { current, compiled: compiled.code, steps: maps.length };
        current = compiled.code;
        maps.push(parseMap(compiled.map));
      }
    }
    if (hook.filter && (!matchesFilter(hook.filter.id, id) || !matchesFilter(hook.filter.code, current))) continue;
    const context = createContext(plugin, id);
    context.getCombinedSourcemap = () => composeAll(maps) ?? { version: 3, sources: [id], names: [], mappings: '' };
    const meta = { ssr: environment.server, moduleType: type ?? (source ? 'js' : typeByName(id)) };
    const result = written(await callHook(plugin, 'transform', [current, id, hosted?.rolled?.metaOf ? hosted.rolled.metaOf(meta, current, id) : meta], context), id);
    if (result === null || result === undefined) continue;
    const object = typeof result === 'string' ? { code: result } : result;
    if (debug) console.error(`[host]   transform ${JSON.stringify(id.slice(-45))} => ${JSON.stringify(object.code ?? null)?.slice(0, 500)} meta=${JSON.stringify(object.meta)?.slice(0, 200)}`);
    if (object.meta) moduleInfoFor(id, { meta: { ...(moduleInfo.get(id)?.meta ?? {}), ...object.meta } });
    if (object.moduleSideEffects !== undefined) moduleInfoFor(id, { moduleSideEffects: object.moduleSideEffects });
    if (object.code === undefined || object.code === null) continue;
    current = encodeCode(object.code);
    changed = true;
    if (object.map) maps.push(parseMap(object.map));
    else maps.push(null);
    if (object.moduleType) type = object.moduleType;
  }
  if (source) {
    if (current === source.compiled) {
      current = source.current;
      maps.length = source.steps;
    } else {
      changed = true;
      type = type === moduleType ? 'js' : type;
    }
  }
  // (Each output has names of its own: see `transform` below.)
  const withUrls = memory ? current : await replaceFileUrls(current, id);
  if (withUrls !== current) {
    current = withUrls;
    changed = true;
    maps.push(null);
  }
  if (!changed) return null;
  const map = composeAll(maps);
  return { code: current, map: map ? JSON.stringify(map) : undefined, moduleType: type };
}

let lastBundle = {};

/**
 * `treeshake.moduleSideEffects`: whether a module that nobody uses anything of has to stay. `true` or `false` for all, `'no-external'`, a list of the
 * modules that have to, a function, or the rules of Rolldown. Nothing when it does not say.
 */
function shakingRule() {
  const build = environment.options?.build ?? {};
  const given = (build.rolldownOptions ?? build.rollupOptions ?? {}).treeshake ?? shaking;
  const rule = given === 'smallest' ? false : given?.moduleSideEffects;
  return rule === true ? undefined : rule;
}
function sideEffectsOf(id, external) {
  const rule = shakingRule();
  if (rule === undefined) return undefined;
  if (rule === false) return false;
  if (rule === 'no-external') return !external;
  if (typeof rule === 'function') return rule(id, external) ?? undefined;
  if (!Array.isArray(rule)) return undefined;
  if (rule.every((one) => typeof one === 'string')) return rule.includes(id);
  const found = rule.find((one) => (one.test === undefined || one.test.test(id)) && (one.external === undefined || one.external === external));
  return found?.sideEffects;
}
let shaking;
/** The modules that no other plugin has an answer for. */
const shakingPlugin = {
  name: 'rathkit:tree-shaking',
  resolveId: {
    order: 'post',
    async handler(source, importer, options) {
      const found = importer ? await this.resolve(source, importer, { ...options, skipSelf: true }) : null;
      const moduleSideEffects = found ? sideEffectsOf(found.id, !!found.external) : undefined;
      return moduleSideEffects === undefined ? null : { ...found, moduleSideEffects };
    },
  },
};

const handlers = {
  init,

  /** One module is read: `moduleParsed` runs now, with what it imports (the importers are known when the graph is). */
  async moduleParsed({ id, importedIds, dynamicallyImportedIds, esm, sideEffects, isEntry, exports, hasDefaultExport }) {
    const resolution = (one) => ({ id: one, external: false, moduleSideEffects: true, meta: moduleInfo.get(one)?.meta ?? {}, syntheticNamedExports: false, attributes: {}, resolvedBy: 'rathkit' });
    const t = transformCache.get(id);
    const code = (t && (await t.promise)?.code) ?? (await loadCache.get(id))?.code ?? null;
    moduleInfoFor(id, { id, code: typeof code === 'string' ? code : null, importedIds, dynamicallyImportedIds, importedIdResolutions: importedIds.map(resolution), dynamicallyImportedIdResolutions: dynamicallyImportedIds.map(resolution), moduleSideEffects: sideEffects, isEntry: !!isEntry || (moduleInfo.get(id)?.isEntry ?? false), exports, exportedBindings: { '.': exports }, hasDefaultExport: esm ? hasDefaultExport : null, isIncluded: true });
    parsedEarly.add(id);
    if (memory?.isRead) return null;
    for (const plugin of hooksOf('moduleParsed')) await callHook(plugin, 'moduleParsed', [moduleInfo.get(id)]);
    return null;
  },

  async buildStart() {
    if (memory?.isRead) return null;
    parsedEarly.clear();
    // A new build forgets what the last one's own hooks emitted; what its modules emitted stays with their cached results.
    for (const [reference, file] of emitted) if (file.owner === 'build' || file.owner === 'generate') emitted.delete(reference);
    for (let i = emittedChunks.length - 1; i >= 0; i--) if (emittedChunks[i].owner === 'build') emittedChunks.splice(i, 1);
    for (const plugin of hooksOf('buildStart')) await callHook(plugin, 'buildStart', [{ input: optionsInput === undefined ? cli.entries ?? [] : typeof optionsInput === 'string' ? [optionsInput] : optionsInput, plugins }]);
    return null;
  },

  async buildEnd({ error }) {
    if (memory?.isRead) return null;
    for (const plugin of hooksOf('buildEnd')) await callHook(plugin, 'buildEnd', error ? [new Error(error)] : []);
    return null;
  },

  /** Chunks plugins asked for, with the module each starts from resolved. */
  async emittedChunks() {
    const list = [];
    for (const chunk of emittedChunks) {
      if (!chunk.resolved) {
        const found = await resolveId(chunk.id, chunk.importer, { isEntry: true, kind: 'import-statement' }, null);
        if (!found) throw new Error(`Could not resolve entry module "${chunk.id}".`);
        if (found.external) {
          log('warn', `the chunk for "${chunk.id}" was left out: the module is external`);
          chunk.resolved = { id: null };
          continue;
        }
        chunk.resolved = { id: found.id };
        moduleInfoFor(found.id, { isEntry: true });
      }
      if (chunk.resolved.id) list.push({ reference: chunk.reference, id: chunk.resolved.id, fileName: chunk.fileName });
    }
    return list;
  },

  /** The shape of the finished graph: who imports whom. `moduleParsed` runs for every module. */
  async moduleGraph({ modules }) {
    if (cli.serve) moduleGraph.replace(modules);
    const known = new Set(modules.map((m) => m.id));
    const externals = new Set();
    for (const m of modules) for (const id of [...m.importedIds, ...m.dynamicallyImportedIds]) if (!known.has(id)) externals.add(id);
    const resolution = (id) => ({ id, external: externals.has(id), moduleSideEffects: true, meta: moduleInfo.get(id)?.meta ?? {}, syntheticNamedExports: false, attributes: {}, resolvedBy: 'rathkit' });
    for (const m of modules) {
      const t = transformCache.get(m.id);
      const code = (t && (await t.promise)?.code) ?? (await loadCache.get(m.id))?.code ?? null;
      moduleInfoFor(m.id, {
        id: m.id,
        code: typeof code === 'string' ? code : null,
        isEntry: m.isEntry || (moduleInfo.get(m.id)?.isEntry ?? false),
        importedIds: m.importedIds,
        dynamicallyImportedIds: m.dynamicallyImportedIds,
        importedIdResolutions: m.importedIds.map(resolution),
        dynamicallyImportedIdResolutions: m.dynamicallyImportedIds.map(resolution),
        importers: m.importers,
        dynamicImporters: m.dynamicImporters,
        exports: m.exports,
        exportedBindings: { '.': m.exports },
        hasDefaultExport: m.esm ? m.hasDefaultExport : null,
        moduleSideEffects: m.sideEffects,
        isIncluded: true,
      });
    }
    for (const id of externals) moduleInfoFor(id, { id, isExternal: true, isEntry: false, importers: modules.filter((m) => m.importedIds.includes(id)).map((m) => m.id), dynamicImporters: modules.filter((m) => m.dynamicallyImportedIds.includes(id)).map((m) => m.id), hasDefaultExport: null });
    if (wp.active) await wpModules(modules);
    if (!memory?.isRead) for (const m of modules) if (!parsedEarly.has(m.id)) for (const plugin of hooksOf('moduleParsed')) await callHook(plugin, 'moduleParsed', [moduleInfo.get(m.id)]);
    return null;
  },

  /** The chunk groups (`output.codeSplitting`, or the cache groups of `optimization.splitChunks`) each module matches, all the tests run in this one call. */
  async splitGroups({ paths }) {
    return codeGroups.length > 0 ? matchCodeGroups(paths) : { matches: matchSplitGroups(paths) };
  },

  async watchFiles() {
    return [...watchFiles, ...(wp.active ? [...wp.compilation.fileDependencies] : [])];
  },

  async watchMode({ on }) {
    watchMode = !!on;
    return null;
  },

  /** Changed files: what was cached about them (and about the modules that watch them) is dropped. */
  async watchChange({ changes }) {
    for (const { id, event } of changes) {
      const affected = new Set([id, ...(watchDeps.get(id) ?? [])]);
      for (const one of affected) {
        loadCache.delete(one);
        transformCache.delete(one);
        for (const [reference, file] of emitted) if (file.owner === one) emitted.delete(reference);
        for (let i = emittedChunks.length - 1; i >= 0; i--) if (emittedChunks[i].owner === one) emittedChunks.splice(i, 1);
        moduleInfo.delete(one);
      }
      for (const plugin of hooksOf('watchChange')) await callHook(plugin, 'watchChange', [id, { event }]);
    }
    return null;
  },

  /** Every plugin is asked about every module again, as esbuild does for each build: they know what changed. */
  forget() {
    for (const kept of [loadCache, transformCache, emitted, moduleInfo]) kept.clear();
    emittedChunks.length = 0;
    return null;
  },

  async closeWatcher() {
    for (const plugin of hooksOf('closeWatcher')) await callHook(plugin, 'closeWatcher', []);
    return null;
  },

  async resolveId({ source, importer, isEntry, kind, attributes, onlyPlugins }) {
    const answer = () => resolveId(source, importer ?? undefined, { isEntry: !!isEntry, kind: kind ?? 'import-statement', attributes: attributes ?? {}, custom: {}, onlyPlugins: !!onlyPlugins }, null);
    const key = memory && JSON.stringify([source, importer ?? null, !!isEntry, kind ?? null, attributes ?? null, !!onlyPlugins]);
    if (memory && !resolveCache.has(key)) resolveCache.set(key, answer());
    const result = await (memory ? resolveCache.get(key) : answer());
    // `false`: no hook will ever be asked about this name, so the program need not ask for it again.
    if (!result) return hooksOf('resolveDynamicImport').length || hooksOf('resolveId').some((plugin) => mayResolve(plugin, source)) ? null : false;
    if (isEntry) moduleInfoFor(result.id, { isEntry: true });
    // A result from the bundler's own resolution has no plugin behind it.
    // `output.paths`: what the output imports in place of a module that stays outside.
    const { paths } = patterns;
    const written = result.external && !isEntry ? (typeof paths === 'function' ? paths(result.id) : paths?.[result.id]) : undefined;
    return { id: written ?? result.id, external: !!result.external, byPlugin: result.resolvedBy !== 'rathkit', sideEffects: isSheet(result.id) ? undefined : result.moduleSideEffects ?? (isEntry ? undefined : sideEffectsOf(result.id, !!result.external)) };
  },

  /** A package of a server build: `external` or `bundle` when the config names it, `linked` when linked packages stay outside too. */
  async serverPackage({ name }) {
    const { external, noExternal } = environment.options.resolve ?? {};
    const parts = name.split('/');
    const own = name.startsWith('@') ? parts.slice(0, 2).join('/') : parts[0];
    if (external !== true && toArray(external ?? []).some((e) => e === name || e === own)) return 'external';
    if (noExternal === true) return 'bundle';
    const named = (pattern) => (pattern instanceof RegExp ? ((pattern.lastIndex = 0), pattern.test(own)) : typeof pattern === 'string' && globOf(pattern).test(own));
    if (toArray(noExternal || []).some(named)) return 'bundle';
    return external === true ? 'linked' : null;
  },

  async load({ id, again, known }) {
    const result = await cachedLoad(id);
    if (!result) return null;
    const info = moduleInfo.get(id);
    const code = result.bytes === undefined ? await replaceFileUrls(encodeCode(result.code), id) : undefined;
    // A text the program has from the last build is not sent again.
    let sent = again && code !== undefined ? sentTexts.get(id) : undefined;
    const same = sent !== undefined && sent.number === known && sent.code === code;
    if (again && code !== undefined && !same) sentTexts.set(id, (sent = { number: ++sentCount, code }));
    return {
      code: same ? undefined : code,
      same: same || undefined,
      number: sent?.number,
      bytes: result.bytes,
      map: result.map ? JSON.stringify(parseMap(result.map)) : undefined,
      moduleType: result.moduleType,
      resolveDir: outward(result.resolveDir),
      jsFace: result.jsFace,
      sideEffects: info?.moduleSideEffects === false && !staysAsSheet(id) ? false : undefined,
    };
  },

  async transform({ code, id, moduleType }) {
    const result = await cachedTransform(code, id, moduleType);
    if (!memory) return result;
    const withUrls = await replaceFileUrls(result?.code ?? code, id);
    return withUrls === (result?.code ?? code) ? result : { moduleType, ...result, code: withUrls };
  },

  /** What the names of a CSS module are in the page, and in scripts: `[local, name, [as exported]]` of each. */
  async classNames({ file, code, names, values }) {
    const all = (name, scoped) => [name, scoped, [...new Set(classNaming.exported(name, scoped, file))]];
    return [...names.map((name) => all(name, String(classNaming.name(name, file, code)))), ...values.map((name) => all(name, name))];
  },

  /** What the config's `build.assetsInlineLimit` function says of a file: a data URL (`true`), a file of its own (`false`), or as its size has it. */
  async inlineAsset({ file }) {
    const answer = await inlineLimit()(file, fs.readFileSync(file));
    return answer === undefined || answer === null ? null : !!answer;
  },

  /**
   * How a script and a style sheet write the address of a copied file (Vite's `base` and `experimental.renderBuiltUrl`): `{ url }` as it is, `{ runtime }`
   * an expression, or nothing for an address from the folder of the file it is written in.
   */
  async assetUrl({ name }) {
    const { base = '/', experimental } = settings;
    const answer = async (hostType) => {
      let relative = base === '' || base === './';
      const given = await experimental?.renderBuiltUrl?.(name, { type: 'asset', hostId: '', hostType, ssr: environment.server });
      if (given && typeof given === 'object') {
        if (given.runtime && hostType === 'js') return { runtime: given.runtime };
        if (typeof given.relative === 'boolean') relative = given.relative;
      } else if (given) return { url: given };
      if (relative && !(environment.server && hostType === 'js')) return {};
      return { url: `${base.replace(/\/$/, '')}/${name}`.replace(/^(?!\.|\/|[a-z][a-z0-9+.-]*:)/i, '/') };
    };
    return { js: await answer('js'), css: await answer('css') };
  },

  /** The pattern a function of the config gives a file: `kind` is `entry`, `chunk` or `asset`. */
  async fileName({ kind, file }) {
    const given = patterns[kind];
    if (typeof given !== 'function') return null;
    const name = await given(kind === 'asset' ? { type: 'asset', name: file.name, names: [file.name], originalFileName: file.original ?? null, originalFileNames: file.original ? [file.original] : [], source: '' } : file);
    if (typeof name !== 'string') throw new Error(`${kind}FileNames gave no name for "${file.name}"`);
    return name.replaceAll('[format]', rollupFormat(outputGiven));
  },

  /** The modules are read and put together, and the files are about to be made. */
  async renderStart({ options }) {
    for (const plugin of hooksOf('renderStart')) await callHook(plugin, 'renderStart', [outputFor(options), { input: optionsInput === undefined ? cli.entries ?? [] : optionsInput, plugins }]);
    return null;
  },

  async renderedChunks({ chunks }) {
    renderedChunks = Object.fromEntries(chunks.map((chunk) => [chunk.fileName, chunk]));
    return null;
  },

  async renderChunk({ code, chunk, options, map }) {
    let current = code;
    let combined = parseMap(map);
    let changed = false;
    for (const plugin of hooksOf('renderChunk')) {
      const meta = { chunks: renderedChunks };
      const result = written(await callHook(plugin, 'renderChunk', [current, renderedChunks[chunk.fileName] ?? chunk, outputFor(options), hosted?.rolled?.metaOf ? hosted.rolled.metaOf(meta, current, chunk.fileName) : meta]), chunk.fileName);
      if (result === null || result === undefined) continue;
      const object = typeof result === 'string' ? { code: result } : result;
      current = encodeCode(object.code);
      changed = true;
      if (object.map) combined = composeMaps(object.map, combined);
      else if (object.map === null) combined = null;
      else combined = null;
    }
    if (!changed) return null;
    return { code: current, map: combined ? JSON.stringify(combined) : undefined, mapDropped: !combined && !!map };
  },

  async generateBundle({ files, options }) {
    const bundle = {};
    for (const f of files) {
      bundle[f.fileName] =
        f.type === 'chunk'
          ? { importedBindings: {}, referencedFiles: [], implicitlyLoadedBefore: [], modules: {}, moduleIds: [], isDynamicEntry: false, isImplicitEntry: false, facadeModuleId: null, exports: [], imports: [], dynamicImports: [], ...(f.chunk ?? {}), type: 'chunk', fileName: f.fileName, name: f.chunk?.name ?? f.name, code: f.code, map: f.map ? parseMap(f.map) : null, isEntry: !!f.isEntry, preliminaryFileName: f.fileName, sourcemapFileName: f.map ? `${f.fileName}.map` : null }
          : { type: 'asset', fileName: f.fileName, name: f.name, names: f.name ? [f.name] : [], originalFileName: f.originalFileName ?? null, originalFileNames: f.originalFileName ? [f.originalFileName] : [], source: f.encoding === 'base64' ? Buffer.from(f.source, 'base64') : f.source, needsCodeReference: false };
    }
    // (Vite's plugins read these as sets.)
    for (const item of Object.values(bundle)) if (item.type === 'chunk') item.viteMetadata = { importedCss: new Set(item.viteMetadata?.importedCss), importedAssets: new Set(item.viteMetadata?.importedAssets) };
    const before = new Map(Object.entries(bundle).map(([k, v]) => [k, v.type === 'chunk' ? v.code : v.source]));
    // Files that plugins gave while the modules were read are in the bundle already, as in Rollup: a hook may change them, or take them out.
    const given = new Set();
    for (const file of emitted.values()) {
      if (file.source === undefined || file.fileName in bundle) continue;
      given.add(file.fileName);
      bundle[file.fileName] = { type: 'asset', fileName: file.fileName, name: file.name, names: file.name ? [file.name] : [], originalFileName: null, originalFileNames: [], source: file.source, needsCodeReference: false };
    }
    for (const plugin of hooksOf('generateBundle')) {
      const context = createContext(plugin);
      context.emitFile = (file) => {
        if (file.type === 'chunk') return createContext(plugin, 'generate').emitFile(file);
        const source = file.source ?? '';
        const fileName = file.fileName ?? fileNameOf(file.name ?? 'asset', source, cli.assetFileNames);
        bundle[fileName] = { type: 'asset', fileName, name: file.name, names: file.name ? [file.name] : [], originalFileName: null, originalFileNames: [], source, needsCodeReference: false };
        // The answer is a reference, as in Rollup: `getFileName` turns it into the name.
        const reference = `ref${emitted.size + 1}`;
        emitted.set(reference, { fileName, source, name: file.name, owner: 'generate', explicit: true });
        return reference;
      };
      await callHook(plugin, 'generateBundle', [outputFor(options), bundle, !hosted?.unwritten], context);
    }
    lastBundle = bundle;
    // Files plugins emitted earlier (this.emitFile) join the output.
    for (const file of emitted.values()) {
      if (file.source !== undefined && !(file.fileName in bundle) && !before.has(file.fileName) && !given.has(file.fileName)) bundle[file.fileName] = { type: 'asset', fileName: file.fileName, name: file.name, source: file.source };
    }
    const result = [];
    for (const [fileName, item] of Object.entries(bundle)) {
      if (item.type === 'chunk') {
        if (!before.has(fileName) || before.get(fileName) !== item.code || item.map !== undefined) result.push({ fileName, type: 'chunk', code: item.code, changed: before.get(fileName) !== item.code, map: item.map ? JSON.stringify(parseMap(item.map)) : undefined });
      } else {
        const source = item.source;
        const same = before.has(fileName) && String(before.get(fileName)) === String(source);
        if (!same) {
          const binary = typeof source !== 'string';
          result.push({ fileName, type: 'asset', source: binary ? Buffer.from(source).toString('base64') : source, encoding: binary ? 'base64' : 'utf8', changed: true });
        }
      }
    }
    return { files: result, deleted: files.map((f) => f.fileName).filter((n) => !(n in bundle)) };
  },

  /** The files plugins emitted that are not among `names`: all there is to ask when no plugin looks at the finished files. */
  emittedFiles({ names }) {
    const there = new Set(names);
    const files = [];
    for (const { fileName, name, source } of emitted.values()) {
      if (source === undefined || there.has(fileName)) continue;
      there.add(fileName);
      const binary = typeof source !== 'string';
      files.push({ fileName, name, type: 'asset', source: binary ? Buffer.from(source).toString('base64') : source, encoding: binary ? 'base64' : 'utf8' });
    }
    return { files, deleted: [] };
  },

  async writeBundle({ options, names }) {
    // The files as the last generateBundle left them; names from before that (a plugin renamed them) are skipped.
    const bundle = Object.fromEntries(names.map((n) => [n, lastBundle[n] ?? { type: 'chunk', fileName: n, code: '' }]));
    for (const plugin of hooksOf('writeBundle')) if (!hosted?.unwritten || plugin === hosted.collector) await callHook(plugin, 'writeBundle', [outputFor(options), bundle]);
    return null;
  },

  async closeBundle() {
    for (const plugin of hooksOf('closeBundle')) await callHook(plugin, 'closeBundle', []);
    return null;
  },

  buildApp,

  async shutdown() {
    setImmediate(() => (hosted ? hosted.socket.end() : process.exit(0)));
    return null;
  },
};

const composeAll = (maps) => {
  // maps[i] is the map plugin i made, from its output back to its input; the first one is closest to the source.
  let combined = null;
  for (const map of maps) {
    if (map === null) {
      combined = null; // that step gave no map: nothing before it can be traced
      continue;
    }
    combined = combined ? composeMaps(map, combined) : map;
  }
  return combined;
};

const rl = readline.createInterface({ input: hosted ? hosted.socket : guest ? Readable.from([]) : process.stdin, crlfDelay: Infinity });
// (On Windows the end of the program that built is a reset connection, which `readline` gives as an error of its own.)
if (hosted) rl.on('error', () => {});
// Whoever connects says the word that the build was given.
let trusted = !hosted;
rl.on('line', (line) => {
  if (!trusted) {
    trusted = line === hosted.token;
    if (trusted) send({ ready: true });
    else hosted.socket.destroy();
    return;
  }
  if (!line) return;
  let message;
  try {
    message = JSON.parse(line);
  } catch {
    return;
  }
  if ('method' in message) {
    const handler = handlers[message.method];
    Promise.resolve()
      .then(() => {
        if (!handler) throw new Error(`unknown request ${message.method}`);
        if (message.method === 'init') return handler(message.params);
        const params = inward(message.params ?? {});
        // (What an import or an entry says stays as it is written.)
        return handler(message.method === 'resolveId' ? { ...params, source: message.params.source } : params);
      })
      .then((result) => send({ id: message.id, result: (ANSWERS_WITH_PATHS.includes(message.method) ? outward(result) : result) ?? null }))
      .catch((error) => send({ id: message.id, error: { message: error?.message ?? String(error), stack: error?.stack, plugin: error?.plugin, hook: error?.hook, id: error?.id, loc: error?.loc } }));
  } else {
    const slot = waiting.get(message.id);
    if (!slot) return;
    waiting.delete(message.id);
    if (message.error) slot.reject(new Error(message.error.message ?? message.error));
    else slot.resolve(inward(message.result));
  }
});
if (!hosted && !guest) {
  rl.on('close', () => process.exit(0));
  process.on('unhandledRejection', (error) => log('error', `unhandled rejection in a plugin: ${error?.message ?? error}`));
  send({ ready: true });
}
