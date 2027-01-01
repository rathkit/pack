// The functions of Rollup and Rolldown, answered by Pack: for `rkp('rollup', options)` and `rkp('rolldown', options)` of the npm package. The plugins
// stay the objects they are, in this process, and Pack asks for their hooks over a line of its own (see host.mjs).
import { spawn } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import { createRequire } from 'node:module';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';

const host = new URL('./host.mjs', import.meta.url).href;
const VERSIONS = { rollup: '4.68.4', rolldown: '1.2.19' };
let count = 0;

const flat = async (given) => {
  const list = [];
  for (const one of [await given].flat(Infinity)) {
    const plugin = await one;
    if (Array.isArray(plugin)) list.push(...(await flat(plugin)));
    else if (plugin) list.push(plugin);
  }
  return list;
};
const handlerOf = (hook) => (typeof hook === 'function' ? hook : hook?.handler);
const inOrder = (list, name) => {
  const place = ({ [name]: hook }) => ({ pre: 0, post: 2 })[hook?.order] ?? 1;
  return list.filter((plugin) => handlerOf(plugin[name])).sort((a, b) => place(a) - place(b));
};
const failure = (tool, message, more = {}) => Object.assign(new Error(message), tool === 'rollup' ? { name: 'RollupError' } : {}, more);

/** Hooks that are called here, or not at all: the host is not to call them for each output. */
const without = (plugin, names) => Object.create(plugin, Object.fromEntries(names.map((name) => [name, { value: undefined, enumerable: true }])));

/** The hooks that run while modules are read: those of a plugin of one output never do. */
const OF_READING = ['buildStart', 'resolveId', 'resolveDynamicImport', 'load', 'transform', 'moduleParsed', 'buildEnd'];
const CALLED_HERE = ['options', 'outputOptions', 'closeBundle'];

/** What the lines of the program say went wrong, as the tool throws it. */
const shownPath = (cwd, file) => path.relative(cwd, file).split(path.sep).join('/');
const WORDS = [
  [/^Entry point: Cannot find '(.+?)' from/, 'UNRESOLVED_ENTRY', ([, name]) => `Could not resolve entry module "${name.replace(/^\.\//, '')}".`],
  [/^Cannot find '(.+?)' from/, 'UNRESOLVED_IMPORT', ([, name], cwd, file) => `Could not resolve "${name}" from "${shownPath(cwd, file)}"`],
  [/^No matching export in '(.+?)' for import '(.+?)'/, 'MISSING_EXPORT', ([, from, name], cwd, file) => `"${name}" is not exported by "${from.startsWith('.') ? shownPath(cwd, path.resolve(path.dirname(file), from)) : from}", imported by "${shownPath(cwd, file)}".`],
];
function errorOf(tool, cwd, said) {
  const errors = [...said.matchAll(/^(?:(.+?):(\d+):(\d+): )?error: (.*)$/gm)].map(([, id, line, column, text]) => {
    const file = id && path.resolve(cwd, id);
    const at = file ? { id: file, loc: { file, line: Number(line), column: Number(column) - 1 } } : {};
    for (const [pattern, code, message] of WORDS) {
      const match = pattern.exec(text);
      if (match && (file || code === 'UNRESOLVED_ENTRY')) return { code, message: message(match, cwd, file), ...at };
    }
    return { code: file ? 'PARSE_ERROR' : 'BUILD_FAILED', message: text, ...at };
  });
  if (tool === 'rolldown') return Object.assign(new Error(`Build failed with ${errors.length} error${errors.length === 1 ? '' : 's'}:\n\n${said.trim()}`), { errors });
  const [first] = errors;
  if (!first) return failure(tool, said.trim() || 'the build failed', { code: 'BUILD_FAILED' });
  const { message, ...more } = first;
  if (more.code === 'UNRESOLVED_IMPORT') delete more.loc;
  return failure(tool, more.loc ? `${shownPath(cwd, first.id)} (${first.loc.line}:${first.loc.column}): ${message}` : message, more);
}

