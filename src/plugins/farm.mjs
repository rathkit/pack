// `rkp('farm', options)` in place of `build(options)` of `@farmfe/core`, and `start`, `watch` and `preview` of it. Farm's own package reads the configuration,
// calls the plugins that change it, and has the server. Below it is one class that compiles, in Rust, and this is Pack in the place of that class.
import crypto from 'node:crypto';
import fs from 'node:fs';
import { createRequire } from 'node:module';

import path from 'node:path';
import { gzipSync } from 'node:zlib';
import { esbuild, MORE, PLACE } from './esbuild.mjs';

const posix = (name) => name.split(path.sep).join('/');
const list = (value) => (value == null ? [] : Array.isArray(value) ? value : [value]);
const isFile = (file) => { try { return fs.statSync(file).isFile(); } catch { return false; } };
const hashOf = (contents) => crypto.createHash('sha256').update(contents).digest('hex').slice(0, 8);
const escaped = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
const wrong = (message) => Object.assign(new Error(message), { code: 'GenericFailure' });

/** What a plugin in Rust does that Pack does itself, or that there is no need for. */
const KNOWN = { 'plugin-react': 'react', 'plugin-sass': 'sass', 'plugin-replace-dirname': 'dirname', 'plugin-progress': 'nothing', 'plugin-dts': undefined };
/** (The file of one is in `plugin-react-linux-x64-gnu` or `plugin-react-win32-x64-msvc`.) */
const nameOfPlugin = (file) => file.match(/plugin-[a-z][a-z-]*/g)?.at(-1).replace(/-(?:darwin|linux|win|freebsd)(?:-.*)?$|-$/, '') ?? path.basename(file);

/** The kind a file has before a plugin says another: the ending of its name. */
const TYPES = { mjs: 'js', cjs: 'js', js: 'js', jsx: 'jsx', ts: 'ts', mts: 'ts', cts: 'ts', tsx: 'tsx', css: 'css', html: 'html', htm: 'html', json: 'json' };
const ASSET = /^(?:png|jpe?g|gif|svg|webp|avif|ico|bmp|mp4|webm|mp3|wav|ogg|flac|aac|woff2?|ttf|otf|eot|pdf|txt|wasm)$/i;
const typeOf = (file) => { const ending = path.extname(file.split('?')[0]).slice(1).toLowerCase(); return TYPES[ending] ?? (ASSET.test(ending) ? 'asset' : ending); };
const LOADERS = { js: 'jsx', jsx: 'jsx', ts: 'ts', tsx: 'tsx', css: 'css', json: 'json', asset: 'file', text: 'text' };

/** What Farm's adapter for the plugins of Vite calls a kind that is theirs to say. */
const ANY = 'VITE_PLUGIN_DEFAULT_MODULE_TYPE';

/** The name of a script or a sheet without its hash. */
const plain = (name) => name.replace(/[-.][0-9A-Za-z]{8}(?=\.(?:css|[cm]?js)$)/, '');

const queryOf = (text) => [...new URLSearchParams(text.replace(/^\?/, ''))];
/** Whether one of the expressions is found in one of the texts. One that starts with `!` is for where it is not. */
const hits = (rules, ...texts) => list(rules).some((rule) => (rule.startsWith('!') ? !texts.some((text) => new RegExp(rule.slice(1)).test(text)) : texts.some((text) => new RegExp(rule).test(text))));
const withQuery = (query) => (list(query).length ? `?${query.map(([name, value]) => (value ? `${name}=${value}` : name)).join('&')}` : '');
const toBuffer = (bytes) => (Buffer.isBuffer(bytes) ? bytes : Buffer.from(typeof bytes === 'string' ? bytes : Uint8Array.from(bytes)));

/** What the program in a page of the development server does with an update: it gets sheets again, and loads the page again for anything else. */
const CLIENT = (define) => `<script>(() => {
  const host = ${define.FARM_HMR_HOST ?? 'true'}, port = typeof host == "boolean" ? location.port : ${define.FARM_HMR_PORT ?? '""'};
  const connect = () => {
    const socket = new WebSocket((${define.FARM_HMR_PROTOCOL ?? '""'} || (location.protocol == "https:" ? "wss" : "ws")) + "://" + (typeof host == "boolean" ? location.hostname : host) + ":" + port + ${define.FARM_HMR_PATH ?? '"/__hmr"'}, "farm_hmr");
    let shown;
    socket.onmessage = ({ data }) => {
      const said = new Function("return (" + data + ")")();
      if (said.type == "full-reload") return location.reload();
      if (said.type == "error") {
        shown ||= document.body.appendChild(Object.assign(document.createElement("pre"), { id: "farm-error", style: "position:fixed;inset:0;margin:0;padding:2em;overflow:auto;background:#1b1b1f;color:#ff8a8a;z-index:99999;white-space:pre-wrap" }));
        shown.textContent = said.err?.message ?? String(said.err);
      }
      if (said.type != "farm-update") return;
      const { sheets, reload } = JSON.parse(said.result.mutableModules || "{}");
      if (reload || shown || !sheets) return location.reload();
      for (const [from, to] of sheets) for (const link of document.querySelectorAll("link[rel=stylesheet]")) if (new URL(link.href).pathname == from) { const next = link.cloneNode(); next.href = to; next.onload = () => link.remove(); link.after(next); }
    };
    socket.onclose = () => setTimeout(() => fetch(location.href).then(() => location.reload(), () => setTimeout(connect, 1000)), 500);
  };
  connect();
})();</script>`;

