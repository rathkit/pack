// Vitest under `rkp exec`: Vitest, its server (Vite's) and the plugins stay as they are, and the modules that no plugin of the project changes are
// made ready by Pack. Vite does that one module after another, as the tests ask for them; Pack reads what the tests need in one go.
//
// Each import is resolved by Vite, so that its plugins and aliases have their say, and a module Pack does not give is made by Vite as before.
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { basename, dirname, isAbsolute, resolve } from 'node:path';

/** Vite's own plugins, whose work on a script is in what Pack writes, or that have nothing to do with one. */
const VITE_PLUGINS = new Set(
  'alias vite:pre-alias vite:build-html vite:resolve-dev vite:resolve-builtin vite:modulepreload-polyfill vite:html-inline-proxy vite:css vite:oxc vite:esbuild vite:json vite:wasm-helper vite:wasm-fallback vite:worker vite:asset vite:define vite:css-post vite:worker-import-meta-url vite:asset-import-meta-url vite:dynamic-import-vars vite:import-glob vite:client-inject vite:css-analysis vite:import-analysis vite:resolve vite:optimized-deps vite:watch-package-data vite:forward-console'.split(' '),
);
const isKnown = (name) => VITE_PLUGINS.has(name) || /^(vitest(:|$)|builtin:|rathkit:|vite:resolve-builtin:)/.test(name);
/** A test file with one of these is rewritten by Vitest. */
const MOCKS = /\b(?:vi|vitest)\s*\.\s*(?:mock|unmock|doMock|doUnmock|hoisted|importActual|importMock)\b/;
const debug = process.env.RATHKIT_PLUGIN_DEBUG === '1';
const SCRIPT = /\.[cm]?[jt]sx?$/;
/** What Vite's `client` environment asks for as it is: all else gets the query `import`. */
const PLAIN = /\.(?:[jt]sx?|m[jt]s|vue|marko|svelte|astro|imba|mdx|css|less|sass|scss|styl|stylus|pcss|postcss|sss)(?:$|\?)|(?:^|\/)[^./?]+(?:$|\?)/;
/** Files that Vite's `client` environment gives an address of their own. */
const ADDRESSES = /\bnew\s+(?:URL|Worker|SharedWorker)\b/;

/** Whether a part of a hook's filter lets `text` through. A glob counts as one that does. */
function passes(filter, text) {
  if (filter == null) return true;
  const some = (list) => [list].flat().some((f) => (f instanceof RegExp ? ((f.lastIndex = 0), f.test(text)) : true));
  if (filter instanceof RegExp || Array.isArray(filter) || typeof filter !== 'object') return some(filter);
  // (Of what a filter leaves out, only a pattern is sure.)
  if (filter.exclude != null && [filter.exclude].flat().some((f) => f instanceof RegExp && ((f.lastIndex = 0), f.test(text)))) return false;
  return filter.include == null || some(filter.include);
}
const applies = (hook, id, code) => typeof hook === 'function' || !hook.filter || Array.isArray(hook.filter) || (passes(hook.filter.id, id) && passes(hook.filter.code, code));

/** What a configuration says about JSX, to `oxc` (Vite 8) or `esbuild`. `null` when that is not something Pack does. */
function jsxSettings({ oxc, esbuild }) {
  const given = oxc?.jsx ?? (esbuild ? { runtime: esbuild.jsx === 'transform' ? 'classic' : esbuild.jsx, importSource: esbuild.jsxImportSource, pragma: esbuild.jsxFactory, pragmaFrag: esbuild.jsxFragment, development: esbuild.jsxDev } : {});
  const jsx = given === 'react' ? { runtime: 'classic' } : given === 'react-jsx' ? { runtime: 'automatic' } : given;
  if (typeof jsx !== 'object' || jsx.runtime === 'preserve') return null;
  return { runtime: jsx.runtime, importSource: jsx.importSource, factory: jsx.pragma, fragment: jsx.pragmaFrag, dev: jsx.development ?? true };
}

/** Asks Pack for the modules that `entries` need, by file: a line of JSON each. */
function ask(request) {
  return new Promise((done) => {
    const child = spawn(process.env.RATHKIT_EXE, ['--runner-modules'], { stdio: ['pipe', 'pipe', debug ? 'inherit' : 'ignore'] });
    const parts = [];
    child.on('error', () => done(new Map()));
    child.stdout.on('data', (part) => parts.push(part));
    child.on('close', (status) => {
      const found = new Map();
      if (status === 0) {
        for (const line of Buffer.concat(parts).toString().split('\n')) {
          if (line) found.set(JSON.parse(line.slice(8, line.indexOf(line.includes(',"code":') ? ',"code":' : '}'))).replaceAll('\\', '/'), line);
        }
      }
      done(found);
    });
    child.stdin.on('error', () => {});
    child.stdin.end(JSON.stringify(request));
  });
}

