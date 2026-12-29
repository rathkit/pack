// `server.proxy` of a Vite config under `rkp serve`.
//
// This file is appended to host.mjs and shares its scope. The rules hold functions (`rewrite`, `bypass`, `configure`), so they run here: a small
// server on the loopback that Rust passes the connections of matching requests to as they are. An answer goes on while it comes in, so event
// streams, large files and WebSockets work.

// `token` is what Rust sends with a request: a page or a program that finds the port has not been through the checks the server makes, and gets nothing.
const proxying = { rules: null, server: null, port: 0, token: '' };
const OWN_HEADER = 'x-rathkit-pack-proxy';
const hopByHop = new Set(['connection', 'keep-alive', 'transfer-encoding', 'proxy-connection']);
const admitted = (req) => {
  const given = req.headers[OWN_HEADER];
  delete req.headers[OWN_HEADER];
  return proxying.token !== '' && given === proxying.token;
};

/** The rules in the order of the config. A string is a target, which is told its own name as `Host`, as in Vite. */
const proxyRules = (proxy) =>
  Object.entries(proxy ?? {})
    .filter(([, given]) => given)
    .map(([context, given]) => {
      const options = typeof given === 'string' ? { target: given, changeOrigin: true } : given;
      const events = makeEmitter();
      options.configure?.(events, options);
      const pattern = context.startsWith('^') ? new RegExp(context) : null;
      return { context, options, events, matches: (url) => (pattern ? pattern.test(url) : url.startsWith(context)) };
    });

const ruleFor = (url) => proxying.rules.find((rule) => rule.matches(url));

/** Where a rule sends requests. `target` is an address or its parts, as `http.request` takes them. */
const targetOf = ({ target }) => {
  if (typeof target === 'string' || target instanceof URL) return new URL(target);
  if (!target) throw new Error('the rule has no `target`');
  const { protocol = 'http:', host, hostname = host ?? 'localhost', port, path: at = '' } = target;
  return new URL(`${protocol.replace(/:?$/, ':')}//${hostname}${port && !String(hostname).includes(':') ? `:${port}` : ''}${at}`);
};

/** The path at the target: its own path first, then that of the request (`rewrite` was applied to it). */
const pathAt = (target, url, options) => {
  const own = options.prependPath === false ? '' : target.pathname;
  const asked = options.ignorePath ? '' : url;
  if (!asked) return (own || '/') + target.search;
  return `${own.replace(/\/$/, '')}/${asked.replace(/^\//, '')}`;
};

/** What the request to the target is made of. */
const outgoing = (req, options, upgrade) => {
  const target = targetOf(options);
  const secure = /^(https|wss):$/.test(target.protocol);
  const headers = { ...req.headers, ...options.headers };
  // (The connection to the target is this server's own.)
  if (!upgrade) headers.connection = 'close';
  if (options.changeOrigin) headers.host = target.host;
  if (upgrade && options.rewriteWsOrigin) headers.origin = `${secure ? 'https' : 'http'}://${target.host}`;
  if (options.xfwd) {
    headers['x-forwarded-for'] ??= '127.0.0.1';
    headers['x-forwarded-proto'] ??= 'http';
    headers['x-forwarded-host'] ??= req.headers.host ?? '';
  }
  return {
    secure,
    options: {
      protocol: secure ? 'https:' : 'http:',
      hostname: target.hostname.replace(/^\[|\]$/g, ''),
      port: target.port || (secure ? 443 : 80),
      method: options.method ?? req.method,
      path: pathAt(target, req.url, options),
      headers,
      auth: options.auth ?? (target.username ? `${decodeURIComponent(target.username)}:${decodeURIComponent(target.password)}` : undefined),
      agent: options.agent ?? false,
      localAddress: options.localAddress,
      rejectUnauthorized: options.secure !== false,
      ...(net.isIP(target.hostname.replace(/^\[|\]$/g, '')) ? {} : { servername: options.changeOrigin ? target.hostname : undefined }),
    },
    target,
  };
};

