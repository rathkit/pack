// What esbuild plugins of real projects do (Angular's among them): ask `build.resolve()` from inside `onResolve`, give text as bytes, and use namespaces with colons.
const asked = Symbol('asked');
const text = (t) => new TextEncoder().encode(t);

const outer = {
  name: 'outer',
  setup(build) {
    build.onResolve({ filter: /^wrapped:/ }, async (args) => {
      if (args.pluginData === asked) return;
      const found = await build.resolve(args.path, { importer: args.importer, resolveDir: args.resolveDir, kind: args.kind, namespace: args.namespace, pluginData: asked });
      return { path: found.path, namespace: found.namespace, pluginData: { from: found.pluginData.by } };
    });
    build.onResolve({ filter: /^facts$/ }, async (args) => {
      const facts = {};
      for (const name of ['./quiet/index.js', './loud.js', './nowhere.js']) {
        const found = await build.resolve(name, { resolveDir: args.resolveDir, kind: 'import-statement' });
        facts[name] = found.errors.length ? 'error' : [found.namespace, found.path.replaceAll('\\', '/').split('/').slice(-2).join('/').replace('esbuild-resolve/', ''), found.sideEffects];
      }
      return { path: 'facts', namespace: 'made:facts/json', pluginData: facts };
    });
    build.onLoad({ filter: /.*/, namespace: 'made:facts/json' }, (args) => ({ contents: text(JSON.stringify(args.pluginData)), loader: 'json' }));
  },
};
const inner = {
  name: 'inner',
  setup(build) {
    build.onResolve({ filter: /^wrapped:/ }, (args) => ({ path: `${args.path.slice(8)};100%:x`, namespace: 'inner:made/of%parts', pluginData: { by: `inner, asked for by ${args.importer.replaceAll('\\', '/').split('/').pop()}` } }));
    build.onLoad({ filter: /.*/, namespace: 'inner:made/of%parts' }, (args) => ({ contents: text(`export const path: string = ${JSON.stringify(args.path)}; export const from = ${JSON.stringify(args.pluginData.from)};`), loader: 'ts' }));
    build.onLoad({ filter: /bytes\.js$/ }, () => ({ contents: text("export default 'bytes of a file, gr\u00fc\u00dfe';") }));
    build.onLoad({ filter: /note\.txt$/ }, () => ({ contents: text('a note'), loader: 'text' }));
    build.onLoad({ filter: /raw\.bin$/ }, () => ({ contents: new Uint8Array([0, 255, 7]), loader: 'binary' }));
  },
};
export default { plugins: [outer, inner] };
