# From Parcel

Pack takes the place of `@parcel/core`. Your entries, targets, `.parcelrc` and `.env` files stay as they are.

## The command

```sh
rkp exec parcel serve src/index.html   # in place of: parcel serve src/index.html
rkp exec parcel build src/index.html
```

Your project keeps `parcel` for this, because the command and its messages are its own.

## In a program

`new` goes, and the rest stays. `@parcel/core` is not needed here.

```js
import { rkp } from '@rathkit/pack';

const bundler = rkp('parcel', { entries: 'src/index.html', mode: 'production' });
const { bundleGraph, buildTime } = await bundler.run();
```

`watch(callback)` builds again when a file changes. With `serveOptions: { port: 1234 }` it also serves the pages.

## What is read

| From | What |
| --- | --- |
| the entries | pages, scripts, sheets, folders and patterns |
| `package.json` | `source`, `main`, `module`, `browser`, `types`, `targets`, `engines`, `browserslist`, `alias` |
| `.env` and the others | `process.env.NAME`, written into programs for browsers |
| `.parcelrc` | transformers, resolvers, namers, runtimes, optimizers, compressors, validators and reporters |
| `.proxyrc`, `.proxyrc.js` | what the server passes on |
| `.posthtmlrc` | plugins for pages |
| `.postcssrc`, `.babelrc`, `babel.config.js` | PostCSS and Babel, with your plugins. Flow types go where the project depends on `flow-bin` |
| `.sass`, `.scss`, `.less`, `.styl` files | the compiler of your project, or Parcel's plugin for it |
| `.vue`, `.mdx`, `.yaml`, `.graphql` and others | Parcel's transformer, where your project has it |
| imports | `url:`, `data-url:`, `bundle-text:`, `npm:`, `/from-the-project.js`, `~/from-the-package.js` |

## What is different

- **Hot updates:** a changed style sheet is replaced in the page. Any other change loads the page again, and `module.hot` is `undefined`.
- **Packages are not installed by themselves.** One that is missing is an error.
- **Node modules in a browser:** `buffer`, `path` and the like need the package that stands for them in your project.
- **Pictures** are not converted or resized: `?as=webp&width=200` is ignored, with a warning.
- **Macros** (`with { type: 'macro' }`) are not run.
- **Server components** and `react-static` are not built.
- Packagers and bundlers in a `.parcelrc` are not used.
- There is no cache folder, and `cache`, `inputFS`, `outputFS` and `workerFarm` have no effect.
- Names have another hash, and shared code may be split in other places.
