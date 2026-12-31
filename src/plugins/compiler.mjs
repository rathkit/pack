// ---- `rspack(options)` and its `run` and `watch`, called from a program ----------------------------------------------
// A program that makes its own compiler (Rsbuild's command, the command line of Rspack, a script) gets one whose builds are made by Pack. The
// compiler is made here, and is what the program adds its hooks to. Each build is a program of its own that talks to a copy of this module in
// this process (as those of an app are, see app.mjs); the copy takes the compiler over, applies the plugins of the configuration to it, and
// runs its hooks.

/** What a front compiler keeps about its builds. */
const FRONT = Symbol.for('rathkit.front');

/** Settings that Rsbuild and others make for Rspack's own way of updating a page: the plugins for it are left out, and a page is reloaded. */
const HOT_PLUGINS = new Set(['HotModuleReplacementPlugin', 'ReactRefreshRspackPlugin', 'ReactRefreshPlugin', 'PreactRefreshRspackPlugin']);

/** A configuration of Rspack's as it is built here: the names of its files, and none of the parts that are this bundler's own work. */
function rspackBuild(made, ofRsbuild) {
  const config = withoutNative({ ...made, module: { rules: [], ...made.module } }, ofRsbuild);
  const sheets = (made.plugins ?? []).find((plugin) => RSBUILD_PLUGINS.has(plugin?.constructor?.name) || plugin?.constructor?.name === 'MiniCssExtractPlugin')?.options ?? {};
  // The files of a page are modules here.
  for (const plugin of config.plugins) {
    if (plugin.constructor?.name !== 'HtmlRspackPlugin') continue;
    for (const options of [plugin.options, plugin.userOptions, plugin._args?.[0]]) if (options && typeof options === 'object' && options.scriptLoading !== 'blocking') options.scriptLoading = 'module';
  }
  const pattern = (value, extension) => (typeof value === 'string' ? value.replace(/\[(?:contenthash|chunkhash|fullhash|hash)(:\d+)?\]/g, '[hash$1]').replaceAll('[ext]', extension) : null);
  // (What webpack and Rspack have when nothing is said.)
  const output = { filename: '[name].js', ...made.output };
  output.chunkFilename ??= typeof output.filename === 'string' ? output.filename : undefined;
  config.rsbuild = {
    names: {
      entry: pattern(output.filename, '.js'), first: pattern(output.filename, '.js'), chunk: pattern(output.chunkFilename, '.js'), asset: pattern(output.assetModuleFilename, '[extname]'),
      css: pattern(sheets.filename ?? output.cssFilename, '.css'), cssChunk: pattern(sheets.chunkFilename ?? output.cssChunkFilename ?? (sheets.filename ?? output.cssFilename), '.css'), asks: false,
    },
    platform: toArray(made.target).some((target) => /^(?:async-)?node/.test(target)) ? 'node' : 'browser',
  };
  return config;
}

/** The hooks of a compiler that something is added to, each with what was added. */
const tapsOf = (compiler) => new Map(Object.values(compiler.hooks).filter((hook) => hook?.taps?.length > 0).map((hook) => [hook, [...hook.taps]]));

/** The compiler of a program, for the build that this copy is a part of. What the program added to its hooks is added again after the plugins (`addAgain`). */
function takeOver(front) {
  const fresh = new Compiler(root, wpOptions());
  for (const key of Object.keys(fresh)) if (!['hooks', 'options', 'name', 'outputPath', 'outputFileSystem', 'intermediateFileSystem', 'context', 'root'].includes(key)) front[key] = fresh[key];
  for (const name of ['createChildCompiler', '__internal__registerBuiltinPlugin']) front[name] = Compiler.prototype[name];
  front.options.plugins = wp.plugins;
  const own = front[FRONT];
  own.taps ??= tapsOf(front);
  for (const hook of Object.values(front.hooks)) if (hook?.taps) hook.taps = [];
  return front;
}
const addAgain = (front) => {
  for (const plugin of front[FRONT].added) front.__internal__registerBuiltinPlugin(plugin);
  for (const [hook, taps] of front[FRONT].taps) for (const tap of taps) hook._insert(tap);
};

