// `rkp('parcel', options)` in place of `new Parcel(options)` of `@parcel/core`: the targets are found as Parcel finds them, each is built by Pack (through
// esbuild.mjs), and the answer has the files as Parcel's bundles. Pages are read here: Pack gets their scripts and sheets. The plugins of a `.parcelrc` are
// run by parcel.mjs.
import crypto from 'node:crypto';
import fs from 'node:fs';
import { builtinModules, createRequire } from 'node:module';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { esbuild, MORE, PLACE } from './esbuild.mjs';
import { parseModule } from './host.mjs';
import { LATER, namesOf, reader, visit } from './ncc.mjs';

const posix = (name) => name.split(path.sep).join('/');
const list = (value) => [value ?? []].flat();
const isFile = (file) => { try { return fs.statSync(file).isFile(); } catch { return false; } };
const isDir = (file) => { try { return fs.statSync(file).isDirectory(); } catch { return false; } };
const hashOf = (contents) => crypto.createHash('sha256').update(contents).digest('hex').slice(0, 8);
const warned = new Set();
const warn = (text) => { if (!warned.has(text)) { warned.add(text); process.emitWarning(`rkp: ${text}`, { code: 'RATHKIT_OPTION' }); } };

// ---- errors -----------------------------------------------------------------------------------

/** The error of a build as Parcel gives it: `diagnostics` say what and where. */
export class BuildError extends Error {
  constructor(diagnostics) {
    super(diagnostics.map(({ message }) => message).join('\n'));
    this.name = 'BuildError';
    this.diagnostics = diagnostics;
  }
}
const wrong = (message, more = {}) => new BuildError([{ message, origin: '@parcel/core', ...more }]);
const atRoot = (root, file) => `./${posix(path.relative(root, file))}`;

/** What Pack said, as Parcel's diagnostics. */
function diagnosticsOf(error, root) {
  if (!error?.errors) return [{ message: error?.message ?? String(error), origin: '@parcel/core', name: error?.name, stack: error?.stack }];
  return error.errors.map(({ text, location }) => {
    const [, asked] = /^Could not resolve "([^"]*)"/.exec(text) ?? [];
    const file = location && path.resolve(root, location.file);
    return {
      message: asked === undefined ? text : `Failed to resolve '${asked}'${file ? ` from '${atRoot(root, file)}'` : ''}`,
      origin: asked === undefined ? '@parcel/transformer-js' : '@parcel/core',
      ...(file && { codeFrames: [{ filePath: file, codeHighlights: [{ start: { line: location.line, column: location.column + 1 }, end: { line: location.line, column: location.column + Math.max(location.length, 1) } }] }] }),
    };
  });
}

// ---- what the options say ---------------------------------------------------------------------

/** JSON with comments and commas at the end, as Parcel takes it. */
function readJson(file) {
  const text = fs.readFileSync(file, 'utf8');
  try {
    return JSON.parse(text.replace(/("(?:\\.|[^"\\])*")|\/\/[^\n]*|\/\*[\s\S]*?\*\//g, '$1').replace(/("(?:\\.|[^"\\])*")|,(?=\s*[}\]])/g, '$1'));
  } catch (error) { throw wrong(`${path.basename(file)}: ${error.message}`, { codeFrames: [{ filePath: file, codeHighlights: [] }] }); }
}
/** The nearest of `names` in `dir` and the folders above it, up to `top`. */
function above(dir, names, top) {
  for (let at = dir; ; at = path.dirname(at)) {
    for (const name of names) if (fs.existsSync(path.join(at, name))) return path.join(at, name);
    if (at === top || at === path.dirname(at)) return undefined;
  }
}
const LOCKS = ['package-lock.json', 'pnpm-lock.yaml', 'yarn.lock', 'bun.lock', 'bun.lockb', '.git', '.hg'];
const sharedDir = (dirs) => dirs.reduce((a, b) => {
  const [one, two] = [a.split(path.sep), b.split(path.sep)];
  const at = one.findIndex((part, i) => part !== two[i]);
  return (at < 0 ? one : one.slice(0, at)).join(path.sep) || path.sep;
});