export class Compiler {
  constructor({ config, jsPlugins = [], rustPlugins = [] }) {
    this.config = config;
    this.root = fs.existsSync(config.root ?? '.') ? fs.realpathSync.native(config.root ?? '.') : path.resolve(config.root);
    this.plugins = [...jsPlugins].filter(Boolean).sort((a, b) => (b.priority ?? 100) - (a.priority ?? 100));
    this.native = new Map();
    for (const [file, options] of rustPlugins) {
      const name = nameOfPlugin(file);
      if (!KNOWN[name]) throw wrong(`The Farm plugin ${name} is written in Rust for Farm's own compiler, and cannot run with Pack.`);
      this.native.set(KNOWN[name], JSON.parse(options || '{}'));
    }
    this.made = new Map();
    this.graph = new Map();
    this.watched = new Set();
    this.metadata = new Map();
    this.emitted = new Map();
    const { output = {} } = config;
    this.env = /^(?:node|library)/.exec(output.targetEnv ?? 'browser')?.[0] ?? 'browser';
    // (`library-browser` and `library-node` say what it is for too.)
    this.isNode = this.env === 'node' || (this.env === 'library' && output.targetEnv !== 'library-browser');
    this.isDev = config.mode === 'development';
    this.publicPath = output.publicPath ?? (this.isNode ? './' : '/');
    this.outputPath = path.resolve(this.root, output.path ?? 'dist');
  }

  // ---- plugins --------------------------------------------------------------------------------

  context() {
    return (this.ownContext ??= {
      resolve: async ({ source, importer, kind }, { meta, caller } = {}) => {
        const found = await this.resolve({ source, importer, kind: kind ?? 'import' }, { meta: meta ?? {}, caller });
        if (!found) throw wrong(`Can not resolve \`${source}\` from \`${importer}\`.`);
        return found;
      },
      addWatchFile: (_from, file) => this.watched.add(path.resolve(this.root, file)),
      getWatchFiles: () => [...this.watched],
      emitFile: ({ resolvedPath, name, content, resourceType }) => this.emitted.set(name, { bytes: toBuffer(content), type: resourceType, from: resolvedPath }),
      warn: (message) => console.warn(message),
      error: (message) => { throw wrong(typeof message === 'string' ? message : message?.message ?? JSON.stringify(message)); },
      sourceMapEnabled: () => !!this.config.sourcemap,
      viteGetModulesByFile: (file) => [...this.graph.keys()].filter((id) => id.split('?')[0] === file).map((id) => this.viteModule(id)),
      viteGetModuleById: (id) => this.viteModule(id),
      viteGetImporters: (file) => this.getParentFiles(file).map((id) => this.viteModule(id)),
      writeMetadata: (...args) => this.writeMetadata(...args),
      readMetadata: (...args) => this.readMetadata(...args),
      readMetadataByScope: (...args) => this.readMetadataByScope(...args),
    });
  }
  viteModule(id) { return { url: id, id, file: id.split('?')[0], type: typeOf(id) === 'css' ? 'css' : 'js' }; }

  /** The id Farm has for a module: its path from the root. */
  idOf(file) { return path.isAbsolute(file) ? posix(path.relative(this.root, file)) : file; }

  async call(hook, param, more = {}) {
    for (const plugin of this.plugins) await plugin[hook]?.executor?.call(plugin, param, this.context(), { meta: {}, ...more });
  }

  async resolve({ source, importer, kind }, { meta = {}, caller } = {}) {
    for (const plugin of this.plugins) {
      const { filters = {}, executor } = plugin.resolve ?? {};
      if (!executor || caller === plugin.name) continue;
      if (!hits(filters.sources, source) || !hits(filters.importers, importer ?? 'None')) continue;
      const found = await executor.call(plugin, { source, importer, kind }, this.context(), { meta, caller });
      if (found?.resolvedPath) return found;
    }
    if (!caller && !this.asking) return null;
    return this.byDefault?.(source, importer, kind) ?? null;
  }

  fits(filters, { file, type }) { return list(filters?.moduleTypes).includes(type) || hits(filters?.resolvedPaths, file, this.idOf(file)); }

  /** The text of a module after `load` and `transform` of the plugins, or nothing when none has to do with it. */
  async read(file, query, meta = null) {
    const whole = file + query;
    const param = { moduleId: this.idOf(whole), resolvedPath: file, query: queryOf(query), meta };
    let type = typeOf(file);
    let content;
    let touched = false;
    const maps = [];
    for (const plugin of this.plugins) {
      if (!plugin.load?.executor || !this.fits(plugin.load.filters, { file: whole, type: undefined })) continue;
      const made = await plugin.load.executor.call(plugin, param, this.context(), { meta: {} });
      if (made == null) continue;
      ({ content } = made);
      if (made.moduleType && made.moduleType !== ANY) type = made.moduleType;
      if (made.sourceMap) maps.push(made.sourceMap);
      touched = true;
      break;
    }
    for (const hook of ['transform', 'processModule', 'freezeModule']) {
      for (const plugin of this.plugins) {
        if (!plugin[hook]?.executor || !this.fits(plugin[hook].filters, { file: whole, type })) continue;
        content ??= fs.readFileSync(file, 'utf8');
        const known = LOADERS[type] || /^(?:html|s[ac]ss|less|styl(?:us)?)$/.test(type) || !plugin._rawPlugin;
        const made = await plugin[hook].executor.call(plugin, { ...param, content, moduleType: known ? type : ANY, sourceMapChain: maps.map(String) }, this.context(), { meta: {} });
        if (made == null) continue;
        if (made.ignorePreviousSourceMap) maps.length = 0;
        if (made.sourceMap) maps.push(typeof made.sourceMap === 'string' ? made.sourceMap : JSON.stringify(made.sourceMap));
        content = made.content ?? content;
        if (made.moduleType && made.moduleType !== ANY) type = made.moduleType;
        touched = true;
      }
    }
    return touched ? { content, type, map: maps.at(-1) } : undefined;
  }

  // ---- a build --------------------------------------------------------------------------------

