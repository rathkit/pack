// What css-loader makes of a sheet: a module with the list of its pieces, and the class names on it.
module.exports = (css) => `const list = [["card", ${JSON.stringify(css.replace('.card', '.card_x1'))}]];\nlist.locals = { card: 'card_x1' };\nexport default list;`;
