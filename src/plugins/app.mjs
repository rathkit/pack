
// ---- `rkp bundle --app`: every environment of a Vite config, as its plugins' `buildApp` hooks ask ----------------------------

/** The builder that `buildApp` hooks get, once `init` has read the config. */
let app = null;

/** The project's own Vite, when a framework asked it for a builder (`rkp exec`). */
let realVite = null;

/**
 * The resolved config as Vite makes it: a framework hands it back to functions of Vite's (`preprocessCSS`), which read all of it. The hooks have
 * run by now, so Vite gets what came of them and no plugins.
 */
async function wholeConfig(config) {
  const { plugins: _plugins, builder: _builder, ...rest } = config;
  const kept = Object.fromEntries(MERGED.filter((key) => key !== 'builder' && settings[key] !== undefined).map((key) => [key, settings[key]]));
  // (Vite writes into the list of environments it is given.)
  if (kept.environments) kept.environments = { ...kept.environments };
  const whole = await realVite.resolveConfig({ ...rest, ...kept, root, mode: cli.mode, define: configOptions.define, resolve: { ...rest.resolve, alias: configOptions.alias }, configFile: false }, 'build', cli.mode, process.env.NODE_ENV);
  // (Vite puts the lists of the whole config before those of an environment, and ours has them already: they would be there twice.)
  for (const [name, { build }] of Object.entries(whole.environments)) {
    const given = settings.environments[name]?.build;
    if (given?.lib && build) build.lib = given.lib;
    const [from, to] = [given?.rolldownOptions ?? given?.rollupOptions, build?.rolldownOptions];
    if (from && to) for (const key of ['output', 'external', 'input']) if (Array.isArray(from[key])) to[key] = from[key];
  }
  return { ...whole, configFile: viteConfig().configFile, builder: settings.builder };
}

/** Ends `init` for an app: the environments are resolved, and nothing is built by this program itself. */
async function resolveApp({ config, list, hookExternals, environmentNamed }) {
  // (As in Vite, there is a server's environment in a build when the config says anything about one.)
  // The order is the config's, after those it does not name.
  const given = Object.keys(settings.environments ?? {});
  const names = [...['client', ...(settings.ssr || settings.build?.ssr ? ['ssr'] : [])].filter((name) => !given.includes(name)), ...given];
  const environments = {};
  for (const name of names) environments[name] = await environmentNamed(name);
  settings.environments = Object.fromEntries(names.map((name) => [name, environments[name].options]));
  environment = environments.client;
  const resolved = realVite ? await wholeConfig(config) : viteConfig();
  resolved.plugins = [...list];
  // (`build(config)` of Vite is a builder of one environment: its settings are those of the whole.)
  if (cli.single) resolved.build = { ...resolved.environments[resolved.build.ssr ? 'ssr' : 'client'].build };
  const tell = async (config) => {
    for (const plugin of inHookOrder(list, 'configResolved')) {
      const hook = handlerOf(plugin.configResolved);
      if (hook) await hook.call(createContext(plugin), config);
    }
  };
  await tell(resolved);
  // A builder of Vite's that does not share its config resolves it again for each environment, with what that one builds: the plugins of a
  // framework are the same ones each time, and know the entries by the last (Astro names the server's file so).
  if (guest && !cli.single && settings.builder?.sharedConfigBuild !== true) for (const own of Object.values(resolved.environments)) if (own.build) await tell({ ...resolved, build: own.build });
  for (const added of resolved.plugins.slice(list.length)) list.push(...(await normalizePlugin(added)));
  const targets = Object.fromEntries(names.map((name) => {
    const own = resolved.environments[name];
    const target = { name, mode: 'build', config: { ...resolved, ...own, define: { ...configOptions.define, ...own.define } }, plugins: list, logger: resolved.logger ?? viteConfig().logger, isBuilt: false, getTopLevelConfig: () => resolved };
    return [name, target];
  }));
  app = { list, environments, targets, resolved, shared: { config, list, hookExternals, settings, configOptions, resolved } };
  // Vite's `builder.sharedConfigBuild`: the builds use this config and its plugins, not each one its own.
  app.sharesAll = guest || settings.builder?.sharedConfigBuild === true || settings.builder?.sharedPlugins === true;
  return { plugins: list.map((p) => p.name ?? 'anonymous'), hooks: {}, define: [], input: [] };
}

