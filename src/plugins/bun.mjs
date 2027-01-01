// `rkp('bun', options)` in place of `Bun.build(options)`: what the options say is asked of Pack as esbuild's options would be (esbuild.mjs), and the files come
// back as Bun gives them. It runs in Bun and in Node; in Bun there is a little more, as some of it is Bun's own (`PARSERS`, `builtins`).
import crypto from 'node:crypto';
import fs from 'node:fs';
import { builtinModules } from 'node:module';
import path from 'node:path';
import { esbuild, PLACE } from './esbuild.mjs';

const posix = (name) => name.split(path.sep).join('/');
const warn = (text) => process.emitWarning(`rkp: ${text}`, { code: 'RATHKIT_OPTION' });
/** What Pack does not make: a program that asks for it is told so, and nothing is built. */
const REFUSED = { compile: 'an executable', bytecode: 'bytecode', reactCompiler: 'the React Compiler', check: 'a type check (run `tsc --noEmit`)' };
/** What changes nothing in what the files do, or only for a tool of Bun's. */
const UNUSED = ['splitRequire', 'minChunkSize', 'modulePreload', 'cssTarget', 'allowUnresolved', 'inputSourcemaps', 'deprecatedNamespaceObjectSetters', 'bytecodeDepth', 'optimize', 'absPaths', 'optimizeImports', 'reactCompilerOutputMode', 'reactFastRefresh', 'emitDCEAnnotations'];

/** A hash as Bun writes one: eight letters and digits. */
function hashOf(contents) {
  const letters = '0123456789abcdefghjkmnpqrstvwxyz';
  return [...crypto.createHash('sha256').update(contents).digest().subarray(0, 8)].map((byte) => letters[byte % 32]).join('');
}

