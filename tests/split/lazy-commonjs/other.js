const { default: lib } = await import('./lib.cjs');
console.log('other', lib.name, lib.uses);