/** The variables of `.env` files, as Parcel reads them: `NAME=value`, quotes, comments and `$OTHER`. */
function dotEnv(root, name = 'development') {
  const all = {};
  for (const file of ['.env', name === 'test' ? '' : '.env.local', `.env.${name}`, `.env.${name}.local`]) {
    if (!file || !isFile(path.join(root, file))) continue;
    const own = {};
    const text = fs.readFileSync(path.join(root, file), 'utf8').replace(/\r\n?/g, '\n');
    for (const [, key, value = ''] of text.matchAll(/^\s*(?:export\s+)?([\w.-]+)(?:\s*=\s*?|:\s+?)(\s*'(?:\\'|[^'])*'|\s*"(?:\\"|[^"])*"|\s*`(?:\\`|[^`])*`|[^#\n]+)?\s*(?:#.*)?$/gm)) {
      const plain = value.trim().replace(/^(['"`])([\s\S]*)\1$/, '$2');
      const shown = value.trim().startsWith('"') ? plain.replace(/\\n/g, '\n').replace(/\\r/g, '\r') : plain;
      own[key] = value.trim().startsWith("'") ? shown : shown.replace(/(\\)?\$(?:\{([\w]+)(?::?-([^}]*))?\}|([A-Za-z_]\w*))/g, (whole, escaped, a, otherwise, b) => (escaped ? whole.slice(1) : own[a ?? b] ?? otherwise ?? ''));
    }
    Object.assign(all, own);
  }
  return all;
}

const COMMON = { main: /\.[cm]?js$/, module: /\.m?js$/, browser: /\.[cm]?js$/, types: /\.d\.ts$/ };
const MODERN = ['last 1 Chrome version', 'last 1 Safari version', 'last 1 Firefox version', 'last 1 Edge version'];
/**
 * The browsers that queries name, each with its version, as the project's own browserslist says: what "the last version" is changes with time. For the newest
 * ones of everything, which is what Parcel takes unless it is told otherwise, nothing has to be rewritten.
 */
function browsersOf(plan, engines) {
  const queries = list(engines.browsers);
  if (queries.length === 0 || queries === MODERN || String(queries) === String(MODERN)) return undefined;
  const require = createRequire(path.join(plan.root, 'x.js'));
  const near = [() => require('browserslist'), () => createRequire(require.resolve('@parcel/core'))('browserslist'), () => createRequire(createRequire(require.resolve('parcel')).resolve('@parcel/core'))('browserslist')];
  for (const find of near) {
    let own;
    try { own = find(); } catch { continue; }
    return own(queries, { path: plan.root }).join(', ');
  }
  return queries.join(', ');
}
const isBrowser = (context) => /^(?:browser|web-worker|service-worker|worklet|electron-renderer|react-client)$/.test(context);

/** `context`, `outputFormat` and the rest of a target, with what Parcel takes where nothing is said. */
function environmentOf({ context, engines = {}, outputFormat, includeNodeModules, isLibrary = false, sourceType = 'module', ...more }) {
  context ??= engines.node && !engines.browsers ? 'node' : engines.electron && !engines.browsers ? 'electron-main' : 'browser';
  const inBrowser = isBrowser(context);
  return {
    context,
    engines: Object.keys(engines).length ? engines : inBrowser ? { browsers: MODERN } : { node: process.versions.node },
    outputFormat: outputFormat ?? (inBrowser && context !== 'electron-renderer' ? 'global' : 'commonjs'),
    includeNodeModules: includeNodeModules ?? (inBrowser && context !== 'electron-renderer'),
    isLibrary,
    sourceType,
    ...more,
    isBrowser: () => isBrowser(context),
    isNode: () => /^(?:node|electron-|react-server)/.test(context),
    isElectron: () => context.startsWith('electron-'),
    isWorker: () => /worker$/.test(context),
    isWorklet: () => context === 'worklet',
    isServer: () => context === 'node' || context === 'react-server',
    isClient: () => inBrowser,
    isIsolated: () => /worker$|^worklet$/.test(context),
    isESM: () => outputFormat === 'esmodule',
    matchesEngines: () => true,
    supports: () => true,
  };
}

const packageAbove = (dir, root) => {
  const file = above(dir, ['package.json'], root);
  return file ? { file, dir: path.dirname(file), json: readJson(file) } : { dir: process.cwd(), json: {} };
};

/** The targets for the entries of one package: those of the options, or those its package.json names. */
function targetsOf(plan, dir) {
  const { options, defaults } = plan;
  const sourceMap = (own) => (defaults.sourceMaps && own !== false ? (typeof own === 'object' ? own : {}) : undefined);
  const made = (name, given, more) => ({
    name, publicUrl: given.publicUrl ?? defaults.publicUrl, source: given.source, ...more,
    env: environmentOf({
      context: given.context, engines: given.engines ?? {}, includeNodeModules: given.includeNodeModules,
      outputFormat: given.outputFormat ?? defaults.outputFormat, isLibrary: given.isLibrary ?? defaults.isLibrary,
      shouldOptimize: defaults.shouldOptimize && given.optimize !== false, shouldScopeHoist: defaults.shouldScopeHoist && given.scopeHoist !== false, sourceMap: sourceMap(given.sourceMap), ...more.env,
    }),
  });
  if (options.targets && !Array.isArray(options.targets)) {
    return Object.entries(options.targets).map(([name, given]) => {
      if (given.distDir == null) throw wrong(`Missing distDir for target "${name}"`);
      return made(name, given, { distDir: path.resolve(given.distDir), distEntry: given.distEntry });
    });
  }
  const { dir: home, json: pkg, file } = packageAbove(dir, plan.root);
  const own = pkg.targets ?? {};
  const mode = plan.env.BROWSERSLIST_ENV ?? plan.env.NODE_ENV ?? plan.mode;
  const pick = (value) => (value && typeof value === 'object' && !Array.isArray(value) ? value[mode] ?? value.defaults : value);
  const engines = { ...pkg.engines };
  const listed = above(dir, ['browserslist', '.browserslistrc'], plan.root);
  const browsers = engines.browsers ?? pick(pkg.browserslist) ?? (listed && browserslistFile(fs.readFileSync(listed, 'utf8'), mode));
  for (const name of ['browsers', 'npm', 'pnpm', 'yarn', 'vscode']) delete engines[name];
  if (browsers) engines.browsers = browsers;
  else if (!engines.node) engines.browsers = defaults.engines?.browsers ?? MODERN;
  const forNode = pkg.browser ?? own.browser ?? (engines.node && !browsers) ? 'node' : 'browser';
  const enginesFor = (context, given = engines) => (isBrowser(context) ? { browsers: given.browsers ?? defaults.engines?.browsers ?? MODERN } : { node: given.node ?? defaults.engines?.node ?? process.versions.node, ...(given.electron && { electron: given.electron }) });
  const inferred = (given, entry) => given.outputFormat ?? defaults.outputFormat ?? (/\.mjs$/.test(entry) ? 'esmodule' : /\.cjs$/.test(entry) ? 'commonjs' : pkg.type === 'module' && /\.js$/.test(entry ?? '') ? 'esmodule' : undefined);
  const found = new Map();
  for (const [name, fits] of Object.entries(COMMON)) {
    const entry = name === 'browser' && pkg.browser && typeof pkg.browser === 'object' ? pkg.browser[pkg.name] : pkg[name];
    const given = own[name] ?? {};
    if ((typeof entry !== 'string' && !own[name]) || given === false) continue;
    if (typeof entry === 'string' && !fits.test(entry)) {
      throw wrong(`Unexpected output file type ${path.extname(entry)} in target "${name}"`, {
        codeFrames: [{ filePath: file, codeHighlights: [] }], hints: [`The "${name}" field is meant for libraries. If you meant to output a ${path.extname(entry)} file, either remove the "${name}" field or choose a different target name.`],
      });
    }
    const outputFormat = inferred(given, entry) ?? (name === 'module' ? 'esmodule' : 'commonjs');
    if (outputFormat === 'global') throw wrong(`The "global" output format is not supported in the "${name}" target.`);
    const context = given.context ?? (name === 'browser' ? 'browser' : outputFormat === 'esmodule' && (pkg.browser ?? own.browser) ? 'browser' : forNode);
    found.set(name, made(name, given, {
      distDir: typeof entry === 'string' ? path.resolve(home, path.dirname(entry)) : plan.distDir ?? path.join(home, 'dist', name), distEntry: typeof entry === 'string' ? path.basename(entry) : undefined,
      env: { context, engines: enginesFor(context, given.engines), outputFormat, isLibrary: true, includeNodeModules: given.includeNodeModules ?? false, shouldOptimize: defaults.shouldOptimize && given.optimize === true, shouldScopeHoist: true },
    }));
  }
  const others = Object.keys(own).filter((name) => !COMMON[name]);
  for (const name of others) {
    const given = own[name];
    const entry = pkg[name];
    if (entry != null && typeof entry !== 'string') throw wrong(`Invalid distPath for target "${name}"`);
    const isLibrary = given.isLibrary ?? defaults.isLibrary ?? false;
    const context = given.context ?? (engines.node && !browsers ? 'node' : 'browser');
    const usual = plan.distDir ?? path.join(home, 'dist');
    found.set(name, made(name, given, {
      distDir: given.distDir != null ? path.resolve(home, given.distDir) : entry != null ? path.resolve(home, path.dirname(entry)) : others.length > 1 ? path.join(usual, name) : usual,
      distEntry: entry != null ? path.basename(entry) : given.distEntry,
      env: { context, engines: enginesFor(context, given.engines), outputFormat: inferred(given, entry), isLibrary, shouldOptimize: defaults.shouldOptimize && (isLibrary ? given.optimize === true : given.optimize !== false) },
    }));
  }
  if (Array.isArray(options.targets)) {
    if (options.targets.length === 0) throw wrong('Targets option is an empty array');
    return options.targets.map((name) => {
      if (!found.has(name) && name === 'default') return made('default', {}, { distDir: plan.distDir ?? path.join(home, 'dist') });
      if (!found.has(name)) throw wrong(`Could not find target with name "${name}"`);
      return found.get(name);
    });
  }
  if (found.size > 0) return [...found.values()];
  return [made('default', {}, { distDir: plan.distDir ?? path.join(home, 'dist'), env: { engines: enginesFor(engines.browsers ? 'browser' : 'node') } })];
}
/** A browserslist file: one query to a line, in parts with a name in brackets. */
function browserslistFile(text, mode) {
  const parts = { defaults: [] };
  let at = ['defaults'];
  for (const line of text.split('\n').map((one) => one.replace(/#.*/, '').trim()).filter(Boolean)) {
    const [, names] = /^\[(.*)\]$/.exec(line) ?? [];
    if (names) { at = names.trim().split(/\s+/); for (const name of at) parts[name] ??= []; } else for (const name of at) parts[name].push(line);
  }
  return parts[mode] ?? (parts.defaults.length ? parts.defaults : undefined);
}

/** The entries with their targets. A folder stands for the `source` of its package.json, and a pattern for the files that fit. */
function entriesOf(plan) {
  const { options } = plan;
  const made = [];
  const add = (file, dir, only) => {
    for (const target of targetsOf(plan, dir)) if ((only === undefined || only === target.name) && !(only === undefined && target.source)) made.push({ file, target });
  };
  const take = (entry) => {
    if (isDir(entry)) {
      const pkg = isFile(path.join(entry, 'package.json')) ? readJson(path.join(entry, 'package.json')) : {};
      const sources = [...list(pkg.source).map((source) => [source]), ...Object.entries(pkg.targets ?? {}).flatMap(([name, target]) => list(target?.source).map((source) => [source, name]))];
      const allSources = sources.flatMap(([source, name]) => (/[*?{[]/.test(source) && !isFile(path.join(entry, source)) ? fs.globSync(source, { cwd: entry }).sort().map((one) => [one, name]) : [[source, name]]));
      if (allSources.length === 0) throw wrong(`Could not find entry: ${entry}`);
      for (const [source, name] of allSources) {
        const file = path.join(entry, source);
        if (!fs.existsSync(file)) throw wrong(`${posix(path.relative(process.cwd(), file))} does not exist.`, { codeFrames: [{ filePath: path.join(entry, 'package.json'), codeHighlights: [] }], hints: [] });
        add(file, entry, name);
      }
    } else if (isFile(entry)) add(entry, path.dirname(entry));
    else if (/[*?{[]/.test(entry)) fs.globSync(posix(entry)).sort().forEach((one) => take(path.resolve(one)));
    else throw wrong(`Entry ${entry} does not exist`, { origin: undefined });
  };
  for (const entry of list(options.entries)) take(path.resolve(entry));
  return made;
}

/** The plugins that a `.parcelrc` names, and those of Parcel's own that a project has installed for more kinds of files. */
const OPTIONAL = {
  '*.toml': ['@parcel/transformer-toml'], '*.{yaml,yml}': ['@parcel/transformer-yaml'], '*.{glsl,vert,frag}': ['@parcel/transformer-glsl'], '*.{gql,graphql}': ['@parcel/transformer-graphql'], '*.pug': ['@parcel/transformer-pug'],
  '*.coffee': ['@parcel/transformer-coffeescript'], '*.elm': ['@parcel/transformer-elm'], '*.vue': ['@parcel/transformer-vue'], 'template:*.vue': ['@parcel/transformer-vue'], 'script:*.vue': ['@parcel/transformer-vue'], 'style:*.vue': ['@parcel/transformer-vue'], 'custom:*.vue': ['@parcel/transformer-vue'], '*.jsonld': ['@parcel/transformer-jsonld'], '*.mdx': ['@parcel/transformer-mdx'],
};
const STYLES = { '*.{sass,scss}': ['@parcel/transformer-sass'], '*.less': ['@parcel/transformer-less'], '*.{styl,stylus}': ['@parcel/transformer-stylus'] };
function pluginsOf(plan) {
  const { options, root } = plan;
  const resolved = (name, dir) => { try { return createRequire(path.join(dir, 'x.js')).resolve(name); } catch { return undefined; } };
  const usual = (name) => /[\\/]@parcel[\\/]config-default[\\/]|^@parcel\/config-default$/.test(name);
  const own = above(root, ['.parcelrc'], root);
  const asked = [options.config, own, options.defaultConfig].find((name) => name && !usual(name));
  const file = asked && (path.isAbsolute(asked) ? asked : /^\.{1,2}\//.test(asked) ? path.resolve(root, asked) : resolved(asked, root) ?? resolved(`${asked}/index.json`, root));
  if (asked && !file) throw wrong(`Could not find config "${asked}"`);
  const rc = file ? readJson(file) : {};
  const reporters = [...list(rc.reporters).filter((name) => name !== '...' && !/^@parcel\/reporter-(?:dev-server|cli)$/.test(name)).map((name) => [name, path.dirname(file)]), ...list(options.additionalReporters).map((one) => [one.packageName, path.dirname(one.resolveFrom ?? root)])];
  const more = Object.fromEntries(Object.entries(OPTIONAL).filter(([glob, [name]]) => !rc.transformers?.[glob] && resolved(name, root)));
  // (A project may have the compiler itself: then Pack calls it.)
  const styles = Object.fromEntries(Object.entries(STYLES).filter(([glob, [name]]) => !rc.transformers?.[glob] && resolved(name, root)));
  Object.assign(more, styles);
  const any = Object.keys(more).length > 0 || Object.keys(rc).some((key) => key !== 'extends' && key !== 'reporters' && Object.keys(rc[key]).length > 0) || list(rc.extends).some((name) => !usual(name));
  return { config: any ? { ...(file && { extends: [file] }), transformers: more, reporters: [] } : undefined, compilesStyles: Object.keys(styles).length === 0, reporters, hasGlobs: list(rc.resolvers).includes('@parcel/resolver-glob') };
}

function planOf(options) {
  if (!options || typeof options !== 'object') throw new TypeError('rkp: Parcel takes an object with options');
  const mode = options.mode ?? 'development';
  const given = options.defaultTargetOptions ?? {};
  const entries = list(options.entries ?? '.').map((entry) => path.resolve(entry));
  const alone = entries.length === 1 && isDir(entries[0]);
  const entryRoot = alone ? entries[0] : sharedDir(entries.map((entry) => path.dirname(/[*?{[]/.test(entry) ? entry.slice(0, entry.search(/[*?{[]/)) + 'x' : entry)));
  const lock = above(entryRoot, LOCKS);
  const root = lock ? path.dirname(lock) : process.cwd();
  const env = { ...dotEnv(root, options.env?.NODE_ENV), ...process.env, ...options.env };
  const distDir = given.distDir != null ? path.resolve(given.distDir) : undefined;
  return {
    options, mode, entries, root, env, distDir, entryRoot,
    defaults: { ...given, shouldOptimize: given.shouldOptimize ?? mode === 'production', shouldScopeHoist: given.shouldScopeHoist ?? true, sourceMaps: given.sourceMaps ?? true, publicUrl: given.publicUrl ?? '/' },
  };
}

// ---- how the sources are read -----------------------------------------------------------------

/** What stands for a module of Node's in a browser, when the project has it installed. Those that nothing stands for are empty. */
const IN_BROWSER = {
  assert: 'assert/', buffer: 'buffer/', console: 'console-browserify', constants: 'constants-browserify', crypto: 'crypto-browserify', domain: 'domain-browser', events: 'events/', http: 'stream-http', https: 'https-browserify',
  os: 'os-browserify/browser.js', path: 'path-browserify', process: 'process/browser.js', punycode: 'punycode/', querystring: 'querystring-es3/', stream: 'stream-browserify', string_decoder: 'string_decoder/', sys: 'util/util.js',
  timers: 'timers-browserify', tty: 'tty-browserify', url: 'url/', util: 'util/util.js', vm: 'vm-browserify', zlib: 'browserify-zlib',
};
const SCRIPT = /\.(?:[cm]?[jt]s|[jt]sx|jsm|es6)$/;
const SHEET = /\.(?:css|pcss|sass|scss|less|styl|stylus)$/;
const MIME = { svg: 'image/svg+xml', png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', gif: 'image/gif', webp: 'image/webp', avif: 'image/avif', css: 'text/css', js: 'application/javascript', json: 'application/json', txt: 'text/plain', html: 'text/html', woff: 'font/woff', woff2: 'font/woff2', wasm: 'application/wasm', ttf: 'font/ttf' };
const NAMES = /^(?:url|data-url|bundle-text):/;

/** How Parcel finds and reads what Pack does not: `/src/a.js` from the project, `~/a.js` from the package, `alias`, `url:`, `bundle-text:` and `data-url:`. */
function sources(build, { asSheets = false } = {}) {
  const { plan, target, inlined, node } = build;
  const packages = new Map();
  const homeOf = (dir) => {
    if (!packages.has(dir)) packages.set(dir, packageAbove(dir, plan.root));
    return packages.get(dir);
  };
  return {
    name: 'parcel sources',
    setup(own) {
      const endings = ['', '.ts', '.tsx', '.mjs', '.js', '.jsx', '.cjs', '.json', '/index.ts', '/index.tsx', '/index.js'];
      const fileAt = (file) => endings.map((ending) => file + ending).find(isFile);
      const found = (name, dir) => {
        if (/^\/(?!\/)/.test(name)) return fileAt(path.join(plan.root, name)) ?? (path.isAbsolute(name) ? fileAt(name) : undefined);
        if (name.startsWith('~')) return fileAt(path.join(homeOf(dir).dir, name.slice(1)));
        return undefined;
      };
      own.onResolve({ filter: NAMES }, async ({ path: asked, resolveDir, importer, kind }) => {
        const [, how, name] = /^([\w-]+):([^]*)$/.exec(asked);
        const at = found(name, resolveDir);
        const answer = at ? { path: at } : await own.resolve(name, { resolveDir, importer, kind });
        return answer.errors?.length ? { errors: [{ text: `Could not resolve "${asked}"` }] } : { path: answer.path.split('?')[0], namespace: `parcel-${how}` };
      });
      own.onLoad({ filter: /.*/, namespace: 'parcel-url' }, async ({ path: file }) => {
        const { contents, ending } = await compiled(build, file);
        const name = build.emit(path.basename(file).replace(/\.[^.]+$/, ending), contents, file);
        return { contents: build.isBeside ? `export default new URL(${JSON.stringify(name)}, import.meta.url).href;` : `export default ${JSON.stringify(build.publicUrl + name)};`, loader: 'js', watchFiles: [file] };
      });
      own.onLoad({ filter: /.*/, namespace: 'parcel-data-url' }, async ({ path: file }) => {
        const { contents, ending } = await compiled(build, file);
        const type = MIME[ending.slice(1)] ?? 'application/octet-stream';
        const isText = type.startsWith('text/') || /svg|json|javascript/.test(type);
        return { contents: `export default ${JSON.stringify(isText ? `data:${type},${encodeURIComponent(contents.toString())}` : `data:${type};base64,${contents.toString('base64')}`)};`, loader: 'js', watchFiles: [file] };
      });
      own.onLoad({ filter: /.*/, namespace: 'parcel-bundle-text' }, async ({ path: file }) => ({ contents: `export default ${JSON.stringify((await compiled(build, file)).contents.toString())};`, loader: 'js', watchFiles: [file] }));
      own.onResolve({ filter: /^[~/]/ }, ({ path: name, resolveDir, kind }) => {
        if (kind === 'entry-point') return undefined;
        const [plain] = name.split('?');
        const at = found(plain, resolveDir);
        return at ? { path: at } : undefined;
      });
      const { json: pkg, dir: home } = homeOf(plan.entryRoot);
      for (const [from, to] of Object.entries(pkg.alias ?? {})) {
        if (/[*]/.test(from)) { warn(`the alias "${from}" in package.json has a pattern, which Pack does not read`); continue; }
        own.onResolve({ filter: new RegExp(`^${from.replace(/[^\w]/g, '\\$&')}(?:/|$)`) }, async ({ path: name, resolveDir, importer, kind, pluginData }) => {
          if (pluginData === 'alias' || kind === 'entry-point') return undefined;
          if (to === false) return { path: 'empty', namespace: 'parcel-empty' };
          if (to?.global) return { path: to.global, namespace: 'parcel-global' };
          const next = to + name.slice(from.length);
          const at = /^\.{0,2}\//.test(next) ? fileAt(path.join(home, next)) : found(next, resolveDir);
          return at ? { path: at } : own.resolve(next, { resolveDir, importer, kind, pluginData: 'alias' });
        });
      }
      own.onLoad({ filter: /.*/, namespace: 'parcel-empty' }, () => ({ contents: '', loader: 'js' }));
      own.onLoad({ filter: /.*/, namespace: 'parcel-global' }, ({ path: name }) => ({ contents: `module.exports = ${name};`, loader: 'js' }));
      if (!node) {
        const names = builtinModules.filter((name) => !name.startsWith('_'));
        own.onResolve({ filter: new RegExp(`^(?:node:)?(?:${names.map((name) => name.replaceAll('/', '\\/')).join('|')})$`) }, async ({ path: asked, resolveDir, importer, kind, pluginData }) => {
          if (pluginData === 'builtin') return undefined;
          const name = asked.replace(/^node:/, '');
          if (name === 'fs' && importer) build.readsFiles.add(importer);
          // (A package of that name that is installed goes first.)
          for (const one of [...(asked === name ? [`${name}/`] : []), IN_BROWSER[name]].filter(Boolean)) {
            const answer = await own.resolve(one, { resolveDir, importer, kind, pluginData: 'builtin' }).catch(() => undefined);
            if (answer?.path && !answer.errors?.length && !answer.external) return { path: answer.path };
          }
          if (IN_BROWSER[name]) return { errors: [{ text: `Could not resolve "${asked}"`, notes: [{ text: `Install "${IN_BROWSER[name].split('/')[0]}", which stands for it in a browser.` }] }] };
          return { path: 'empty', namespace: 'parcel-empty' };
        });
        // `fs.readFileSync(path.join(__dirname, 'a.txt'), 'utf8')` is the text, in a browser.
        if (!plan.babel) for (const file of inlined) own.onLoad({ filter: new RegExp(`^${file.replace(/[^\w]/g, '\\$&')}$`) }, () => ({ contents: withFiles(file, build), loader: languageOf(file) }));
      }
      const { babel } = plan;
      if (babel) own.onLoad({ filter: SCRIPT }, async ({ path: file }) => {
        if (/[\\/]node_modules[\\/]/.test(file) || build.parts.has(file) || !isFile(file)) return undefined;
        try { return { contents: await babel(build.inlined.has(file) ? withFiles(file, build) : fs.readFileSync(file, 'utf8'), file), loader: languageOf(file) }; } catch (error) {
          const [{ message, codeFrames: [{ codeHighlights: [at] }] = [{ codeHighlights: [] }] }] = error.diagnostics ?? [{ message: error.message }];
          return { errors: [{ text: message, location: at && { file, line: at.start.line, column: at.start.column - 1, length: 1 } }] };
        }
      });
      for (const [file, { contents, dir, loader }] of build.parts) {
        own.onResolve({ filter: new RegExp(`${path.basename(file).replace(/[^\w]/g, '\\$&')}$`) }, ({ path: name, kind }) => (kind === 'entry-point' && path.basename(name) === path.basename(file) ? { path: file } : undefined));
        own.onLoad({ filter: new RegExp(`${path.basename(file).replace(/[^\w]/g, '\\$&')}$`) }, () => ({ contents, resolveDir: dir, loader }));
      }
      if (asSheets || !target.env.includeNodeModules || typeof target.env.includeNodeModules !== 'object') return;
      const only = target.env.includeNodeModules;
      own.onResolve({ filter: /^[^./~#]/ }, ({ path: name, kind }) => {
        if (kind === 'entry-point' || /^[a-z]:[\\/]/i.test(name)) return undefined;
        const pkgName = name.split('/').slice(0, name.startsWith('@') ? 2 : 1).join('/');
        return (Array.isArray(only) ? only.includes(pkgName) : only[pkgName] !== false) ? undefined : { path: name, external: true };
      });
    },
  };
}

/** (JSX may be in any file that is not TypeScript.) */
const languageOf = (file) => { const ending = path.extname(file).slice(1); return /^[cm]?ts$/.test(ending) ? 'ts' : ending === 'tsx' ? 'tsx' : 'jsx'; };
/**
 * Babel, where the project has a configuration for it, and Flow's types where it depends on `flow-bin`: what Parcel looks for by itself. Answers a
 * function for the text of a file, or nothing.
 */
function babelOf(plan) {
  const { json: pkg } = packageAbove(plan.entryRoot, plan.root);
  const own = pkg.babel || above(plan.entryRoot, ['.babelrc', ...['.babelrc', 'babel.config'].flatMap((name) => ['js', 'json', 'cjs', 'mjs', 'cts'].map((ending) => `${name}.${ending}`))], plan.root);
  const hasFlow = !own && ['dependencies', 'devDependencies', 'peerDependencies'].some((kind) => pkg[kind]?.['flow-bin']);
  if (!own && !hasFlow) return undefined;
  const places = [path.join(plan.root, 'x.js'), near(plan, '@parcel/transformer-babel')];
  const find = (name) => { for (const place of places) { try { return createRequire(place).resolve(name); } catch {} } throw wrong(`Could not resolve module "${name}" from "${plan.root}"`, { hints: [`Install "${name}" in the project.`] }); };
  const babel = find('@babel/core');
  const flow = hasFlow ? [find('@babel/plugin-transform-flow-strip-types')] : [];
  return async (source, file) => {
    const { default: all } = await import(pathToFileURL(babel).href);
    const language = languageOf(file);
    try {
      const made = await (all?.transformAsync ? all : await import(pathToFileURL(babel).href)).transformAsync(source, {
        cwd: plan.root, root: plan.root, filename: file, babelrc: !hasFlow, configFile: hasFlow ? false : undefined, plugins: flow, sourceMaps: 'inline', compact: false, sourceType: 'unambiguous', envName: plan.env.BABEL_ENV ?? plan.env.NODE_ENV ?? plan.mode,
        parserOpts: { allowReturnOutsideFunction: true, plugins: [...(language.startsWith('ts') ? ['typescript'] : []), ...(language === 'ts' ? [] : ['jsx'])] },
        caller: { name: 'parcel', version: '2.16.4', supportsStaticESM: true, supportsDynamicImport: true, supportsTopLevelAwait: true, supportsExportNamespaceFrom: true },
      });
      return made?.code ?? source;
    } catch (error) {
      const start = error.loc && { line: error.loc.line, column: error.loc.column + 1 };
      throw wrong(error.message, { origin: '@parcel/transformer-babel', codeFrames: [{ filePath: file, codeHighlights: start ? [{ start, end: start }] : [] }] });
    }
  };
}
/** The text of a file, with the files it reads by their place written into it. */
function withFiles(file, build) {
  const source = fs.readFileSync(file, 'utf8');
  let tree;
  try { tree = parseModule(source, { lang: languageOf(file) }); } catch { return source; }
  const names = namesOf(tree);
  const known = reader(file, names);
  const edits = [];
  visit(tree, (node) => {
    if (node.type !== 'CallExpression' || node.arguments.length === 0) return undefined;
    const { callee } = node;
    const isRead = callee.type === 'Identifier' ? names.moduleOf(callee.name)?.from === 'fs' && names.moduleOf(callee.name).name === 'readFileSync'
      : callee.type === 'MemberExpression' && !callee.computed && callee.property.name === 'readFileSync' && (callee.object.type === 'Identifier' ? names.moduleOf(callee.object.name)?.from === 'fs' : callee.object.type === 'CallExpression' && callee.object.callee.name === 'require' && /^(?:node:)?fs$/.test(callee.object.arguments[0]?.value));
    if (!isRead) return undefined;
    const at = known(node.arguments[0])?.text;
    const given = node.arguments[1];
    const encoding = given?.type === 'Literal' ? given.value : given?.type === 'ObjectExpression' ? given.properties.find((one) => one.key?.name === 'encoding')?.value.value : undefined;
    if (at === undefined || at.includes(LATER) || !isFile(at)) return undefined;
    const contents = fs.readFileSync(at);
    build.read.add(at);
    edits.push([node.start, node.end, encoding ? JSON.stringify(contents.toString(encoding)) : `Buffer.from(${JSON.stringify(contents.toString('base64'))}, 'base64')`]);
    return false;
  });
  let text = source;
  for (const [start, end, by] of edits.sort((a, b) => b[0] - a[0])) text = text.slice(0, start) + by + text.slice(end);
  return text;
}

/** A file as one that stands alone: a script with all it needs, a sheet, or the bytes. */
async function compiled(build, file) {
  const isSheet = SHEET.test(file);
  if (!isSheet && !SCRIPT.test(file)) return { contents: fs.readFileSync(file), ending: path.extname(file) };
  const inner = { ...build, parts: new Map(), isPart: true };
  const { outputFiles, metafile } = await esbuild.build({ ...optionsFor(inner, { entries: [{ in: file, out: 'part' }], format: 'iife', splitting: false }), sourcemap: false });
  for (const name of Object.keys(metafile.inputs)) build.read.add(path.resolve(build.plan.root, name));
  const main = outputFiles.find((one) => one.path.endsWith(isSheet ? '.css' : '.js'));
  for (const one of outputFiles) if (one !== main && !/\.(?:js|css)$/.test(one.path)) build.made.set(path.basename(one.path), { contents: Buffer.from(one.contents) });
  return { contents: Buffer.from(main?.contents ?? ''), ending: isSheet ? '.css' : '.js' };
}

// ---- pages ------------------------------------------------------------------------------------

const PAGE = /\.x?html?$/i;
const isLocal = (address) => address !== '' && !/^(?:[a-z][\w+.-]*:|\/\/|#|\{\{)/i.test(address);
/** The attributes of a tag that name a file: of the page, or another page. */
const WITH_FILES = { img: ['src', 'srcset'], source: ['src', 'srcset'], video: ['src', 'poster'], audio: ['src'], track: ['src'], embed: ['src'], object: ['data'], link: ['href', 'imagesrcset'], a: ['href'], area: ['href'], iframe: ['src'], image: ['href', 'xlink:href'], use: ['href', 'xlink:href'], input: ['src'], meta: ['content'], amp: [] };
const META = /^(?:og:(?:image|audio|video)(?::secure_url|:url)?|twitter:(?:image|player:stream)|msapplication-(?:square\d+x\d+|wide\d+x\d+)?logo|msapplication-TileImage|vk:image)$/i;

/** The tags of a page and where each attribute is. What is between `<script>` and its end, and in a comment, holds no tags. */
function tagsOf(html) {
  const tags = [];
  const start = /<!--[\s\S]*?-->|<([a-z][\w:-]*)((?:[^>"']|"[^"]*"|'[^']*')*)>/gi;
  for (let match; (match = start.exec(html)); ) {
    if (match[1] === undefined) continue;
    const name = match[1].toLowerCase();
    const from = match.index + 1 + match[1].length;
    const attributes = {};
    for (const one of match[2].matchAll(/([^\s=/]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"']+)))?/g)) {
      const value = one[2] ?? one[3] ?? one[4];
      const at = from + one.index + one[0].length - (one[2] !== undefined || one[3] !== undefined ? 1 : 0) - (value?.length ?? 0);
      attributes[one[1].toLowerCase()] ??= { value: (value ?? '').replaceAll('&amp;', '&'), start: at, end: at + (value?.length ?? 0), from: from + one.index, to: from + one.index + one[0].length, bare: one[4] !== undefined };
    }
    const tag = { name, attributes, start: match.index, end: start.lastIndex };
    if (/^(?:script|style)$/.test(name)) {
      const close = html.toLowerCase().indexOf(`</${name}`, tag.end);
      tag.body = { start: tag.end, end: close < 0 ? html.length : close };
      tag.close = close < 0 ? html.length : html.indexOf('>', close) + 1;
      start.lastIndex = tag.close;
    }
    tags.push(tag);
  }
  return tags;
}

/** The place of a package that came with Parcel, where the project has it. */
const near = (plan, name) => {
  const require = createRequire(path.join(plan.root, 'x.js'));
  for (const from of ['@parcel/config-default', 'parcel']) { try { return createRequire(require.resolve(from)).resolve(name); } catch {} }
  return path.join(plan.root, 'x.js');
};
/** PostHTML with what the project says for it. */
async function posthtml(file, html, plan) {
  const config = above(path.dirname(file), ['.posthtmlrc', '.posthtmlrc.js', '.posthtmlrc.cjs', '.posthtmlrc.mjs', 'posthtml.config.js', 'posthtml.config.cjs', 'posthtml.config.mjs'], plan.root);
  if (!config) return html;
  const require = createRequire(config);
  const given = /\.[cm]?js$/.test(config) ? await import(pathToFileURL(config).href).then((all) => all.default ?? all) : readJson(config);
  const plugins = Array.isArray(given.plugins) ? given.plugins : Object.entries(given.plugins ?? {}).map(([name, options]) => (require(name).default ?? require(name))({ root: path.dirname(file), ...options }));
  let run;
  try { run = [require, createRequire(near(plan, '@parcel/transformer-posthtml'))].map((find) => { try { return find('posthtml'); } catch { return undefined; } }).find(Boolean); } catch {} if (!run) { throw wrong(`${path.basename(config)}: "posthtml" is not installed`, { codeFrames: [{ filePath: config, codeHighlights: [] }] }); }
  return (await (run.default ?? run)(plugins).process(html, { ...given, plugins: undefined, sync: false })).html;
}

/** Reads the pages among the entries, and those that they link: what each asks for, and the scripts and sheets that Pack has to build. */
async function readPages(build, files) {
  const { plan } = build;
  const pages = [];
  const seen = new Map();
  const waiting = [...files.map((file) => ({ file, stable: true }))];
  const pageAt = (file, stable) => {
    if (!seen.has(file)) { seen.set(file, { file, stable }); waiting.push(seen.get(file)); }
    return seen.get(file);
  };
  for (const one of waiting) seen.set(one.file, one);
  while (waiting.length > 0) {
    const page = waiting.shift();
    const html = await posthtml(page.file, fs.readFileSync(page.file, 'utf8'), plan);
    build.read.add(page.file);
    const dir = path.dirname(page.file);
    const tags = tagsOf(html);
    const isScript = (tag) => tag.name === 'script' && /^(?:|module|text\/javascript|application\/javascript|text\/(?:jsx|babel|typescript))$/i.test(tag.attributes.type?.value ?? '');
    const at = (address) => {
      const [, plain] = /^([^?#]*)/.exec(address);
      let name = plain;
      try { name = decodeURIComponent(plain); } catch {}
      const file = name.startsWith('/') ? path.join(plan.root, name) : name.startsWith('~') ? path.join(packageAbove(dir, plan.root).dir, name.slice(1)) : path.resolve(dir, name.replace(/^npm:/, ''));
      if (/^npm:/.test(plain)) return createRequire(page.file).resolve(name.slice(4));
      if (isFile(file)) return file;
      throw Object.assign(wrong(`Failed to resolve '${address}' from '${atRoot(plan.root, page.file)}'`, { codeFrames: [{ filePath: page.file, codeHighlights: [] }] }), { missing: true });
    };
    Object.assign(page, { html, edits: [], scripts: [], sheets: [], later: [] });
    const replace = (start, end, text) => page.edits.push([start, end, text]);
    const quoted = (attribute, value) => { const text = value.replaceAll('&', '&amp;').replaceAll('"', '&quot;'); return attribute.bare && !/[\s"'=<>`]/.test(text) ? text : attribute.bare ? `"${text}"` : text; };
    for (const tag of tags) {
      const { attributes } = tag;
      if (tag.name === 'script') {
        const src = attributes.src?.value;
        const isModule = /^module$/i.test(attributes.type?.value ?? '');
        if (src !== undefined) {
          if (isScript(tag) && isLocal(src.replace(/^npm:/, './'))) page.scripts.push({ tag, file: at(src), isModule });
        } else if (isModule && html.slice(tag.body.start, tag.body.end).trim()) {
          const name = path.join(dir, `${path.basename(page.file)}.${build.parts.size}.inline.js`);
          build.parts.set(name, { contents: html.slice(tag.body.start, tag.body.end), dir, loader: 'tsx' });
          page.scripts.push({ tag, file: name, isModule, inline: true });
        }
      } else if (tag.name === 'style') {
        const contents = html.slice(tag.body.start, tag.body.end);
        const lang = /(?:^|\/)(scss|sass|less|styl)$/.exec(attributes.lang?.value ?? attributes.type?.value ?? '')?.[1] ?? 'css';
        if (lang === 'css' && !/@import|url\(|@tailwind|@apply/.test(contents)) continue;
        const name = path.join(dir, `${path.basename(page.file)}.${build.parts.size}.inline.${lang}`);
        build.parts.set(name, { contents, dir, loader: 'css' });
        page.sheets.push({ tag, file: name, inline: true });
      } else if (tag.name === 'link' && /\bstylesheet\b/i.test(attributes.rel?.value ?? '') && attributes.href && isLocal(attributes.href.value)) page.sheets.push({ tag, file: at(attributes.href.value) });
      else {
        for (const name of WITH_FILES[tag.name] ?? []) {
          const attribute = attributes[name];
          if (!attribute?.value || (tag.name === 'meta' && !META.test(attributes.property?.value ?? attributes.name?.value ?? ''))) continue;
          if (tag.name === 'link' && /\b(?:canonical|alternate|preconnect|dns-prefetch|next|prev|author|license)\b/i.test(attributes.rel?.value ?? '') && !/\.(?:xml|rss|atom|x?html?)$/i.test(attribute.value)) continue;
          const address = (value) => {
            if (!isLocal(value)) return () => value;
            const [, plain, rest] = /^([^?#]*)([^]*)$/.exec(value);
            // (A link to a place that is no file is one of the site's.)
            if (/^(?:a|area)$/.test(tag.name) && !(plain !== '' && path.extname(plain) && (() => { try { return at(value); } catch (error) { if (PAGE.test(plain)) throw error; return false; } })())) return () => value;
            const file = at(value);
            if (/[?&](?:as|width|height|quality)=/.test(rest)) warn(`"${value}": Pack does not change pictures. The file is taken as it is`);
            if (PAGE.test(file)) { const other = pageAt(file, tag.name !== 'iframe'); return () => build.publicUrl + build.nameOfPage(other) + rest.replace(/^\?[^#]*/, ''); }
            return () => build.publicUrl + build.asset(file) + rest.replace(/^\?[^#]*/, '');
          };
          if (/srcset$/.test(name)) {
            const parts = attribute.value.split(/,\s+|,(?=\S+\s)/).map((part) => part.trim()).filter(Boolean).map((part) => { const [value, ...size] = part.split(/\s+/); return [address(value), size.join(' ')]; });
            page.later.push(() => replace(attribute.start, attribute.end, quoted(attribute, parts.map(([make, size]) => `${make()}${size && ` ${size}`}`).join(', '))));
          } else {
            const make = address(attribute.value);
            page.later.push(() => { const value = make(); if (value !== attribute.value) replace(attribute.start, attribute.end, quoted(attribute, value)); });
          }
        }
      }
    }
    page.quoted = quoted;
    page.replace = replace;
    pages.push(page);
  }
  return pages;
}

/** Puts the files that were built in a page. */
function finishPage(build, page, built) {
  const { publicUrl } = build;
  const url = (name) => publicUrl + name;
  const linked = new Set();
  const loaded = new Set();
  const addedSheets = [];
  for (const { tag, file, inline } of page.sheets) {
    const sheet = built.sheetOf(file);
    if (inline) page.replace(tag.body.start, tag.body.end, `${sheet ? built.textOf(sheet).replace(/\/\*# sourceMappingURL=.*?\*\/\s*$/, '').trim() : ''}`);
    else if (sheet && !linked.has(sheet)) { linked.add(sheet); page.replace(tag.attributes.href.start, tag.attributes.href.end, page.quoted(tag.attributes.href, url(sheet))); } else page.replace(tag.start, tag.end, '');
    if (!inline && tag.attributes.integrity) page.replace(tag.attributes.integrity.from, tag.attributes.integrity.to, '');
    if (inline) for (const name of ['lang', 'type']) if (/scss|sass|less|styl/.test(tag.attributes[name]?.value)) page.replace(tag.attributes[name].from, tag.attributes[name].to, '');
  }
  for (const { tag, file, inline, isModule } of page.scripts) {
    const script = built.scriptOf(file, isModule);
    const before = script ? built.neededBy(script) : [];
    for (const sheet of script ? built.sheetsOf(script) : []) if (!linked.has(sheet)) { linked.add(sheet); addedSheets.push(`<link rel="stylesheet" href="${url(sheet)}">`); }
    if (!script || (!inline && loaded.has(script))) { page.replace(tag.start, tag.close, ''); continue; }
    loaded.add(script);
    // (Scripts that are no modules do not load what they share: the page does.)
    const attributes = ['defer', 'async'].filter((name) => tag.attributes[name]).map((name) => ` ${name}`).join('');
    const shared = isModule && build.modules ? '' : before.filter((name) => !loaded.has(name) && loaded.add(name)).map((name) => `<script src="${url(name)}"${isModule ? ' defer' : attributes}></script>`).join('');
    const asModule = isModule && build.modules;
    const extra = [];
    if (shared) extra.push([tag.start, tag.start, shared]);
    if (inline) extra.push([tag.body.start, tag.body.end, built.textOf(script, true).replace(/\/\/# sourceMappingURL=.*\s*$/, '').trim().replace(/<\/script/gi, '<\\/script')]);
    else extra.push([tag.attributes.src.start, tag.attributes.src.end, page.quoted(tag.attributes.src, url(script))]);
    if (tag.attributes.type && !asModule) extra.push([tag.attributes.type.from, tag.attributes.type.to, isModule && !inline ? 'defer' : '']);
    for (const one of extra) page.replace(...one);
  }
  for (const make of page.later) make();
  let { html } = page;
  if (addedSheets.length > 0) {
    const [end] = [/<\/head\s*>/i.exec(html)?.index, /<body[\s>]/i.exec(html)?.index, page.scripts[0]?.tag.start, 0].filter((at) => at !== undefined);
    page.edits.push([end, end, addedSheets.join('')]);
  }
  for (const [start, stop, text] of page.edits.map((edit, i) => [...edit, i]).sort((a, b) => b[0] - a[0] || b[1] - a[1] || b[3] - a[3])) html = html.slice(0, start) + text + html.slice(stop);
  return build.target.env.shouldOptimize ? shorter(html) : html;
}
/** A page without comments, and without the space between its tags where that is not shown. */
const shorter = (html) => {
  const kept = [];
  const keep = (text) => `\0${kept.push(text) - 1}\0`;
  // (Three parts at a time: what is between, an element or a comment as it is, and the name of the element.)
  const parts = html.split(/(<(script|style|pre|textarea)\b[\s\S]*?<\/\2\s*>|<!--[\s\S]*?-->)/i);
  const isNote = (part) => part.startsWith('<!--') && !/^<!--(?:\[if|#)/.test(part);
  return parts.map((part, i) => (i % 3 === 0 ? part : i % 3 === 2 || isNote(part) ? '' : keep(part))).join('').replace(/[ \t\r\n]+/g, ' ')
    .replace(/\s*(<\/?(?:!doctype|html|head|body|meta|link|title|base|div|p|ul|ol|li|main|section|header|footer|nav|article|aside|h[1-6]|table|tr|td|th|thead|tbody|form|br|hr)\b(?:[^>"']|"[^"]*"|'[^']*')*>)\s*/gi, '$1')
    .replace(/\0(\d+)\0\s*(?=\0)/g, '\0$1\0').replace(/\0(\d+)\0/g, (_, at) => kept[at]).trim();
};

// ---- a build ----------------------------------------------------------------------------------

/** The values that `process.env.NAME` has in a program for browsers, as the project's `@parcel/transformer-js` says. */
function definesOf(build) {
  if (build.node) return {};
  const { inlineEnvironment = true } = packageAbove(build.plan.entryRoot, build.plan.root).json['@parcel/transformer-js'] ?? {};
  const all = Object.entries(build.plan.env).filter(([name]) => /^[A-Za-z_$][\w$]*$/.test(name) && !name.startsWith('npm_'));
  const fits = Array.isArray(inlineEnvironment) ? ([name]) => inlineEnvironment.some((glob) => path.matchesGlob(name, glob)) : ([name]) => inlineEnvironment || name === 'NODE_ENV';
  return { 'process.env': '{}', 'process.env.NODE_ENV': 'undefined', 'process.browser': 'true', 'module.hot': 'undefined', ...Object.fromEntries(all.filter(fits).map(([name, value]) => [`process.env.${name}`, JSON.stringify(String(value))])) };
}

function optionsFor(build, { entries, format, splitting = true, names, whole = false }) {
  const { plan, target, node } = build;
  const { env } = target;
  const browsers = node ? undefined : browsersOf(plan, env.engines);
  const conditions = [plan.mode === 'production' ? 'production' : 'development', ...(env.isElectron() ? ['electron'] : []), ...(env.isWorker() ? ['worker'] : [])];
  const jsx = jsxOf(plan);
  const isVersion = /\d+(?:\.\d+)*/.exec(String(env.engines.node ?? ''));
  return {
    absWorkingDir: plan.root,
    entryPoints: entries,
    outdir: target.distDir,
    bundle: !whole,
    write: false,
    metafile: true,
    logLevel: 'silent',
    format,
    splitting: splitting && format !== 'cjs' && !whole ? true : undefined,
    platform: node ? 'node' : 'browser',
    target: node && isVersion ? `node${isVersion[0]}` : undefined,
    entryNames: names,
    chunkNames: '[name].[hash]',
    assetNames: '[name].[hash]',
    publicPath: build.isBeside ? undefined : build.publicUrl,
    define: node ? undefined : { 'process.env': '{}' },
    minify: env.shouldOptimize || undefined,
    sourcemap: env.sourceMap && !build.isPart ? (env.sourceMap.inline ? 'inline' : 'linked') : undefined,
    sourcesContent: env.sourceMap?.inlineSources ?? true,
    legalComments: 'none',
    charset: 'utf8',
    packages: env.includeNodeModules === false && !whole ? 'external' : undefined,
    conditions,
    mainFields: node ? ['source', 'module', 'main'].slice(1) : ['browser', 'module', 'main'],
    ...jsx,
    jsxDev: (plan.mode === 'development' && jsx.jsx !== 'transform') || undefined,
    loader: { '.js': 'jsx' },
    plugins: [sources(build)],
    [PLACE]: { RATHKIT_PLACE_OF: 'bun', RATHKIT_DEFINES: JSON.stringify(build.defines) },
    [MORE]: { scripts: true, config: { ...build.parcel, styles: { compiled: plan.plugins.compilesStyles }, loadsSheets: !node && !target.env.isLibrary && !whole }, args: [...(browsers ? ['--browserslist', browsers] : ['--target=esnext']), ...(format === 'iife' ? ['--chunk-global', `rkpChunks_${hashOf(`${plan.root}:${entries.map((entry) => entry.in).join()}`)}`] : [])] },
  };
}

/** What JSX becomes, by the library that the project depends on: React since 17 (and 16.14) and Preact since 10.5 have functions for it that are imported by themselves. */
function jsxOf(plan) {
  const { json: pkg, dir } = packageAbove(plan.entryRoot, plan.root);
  const all = { ...pkg.dependencies, ...pkg.devDependencies, ...pkg.peerDependencies };
  const [name, factory, fragment, since, from] = [['react', 'React.createElement', 'React.Fragment', [17, 0], 'react'], ['preact', 'h', 'Fragment', [10, 5], 'preact'], ['nervjs', 'Nerv.createElement'], ['hyperapp', 'h']].find(([one]) => all[one]) ?? [];
  const config = above(plan.entryRoot, ['tsconfig.json'], plan.root);
  const given = config ? /"(?:jsxFactory|jsxImportSource)"\s*:|"jsx"\s*:\s*"react-jsx/.test(fs.readFileSync(config, 'utf8')) : false;
  if (given) return {};
  const classic = { jsx: 'transform', jsxFactory: factory, jsxFragment: fragment };
  if (!since) return classic;
  let version = /\d+(?:\.\d+)?/.exec(all[name])?.[0];
  // (`workspace:*`, `latest` and the like: what is installed.)
  if (!version) { try { ({ version } = readJson(createRequire(path.join(dir, 'x.js')).resolve(`${name}/package.json`))); } catch { version = '999'; } }
  const [major, minor = 0] = version.split('.').map(Number);
  return (name === 'react' && major === 16 && minor >= 14) || major > since[0] || (major === since[0] && minor >= since[1]) ? { jsx: 'automatic', jsxImportSource: from } : classic;
}

const COMMON_NAMES = new Set(['index', 'src', 'lib']);
/** What a file that gets a hash is called: `src/index.js` after the folder above. */
function plainName(file) {
  let name = path.basename(file, path.extname(file)).replace(/\.\d+\.inline$/, '').replace(/\.x?html?$/, '');
  for (let at = file; COMMON_NAMES.has(name) && path.dirname(at) !== at; ) { at = path.dirname(at); name = path.basename(at).replace(/^\./, ''); }
  return name || 'bundle';
}

/** Builds the entries of one target. */
async function buildTarget(plan, target, files) {
  const made = new Map();
  const node = target.env.isNode();
  const publicUrl = target.publicUrl.endsWith('/') ? target.publicUrl : `${target.publicUrl}/`;
  const byContents = new Map();
  const build = {
    plan, target, node, publicUrl, made, isBeside: node || target.env.isLibrary, parts: new Map(), read: new Set(), readsFiles: new Set(), inlined: new Set(), parcel: plan.plugins.config && { parcel: plan.plugins.config },
    // (Old browsers have no modules.)
    modules: !/\bie\s|\bie_mob|op_mini/i.test(list(target.env.engines.browsers).join()),
    emit(name, contents, from) {
      const hash = hashOf(contents);
      const key = `${path.extname(name)}:${hash}`;
      if (!byContents.has(key)) {
        const full = `${plainName(name)}.${hash}${path.extname(name)}`;
        byContents.set(key, full);
        made.set(full, { contents, from });
      }
      return byContents.get(key);
    },
    asset(file) {
      build.read.add(file);
      if (/\.webmanifest$/.test(file)) return build.emit(path.basename(file), Buffer.from(JSON.stringify(manifest(build, file))), file);
      return build.emit(path.basename(file), fs.readFileSync(file), file);
    },
    nameOfPage: (page) => (page.stable ? stableName(page.file) : `${plainName(page.file)}.${hashOf(page.html)}.html`),
  };
  build.defines = definesOf(build);
  const main = files[0];
  const stableName = (file) => {
    if (target.distEntry !== undefined && file === main) return target.distEntry;
    const name = posix(path.relative(plan.entryRoot, file)).replaceAll('../', 'up_/');
    return PAGE.test(name) ? name.replace(/\.[^./]+$/, '.html') : name;
  };
  const isCode = (file) => SCRIPT.test(file) || SHEET.test(file) || /\.(?:json|vue|svelte|mdx|coffee|elm)$/.test(file);
  const pages = await readPages(build, files.filter((file) => PAGE.test(file)));
  const metas = [];
  const run = async (options) => {
    for (;;) {
      build.readsFiles.clear();
      const result = await esbuild.build(optionsFor(build, options));
      for (const name of Object.keys(result.metafile.inputs)) build.read.add(path.resolve(plan.root, name));
      // What a browser cannot read from a disk is written into the program: that takes another build, of the files that ask for it.
      const more = [...build.readsFiles].filter((file) => !build.inlined.has(file) && isFile(file) && /\breadFileSync\b/.test(fs.readFileSync(file, 'utf8')));
      if (more.length === 0) { metas.push({ ...result, ...options }); return; }
      for (const file of more) build.inlined.add(file);
    }
  };
  const format = { esmodule: 'esm', commonjs: 'cjs', global: 'iife' }[target.env.outputFormat];
  const own = files.filter((file) => isCode(file));
  if (own.length > 0) {
    const ending = target.distEntry && path.extname(target.distEntry);
    const entries = own.map((file) => ({ in: file, out: stableName(file).replace(/\.[^./]+$/, '') }));
    if (target.name === 'types') await declarations(build, own);
    else {
      // (A page that loads one of several plain scripts does not know what it shares with the others, so each has all it needs.)
      await Promise.all((format === 'iife' ? entries.map((entry) => [entry]) : [entries]).map((some) => run({ entries: some, format })));
      if (ending && !/^\.(?:js|css)$/.test(ending)) metas.at(-1).ending = { from: entries[0].out, to: ending };
    }
  }
  for (const file of files.filter((one) => !isCode(one) && !PAGE.test(one))) { made.set(stableName(file), { contents: fs.readFileSync(file), from: file, entry: true }); build.read.add(file); }
  const scripts = pages.flatMap((page) => page.scripts);
  const sheets = pages.flatMap((page) => page.sheets);
  const point = (all) => [...new Set(all.map(({ file }) => file))].map((file) => ({ in: file, out: `${plainName(file)}${build.parts.has(file) ? `-${hashOf(file).slice(0, 4)}` : ''}` }));
  const apart = (entries) => { const seen = new Map(); return entries.map((entry) => { const at = (seen.get(entry.out) ?? 0) + 1; seen.set(entry.out, at); return at === 1 ? entry : { ...entry, out: `${entry.out}-${at}` }; }); };
  const modules = scripts.filter((one) => one.isModule && build.modules);
  const classic = scripts.filter((one) => !one.isModule || !build.modules);
  // What a script that is no module declares is global, so one that loads nothing stays as it is written.
  const isPlain = ({ in: file }) => {
    if (classic.some((one) => one.file === file && one.isModule)) return false;
    const source = fs.readFileSync(file, 'utf8');
    if (!/\b(?:import|export|require)\b/.test(source)) return true;
    let tree;
    try { tree = parseModule(source, { lang: languageOf(file) }); } catch { return false; }
    const at = tree.body.find(({ type }) => /^(?:Import|Export)/.test(type));
    if (at) {
      const before = source.slice(0, at.start).split('\n');
      const start = { line: before.length, column: before.at(-1).length + 1 };
      throw wrong('Browser scripts cannot have imports or exports.', { origin: '@parcel/transformer-js', codeFrames: [{ filePath: file, codeHighlights: [{ start, end: start }] }], hints: ['Add the type="module" attribute to the <script> tag.'] });
    }
    let loads = false;
    visit(tree, (node) => { loads ||= node.type === 'ImportExpression' || (node.type === 'CallExpression' && node.callee.type === 'Identifier' && node.callee.name === 'require'); });
    return !loads;
  };
  const all = apart(point(classic));
  const plain = all.filter(isPlain);
  const loading = all.filter((entry) => !plain.includes(entry));
  await Promise.all([
    modules.length > 0 && run({ entries: apart(point(modules)), format: 'esm', names: '[name].[hash]', role: 'module' }),
    ...plain.map((entry) => run({ entries: [entry], format: undefined, whole: true, names: '[name].[hash]', role: 'classic' })),
    loading.length > 0 && run({ entries: loading, format: 'iife', names: '[name].[hash]', role: 'classic' }),
    // (Each has all that it imports: the page may have another sheet between.)
    ...apart(point(sheets)).map((entry) => run({ entries: [entry], format: 'esm', names: '[name].[hash]', role: 'sheet' })),
  ]);
  const bundles = new Map();
  const nameIn = (file) => posix(path.relative(target.distDir, file));
  for (const { metafile, outputFiles, role, ending } of metas) {
    const info = new Map(Object.entries(metafile.outputs).map(([name, one]) => [nameIn(path.resolve(plan.root, name)), one]));
    const rename = (name) => (ending && name.startsWith(`${ending.from}.js`) ? name.replace(`${ending.from}.js`, ending.from + ending.to) : name);
    for (const { path: file, contents } of outputFiles) {
      const name = nameIn(file);
      const about = info.get(name);
      let text = Buffer.from(contents);
      if (ending && rename(name) !== name) text = Buffer.from(text.toString().replace(`sourceMappingURL=${path.posix.basename(name)}.map`, `sourceMappingURL=${path.posix.basename(rename(name))}.map`));
      // (A map is written beside its file, and the address of it may have a place of its own.)
      if (target.env.sourceMap?.sourceRoot !== undefined && name.endsWith('.map')) text = Buffer.from(JSON.stringify({ ...JSON.parse(text), sourceRoot: target.env.sourceMap.sourceRoot }));
      const imports = (about?.imports ?? []).filter((one) => !one.external).map((one) => ({ ...one, name: nameIn(path.resolve(plan.root, one.path)) }));
      made.set(rename(name), { contents: text, about, imports, role, entryFile: about?.entryPoint && path.resolve(plan.root, about.entryPoint), sheet: about?.cssBundle && nameIn(path.resolve(plan.root, about.cssBundle)) });
      bundles.set(name, made.get(rename(name)));
    }
  }
  const neededBy = (name, found = new Set()) => {
    for (const one of made.get(name)?.imports ?? []) if (one.kind === 'import-statement' && /\.[cm]?js$/.test(one.name) && !found.has(one.name)) { neededBy(one.name, found); found.add(one.name); }
    return [...found];
  };
  const fileOf = (file, role, fits) => [...made].find(([name, one]) => one.role === role && one.entryFile === file && fits.test(name))?.[0];
  const used = new Set();
  const built = {
    scriptOf: (file, isModule) => fileOf(file, isModule && build.modules ? 'module' : 'classic', /\.js$/),
    sheetOf: (file) => fileOf(file, 'sheet', /\.css$/),
    neededBy,
    sheetsOf: (name) => [...new Set([...neededBy(name), name].map((one) => made.get(one)?.sheet).filter((sheet) => made.has(sheet)))],
    textOf(name, isScript) {
      used.add(name);
      let text = made.get(name).contents.toString();
      // (A script in the page is where the page is.)
      if (isScript) for (const one of made.get(name).imports) text = text.replaceAll(`"./${one.name}"`, `"${publicUrl}${one.name}"`).replaceAll(`'./${one.name}'`, `'${publicUrl}${one.name}'`);
      return text;
    },
  };
  // (A picture that a script or a sheet has too is one file.)
  for (const [name, one] of made) if (one.about && !/\.(?:[cm]?js|css|map)$/.test(name)) byContents.set(`${path.extname(name)}:${hashOf(one.contents)}`, name);
  for (const page of pages) made.set(build.nameOfPage(page), { contents: Buffer.from(finishPage(build, page, built)), from: page.file, entryFile: page.file, page: true, entry: page.stable });
  for (const name of used) { made.delete(name); made.delete(`${name}.map`); }
  return { target, made, read: build.read, files };
}

/** A web manifest, with the files it names. */
function manifest(build, file) {
  const own = readJson(file);
  const take = (all) => { for (const one of all ?? []) if (one.src && isLocal(one.src)) one.src = build.publicUrl + build.asset(one.src.startsWith('/') ? path.join(build.plan.root, one.src) : path.resolve(path.dirname(file), one.src)); };
  take(own.icons);
  take(own.screenshots);
  for (const shortcut of own.shortcuts ?? []) take(shortcut.icons);
  return own;
}

/** `types` of package.json: the declarations of the entry in one file. */
async function declarations(build, [file]) {
  const { plan, target } = build;
  const dir = fs.mkdtempSync(path.join(fs.realpathSync.native((await import('node:os')).tmpdir()), 'rathkit-types-'));
  try {
    const { spawnSync } = await import('node:child_process');
    const { status, stderr } = spawnSync(process.env.RATHKIT_EXE, ['bundle', `index=${file}`, '--outdir', dir, '--dts-bundle', '--no-config', '--packages', 'external'], { cwd: plan.root, encoding: 'utf8', env: { ...process.env, RATHKIT_APP: '' } });
    const name = fs.readdirSync(dir).find((one) => /\.d\.[cm]?ts$/.test(one));
    if (status !== 0 || !name) throw wrong(stderr.trim() || 'no declarations were written', { origin: '@parcel/transformer-typescript-types' });
    build.made.set(target.distEntry ?? 'index.d.ts', { contents: fs.readFileSync(path.join(dir, name)), from: file, entryFile: file, entry: true });
    build.read.add(file);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
}

// ---- the answer -------------------------------------------------------------------------------

const idOf = (text) => crypto.createHash('sha256').update(text).digest('hex').slice(0, 16);
const typeOf = (file) => path.extname(file).slice(1).replace(/^[cm]?[jt]sx?$/, 'js').replace(/^(?:scss|sass|less|styl|stylus|pcss)$/, 'css');

/** The files that were written, as the graph of bundles that plugins and programs read. */
function graphOf(plan, results, time) {
  const assets = new Map();
  const assetOf = (file, env) => {
    if (!assets.has(file)) {
      let contents;
      const read = () => (contents ??= isFile(file) ? fs.readFileSync(file) : Buffer.alloc(0));
      assets.set(file, {
        id: idOf(posix(path.relative(plan.root, file))), filePath: file, type: typeOf(file), env, query: new URLSearchParams(), meta: {}, pipeline: null, sideEffects: true, isSource: !/[\\/]node_modules[\\/]/.test(file), bundleBehavior: null, isBundleSplittable: true, uniqueKey: null,
        symbols: new Map(), stats: { get size() { return read().length; }, time: 0 }, fs, getCode: async () => read().toString(), getBuffer: async () => read(), getStream: () => fs.createReadStream(file), getMap: async () => null, getMapBuffer: async () => null, getDependencies: () => [], getAST: async () => null,
      });
    }
    return assets.get(file);
  };
  const bundles = [];
  for (const { target, made, files } of results) {
    const group = new Map();
    for (const [name, one] of made) {
      if (name.endsWith('.map')) continue;
      const main = one.entryFile ?? one.from ?? (one.about && !/\.[cm]?js$/.test(name) ? Object.keys(one.about.inputs).map((file) => path.resolve(plan.root, file))[0] : undefined);
      const inside = one.about ? Object.keys(one.about.inputs).map((file) => path.resolve(plan.root, file)).filter((file) => !/[<>\0]/.test(file)) : main ? [main] : [];
      const type = /\.d\.[cm]?ts$/.test(name) ? 'ts' : typeOf(name);
      const isEntry = !!one.entry || (!one.role && !!main && files.includes(main) && !!one.about);
      const hash = /\.([0-9a-zA-Z]{8})\.\w+$/.exec(name)?.[1];
      const bundle = {
        id: idOf(`${target.name}:${name}`), publicId: idOf(name).slice(0, 5), type, env: target.env, target: { name: target.name, distDir: target.distDir, distEntry: target.distEntry, publicUrl: target.publicUrl, env: target.env, loc: null },
        name, displayName: isEntry || !hash ? name : name.replace(hash, '[hash]'), filePath: path.join(target.distDir, name), needsStableName: isEntry, bundleBehavior: type === 'html' || (!one.about && !isEntry) ? 'isolated' : null, isSplittable: true, hashReference: hash ?? '', isInline: false,
        stats: { size: one.contents.length, time }, files: [],
        getEntryAssets: () => (main ? [assetOf(main, target.env)] : []), getMainEntry: () => (main ? assetOf(main, target.env) : null), hasAsset: (asset) => inside.includes(asset.filePath), hasDependency: () => false,
        traverseAssets: (visitor) => { for (const file of inside) (visitor.enter ?? visitor)(assetOf(file, target.env), undefined, { stop() {}, skipChildren() {} }); },
        traverse: (visitor) => { for (const file of inside) (visitor.enter ?? visitor)({ type: 'asset', value: assetOf(file, target.env) }, undefined, { stop() {}, skipChildren() {} }); },
      };
      bundle.files.push({ filePath: bundle.filePath, stats: bundle.stats });
      if (made.has(`${name}.map`)) bundle.files.push({ filePath: `${bundle.filePath}.map`, stats: { size: made.get(`${name}.map`).contents.length, time: 0 } });
      group.set(name, { bundle, one });
    }
    for (const { bundle, one } of group.values()) {
      bundle.children = (one.imports ?? []).filter(({ name }) => group.has(name)).map(({ name, kind }) => ({ kind, bundle: group.get(name).bundle }));
      if (group.has(one.sheet)) bundle.children.push({ kind: 'sheet', bundle: group.get(one.sheet).bundle });
      if (one.page) { const html = one.contents.toString(); bundle.children = [...group.values()].filter((other) => other.bundle !== bundle && html.includes(other.bundle.name)).map((other) => ({ kind: 'page', bundle: other.bundle })); }
      bundles.push(bundle);
    }
  }
  // (Pages first, then the programs, and then what they load.)
  const rank = (bundle) => (bundle.type === 'html' ? 0 : bundle.needsStableName ? 1 : 2);
  bundles.sort((a, b) => rank(a) - rank(b));
  const parents = (bundle) => bundles.filter((one) => one.children.some((child) => child.bundle === bundle));
  const reached = (bundle, kinds) => { const found = new Set(); const add = (one) => { for (const child of one.children) if (kinds(child.kind) && !found.has(child.bundle)) { found.add(child.bundle); add(child.bundle); } }; add(bundle); return [...found]; };
  const groupOf = (bundle) => ({ target: bundle.target, entryAssetId: bundle.getMainEntry()?.id ?? bundle.id, bundle });
  const graph = {
    getBundles: () => [...bundles],
    getEntryBundles: () => bundles.filter((bundle) => bundle.needsStableName),
    getChildBundles: (bundle) => bundle.children.map((child) => child.bundle),
    getParentBundles: parents,
    getReferencedBundles: (bundle) => reached(bundle, (kind) => kind !== 'dynamic-import'),
    getReferencingBundles: parents,
    getBundleGroupsContainingBundle: (bundle) => [groupOf(bundle)],
    getBundlesInBundleGroup: ({ bundle }) => [bundle, ...reached(bundle, (kind) => kind === 'import-statement' || kind === 'sheet')],
    getParentBundlesOfBundleGroup: ({ bundle }) => parents(bundle),
    isEntryBundleGroup: ({ bundle }) => bundle.needsStableName,
    traverseBundles: (visitor, start) => { const seen = new Set(); const go = (bundle) => { if (seen.has(bundle)) return; seen.add(bundle); (visitor.enter ?? visitor)(bundle, undefined, { stop() {}, skipChildren() {} }); bundle.children.forEach((child) => go(child.bundle)); }; (start ? [start] : bundles.filter((bundle) => bundle.needsStableName)).forEach(go); },
    traverse: (visitor) => { for (const asset of assets.values()) (visitor.enter ?? visitor)({ type: 'asset', value: asset }, undefined, { stop() {}, skipChildren() {} }); },
    getAssetById: (id) => [...assets.values()].find((asset) => asset.id === id) ?? null,
    getAssetPublicId: (asset) => asset.id.slice(0, 5),
    getBundlesWithAsset: (asset) => bundles.filter((bundle) => bundle.hasAsset(asset)),
    hasParentBundleOfType: (bundle, type) => parents(bundle).some((parent) => parent.type === type),
    getEntryRoot: () => plan.entryRoot,
    getDependencies: () => [], getIncomingDependencies: () => [], getUsedSymbols: () => new Set(), getExportedSymbols: () => [], getSymbolResolution: () => null, isDependencySkipped: () => false, isAssetReferenced: () => true, isAssetReachableFromBundle: () => true,
  };
  return { graph, assets: () => { for (const bundle of bundles) bundle.traverseAssets(() => {}); return assets; } };
}

/** The reporters that the project or the program adds, each called with every event. */
async function reportersOf(plan) {
  const all = [];
  for (const [name, dir] of plan.plugins.reporters) {
    const file = createRequire(path.join(dir, 'x.js')).resolve(name);
    const own = await import(pathToFileURL(file).href);
    const plugin = [own.default?.default, own.default, own].map((one) => one?.[Symbol.for('parcel-plugin-config')]).find(Boolean);
    if (!plugin) throw wrong(`Plugin ${name} is not a valid Parcel plugin, should export an instance of a Parcel plugin ex. "export default new Reporter({ ... })".`);
    all.push({ name, plugin });
  }
  return all;
}
const loggerOf = (name) => { const say = (level) => (given) => { for (const one of list(given)) console[level](`${name}: ${typeof one === 'string' ? one : one.message}`); }; return { verbose() {}, info: say('log'), log: say('log'), warn: say('warn'), error: say('error') }; };
const files = {
  readFile: fs.promises.readFile, readFileSync: fs.readFileSync, writeFile: fs.promises.writeFile, stat: fs.promises.stat, statSync: fs.statSync, readdir: fs.promises.readdir, readdirSync: fs.readdirSync, exists: async (file) => fs.existsSync(file), existsSync: fs.existsSync, realpath: fs.promises.realpath, realpathSync: fs.realpathSync,
  mkdirp: (dir) => fs.promises.mkdir(dir, { recursive: true }), rimraf: (dir) => fs.promises.rm(dir, { recursive: true, force: true }), unlink: fs.promises.unlink, copyFile: fs.promises.copyFile, createReadStream: fs.createReadStream, createWriteStream: fs.createWriteStream, cwd: () => process.cwd(), chdir: (dir) => process.chdir(dir),
};

export class Parcel {
  #given;
  #plan;
  #reporters;
  #read = new Map();
  isProfiling = false;

  constructor(options) {
    this.#given = options;
    // (What is no object of options is said at once; the rest when it is built, as Parcel does.)
    if (!options || typeof options !== 'object') throw new TypeError('rkp: Parcel takes an object with options');
    for (const name of ['workerFarm', 'cache', 'packageManager', 'inputFS', 'outputFS', 'shouldProfile', 'shouldTrace']) if (name !== 'workerFarm' && options[name]) warn(`the option "${name}" of Parcel has no effect with Pack`);
    if (options.shouldBuildLazily) warn('the option "shouldBuildLazily" of Parcel has no effect with Pack: everything is built');
  }

  async #report(event) {
    const { mode, root, env, defaults, options } = this.#plan ?? { mode: 'development', root: process.cwd(), env: {}, defaults: {}, options: this.#given };
    const given = { mode, projectRoot: root, env, logLevel: options.logLevel ?? 'info', inputFS: files, outputFS: files, cacheDir: path.join(root, '.parcel-cache'), entryRoot: this.#plan?.entryRoot, hmrOptions: options.hmrOptions ?? null, serveOptions: options.serveOptions ?? false, shouldBuildLazily: false, shouldAutoInstall: false, shouldContentHash: true, detailedReport: options.detailedReport, defaultTargetOptions: defaults, packageManager: {}, parcelVersion: '2.16.4', instanceId: 'rathkit' };
    for (const { name, plugin } of this.#reporters ?? []) await plugin.report?.({ event, options: given, logger: loggerOf(name), tracer: { enabled: false, createMeasurement: () => null } });
  }

  /** One build of every target. Answers the event for it, and does not throw for what is wrong in the sources. */
  async #build() {
    const start = Date.now();
    const read = new Map();
    try {
      const plan = planOf(this.#given);
      plan.plugins = pluginsOf(plan);
      plan.babel = babelOf(plan);
      this.#plan = plan;
      this.#reporters ??= await reportersOf(plan);
      await this.#report({ type: 'buildStart' });
      await this.#report({ type: 'buildProgress', phase: 'building' });
      const groups = new Map();
      for (const { file, target } of entriesOf(plan)) {
        const key = `${target.name}:${target.distDir}`;
        if (!groups.has(key)) groups.set(key, { target, files: [] });
        groups.get(key).files.push(file);
      }
      const results = [];
      for (const one of await Promise.allSettled([...groups.values()].map((group) => buildTarget(plan, group.target, group.files)))) {
        if (one.status === 'rejected') throw one.reason;
        results.push(one.value);
      }
      const places = new Map();
      for (const { target, made } of results) for (const [name, { contents }] of made) {
        const file = path.join(target.distDir, name);
        if (places.has(file) && !places.get(file).equals(contents)) throw wrong(`Bundles must have unique filePaths: ${posix(path.relative(plan.root, file))} is written twice`);
        places.set(file, contents);
      }
      await Promise.all([...places].map(async ([file, contents]) => { await fs.promises.mkdir(path.dirname(file), { recursive: true }); await fs.promises.writeFile(file, contents); }));
      for (const result of results) for (const file of result.read) if (isFile(file)) read.set(file, fs.statSync(file).mtimeMs);
      const buildTime = Date.now() - start;
      const { graph, assets } = graphOf(plan, results, buildTime);
      const before = this.#read;
      const changedAssets = new Map([...assets()].filter(([file]) => before.get(file) !== read.get(file)).map(([, asset]) => [asset.id, asset]));
      this.#read = read;
      const event = { type: 'buildSuccess', changedAssets, bundleGraph: graph, buildTime, requestBundle: async () => event, unstable_requestStats: {} };
      await this.#report(event);
      return event;
    } catch (error) {
      // (A file that several programs have is wrong in each of them.)
      const diagnostics = [...new Map((error instanceof BuildError ? error.diagnostics : diagnosticsOf(error, this.#plan?.root ?? process.cwd())).map((one) => [JSON.stringify(one), one])).values()];
      const event = { type: 'buildFailure', diagnostics, unstable_requestStats: {} };
      await this.#report(event);
      // (A file that was wrong is looked at too, and so is everything of the build before.)
      for (const frame of diagnostics.flatMap((one) => one.codeFrames ?? [])) if (frame.filePath && isFile(frame.filePath)) read.set(frame.filePath, 0);
      this.#read = new Map([...this.#read, ...read]);
      return event;
    }
  }

  async run() {
    const event = await this.#build();
    if (event.type === 'buildFailure') throw new BuildError(event.diagnostics);
    return event;
  }

  /** Builds now and when a file has changed; `call` hears of each build. With `serveOptions` the files are served too. */
  async watch(call = () => {}) {
    let over = false;
    let running = Promise.resolve();
    let timer;
    const stamps = () => { const all = new Map(); for (const file of this.#read.keys()) { try { all.set(file, fs.statSync(file).mtimeMs); } catch { all.set(file, -1); } } return all; };
    let before = new Map();
    const build = async () => {
      const event = await this.#build();
      before = stamps();
      if (over) return;
      served?.built(event);
      try { await call(null, event); } catch (error) { queueMicrotask(() => { throw error; }); }
    };
    const look = async () => {
      const now = stamps();
      if ([...now].some(([file, time]) => before.has(file) && before.get(file) !== time)) { running = build(); await running; }
      if (!over) timer = setTimeout(look, 100);
    };
    const served = this.#given.serveOptions ? await (await import('./parcel-server.mjs')).serve(this.#given, () => this.#plan) : null;
    running = build().then(() => this.#report({ type: 'watchStart' })).then(() => { if (!over) timer = setTimeout(look, 100); });
    return {
      unsubscribe: async () => {
        over = true;
        clearTimeout(timer);
        await running;
        clearTimeout(timer);
        await served?.close();
        await this.#report({ type: 'watchEnd' });
      },
    };
  }

  async startProfiling() { this.isProfiling = true; }
  async stopProfiling() { this.isProfiling = false; }
  async takeHeapSnapshot() {}
}

/** Parcel's workers, which Pack does not need: what is asked of them by programs is to end. */
export const createWorkerFarm = () => ({ end: async () => {}, options: {} });
export const parcel = (options) => new Parcel(options);
