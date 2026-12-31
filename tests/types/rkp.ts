// Calls of `rkp` as TypeScript sees them, with the packages of the tools installed. Checked by tools/check-types.mjs: a line after `@ts-expect-error` has to be
// an error, with the text in quotes, and no other line may be one.
import { rkp } from '@rathkit/pack';

export async function right() {
  const compiler = rkp('webpack', { mode: 'production', entry: './x', module: { rules: [{ test: /\.css$/, use: ['style-loader'] }] } });
  compiler.hooks.done.tap('own', (stats) => stats.hasErrors());
  compiler.run((error, stats) => error?.message ?? stats?.toJson());
  rkp('webpack', { entry: './x' }, (error, stats) => error?.message ?? stats?.hasErrors());
  rkp('webpack', [{ entry: './x' }, { entry: './y' }]).compilers.length;
  rkp('rspack', { entry: './x', experiments: { css: true } }).hooks.done;
  rkp('rspack', [{ entry: './x' }]).compilers.length;
  const { files } = await rkp({ entries: 'src/main.ts', outdir: 'dist' });
  const server = await rkp.serve({ entries: 'src/main.ts', port: 5173 });
  return [files.length, server.url];
}

export function wrong() {
  // @ts-expect-error "production"
  rkp('webpack', { mode: 'prod' });
  // @ts-expect-error 'entrie' does not exist
  rkp('webpack', { entrie: './x' });
  // @ts-expect-error '"webpak"' is not assignable
  rkp('webpak', { entry: './x' });
  // @ts-expect-error 'module' does not exist
  rkp({ entries: 'a', module: {} });
  // @ts-expect-error 'string' is not assignable
  rkp('webpack');
  // @ts-expect-error does not exist on type 'Compiler'
  rkp('webpack', { entry: './x' }).compilers;
}