const cookieRewriter = (attribute, given) => {
  if (!given) return (cookie) => cookie;
  const map = typeof given === 'string' ? { '*': given } : given;
  return (cookie) =>
    cookie.replace(new RegExp(`(;\\s*${attribute}=)([^;]+)`, 'i'), (all, before, value) => {
      const to = value in map ? map[value] : map['*'];
      return to === undefined ? all : to === '' ? '' : before + to;
    });
};

/** The headers of the target's answer, for the page: what hooks left in `from.headers`, spelled as the target did. */
const answerHeaders = (from, req, options, target) => {
  const spelled = new Map(from.rawHeaders.filter((_, i) => i % 2 === 0).map((name) => [name.toLowerCase(), name]));
  const domain = cookieRewriter('domain', options.cookieDomainRewrite);
  const cookiePath = cookieRewriter('path', options.cookiePathRewrite);
  const headers = {};
  for (let [name, value] of Object.entries(from.headers)) {
    if (value === undefined || hopByHop.has(name)) continue;
    if (name === 'set-cookie') value = [value].flat().map((cookie) => cookiePath(domain(cookie)));
    if (name === 'location' && [201, 301, 302, 307, 308].includes(from.statusCode) && (options.hostRewrite || options.autoRewrite || options.protocolRewrite)) {
      const to = new URL(value, target);
      if (to.host === target.host) {
        if (options.hostRewrite) to.host = options.hostRewrite;
        else if (options.autoRewrite && req.headers.host) to.host = req.headers.host;
        if (options.protocolRewrite) to.protocol = options.protocolRewrite;
        value = to.href;
      }
    }
    headers[spelled.get(name) ?? name] = value;
  }
  return headers;
};

const requesterOf = async (secure) => (secure ? await import('node:https') : await import('node:http')).request;

async function proxyRequest(req, res) {
  const rule = admitted(req) ? ruleFor(req.url) : null;
  if (!rule) {
    res.writeHead(404, { 'content-type': 'text/plain' }).end('Not found');
    return;
  }
  const { options, events } = rule;
  const asked = req.url;
  const fail = (error) => {
    log('error', `[proxy] ${asked}: ${error?.message || error?.code || error}`);
    events.emit('error', error, req, res);
    if (res.headersSent) res.destroy();
    else if (!res.writableEnded) res.writeHead(500, { 'content-type': 'text/plain' }).end();
  };
  try {
    if (options.rewrite) req.url = options.rewrite(req.url);
    const to = outgoing(req, options, false);
    const send = await requesterOf(to.secure);
    const out = send(to.options);
    if (options.proxyTimeout) out.setTimeout(options.proxyTimeout, () => out.destroy(new Error('the target did not answer in time')));
    if (options.timeout) req.setTimeout(options.timeout);
    out.on('error', fail);
    // The page has gone: the target need not go on.
    res.on('close', () => out.destroy());
    out.on('response', (from) => {
      events.emit('proxyRes', from, req, res);
      if (options.selfHandleResponse || res.headersSent) return;
      res.writeHead(from.statusCode, from.statusMessage, answerHeaders(from, req, options, to.target));
      res.flushHeaders();
      from.on('error', () => res.destroy());
      from.on('aborted', () => res.destroy());
      from.pipe(res);
    });
    events.emit('proxyReq', out, req, res, options);
    if (!out.destroyed && !out.writableEnded) req.pipe(out);
  } catch (error) {
    fail(error);
  }
}

