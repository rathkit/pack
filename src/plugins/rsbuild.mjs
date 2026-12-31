// ---- Rspack's native loaders, and Rsbuild ----------------------------------------------
// Rsbuild's plugins and settings end up in a configuration for Rspack, which Rsbuild itself makes (`initConfigs`). It is read as any other
// webpack configuration is, without the parts that are this bundler's own work: compiling scripts, taking style sheets out, minifying.

/** The package `name` of the project that has the configuration `file`. */
async function packageOf(name, file) {
  for (let dir = path.dirname(file); ; dir = path.dirname(dir)) {
    const home = path.join(dir, 'node_modules', ...name.split('/'));
    if (fs.existsSync(path.join(home, 'package.json'))) {
      const { exports: given, main } = JSON.parse(fs.readFileSync(path.join(home, 'package.json'), 'utf8'));
      const pick = (value) => (typeof value === 'string' ? value : value && typeof value === 'object' ? pick(value.import ?? value.node ?? value.default) : undefined);
      return import(pathToFileURL(path.join(home, pick(given?.['.'] ?? given) ?? main ?? 'dist/index.js')).href);
    }
    if (dir === path.dirname(dir)) throw new Error(`${name} is not installed: ${path.basename(file)} needs it`);
  }
}

/** Loaders for what is done here without them. */
const RSBUILD_NATIVE = /^builtin:(?:swc|lightningcss)-loader$|[\\/]compiled[\\/]style-loader[\\/]/;
/** Rsbuild's loader for `?worker`, which is done here by the query. */
const RSBUILD_WHOLE = /[\\/]@rsbuild[\\/]core[\\/]dist[\\/]workerLoader\.m?js$/;
const RSBUILD_PLUGINS = new Set(['CssExtractRspackPlugin', 'LibCssExtractPlugin']);

/** Plugins of Rsbuild's own that are about its build and not about the result. (The first empties the output folder, which is never done here.) */
const RSBUILD_LEFT_OUT = ['rsbuild:clean-output', 'rsbuild:file-size', 'rsbuild:progress', 'rsbuild:cache', 'rsbuild:lazy-compilation', 'rsbuild:rspack-profile', 'rsbuild:rsdoctor'];

/** A rule without the loaders that are not needed, or null when nothing is left of it. `seen` is given the options of the script compiler. */
function rsbuildRule(rule, seen) {
  if (!rule || typeof rule !== 'object') return rule;
  const loaderOf = (use) => String((typeof use === 'string' ? use : use?.loader) ?? '');
  const out = { ...rule };
  let took = false;
  const uses = typeof rule.use === 'function' ? null : rule.use !== undefined ? toArray(rule.use) : rule.loader ? [{ loader: rule.loader, options: rule.options }] : null;
  if (uses) {
    for (const use of uses) if (/^builtin:swc-loader$/.test(loaderOf(use))) seen(use.options ?? {});
    // (A sheet that a script gets as text is not one the output is made of, so it is minified by its loader.)
    let kept = uses.some((use) => RSBUILD_WHOLE.test(loaderOf(use))) ? [] : uses.filter((use) => !RSBUILD_NATIVE.test(loaderOf(use)) || (/lightningcss/.test(loaderOf(use)) && use.options?.minify));
    // (Beside other loaders the script compiler stays in its place: what they are given, or make, is its work.)
    if (kept.length > 0) kept = uses.filter((use) => kept.includes(use) || /^builtin:swc-loader$/.test(loaderOf(use)));
    took = kept.length < uses.length;
    delete out.loader;
    delete out.options;
    out.use = kept;
    // (A style sheet with nothing left to do is one of this bundler's.)
    if (took && kept.length === 0 && uses.some((use) => /lightningcss-loader$/.test(loaderOf(use))) && !uses.some((use) => RSBUILD_WHOLE.test(loaderOf(use)))) out.type ??= 'css/auto';
  }
  const empty = (r) => r === null || (r.use?.length === 0 && !/^(?:asset|css)/.test(r.type ?? '') && !r.oneOf && !r.rules);
  if (rule.oneOf) {
    // (A branch with nothing to do still keeps the ones after it from being used.)
    out.oneOf = rule.oneOf.map((r) => rsbuildRule(r, seen) ?? { ...r, use: [], oneOf: undefined, rules: undefined, loader: undefined });
    if (out.oneOf.every(empty)) delete out.oneOf;
  }
  if (rule.rules) {
    out.rules = rule.rules.map((r) => rsbuildRule(r, seen)).filter((r) => r !== null);
    if (out.rules.length === 0) delete out.rules;
  }
  const worked = took || rule.oneOf || rule.rules;
  return worked && !out.oneOf && !out.rules && empty({ ...out, use: out.use ?? [] }) ? null : out;
}