/** The errors or warnings in what the program printed, as those of a compilation. */
const messagesIn = (text, kind) => {
  const found = [];
  let open = null;
  for (const line of text.split(/\r?\n/)) {
    const start = /^(?:(.*?):(\d+):(\d+): )?(error|warning): (.*)$/.exec(line);
    if (start) {
      open = start[4] === kind ? { file: start[1], line: Number(start[2]), column: Number(start[3]), lines: [start[5]] } : null;
      if (open) found.push(open);
    } else if (open && /^\s+\S/.test(line)) open.lines.push(line);
  }
  return found.map(({ file, line, column, lines }) => Object.assign(new WebpackError((file ? `${file}:${line}:${column}: ` : '') + lines.join('\n')), file ? { file, loc: { start: { line, column } } } : {}));
};

/** The files of `dir`, written to the file system that a program gave its compiler. */
async function handOver(dir, compiler, written) {
  const to = compiler.outputFileSystem;
  const does = (name, ...args) => new Promise((resolve, reject) => to[name](...args, (error) => (error ? reject(error) : resolve())));
  if (!fs.existsSync(dir)) return;
  for (const entry of fs.readdirSync(dir, { recursive: true, withFileTypes: true })) {
    if (!entry.isFile()) continue;
    const from = path.join(entry.parentPath, entry.name);
    const bytes = await fs.promises.readFile(from);
    const name = path.relative(dir, from);
    const hash = crypto.createHash('sha1').update(bytes).digest('hex');
    if (written.get(name) === hash) continue;
    const target = path.join(compiler.outputPath, name);
    await does('mkdir', path.dirname(target), { recursive: true });
    await does('writeFile', target, bytes);
    written.set(name, hash);
  }
}

/** Starts a build of `front`, and calls `built(ended)` after each one: once, or with `again` after every change until `end()`. */
async function startBuild(front, again, built) {
  const own = front[FRONT];
  const { options } = front;
  const inMemory = front.outputFileSystem !== outputFileSystem && front.outputFileSystem !== fs;
  const dir = inMemory ? fs.mkdtempSync(path.join(os.tmpdir(), 'rathkit-build-')) : null;
  const written = new Map();
  const key = String((globalThis[BUILDS] = (globalThis[BUILDS] ?? 0) + 1));
  const token = crypto.randomBytes(24).toString('hex');
  const builds = (globalThis[HOSTED] ??= new Map());
  const sockets = new Set();
  const { entries, plugins: more } = namedEntries(typeof options.entry === 'function' ? await options.entry() : options.entry, front.context, own.entries);
  const config = { ...own.config, entry: entries, plugins: [...more, ...own.config.plugins] };
  const place = { key, token, object: config, compiler: front, compilation: null };
  const server = net.createServer({ noDelay: true }, (socket) => {
    sockets.add(socket);
    socket.on('error', () => {});
    socket.pause();
    const copy = `${key}-${sockets.size}`;
    builds.set(copy, Object.assign(place, { socket }));
    import(`${import.meta.url.split('?')[0]}?build=${copy}`).catch((error) => { log('error', error?.stack ?? error); socket.destroy(); });
  });
  await new Promise((resolve, reject) => server.once('error', reject).listen(0, '127.0.0.1', resolve));
  const args = ['bundle', '--config', 'rathkit:plugins', '--splitting', '--outdir', dir ?? front.outputPath, '--mode', options.mode === 'none' ? 'development' : options.mode, '--no-env-files'];
  if (own.config.rsbuild.platform === 'browser') args.push('--platform-browser');
  if (options.optimization.minimize) args.push('--minify');
  if (again) args.push('--watch');
  const child = spawn(process.env.RATHKIT_EXE, args, { cwd: front.context, stdio: ['ignore', 'ignore', 'pipe'], env: { ...process.env, RATHKIT_APP: '', RATHKIT_PUBLIC_PATH: '', RATHKIT_BUILD_HOST: `${server.address().port}:${token}` } });
  let said = '';
  // One after the other: a change may come while the hooks of the build before it run.
  let work = Promise.resolve();
  const ended = (text, ok) => {
    work = work.then(async () => {
      if (process.env.RATHKIT_PLUGIN_DEBUG) console.error(args.join(' '), text);
      const { compilation } = place;
      if (!compilation) return built(new Error(messagesIn(text, 'error').map((e) => e.message).join('\n') || text.trim() || 'the build ended without a word'));
      compilation.warnings.push(...messagesIn(text, 'warning'));
      compilation.errors.push(...messagesIn(text, 'error'));
      if (!ok && compilation.errors.length === 0) compilation.errors.push(new WebpackError(text.trim() || 'the build ended without a word'));
      if (dir) await handOver(dir, front, written);
      compilation.endTime ??= Date.now();
      const stats = new Stats(compilation);
      front.running = false;
      await front.hooks.done.promise(stats);
      front.hooks.afterDone.call(stats);
      return built(null, stats);
    }).catch((error) => built(error));
  };
  child.stderr.setEncoding('utf8').on('data', (text) => {
    said += text;
    if (!again) return;
    for (let end; (end = /^watching \d+ files .*\r?\n/m.exec(said)); ) {
      const text = said.slice(0, end.index);
      said = said.slice(end.index + end[0].length);
      ended(text, true);
    }
  });
  const closed = new Promise((resolve) => {
    child.once('error', (error) => { said += `error: ${error.message}\n`; });
    child.once('close', (code) => {
      server.close();
      for (const socket of sockets) socket.destroy();
      for (const copy of builds.keys()) if (copy.startsWith(`${key}-`)) builds.delete(copy);
      if (!again || (code && !own.closing)) ended(said, code === 0);
      work.then(() => {
        if (dir) fs.rmSync(dir, { recursive: true, force: true });
        resolve();
      });
    });
  });
  // (A program that ends takes its builds with it.)
  const stop = () => { child.kill(); if (dir) fs.rmSync(dir, { recursive: true, force: true }); };
  process.once('exit', stop);
  closed.then(() => process.off('exit', stop));
  return { closed, end: () => { own.closing = true; child.kill('SIGINT'); return closed; } };
}