/** What the input options ask for, as both tools are given them: with the defaults of the tool. */
async function normal(tool, given, isWatching = false) {
  const warn = (warning) => {
    const log = typeof warning === 'string' ? { message: warning } : warning;
    const last = (one) => {
      if (input.logLevel === 'silent') return;
      console.warn(one.message ?? one);
    };
    if (input.onLog) return input.onLog('warn', log, (level, one) => { if (level === 'error') throw failure(tool, one.message ?? one, one); last(one); });
    if (input.onwarn) return input.onwarn(log, (one) => last(typeof one === 'function' ? one() : one));
    last(log);
  };
  let input = { ...given };
  let plugins = await flat(input.plugins);
  const meta = { rollupVersion: VERSIONS.rollup, ...(tool === 'rolldown' ? { rolldownVersion: VERSIONS.rolldown } : {}), watchMode: isWatching };
  const context = (plugin) => ({ meta, warn: (one) => warn(typeof one === 'string' ? { code: 'PLUGIN_WARNING', plugin: plugin.name, message: `[plugin ${plugin.name}] ${one}` } : one), info() {}, debug() {}, error: (one) => { throw typeof one === 'string' ? failure(tool, one, { code: 'PLUGIN_ERROR', plugin: plugin.name }) : Object.assign(one instanceof Error ? one : failure(tool, one.message), one); } });
  for (const plugin of inOrder(plugins, 'options')) {
    const returned = await handlerOf(plugin.options).call(context(plugin), input);
    if (returned) {
      input = { ...returned };
      plugins = await flat(input.plugins);
    }
  }
  plugins.forEach((plugin, at) => { plugin.name ??= `at position ${at + 1}`; });
  return { tool, input, plugins, context, warn, isWatching, cwd: path.resolve(input.cwd ?? '.') };
}

/** The command line for one output. */
function argsOf({ tool, input }, output, outdir) {
  const args = ['bundle', '--config', 'rathkit:plugins', '--environment', 'client', '--outdir', outdir, '--no-env-files', '--legal-comments=eof'];
  const list = (flag, values) => { for (const value of [values ?? []].flat()) args.push(flag, String(value)); };
  const one = output.codeSplitting === false || output.inlineDynamicImports === true || ['iife', 'umd', 'amd'].includes(output.format);
  if (output.preserveModules) args.push('--preserve-modules', ...(output.preserveModulesRoot ? ['--preserve-modules-root', output.preserveModulesRoot] : []));
  else if (!one) args.push('--splitting');
  if (output.sourcemap) args.push({ inline: '--sourcemap=inline', hidden: '--sourcemap=external' }[output.sourcemap] ?? '--sourcemap');
  if (output.sourcemapExcludeSources) args.push('--no-sources-content');
  if (input.treeshake === false) args.push('--no-treeshake');
  if (input.preserveSymlinks ?? input.resolve?.symlinks === false) args.push('--preserve-symlinks');
  if (output.compact) args.push('--minify-whitespace');
  // What the default import of an external is. Rollup takes the whole module when nothing is said, Rolldown looks for `__esModule`.
  const interop = typeof output.interop === 'function' ? undefined : output.interop;
  if (tool === 'rollup' || interop) args.push('--interop', { auto: 'compat', compat: 'compat', esModule: 'compat' }[interop] ?? 'default');
  if (tool === 'rollup') return [...args, '--no-tsconfig'];
  const { transform = {}, resolve = {}, platform = output.format === 'cjs' ? 'node' : 'browser' } = input;
  const { minify } = output;
  if (minify === true) args.push('--minify');
  else if (minify && typeof minify === 'object') for (const [key, flag] of [['compress', 'syntax'], ['mangle', 'identifiers'], ['codegen', 'whitespace']]) if (minify[key] !== false) args.push(`--minify-${flag}`);
  if (output.keepNames) args.push('--keep-names');
  if (output.legalComments === 'none') args[args.indexOf('--legal-comments=eof')] = '--legal-comments=none';
  if (transform.target && transform.target !== 'esnext') args.push('--target', [transform.target].flat().join(','));
  if (input.tsconfig === false) args.push('--no-tsconfig');
  else if (typeof input.tsconfig === 'string') args.push('--tsconfig', input.tsconfig);
  list('--condition', resolve.conditionNames?.filter((name) => !['import', 'require', 'default'].includes(name)) ?? (platform === 'browser' ? 'browser' : platform === 'node' ? 'node' : []));
  const fields = resolve.mainFields ?? (platform === 'browser' ? ['browser', 'module', 'main'] : platform === 'node' ? ['main', 'module'] : []);
  list('--main-field', fields);
  if (resolve.extensions) args.push('--resolve-extensions', resolve.extensions.join(','));
  for (const [extension, type] of Object.entries(input.moduleTypes ?? {})) args.push('--loader', `${extension}=${{ asset: 'file', binary: 'binary' }[type] ?? type}`);
  return args;
}