/** Options of the script compiler that change what a program does and are not used here. */
const unusedOptions = ({ jsc, env } = {}) => [
  jsc?.experimental?.plugins?.length && 'jsc.experimental.plugins', jsc?.transform?.constModules && 'jsc.transform.constModules', env?.mode && 'env.mode (add polyfills by hand)',
  (jsc?.target || env?.targets) && 'the target (give it with --target)',
].filter(Boolean);

/** Whether a configuration names a loader or a plugin that is left out for what is done here. */
const usesNative = (config) => {
  const inRule = (rule) => !!rule && typeof rule === 'object' && ([rule.loader, ...toArray(typeof rule.use === 'function' ? [] : rule.use ?? [])].some((use) => /^builtin:/.test(String((typeof use === 'string' ? use : use?.loader) ?? '')))
    || [...toArray(rule.oneOf ?? []), ...toArray(rule.rules ?? [])].some(inRule));
  return toArray(config.module?.rules ?? []).some(inRule) || toArray(config.plugins ?? []).some((plugin) => RSBUILD_PLUGINS.has(plugin?.constructor?.name));
};

/** A configuration for Rspack without the rules and plugins for what is done here; the settings of its script compiler are in `native`. */
function withoutNative(config, ofRsbuild = false) {
  let options = null;
  const rules = toArray(config.module?.rules ?? []).map((rule) => rsbuildRule(rule, (given) => { options ??= given; })).filter((rule) => rule !== null);
  const unused = options && !ofRsbuild ? unusedOptions(options) : [];
  if (unused.length > 0) process.stderr.write(`warning: builtin:swc-loader: not used: ${unused.join(', ')}\n`);
  const react = options?.jsc?.transform?.react;
  return {
    ...config,
    module: { ...config.module, rules },
    plugins: (config.plugins ?? []).filter((plugin) => plugin && !RSBUILD_PLUGINS.has(plugin.constructor?.name)),
    ...(react ? { native: { jsx: { mode: react.runtime ?? null, importSource: react.importSource ?? null, factory: react.pragma ?? null, fragment: react.pragmaFrag ?? null } } } : {}),
  };
}

/** The hooks around a build. Rsbuild's own build calls them, and its configuration has none of them: they are noted when a plugin registers them. */
const RSBUILD_AROUND = ['onBeforeCreateCompiler', 'onAfterCreateCompiler', 'onBeforeBuild', 'onBeforeEnvironmentCompile', 'onAfterEnvironmentCompile', 'onAfterBuild', 'onCloseBuild',
  'onBeforeDevCompile', 'onAfterDevCompile', 'onDevCompileDone', 'onBeforeStartDevServer', 'onAfterStartDevServer', 'onCloseDevServer'];

/** Notes what the plugins of `rsbuild` register for those hooks; the result calls one of them. */
function rsbuildHooks(rsbuild) {
  const noted = new Map(RSBUILD_AROUND.map((name) => [name, { pre: [], normal: [], post: [] }]));
  for (const plugin of rsbuild.getPlugins()) {
    const { setup } = plugin;
    if (typeof setup !== 'function') continue;
    plugin.setup = function (api) {
      const own = Object.fromEntries(RSBUILD_AROUND.filter((name) => typeof api[name] === 'function').map((name) => [name, (given) => {
        const { order, handler } = typeof given === 'function' ? { handler: given } : given;
        (noted.get(name)[order] ?? noted.get(name).normal).push(handler);
      }]));
      return setup.call(this, { ...api, ...own });
    };
  }
  return async (name, params) => {
    const { pre, normal, post } = noted.get(name);
    const answers = [];
    for (const handler of [...pre, ...normal, ...post]) answers.push(await handler(params));
    return answers;
  };
}

