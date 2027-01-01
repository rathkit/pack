# From Farm

Pack takes the place of Farm's compiler. Your `farm.config.ts`, its plugins and your `.env` files stay as they are.

## The command

```sh
rkp exec farm start   # in place of: farm start
rkp exec farm build
```

Your project keeps `@farmfe/core` and `@farmfe/cli` for this: they read the configuration, and the server is Farm's.

## In a program

Put the name first, and the rest stays.

```js
import { rkp } from '@rathkit/pack';

await rkp('farm', { compilation: { input: { index: './index.html' } } });   // build(config)
await rkp.start('farm', { server: { port: 9000 } });                        // start(config)
```

`rkp.watch('farm', config)` and `rkp.preview('farm', config)` are there too.

## What is read

| From | What |
| --- | --- |
| `compilation.input` | pages and scripts |
| `compilation.output` | `path`, `publicPath`, `filename`, `entryFilename`, `assetsFilename`, `targetEnv`, `format` (one or several), `libraryBundleType` |
| `compilation` | `resolve`, `external`, `define`, `sourcemap`, `minify`, `css.modules`, `html.base`, `presetEnv`, `script` |
| `plugins` | plugins written in JavaScript, with their hooks |
| `plugins` | of those written in Rust: `@farmfe/plugin-react` and `@farmfe/plugin-sass` |
| `vitePlugins` | plugins for Vite and Rollup |

## What is different

- **Other plugins written in Rust** run only in Farm's own compiler, and are an error here. Most have a counterpart for Vite: put `@vitejs/plugin-vue` in `vitePlugins` in place of `@farmfe/plugin-vue`.
- **Hot updates:** a changed style sheet is replaced in the page. Any other change loads the page again.
- **`presetEnv`** rewrites syntax for your browsers, but adds no polyfills. Lists like `> 1%` need `browserslist` in the project.
- **Scripts of a page** are written as ES modules.
- **`partialBundling`** rules are not followed: Pack decides which files share code.
- **`runtime.plugins`** are not loaded, since the output has no runtime of Farm's.
- There is no lazy compilation and no cache folder. The hooks `augmentResourcePotHash`, `pluginCacheLoaded` and `writePluginCache` are not called.