/** Options that change what is written and that have no counterpart here. */
const LEFT_OUT = { input: ['moduleContext', 'context', 'shimMissingExports', 'inject'], output: ['outputPlugins', 'noConflict', 'extend', 'sanitizeFileName', 'sourcemapPathTransform', 'sourcemapIgnoreList', 'sourcemapBaseUrl', 'dynamicImportInCjs', 'virtualDirname'] };

const LEFT_OUT_INSIDE = [['input', 'experimental', 'chunkImportMap'], ['input', 'transform', 'plugins']];

/**
 * `meta.magicString` and `meta.ast` of Rolldown's hooks: both are made by the project's own Rolldown, when a plugin asks for them.
 */
function metaFor(cwd, input) {
  const entries = [typeof input === 'string' ? input : Object.values(input ?? {})].flat().filter((entry) => typeof entry === 'string');
  const part = (name, id) => {
    for (const from of [cwd, ...[id.split('?')[0].replaceAll('\0', ''), ...entries].map((file) => path.dirname(path.resolve(cwd, file))), process.argv[1] ?? cwd]) {
      try { return createRequire(path.join(from, 'x.js'))(name); } catch { /* (It is not installed there.) */ }
    }
    return {};
  };
  const once = (make) => { let made; let isMade = false; return () => { if (!isMade) made = make(); isMade = true; return made; }; };
  return ({ ssr: _, ...meta }, code, id) => Object.defineProperties(meta, {
    magicString: { get: once(() => { const { RolldownMagicString: Text } = part('rolldown', id); return Text && new Text(code, { filename: id }); }) },
    ast: { get: once(() => part('rolldown/parseAst', id).parseAst?.(code, { lang: /^[jt]sx?$/.test(meta.moduleType) ? meta.moduleType : 'js' })) },
  });
}

