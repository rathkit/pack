// The functions of Rollup and Rolldown, answered by Pack: for `rkp('rollup', options)` and `rkp('rolldown', options)` of the npm package. The plugins
// stay the objects they are, in this process, and Pack asks for their hooks over a line of its own (see host.mjs).
import { spawn } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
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
const CODES = [[/^Could not resolve entry|^Cannot find the entry|^entry /i, 'UNRESOLVED_ENTRY'], [/^Could not resolve|^cannot resolve|^cannot find/i, 'UNRESOLVED_IMPORT'], [/is not exported by|has no export|does not export/i, 'MISSING_EXPORT']];
function errorOf(tool, cwd, said) {
  const errors = [...said.matchAll(/^(?:(.+?):(\d+):(\d+): )?error: (.*)$/gm)].map(([, id, line, column, message]) => {
    const file = id && path.resolve(cwd, id);
    const code = CODES.find(([pattern]) => pattern.test(message))?.[1] ?? (id ? 'PARSE_ERROR' : 'BUILD_FAILED');
    return { code, message, ...(file ? { id: file, loc: { file, line: Number(line), column: Number(column) - 1 } } : {}) };
  });
  if (tool === 'rolldown') return Object.assign(new Error(`Build failed with ${errors.length} error${errors.length === 1 ? '' : 's'}:\n\n${said.trim()}`), { errors });
  const [first] = errors;
  if (!first) return failure(tool, said.trim() || 'the build failed', { code: 'BUILD_FAILED' });
  const { message, ...more } = first;
  return failure(tool, first.loc ? `${path.relative(cwd, first.id).split(path.sep).join('/')} (${first.loc.line}:${first.loc.column}): ${message}` : message, more);
}

/** What the input options ask for, as both tools are given them: with the defaults of the tool. */
async function normal(tool, given) {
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
  const meta = { rollupVersion: VERSIONS.rollup, ...(tool === 'rolldown' ? { rolldownVersion: VERSIONS.rolldown } : {}), watchMode: !!given[WATCHED] };
  const context = (plugin) => ({ meta, warn: (one) => warn(typeof one === 'string' ? { code: 'PLUGIN_WARNING', plugin: plugin.name, message: `[plugin ${plugin.name}] ${one}` } : one), info() {}, debug() {}, error: (one) => { throw typeof one === 'string' ? failure(tool, one, { code: 'PLUGIN_ERROR', plugin: plugin.name }) : Object.assign(one instanceof Error ? one : failure(tool, one.message), one); } });
  for (const plugin of inOrder(plugins, 'options')) {
    const returned = await handlerOf(plugin.options).call(context(plugin), input);
    if (returned) {
      input = { ...returned };
      plugins = await flat(input.plugins);
    }
  }
  plugins.forEach((plugin, at) => { plugin.name ??= `at position ${at + 1}`; });
  return { tool, input, plugins, context, warn, cwd: path.resolve(input.cwd ?? '.') };
}
const WATCHED = Symbol('watched');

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
const LEFT_OUT = { input: ['moduleContext', 'context', 'shimMissingExports', 'inject'], output: ['interop', 'outputPlugins', 'noConflict', 'extend', 'sanitizeFileName', 'sourcemapPathTransform', 'sourcemapIgnoreList', 'sourcemapBaseUrl', 'dynamicImportInCjs', 'virtualDirname'] };

/** One output: Pack builds it, asking the plugins here. `isWritten`: into the folder that the options name. */
async function render(bundle, given, isWritten, report) {
  const { tool, input, warn, cwd } = bundle;
  const own = await flat(given.plugins);
  let output = { format: 'es', ...given };
  for (const plugin of inOrder([...bundle.plugins, ...own], 'outputOptions')) output = (await handlerOf(plugin.outputOptions).call(bundle.context(plugin), output)) ?? output;
  output.format = { esm: 'es', module: 'es', commonjs: 'cjs' }[output.format] ?? output.format;
  if (output.format === 'system' || output.format === 'systemjs') throw failure(tool, "rkp: output.format 'system' is not supported (es, cjs, iife, umd and amd are)", { code: 'INVALID_OPTION' });
  for (const [where, from] of [['input', input], ['output', output]]) for (const name of LEFT_OUT[where]) if (from[name] !== undefined) warn({ code: 'UNSUPPORTED_OPTION', message: `rkp: the option "${where === 'output' ? 'output.' : ''}${name}" has no effect with Pack` });
  if (isWritten && !output.file && !output.dir) {
    if (tool === 'rollup') throw failure(tool, 'You must specify "output.file" or "output.dir" for the build.', { code: 'MISSING_OPTION' });
    output.dir = 'dist';
  }
  if (output.file && output.dir) throw failure(tool, 'Invalid value for option "output.dir" - you must set either "output.file" for a single-file builds or "output.dir" when generating multiple chunks.', { code: 'INVALID_OPTION' });
  const dir = path.resolve(cwd, output.file ? path.dirname(output.file) : output.dir ?? '.');
  const names = { entryFileNames: output.file ? path.basename(output.file) : '[name].js', chunkFileNames: '[name]-[hash].js', assetFileNames: 'assets/[name]-[hash][extname]' };
  const shown = { ...names, ...output, ...(output.file ? { entryFileNames: names.entryFileNames } : {}) };

  const list = [...bundle.list, ...own.map((plugin) => without(plugin, [...OF_READING, ...CALLED_HERE]))].map((plugin) => (isWritten ? plugin : without(plugin, ['writeBundle'])));
  const { files, place } = await run(bundle, { output: shown, list, dir, isWritten, report });
  fs.rmSync(place, { recursive: true, force: true });
  if (output.file && files.filter((file) => file.type === 'chunk').length > 1) throw failure(tool, 'Invalid value for option "output.file" - when building multiple chunks, the "output.dir" option must be used, not "output.file". To inline dynamic imports, set the "inlineDynamicImports" option.', { code: 'INVALID_OPTION' });
  // (Entries first, then the files that are loaded later, and what is no script last.)
  const rank = (file) => (file.type !== 'chunk' ? 2 : file.isEntry ? 0 : 1);
  return { output: files.sort((a, b) => rank(a) - rank(b)) };
}