/** The folder of an environment's files. */
const outdirOf = (target) => path.resolve(root, settings.environments[target.name]?.build?.outDir ?? settings.build?.outDir ?? (target.name === 'client' ? cli.outdir ?? 'dist' : path.join(cli.outdir ?? 'dist', target.name)));

/** Whether `dir` is a folder below `top`. */
const isBelow = (dir, top) => {
  const way = path.relative(top, dir);
  return way !== '' && way !== '..' && !way.startsWith(`..${path.sep}`) && !path.isAbsolute(way);
};

/** Removes what is in `dir`, but for the files and folders of `kept`. */
function emptyFolder(dir, kept) {
  for (const name of fs.readdirSync(dir)) {
    const file = path.join(dir, name);
    if (kept.includes(file)) continue;
    if (kept.some((other) => isBelow(other, file))) emptyFolder(file, kept);
    else fs.rmSync(file, { recursive: true, force: true });
  }
}

/**
 * Vite's `build.emptyOutDir`: what an earlier build left in the folder goes, right before the files of this one are written. When the config does
 * not say, only a folder inside the project is emptied. What another environment of the app writes stays, and so does `.git`.
 */
function emptyOutdir(target) {
  const dir = outdirOf(target);
  const wanted = settings.environments[target.name]?.build?.emptyOutDir ?? settings.build?.emptyOutDir;
  if (wanted === false || !fs.existsSync(dir)) return;
  if (path.resolve(root) === dir || isBelow(root, dir)) return log('warn', `the output folder ${dir} holds the project: it is not emptied`);
  if (!isBelow(dir, root) && wanted !== true) return log('warn', `the output folder ${dir} is not in the project and is not emptied; build.emptyOutDir says whether it is`);
  const others = Object.values(app.targets).filter((other) => other !== target).map((other) => [outdirOf(other), other.isBuilt]);
  if (others.some(([other, isBuilt]) => other === dir && isBuilt)) return;
  emptyFolder(dir, [path.join(dir, '.git'), ...others.map(([other]) => other)]);
}

/** The options that name a file which tells of the whole build: each environment writes one of its own, and `writeReports` puts them together. */
const REPORTS = ['--list-files', '--metafile', '--depfile'];

/** Where the build of an environment writes its part of a report. */
const partOf = (option, target) => path.join(app.dir, `${Object.keys(app.targets).indexOf(target.name)}${option}.json`);

/** Writes what `--list-files`, `--metafile` and `--depfile` ask for, from the parts of the environments and the files copied from their public folders. */
function writeReports() {
  const built = Object.values(app.targets).filter((target) => target.isBuilt);
  const parts = (option) => built.map((target) => partOf(option, target)).filter((file) => fs.existsSync(file)).map((file) => fs.readFileSync(file, 'utf8'));
  const real = fs.realpathSync(root);
  const shown = (file) => path.relative(root, file).split(path.sep).join('/');
  const written = [];
  const write = (file, text) => {
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, text);
    written.push(file);
  };
  const unique = (list) => [...new Set(list)];
  const copied = built.flatMap((target) => target.copied ?? []);
  const asked = app.reports;
  if (asked['--depfile']) {
    const all = parts('--depfile').map((text) => JSON.parse(text));
    const read = unique([...all.flatMap((part) => part.read), ...copied.map(({ from, folder }) => shown(from) + (folder ? '/' : ''))]).sort();
    // What one environment did not find may be there for the next.
    const missing = unique(all.flatMap((part) => part.missing)).filter((name) => !read.includes(name)).sort();
    write(asked['--depfile'], `${JSON.stringify({ read, missing })}\n`);
  }
  if (asked['--metafile']) {
    const all = parts('--metafile').map((text) => JSON.parse(text));
    const outputs = Object.assign({}, ...all.map((part) => part.outputs));
    for (const { to, folder } of copied) {
      const name = path.relative(real, fs.realpathSync(to)).split(path.sep).join('/');
      if (!folder) outputs[name] ??= { bytes: fs.statSync(to).size, inputs: {}, imports: [], exports: [], kind: 'public' };
    }
    write(asked['--metafile'], `${JSON.stringify({ ...all[0], inputs: Object.assign({}, ...all.map((part) => part.inputs)), outputs })}\n`);
  }
  if (asked['--list-files']) {
    const files = parts('--list-files').flatMap((text) => text.split('\n')).filter((file) => file && !isBelow(file, app.dir));
    fs.writeFileSync(asked['--list-files'], unique([...files, ...copied.filter(({ folder }) => !folder).map(({ to }) => to), ...written]).map((file) => `${file}\n`).join(''));
  }
}

