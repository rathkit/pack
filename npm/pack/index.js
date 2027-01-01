'use strict';
// The programmatic side of Rathkit Pack: the same program as the `rkp` command, started with options in place of flags.
// It has no dependencies and starts no process but the program itself (and nothing at install time).
const { spawn, spawnSync } = require('node:child_process');
const { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } = require('node:fs');
const { dirname, join, resolve } = require('node:path');
const { tmpdir } = require('node:os');

// On Linux the package depends on the C library: glibc reports its version, musl (Alpine) does not.
function platformName() {
  const libc = process.platform !== 'linux' ? '' : process.report?.getReport?.().header?.glibcVersionRuntime ? '-gnu' : '-musl';
  return `${process.platform}-${process.arch}${libc}`;
}

/** The path of the program for this platform; `RATHKIT_PACK_BIN` overrides it. Throws when there is none. */
function binaryPath() {
  if (process.env.RATHKIT_PACK_BIN) return process.env.RATHKIT_PACK_BIN;
  const platform = platformName();
  const exe = process.platform === 'win32' ? 'rkp.exe' : 'rkp';
  let bin = null;
  try {
    bin = join(dirname(require.resolve(`@rathkit/pack-${platform}/package.json`)), 'bin', exe);
  } catch {}
  if (!bin || !existsSync(bin)) {
    throw new Error(
      `rkp: there is no build for ${platform}.\n` +
        'Builds exist for linux-x64 and linux-arm64 (glibc: -gnu, Alpine: -musl), darwin-x64, darwin-arm64 and win32-x64.\n' +
        `If the platform is one of those, the package @rathkit/pack-${platform} was not installed: install again without omitting optional dependencies. ` +
        'Otherwise build from source: https://github.com/rathkit/pack',
    );
  }
  return bin;
}

/** What `rkp --version` prints, without its name. */
function version() {
  const r = spawnSync(binaryPath(), ['--version'], { encoding: 'utf8' });
  return r.stdout.trim().replace(/^rkp /, '');
}

class BuildError extends Error {
  constructor(result) {
    super(result.errors.length ? result.errors.join('\n') : `rkp exited with ${result.status}`);
    this.name = 'BuildError';
    this.status = result.status;
    this.errors = result.errors;
    this.warnings = result.warnings;
    this.stdout = result.stdout;
    this.stderr = result.stderr;
  }
}

const KEYS = new Set(['entries', 'charset', 'cwd', 'env', 'signal', 'outfile', 'outdir', 'format', 'globalName', 'globals', 'interop', 'chunkGlobal', 'minify', 'keepNames', 'sourcemap', 'sourcesContent', 'splitting', 'treeShaking', 'platform', 'ssr', 'environment', 'external', 'conditions', 'mainFields', 'alias', 'define', 'loader', 'cssModuleNames', 'assetNames', 'publicPath', 'jsx', 'jsxImportSource', 'jsxFactory', 'jsxFragment', 'decoratorMetadata', 'experimentalDecorators', 'strictNullChecks', 'tsconfig', 'config', 'mode', 'envDir', 'envPrefix', 'envFiles', 'banner', 'footer', 'drop', 'packages', 'resolveExtensions', 'preserveSymlinks', 'allowOverwrite', 'metafile', 'pure', 'entryNames', 'chunkNames', 'outExtension', 'legalComments', 'supported', 'inject', 'jsxDev', 'tsconfigRaw', 'target', 'dts', 'dtsDir', 'dtsBundle', 'hmr', 'reactRefresh', 'https', 'plugins', 'federation', 'originalPaths', 'corsOrigins', 'port', 'host']);

/**
 * esbuild's spellings of options that mean what this program's do: `entryPoints` (file names, `{ name: file }`, `{ in, out }`),
 * `absWorkingDir`, `bundle: true` (this program always bundles), `charset: 'utf8'`, and the messages' `logLevel`, `color`
 * and `logLimit`, which change nothing in the output. Any other esbuild-only option is still a TypeError.
 */