const OURS = 'rathkit:';

/**
 * A configuration for Vite's server as it is, or if it is one of Vitest's, with a plugin of ours. (Vitest 5 has Vite read the configuration first,
 * and gives the server what came of it; the plugin is in that already.)
 */
export function forVitest(config) {
  const plugins = [config?.plugins ?? []].flat(Infinity);
  if (typeof config?.getSortedPluginHooks === 'function' || !plugins.some((p) => /^vitest(:|$)/.test(p?.name ?? ''))) return config;
  const shared = { projects: [] };
  // Vitest keeps the modules on the disk under a key with the names of all plugins: this name keeps what a version of Pack made apart.
  const ours = { name: OURS + process.env.RATHKIT_VERSION, api: shared, configureVitest: ({ project }) => void shared.projects.push(project) };
  return { ...config, plugins: [...config.plugins, ours] };
}

export function attach(server) {
  const shared = server.config.plugins.find((p) => p.name.startsWith(OURS))?.api;
  const { config } = server;
  const test = config.test;
  // (What the browser runs, and code that is counted, are not made here yet.)
  if (!shared || !test || !process.env.RATHKIT_EXE || test.browser?.enabled || test.coverage?.enabled || config.oxc === false || (!config.oxc && config.esbuild === false)) return;
  const root = config.root;
  const alias = {};
  for (const { find, replacement } of config.resolve.alias) if (typeof find === 'string') alias[find] = replacement;
  const jsx = jsxSettings(config);
  if (!jsx) return;
  const define = {};
  for (const [key, value] of Object.entries(config.define ?? {})) if (value !== key) define[key] = typeof value === 'string' ? value : JSON.stringify(value) ?? 'undefined';
  const request = (entries, environment) => {
    return {
      root,
      entries,
      alias,
      define,
      jsx,
      target: [config.oxc?.target ?? config.esbuild?.target].flat().filter((t) => typeof t === 'string').join(','),
      conditions: environment.config.resolve.conditions.map((c) => (c === 'development|production' ? (config.isProduction ? 'production' : 'development') : c)),
    };
  };
  for (const environment of Object.values(server.environments)) {
    // (Packages that Vite bundles ahead are imported in a way of their own.)
    if (environment.config.dev.moduleRunnerTransform && !environment.depsOptimizer) attachTo(environment, request, root, server, shared);
  }
}

