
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
  const whole = await realVite.resolveConfig({ ...rest, ...kept, root, mode: cli.mode, define: configOptions.define, resolve: { ...rest.resolve, alias: configOptions.alias }, configFile: false }, 'build', cli.mode, process.env.NODE_ENV);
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
  const tell = async (config) => {
    for (const plugin of inHookOrder(list, 'configResolved')) {
      const hook = handlerOf(plugin.configResolved);
      if (hook) await hook.call(createContext(plugin), config);
    }
  };
  await tell(resolved);
  // A builder of Vite's that does not share its config resolves it again for each environment, with what that one builds: the plugins of a
  // framework are the same ones each time, and know the entries by the last (Astro names the server's file so).
  if (guest && settings.builder?.sharedConfigBuild !== true) for (const own of Object.values(resolved.environments)) if (own.build) await tell({ ...resolved, build: own.build });
  for (const added of resolved.plugins.slice(list.length)) list.push(...(await normalizePlugin(added)));
  const targets = Object.fromEntries(names.map((name) => {
    const own = resolved.environments[name];
    const target = { name, mode: 'build', config: { ...resolved, ...own, define: { ...configOptions.define, ...own.define } }, plugins: list, logger: resolved.logger, isBuilt: false, getTopLevelConfig: () => resolved };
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
function commandOf(target) {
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
  const args = ['bundle', ...given, '--config', configPath, '--mode', cli.mode ?? 'production', '--environment', target.name, '--splitting', '--outdir', outdirOf(target)];
  if (target.config.consumer === 'client') args.push('--platform-browser');
  // (As in Vite, the code of a server is minified only when its environment asks for it.)
  if (settings.environments[target.name]?.build?.minify ?? (target.config.consumer === 'client' && cli.minify)) args.push('--minify');
  if (build.sourcemap && !given.some((arg) => arg.startsWith('--sourcemap'))) args.push(build.sourcemap === 'inline' ? '--sourcemap=inline' : build.sourcemap === 'hidden' ? '--sourcemap=external' : '--sourcemap');
  return args;
}

/**
 * `builder.build(environment)`: the finished files, as Rollup's `generate` and `write` give them. `mayBeNone`: a project need not have a page (an app
 * that is only a server has the environment `client` all the same).
 */
async function buildEnvironment(target, mayBeNone = false) {
  if (!app.targets[target?.name]) throw new Error('builder.build() needs one of builder.environments');
  const { name } = target;
  // A framework may have changed what its builder says since (Astro sets the entries of the page once it knows them).
  const { options } = app.environments[name];
  options.build = { ...options.build, outDir: target.config.build.outDir, rolldownOptions: target.config.build.rolldownOptions };
  // (Counted for the whole process: a framework may open several builders, and a copy of the host is loaded once for each address.)
  const key = String((globalThis[BUILDS] = (globalThis[BUILDS] ?? 0) + 1));
  const token = crypto.randomBytes(24).toString('hex');
  let output = [];
  const collector = {
    name: 'rathkit:output',
    renderStart: {
      order: 'pre',
      handler() {
        emptyOutdir(target);
        // The files of `publicDir` go beside those of a page, first: a file of the build wins.
        const { publicDir, build } = target.config;
        if (target.config.consumer === 'client' && build.copyPublicDir !== false && publicDir && fs.existsSync(publicDir)) {
          fs.cpSync(publicDir, outdirOf(target), { recursive: true });
          target.copied = publicFiles(publicDir, outdirOf(target));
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
    builds.set(copy, { key, socket, token, target, collector, environment: app.environments[name], mayBeNone, list: app.list, shared: app.sharesAll ? app.shared : null, minifyWorkers: !!(settings.environments.client?.build?.minify ?? cli.minify) });
    import(`${pathToFileURL(app.file).href}?build=${copy}`).catch((error) => { log('error', error?.stack ?? error); socket.destroy(); });
  });
  await new Promise((resolve, reject) => server.once('error', reject).listen(0, '127.0.0.1', resolve));
  try {
    // What the build prints goes where this process prints: its own standard output is the line to the program that started it.
    const child = spawn(process.env.RATHKIT_EXE, commandOf(target), { cwd: root, stdio: ['ignore', 2, 2], env: { ...process.env, RATHKIT_APP: '', RATHKIT_BUILD_HOST: `${server.address().port}:${token}` } });
    const code = await new Promise((resolve, reject) => child.once('error', reject).once('exit', resolve));
    if (code !== 0) throw new Error(`the build of the environment "${name}" failed`);
  } finally {
    server.close();
    for (const socket of sockets) socket.destroy();
    for (const copy of builds.keys()) if (copy.startsWith(`${key}-`)) builds.delete(copy);
  }
  target.isBuilt = true;
  return { output };
}

/** `createBuilder(config)` of Vite, for `rkp exec`: `vite` is the real one, which reads a config file and merges it as it always does. */
export async function openBuilder(vite, inline) {
  realVite = vite;
  const mode = inline.mode ?? 'production';
  let object = inline;
  let file;
  if (inline.configFile !== false) {
    const loaded = await vite.loadConfigFromFile({ command: 'build', mode, isSsrBuild: !!inline.build?.ssr, isPreview: false }, inline.configFile, inline.root);
    if (loaded) [object, file] = [vite.mergeConfig(loaded.config, inline), loaded.path];
  }
  const top = path.resolve(object.root ?? '.');
  await init({ root: top, config: file ?? path.join(top, 'vite.config.mjs'), object, cli: { app: true, mode, minify: object.build?.minify !== false, sourcemap: !!object.build?.sourcemap, args: [], entries: [] } });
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