/** One output: Pack builds it, asking the plugins here. `isWritten`: into the folder that the options name. */
async function render(bundle, given, isWritten) {
  const { tool, input, warn, cwd } = bundle;
  const own = await flat(given.plugins);
  let output = { format: 'es', ...given };
  for (const plugin of inOrder([...bundle.plugins, ...own], 'outputOptions')) output = (await handlerOf(plugin.outputOptions).call(bundle.context(plugin), output)) ?? output;
  output.format = { esm: 'es', module: 'es', commonjs: 'cjs' }[output.format] ?? output.format;
  if (output.format === 'system' || output.format === 'systemjs') throw failure(tool, "rkp: output.format 'system' is not supported (es, cjs, iife, umd and amd are)", { code: 'INVALID_OPTION' });
  for (const [where, from] of [['input', input], ['output', output]]) for (const name of LEFT_OUT[where]) if (from[name] !== undefined) warn({ code: 'UNSUPPORTED_OPTION', message: `rkp: the option "${where === 'output' ? 'output.' : ''}${name}" has no effect with Pack` });
  if (typeof output.interop === 'function') warn({ code: 'UNSUPPORTED_OPTION', message: 'rkp: "output.interop" as a function has no effect with Pack' });
  for (const [where, group, name] of LEFT_OUT_INSIDE) if ((where === 'input' ? input : output)[group]?.[name] !== undefined) warn({ code: 'UNSUPPORTED_OPTION', message: `rkp: the option "${group}.${name}" has no effect with Pack` });
  for (const { name } of bundle.plugins.filter((plugin) => /^builtin:/.test(plugin.name) && !Object.values(plugin).some((value) => typeof value === 'function'))) warn({ code: 'UNSUPPORTED_PLUGIN', message: `rkp: the plugin "${name}" is a part of Rolldown, and has no effect with Pack` });
  if (isWritten && !output.file && !output.dir) {
    if (tool === 'rollup') throw failure(tool, 'You must specify "output.file" or "output.dir" for the build.', { code: 'MISSING_OPTION' });
    output.dir = 'dist';
  }
  if (output.file && output.dir) throw failure(tool, 'Invalid value for option "output.dir" - you must set either "output.file" for a single-file builds or "output.dir" when generating multiple chunks.', { code: 'INVALID_OPTION' });
  if (output.manualChunks && typeof output.manualChunks === 'object') {
    // (A list of modules for each name: files, or packages. The id of a module has the real name of its folder, which a link or a short name of Windows is not.)
    const real = (file) => { try { return path.join(fs.realpathSync.native(path.dirname(file)), path.basename(file)); } catch { return file; } };
    const named = Object.entries(output.manualChunks).flatMap(([name, list]) => list.map((one) => [name, real(path.resolve(cwd, one)), `/node_modules/${one}/`]));
    output = { ...output, manualChunks: (id) => named.find(([, file, folder]) => id === file || id.replace(/\.\w+$/, '') === file || id.split(path.sep).join('/').includes(folder))?.[0] };
  }
  const dir = path.resolve(cwd, output.file ? path.dirname(output.file) : output.dir ?? '.');
  const names = { entryFileNames: output.file ? path.basename(output.file) : '[name].js', chunkFileNames: '[name]-[hash].js', assetFileNames: 'assets/[name]-[hash][extname]' };
  // (The command of Rollup gives every option, most of them undefined.)
  const shown = { ...names, ...Object.fromEntries(Object.entries(output).filter(([, value]) => value !== undefined)), ...(output.file ? { entryFileNames: names.entryFileNames } : {}) };

  const list = [...bundle.list, ...own.map((plugin) => without(plugin, [...OF_READING, ...CALLED_HERE]))].map((plugin) => (isWritten ? plugin : without(plugin, ['writeBundle'])));
  if (tool === 'rolldown') bundle.memory = {};
  const { files, place } = await run(bundle, { output: shown, list, dir, isWritten });
  fs.rmSync(place, { recursive: true, force: true });
  if (output.file && files.filter((file) => file.type === 'chunk').length > 1) throw failure(tool, 'Invalid value for option "output.file" - when building multiple chunks, the "output.dir" option must be used, not "output.file". To inline dynamic imports, set the "inlineDynamicImports" option.', { code: 'INVALID_OPTION' });
  // (A map that is in the file is on the chunk as well.)
  if (output.sourcemap === 'inline') for (const file of files) {
    const at = file.type === 'chunk' && !file.map ? file.code.lastIndexOf('//# sourceMappingURL=data:') : -1;
    if (at < 0) continue;
    const text = Buffer.from(file.code.slice(file.code.indexOf('base64,', at) + 7).trim(), 'base64').toString();
    file.map = Object.assign(JSON.parse(text), { toString: () => text, toUrl: () => file.code.slice(at + 21).trim() });
  }
  // (Entries first, then the files that are loaded later, and what is no script last.)
  const rank = (file) => (file.type !== 'chunk' ? 2 : file.isEntry ? 0 : 1);
  return { output: files.sort((a, b) => rank(a) - rank(b)) };
}