/** One run of Pack. Without `output` it only reads the modules, and `bundle.memory` has what the plugins said of them. */
async function run(bundle, { output = {}, list, dir, isWritten = false, report }) {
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
  const shared = { config: { external: input.external, output, oxc: { jsx: input.transform?.jsx ?? input.jsx } }, list, hookExternals: [], settings: { base: './', build: options.build, environments: { client: options } }, configOptions: { define: { ...input.transform?.define }, alias }, resolved: {} };
  const target = { name: 'client', config: { define: shared.configOptions.define } };
  const builds = (globalThis[Symbol.for('rathkit.hosted-builds')] ??= new Map());
  const sockets = new Set();
  const line = net.createServer({ noDelay: true }, (socket) => {
    sockets.add(socket);
    socket.on('error', () => {});
    socket.pause();
    const copy = `${key}-${sockets.size}`;
    builds.set(copy, { key, socket, token, target, collector, output, unwritten: isWritten || isReading ? null : dir, watch: !!report, environment, list, shared, memory, rolled: { tool, failed: (error) => { thrown ??= error; } } });
    import(`${host}?build=${copy}`).catch((error) => { thrown ??= error; socket.destroy(); });
  });
  await new Promise((resolve, reject) => line.once('error', reject).listen(0, '127.0.0.1', resolve));
  let isDone = false;
  try {
    const listed = path.join(place, 'files');
    const args = [...argsOf(bundle, output, outdir), `--list-files=${listed}`, ...(report ? [`--depfile=${report}`] : [])];
    const child = spawn(process.env.RATHKIT_EXE, args, { cwd, stdio: ['ignore', 'ignore', 'pipe'], env: { ...process.env, RATHKIT_APP: '', RATHKIT_BUILD_HOST: `${line.address().port}:${token}`, RATHKIT_READ_ONLY: isReading ? '1' : '', ...(isWritten || isReading ? {} : { RATHKIT_MAP_BASE: dir }) } });
    let said = '';
    child.stderr.setEncoding('utf8').on('data', (text) => { said += text; });
    const status = await new Promise((resolve, reject) => child.once('error', reject).once('close', resolve));
    if (status !== 0) {
      if (!thrown) throw errorOf(tool, cwd, said);
      const error = thrown instanceof Error ? thrown : failure(tool, String(thrown?.message ?? thrown));
      if (tool === 'rolldown') throw Object.assign(new Error(`Build failed with 1 error:\n\n[plugin ${error.plugin}] ${error.stack ?? error.message}`), { errors: [error] });
      if (error.plugin && !error.message.startsWith('[plugin ')) error.message = `[plugin ${error.plugin}] ${error.message}`;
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

/** The bundle that `rollup()` and `rolldown()` give. */
async function bundleOf(tool, given) {
  const bundle = await normal(tool, given ?? {});
  bundle.list = bundle.plugins.map((plugin) => without(plugin, CALLED_HERE));
  // Rollup reads the modules now, and only then the outputs are asked for. Rolldown reads them for each output.
  if (tool === 'rollup') {
    bundle.list.push(onlyFiles(bundle));
    bundle.memory = {};
    await run(bundle, { list: bundle.list });
    bundle.memory.isRead = true;
  }
  const watchFiles = () => [...new Set([...(bundle.memory?.moduleInfo ?? [])].filter(([id, info]) => !info.isExternal && !id.startsWith('\0')).map(([id]) => id).concat([...(bundle.memory?.watchFiles ?? [])]))];
  let isClosed = false;
  const make = (isWritten) => async (output = {}) => {
    if (isClosed) throw failure(tool, 'Bundle is already closed, no more calls to "generate" or "write" are allowed.', { code: 'ALREADY_CLOSED' });
    return render(bundle, output, isWritten);
  };
  return {
    cache: tool === 'rollup' ? { modules: [], plugins: {} } : undefined,
    async close() {
      if (isClosed) return;
      isClosed = true;
      for (const plugin of inOrder(bundle.plugins, 'closeBundle')) await handlerOf(plugin.closeBundle).call(bundle.context(plugin));
    },
    get closed() { return isClosed; },
    generate: make(false),
    write: make(true),
    watchFiles: tool === 'rollup' ? watchFiles() : Promise.resolve([]),
  };
}

export const rollup = { rollup: (options) => bundleOf('rollup', options) };
export const rolldown = {
  rolldown: (options) => bundleOf('rolldown', options),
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
