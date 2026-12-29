import { build, BuildError } from '@rathkit/pack';

// A plugin: hooks as in Rollup and Vite. `import x from './list.csv'` gives the lines of the file.
const csv = {
  name: 'csv',
  transform(code, id) {
    if (!id.endsWith('.csv')) return null;
    const rows = code.trim().split('\n').map((line) => line.split(','));
    return { code: `export default ${JSON.stringify(rows)};` };
  },
};

try {
  const result = await build({
    entries: 'src/main.js',
    outfile: 'dist/main.mjs',
    minify: true,
    plugins: [csv],
    metafile: 'dist/meta.json',
  });
  for (const warning of result.warnings) console.warn(warning);
  console.log(result.files.length, 'files,', Object.keys(result.metafile.inputs).length, 'modules');
} catch (error) {
  if (!(error instanceof BuildError)) throw error;
  // What the build reported: `src/main.js:3:1: Cannot find './x.js' ...`
  console.error(error.errors.join('\n'));
  process.exitCode = 1;
}