/** Calls those hooks at their time. */
const rsbuildAround = (call, environments, bundlerConfigs, name) => {
  let isFirstCompile = true;
  return {
    apply(compiler) {
      const before = async () => {
        const isWatch = !!watchMode;
        if (isFirstCompile) await call('onAfterCreateCompiler', { compiler, environments });
        await call(cli.serve ? 'onBeforeDevCompile' : 'onBeforeBuild', { bundlerConfigs, environments, isWatch, isFirstCompile });
        await call('onBeforeEnvironmentCompile', { bundlerConfig: bundlerConfigs[0], environment: environments[name], isWatch, isFirstCompile });
      };
      compiler.hooks.run.tapPromise('rathkit:rsbuild', before);
      compiler.hooks.watchRun.tapPromise('rathkit:rsbuild', before);
      compiler.hooks.done.tapPromise('rathkit:rsbuild', async (stats) => {
        const about = { isFirstCompile, stats, isWatch: !!watchMode };
        isFirstCompile = false;
        await call('onAfterEnvironmentCompile', { ...about, environment: environments[name], time: 0 });
        for (const name of cli.serve ? ['onAfterDevCompile', 'onDevCompileDone'] : ['onAfterBuild']) await call(name, { ...about, environments });
      });
      compiler.hooks.shutdown.tapPromise('rathkit:rsbuild', () => call(cli.serve ? 'onCloseDevServer' : 'onCloseBuild'));
    },
  };
};

/** `server.proxy` of Rsbuild (http-proxy-middleware) as rules of Vite's kind. */
function rsbuildProxy(proxy) {
  const rules = {};
  const given = Array.isArray(proxy) ? proxy : Object.entries(proxy ?? {}).map(([pathFilter, to]) => ({ pathFilter, ...(typeof to === 'string' ? { target: to } : to) }));
  for (const { pathFilter = '/', pathRewrite, on, bypass, ...options } of given) {
    const paths = toArray(pathFilter);
    if (paths.some((filter) => typeof filter !== 'string' || /[*!]/.test(filter))) {
      log('warn', 'server.proxy: a rule whose `pathFilter` is a function or a pattern is not used');
      continue;
    }
    const rewrites = typeof pathRewrite === 'object' && pathRewrite ? Object.entries(pathRewrite).map(([from, to]) => [new RegExp(from), to]) : [];
    // (The first that fits is used.)
    const rewrite = typeof pathRewrite === 'function' ? pathRewrite : (url) => { const found = rewrites.find(([from]) => from.test(url)); return found ? url.replace(...found) : url; };
    const rule = {
      ...options,
      ...(pathRewrite ? { rewrite } : {}),
      // (`true` leaves the request to the server, as its own address does here.)
      ...(bypass ? { bypass: async (req, res, all) => { const to = await bypass(req, res, all); return to === true ? req.url : to; } } : {}),
      configure: (events) => { for (const [event, handler] of Object.entries(on ?? {})) events.on(event, handler); },
    };
    for (const filter of paths) rules[filter] ??= rule;
  }
  return rules;
}

/** `server` of Rsbuild's configuration as that of Vite's, and a plugin for what is done around the start of the server. */
function rsbuildServer({ server: given = {} }, call, environments) {
  for (const name of ['historyApiFallback', 'htmlFallback', 'base', 'middlewareMode']) if (given[name] && given[name] !== '/' && given[name] !== true && given[name] !== 'index') log('warn', `The setting "server.${name}" is not used`);
  const { target } = given.open && typeof given.open === 'object' && !Array.isArray(given.open) ? given.open : { target: given.open };
  const folders = given.publicDir === false ? [] : toArray(given.publicDir ?? {}).map(({ name = 'public' }) => path.resolve(root, name));
  const settingsOf = { port: given.port ?? 3000, strictPort: given.strictPort, host: given.host, https: given.https, headers: given.headers, allowedHosts: given.allowedHosts, cors: given.cors, open: toArray(target)[0], proxy: rsbuildProxy(given.proxy), publicDirs: folders };
  const plugin = {
    name: 'rathkit:rsbuild-server',
    async configureServer(own) {
      const { port } = own.config.server;
      const reload = () => own.ws.send({ type: 'full-reload' });
      const server = { port, middlewares: own.middlewares, httpServer: null, sockWrite: (type) => { if (/^(?:full-reload|static-changed|content-changed)$/.test(type)) reload(); }, close: async () => {}, printUrls() {}, open: async () => {} };
      const after = [];
      for (const setup of toArray(given.setup ?? [])) after.push(await setup({ action: 'dev', server, environments }));
      after.push(...await call('onBeforeStartDevServer', { server, environments }));
      return async () => {
        for (const run of after) if (typeof run === 'function') await run();
        const routes = Object.values(environments).flatMap(({ htmlPaths }) => Object.entries(htmlPaths ?? {}).map(([entryName, file]) => ({ entryName, pathname: `/${file.replace(/(?:^|\/)index\.html$|\.html$/, '')}` })));
        await call('onAfterStartDevServer', { port, routes, environments });
      };
    },
  };
  return { settings: settingsOf, plugin };
}

