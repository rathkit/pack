// Two plugins that each add lines at the top and say so in a map: a stack trace goes back through both to the lines as written.
const B64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
const vlq = (n) => { let v = n < 0 ? (-n << 1) | 1 : n << 1, out = ''; do { let d = v & 31; v >>>= 5; if (v) d |= 32; out += B64[d]; } while (v); return out; };

const adds = (name, count) => ({
  name,
  transform(code, id) {
    if (!id.endsWith('main.js')) return null;
    const lines = code.split('\n');
    // Every line maps to the same line, `count` above it, from its first letter on.
    let before = 0;
    const mappings = ';'.repeat(count) + lines.map((line, i) => {
      const column = line.length - line.trimStart().length;
      const segment = vlq(column) + vlq(0) + vlq(i === 0 ? 0 : 1) + vlq(column - before);
      before = column;
      return segment;
    }).join(';');
    return { code: '// added\n'.repeat(count) + code, map: { version: 3, sources: [id], sourcesContent: [code], names: [], mappings } };
  },
});

export default { plugins: [adds('first', 3), adds('second', 2)] };
