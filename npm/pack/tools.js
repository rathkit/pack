'use strict';
// The tools whose functions `rkp(tool, …)` takes the place of. A name is here when the same program does the same with the tool and with Pack
// (tools/run-in-code.mjs in the repository). Design: docs/design/rkp-in-code.md.

/**
 * name → `main`, the build function that `rkp(name, …)` stands for; `functions`, the others, each called as `rkp.NAME(name, …)`; and `only`, options
 * that no other tool here and Pack itself do not have, to say which name is missing when they are given without one.
 */
exports.tools = (host) => ({
  webpack: { main: (...args) => host().tools.webpack(...args), functions: {}, only: ['module', 'optimization', 'output', 'devServer', 'devtool', 'experiments', 'resolve', 'entry', 'externals', 'performance'] },
  rspack: { main: (...args) => host().tools.rspack(...args), functions: {}, only: [] },
});
