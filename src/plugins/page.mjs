// Code that a build puts in a page: it runs in the browser, never in the bundler.

/** What `vite/modulepreload-polyfill` is in a page (see `preloadPolyfillPlugin`). */
const PRELOAD_POLYFILL = `if (!document.createElement('link').relList?.supports?.('modulepreload')) {
  const seen = new Set();
  const load = () => {
    for (const { href, integrity, referrerPolicy, crossOrigin } of document.querySelectorAll('link[rel="modulepreload"]')) {
      if (seen.has(href)) continue;
      seen.add(href);
      fetch(href, { integrity, referrerPolicy: referrerPolicy || undefined, credentials: { 'use-credentials': 'include', anonymous: 'omit' }[crossOrigin] ?? 'same-origin' });
    }
  };
  load();
  new MutationObserver(load).observe(document, { childList: true, subtree: true });
}`;
