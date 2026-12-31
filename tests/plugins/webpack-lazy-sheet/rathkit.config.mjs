import { fileURLToPath } from 'node:url';
const here = (name) => fileURLToPath(new URL(name, import.meta.url));
// (Known by its name and by its path: neither package is loaded for this.)
class HtmlWebpackPlugin { apply() {} }
export default {
  module: { rules: [
    { test: /\.css$/, use: ['/node_modules/mini-css-extract-plugin/dist/loader.js', here('./list-loader.cjs')] },
    // The second loader is given the map of the first, and what else that one says.
    { test: /lazy\.js$/, use: [here('./second.cjs'), here('./first.cjs')] },
  ] },
  plugins: [new HtmlWebpackPlugin()],
};