/** One run of Pack. Without `output` it only reads the modules, and `bundle.memory` has what the plugins said of them. */
async function run(bundle, { output = {}, list, dir, isWritten = false }) {
  const { tool, input, warn, cwd, memory } = bundle;
  const isReading = dir === undefined;
  const place = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'rathkit-rolled-')));
  const outdir = isWritten ? dir : path.join(place, 'out');
  const key = `rollup-${process.pid}-${++count}`;
  const token = crypto.randomBytes(24).toString('hex');
  let files = [];
  let thrown = null;
  const collector = { name: 'rathkit:output', writeBundle(_options, all) { files = Object.values(all); } };
  const { alias = {} } = input.resolve ?? {};
  const options = { consumer: 'client', build: { rolldownOptions: { ...input, plugins: undefined, output } } };
  const environment = { name: 'client', server: false, options: { ...options, define: {} } };
  // (A page has no `process`. What is for Node, or for no platform in particular, reads it when it runs.)
  const platform = input.platform ?? (output.format === 'cjs' ? 'node' : 'browser');
  const { minify } = output;
  const known = tool === 'rolldown' && platform === 'browser' && !isReading ? { 'process.env.NODE_ENV': JSON.stringify(minify && minify !== 'dce-only' ? 'production' : 'development') } : {};
  const shared = { config: { external: input.external, output, oxc: { jsx: input.transform?.jsx ?? input.jsx } }, list, hookExternals: [], settings: { base: './', build: options.build, environments: { client: options } }, configOptions: { define: { ...known, ...input.transform?.define }, alias }, resolved: {} };
  const target = { name: 'client', config: { define: shared.configOptions.define } };
  const builds = (globalThis[Symbol.for('rathkit.hosted-builds')] ??= new Map());
  const sockets = new Set();
  const line = net.createServer({ noDelay: true }, (socket) => {
    sockets.add(socket);
    socket.on('error', () => {});
    socket.pause();
    const copy = `${key}-${sockets.size}`;
    builds.set(copy, { key, socket, token, target, collector, output, unwritten: isWritten || isReading ? null : dir, watch: bundle.isWatching, environment, list, shared, memory, rolled: { tool, metaOf: tool === 'rolldown' ? metaFor(cwd, input.input) : null, failed: (error) => { thrown ??= error; } } });
    import(`${host}?build=${copy}`).catch((error) => { thrown ??= error; socket.destroy(); });
  });
  await new Promise((resolve, reject) => line.once('error', reject).listen(0, '127.0.0.1', resolve));
  let isDone = false;
  try {
    const listed = path.join(place, 'files');
    const args = [...argsOf(bundle, output, outdir), `--list-files=${listed}`];
    const child = spawn(process.env.RATHKIT_EXE, args, { cwd, stdio: ['ignore', 'ignore', 'pipe'], env: { ...process.env, RATHKIT_APP: '', RATHKIT_BUILD_HOST: `${line.address().port}:${token}`, RATHKIT_READ_ONLY: isReading ? '1' : '', ...(isWritten || isReading ? {} : { RATHKIT_MAP_BASE: dir }) } });
    let said = '';
    child.stderr.setEncoding('utf8').on('data', (text) => { said += text; });
    const status = await new Promise((resolve, reject) => child.once('error', reject).once('close', resolve));
    if (status !== 0) {
      if (!thrown) throw errorOf(tool, cwd, said);
      const error = thrown instanceof Error ? thrown : failure(tool, String(thrown?.message ?? thrown));
      if (tool === 'rolldown') throw Object.assign(new Error(`Build failed with 1 error:\n\n[plugin ${error.plugin}] ${error.stack ?? error.message}`), { errors: [error] });
      throw Object.assign(error, { code: error.code && error.code !== 'PLUGIN_ERROR' ? error.code : 'PLUGIN_ERROR' });
    }
    // (What is to be said of the modules was said when they were read.)
    if (!memory?.isRead) for (const [, message] of said.matchAll(/^(?:\S+: )?warning: (.*)$/gm)) warn({ code: 'WARNING', message });
    const there = new Set(files.map((file) => file.fileName));
    const made = fs.existsSync(outdir) ? fs.realpathSync.native(outdir) : outdir;
    for (const file of fs.existsSync(listed) ? fs.readFileSync(listed, 'utf8').split('\n') : []) {
      if (!file || !fs.existsSync(file)) continue;
      const fileName = path.relative(made, fs.realpathSync.native(file)).split(path.sep).join('/');
      if (fileName.startsWith('..') || there.has(fileName)) continue;
      const source = fs.readFileSync(file);
      files.push({ type: 'asset', fileName, name: undefined, names: [], originalFileName: null, originalFileNames: [], source: /\.map$/.test(fileName) ? source.toString() : source, needsCodeReference: false });
    }
    isDone = true;
    return { files, place };
  } finally {
    line.close();
    for (const socket of sockets) socket.destroy();
    for (const copy of builds.keys()) if (copy.startsWith(`${key}-`)) builds.delete(copy);
    if (!isDone || isReading) fs.rmSync(place, { recursive: true, force: true });
  }
}

