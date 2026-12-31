import { fileURLToPath } from 'node:url';
const list = fileURLToPath(new URL('./list-loader.cjs', import.meta.url));
// (The extract loader is known by its path and is never loaded: the bundler has its own style sheets.)
export default { module: { rules: [{ test: /\.css$/, use: ['/node_modules/mini-css-extract-plugin/dist/loader.js', list] }] } };