function attachTo(environment, request, root, server, shared) {
  const own = environment.plugins.filter((p) => !isKnown(p.name));
  const changes = own.filter((p) => p.transform).map((p) => p.transform);
  const loads = own.some((p) => p.load);
  // A plugin of the project's that looks at every module: they are all its.
  if (changes.some((hook) => applies(hook, resolve(root, 'a.ts'), '') && applies(hook, resolve(root, 'a.js'), '') && !hook.filter)) return;
  const byVite = environment.transformRequest.bind(environment);
  const graph = environment.moduleGraph;
  const isClient = environment.config.consumer === 'client';
  const values = JSON.stringify({ BASE_URL: '/', ...server.config.env, SSR: !isClient });
  const resolved = new Map();
  const pending = new Map();
  const entries = new Set();
  const filled = new Map();
  let asked;
  const first = async () => {
    for (const project of shared.projects) {
      const { testFiles } = await project.globTestFiles();
      for (const file of [...testFiles, ...(project.config.setupFiles ?? [])]) if (existsSync(file)) entries.add(file.replaceAll('\\', '/'));
    }
    return entries.size ? ask(request([...entries], environment)) : new Map();
  };
  /**
   * What Pack says of a file. One it was not told of (a test imports the package by its own name, a plugin finds the file) is asked for when it
   * comes up, with those that come up at the same time.
   */
  let more = null;
  let left = 30;
  const lineOf = async (id) => {
    const found = await (asked ??= first());
    if (found.has(id) || !entries.size) return found.get(id);
    if (!more) {
      if (left-- <= 0) return null;
      const files = [];
      const answer = new Promise((done) => setTimeout(done, 5)).then(() => {
        more = null;
        return ask(request(files, environment));
      });
      more = { files, answer: answer.then((lines) => lines.forEach((line, file) => found.has(file) || found.set(file, line))) };
    }
    more.files.push(id);
    await more.answer;
    // (Asked for once.)
    if (!found.has(id)) found.set(id, null);
    return found.get(id);
  };
  // What a file that comes or goes means for the imports is not worked out: from then on Vite answers.
  const forget = () => { asked = Promise.resolve(new Map()); left = 0; resolved.clear(); };
  server.watcher.on('add', forget);
  server.watcher.on('unlink', forget);

  /** The address that Vite gives an import, as its import analysis writes it. */
  const address = (specifier, importer) => {
    const key = `${specifier}\0${dirname(importer)}`;
    if (!resolved.has(key)) {
      resolved.set(key, environment.pluginContainer.resolveId(specifier, importer).then((found) => {
        if (!found || found.external || !found.id) return null;
        const { id } = found;
        environment.safeModulePaths?.addId?.(id);
        let url = id;
        if (id.startsWith(`${root}/`)) url = id.slice(root.length);
        else if (isAbsolute(id) && existsSync(id.split('?')[0])) url = `/@fs/${id.replace(/^\//, '')}`;
        if (isClient && !PLAIN.test(url)) url = url.includes('?') ? url.replace('?', '?import&') : `${url}?import`;
        return url[0] === '/' ? url : `/@id/${url.replace('\0', '__x00__')}`;
      }));
    }
    return resolved.get(key);
  };

  const byPack = async (module) => {
    const { id, file } = module;
    if (!id || id !== file || !SCRIPT.test(id) || id.includes('/node_modules/')) return null;
    const line = await lineOf(id);
    if (!line) return null;
    const made = JSON.parse(line);
    if (made.code === undefined) return null;
    const source = made.source ?? made.map.sourcesContent[0];
    if (made.map.sources.length > 1 || source === undefined || MOCKS.test(source) || (isClient && ADDRESSES.test(source)) || changes.some((hook) => applies(hook, id, source))) return null;
    // The file may have changed since.
    if ((await readFile(id, 'utf8')) !== source || (loads && (await environment.pluginContainer.load(id)) != null)) return null;
    const [deps, dynamicDeps] = await Promise.all([made.deps, made.dynamicDeps].map((list) => Promise.all(list.map(([, specifier]) => address(specifier, id)))));
    if (deps.includes(null) || dynamicDeps.some((d, i) => d !== made.dynamicDeps[i][0])) return null;
    // The imports are the first lines of the module, one each and in order.
    let { code } = made;
    let at = 0;
    for (const [i, [name]] of made.deps.entries()) {
      const call = `await __vite_ssr_import__(${JSON.stringify(name)}`;
      at = code.indexOf(call, at);
      if (at < 0) return null;
      if (deps[i] !== name) code = `${code.slice(0, at)}await __vite_ssr_import__(${JSON.stringify(deps[i])}${code.slice(at + call.length)}`;
    }
    const all = new Set([...deps, ...dynamicDeps]);
    await graph.updateModuleInfo(module, all, null, new Set(), null, false, all);
    // What `import.meta.env` is where Vitest has no values of its own: the line that Vite adds.
    const env = code.includes('__vite_ssr_import_meta__.env)') ? `__vite_ssr_import_meta__.env = ${values};\n` : '';
    code = env + code;
    const map = { version: 3, mappings: (env && ';') + made.map.mappings, names: made.map.names, ignoreList: [], sources: [basename(id)], sourcesContent: [source] };
    return (module.transformResult = { code, map, ssr: true, deps: [...new Set(deps)], dynamicDeps: [...new Set(dynamicDeps)] });
  };

  const counts = { pack: 0, vite: [] };
  if (debug) process.on('exit', () => process.stderr.write(`runner ${environment.name}: ${counts.pack} modules by Pack, ${counts.vite.length} by Vite: ${counts.vite.slice(0, 40).join(' ')}\n`));
  /**
   * A worker asks for the modules of a test file one by one, but first, and once, for all that are ready. So all that a test file imports is made
   * ready before the file itself is given. (Through a part of Vitest that is not public: without it the worker asks as usual.)
   */
  const fill = async (module, ready) => {
    const service = shared.projects[0]?._transformService;
    if (typeof service?.fetch !== 'function') return;
    const one = (dep) => {
      if (!filled.has(dep)) {
        filled.set(dep, (async () => {
          if (!dep.id || !ready.has(dep.id)) return;
          await service.fetch(dep.url, undefined, environment, true);
          await Promise.all([...dep.importedModules].filter((next) => next !== dep).map((next) => void one(next)));
        })().catch(() => {}));
      }
      return filled.get(dep);
    };
    for (const dep of module.importedModules) one(dep);
    // (Modules may import each other in a circle, so no module waits for another: all that were begun are waited for.)
    for (let n = -1; n !== filled.size; ) {
      n = filled.size;
      await Promise.all(filled.values());
    }
  };

  environment.transformRequest = async (url, options) => {
    if (url.includes('?')) return byVite(url, options);
    const module = await graph.ensureEntryFromUrl(url).catch(() => null);
    if (!module || module.transformResult) return byVite(url, options);
    const made = !pending.has(module);
    if (made) pending.set(module, byPack(module).catch((error) => (debug && console.error(error), null)).finally(() => pending.delete(module)));
    const result = await pending.get(module);
    if (made && debug) result ? counts.pack++ : counts.vite.push(url);
    const given = result ?? (await byVite(url, options));
    if (entries.has(module.id)) await fill(module, await asked);
    return given;
  };
}
