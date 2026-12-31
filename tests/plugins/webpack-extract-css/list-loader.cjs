// What css-loader makes of a sheet: a module with the list of its pieces, and the class names on it. It uses a file of css-loader's own.
const path = require('path');
module.exports = (css) => `import makeList from ${JSON.stringify(path.join(__dirname, 'list.ts'))};
const list = makeList();
list.push(["card", ${JSON.stringify(css.replace('.card', '.card_x1'))}]);
list.locals = { card: 'card_x1' };
export default list;`;
