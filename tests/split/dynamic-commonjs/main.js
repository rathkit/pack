// `import()` of CommonJS modules under splitting: they run where the call is, and only when it is made.
console.log('start');
const load = (name) => (name === 'a' ? import('./a.cjs') : import('./b.cjs'));
// (One after the other: of two files that are asked for at once, the one that is read first runs first.)
const one = async () => [await load('a'), await load('b'), await load('a')];
one().then(([a, b, again]) => {
  console.log(a.default.name, b.default.name, a.default === again.default);
  console.log(typeof a.helper, b.default.shared());
});
