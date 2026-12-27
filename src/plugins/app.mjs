
// ---- `rkp bundle --app`: every environment of a Vite config, as its plugins' `buildApp` hooks ask ----------------------------

/** The builder that `buildApp` hooks get, once `init` has read the config. */
let app = null;

/** Ends `init` for an app: the environments are resolved, and nothing is built by this program itself. */
async function resolveApp({ config, list, hookExternals, environmentNamed }) {
  // (As in Vite, there is a server's environment in a build when the config says anything about one.)
  const names = [...new Set(['client', ...(settings.ssr || settings.build?.ssr ? ['ssr'] : []), ...Object.keys(settings.environments ?? {})])];
  const environments = {};
  for (const name of names) environments[name] = await environmentNamed(name);
  settings.environments = Object.fromEntries(names.map((name) => [name, environments[name].options]));
  environment = environments.client;
  const resolved = viteConfig();
  resolved.plugins = [...list];
  for (const plugin of inHookOrder(list, 'configResolved')) {
    const hook = handlerOf(plugin.configResolved);
    if (hook) await hook.call(createContext(plugin), resolved);
  }
  for (const added of resolved.plugins.slice(list.length)) list.push(...(await normalizePlugin(added)));
  const targets = Object.fromEntries(names.map((name) => {
    const own = resolved.environments[name];
    const target = { name, mode: 'build', config: { ...resolved, ...own, define: { ...configOptions.define, ...own.define } }, plugins: list, logger: resolved.logger, isBuilt: false, getTopLevelConfig: () => resolved };
    return [name, target];
  }));
  app = { list, environments, targets, resolved, shared: { config, list, hookExternals, settings, configOptions, resolved } };
  // Vite's `builder.sharedConfigBuild`: the builds use this config and its plugins, not each one its own.
  app.sharesAll = settings.builder?.sharedConfigBuild === true || settings.builder?.sharedPlugins === true;
  return { plugins: list.map((p) => p.name ?? 'anonymous'), hooks: {}, define: [], input: [] };
}

/** The command line of one environment's build: that of the app, with what the config says about the environment. */
function commandOf(target) {
  const { build } = target.config;
  const given = [];
  for (let i = 0; i < cli.args.length; i++) {
    const arg = cli.args[i];
    if (arg === '--app' || arg === '--minify') continue;
    if (['--outdir', '--config', '--mode'].includes(arg)) i++;
    else if (!/^--(?:outdir|config|mode)=/.test(arg)) given.push(arg);
  }
  const outdir = settings.environments[target.name]?.build?.outDir ?? settings.build?.outDir ?? (target.name === 'client' ? cli.outdir ?? 'dist' : path.join(cli.outdir ?? 'dist', target.name));
  const args = ['bundle', ...given, '--config', configPath, '--mode', cli.mode ?? 'production', '--environment', target.name, '--splitting', '--outdir', path.resolve(root, outdir)];
  if (target.config.consumer === 'client') args.push('--platform-browser');
  // (As in Vite, the code of a server is minified only when its environment asks for it.)
  if (settings.environments[target.name]?.build?.minify ?? (target.config.consumer === 'client' && cli.minify)) args.push('--minify');
  if (build.sourcemap && !given.some((arg) => arg.startsWith('--sourcemap'))) args.push(build.sourcemap === 'inline' ? '--sourcemap=inline' : build.sourcemap === 'hidden' ? '--sourcemap=external' : '--sourcemap');
  return args;
}

/** `builder.build(environment)`: the finished files, as Rollup's `generate` and `write` give them. */
async function buildEnvironment(target) {
  if (!app.targets[target?.name]) throw new Error('builder.build() needs one of builder.environments');
  const { name } = target;
  const key = String((app.builds = (app.builds ?? 0) + 1));
  const token = crypto.randomBytes(24).toString('hex');
  let output = [];
  const collector = { name: 'rathkit:output', writeBundle(_options, bundle) { output = Object.values(bundle); } };
  const builds = (globalThis[HOSTED] ??= new Map());
  const sockets = new Set();
  const server = net.createServer((socket) => {
    sockets.add(socket);
    socket.on('error', () => {});
    socket.pause();
    const copy = `${key}-${sockets.size}`;
    builds.set(copy, { key, socket, token, target, collector, environment: app.environments[name], list: app.list, shared: app.sharesAll ? app.shared : null });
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

/** Runs the `buildApp` hooks and the config's `builder.buildApp`; when none of them builds anything, every environment is built. */
async function buildApp() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'rathkit-app-'));
  app.file = path.join(dir, 'host.mjs');
  fs.writeFileSync(app.file, ownSource, { mode: 0o600 });
  const builder = { environments: app.targets, config: app.resolved, build: buildEnvironment };
  let own = settings.builder?.buildApp;
  const runOwn = async () => {
    const run = own;
    own = null;
    if (run) await run(builder);
  };
  builder.buildApp = buildApp;
  try {
    for (const plugin of inHookOrder(app.list, 'buildApp')) {
      if (!handlerOf(plugin.buildApp)) continue;
      if (plugin.buildApp.order === 'post') await runOwn();
      await callHook(plugin, 'buildApp', [builder]);
    }
    await runOwn();
    const targets = Object.values(app.targets);
    if (targets.every((target) => !target.isBuilt)) for (const target of targets) await buildEnvironment(target);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
  return null;
}