function esbuildNames(options) {
  const { entryPoints, absWorkingDir, bundle, charset, logLevel, color, logLimit, ...rest } = options;
  if (entryPoints !== undefined) {
    if (rest.entries !== undefined) throw new TypeError('rkp: give entries or entryPoints, not both');
    // `{ name: file }` and `{ in, out }` name the file of an entry, as `name=file` does on the command line.
    const list = Array.isArray(entryPoints) ? entryPoints : typeof entryPoints === 'object' ? Object.entries(entryPoints).map(([out, file]) => ({ in: file, out })) : [entryPoints];
    rest.entries = list.map((e) => {
      if (typeof e === 'string') return e;
      if (typeof e?.in !== 'string' || typeof e.out !== 'string') throw new TypeError('rkp: entryPoints are file names, { name: file } or { in, out }');
      return `${e.out}=${e.in}`;
    });
  }
  if (absWorkingDir !== undefined) {
    if (rest.cwd !== undefined) throw new TypeError('rkp: give cwd or absWorkingDir, not both');
    rest.cwd = absWorkingDir;
  }
  if (bundle === false) throw new TypeError('rkp: bundle: false is not supported, this program always bundles');
  if (charset !== undefined && charset !== 'utf8' && charset !== 'ascii') throw new TypeError(`rkp: charset is 'utf8' or 'ascii', not '${charset}'`);
  return charset === 'ascii' ? { ...rest, charset } : rest;
}

