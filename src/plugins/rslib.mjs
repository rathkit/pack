// ---- Rslib -----------------------------------------------------------------------------
// An `rslib.config.*` describes libraries: each is a build of its own, which is what options of this program say (its format, whether modules keep
// their files, what stays outside). The configuration Rslib makes for Rspack is read for the rules and plugins of its Rsbuild plugins only.

const RSLIB_CONFIG = /^rslib\.config\./;

async function rslibCore(file) {
  const core = await packageOf('@rslib/core', file);
  const { content } = await core.loadConfig({ cwd: root, path: file, envMode: cli.mode || 'production' });
  return { core, content };
}

/** A setting of a library: its own, or the one of the whole configuration. */
const rslibSetting = (content, lib) => (name) => {
  const read = (object) => name.split('.').reduce((value, key) => value?.[key], object);
  return read(lib) ?? read(content);
};

/** The files below the folder that `patterns` name (`src/**`, `!src/*.test.ts`). */
function rslibFiles(patterns) {
  const walk = (dir) => fs.readdirSync(dir, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1))
    .flatMap((item) => (item.isDirectory() ? (item.name === 'node_modules' || item.name.startsWith('.git') ? [] : walk(path.join(dir, item.name))) : [path.join(dir, item.name)]));
  const wanted = [], left = [];
  for (const pattern of patterns) (pattern.startsWith('!') ? left : wanted).push(pattern.replace(/^!/, '').replace(/^\.\//, ''));
  const tests = (list) => list.map((pattern) => globOf(/[*?{]/.test(pattern) ? pattern : `${pattern.replace(/\/$/, '')}{,/**}`));
  const [inside, outside] = [tests(wanted), tests(left)];
  const top = new Set(wanted.map((pattern) => pattern.split(/[*?{]/)[0].replace(/[^/]*$/, '')));
  return [...new Set([...top].flatMap((dir) => (fs.existsSync(path.join(root, dir)) ? walk(path.join(root, dir)) : [])))]
    .map((file) => path.relative(root, file).split(path.sep).join('/'))
    .filter((file) => inside.some((glob) => glob.test(file)) && !outside.some((glob) => glob.test(file)));
}

/** Around a CommonJS bundle: one that works as a module of CommonJS or AMD, and as a script that sets a global (UMD). */
function umdAround(name, externals) {
  const names = JSON.stringify(Object.keys(externals));
  const globals = Object.values(externals).map((global) => `root${toArray(global).map((part) => `[${JSON.stringify(part)}]`).join('')}`).join(', ');
  return {
    banner: `(function (root, factory) {
  var names = ${names};
  function make(given) { var module = { exports: {} }; factory(module, module.exports, function (name) { var at = names.indexOf(name); if (at < 0) throw new Error("Cannot find module '" + name + "'"); return given[at]; }); return module.exports; }
  if (typeof exports === "object" && typeof module !== "undefined") factory(module, exports, require);
  else if (typeof define === "function" && define.amd) define(names, function () { return make(arguments); });
  else ${name ? `root[${JSON.stringify(name)}] = ` : ''}make([${globals}]);
})(typeof globalThis !== "undefined" ? globalThis : typeof self !== "undefined" ? self : this, function (module, exports, require) {`,
    footer: '});',
  };
}

/** The command line for library number `index`. */
function rslibCommand(content, index) {
  const lib = content.lib[index];
  const setting = rslibSetting(content, lib);
  const args = [];
  const format = setting('format') ?? 'esm';
  if (!['esm', 'cjs', 'umd', 'iife'].includes(format)) throw new Error(`Rslib's format "${format}" is not supported`);
  const whole = setting('bundle') ?? true;
  const manifest = fs.existsSync(path.join(root, 'package.json')) ? JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8')) : {};
  // What the library is made of.
  const isScript = (file) => /\.(?:[cm]?[jt]sx?|vue|svelte)$/.test(file) && !/\.d\.[cm]?ts$/.test(file);
  const given = setting('source.entry');
  const listed = Object.entries(typeof given === 'string' || Array.isArray(given) ? { index: given } : given ?? {}).map(([name, value]) => [name, toArray(typeof value === 'object' && !Array.isArray(value) ? value.import : value)]);
  if (whole) {
    const found = ['ts', 'tsx', 'js', 'jsx', 'mts', 'mjs', 'cts', 'cjs'].map((ext) => `src/index.${ext}`).find((file) => fs.existsSync(path.join(root, file)));
    const entries = listed.length > 0 ? listed : found ? [['index', [found]]] : [];
    if (entries.length === 0) throw new Error('The library has no entry: src/index.* is missing, and the config names none');
    for (const [name, files] of entries) args.push(`${name}=${files.at(-1)}`);
  } else {
    const patterns = listed.length > 0 ? listed.flatMap(([, files]) => files) : ['src/**'];
    const files = rslibFiles(patterns).filter(isScript);
    if (files.length === 0) throw new Error(`The library has no files (${patterns.join(', ')})`);
    args.push(...files, '--preserve-modules', '--css-imports', '--module-names=short');
    if (toArray(setting('tools.swc') ?? []).some((options) => options?.jsc?.transform?.react?.runtime === 'preserve')) args.push('--jsx=preserve');
    const base = setting('outBase');
    if (base) args.push(`--preserve-modules-root=${base}`);
  }
  // What stays outside: the packages that who installs the library installs too, and all others when modules keep their files.
  const externals = {};
  for (const item of toArray(setting('output.externals') ?? [])) {
    if (typeof item === 'string') externals[item] = item;
    else if (item && typeof item === 'object' && !(item instanceof RegExp)) {
      // (`{ root: 'React', commonjs: 'react', … }`: a script's global, and the names for each kind of module, which are the package's.)
      for (const [name, value] of Object.entries(item)) externals[name] = value && typeof value === 'object' && !Array.isArray(value) ? value.root ?? name : value === true ? name : value;
    }
    else throw new Error('output.externals of an Rslib config: only names and objects are supported');
  }
  const auto = setting('autoExternal') ?? (format === 'esm' || format === 'cjs');
  if (auto) for (const kind of ['dependencies', 'optionalDependencies', 'peerDependencies', 'devDependencies']) {
    if (typeof auto === 'object' ? auto[kind] ?? kind !== 'devDependencies' : kind !== 'devDependencies') for (const name of Object.keys(manifest[kind] ?? {})) externals[name] ??= name;
  }
  const browser = setting('output.target') === 'web';
  if (!whole) args.push('--packages=external');
  for (const [name, global] of Object.entries(externals)) {
    args.push(`--external:${name}`);
    if (format === 'iife') args.push(`--global:${name}=${toArray(global).join('.')}`);
  }
  // The form of it.
  args.push('--format', format === 'umd' ? 'cjs' : format);
  if (format === 'esm' && whole) args.push('--splitting');
  if (format === 'iife' && setting('globalName')) args.push(`--global-name=${setting('globalName')}`);
  if (browser) args.push('--platform-browser', '--define:process.env.NODE_ENV=process.env.NODE_ENV');
  const syntax = setting('syntax');
  if (syntax !== undefined && syntax !== 'esnext') args.push(`--target=${toArray(syntax).join(',')}`);
  const minify = setting('output.minify');
  if (minify === true || (minify && typeof minify === 'object' && minify.js !== false)) args.push('--minify');
  const map = setting('output.sourceMap');
  if (map === true || map?.js) args.push(map?.js === 'inline-source-map' ? '--sourcemap=inline' : '--sourcemap');
  if (setting('dts')) args.push('--dts');
  const umd = format === 'umd' ? umdAround(setting('umdName'), Object.fromEntries(Object.entries(externals))) : {};
  for (const where of ['banner', 'footer']) {
    const text = setting(where) ?? {};
    const js = [where === 'banner' ? text.js : umd.footer, where === 'banner' ? umd.banner : text.js].filter(Boolean).join('\n');
    if (js) args.push(`--${where}:js=${js}`);
    if (text.css) args.push(`--${where}:css=${text.css}`);
  }
  // Where it goes. (As Rslib's `autoExtension`: the extension that Node takes for the format in this package.)
  const named = setting('output.filename.js');
  const extension = typeof named === 'string' ? path.extname(named) : setting('autoExtension') === false ? '.js'
    : format === 'esm' ? (manifest.type === 'module' ? '.js' : '.mjs') : format === 'cjs' ? (manifest.type === 'module' ? '.cjs' : '.js') : '.js';
  if (extension !== '.js') args.push(`--out-extension:.js=${extension}`);
  if (whole) args.push(`--entry-names=${typeof named === 'string' ? named.slice(0, -extension.length || undefined).replace(/\[(?:contenthash|chunkhash|hash)(:\d+)?\]/g, '[hash$1]') : '[name]'}`);
  const dist = setting('output.distPath');
  args.push('--outdir', path.resolve(root, typeof dist === 'string' ? dist : dist?.root ?? 'dist'));
  return args;
}

const rslibUnused = (content) => ['redirect', 'externalHelpers', 'shims', 'exe', 'wasm'].filter((name) => content.lib.some((lib) => rslibSetting(content, lib)(name)));
/** What a library is called: `esm`, or `esm0` and `esm1` when there are two of the format. */
function rslibId(content, index) {
  const formatOf = (lib) => lib.format ?? content.format ?? 'esm';
  const format = formatOf(content.lib[index]);
  const alike = content.lib.filter((lib) => formatOf(lib) === format);
  return content.lib[index].id ?? (alike.length === 1 ? format : `${format}${alike.indexOf(content.lib[index])}`);
}

/** Ends `init` for an Rslib config: nothing is built by this program itself, `buildApp` runs a build for each library. */
async function resolveRslib(file) {
  const { content } = await rslibCore(file);
  if (!Array.isArray(content.lib) || content.lib.length === 0) throw new Error('The config has no libraries (`lib`)');
  for (const name of rslibUnused(content)) log('warn', `The setting "${name}" of Rslib is not used`);
  const named = content.lib.map((lib, index) => ({ index, id: rslibId(content, index), args: rslibCommand(content, index) }));
  app = { rslib: named };
  return { plugins: [], hooks: {}, define: [], input: [] };
}

async function buildRslib() {
  // (Beside each other: what they print is shown one after the other.)
  const waiting = [...app.rslib];
  const results = [];
  const worker = async () => {
    for (let lib; (lib = waiting.shift()); ) {
      let output = '';
      const child = spawn(process.env.RATHKIT_EXE, ['bundle', ...lib.args, '--config', configPath, '--mode', cli.mode || 'production'], { cwd: root, stdio: ['ignore', 'pipe', 'pipe'], env: { ...process.env, RATHKIT_RSLIB: String(lib.index) } });
      for (const stream of [child.stdout, child.stderr]) stream.setEncoding('utf8').on('data', (text) => (output += text));
      const code = await new Promise((resolve, reject) => child.once('error', reject).once('close', resolve));
      results[lib.index] = { ...lib, code, output };
    }
  };
  await Promise.all([1, 2, 3, 4].map(worker));
  for (const { id, output } of results) process.stderr.write(`${results.length > 1 ? `${id}:\n` : ''}${output}`);
  const failed = results.filter(({ code }) => code !== 0).map(({ id }) => id);
  if (failed.length > 0) throw new Error(`the build of ${failed.length > 1 ? 'the libraries' : 'the library'} ${failed.join(', ')} failed`);
}

/** The configuration for the build of one library: the rules and plugins that Rsbuild's plugins make. */
async function rslibConfig(file, index) {
  const { core, content } = await rslibCore(file);
  return rslibConfigOf(core, content, index, root, cli.mode);
}

async function rslibConfigOf(core, content, index, root, mode) {
  // (Asked for as one bundle without types: for a library that keeps the files of its modules, Rslib adds loaders and hooks that rewrite the finished
  // files, which this program writes as they should be.)
  const lib = content.lib[index];
  const { bundle: _bundle, dts: _dts, ...shared } = content;
  const entry = rslibCommand(content, index).find((arg) => !arg.startsWith('-')).replace(/^[^=/]*=/, '');
  const rslib = await core.createRslib({ cwd: root, config: { ...shared, lib: [{ ...lib, bundle: true, dts: false, source: { ...lib.source, entry: { index: `./${entry.replace(/^\.\//, '')}` } } }] } });
  const { origin } = await rslib.inspectConfig({ mode: mode === 'development' ? 'development' : 'production' });
  const made = origin.bundlerConfigs[0];
  const { entry: _entry, externals: _externals, externalsType: _type, optimization: _optimization, output: _output, ...rest } = made;
  const config = withoutNative({ ...rest, module: { rules: [], ...rest.module } }, true);
  // (Rslib's own plugins are about the files of a library and about `import.meta.url` in CommonJS, which are this program's work.)
  config.plugins = config.plugins.filter((plugin) => !/^(?:Rslib|Lib|EntryChunk|ChunkAsset|WasmPreserve|Html|RsbuildHtml)\w*Plugin$/.test(plugin.constructor?.name ?? ''));
  // (The values that the library itself defines are given together with that one.)
  for (const { _args: given } of config.plugins) if (typeof given?.[0]?.['import.meta.url'] === 'string') delete given[0]['import.meta.url'];
  config.rslib = true;
  return config;
}

/**
 * `build` of an instance of Rslib in a program (`rkp('rslib', options)`): a build for each library, whose plugins are asked in this process. `content` is the
 * configuration as the program gave it, `lib` the names of the libraries to build, when not all.
 */
export async function buildLibraries(core, content, cwd, { mode = 'production', lib: chosen } = {}) {
  if (!Array.isArray(content.lib) || content.lib.length === 0) throw new Error('The config has no libraries (`lib`)');
  for (const name of rslibUnused(content)) process.emitWarning(`rkp: the setting "${name}" of Rslib is not used`, { code: 'RATHKIT_OPTION' });
  const all = content.lib.map((_, index) => ({ index, id: rslibId(content, index) }));
  const wanted = chosen?.length ? all.filter(({ id }) => toArray(chosen).includes(id)) : all;
  if (wanted.length === 0) throw new Error(`The config has no library named ${toArray(chosen).join(', ')}`);
  // (The command lines are made at once: `root` is what this module last worked for.)
  root = cwd;
  for (const one of wanted) one.args = rslibCommand(content, one.index);
  const builds = (globalThis[HOSTED] ??= new Map());
  await Promise.all(wanted.map(async (one) => {
    const object = await rslibConfigOf(core, content, one.index, cwd, mode);
    const key = `rslib-${process.pid}-${(globalThis[BUILDS] = (globalThis[BUILDS] ?? 0) + 1)}`;
    const token = crypto.randomBytes(24).toString('hex');
    const sockets = new Set();
    let thrown = null;
    const line = net.createServer({ noDelay: true }, (socket) => {
      sockets.add(socket);
      socket.on('error', () => {});
      socket.pause();
      const copy = `${key}-${sockets.size}`;
      builds.set(copy, { key: copy, socket, token, object, list: [], mayBeNone: true });
      import(`${new URL(import.meta.url.split('?')[0]).href}?build=${copy}`).catch((error) => { thrown ??= error; socket.destroy(); });
    });
    await new Promise((resolve, reject) => line.once('error', reject).listen(0, '127.0.0.1', resolve));
    try {
      const child = spawn(process.env.RATHKIT_EXE, ['bundle', ...one.args, '--config', 'rathkit:plugins', '--mode', mode], { cwd, stdio: ['ignore', 'ignore', 'pipe'], env: { ...process.env, RATHKIT_APP: '', RATHKIT_RSLIB: String(one.index), RATHKIT_BUILD_HOST: `${line.address().port}:${token}` } });
      one.said = '';
      child.stderr.setEncoding('utf8').on('data', (text) => (one.said += text));
      one.status = await new Promise((resolve, reject) => child.once('error', reject).once('close', resolve));
      if (thrown) throw thrown;
    } finally {
      line.close();
      for (const socket of sockets) socket.destroy();
      for (const copy of builds.keys()) if (copy.startsWith(`${key}-`)) builds.delete(copy);
    }
  }));
  const messages = (kind) => wanted.flatMap(({ said }) => [...said.matchAll(new RegExp(`^(?:\\S+: )?${kind}: .*$`, 'gm'))].map(([message]) => ({ message })));
  return { failed: wanted.filter(({ status }) => status !== 0), errors: messages('error'), warnings: messages('warning'), said: wanted.map(({ said }) => said).join('') };
}