/** The compiler that a program gets for one configuration. */
class PackCompiler extends Compiler {
  /** A plugin of Rspack's that the program applies itself, before the first build. */
  __internal__registerBuiltinPlugin(plugin) {
    if (plugin.name === 'EntryPlugin') this[FRONT].entries.push(plugin.options);
    else this[FRONT].added.push(plugin);
  }
  run(callback) {
    if (this[FRONT].building) return void callback(new WebpackError('You ran Rspack twice. Each instance only supports a single concurrent compilation at a time.'));
    this[FRONT].building = true;
    const answer = (error, stats) => { this[FRONT].building = false; callback?.(error, stats); };
    startBuild(this, false, answer).catch(answer);
  }
  watch(_options, handler) {
    this.watchMode = true;
    const program = startBuild(this, true, (error, stats) => handler?.(error, stats));
    program.catch((error) => handler?.(error));
    const watching = {
      compiler: this,
      running: true,
      suspend() {},
      resume() {},
      // (A change is seen when the file is written.)
      invalidate(callback) { callback?.(); },
      close: (callback) => {
        this.watching = undefined;
        this.watchMode = false;
        watching.running = false;
        program.then((own) => own.end(), () => {}).then(() => { this.hooks.watchClose.call(); callback?.(null); });
      },
    };
    this.watching = watching;
    return watching;
  }
  close(callback) {
    const end = async () => {
      if (this.watching) await new Promise((resolve) => this.watching.close(resolve));
      await this.hooks.shutdown.promise();
    };
    end().then(() => callback?.(null), (error) => callback?.(error));
  }
}

/** The results of several compilers together. */
class MultiStats {
  constructor(stats) { this.stats = stats; }
  get hash() { return this.stats.map((one) => one.hash).join(''); }
  hasErrors() { return this.stats.some((one) => one.hasErrors()); }
  hasWarnings() { return this.stats.some((one) => one.hasWarnings()); }
  toJson(options) {
    const each = options && typeof options === 'object' ? options.children : undefined;
    const children = this.stats.map((one, index) => ({ name: one.compilation.compiler.name, ...one.toJson(typeof options === 'object' && options ? { ...options, children: undefined, ...(Array.isArray(each) ? each[index] : each) } : options) }));
    const all = (name) => children.flatMap((child) => (child[name] ?? []).map((given) => ({ ...given, compilerPath: child.name })));
    const [errors, warnings] = [all('errors'), all('warnings')];
    return { version: children[0]?.version, hash: this.hash, children, errors, errorsCount: errors.length, warnings, warningsCount: warnings.length };
  }
  toString(options) { return this.stats.map((one) => `${one.compilation.compiler.name ? `${one.compilation.compiler.name}:\n` : ''}${one.toString(options)}`).join('\n\n'); }
}

