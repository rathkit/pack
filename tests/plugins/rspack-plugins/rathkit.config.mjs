import { fileURLToPath } from 'node:url';
// The plugins of Rspack that are carried out in Rust: an object with the name of the plugin and the arguments it was made with.
const builtin = (name) => ({ [name]: class { constructor(...args) { this.name = name; this._args = args; this.affectedHooks = undefined; } apply(compiler) { compiler.__internal__registerBuiltinPlugin({ name, options: {} }); } } })[name];
const make = (name, ...args) => new (builtin(name))(...args);
export default {
  plugins: [
    make('DefinePlugin', { MODE_NAME: '"defined"' }),
    make('ProvidePlugin', { provided: [fileURLToPath(new URL('./provided.js', import.meta.url)), 'default'] }),
    make('NormalModuleReplacementPlugin', /^\.\/a\.js$/, './b.js'),
    make('IgnorePlugin', { resourceRegExp: /^\.\/ignored\.js$/ }),
    make('BannerPlugin', { banner: 'globalThis.BANNER = 1;', raw: true }),
    // Pack minifies by itself: nothing to do, and nothing to warn of.
    make('SwcJsMinimizerRspackPlugin', {}),
    make('LightningCssMinimizerRspackPlugin', {}),
  ],
};