/** The files and folders of a public folder, each with its place in the output. */
const publicFiles = (dir, outdir) => [{ from: dir, to: outdir, folder: true }, ...fs.readdirSync(dir, { recursive: true }).map((name) => ({ from: path.join(dir, name), to: path.join(outdir, name), folder: fs.statSync(path.join(dir, name)).isDirectory() }))];

/** The command line of one environment's build: that of the app, with what the config says about the environment. */
function commandOf(target, outdir, output) {
  const { build } = target.config;
  const given = [];
  app.reports ??= {};
  for (let i = 0; i < cli.args.length; i++) {
    const arg = cli.args[i];
    if (arg === '--app' || arg === '--minify') continue;
    const report = REPORTS.find((option) => arg === option || arg.startsWith(`${option}=`));
    if (report) {
      app.reports[report] = path.resolve(root, arg === report ? cli.args[++i] : arg.slice(report.length + 1));
      given.push(`${report}=${partOf(report, target)}`);
      continue;
    }
    if (['--outdir', '--config', '--mode'].includes(arg)) i++;
    else if (!/^--(?:outdir|config|mode)=/.test(arg)) given.push(arg);
  }
  const args = ['bundle', ...given, '--config', configPath, '--mode', cli.mode ?? 'production', '--environment', target.name, ...(output.codeSplitting === false ? [] : ['--splitting']), '--outdir', outdir];
  if (target.config.consumer === 'client') args.push('--platform-browser');
  // (As in Vite, the code of a server is minified only when its environment asks for it.)
  if (settings.environments[target.name]?.build?.minify ?? (target.config.consumer === 'client' && cli.minify)) {
    // (A library as ES modules is built again by who uses it: its lines and comments stay.)
    if (build.lib && rollupFormat(output) === 'es') args.push('--minify-syntax', '--minify-identifiers');
    else args.push('--minify');
  }
  if (build.sourcemap && !given.some((arg) => arg.startsWith('--sourcemap'))) args.push(build.sourcemap === 'inline' ? '--sourcemap=inline' : build.sourcemap === 'hidden' ? '--sourcemap=external' : '--sourcemap');
  return args;
}

/** The nearest package.json at or above `dir`, one with a name when `named`. */
function packageAbove(dir, named) {
  for (let at = dir; ; at = path.dirname(at)) {
    try {
      const found = JSON.parse(fs.readFileSync(path.join(at, 'package.json'), 'utf8'));
      if (!named || found.name) return found;
    } catch { /* (none here) */ }
    if (path.dirname(at) === at) return null;
  }
}

/**
 * What an environment is written as, with Vite's names for the files: one output, or one for each format of a library (`build.lib`) and each of a
 * list in `output`. `isList`: the result of the build is a list as well.
 */