async function proxyUpgrade(req, socket, head) {
  socket.on('error', () => {});
  const rule = admitted(req) ? ruleFor(req.url) : null;
  const takes = rule && (rule.options.ws || /^wss?:/.test(String(rule.options.target?.protocol ?? rule.options.target ?? '')));
  if (!takes) return socket.end('HTTP/1.1 404 Not Found\r\nconnection: close\r\ncontent-length: 0\r\n\r\n');
  const { options, events } = rule;
  const asked = req.url;
  const fail = (error) => {
    log('error', `[proxy] ${asked}: ${error?.message || error?.code || error}`);
    events.emit('error', error, req, socket);
    socket.destroy();
  };
  try {
    if (options.rewrite) req.url = options.rewrite(req.url);
    const to = outgoing(req, options, true);
    const out = (await requesterOf(to.secure))(to.options);
    socket.on('close', () => out.destroy());
    out.on('error', fail);
    const headOf = (from) => {
      const headers = [];
      for (let i = 0; i < from.rawHeaders.length; i += 2) headers.push(`${from.rawHeaders[i]}: ${from.rawHeaders[i + 1]}`);
      return `HTTP/1.1 ${from.statusCode} ${from.statusMessage}\r\n${headers.join('\r\n')}\r\n\r\n`;
    };
    // The target does not want one.
    out.on('response', (from) => {
      if (from.headers['transfer-encoding']) {
        socket.end(`HTTP/1.1 ${from.statusCode} ${from.statusMessage}\r\nconnection: close\r\ncontent-length: 0\r\n\r\n`);
        from.resume();
        return;
      }
      socket.write(headOf(from));
      from.pipe(socket);
    });
    out.on('upgrade', (from, other, first) => {
      other.on('error', () => socket.destroy());
      other.on('close', () => socket.destroy());
      socket.on('close', () => other.destroy());
      other.setNoDelay(true);
      other.setTimeout(0);
      socket.setTimeout(0);
      socket.write(headOf(from));
      if (first.length) socket.write(first);
      if (head.length) other.write(head);
      events.emit('open', other);
      other.pipe(socket).pipe(other);
    });
    events.emit('proxyReqWs', out, req, socket, options, head);
    out.end();
  } catch (error) {
    fail(error);
  }
}

/** Starts passing on what the config's rules name: `{ port, token, prefixes, ask }`, or nothing without rules. With `ask`, only `proxyDecision` can tell. */
async function startProxy(settings) {
  proxying.rules = proxyRules(settings);
  if (!proxying.rules.length) return null;
  if (!proxying.server) {
    const http = await import('node:http');
    proxying.server = http.createServer({ requestTimeout: 0, headersTimeout: 0 }, proxyRequest);
    proxying.server.on('upgrade', proxyUpgrade);
    await new Promise((resolve, reject) => proxying.server.once('error', reject).listen(0, '127.0.0.1', resolve));
    // (The process ends with the server whose plugins these are.)
    proxying.server.unref();
    proxying.port = proxying.server.address().port;
    proxying.token = crypto.randomBytes(24).toString('hex');
  }
  return {
    port: proxying.port,
    token: proxying.token,
    prefixes: proxying.rules.filter((rule) => !rule.context.startsWith('^')).map((rule) => rule.context),
    ask: proxying.rules.some((rule) => rule.context.startsWith('^') || rule.options.bypass),
  };
}

/** For rules that are patterns or have `bypass`: whether a request is passed on (`proxy`), goes on here under another address (`url`), or is answered. */
async function proxyDecision(request) {
  const rule = ruleFor(request.url);
  if (!rule) return {};
  if (!rule.options.bypass) return { proxy: true };
  let answer = null;
  const req = makeRequest(request);
  const upgrade = !!request.headers.upgrade;
  const res = upgrade ? undefined : makeResponse((out) => (answer = { handled: true, status: out.status, headers: out.headers, body: out.body.toString('base64') }));
  const to = await rule.options.bypass(req, res, rule.options);
  if (answer) return answer;
  if (to === false) return { handled: true, status: 404, headers: {}, body: '' };
  if (typeof to === 'string') return { url: to };
  return { proxy: true };
}

Object.assign(handlers, { proxyDecision });