  /** `external` is a list of expressions, and `externalGlobals` what a browser has for a name. */
  externals() {
    const { external = [], output = {}, externalNodeBuiltins } = this.config;
    const rules = list(external).flatMap((one) => (typeof one === 'string' ? [[new RegExp(one)]] : Object.entries(one).map(([name, value]) => [new RegExp(`^${escaped(name)}$`), value])));
    const globals = { ...output.externalGlobals };
    for (const name of Object.keys(globals)) if (!rules.some(([rule]) => rule.test(name))) rules.push([new RegExp(`^${escaped(name)}($|/)`), globals[name]]);
    if (Array.isArray(externalNodeBuiltins)) for (const name of externalNodeBuiltins) rules.push([new RegExp(`^(?:node:)?${escaped(name)}($|/)`)]);
    return (name) => { const found = rules.find(([rule]) => rule.test(name)); return found && { global: globals[name] ?? found[1] ?? name }; };
  }

  alias(name) {
    const { alias = {} } = this.config.resolve ?? {};
    const all = Array.isArray(alias) ? alias.map(({ find, replacement }) => [find, replacement]) : Object.entries(alias);
    for (const [find, to] of all) {
      if (find instanceof RegExp || /^\$__farm_regex:/.test(find)) {
        const rule = find instanceof RegExp ? find : new RegExp(find.slice('$__farm_regex:'.length));
        if (rule.test(name)) return name.replace(rule, to);
      } else if (find.endsWith('$')) {
        if (name === find.slice(0, -1)) return to;
      } else if (name === find || (name.startsWith(find) && (find.endsWith('/') || name[find.length] === '/'))) return `${to.replace(/\/$/, '')}/${name.slice(find.length).replace(/^\//, '')}`;
    }
    return undefined;
  }