/** The command line for options. A key that is not an option is an error, so a typo is not ignored. */
function toArgs(options, cleanups) {
  for (const key of Object.keys(options)) if (!KEYS.has(key)) throw new TypeError(`rkp: unknown option "${key}"`);
  const args = [];
  const entries = [].concat(options.entries ?? []);
  const add = (flag, value) => value === undefined || value === null || args.push(flag, String(value));
  const each = (flag, list) => (list ?? []).forEach((v) => args.push(flag, String(v)));
  const pairs = (flag, object, join = '=') => Object.entries(object ?? {}).forEach(([k, v]) => args.push(flag, `${k}${join}${v}`));
  add('--outfile', options.outfile);
  add('--outdir', options.outdir);
  add('--format', options.format);
  add('--target', options.target);
  if (options.hmr) args.push('--hmr');
  if (options.reactRefresh !== undefined) args.push(options.reactRefresh ? '--react-refresh' : '--no-react-refresh');
  if (options.https) {
    args.push('--https');
    if (typeof options.https === 'object') {
      if (options.https.cert) args.push('--https-cert', resolve(options.cwd ?? process.cwd(), options.https.cert));
      if (options.https.key) args.push('--https-key', resolve(options.cwd ?? process.cwd(), options.https.key));
    }
  }
  if (options.dtsBundle) args.push('--dts-bundle');
  if (options.dts || options.dtsDir) args.push(options.dtsDir ? `--dts-dir=${resolve(options.cwd ?? process.cwd(), options.dtsDir)}` : '--dts');
  add('--global-name', options.globalName);
  add('--interop', options.interop);
  pairs('--global', options.globals);
  const m = options.minify;
  if (m === true) args.push('--minify');
  else if (m) {
    if (m.whitespace) args.push('--minify-whitespace');
    if (m.identifiers) args.push('--minify-identifiers');
    if (m.syntax) args.push('--minify-syntax');
  }
  if (options.charset === 'ascii') args.push('--charset=ascii');
  if (options.keepNames === true) args.push('--keep-names');
  if (options.keepNames === false) args.push('--no-keep-names');
  if (options.sourcemap === true) args.push('--sourcemap');
  else if (options.sourcemap) args.push(`--sourcemap=${options.sourcemap}`);
  if (options.sourcesContent === false) args.push('--no-sources-content');
  if (options.splitting) args.push('--splitting');
  if (options.treeShaking === false) args.push('--no-treeshake');
  if (options.platform === 'browser') args.push('--platform-browser');
  each('--external', options.external);
  each('--condition', options.conditions);
  each('--main-field', options.mainFields);
  Object.entries(options.alias ?? {}).forEach(([name, target]) => args.push('--alias', `${name}=${resolve(options.cwd ?? process.cwd(), target)}`));
  pairs('--define', options.define);
  Object.entries(options.loader ?? {}).forEach(([ext, name]) => args.push('--loader', `${ext}=${name}`));
  add('--asset-names', options.assetNames);
  add('--css-module-names', options.cssModuleNames);
  add('--public-path', options.publicPath);
  add('--jsx', options.jsx);
  if (options.jsxDev) args.push('--jsx-dev');
  add('--jsx-import-source', options.jsxImportSource);
  add('--jsx-factory', options.jsxFactory);
  add('--jsx-fragment', options.jsxFragment);
  if (options.decoratorMetadata) args.push('--decorator-metadata');
  if (options.experimentalDecorators) args.push('--experimental-decorators');
  if (options.strictNullChecks) args.push('--strict-null-checks');
  if (options.tsconfigRaw !== undefined) args.push('--tsconfig-raw', typeof options.tsconfigRaw === 'string' ? options.tsconfigRaw : JSON.stringify(options.tsconfigRaw));
  if (options.tsconfig === false) args.push('--no-tsconfig');
  else add('--tsconfig', options.tsconfig);
  if (options.config === false) args.push('--no-config');
  else add('--config', options.config);
  // A text for scripts, or one for each kind of file.
  for (const [flag, value] of [['--banner', options.banner], ['--footer', options.footer]]) {
    if (typeof value === 'string') args.push(`${flag}:js=${value}`);
    else for (const [kind, text] of Object.entries(value ?? {})) args.push(`${flag}:${kind}=${text}`);
  }
  each('--drop', options.drop);
  if (options.dropLabels?.length) args.push(`--drop-labels=${options.dropLabels.join()}`);
  each('--inject', options.inject);
  add('--legal-comments', options.legalComments);
  Object.entries(options.supported ?? {}).forEach(([name, value]) => args.push(`--supported:${name}=${value}`));
  add('--entry-names', options.entryNames);
  add('--chunk-names', options.chunkNames);
  add('--chunk-global', options.chunkGlobal);
  Object.entries(options.outExtension ?? {}).forEach(([from, to]) => args.push(`--out-extension:${from}=${to}`));
  (options.pure ?? []).forEach((name) => args.push(`--pure:${name}`));
  add('--packages', options.packages);
  if (options.resolveExtensions) args.push('--resolve-extensions', options.resolveExtensions.join(','));
  if (options.preserveSymlinks) args.push('--preserve-symlinks');
  if (options.allowOverwrite) args.push('--allow-overwrite');
  if (options.metafile) args.push(`--metafile=${resolve(options.cwd ?? process.cwd(), options.metafile)}`);
  if (options.ssr) args.push('--ssr');
  add('--environment', options.environment);
  add('--mode', options.mode);
  add('--env-dir', options.envDir);
  each('--env-prefix', [].concat(options.envPrefix ?? []));
  if (options.envFiles === false) args.push('--no-env-files');
  if (options.originalPaths) args.push('--original-paths');
  each('--cors-origin', options.corsOrigins);
  add('--port', options.port);
  add('--host', options.host);
  if (options.federation !== undefined) {
    let file = options.federation;
    if (typeof file !== 'string') {
      // Options given as an object are handed over in a file of their own, removed afterwards.
      const dir = mkdtempSync(join(tmpdir(), 'rkp-federation-'));
      file = join(dir, 'federation.json');
      writeFileSync(file, JSON.stringify(options.federation));
      cleanups.push(() => rmSync(dir, { recursive: true, force: true }));
    }
    args.push('--federation', resolve(options.cwd ?? process.cwd(), file));
  }
  return { entries, args };
}