/** What a program gets for a list of configurations. */
class PackMultiCompiler {
  constructor(compilers, options, MultiStats) {
    this.compilers = compilers;
    this._options = options;
    this.running = false;
    this.MultiStats = MultiStats;
    const all = (name) => new MultiHook(compilers.map((compiler) => compiler.hooks[name]));
    this.hooks = Object.freeze({ done: new SyncHook(['stats']), invalid: all('invalid'), run: all('run'), watchClose: new SyncHook([]), watchRun: all('watchRun'), shutdown: all('shutdown'), infrastructureLog: all('infrastructureLog') });
    // Told when each of them is done, and again whenever one of them is.
    const last = [];
    for (const [index, compiler] of compilers.entries()) {
      compiler.hooks.done.tap({ name: 'MultiCompiler', stage: 1000 }, (stats) => {
        last[index] = stats;
        if (compilers.every((_, i) => last[i])) this.hooks.done.call((this.last = new MultiStats([...last])));
      });
      compiler.hooks.invalid.tap('MultiCompiler', () => { last[index] = undefined; });
    }
  }
  get options() { return Object.assign(this.compilers.map((compiler) => compiler.options), this._options); }
  get outputPath() { return this.compilers[0].outputPath; }
  get inputFileSystem() { return this.compilers[0].inputFileSystem; }
  get outputFileSystem() { return this.compilers[0].outputFileSystem; }
  set outputFileSystem(value) { for (const compiler of this.compilers) compiler.outputFileSystem = value; }
  getInfrastructureLogger(name) { return this.compilers[0].getInfrastructureLogger(name); }
  setDependencies(compiler, dependencies) { compiler.options.dependencies = dependencies; }
  /** Those that others need come first. */
  run(callback) {
    this.running = true;
    const under = new Map();
    const build = (compiler) => {
      if (!under.has(compiler)) under.set(compiler, Promise.all((compiler.options.dependencies ?? []).map((name) => this.compilers.find((other) => other.name === name)).filter((other) => other && other !== compiler).map(build))
        .then(() => new Promise((resolve, reject) => compiler.run((error, stats) => (error ? reject(error) : resolve(stats))))));
      return under.get(compiler);
    };
    Promise.all(this.compilers.map(build)).then((stats) => { this.running = false; callback(null, new this.MultiStats(stats)); }, (error) => { this.running = false; callback(error); });
  }
  watch(options, handler) {
    const seen = [];
    const watchings = this.compilers.map((compiler, index) => compiler.watch(Array.isArray(options) ? options[index] : options, (error, stats) => {
      if (error) return handler?.(error);
      seen[index] = stats;
      if (this.compilers.every((_, i) => seen[i])) handler?.(null, new this.MultiStats([...seen]));
    }));
    return {
      compiler: this,
      watchings,
      suspend() {},
      resume() {},
      invalidate(callback) { callback?.(); },
      close: (callback) => void Promise.all(watchings.map((one) => new Promise((resolve) => one.close(resolve)))).then(() => { this.hooks.watchClose.call(); callback?.(null); }),
    };
  }
  close(callback) {
    Promise.all(this.compilers.map((compiler) => new Promise((resolve, reject) => compiler.close((error) => (error ? reject(error) : resolve()))))).then(() => callback?.(null), (error) => callback?.(error));
  }
  purgeInputFileSystem() {}
}

/** The entries of a configuration by their names, with those that `EntryPlugin` `added`: one without a name is a part of every entry. One of several files becomes a module that runs them in turn, and has the exports of the last. */
function namedEntries(given, context, added) {
  const files = new Map();
  const entries = {};
  const listed = typeof given === 'string' || Array.isArray(given) ? { main: given } : { ...(given ?? { main: './src' }) };
  for (const { entry, options } of added) if (options?.name !== undefined) listed[options.name] = [...toArray(listed[options.name]?.import ?? listed[options.name]), entry];
  /** A program in an address (`data:text/javascript,…`) is a module of its own. */
  const fileOf = (request) => {
    const [, base64, text] = /^data:text\/javascript(?:;charset=[\w-]+)?(;base64)?,([\s\S]*)$/.exec(request) ?? [];
    if (text === undefined) return request;
    const file = path.join(context, `rathkit-entry-${hashText(request, 10)}.js`);
    files.set(file, base64 ? Buffer.from(text, 'base64').toString('utf8') : decodeURIComponent(text));
    return file;
  };
  const everywhere = added.filter(({ options }) => options?.name === undefined).map(({ entry }) => entry);
  for (const [name, value] of Object.entries(listed)) {
    const list = [...everywhere, ...toArray(value?.import ?? value)].map(fileOf);
    if (list.length === 1) {
      entries[name] = list[0];
      continue;
    }
    const file = path.join(context, `rathkit-entry-${name.replace(/[^\w-]/g, '_')}.js`);
    const at = (request) => JSON.stringify(/^\.\.?(?:[\\/]|$)/.test(request) ? path.resolve(context, request) : request);
    files.set(file, [...list.map((request) => `import ${at(request)};`), `export * from ${at(list.at(-1))};`].join('\n'));
    entries[name] = file;
  }
  const plugin = { name: 'rathkit:entries', enforce: 'pre', resolveId: (id) => (files.has(id) ? id : null), load: (id) => (files.has(id) ? { code: files.get(id), moduleType: 'js' } : null) };
  return { entries, plugins: files.size > 0 ? [plugin] : [] };
}