  bridge() {
    const self = this;
    const isOutside = this.externals();
    const KINDS = { 'import-statement': 'import', 'dynamic-import': 'dynamicImport', 'require-call': 'require', 'require-resolve': 'require', 'import-rule': 'cssAtImport', 'url-token': 'cssUrl', 'entry-point': 'entry' };
    return {
      name: 'farm',
      setup(build) {
        self.byDefault = async (source, importer) => {
          const from = importer && path.resolve(self.root, importer.split('?')[0]);
          const outside = isOutside(source);
          if (outside) return { resolvedPath: source, external: true };
          const found = await build.resolve(source, { resolveDir: from ? path.dirname(from) : self.root, importer: from ?? '', kind: 'import-statement', pluginData: { farm: true } });
          if (found.errors.length) return null;
          return { resolvedPath: found.path, external: found.external, sideEffects: found.sideEffects, query: queryOf(found.suffix ?? ''), meta: {} };
        };
        build.onResolve({ filter: /.*/ }, async ({ path: source, importer, kind, resolveDir, pluginData, namespace }) => {
          if (kind === 'entry-point') return self.pages.has(source) ? { path: source } : undefined;
          const isOwn = pluginData?.farm;
          if (!isOwn) {
            const found = await self.resolve({ source, importer: importer ? self.idOf(importer) : null, kind: KINDS[kind] ?? 'import' });
            if (found) {
              if (found.external) return self.outside(found.resolvedPath, isOutside(found.resolvedPath)?.global);
              const query = withQuery(found.query);
              const [file, own = ''] = found.resolvedPath.split(/(?=\?)/);
              const place = path.isAbsolute(file) ? file : path.resolve(self.root, file);
              const isReal = isFile(place) && (path.isAbsolute(file) || !/^(?:virtual|\0)/.test(file));
              return { path: isReal ? place + (own || query) : found.resolvedPath + (own ? '' : query), namespace: isReal ? 'file' : 'farm', sideEffects: found.sideEffects === false ? false : undefined, pluginData: { meta: found.meta } };
            }
          }
          if (/^(?:https?:)?\/\/|^data:|^#/.test(source)) return undefined;
          if (self.pages.has(importer) && path.isAbsolute(source)) return { path: source, mustRun: true };
          const outside = !/^\.{0,2}\//.test(source) && !path.isAbsolute(source) && isOutside(source);
          if (outside) return self.outside(source, outside.global);
          // (`~` is how a style sheet names a package, and what has an alias may look as if it is beside the sheet.)
          const inSheet = source.startsWith('~') || /\.(?:css|s[ac]ss|less|styl)(?:\?|$)/.test(importer);
          const to = self.alias(source) ?? (inSheet ? self.alias(source.replace(/^(?:~|\.\/)/, '')) : undefined);
          const from = resolveDir || self.root;
          if (to !== undefined) return ask(to, path.isAbsolute(to) || !/^\.{1,2}\//.test(to) ? from : self.root, importer, kind, namespace);
          // (A file of the project, or of its public folder.)
          if (source.startsWith('/') && !isFile(source.split('?')[0])) {
            const [name, query = ''] = source.split(/(?=\?)/);
            const place = path.join(self.root, name);
            if (isFile(place)) return { path: place + query };
            if (kind === 'url-token' || isFile(path.join(self.publicDir(), name))) return { path: source, external: true };
          }
          if (self.config.resolve?.autoExternalFailedResolve && !isOwn) {
            const found = await ask(source, from, importer, kind, namespace);
            return found.errors.length ? { path: source, external: true } : found;
          }
          return undefined;
        });
        const ask = (source, resolveDir, importer, kind, namespace) => build.resolve(source, { resolveDir, importer, kind, namespace, pluginData: { farm: true } });
        build.onLoad({ filter: /.*/, namespace: 'farm-global' }, ({ path: name }) => ({ contents: `var it = globalThis[${JSON.stringify(name)}] || {};\nmodule.exports = it.default !== undefined && !it.__esModule ? Object.create(Object(it), { __esModule: { value: true } }) : it;`, loader: 'js' }));
        build.onLoad({ filter: /.*/ }, async ({ path: name, suffix = '', namespace, pluginData }) => {
          const [file, own = ''] = name.split(/(?=\?)/);
          const query = own || suffix;
          const isReal = namespace === 'file' && isFile(file);
          if (self.pages.has(name)) return { contents: self.pages.get(name).contents, loader: self.pages.get(name).loader, resolveDir: self.pages.get(name).dir };
          const made = await self.read(isReal ? file : name.split('?')[0], query, pluginData?.meta);
          if (!made) return undefined;
          const loader = LOADERS[made.type];
          if (!loader && made.type !== 'sass' && made.type !== 'scss' && made.type !== 'less') throw wrong(`No plugin makes a script or a style sheet of ${self.idOf(name)} (${made.type}).`);
          const mapped = made.map && /^(?:[jt]sx?|css)$/.test(made.type) ? `${made.content}\n${made.type === 'css' ? '/*' : '//'}# sourceMappingURL=data:application/json;base64,${Buffer.from(made.map).toString('base64')}${made.type === 'css' ? ' */' : ''}` : made.content;
          // (`a.module.css` has names of its own, whatever made it.)
          const isLocal = made.type === 'css' && self.isLocalSheet(file);
          return { contents: mapped, loader: isLocal ? 'local-css' : loader ?? 'css', resolveDir: path.isAbsolute(file) ? path.dirname(file) : self.root };
        });
      },
    };
  }
  isLocalSheet(file) { return list(this.config.css?.modules?.paths ?? '\\.module\\.(?:css|less|sass|scss|styl)').some((rule) => new RegExp(rule).test(file)); }
  outside(name, global) { return this.env === 'browser' ? { path: global ?? name, namespace: 'farm-global' } : { path: name, external: true }; }
  publicDir() { return path.resolve(this.root, this.config.assets?.publicDir ?? 'public'); }

  /** `[resourceName].[contentHash].[ext]` as Pack has it: without the ending, and with its words. */
  template(pattern, usual, isEntry = false) {
    const text = (pattern ?? usual).replace(/\[(?:resourceName|entryName|resource_name)\]/g, isEntry ? '[dir]/[name]' : '[name]').replace(/\[contentHash\]/g, '[hash]');
    const ending = /\.[cm]?jsx?$/.exec(text)?.[0];
    return { name: text.replace(/\.(?:\[ext\]|[cm]?jsx?)$/, ''), ending };
  }

  /** `chrome80` for each browser that queries name: as the project's own browserslist says, or, without it, those that name a version. */
  engines(targets) {
    const queries = targets && typeof targets === 'object' && !Array.isArray(targets) ? Object.entries(targets).map(([name, version]) => `${name} >= ${version}`) : list(targets);
    if (queries.length === 0) return [];
    let all;
    try { all = createRequire(path.join(this.root, 'x.js'))('browserslist')(queries, { path: this.root }); } catch {
      const plain = queries.flatMap((query) => query.split(/\s*(?:,|\bor\b)\s*/)).map((query) => [query, /^(\w+)\s*(?:>=)?\s*([\d.]+)$/.exec(query)]);
      const unknown = plain.filter(([, fits]) => !fits).map(([query]) => query);
      if (unknown.length) console.warn(`[ Farm ] Pack does not know which browsers are in \`${unknown.join(', ')}\`. Install browserslist in the project for that.`);
      all = plain.filter(([, fits]) => fits).map(([, [, name, version]]) => `${name} ${version}`);
    }
    const lowest = new Map();
    for (const one of all) {
      const [name, version] = one.toLowerCase().split(' ');
      const own = { ios_saf: 'ios', ie_mob: 'ie', and_chr: 'chrome', and_ff: 'firefox' }[name] ?? name;
      const number = parseFloat(version);
      if (/^(?:chrome|edge|firefox|ie|ios|node|opera|safari)$/.test(own) && number >= 0 && !(lowest.get(own) <= number)) lowest.set(own, number);
    }
    return [...lowest].map(([name, version]) => `${name}${version}`);
  }

  defines() {
    const { define = {} } = this.config;
    const all = {};
    const env = { ...define.FARM_PROCESS_ENV };
    for (const [name, value] of Object.entries(define)) {
      if (name === 'FARM_PROCESS_ENV') continue;
      const rule = /^\$__farm_regex:(?:\(global\(This\)\?\\\.\)\?)?(.*)$/.exec(name);
      const key = rule ? rule[1].replaceAll('\\.', '.') : name;
      if (this.env === 'node' && rule) continue;
      if (/^[\w$.]+$/.test(key)) for (const one of rule?.[0].includes('global(This)') ? [key, `globalThis.${key}`, `global.${key}`] : [key]) all[one] = typeof value === 'string' ? value : JSON.stringify(value);
    }
    if (this.env !== 'browser') return all;
    const own = { ...env, MODE: define.FARM_PROCESS_ENV?.mode ?? this.config.mode, DEV: this.isDev, PROD: !this.isDev, BASE_URL: this.publicPath };
    for (const [name, value] of Object.entries(own)) if (value !== undefined && /^[\w$]+$/.test(name)) { all[`import.meta.env.${name}`] = JSON.stringify(value); for (const at of ['', 'globalThis.', 'global.']) all[`${at}process.env.${name}`] ??= JSON.stringify(value); }
    return { 'process.env': '{}', 'globalThis.process.env': '{}', 'global.process.env': '{}', 'import.meta.env': JSON.stringify(own), ...all };
  }

  optionsFor(entries, format, names) {
    const { config, isNode } = this;
    const { output = {}, resolve = {}, script = {}, css = {} } = config;
    const chunk = this.template(output.filename, '[resourceName].[contentHash].[ext]');
    const asset = this.template(output.assetsFilename, '[resourceName].[contentHash].[ext]');
    const own = this.native.get('react');
    const minify = config.minify === undefined ? !this.isDev : !!config.minify;
    if (!this.told) {
      this.told = true;
      const { groups, enforceResources } = config.partialBundling ?? {};
      if (groups?.length || enforceResources?.length) console.warn('[ Farm ] The rules of partialBundling are not followed: Pack decides which files share code.');
      // (Farm adds two of its own.)
      if (config.runtime?.plugins?.some((file) => !/@farmfe[\\/+]runtime-plugin-/.test(file))) console.warn('[ Farm ] runtime.plugins are not loaded: the output of Pack has no runtime of Farm.');
    }
    const engines = config.presetEnv ? this.engines(config.presetEnv.options?.targets) : [];
    const sheetEngines = this.engines(css.prefixer?.targets);
    const target = { 'browser-legacy': 'es5', 'node-legacy': 'es5', 'browser-es2015': 'es2015', 'browser-es2017': 'es2017' }[output.targetEnv] ?? script.target ?? 'esnext';
    const kind = output.libraryBundleType;
    return {
      absWorkingDir: this.root,
      entryPoints: entries,
      outdir: this.outputPath,
      outbase: this.root,
      bundle: true,
      write: false,
      metafile: true,
      logLevel: 'silent',
      format,
      splitting: format === 'esm' && !(this.env === 'library' && (!kind || kind === 'single-bundle')) ? true : undefined,
      platform: isNode ? 'node' : 'browser',
      target: engines.length ? engines : target === 'es3' ? 'es5' : target,
      entryNames: names.name,
      outExtension: names.ending && { '.js': names.ending },
      chunkNames: chunk.name.includes('[hash]') ? chunk.name : `${chunk.name}.[hash]`,
      assetNames: asset.name,
      publicPath: this.publicPath,
      define: this.defines(),
      minify: minify || undefined,
      keepNames: undefined,
      sourcemap: !config.sourcemap ? undefined : /inline/.test(String(config.sourcemap)) ? 'inline' : 'linked',
      legalComments: 'none',
      charset: output.asciiOnly ? undefined : 'utf8',
      treeShaking: config.treeShaking,
      conditions: resolve.conditions ?? [this.isDev ? 'development' : 'production', 'module'],
      mainFields: resolve.mainFields?.filter((name) => name !== 'exports') ?? (isNode ? ['module', 'main'] : ['browser', 'module', 'main']),
      resolveExtensions: resolve.extensions?.map((name) => `.${name}`),
      preserveSymlinks: resolve.symlinks === false || undefined,
      jsx: own?.runtime === 'classic' ? 'transform' : 'automatic',
      jsxFactory: own?.pragma,
      jsxFragment: own?.pragmaFrag,
      jsxImportSource: own?.importSource,
      jsxDev: (this.isDev && own && own.runtime !== 'classic') || undefined,
      loader: { '.js': 'jsx', ...Object.fromEntries(list(config.assets?.include).filter((name) => /^\w+$/.test(name)).map((name) => [`.${name}`, 'file'])) },
      plugins: [this.bridge()],
      [PLACE]: { RATHKIT_PLACE_OF: 'bun' },
      [MORE]: {
        scripts: false,
        config: { markedDefault: true, build: { target: engines.length ? engines : undefined, cssTarget: sheetEngines.length ? sheetEngines : undefined }, css: { preprocessorOptions: { scss: this.native.get('sass'), sass: this.native.get('sass') } }, styles: { compiled: !this.plugins.some(({ name }) => /less|sass|stylus/.test(name ?? '')) }, loadsSheets: this.env === 'browser' },
        args: ['--css-module-names', (css.modules?.indentName ?? '[name]-[hash]').replaceAll('[name]', '[local]')],
      },
    };
  }

  async compile() {
    this.graph.clear();
    this.watched.clear();
    this.emitted.clear();
    this.pages = new Map();
    await this.call('buildStart', {});
    const input = Object.entries(this.config.input ?? {}).filter(([, file]) => file);
    const isPage = ([, file]) => /\.html?$/i.test(file);
    const made = new Map();
    await Promise.all([this.buildPages(input.filter(isPage), made), this.buildScripts(input.filter((one) => !isPage(one)), made)]);
    await this.call('buildEnd', {});
    await this.call('renderStart', this.config);
    for (const [name, one] of made) {
      if (!/^(?:js|css)$/.test(one.type)) continue;
      for (const plugin of this.plugins) {
        const { filters = {}, executor } = plugin.processRenderedResourcePot ?? {};
        if (!executor || !(list(filters.resourcePotTypes).includes(one.type) || one.modules.some((id) => hits(filters.moduleIds, id)))) continue;
        const result = await executor.call(plugin, { id: name, name: name.replace(/\.[^.]+$/, ''), resourcePotType: one.type, moduleIds: one.modules, content: one.bytes.toString(), sourceMapChain: [], isEntry: one.isEntry, isDynamicEntry: false, custom: {} }, this.context(), { meta: {} });
        if (result?.content !== undefined) one.bytes = Buffer.from(result.content);
      }
    }
    for (const [name, one] of this.emitted) made.set(name, { bytes: one.bytes, type: one.type, modules: [], from: one.from });
    await this.finish(made);
    await this.call('finish', {});
  }

  /** The hooks that see all the files, and may change them. */
  async finish(made) {
    const asResource = (name, one) => ({ name, bytes: [...one.bytes], emitted: false, resourceType: one.type, origin: { type: one.from ? 'Module' : 'ResourcePot', value: one.from ?? name }, info: null });
    for (const plugin of this.plugins.filter(({ finalizeResources }) => finalizeResources?.executor)) {
      const all = Object.fromEntries([...made].map(([name, one]) => [name, asResource(name, one)]));
      const result = await plugin.finalizeResources.executor.call(plugin, { resourcesMap: all, config: this.config }, this.context(), { meta: {} });
      if (!result) continue;
      const before = new Map(made);
      made.clear();
      for (const [name, one] of Object.entries(result)) made.set(one.name ?? name, { ...before.get(name), bytes: toBuffer(one.bytes), type: one.resourceType ?? before.get(name)?.type });
    }
    const ordered = this.plugins.filter(({ transformHtml }) => transformHtml?.executor).sort((a, b) => (a.transformHtml.order ?? 1) - (b.transformHtml.order ?? 1));
    for (const [name, one] of made) {
      if (one.type !== 'html') continue;
      for (const plugin of ordered) {
        const result = await plugin.transformHtml.executor.call(plugin, { htmlResource: asResource(name, one) }, this.context(), { meta: {} });
        if (result?.bytes) one.bytes = toBuffer(result.bytes);
      }
    }
    this.before = this.made;
    this.made = made;
  }

  async run(options, made, type) {
    let result;
    try { result = await esbuild.build(options); } catch (error) {
      if (!error.errors) throw error;
      throw wrong(JSON.stringify(error.errors.map(({ text, location }) => {
        const name = /^Could not resolve "(.*)"$/.exec(text)?.[1];
        if (name) return `Can not resolve \`${name}\` from \`${location?.file ?? 'the entries'}\`.`;
        return location ? `Parse \`${location.file}\` failed.\n${location.file}:${location.line}:${location.column + 1}: ${text}\n  ${location.lineText ?? ''}\n  ${' '.repeat(location.column)}^` : text;
      })));
    }
    for (const warning of result.warnings) console.warn(`[ Farm ] ${warning.location ? `${warning.location.file}:${warning.location.line}: ` : ''}${warning.text}`);
    const nameIn = (file) => posix(path.relative(this.outputPath, path.resolve(this.root, file)));
    for (const [id, { imports }] of Object.entries(result.metafile.inputs)) {
      const own = path.resolve(this.root, id);
      if (!this.graph.has(own)) this.graph.set(own, new Set());
      for (const one of imports) if (!one.external) { const to = path.resolve(this.root, one.path); if (!this.graph.has(to)) this.graph.set(to, new Set()); this.graph.get(to).add(own); }
    }
    const about = new Map(Object.entries(result.metafile.outputs).map(([file, one]) => [nameIn(file), one]));
    for (const { path: file, contents } of result.outputFiles) {
      const name = nameIn(file);
      const one = about.get(name);
      const ending = path.extname(name).slice(1);
      made.set(name, {
        bytes: Buffer.from(contents), type: ending === 'map' ? 'sourceMap' : /^[cm]?js$/.test(ending) ? 'js' : ending === 'css' ? 'css' : 'asset', modules: Object.keys(one?.inputs ?? {}), isEntry: !!one?.entryPoint, role: type, exports: one?.exports ?? [],
        entry: one?.entryPoint && path.resolve(this.root, one.entryPoint), sheet: one?.cssBundle && nameIn(one.cssBundle), needs: (one?.imports ?? []).filter(({ external, kind }) => !external && kind === 'import-statement').map((other) => nameIn(other.path)),
      });
    }
    return made;
  }

  async buildScripts(input, made) {
    if (input.length === 0) return;
    const { output = {} } = this.config;
    const formats = list(output.format ?? (this.env === 'library' ? 'esm' : 'esm'));
    const entries = input.map(([name, file]) => ({ in: this.entryFile(file), out: name }));
    for (const format of formats) {
      if (this.env !== 'library' && format !== 'esm' && format !== 'cjs') throw wrong(`The format ${format} is for \`targetEnv: 'library'\`.`);
      const names = this.template(output.entryFilename, '[entryName].js', true);
      // (Each format has a folder when there are several.)
      const at = formats.length > 1 ? `${format}/` : '';
      const options = this.optionsFor(entries.map((entry) => ({ ...entry, out: at + entry.out })), format, names);
      const apart = output.libraryBundleType === 'bundle-less' && this.env === 'library';
      if (apart) options[MORE].args.push('--preserve-modules-root', this.root);
      if (format === 'umd' || format === 'iife') Object.assign(options, { globalName: output.name ?? '__farm_global__' }), options[MORE].args.push(...Object.entries(output.externalGlobals ?? {}).flatMap((one) => ['--global', one.join('=')]));
      await this.run(options, made, 'script');
      // (Each module has the name of its file, and the entry one of its own besides.)
      for (const { in: file, out } of apart ? entries : []) {
        const name = `${at}${out}${names.ending ?? '.js'}`;
        const [own, one] = [...made].find(([, other]) => other.type === 'js' && other.entry === file && other.isEntry) ?? [];
        if (!own || made.has(name)) continue;
        const from = JSON.stringify(`./${path.posix.relative(path.posix.dirname(name), own)}`.replace(/^\.\/(?=\.\.)/, ''));
        made.set(name, { bytes: Buffer.from(format === 'cjs' ? `module.exports = require(${from});\n` : `export * from ${from};\n${one.exports.includes('default') ? `export { default } from ${from};\n` : ''}`), type: 'js', modules: [], isEntry: true, needs: [own], exports: one.exports });
      }
    }
  }
  entryFile(file) { const whole = path.resolve(this.root, file); if (!isFile(whole)) throw wrong(`Can not resolve entry \`${file}\`.`); return whole; }

  // ---- pages ----------------------------------------------------------------------------------

  async buildPages(input, made) {
    if (input.length === 0) return;
    const pages = [];
    for (const [name, given] of input) {
      const file = this.entryFile(given);
      const { content = fs.readFileSync(file, 'utf8') } = (await this.read(file, '')) ?? {};
      this.graph.set(file, this.graph.get(file) ?? new Set());
      let html = content;
      const { base } = this.config.html ?? {};
      if (base) {
        const around = path.resolve(this.root, base);
        this.graph.set(around, new Set());
        html = fs.readFileSync(around, 'utf8').replace(/\{\{\s*children\s*\}\}/, () => content);
      }
      const page = { name, file, html, scripts: [], sheets: [], publics: [] };
      const isOwn = (address) => address && !/^(?:[a-z][\w+.-]*:|\/\/|#)/i.test(address);
      const place = (address) => { const bare = address.split(/[?#]/)[0]; const own = path.resolve(path.dirname(file), bare.replace(/^\//, `${this.root}/`)); return isFile(own) ? own : undefined; };
      for (const found of html.matchAll(/<!--[^]*?-->|<(script)\b((?:[^>"']|"[^"]*"|'[^']*')*)>([^]*?)<\/script\b[^>]*>|<(link)\b((?:[^>"']|"[^"]*"|'[^']*')*)>/gi)) {
        const [all, tag = found[4], attributes = found[5] ?? ''] = found;
        if (!tag) continue;
        const body = found[3];
        const value = (key) => { const one = new RegExp(`\\s${key}\\s*=\\s*(?:"([^"]*)"|'([^']*)'|([^\\s>]+))`, 'i').exec(attributes); return one?.[1] ?? one?.[2] ?? one?.[3]; };
        const isScript = tag.toLowerCase() === 'script';
        const address = value(isScript ? 'src' : 'href');
        if (isScript && address === undefined && /^module$/i.test(value('type') ?? '') && body?.trim()) {
          const name = path.join(path.dirname(file), `${path.basename(file)}.rathkit-${page.scripts.length}.js`);
          this.pages.set(name, { contents: body, loader: 'tsx', dir: path.dirname(file) });
          page.scripts.push({ start: found.index, end: found.index + all.length, file: name });
          continue;
        }
        if (!isOwn(address)) continue;
        const own = place(address);
        // (What is in the public folder is written beside the page.)
        if (!own && address.startsWith('/')) { page.publics.push({ start: found.index, end: found.index + all.length, text: all.replace(address, () => this.publicPath.replace(/\/$/, '') + address) }); continue; }
        if (!isScript && !/^stylesheet$/i.test(value('rel') ?? '')) continue;
        if (!own) throw wrong(`Can not resolve \`${address}\` from \`${this.idOf(file)}\`.`);
        const end = isScript ? found.index + all.length : found.index + all.indexOf('>', tag.length + attributes.length) + 1;
        page[isScript ? 'scripts' : 'sheets'].push({ start: found.index, end, file: own });
      }
      pages.push(page);
    }
    const names = this.template(this.config.output?.filename, '[resourceName].[contentHash].[ext]', true);
    // All that a page loads is one program, in the order of the page, as Farm has it.
    const entries = [];
    for (const page of pages) {
      const all = [...page.sheets, ...page.scripts];
      if (all.length === 0) continue;
      page.entry = path.join(path.dirname(page.file), `${path.basename(page.file)}.rathkit-entry.js`);
      this.pages.set(page.entry, { contents: all.map(({ file }) => `import ${JSON.stringify(file)};`).join('\n'), loader: 'js', dir: path.dirname(page.file) });
      entries.push({ in: page.entry, out: page.name });
    }
    if (entries.length) await this.run(this.optionsFor(entries, 'esm', names), made, 'page');
    const address = (name) => `${this.publicPath === './' ? '' : this.publicPath}${name}`;
    for (const page of pages) {
      const needed = [];
      const visit = (name) => { if (needed.includes(name) || !made.has(name)) return; for (const other of made.get(name).needs) visit(other); needed.push(name); };
      const main = page.entry && [...made].find(([, one]) => one.role === 'page' && one.type === 'js' && one.entry === page.entry)?.[0];
      if (main) visit(main);
      const sheets = [...new Set(needed.map((name) => made.get(name).sheet).filter((name) => made.has(name)))].map((name) => `<link rel="stylesheet" href="${address(name)}">`).join('');
      const before = needed.filter((name) => name !== main).map((name) => `<link rel="modulepreload" href="${address(name)}">`).join('');
      let { html } = page;
      const at = page.scripts.at(-1);
      for (const one of [...page.scripts, ...page.sheets, ...page.publics].sort((a, b) => b.start - a.start)) {
        if (one.text) { html = html.slice(0, one.start) + one.text + html.slice(one.end); continue; }
        const isEmpty = made.get(main).bytes.length === 0;
        html = html.slice(0, one.start) + (one === at && !isEmpty ? `<script type="module" src="${address(main)}"></script>` : '') + html.slice(one.end);
      }
      const head = sheets + before + (this.isDev && this.config.define?.FARM_HMR_PATH !== undefined ? CLIENT(this.config.define) : '');
      if (head) {
        const close = /<\/head\s*>/i.exec(html)?.index ?? /<body\b/i.exec(html)?.index ?? /<html\b[^>]*>/i.exec(html)?.[0].length ?? 0;
        html = html.slice(0, close) + head + html.slice(close);
      }
      made.set(`${page.name}.html`, { bytes: Buffer.from(html), type: 'html', modules: [this.idOf(page.file)], isEntry: true, needs: [] });
    }
  }

  // ---- what Farm's package asks for -------------------------------------------------------------

  compileSync() { throw wrong('rkp: a build that waits (`compileSync`, FARM_PROFILE) is not possible with Pack.'); }

  async update(paths, done, _sync, _asResource) {
    for (const plugin of this.plugins) {
      const changed = await plugin.updateModules?.executor?.call(plugin, { paths }, this.context());
      if (Array.isArray(changed)) paths = changed;
    }
    const before = this.made;
    await this.compile();
    // (A script has another name when a sheet of its page has changed.)
    const was = new Map([...before].map(([name, one]) => [plain(name), { name, one }]));
    const bare = (one) => one?.bytes.toString('latin1').replace(/[-.][0-9A-Za-z]{8}(?=\.(?:css|[cm]?js)\b)/g, '');
    const changed = (type) => [...this.made].filter(([name, one]) => one.type === type && bare(was.get(plain(name))?.one) !== bare(one)).map(([name]) => name);
    const isOnlySheets = paths.every(([file, type]) => type === 'updated' && /^(?:css|s[ac]ss|less|styl)$/.test(typeOf(file))) && changed('js').length === 0;
    const addressOf = (name) => `${this.publicPath}${name}`;
    const sheets = changed('css').map((name) => [was.get(plain(name))?.name, name]);
    const result = {
      added: paths.filter(([, type]) => type === 'added').map(([file]) => this.idOf(file)), changed: paths.filter(([, type]) => type === 'updated').map(([file]) => this.idOf(file)), removed: paths.filter(([, type]) => type === 'removed').map(([file]) => this.idOf(file)),
      immutableModules: '', boundaries: {}, dynamicResourcesMap: undefined, extraWatchResult: { add: [...this.watched], remove: [] },
      mutableModules: JSON.stringify(isOnlySheets && sheets.every(([from]) => from) ? { sheets: sheets.map(([from, to]) => [addressOf(from), `${addressOf(to)}?t=${Date.now()}`]) } : { reload: true }),
    };
    await this.call('updateFinished', {});
    done?.(null);
    return result;
  }

  resources() { return Object.fromEntries([...this.made].map(([name, one]) => [name, one.bytes])); }
  /** (A page that is open knows the names of the build it is from.) */
  resource(name) {
    const own = name.replace(/^\//, '');
    return (this.made.get(own) ?? (this.isDev ? [...this.made].find(([other]) => plain(other) === plain(own))?.[1] : undefined))?.bytes ?? null;
  }
  resourcesMap() { return Object.fromEntries([...this.made].map(([name, one]) => [name, { name, bytes: [...one.bytes], emitted: false, resourceType: one.type, origin: { type: 'ResourcePot', value: name } }])); }
  writeResourcesToDisk() {
    const from = this.publicDir();
    if (fs.existsSync(from) && fs.statSync(from).isDirectory()) fs.cpSync(from, this.outputPath, { recursive: true });
    for (const [name, one] of this.made) {
      const file = path.join(this.outputPath, name);
      fs.mkdirSync(path.dirname(file), { recursive: true });
      fs.writeFileSync(file, one.bytes);
    }
    for (const plugin of this.plugins) plugin.writeResources?.executor?.call(plugin, { resourcesMap: this.resourcesMap(), config: this.config });
    if (this.config.output?.showFileSize === false || this.isDev) return;
    const size = (n) => (n < 1024 ? `${n} B` : `${(n / 1024).toFixed(1)} KB`);
    const rows = [...this.made].filter(([, one]) => one.type !== 'sourceMap').sort(([a], [b]) => (a < b ? -1 : 1)).map(([name, one]) => [posix(path.join(this.config.output?.path ?? 'dist', name)), one.bytes.length, gzipSync(one.bytes).length]);
    const wide = Math.max(4, ...rows.map(([name]) => name.length)) + 3;
    console.log(`\nOutput files:\n\n${'File'.padEnd(wide)}${'Size'.padEnd(12)}Gzipped\n${rows.map(([name, all, small]) => `${name.padEnd(wide)}${size(all).padEnd(12)}${size(small)}`).join('\n')}\n`);
  }

  modules() { return [...this.graph.keys()].filter((file) => !this.pages?.has(file)); }
  watchModules() { return [...this.modules().filter(isFile), ...this.watched]; }
  relativeModulePaths() { return this.modules().filter(isFile).map((file) => this.idOf(file)); }
  addWatchFiles(root, paths) { for (const file of paths) this.watched.add(path.resolve(root, file)); }
  hasModule(file) { const whole = path.resolve(this.root, file.split('?')[0]); return this.graph.has(whole) || this.watched.has(whole); }
  getParentFiles(file) { return [...(this.graph.get(path.resolve(this.root, file.split('?')[0])) ?? [])].filter((one) => !this.pages?.has(one)); }
  invalidateModule() {}
  inputObservations() { return '[]'; }
  async traceDependencies() { await this.compile(); return this.modules(); }
  async traceModuleGraph() {
    await this.compile();
    const reverseEdges = Object.fromEntries([...this.graph].map(([file, from]) => [this.idOf(file), [...from].map((one) => this.idOf(one))]));
    const edges = Object.fromEntries(Object.keys(reverseEdges).map((id) => [id, Object.keys(reverseEdges).filter((other) => reverseEdges[other].includes(id))]));
    return { root: this.root, modules: this.modules().map((file) => ({ id: this.idOf(file), contentHash: isFile(file) ? hashOf(fs.readFileSync(file)) : '', packageName: '', packageVersion: '' })), edges, reverseEdges };
  }
  async flushCache() {}
  stats() { return JSON.stringify({ modules: this.modules().map((file) => this.idOf(file)), resources: [...this.made].map(([name, one]) => ({ name, size: one.bytes.length })) }); }
  writeMetadata(name, data, options) { this.metadata.set(name, { data, options }); }
  readMetadata(name) { return this.metadata.get(name)?.data; }
  readMetadataByScope(scope) { return [...this.metadata.values()].filter(({ options }) => list(options?.scope).includes(scope)).map(({ data }) => data); }
}

/** The class that Farm's package gets for that of its own compiler, which still reads the configuration file: that is no part of the program. */
export function below(Real) {
  const isOfConfig = ({ config, rustPlugins = [] }) => rustPlugins.some(([file]) => nameOfPlugin(file) === 'plugin-replace-dirname') && /farm\.config\.bundle-/.test(JSON.stringify([config.input, config.output]));
  return new Proxy(Real, {
    construct(_, [options]) {
      if (isOfConfig(options)) return new Real(options);
      const own = new Compiler(options);
      // (What the configuration file imports is found with it too.)
      if (/farm\.config\.[cm]?[jt]s$/.test(String(Object.values(options.config.input ?? {})[0] ?? ''))) own.traceDependencies = () => new Real(options).traceDependencies();
      return own;
    },
  });
}
