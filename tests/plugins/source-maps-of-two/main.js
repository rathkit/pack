// line 1
// line 2
const places = [];
for (const make of [
  () => new Error('first'),
  () => {
    // line 7
    return new Error('second');
  },
]) {
  const frame = make().stack.split('\n').find((l) => l.includes('main.js'));
  places.push(/main\.js:(\d+):/.exec(frame)?.[1]);
}
console.log('made on lines', places.join(' and '));