function outputsOf(target) {
  const { build } = target.config;
  const given = build.rolldownOptions?.output ?? build.rollupOptions?.output;
  const { lib } = build;
  const server = target.config.consumer === 'server';
  const isList = Array.isArray(given) || !!lib;
  let outputs = [given ?? {}].flat();
  if (lib && !Array.isArray(given)) {
    const several = typeof lib.entry !== 'string' && lib.entry && Object.values(lib.entry).length > 1;
    const formats = lib.formats || (several ? ['es', 'cjs'] : ['es', 'umd']);
    if (formats.includes('umd') || formats.includes('iife')) {
      if (several) throw new Error('Multiple entry points are not supported when output formats include "umd" or "iife".');
      if (!lib.name) throw new Error('Option "build.lib.name" is required when output formats include "umd" or "iife".');
    }
    outputs = formats.map((format) => ({ ...given, format }));
  }
  if (!lib && !server) return { isList, outputs };
  const own = packageAbove(root, !!lib);
  const unscoped = own?.name?.replace(/^@[^/]+\//, '');
  return {
    isList,
    outputs: outputs.map((output) => {
      const format = rollupFormat(output);
      const extension = own?.type === 'module' ? (format === 'cjs' || format === 'umd' ? 'cjs' : 'js') : format === 'es' ? 'mjs' : 'js';
      if (!lib) return { entryFileNames: `[name].${extension}`, chunkFileNames: path.posix.join(build.assetsDir ?? 'assets', `[name]-[hash].${extension}`), ...output };
      const nameOf = (entryName) => {
        if (typeof lib.fileName === 'function') return lib.fileName(format, entryName);
        const name = lib.fileName || (own && typeof lib.entry === 'string' ? unscoped : entryName);
        return `${name}.${format === 'cjs' || format === 'es' ? '' : `${format}.`}${extension}`;
      };
      const sheet = lib.cssFileName ?? (typeof lib.fileName === 'string' ? lib.fileName : unscoped) ?? 'style';
      return { name: lib.name, entryFileNames: ({ name }) => nameOf(name), chunkFileNames: `[name]-[hash].${extension}`, assetFileNames: '[name].[ext]', ...(build.cssCodeSplit ? {} : { cssFileName: `${sheet}.css` }), ...(format === 'umd' || format === 'iife' ? { codeSplitting: false } : {}), ...output };
    }),
  };
}

/**
 * `builder.build(environment)`: the finished files, as Rollup's `generate` and `write` give them. `mayBeNone`: a project need not have a page (an app
 * that is only a server has the environment `client` all the same).
 */
async function buildEnvironment(target, mayBeNone = false, more = {}) {
  if (!app.targets[target?.name]) throw new Error('builder.build() needs one of builder.environments');
  // A framework may have changed what its builder says since (Astro sets the entries of the page once it knows them).
  const { options } = app.environments[target.name];
  options.build = { ...options.build, outDir: target.config.build.outDir, rolldownOptions: target.config.build.rolldownOptions };
  if (target.config.build.watch && guest && !more.watch) return watchEnvironment(target);
  const { isList, outputs } = outputsOf(target);
  const results = [];
  for (const [at, output] of outputs.entries()) results.push(await buildOutput(target, output, { ...more, mayBeNone, isFirst: at === 0 }));
  target.isBuilt = true;
  return isList ? results : results[0];
}

/** What is wrong, from the lines the program wrote: an error as a bundler throws it. */
function failureOf(name, said) {
  const errors = [...said.matchAll(/^(?:(.+?):(\d+):(\d+): )?error: (.*)$/gm)].map(([, id, line, column, message]) => ({ message, ...(id ? { id: path.resolve(root, id), loc: { file: path.resolve(root, id), line: Number(line), column: Number(column) - 1 } } : {}) }));
  const error = new Error(said.trim() ? `Build failed with ${errors.length === 1 ? '1 error' : `${errors.length || 'some'} errors`}:\n\n${said.trim()}` : `the build of the environment "${name}" failed`);
  const { id, loc } = errors[0] ?? {};
  return Object.assign(error, { code: 'BUILD_FAILED', errors }, id ? { id, loc } : {});
}

/** One build of an environment. `watch`: the file that is to say what the build read. */
async function buildOutput(target, ownOutput, { mayBeNone, isFirst, watch }) {
  const { name } = target;
  const { build } = target.config;
  // (Counted for the whole process: a framework may open several builders, and a copy of the host is loaded once for each address.)
  const key = String((globalThis[BUILDS] = (globalThis[BUILDS] ?? 0) + 1));
  const token = crypto.randomBytes(24).toString('hex');
  const own = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'rathkit-built-')));
  const isWritten = build.write !== false;
  const outdir = isWritten ? outdirOf(target) : path.join(own, 'out');
  let output = [];
  const collector = {
    name: 'rathkit:output',
    renderStart: {
      order: 'pre',
      handler() {
        if (!isWritten || !isFirst) return;
        emptyOutdir(target);
        // The files of `publicDir` go beside those of the build, first: a file of the build wins.
        const { publicDir } = target.config;
        if (build.copyPublicDir !== false && publicDir && fs.existsSync(publicDir)) {
          fs.cpSync(publicDir, outdir, { recursive: true });
          target.copied = publicFiles(publicDir, outdir);
        }
      },
    },
    writeBundle(_options, bundle) { output = Object.values(bundle); },
  };
  const builds = (globalThis[HOSTED] ??= new Map());
  const sockets = new Set();
  // (Messages are small and answered one by one: put together by the system, each would wait 40 ms for the last to be confirmed.)
  const server = net.createServer({ noDelay: true }, (socket) => {
    sockets.add(socket);
    socket.on('error', () => {});
    socket.pause();
    const copy = `${key}-${sockets.size}`;
    builds.set(copy, { key, socket, token, target, collector, output: ownOutput, unwritten: isWritten ? null : outdirOf(target), watch: !!watch, environment: app.environments[name], mayBeNone, list: app.list, shared: app.sharesAll ? app.shared : null, minifyWorkers: !!(settings.environments.client?.build?.minify ?? cli.minify) });
    import(`${pathToFileURL(app.file).href}?build=${copy}`).catch((error) => { log('error', error?.stack ?? error); socket.destroy(); });
  });
  await new Promise((resolve, reject) => server.once('error', reject).listen(0, '127.0.0.1', resolve));
  try {
    const args = commandOf(target, outdir, ownOutput);
    let list = path.join(own, 'files');
    const asked = args.find((arg) => arg.startsWith('--list-files='));
    if (asked) list = asked.slice('--list-files='.length);
    else args.push(`--list-files=${list}`);
    if (watch) args.push(`--depfile=${watch}`);
    // What the build prints goes where this process prints: its own standard output is the line to the program that started it. In the process of
    // somebody else it goes to the logger of the configuration, as Vite's own messages do, and what is wrong is in the error.
    const child = spawn(process.env.RATHKIT_EXE, args, { cwd: root, stdio: guest ? ['ignore', 'pipe', 'pipe'] : ['ignore', 2, 2], env: { ...process.env, RATHKIT_APP: '', RATHKIT_BUILD_HOST: `${server.address().port}:${token}`, ...(isWritten ? {} : { RATHKIT_MAP_BASE: outdirOf(target) }) } });
    let said = '';
    let told = '';
    child.stderr?.setEncoding('utf8').on('data', (text) => { said += text; });
    child.stdout?.setEncoding('utf8').on('data', (text) => { told += text; });
    const code = await new Promise((resolve, reject) => child.once('error', reject).once('close', resolve));
    if (code !== 0) throw failureOf(name, said);
    // (One message: a program may draw a box around each, as Storybook does.)
    if (isWritten && told.trim()) target.logger.info(told.trimEnd());
    if (said.trim()) target.logger.warn(said.trimEnd());
    // The pages and the source maps are files of the result too.
    const there = new Set(output.map((file) => file.fileName));
    const made = fs.existsSync(outdir) ? fs.realpathSync.native(outdir) : outdir;
    for (const file of fs.existsSync(list) ? fs.readFileSync(list, 'utf8').split('\n') : []) {
      if (!fs.existsSync(file)) continue;
      // (A folder may have two names, on Windows `RUNNER~1` and the long one.)
      const fileName = path.relative(made, fs.realpathSync.native(file)).split(path.sep).join('/');
      if (!/\.(?:html|map)$/.test(fileName) || fileName.startsWith('..') || there.has(fileName)) continue;
      output.push({ type: 'asset', fileName, name: undefined, names: [], originalFileName: null, originalFileNames: [], source: fs.readFileSync(file, 'utf8'), needsCodeReference: false });
    }
  } finally {
    server.close();
    for (const socket of sockets) socket.destroy();
    for (const copy of builds.keys()) if (copy.startsWith(`${key}-`)) builds.delete(copy);
    fs.rmSync(own, { recursive: true, force: true });
  }
  return { output };
}