/** Rollup finds files only: what no plugin has found and is not a path stays outside, and it says so. */
function onlyFiles({ warn, cwd }) {
  const told = new Set();
  return {
    name: 'rathkit:only-files',
    resolveId: {
      order: 'post',
      handler(source, importer) {
        if (!importer || /^[./\0]/.test(source) || path.isAbsolute(source) || /^[a-z][\w+.-]*:\/\//i.test(source)) return null;
        const from = path.relative(cwd, importer).split(path.sep).join('/');
        if (!told.has(source)) warn({ code: 'UNRESOLVED_IMPORT', exporter: source, id: importer, message: `"${source}" is imported by "${from}", but could not be resolved – treating it as an external dependency.` });
        told.add(source);
        return { id: source, external: true };
      },
    },
  };
}

/** The files that a bundle was made of. */
const filesOf = ({ memory }) => [...new Set([...[...(memory?.moduleInfo ?? [])].filter(([id, info]) => !info.isExternal && !id.startsWith('\0')).map(([id]) => id), ...(memory?.watchFiles ?? [])])];

/** What the plugins made of each module of an earlier bundle (`cache`): a module with the same text is not transformed again, unless a plugin did more with it. */
const KEPT = Symbol('kept');
function remember(memory, before) {
  if (!before?.transformCache) return;
  const owners = new Set([...before.emitted.values()].map((file) => file.owner));
  for (const ids of before.watchDeps.values()) for (const id of ids) owners.add(id);
  memory.transformCache = new Map([...before.transformCache].filter(([id]) => !owners.has(id)));
  memory.moduleInfo = new Map([...memory.transformCache.keys()].filter((id) => before.moduleInfo.has(id)).map((id) => {
    const { meta, moduleSideEffects } = before.moduleInfo.get(id);
    return [id, { ...before.moduleInfo.get(id), meta, moduleSideEffects, importers: [], dynamicImporters: [] }];
  }));
}

/** The bundle that `rollup()` and `rolldown()` give. */
async function bundleOf(tool, given, watching) {
  const bundle = await normal(tool, given ?? {}, !!watching);
  bundle.list = bundle.plugins.map((plugin) => without(plugin, CALLED_HERE));
  // (A watcher follows the files of a build that failed too.)
  watching?.(bundle);
  // Rollup reads the modules now, and only then the outputs are asked for. Rolldown reads them for each output.
  if (tool === 'rollup') {
    bundle.list.push(onlyFiles(bundle));
    bundle.memory = {};
    remember(bundle.memory, given?.cache?.[KEPT]);
    await run(bundle, { list: bundle.list });
    bundle.memory.isRead = true;
  }
  let isClosed = false;
  const make = (isWritten) => async (output = {}) => {
    if (isClosed) throw failure(tool, 'Bundle is already closed, no more calls to "generate" or "write" are allowed.', { code: 'ALREADY_CLOSED' });
    return render(bundle, output, isWritten);
  };
  return {
    cache: tool === 'rollup' ? { modules: [], plugins: {}, [KEPT]: bundle.memory } : undefined,
    async close() {
      if (isClosed) return;
      isClosed = true;
      for (const plugin of inOrder(bundle.plugins, 'closeBundle')) await handlerOf(plugin.closeBundle).call(bundle.context(plugin));
    },
    get closed() { return isClosed; },
    generate: make(false),
    write: make(true),
    watchFiles: tool === 'rollup' ? filesOf(bundle) : Promise.resolve([]),
    [Symbol.asyncDispose ?? Symbol.for('Symbol.asyncDispose')]() { return this.close(); },
  };
}

/** Listeners that are waited for, as those of a watcher are. */
class Emitter {
  #listeners = new Map();
  #ofThisRun = new Map();
  on(name, listener) { this.#listeners.set(name, [...(this.#listeners.get(name) ?? []), listener]); return this; }
  onCurrentRun(name, listener) { this.#ofThisRun.set(name, [...(this.#ofThisRun.get(name) ?? []), listener]); return this; }
  off(name, listener) { this.#listeners.set(name, (this.#listeners.get(name) ?? []).filter((one) => one !== listener)); return this; }
  clear(name) { this.#listeners.delete(name); }
  removeAllListeners() { this.#listeners.clear(); this.#ofThisRun.clear(); return this; }
  removeListenersForCurrentRun() { this.#ofThisRun.clear(); return this; }
  async emit(name, ...args) { await Promise.all([...(this.#ofThisRun.get(name) ?? []), ...(this.#listeners.get(name) ?? [])].map((listener) => listener(...args))); }
}

const matcher = (given) => {
  const list = [given ?? []].flat();
  return (id) => list.some((one) => (one instanceof RegExp ? ((one.lastIndex = 0), one.test(id)) : path.matchesGlob(id.split(path.sep).join('/'), path.resolve(one).split(path.sep).join('/'))));
};
const stampOf = (file) => { try { const stat = fs.statSync(file); return `${stat.mtimeMs} ${stat.size} ${stat.ino}`; } catch { return ''; } };

/** `watch()`: a build now, and one for each change after it. */
function watch(tool, given) {
  const emitter = new Emitter();
  const tasks = [given].flat().filter((config) => config && config.watch !== false).map((config) => {
    const { output, watch: settings = {}, ...input } = config;
    return { input, settings, outputs: [output ?? {}].flat(), files: new Map(), isStale: true, cache: undefined, bundle: undefined };
  });
  const folders = new Map();
  const changes = new Map();
  let isClosed = false;
  let isRunning = false;
  let timer;
  const delay = Math.max(0, ...tasks.map(({ settings }) => settings.buildDelay ?? settings.notify?.pollInterval ?? 0));

  const look = () => {
    if (isClosed) return;
    for (const task of tasks) for (const [file, stamp] of task.files) {
      const now = stampOf(file);
      if (now === stamp) continue;
      task.files.set(file, now);
      task.isStale = true;
      task.settings.onInvalidate?.(file);
      changes.set(file, now === '' ? 'delete' : stamp === '' ? 'create' : 'update');
    }
    if (changes.size > 0 && !isRunning) {
      clearTimeout(timer);
      timer = setTimeout(rebuild, delay);
    }
  };
  let looking;
  // (An editor writes a file in several steps: one look for all of them.)
  const soon = () => { clearTimeout(looking); looking = setTimeout(look, 10); };
  const follow = (task, files, startedAt) => {
    const isIn = matcher(task.settings.include);
    const isOut = matcher(task.settings.exclude);
    const before = task.files;
    task.files = new Map();
    for (const file of files) {
      if (!path.isAbsolute(file) || (task.settings.include && !isIn(file)) || isOut(file)) continue;
      // What changed while it was read counts as a change.
      const stamp = stampOf(file);
      task.files.set(file, before.has(file) && before.get(file) !== stamp && Number(stamp.split(' ')[0]) > startedAt ? before.get(file) : stamp);
      const folder = path.dirname(file);
      if (folders.has(folder)) continue;
      try {
        folders.set(folder, fs.watch(folder, soon).on('error', () => { folders.get(folder)?.close(); folders.delete(folder); }));
      } catch { /* (The folder is not there.) */ }
    }
  };
  const build = async (task) => {
    const startedAt = Date.now();
    const dirs = task.outputs.map((output) => path.resolve(task.input.cwd ?? '.', output.file ?? output.dir ?? 'dist'));
    // (Rolldown says less when a build begins, and names the folder when it ends.)
    const about = tool === 'rollup' ? { input: task.input.input, output: dirs } : {};
    await emitter.emit('event', { code: 'BUNDLE_START', ...about });
    let result = null;
    let inner;
    task.isStale = false;
    try {
      result = await bundleOf(tool, { ...task.input, cache: task.cache }, (bundle) => { inner = bundle; });
      if (isClosed) return;
      task.cache = result.cache;
      if (!task.settings.skipWrite) for (const output of task.outputs) await result.write(output);
      follow(task, filesOf(inner), startedAt);
      await emitter.emit('event', { code: 'BUNDLE_END', duration: Date.now() - startedAt, output: task.outputs.map((output, at) => (output.file ? path.dirname(dirs[at]) : dirs[at])), ...about, result });
    } catch (error) {
      if (isClosed) return;
      const entries = [task.input.input ?? []].flat().flatMap((one) => (typeof one === 'string' ? one : Object.values(one))).map((one) => path.resolve(task.input.cwd ?? '.', one));
      const named = [error.id, ...(error.errors ?? []).map((one) => one.id)].filter(Boolean);
      follow(task, [...task.files.keys(), ...entries, ...named, ...(inner ? filesOf(inner) : [])], startedAt);
      // (Programs for Rolldown close it without a look.)
      await emitter.emit('event', { code: 'ERROR', error, result: result ?? (tool === 'rolldown' ? { close: async () => {} } : null) });
    } finally {
      task.plugins = inner?.plugins;
      task.context = inner?.context;
    }
  };
  const run = async () => {
    isRunning = true;
    await emitter.emit('event', { code: 'START' });
    for (const task of tasks) if (!isClosed && task.isStale) await build(task);
    if (!isClosed) await emitter.emit('event', { code: 'END' });
    isRunning = false;
    look();
  };
  const rebuild = async () => {
    if (isRunning || isClosed) return;
    isRunning = true;
    const all = [...changes];
    changes.clear();
    for (const [id, event] of all) {
      await emitter.emit('change', id, { event });
      for (const task of tasks) for (const plugin of inOrder(task.plugins ?? [], 'watchChange')) await handlerOf(plugin.watchChange).call(task.context(plugin), id, { event });
    }
    await emitter.emit('restart');
    emitter.removeListenersForCurrentRun();
    await run();
  };
  emitter.close = async () => {
    if (isClosed) return;
    isClosed = true;
    clearTimeout(timer);
    clearTimeout(looking);
    for (const watcher of folders.values()) watcher.close();
    const tell = async () => { for (const task of tasks) for (const plugin of inOrder(task.plugins ?? [], 'closeWatcher')) await handlerOf(plugin.closeWatcher).call(task.context(plugin)); };
    if (tool === 'rolldown') await tell();
    await emitter.emit('close');
    if (tool === 'rollup') await tell();
  };
  process.nextTick(() => run().catch((error) => { throw error; }));
  return emitter;
}

export const rollup = { rollup: (options) => bundleOf('rollup', options), watch: (options) => watch('rollup', options) };
export const rolldown = {
  rolldown: (options) => bundleOf('rolldown', options),
  watch: (options) => watch('rolldown', options),
  async build(options) {
    if (Array.isArray(options)) return Promise.all(options.map((one) => rolldown.build(one)));
    const { output = {}, write = true, ...input } = options;
    const bundle = await bundleOf('rolldown', input);
    try {
      return write ? await bundle.write(output) : await bundle.generate(output);
    } finally {
      await bundle.close();
    }
  },
};