/** The messages of one kind (`error` or `warning`) in what the program reported: `error: TEXT` gives the text, `FILE:LINE:COLUMN: error: TEXT` the place too. */
function messages(text, kind) {
  return text.split(/\r?\n/).flatMap((line) => {
    // The first label is the line's own; the text after it may hold another.
    const label = /(^|: )(error|warning): /.exec(line);
    return label && label[2] === kind ? [line.slice(0, label.index) + (label[1] && ': ') + line.slice(label.index + label[0].length).trim()] : [];
  });
}

/** Starts the program with these arguments. Never throws for a failed run: look at `status`. */
function run(args, { cwd, env, signal } = {}) {
  return new Promise((done, fail) => {
    let child;
    try {
      child = spawn(binaryPath(), args, { cwd, env: env ? { ...process.env, ...env } : process.env, signal, stdio: ['ignore', 'pipe', 'pipe'] });
    } catch (error) {
      return fail(error);
    }
    let stdout = '';
    let stderr = '';
    child.stdout.on('data', (d) => (stdout += d));
    child.stderr.on('data', (d) => (stderr += d));
    child.on('error', fail);
    child.on('close', (status, termSignal) => done({ status, signal: termSignal, stdout, stderr }));
  });
}

/**
 * Plugins given as objects live in this process, so the build's plugin host reaches them over a local socket (see bridge.js): the options
 * get the generated config that does it, and `cleanups` ends the socket.
 */
async function withPluginObjects(options, cleanups, command) {
  if (!options.plugins || !options.plugins.length) return options;
  const { startBridge } = require('./bridge.js');
  const cwd = options.cwd ?? process.cwd();
  let base = options.config;
  if (base === undefined) base = ['rathkit.config.mjs', 'rathkit.config.js', 'rathkit.config.cjs'].find((f) => existsSync(join(cwd, f)));
  else if (base === false) base = undefined;
  const bridge = await startBridge(options.plugins, { base, cwd, command, mode: options.mode ?? (command === 'serve' ? 'development' : 'production') });
  cleanups.push(() => bridge.close());
  return { ...options, config: bridge.config };
}

/**
 * Builds. Resolves with the files written, or rejects with a BuildError that carries the errors.
 * `entries` are files or html pages; the rest is as the command's flags.
 */
async function build(options = {}) {
  const cleanups = [];
  try {
    options = await withPluginObjects(esbuildNames(options), cleanups, 'build');
    const { entries, args } = toArgs(options, cleanups);
    if (!entries.length) throw new TypeError('rkp: build needs entries');
    // The program lists every file it wrote in a file of its own: the output files, maps, declarations, copied files, pages and the metafile.
    const listDir = mkdtempSync(join(tmpdir(), 'rkp-files-'));
    cleanups.push(() => rmSync(listDir, { recursive: true, force: true }));
    const listFile = join(listDir, 'files.txt');
    const r = await run(['bundle', ...entries, ...args, `--list-files=${listFile}`], options);
    const result = {
      ok: r.status === 0,
      status: r.status,
      stdout: r.stdout,
      stderr: r.stderr,
      errors: messages(r.stderr, 'error'),
      warnings: messages(r.stderr, 'warning'),
      // Every file the build wrote, as absolute paths (see `--list-files` in the README).
      files: existsSync(listFile) ? readFileSync(listFile, 'utf8').split('\n').filter(Boolean) : [],
    };
    if (!result.ok) throw new BuildError(result);
    // The metafile is read back, so a program can use it without opening the file.
    if (options.metafile) result.metafile = JSON.parse(readFileSync(resolve(options.cwd ?? process.cwd(), options.metafile), 'utf8'));
    return result;
  } finally {
    cleanups.forEach((c) => c());
  }
}

