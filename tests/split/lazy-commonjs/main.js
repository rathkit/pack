import eager from './eager.cjs';
console.log('main', eager.name);
const lib = await import('./lib.cjs');
console.log(lib.default.name, lib.name, Object.keys(lib).filter((k) => k !== 'module.exports').sort().join());
const data = await import('./data.json', { with: { type: 'json' } }).then((m) => m.default);
console.log(data.text, data.list.length);
// An entry has it already, so it is the same object and no file of its own.
console.log((await import('./eager.cjs')).default === eager);
// A function as the whole export, and a module that says it was an ES module.
console.log((await import('./call.cjs')).default(2), (await import('./was-esm.cjs')).default.default);
const { inner } = await import('./lazy.js');
console.log(inner, (await import('./lib.cjs')).default === lib.default);
