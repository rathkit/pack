// Vite's functions, answered by Pack: for `rkp('vite', config)` of the npm package, and for what imports Vite under `rkp exec` (see exec.mjs). The
// project's own Vite reads and merges the configuration, as it always does; the plugins stay the objects they are, in this process.
import { spawn } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import { createRequire } from 'node:module';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const host = new URL('./host.mjs', import.meta.url).href;
let count = 0;

/** The Vite that the project of a configuration has. */
async function viteOf(config) {
  const places = [path.resolve(config?.root ?? '.'), process.cwd()];
  for (const place of places) {
    let file;
    try { file = createRequire(path.join(place, 'package.json')).resolve('vite'); } catch { continue; }
    return import(pathToFileURL(file).href);
  }
  throw new Error(`rkp: Vite is not installed in ${places[0]}: rkp('vite', config) reads the configuration with the project's own`);
}

/** (A copy of the host for each builder: what it knows of a project is its own.) */
const open = async (vite, config, how) => (await import(`${host}?app=${process.pid}-${++count}-${Date.now()}`)).openBuilder(vite, config ?? {}, how);

/** The names of the plugins that Vite has without a configuration. */
const ownNames = new Map();
async function ownPlugins(vite) {
  if (!ownNames.has(vite)) ownNames.set(vite, vite.resolveConfig({ configFile: false, logLevel: 'silent' }, 'serve').then(({ plugins }) => new Set(plugins.map(({ name }) => name))));
  return ownNames.get(vite);
}

/** The pages of a project that Pack is to make: those that the configuration names, or its `index.html`. */
function entriesOf({ root, environments, build }) {
  const input = (environments?.client?.build ?? build).rolldownOptions?.input ?? (environments?.client?.build ?? build).rollupOptions?.input ?? 'index.html';
  const files = (typeof input === 'string' ? [input] : Object.values(input)).map((file) => path.resolve(root, file));
  return files.filter((file) => /\.html$/i.test(file) && fs.existsSync(file));
}

/** The settings that the host reads from a configuration (see `MERGED` there). */
const SETTINGS = ['ssr', 'environments', 'build', 'builder', 'experimental', 'base', 'publicDir', 'logLevel', 'worker', 'server'];
/** Hooks that Vite's server calls itself, once for the whole server. */
const CALLED = ['buildStart', 'buildEnd', 'closeBundle', 'watchChange', 'closeWatcher', 'options'];

/**
 * Pack's server behind one of Vite's. The server is Vite's, with its middlewares, its watcher and its modules for the server side. What the pages
 * load is made by Pack, with the same plugins: `page` gives an html file its built scripts, and `answer` has the files.
 */