/** Starts the development server. Resolves once it is listening, with its address and a way to stop it. */
async function serve(options = {}) {
  const cleanups = [];
  options = await withPluginObjects(esbuildNames(options), cleanups, 'serve');
  const { entries, args } = toArgs(options, cleanups);
  const child = spawn(binaryPath(), ['serve', ...entries, ...args], { cwd: options.cwd, env: options.env ? { ...process.env, ...options.env } : process.env, signal: options.signal, stdio: ['ignore', 'pipe', 'pipe'] });
  let stderr = '';
  child.stderr.on('data', (d) => (stderr += d));
  const url = await new Promise((done, fail) => {
    let out = '';
    child.stdout.on('data', (d) => {
      out += d;
      const m = /serving at (\S+)/.exec(out);
      if (m) done(m[1]);
    });
    child.on('error', fail);
    child.on('close', (status) => fail(new BuildError({ status, errors: messages(stderr, 'error'), warnings: [], stdout: out, stderr })));
  }).catch((error) => {
    cleanups.forEach((c) => c());
    throw error;
  });
  return {
    url,
    /** Stops the server and waits for it to end. */
    close: () =>
      new Promise((done) => {
        // The server first: it runs the plugins' last hooks, which need what the cleanups end (plugin objects' socket).
        const finish = () => {
          cleanups.forEach((c) => c());
          done();
        };
        if (child.exitCode !== null || child.signalCode !== null) return finish();
        child.once('close', finish);
        child.kill('SIGINT');
      }),
  };
}

/** The parts of the program that run in this process, written to a folder the first time one is needed: `host` runs plugins, `esbuild` has esbuild's functions, `vite` Vite's. */
let parts = null;
function part(name) {
  if (name !== 'host') part('host');
  if (parts && existsSync(join(parts, `${name}.mjs`))) return require(join(parts, `${name}.mjs`));
  // (Bun has no hooks, and `rkp('bun', …)` needs none.)
  if (!process.versions.bun && typeof require('node:module').registerHooks !== 'function') throw new Error(`rkp: rkp(tool, options) with another tool's options needs Node.js 22.15 or later, and this is ${process.version}`);
  const exe = binaryPath();
  const { status, stdout, stderr, error } = spawnSync(exe, ['--plugin-host', ...(name === 'host' ? [] : [name])], { encoding: 'utf8', maxBuffer: 1 << 26 });
  if (status !== 0 || !stdout) throw new Error(`rkp: cannot start ${exe}: ${error?.message ?? stderr}`);
  if (!parts) {
    const dir = (parts = mkdtempSync(join(tmpdir(), 'rathkit-host-')));
    process.once('exit', () => rmSync(dir, { recursive: true, force: true }));
    process.env.RATHKIT_EXE = exe;
    globalThis[Symbol.for('rathkit.guest')] = true;
  }
  const file = join(parts, `${name}.mjs`);
  writeFileSync(file, stdout, { mode: 0o600 });
  return require(file);
}

const tools = require('./tools.js').tools(part);
const names = () => Object.keys(tools).map((name) => `'${name}'`).join(', ');

/** The entry of a tool in the list, or a TypeError that says what is there. */
function toolOf(name) {
  if (Object.prototype.hasOwnProperty.call(tools, name)) return tools[name];
  throw new TypeError(`rkp: '${name}' is not a tool that rkp takes the place of. Those are ${names()}. (Options of Pack itself come without a name: rkp({ entries, outdir }).)`);
}

/**
 * With an object: builds, with Pack's own options (`build`). With the name of a tool first: what that tool's build function does with the arguments after
 * it, `rkp('webpack', options, callback)` for `webpack(options, callback)`, made by Pack. The answer is what the tool's function answers.
 */