/** `build.watch`: what Rolldown's `watch` gives. Every change is a build of its own, of the files that the last one read. */
function watchEnvironment(target) {
  const heard = new Map();
  const tell = async (event, ...values) => { for (const listener of [...(heard.get(event) ?? [])]) await listener(...values); };
  const place = fs.mkdtempSync(path.join(os.tmpdir(), 'rathkit-watch-'));
  const filter = target.config.build.watch ?? {};
  const wanted = (file) => matchesFilter({ include: filter.include, exclude: filter.exclude }, file);
  const stamp = (file) => { try { const { mtimeMs, size } = fs.statSync(file); return `${mtimeMs} ${size}`; } catch { return 'gone'; } };
  let stamps = new Map();
  let timer = null;
  let closed = false;
  const hooks = async (name, ...values) => { for (const plugin of app.list) if (handlerOf(plugin[name])) await callHook(plugin, name, values); };
  const build = async () => {
    const began = Date.now();
    const report = path.join(place, 'read.json');
    await tell('event', { code: 'START' });
    await tell('event', { code: 'BUNDLE_START' });
    target.logger.info('\nbuild started...');
    let error = null;
    let result = null;
    try { result = await buildEnvironment(target, false, { watch: report }); } catch (thrown) { error = thrown; }
    try {
      const { read, missing } = JSON.parse(fs.readFileSync(report, 'utf8'));
      // (What was looked at before the build began is what it read: a change during it is a change.)
      const files = [...read, ...missing].filter((name) => !name.endsWith('/')).map((name) => path.resolve(root, name)).filter(wanted);
      stamps = new Map(files.map((file) => [file, stamps.get(file) ?? stamp(file)]));
    } catch { /* (A build that failed early: the files stay those of the last.) */ }
    if (closed) return;
    const end = { duration: Date.now() - began, output: [outdirOf(target)], input: undefined, result: { ...[result].flat()[0], close: async () => {} } };
    if (error) {
      target.logger.error(error.message, { error });
      await tell('event', { code: 'ERROR', error, result: end.result });
    } else {
      target.logger.info(`built in ${end.duration}ms.`);
      await tell('event', { code: 'BUNDLE_END', ...end });
    }
    await tell('event', { code: 'END' });
  };
  const next = () => {
    timer = setTimeout(async () => {
      const changed = [...stamps].map(([file, was]) => [file, was, stamp(file)]).filter(([, was, now]) => was !== now);
      for (const [file, was, now] of changed) {
        stamps.set(file, now);
        const event = now === 'gone' ? 'delete' : was === 'gone' ? 'create' : 'update';
        await hooks('watchChange', file, { event });
        await tell('change', file, { event });
      }
      if (changed.length) { await tell('restart'); await build(); }
      if (!closed) next();
    }, 50);
  };
  target.logger.info('\nwatching for file changes...');
  timer = setTimeout(() => build().then(() => closed || next()), 0);
  return {
    on(event, listener) { heard.set(event, [...(heard.get(event) ?? []), listener]); return this; },
    off(event, listener) { heard.set(event, (heard.get(event) ?? []).filter((other) => other !== listener)); return this; },
    clear(event) { heard.delete(event); },
    async close() {
      if (closed) return;
      closed = true;
      clearTimeout(timer);
      await hooks('closeWatcher');
      await tell('close');
      fs.rmSync(place, { recursive: true, force: true });
    },
  };
}

