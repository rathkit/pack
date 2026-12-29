// A plugin that makes workers under names of its own, as vite-plugin-comlink does.
const START = 'internal:wrapped:';
export default {
  plugins: [{
    name: 'wrapped',
    resolveId: (id) => (id.includes(START) ? START + id.split(START)[1] : null),
    load: (id) => (id.startsWith(START) ? `import '${id.slice(START.length)}'; self.name = 'wrapped';` : null),
  }],
};