function rkp(first, ...rest) {
  if (typeof first === 'string') {
    const { main, functions } = toolOf(first);
    if (!main) throw new TypeError(`rkp: ${first} has no build function. Its functions are ${Object.keys(functions).map((name) => `rkp.${name}('${first}', …)`).join(', ')}`);
    if (rest.length === 0) throw new TypeError(`rkp: rkp('${first}', …) needs the arguments of ${first}'s own function after the name`);
    return main(...rest);
  }
  if (!first || typeof first !== 'object') throw new TypeError(`rkp: give options, or the name of a tool (${names()}) and what its own function takes`);
  const foreign = Array.isArray(first) ? [] : Object.keys(first).filter((key) => !KEYS.has(key));
  const [name] = Object.entries(tools).find(([, tool]) => foreign.some((key) => tool.only.includes(key))) ?? [];
  if (name) throw new TypeError(`rkp: "${foreign.find((key) => tools[name].only.includes(key))}" is an option of ${name}, not of Pack: write rkp('${name}', options)`);
  if (Array.isArray(first)) throw new TypeError(`rkp: a list of configurations is for another tool's options: write rkp('webpack', options), or another name (${names()})`);
  return build(first);
}
/** The options of `build` that say something about one text. */
const TEXT_KEYS = new Set(['code', 'file', 'topLevel', 'format', 'target', 'minify', 'keepNames', 'sourcemap', 'sourcesContent', 'charset', 'legalComments', 'banner', 'footer', 'drop', 'pure', 'define', 'globalName', 'interop', 'jsx', 'jsxDev', 'jsxImportSource', 'jsxFactory', 'jsxFragment', 'decoratorMetadata', 'experimentalDecorators', 'strictNullChecks', 'tsconfigRaw', 'supported']);

/** `rkp.transform({ code, … })`, `rkp.minify({ code, … })` and the same that wait. */
function ownText(name, options) {
  const { code, file = 'input.js', topLevel, sourcemap, ...rest } = { ...(name.startsWith('minify') && { minify: true }), ...options };
  if (typeof code !== 'string') throw new TypeError(`rkp: rkp.${name} needs the text as \`code\`: rkp.${name}({ code, file: 'a.ts' })`);
  for (const key of Object.keys(options)) if (!TEXT_KEYS.has(key)) throw new TypeError(`rkp: "${key}" is not an option of rkp.${name}`);
  const { args } = toArgs(rest, []);
  // The names at the top of an ES module are its own; those of a script belong to the page.
  if (topLevel ?? (/\.m[jt]s$/.test(file) || rest.format === 'esm')) args.push('--top-level');
  const answer = ({ errors, ...result }) => {
    if (errors) throw new BuildError({ status: 1, errors, warnings: result.warnings, stdout: '', stderr: errors.join('\n') });
    return result;
  };
  const { transform, transformSync } = part('text').pack;
  const given = { code, file, sourcemap, sourcesContent: rest.sourcesContent };
  return name.endsWith('Sync') ? answer(transformSync(given, args)) : transform(given, args).then(answer);
}
const OWN_TEXT = new Set(['transform', 'transformSync', 'minify', 'minifySync']);

// The other functions: `rkp.NAME(tool, …)` for the tool's own NAME. With an object first, they are Pack's own, where it has one of that name.
for (const name of new Set(Object.values(tools).flatMap((tool) => Object.keys(tool.functions)))) {
  rkp[name] = (tool, ...args) => {
    if (name === 'build' && typeof tool === 'object' && tool) return rkp(tool);
    if (OWN_TEXT.has(name) && typeof tool === 'object' && tool) return name.endsWith('Sync') ? ownText(name, tool) : (async () => ownText(name, tool))();
    const having = Object.entries(tools).filter(([, { functions }]) => functions[name]).map(([one]) => `'${one}'`).join(', ');
    if (typeof tool !== 'string') throw new TypeError(`rkp: rkp.${name} needs the name of a tool first (${having}), and then what the tool's own ${name} takes`);
    const own = toolOf(tool).functions[name];
    if (!own) throw new TypeError(`rkp: ${tool} has no function ${name}. rkp.${name} is for ${having}`);
    return own(...args);
  };
}
rkp.serve = (options) => serve(options);

exports.rkp = rkp;
exports.binaryPath = binaryPath;
exports.version = version;
exports.run = run;
exports.build = build;
exports.serve = serve;
exports.BuildError = BuildError;