/** Makes the compiler of one configuration. */
function openCompiler(given, bundler) {
  const made = { ...given, plugins: toArray(given.plugins ?? []).filter((plugin) => plugin && !HOT_PLUGINS.has(plugin.constructor?.name)) };
  root = path.resolve(made.context ?? process.cwd());
  const mode = made.mode ?? 'production';
  const minimize = made.optimization?.minimize ?? mode === 'production';
  cli = { mode, minify: minimize, sourcemap: !!made.devtool, outdir: path.resolve(root, made.output?.path ?? 'dist'), entries: [] };
  wp.config = made;
  wp.plugins = made.plugins;
  const ofRsbuild = made.plugins.some((plugin) => /^Rsbuild/.test(plugin.constructor?.name ?? ''));
  const compiler = new PackCompiler(root, wpOptions());
  compiler.options.optimization.minimize = minimize;
  compiler.outputPath = cli.outdir;
  compiler.rspack = bundler;
  compiler[FRONT] = { config: { ...rspackBuild(made, ofRsbuild), mode }, entries: [], added: [], building: false, closing: false, taps: null };
  return compiler;
}

/** A function that takes options as `rspack` and `webpack` do, and answers with a compiler that Pack builds for. */
const compilerFor = (bundler, Multi) => (options, callback) => {
  const list = Array.isArray(options) ? options : null;
  let compiler;
  try {
    compiler = list ? new PackMultiCompiler(list.map((one) => openCompiler(one, bundler())), { parallelism: list.parallelism }, Multi) : openCompiler(options, bundler());
  } catch (error) {
    if (!callback) throw error;
    return void process.nextTick(() => callback(error));
  }
  if (!callback) return compiler;
  // (With a callback it is started: it is called with each result.)
  if (options.watch || list?.some((one) => one.watch)) compiler.watch(list ? list.map((one) => one.watchOptions ?? {}) : options.watchOptions ?? {}, callback);
  else compiler.run((error, stats) => compiler.close(() => callback(error, stats)));
  return compiler;
};

/** `rspack` of the project's own `@rspack/core`, with compilers that Pack builds for. Everything else of it (its plugins, `sources`, `config`) is as it was. */
export function packOf(real) {
  const open = compilerFor(() => bundler, real.MultiStats ?? MultiStats);
  const bundler = new Proxy(real, {
    get: (target, name) => (name === 'rspack' || name === 'default' || name === 'webpack' ? bundler : Reflect.get(target, name)),
    apply: (_target, _self, args) => open(...args),
  });
  return bundler;
}

/** Plugins of `@rspack/core` whose work is done here, for a project that does not have it. */
const ownPlugins = Object.fromEntries(['HtmlRspackPlugin', 'CopyRspackPlugin', 'CssExtractRspackPlugin', 'SwcJsMinimizerRspackPlugin', 'LightningCssMinimizerRspackPlugin'].map((name) => [name, {
  [name]: class {
    constructor(options = {}) {
      this.name = name;
      this.options = name === 'HtmlRspackPlugin' ? { ...options, filename: toArray(options.filename ?? 'index.html'), ...(typeof options.inject === 'boolean' ? { inject: String(options.inject) } : {}) } : options;
    }
    apply(compiler) {
      compiler.__internal__registerBuiltinPlugin(this);
    }
    static loader = 'builtin:css-extract-loader';
  },
}[name]]));

/** `rkp(options)`: what a program calls in place of `rspack(options)`. It has the plugins and the rest that those have. */
export const rkp = Object.assign(compilerFor(() => rkp, MultiStats), webpackNamespace, ownPlugins, { MultiStats, MultiCompiler: PackMultiCompiler });