/** The configuration that Rsbuild makes of an `rsbuild.config.*`, as one for webpack; what else is taken from it is in `rsbuild`. */
async function rsbuildConfig(file) {
  const core = await packageOf('@rsbuild/core', file);
  const mode = cli.mode || (cli.serve ? 'development' : 'production');
  const loaded = await core.loadConfig({ cwd: root, path: file, command: cli.serve ? 'dev' : 'build', envMode: mode });
  const content = { ...loaded.content };
  // (Rsbuild copies the public folder, and tells plugins where the output is.)
  if (cli.outdir) {
    const { distPath } = content.output ?? {};
    content.output = { ...content.output, distPath: { ...(typeof distPath === 'string' ? {} : distPath), root: path.resolve(root, cli.outdir) } };
  }
  // (Hot updates are this server's own. Without them, plugins leave out the runtimes of Rspack's.)
  if (cli.serve) content.dev = { ...content.dev, hmr: false };
  content.mode ??= mode === 'development' ? 'development' : 'production';
  const rsbuild = await core.createRsbuild({ cwd: root, config: content, loadEnv: { mode }, ...(cli.environment ? { environment: [cli.environment] } : {}) });
  rsbuild.removePlugins(RSBUILD_LEFT_OUT);
  const environments = {};
  rsbuild.addPlugins([{
    name: 'rathkit:environments',
    setup(api) {
      api.modifyRspackConfig((_config, { environment }) => {
        environments[environment.name] = environment;
      });
    },
  }]);
  const call = rsbuildHooks(rsbuild);
  const configs = await rsbuild.initConfigs({ action: cli.serve ? 'dev' : 'build' });
  if (configs.length > 1) throw new Error(`The config has several environments (${configs.map((c) => c.name).join(', ')}): name one with --environment`);
  const [made] = configs;
  await call('onBeforeCreateCompiler', { bundlerConfigs: configs, environments });
  const config = withoutNative({ ...made, module: { rules: [], ...made.module } }, true);
  const sheets = (made.plugins ?? []).find((plugin) => RSBUILD_PLUGINS.has(plugin?.constructor?.name))?.options ?? {};
  // The files of a page are modules here.
  for (const plugin of config.plugins) {
    if (plugin.constructor?.name !== 'HtmlRspackPlugin') continue;
    for (const options of [plugin.options, plugin.userOptions, plugin._args?.[0]]) if (options && typeof options === 'object' && options.scriptLoading !== 'blocking') options.scriptLoading = 'module';
  }
  config.plugins.push(rsbuildAround(call, environments, configs, made.name));
  const pattern = (value, extension) => (typeof value === 'string' ? value.replace(/\[(?:contenthash|chunkhash|fullhash|hash)(:\d+)?\]/g, '[hash$1]').replaceAll('[ext]', extension) : null);
  const output = made.output ?? {};
  config.rsbuild = {
    names: {
      entry: pattern(output.filename, '.js'), first: pattern(output.filename, '.js'), chunk: pattern(output.chunkFilename, '.js'), asset: pattern(output.assetModuleFilename, '[extname]'),
      css: pattern(sheets.filename, '.css'), cssChunk: pattern(sheets.chunkFilename, '.css'), asks: false,
    },
    platform: toArray(made.target).some((target) => /^(?:async-)?node/.test(target)) ? 'node' : 'browser',
  };
  if (cli.serve) {
    if (config.rsbuild.platform === 'node') throw new Error(`The environment "${made.name}" is for Node: the development server runs the program in a browser`);
    const { settings: server, plugin } = rsbuildServer({
      // (What plugins made of it. Which hosts and origins are answered is only what the config itself says: Rsbuild answers any host without it.)
      server: { ...rsbuild.getNormalizedConfig().server, cors: content.server?.cors, allowedHosts: content.server?.allowedHosts },
    }, call, environments);
    config.server = server;
    config.plugins.push(plugin);
  }
  // (It has been chosen.)
  cli.environment = undefined;
  return config;
}