/** An error or a warning as Bun gives it. */
class Message extends Error {
  constructor({ text, location }) {
    const entry = !location && /^Could not resolve "([^"]*)"/.exec(text)?.[1];
    if (entry) text = `Could not find the entry point "${entry}"`;
    const [, specifier] = /^Could not resolve "([^"]*)"/.exec(text) ?? [];
    const isPackage = specifier !== undefined && !/^(?:[./]|[a-z]:)/i.test(specifier);
    super(specifier === undefined ? text : `Could not resolve: "${specifier}"${isPackage ? '. Maybe you need to "bun install"?' : ''}`);
    Object.defineProperty(this, 'name', { value: specifier === undefined ? 'BuildMessage' : 'ResolveMessage', enumerable: true });
    Object.defineProperty(this, 'message', { value: this.message, enumerable: true });
    this.level = 'error';
    const offset = () => { try { return fs.readFileSync(location.file, 'utf8').split('\n').slice(0, location.line - 1).join('\n').length + (location.line > 1) + location.column; } catch { return 0; } };
    this.position = location ? { lineText: location.lineText, file: path.resolve(location.file), namespace: location.namespace || 'file', line: location.line, column: location.column + 1, length: location.length, offset: offset() } : null;
    if (specifier !== undefined) Object.assign(this, { code: 'ERR_MODULE_NOT_FOUND', specifier, importKind: 'import-statement', referrer: '' });
  }
}
/** (What a module would export that was not found in the first place is no second error.) */
const messagesOf = (list, level) => list.filter(({ text }, i) => !/^No matching export in '/.test(text) || !list.slice(0, i).some((other) => other.text.includes(`"${/'([^']*)'/.exec(text)[1]}"`))).map((one) => Object.assign(new Message(one), { level }));

/** One file of the output: a `Blob` that also says what it is. */
function artifact(contents, type, about) {
  const made = new Blob([contents], { type });
  for (const [name, value] of Object.entries(about)) Object.defineProperty(made, name, { value, enumerable: true, configurable: true, writable: true });
  return made;
}
const TYPES = { js: 'text/javascript;charset=utf-8', css: 'text/css;charset=utf-8', map: 'application/json;charset=utf-8', json: 'application/json;charset=utf-8', html: 'text/html;charset=utf-8', svg: 'image/svg+xml', png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', gif: 'image/gif', webp: 'image/webp', avif: 'image/avif', ico: 'image/x-icon', woff: 'font/woff', woff2: 'font/woff2', ttf: 'font/ttf', wasm: 'application/wasm', txt: 'text/plain;charset=utf-8' };
const LOADERS = { js: 'jsx', mjs: 'js', cjs: 'js', jsx: 'jsx', ts: 'ts', mts: 'ts', cts: 'ts', tsx: 'tsx', css: 'css', json: 'json', html: 'html', txt: 'text', toml: 'toml', yaml: 'yaml', yml: 'yaml', jsonc: 'jsonc' };
const extensionOf = (file) => path.extname(file).slice(1).toLowerCase();
const loaderOf = (file) => LOADERS[extensionOf(file)] ?? 'file';

const textOf = (contents) => (typeof contents === 'string' ? contents : Buffer.from(contents).toString());
/** What reads the files Pack itself does not: Bun, when the program runs in it. */
const PARSERS = Object.fromEntries(Object.entries({ toml: 'TOML', yaml: 'YAML', json5: 'JSON5', jsonc: 'JSONC' }).map(([loader, name]) => [loader, () => globalThis.Bun?.[name] && ((text) => globalThis.Bun[name].parse(text))]));
/** A module with a value, and the parts of it that have names. */
const dataModule = (value) => `const own = ${JSON.stringify(value)};\nexport default own;\n${Object.keys(value ?? {}).filter((name) => /^[A-Za-z_$][\w$]*$/.test(name) && name !== 'default').map((name) => `export const { ${JSON.stringify(name)}: own_${name} } = own;`).join('\n')}\n${Object.keys(value ?? {}).length ? `export { ${Object.keys(value).filter((name) => /^[A-Za-z_$][\w$]*$/.test(name) && name !== 'default').map((name) => `own_${name} as ${name}`).join(', ')} };` : ''}`;
function dataPlugin(loaders) {
  return {
    name: 'data',
    setup(build) {
      const all = { '.toml': 'toml', '.yaml': 'yaml', '.yml': 'yaml', '.json5': 'json5', '.jsonc': 'jsonc', ...loaders };
      for (const [ending, loader] of Object.entries(all)) {
        const read = PARSERS[loader]?.();
        if (read) build.onLoad({ filter: new RegExp(`${ending.replace(/[^\w]/g, '\\$&')}$`) }, async ({ path: file }) => ({ contents: dataModule(read(await fs.promises.readFile(file, 'utf8'))), loader: 'js' }));
      }
    },
  };
}

/** Node's modules in a build for a browser: what Bun has in their place, which only Bun itself can give, or nothing in those it has nothing for. */
const WITH_STAND_IN = new Set(['assert', 'buffer', 'console', 'constants', 'crypto', 'domain', 'events', 'http', 'https', 'net', 'os', 'path', 'process', 'punycode', 'querystring', 'stream', 'string_decoder', 'sys', 'timers', 'tty', 'url', 'util', 'zlib']);
const builtins = {
  name: 'node modules',
  setup(build) {
    const names = builtinModules.filter((name) => !/^(?:_|bun|ws$|undici$)/.test(name));
    build.onResolve({ filter: new RegExp(`^(?:node:)?(?:${names.map((name) => name.replaceAll('/', '\\/')).join('|')})$`) }, ({ path: asked }) => {
      const name = asked.replace(/^node:/, '');
      if (!WITH_STAND_IN.has(name) && ((name === asked && !/^fs(?:\/promises)?$/.test(name)) || /^(?:sqlite|test|sea)/.test(name))) return { errors: [{ text: `Browser build cannot import Node.js builtin: "${asked}". To use Node.js builtins, set target to 'node' or 'bun'` }] };
      return { path: name, namespace: 'node-in-browser' };
    });
    build.onLoad({ filter: /.*/, namespace: 'node-in-browser' }, async ({ path: name }) => {
      if (!WITH_STAND_IN.has(name)) return { contents: 'module.exports = {};', loader: 'js' };
      if (!globalThis.Bun?.build) return { errors: [{ text: `rkp: what Bun has for "${name}" in a browser is part of Bun, and this program does not run in it` }] };
      for (const more of [`\nexport { default } from 'node:${name}';`, '']) {
        const { success, outputs } = await globalThis.Bun.build({ entrypoints: ['/stand-in.js'], files: { '/stand-in.js': `export * from 'node:${name}';${more}` }, target: 'browser', throw: false });
        if (success) return { contents: await outputs[0].text(), loader: 'js' };
      }
      return undefined;
    });
  },
};

/** A plugin of Bun's as one of esbuild's: `onLoad` and `onResolve` are the same but for the names of the loaders and the values a module can be given as. */
function pluginOf(plugin, config, ends) {
  return {
    name: plugin.name ?? 'plugin',
    async setup(build) {
      let isReady;
      const ready = new Promise((resolve) => { isReady = resolve; });
      const loaded = (result) => {
        if (!result) return undefined;
        // (The values are of this process. What can be written down is.)
        if (result.loader === 'object') return { contents: dataModule(result.exports ?? {}), loader: 'js' };
        const contents = result.contents instanceof ArrayBuffer ? new Uint8Array(result.contents) : result.contents;
        const read = PARSERS[result.loader]?.();
        return read ? { contents: dataModule(read(textOf(contents))), loader: 'js' } : { ...result, contents };
      };
      const own = {
        config,
        initialOptions: build.initialOptions,
        esbuild: build.esbuild,
        onStart: (callback) => { build.onStart(callback); return own; },
        onEnd: (callback) => { ends.push(callback); return own; },
        onDispose: (callback) => { build.onDispose(callback); return own; },
        onResolve: (constraints, callback) => { build.onResolve(constraints, async (args) => (await callback(args)) ?? undefined); return own; },
        onLoad: (constraints, callback) => { build.onLoad(constraints, async (args) => loaded(await callback({ ...args, loader: loaderOf(args.path), defer: () => ready }))); return own; },
        onBeforeParse: () => { warn(`plugin ${plugin.name}: a plugin that is compiled (\`onBeforeParse\`) is not run`); return own; },
        resolve: (name, options) => build.resolve(name, options),
        module() { throw new TypeError('module() is not supported in Bun.build() yet. Only via Bun.plugin() at runtime'); },
      };
      try { await plugin.setup(own); } catch (error) { ends.failed ??= { error }; throw error; }
      isReady();
    },
  };
}

/** `files`: modules that are in the options, by their paths. They go before the files of the disk. */
function filesPlugin(files, cwd) {
  const all = new Map(Object.entries(files).map(([name, contents]) => [path.resolve(cwd, name), contents]));
  const tries = ['', '.tsx', '.ts', '.jsx', '.js', '.mjs', '.cjs', '.json', '.css', '/index.tsx', '/index.ts', '/index.js'];
  return {
    name: 'files',
    setup(build) {
      build.onResolve({ filter: /^(?:\.{0,2}\/|[a-zA-Z]:)|^[^.]/ }, ({ path: name, resolveDir, kind }) => {
        if (!/^\.{0,2}\/|^[a-zA-Z]:/.test(name) && kind !== 'entry-point') return undefined;
        const at = path.resolve(resolveDir || cwd, name);
        const found = tries.map((end) => at + end).find((file) => all.has(file));
        return found ? { path: found } : undefined;
      });
      build.onLoad({ filter: /.*/ }, async ({ path: file }) => {
        if (!all.has(file)) return undefined;
        const contents = all.get(file);
        const text = typeof contents === 'string' ? contents : new Uint8Array(contents instanceof Blob ? await contents.arrayBuffer() : ArrayBuffer.isView(contents) ? contents.buffer.slice(contents.byteOffset, contents.byteOffset + contents.byteLength) : contents);
        return { contents: text, resolveDir: path.dirname(file), loader: loaderOf(file) === 'file' ? 'file' : loaderOf(file) };
      });
    },
  };
}

/** `external: ['./src/big.js']` is a file of the folder the program runs in, not what is written in an import. The import stays as it is written. */
const isFile = (name) => /^\.{0,2}\//.test(name) || path.isAbsolute(name);
/** A folder can have two names (a link, or a short one on Windows), and an import is looked up from the real one. */
const bothNames = (file) => {
  const whole = file.split('*')[0];
  const dir = whole.endsWith(path.sep) ? whole : path.dirname(whole);
  try { return [...new Set([file, path.join(fs.realpathSync.native(dir), file.slice(dir.length))])]; } catch { return [file]; }
};
const outsidePlugin = (files) => ({
  name: 'outside',
  setup(build) {
    const fits = (file) => files.some((one) => { const [head, tail] = one.split('*'); return tail === undefined ? file === one : file.length >= head.length + tail.length && file.startsWith(head) && file.endsWith(tail); });
    build.onResolve({ filter: /^\.{0,2}\// }, ({ path: name, resolveDir, kind }) => {
      if (kind === 'entry-point') return undefined;
      const at = path.resolve(resolveDir, name);
      return ['', '.tsx', '.ts', '.jsx', '.js', '.mjs', '.cjs', '.json'].some((ending) => fits(at + ending)) ? { path: name, external: true } : undefined;
    });
  },
});

/** `[dir]/[name]-[hash].[ext]` without the end, which esbuild's names do not have. */
const nameOf = (pattern) => pattern?.replace(/^\.\//, '').replace(/\.(?:\[ext\]|[cm]?js)$/, '');
/** `entry: 'app.mjs'`: the ending of the scripts. */
const endingOf = (pattern) => /\.[cm]?js$/.exec(pattern ?? '')?.[0];

function optionsOf(config, ends, cwd) {
  const { target = 'browser', format = 'esm', minify, naming, env, jsx, sourcemap, drop, features } = config;
  const names = typeof naming === 'string' ? { entry: naming } : naming ?? {};
  const shorten = typeof minify === 'object' ? minify : { whitespace: minify, syntax: minify, identifiers: minify };
  const isDevelopment = config.development ?? config.define?.['process.env.NODE_ENV'] === '"development"';
  const defines = {};
  if (env === 'inline' || env?.endsWith?.('*')) for (const [name, value] of Object.entries(process.env)) if (name !== 'NODE_ENV' && (env === 'inline' || name.startsWith(env.slice(0, -1))) && /^[A-Za-z_$][\w$]*$/.test(name)) defines[`process.env.${name}`] = JSON.stringify(value);
  const own = [];
  if (config.external?.some(isFile)) own.push(outsidePlugin(config.external.filter(isFile).flatMap((name) => bothNames(path.resolve(cwd, name)))));
  if (config.files) own.push(filesPlugin(config.files, cwd));
  for (const plugin of config.plugins ?? []) own.push(pluginOf(plugin, config, ends));
  own.push(dataPlugin(config.loader));
  if (target === 'browser') own.push(builtins);
  own.push({
    name: 'bun:bundle',
    setup(build) {
      build.onResolve({ filter: /^bun:bundle$/ }, () => ({ path: 'bun:bundle', namespace: 'bun-features' }));
      build.onLoad({ filter: /.*/, namespace: 'bun-features' }, () => ({ contents: `export const feature = (name) => ${JSON.stringify(features ?? [])}.includes(name);`, loader: 'js' }));
    },
  });
  const isBun = target === 'bun' || target.startsWith?.('bun-');
  return {
    absWorkingDir: cwd,
    entryPoints: config.entrypoints,
    bundle: true,
    write: false,
    metafile: true,
    logLevel: 'silent',
    outdir: config.outdir ?? '.',
    outbase: config.root,
    entryNames: nameOf(names.entry) ?? '[dir]/[name]',
    outExtension: endingOf(names.entry) && { '.js': endingOf(names.entry) },
    chunkNames: nameOf(names.chunk) ?? '[name]-[hash]',
    assetNames: nameOf(names.asset) ?? '[name]-[hash]',
    platform: target === 'browser' ? 'browser' : 'node',
    format,
    splitting: config.splitting,
    external: [...(config.external ?? []).filter((name) => !isFile(name)), ...(isBun ? ['bun', 'bun:*'] : [])],
    conditions: [...[config.conditions ?? []].flat(), ...(isBun ? ['bun'] : [])],
    packages: config.packages === 'external' ? 'external' : undefined,
    publicPath: config.publicPath,
    define: { 'process.env.NODE_ENV': JSON.stringify(isDevelopment ? 'development' : 'production'), ...config.define },
    loader: { '.js': 'jsx', ...Object.fromEntries(Object.entries(config.loader ?? {}).filter(([, loader]) => !PARSERS[loader]?.())) },
    [PLACE]: { RATHKIT_PLACE_OF: 'bun', RATHKIT_FEATURES: (features ?? []).join(), RATHKIT_DEFINES: JSON.stringify(defines) },
    sourcemap: sourcemap === true ? 'linked' : sourcemap === 'none' ? false : sourcemap,
    minifyWhitespace: !!shorten.whitespace,
    minifySyntax: !!shorten.syntax,
    minifyIdentifiers: !!shorten.identifiers,
    keepNames: shorten.keepNames,
    ignoreAnnotations: config.ignoreDCEAnnotations,
    preserveSymlinks: config.preserveSymlinks,
    treeShaking: config.treeShaking,
    banner: isBun || config.banner ? { js: [isBun ? '// @bun' : '', config.banner ?? ''].filter(Boolean).join('\n') } : undefined,
    footer: config.footer ? { js: config.footer } : undefined,
    lineLimit: config.lineLimit,
    legalComments: config.legalComments,
    allowOverwrite: config.allowOverwrite,
    drop,
    dropLabels: config.dropLabels,
    tsconfig: config.tsconfig,
    tsconfigRaw: config.tsconfigRaw,
    jsxDev: isDevelopment && jsx?.runtime !== 'classic',
    ...(jsx && { jsx: { classic: 'transform' }[jsx.runtime] ?? jsx.runtime, jsxImportSource: jsx.importSource, jsxFactory: jsx.factory, jsxFragment: jsx.fragment, jsxSideEffects: jsx.sideEffects }),
    plugins: own,
  };
}

/** The files of a build of esbuild's as Bun has them: the program first, then sheets and what was copied. */
function artifactsOf({ outputFiles, metafile }, config, cwd) {
  const dir = path.resolve(cwd, config.outdir ?? '.');
  const about = new Map(Object.entries(metafile.outputs).map(([file, one]) => [path.resolve(cwd, file), one]));
  const named = (file) => {
    if (config.outdir !== undefined) return file;
    const short = posix(path.relative(dir, file));
    return short.includes('/') ? short : `./${short}`;
  };
  const made = [];
  const same = (entry, other) => path.resolve(cwd, entry).replace(/\.\w+$/, '') === path.resolve(cwd, other).replace(/\.\w+$/, '');
  const pages = config.entrypoints.filter((entry) => /\.html?$/i.test(entry));
  const ofPage = (entry) => pages.length > 0 && !config.entrypoints.some((one) => same(one, entry)) && !Object.values(metafile.inputs).some(({ imports }) => imports.some((one) => one.kind === 'dynamic-import' && same(one.path, entry)));
  for (const { path: file, contents } of outputFiles) {
    const one = about.get(file) ?? {};
    const ext = extensionOf(file);
    const isMap = ext === 'map';
    const isScript = /^[cm]?js$/.test(ext);
    const isPage = ext === 'html' && config.entrypoints.some((entry) => /\.html?$/i.test(entry));
    // (The script of a page is an entry too.)
    const isEntry = one.entryPoint && !path.basename(file).startsWith('chunk-') && (ofPage(one.entryPoint) || config.entrypoints.some((entry) => same(entry, one.entryPoint)));
    const kind = isMap ? 'sourcemap' : isPage || (isScript && isEntry) ? 'entry-point' : isScript ? 'chunk' : 'asset';
    const source = one.entryPoint ?? config.entrypoints[0];
    const loader = isPage ? 'html' : isMap || (!isScript && ext !== 'css') ? 'file' : kind === 'chunk' && !one.entryPoint ? 'js' : loaderOf(source);
    made.push(artifact(contents, TYPES[isScript ? 'js' : ext] ?? 'application/octet-stream', { path: named(file), loader, hash: isMap ? '00000000' : /[-.]([0-9a-z]{8})\.\w+$/i.exec(file)?.[1] ?? hashOf(contents), kind, sourcemap: null, file }));
  }
  for (const one of made) if (one.kind !== 'sourcemap') one.sourcemap = made.find((map) => map.file === `${one.file}.map`) ?? null;
  // The programs in the order they were asked for, each with its map after it, then the style sheets, and then what was copied.
  const entryOf = (one) => config.entrypoints.findIndex((entry) => (extensionOf(one.file) === 'html' ? path.basename(entry) === path.basename(one.file) : about.get(one.file)?.entryPoint && same(entry, about.get(one.file).entryPoint)));
  const rank = (one) => (one.kind === 'entry-point' ? entryOf(one) : one.kind === 'chunk' ? 1e6 : extensionOf(one.file) === 'css' ? 2e6 : 3e6);
  return made.filter((one) => one.kind !== 'sourcemap').sort((a, b) => rank(a) - rank(b)).flatMap((one) => (one.sourcemap ? [one, one.sourcemap] : [one]));
}

async function failed(config, finish, logs) {
  const output = await finish({ outputs: [], success: false, logs });
  if (config.throw === false) return output;
  throw new AggregateError(logs.filter(({ level }) => level === 'error'), 'Bundle failed');
}

async function build(config) {
  const wrong = (text) => { throw new TypeError(text); };
  if (!config || typeof config !== 'object') wrong('Expected a config object to be passed to Bun.build');
  if (config.entrypoints !== undefined && !Array.isArray(config.entrypoints)) wrong('entrypoints must be an array');
  if (!config.entrypoints?.length) wrong('Expected entrypoints to be an array of strings');
  if (config.format && !['esm', 'cjs', 'iife'].includes(config.format)) wrong('format must be one of "esm", "cjs", "iife"');
  if (config.target && !/^(?:browser|node|bun(?:-.*)?)$/.test(config.target)) wrong(`Expected target to be one of 'browser', 'node', 'bun', 'macro', or 'bun-<target>', got ${config.target}`);
  if (typeof config.sourcemap === 'string' && !['none', 'linked', 'inline', 'external'].includes(config.sourcemap)) wrong('sourcemap must be one of "none", "linked", "inline", "external"');
  for (const [name, what] of Object.entries(REFUSED)) if (config[name]) throw new TypeError(`rkp: \`${name}\` of Bun.build is not carried out: Pack does not make ${what}.`);
  for (const name of UNUSED) if (config[name] !== undefined) warn(`the option "${name}" of Bun.build has no effect with Pack`);
  if (config.dts) warn('the option "dts" of Bun.build has no effect with Pack: `rkp({ entries, outdir, dts: true })` writes declaration files');
  const cwd = process.cwd();
  const ends = [];
  const finish = async (output) => { for (const end of ends) await end(output); return output; };
  let result;
  if (config.splitting && config.format && config.format !== 'esm') return failed(config, finish, [new Message({ text: 'Code splitting is currently only supported when format is set to "esm"' })]);
  try {
    result = await esbuild.build(optionsOf(config, ends, cwd));
  } catch (error) {
    if (ends.failed) throw ends.failed.error;
    if (!error?.errors) throw error;
    const logs = [...messagesOf(error.errors, 'error'), ...messagesOf(error.warnings ?? [], 'warning')];
    return failed(config, finish, logs);
  }
  const outputs = artifactsOf(result, config, cwd);
  if (config.outdir !== undefined) {
    for (const one of outputs) {
      await fs.promises.mkdir(path.dirname(one.file), { recursive: true });
      await fs.promises.writeFile(one.file, Buffer.from(await one.arrayBuffer()));
    }
  }
  for (const one of outputs) delete one.file;
  return finish({ outputs, success: true, logs: messagesOf(result.warnings, 'warning'), ...(config.metafile && { metafile: { ...result.metafile, outputs: Object.fromEntries(Object.entries(result.metafile.outputs).map(([name, one]) => [`./${config.outdir === undefined ? name : posix(path.relative(path.resolve(cwd, config.outdir), path.resolve(cwd, name)))}`, one])) } }) });
}

export const bun = { build };