/** `createBuilder(config)` of Vite, for `rkp exec`: `vite` is the real one, which reads a config file and merges it as it always does. */
export async function openBuilder(vite, inline, { single = false } = {}) {
  realVite = vite;
  const mode = inline.mode ?? 'production';
  let object = inline;
  let file;
  if (inline.configFile !== false) {
    const loaded = await vite.loadConfigFromFile({ command: 'build', mode, isSsrBuild: !!inline.build?.ssr, isPreview: false }, inline.configFile, inline.root);
    if (loaded) [object, file] = [vite.mergeConfig(loaded.config, inline), loaded.path];
  }
  const top = path.resolve(object.root ?? '.');
  await init({ root: top, config: file ?? path.join(top, 'vite.config.mjs'), object, cli: { app: true, mode, minify: object.build?.minify !== false, sourcemap: !!object.build?.sourcemap, args: [], entries: [], single } });
  app.file = fileURLToPath(import.meta.url);
  return builderOf();
}

const builderOf = () => ({ environments: app.targets, config: app.resolved, build: (target) => buildEnvironment(target), buildApp: runBuildApp });

/** Runs the `buildApp` hooks and the config's `builder.buildApp`; when none of them builds anything, every environment is built. */
async function runBuildApp() {
  const builder = builderOf();
  let own = settings.builder?.buildApp;
  const runOwn = async () => {
    const run = own;
    own = null;
    if (run) await run(builder);
  };
  for (const plugin of inHookOrder(app.list, 'buildApp')) {
    if (!handlerOf(plugin.buildApp)) continue;
    if (plugin.buildApp.order === 'post') await runOwn();
    await callHook(plugin, 'buildApp', [builder]);
  }
  await runOwn();
  const targets = Object.values(app.targets);
  if (targets.every((target) => !target.isBuilt)) for (const target of targets) await buildEnvironment(target, targets.length > 1);
}

async function buildApp() {
  if (app.rslib) return void (await buildRslib()) ?? null;
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'rathkit-app-'));
  app.dir = dir;
  app.file = path.join(dir, 'host.mjs');
  fs.writeFileSync(app.file, ownSource, { mode: 0o600 });
  try {
    await runBuildApp();
    if (app.reports) writeReports();
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
  return null;
}
