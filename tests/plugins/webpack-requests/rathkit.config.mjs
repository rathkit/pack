import { fileURLToPath } from 'node:url';
const loader = (name) => fileURLToPath(new URL(name, import.meta.url));
export default {
  module: {
    rules: [
      // Options with a function in them can only be named in a request, not written.
      { test: /\.part$/, with: { type: { not: 'text' } }, use: [{ loader: loader('./part-loader.cjs'), options: { join: (list) => list.join(' with ') } }] },
      { test: /\.part$/, with: { type: 'text' }, type: 'asset/source' },
      // Not for a file that is imported.
      { test: /\.part$/, dependency: 'url', type: 'asset/inline' },
      { mimetype: 'text/part', type: 'asset/inline' },
    ],
  },
  plugins: [
    {
      // A plugin that puts a list of its own in the place of the rules, as VueLoaderPlugin does.
      apply(compiler) {
        compiler.options.module.rules = [{ test: /\.part\.ts$/, use: [loader('./last-loader.cjs')] }, ...compiler.options.module.rules];
      },
    },
  ],
};