function behind(server, known) {
  const { config } = server;
  const pages = entriesOf(config);
  const listeners = new Map();
  const waiting = new Map();
  const sockets = new Set();
  const key = `vite-${process.pid}-${++count}`;
  const token = crypto.randomBytes(24).toString('hex');
  let inside = null;
  let child = null;
  let line = null;
  let ready = null;
  let closed = false;

  // Plugins say that a module is out of date, which no file tells Pack of: it is asked for a build (`signal` is a file that it watches). What is
  // said at the same time is one build, and what is sent to the pages waits for it.
  const signal = path.join(fs.realpathSync.native(os.tmpdir()), `rathkit-again-${key}`);
  let asked = null;
  const again = (ids = []) => {
    if (!ready || closed) return;
    if (!asked) {
      const made = { ids: new Set() };
      made.done = new Promise((resolve) => { made.end = resolve; });
      asked = made;
      setTimeout(() => {
        fs.writeFileSync(signal, String(++count));
        setTimeout(made.end, 3000).unref();
      }, 5);
    }
    for (const id of ids) asked.ids.add(id);
  };

  const user = config.plugins.filter(({ name }) => !known.has(name) && !name.startsWith('rathkit:'));
  const list = user.map((plugin) => Object.create(plugin, Object.fromEntries(CALLED.map((name) => [name, { value: undefined, enumerable: true }]))));
  const asksHot = user.some((plugin) => plugin.hotUpdate || plugin.handleHotUpdate);
  /** What the hooks for a changed file said of it: Vite's server asks them, and tells us (`told`). */
  const verdict = (file) => {
    const name = file.replaceAll('\\', '/');
    if (!waiting.has(name)) {
      let tell;
      const said = new Promise((resolve) => { tell = resolve; });
      waiting.set(name, { said, tell });
    }
    return [waiting.get(name), name];
  };
  const dev = {
    server,
    listeners,
    open(own) {
      inside = own;
      return config.base.startsWith('/') ? config.base : '/';
    },
    async hotUpdate(file) {
      if (file.endsWith(path.basename(signal))) return [...(asked?.ids ?? [])];
      if (!asksHot) return null;
      const [{ said }, name] = verdict(file);
      // (A file that Vite does not watch is never spoken of.)
      const answer = await Promise.race([said, new Promise((resolve) => setTimeout(resolve, 1000, null).unref())]);
      waiting.delete(name);
      return answer;
    },
  };

  const begin = async () => {
    const builds = (globalThis[Symbol.for('rathkit.hosted-builds')] ??= new Map());
    const alias = config.resolve.alias.filter(({ replacement }) => typeof replacement !== 'string' || !/[\\/]vite[\\/]dist[\\/]client[\\/]/.test(replacement));
    const { plugins: _plugins, ...rest } = config;
    // (What Vite says of the surroundings: which files it read them from, and whether this is for production, is its to say.)
    const define = { ...Object.fromEntries(Object.entries(config.env).map(([name, value]) => [`import.meta.env.${name}`, JSON.stringify(value)])), ...config.define };
    const shared = { config: rest, list, hookExternals: [], settings: Object.fromEntries(SETTINGS.map((name) => [name, config[name]])), configOptions: { define, alias }, resolved: config };
    const own = config.environments.client;
    const environment = { name: 'client', server: false, options: { ...own, define: { ...define, ...own.define } } };
    const target = { name: 'client', config: { ...config, ...own, define: { ...define, ...own.define } } };
    const local = line = net.createServer({ noDelay: true }, (socket) => {
      sockets.add(socket);
      socket.on('error', () => {});
      socket.pause();
      const copy = `${key}-${sockets.size}`;
      builds.set(copy, { key, socket, token, target, environment, list, shared, dev });
      import(`${host}?build=${copy}`).catch((error) => { config.logger.error(String(error?.stack ?? error)); socket.destroy(); });
    });
    await new Promise((resolve, reject) => local.once('error', reject).once('close', resolve).listen(0, '127.0.0.1', resolve));
    if (closed) throw new Error('The server is closed');
    fs.writeFileSync(signal, '');
    const file = config.configFile ?? path.join(config.root, 'vite.config.mjs');
    const args = ['serve', ...pages, '--config', file, '--mode', config.mode, '--platform-browser', '--host', '127.0.0.1', '--port', '0', ...(config.server.hmr === false ? [] : ['--hmr', ...(config.isProduction ? ['--no-react-refresh'] : [])])];
    child = spawn(process.env.RATHKIT_EXE, args, { cwd: config.root, stdio: ['ignore', 'pipe', 'pipe'], env: { ...process.env, RATHKIT_APP: '', RATHKIT_BUILD_HOST: `${line.address().port}:${token}`, RATHKIT_REBUILD_FILE: signal } });
    const stop = () => child.kill();
    process.once('exit', stop);
    let said = '';
    child.stderr.setEncoding('utf8').on('data', (text) => {
      said = (said + text).slice(-10000);
      // (A build is done, or has failed.)
      if (asked && /^(?:rebuilt in |(?:\S+: )?error: )/m.test(text)) { asked.end(); asked = null; }
      const shown = text.replace(/^(?:watching \d+ files? .*|rebuilt in \d.*)\n?/gm, '').trimEnd();
      if (shown) config.logger[/^(?:\S+: )?error: /m.test(shown) ? 'error' : /^(?:\S+: )?warning: /m.test(shown) ? 'warn' : 'info'](shown);
    });
    return new Promise((resolve, reject) => {
      let out = '';
      child.stdout.setEncoding('utf8').on('data', (text) => {
        out = (out + text).slice(-10000);
        const found = /serving at http:\/\/\S+:(\d+)/.exec(out);
        if (found) resolve(Number(found[1]));
      });
      child.once('error', reject);
      child.once('close', () => {
        process.removeListener('exit', stop);
        ready = null;
        reject(new Error(`rkp: the server of the pages ended${said.trim() ? `:\n${said.trim()}` : ''}`));
      });
    });
  };
  const start = () => {
    if (closed) return Promise.reject(new Error('The server is closed'));
    if (!ready) (ready = begin()).catch(() => {});
    return ready;
  };
  const ask = async (method, url, headers = {}, body) => {
    const port = await start();
    return new Promise((resolve, reject) => http.request({ host: '127.0.0.1', port, method, path: url, headers }, resolve).once('error', reject).end(body));
  };

  return {
    isNeeded: pages.length > 0,
    start,
    listeners,
    again,
    send(payload) {
      const send = () => inside?.send({ event: 'ws', payload: JSON.stringify(payload) });
      if (asked) asked.done.then(send);
      else send();
    },
    /** `null`: a page with a script that Pack does not have. */
    async page(url, html, originalUrl) {
      await start();
      const name = url.split(/[?#]/)[0];
      const file = name.endsWith('/') ? `${name}index.html` : name;
      const changed = await inside.transformIndexHtml(html, url, null, originalUrl);
      const answer = await ask('POST', `/__rathkit/page?${file}`, { 'content-type': 'text/html' }, changed);
      const parts = [];
      for await (const part of answer) parts.push(part);
      return answer.statusCode === 200 ? Buffer.concat(parts).toString() : null;
    },
    /** Answers with a file that Pack has made, or not at all. */
    async answer(req, res, next) {
      const isOurs = /^\/(?:.*\/)?__rathkit\//.test(req.url);
      if (!isOurs && req.method !== 'GET' && req.method !== 'HEAD') return next();
      let { url } = req;
      if (config.base !== '/' && url.startsWith(config.base)) url = url.slice(config.base.length - 1);
      let answer;
      try {
        const { accept, 'content-type': type, 'content-length': length } = req.headers;
        const port = await start();
        answer = await new Promise((resolve, reject) => {
          const asked = http.request({ host: '127.0.0.1', port, method: req.method, path: url, headers: { ...(accept && { accept }), ...(type && { 'content-type': type }), ...(length && { 'content-length': length }) } }, resolve).once('error', reject);
          if (isOurs && req.method === 'POST') req.pipe(asked);
          else asked.end();
          res.once('close', () => asked.destroy());
        });
      } catch (error) {
        return closed ? res.destroy() : next(error);
      }
      if (answer.statusCode === 404) return answer.resume(), next();
      res.statusCode = answer.statusCode;
      for (const name of ['content-type', 'cache-control', 'content-length']) if (answer.headers[name]) res.setHeader(name, answer.headers[name]);
      for (const [name, value] of Object.entries(config.server.headers ?? {})) if (value !== undefined) res.setHeader(name, value);
      answer.once('error', () => res.destroy()).pipe(res);
    },
    /** What the last of the `hotUpdate` hooks is given: `null` when they left the modules as they were. */
    told(file, modules, before) {
      const same = before.length === modules.length && before.every((module) => modules.some(({ id }) => id === module.id));
      const [{ tell }, name] = verdict(file);
      const ids = modules.map(({ id }) => id).filter(Boolean);
      tell(same ? null : ids);
      // (A file that Pack has not read: nothing but the hook says what it means.)
      if (!same && ids.length > 0 && !inside?.moduleGraph.getModulesByFile(file)?.size) again(ids);
      setTimeout(() => waiting.delete(name), 1000).unref();
    },
    graph: () => inside?.moduleGraph,
    async close() {
      closed = true;
      fs.rmSync(signal, { force: true });
      const builds = globalThis[Symbol.for('rathkit.hosted-builds')];
      const ended = child && child.exitCode === null && child.signalCode === null ? new Promise((resolve) => child.once('close', resolve)) : null;
      child?.kill('SIGINT');
      // (One that does not end by itself is not waited for.)
      const late = setTimeout(() => child?.kill('SIGKILL'), 5000);
      await ended;
      clearTimeout(late);
      for (const socket of sockets) socket.destroy();
      line?.close();
      for (const copy of builds?.keys() ?? []) if (copy.startsWith(`${key}-`)) builds.delete(copy);
    },
  };
}

/** The two plugins that put Pack behind a server of Vite's: one before all others, and one after them. */
function serverPlugins(known) {
  let pack = null;
  // (Vite makes the new server before it closes the old one when it starts again, with these same plugins.)
  const open = [];
  // The modules of a changed file as Vite found them, before the hooks of the other plugins. (A build may have made them anew by the time of the last hook.)
  const found = new Map();
  const first = {
    name: 'rathkit:before',
    enforce: 'pre',
    hotUpdate: {
      order: 'pre',
      handler({ file, modules }) {
        if (this.environment.name === 'client') found.set(file, modules);
      },
    },
    configResolved(config) {
      // (Before the plugins of the configuration file as well: they are handed the server with our listeners in it.)
      const { plugins } = config;
      plugins.unshift(...plugins.splice(plugins.findIndex(({ name }) => name === 'rathkit:before'), 1));
    },
    configureServer: {
      order: 'pre',
      handler(server) {
        pack = behind(server, known);
        open.push(pack);
        if (!pack.isNeeded) return;
        const own = pack;
        // What plugins and programs send to the pages goes to those of Pack too, and they hear what these say.
        const { ws } = server;
        const [send, on, off] = [ws.send.bind(ws), ws.on.bind(ws), ws.off.bind(ws)];
        ws.send = (...args) => {
          own.send(typeof args[0] === 'string' ? { type: 'custom', event: args[0], data: args[1] } : args[0]);
          return send(...args);
        };
        ws.on = (event, listener) => {
          own.listeners.set(event, [...(own.listeners.get(event) ?? []), listener]);
          return on(event, listener);
        };
        ws.off = (event, listener) => {
          own.listeners.set(event, (own.listeners.get(event) ?? []).filter((other) => other !== listener));
          return off(event, listener);
        };
        // The modules of the pages are Pack's. Those that only Vite has read are found as before.
        const { client } = server.environments;
        const graph = client.moduleGraph;
        for (const name of ['getModuleById', 'getModulesByFile', 'getModuleByUrl']) {
          const byVite = graph[name].bind(graph);
          graph[name] = (value) => {
            const found = own.graph()?.[name](value);
            if (!(found instanceof Promise)) return found ?? byVite(value);
            return found.then((module) => module ?? byVite(value));
          };
        }
        // (That a file changed is no news to Pack, which watches them itself.)
        let isOfFile = false;
        const changed = graph.onFileChange.bind(graph);
        graph.onFileChange = (file) => {
          isOfFile = true;
          try { changed(file); } finally { isOfFile = false; }
        };
        for (const name of ['invalidateModule', 'invalidateAll']) {
          const byVite = graph[name].bind(graph);
          graph[name] = (...args) => {
            const ours = own.graph();
            if (ours && (name === 'invalidateAll' || ours.getModuleById(args[0]?.id))) {
              ours[name](...args);
              if (!isOfFile) own.again();
            }
            if (name === 'invalidateAll' || graph.idToModuleMap.get(args[0]?.id) === args[0]) byVite(...args);
          };
        }
        // Vite reads the packages ahead for the modules it gives to pages itself: when there are any.
        const listen = client.listen.bind(client);
        let listening = null;
        client.listen = async () => void client.hot.listen?.();
        const byVite = client.transformRequest.bind(client);
        client.transformRequest = async (...args) => (await (listening ??= listen(server)), byVite(...args));
        const { reloadModule } = server;
        server.reloadModule = async (module) => {
          const ours = own.graph()?.getModuleById(module.id);
          if (!ours) return reloadModule(module);
          own.graph().invalidateModule(ours);
          own.again([module.id]);
        };
        const page = server.transformIndexHtml;
        server.transformIndexHtml = async (url, html, originalUrl) => (await own.page(url, html, originalUrl)) ?? page(url, html, originalUrl);
      },
    },
  };
  const last = {
    name: 'rathkit:after',
    enforce: 'post',
    configureServer: {
      order: 'post',
      handler(server) {
        if (!pack.isNeeded) return;
        const own = pack;
        server.middlewares.use((req, res, next) => void own.answer(req, res, next));
        server.httpServer?.once('listening', () => own.start().catch(() => {}));
      },
    },
    hotUpdate: {
      order: 'post',
      handler({ file, modules }) {
        if (this.environment.name !== 'client' || !pack?.isNeeded) return;
        const { idToModuleMap } = this.environment.moduleGraph;
        const isOurs = (module) => idToModuleMap.get(module.id) !== module;
        const byPack = modules.filter(isOurs);
        pack.told(file, byPack, (found.get(file) ?? modules).filter(isOurs));
        found.delete(file);
        // (Vite updates what it has made itself.)
        return modules.filter((module) => !byPack.includes(module));
      },
    },
    closeServer: () => open.shift()?.close(),
  };
  return { first, last };
}

/** `createBuilder` and `build` of Vite, with `vite` the real one. */
export const packed = (vite) => ({
  createBuilder: (config) => open(vite, config),
  async build(config) {
    const builder = await open(vite, config, { single: true });
    return builder.build(builder.environments[builder.config.build.ssr ? 'ssr' : 'client']);
  },
  async createServer(config = {}) {
    const { first, last } = serverPlugins(await ownPlugins(vite));
    // (A configuration that is resolved already has its plugins in their order.)
    if (typeof config.getSortedPluginHooks === 'function') config.plugins.push(first, last), config.plugins.unshift(...config.plugins.splice(-2, 1));
    return vite.createServer(typeof config.getSortedPluginHooks === 'function' ? config : { ...config, plugins: [first, ...[config.plugins ?? []].flat(), last] });
  },
  // (What is built is only handed out: there is nothing for a bundler to do.)
  preview: (config) => vite.preview(config),
});

export const vite = {
  build: async (config) => packed(await viteOf(config)).build(config),
  createBuilder: async (config) => packed(await viteOf(config)).createBuilder(config),
  createServer: async (config) => packed(await viteOf(config)).createServer(config),
  preview: async (config) => packed(await viteOf(config)).preview(config),
};
