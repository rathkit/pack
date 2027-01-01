// The table of the files of a program that is written as plain scripts (`--format iife --splitting`). An entry brings it along; the other files add
// themselves to the list of its name, before or after. `first` is the entry: its file, the files it needs, its code, and its external modules.
// With `apart` it does not share the modules in those files with other entries: each has its own.
function (self, name, base, apart, first) {
  var before = self[name];
  if (before && before.start) return before.start(first, apart);
  var page = self.document, files = {}, loading = {}, waiting = [], shared = {};
  var tag = page && (page.currentScript || page.scripts[page.scripts.length - 1]);
  var nonce = tag && (tag.nonce || tag.getAttribute("nonce"));
  // Without a public path the files are where this one is.
  if (base == null) {
    base = (tag ? tag.src : self.location ? self.location.href : "").replace(/[?#].*$/, "");
    base = base.slice(0, first[0].split("/").reduce(function (at) { return base.lastIndexOf("/", at - 1); }, base.length) + 1);
  }
  var address = function (file) { return new URL(base + file, page ? page.baseURI : self.location.href).href; };
  // The files that `file` needs and that are not here, itself included.
  var missing = function (file, seen, list) {
    if (seen[file]) return list;
    seen[file] = 1;
    if (files[file]) files[file].needs.forEach(function (other) { missing(other, seen, list); });
    else list.push(file);
    return list;
  };
  // What a file gives to the others.
  var give = function (exports, all) {
    for (var name in all) Object.defineProperty(exports, name, { get: all[name], enumerable: true });
    Object.defineProperty(exports, "__esModule", { value: true });
  };
  // `ran` has the files that have run, for one entry or for all of them.
  var run = function (file, ran) {
    if (ran[file]) return ran[file].wait;
    var entry = files[file], one = ran[file] = { module: { exports: {} } };
    var waits = entry.needs.map(function (other) { return run(other, ran); }).filter(Boolean);
    var require = function (id) {
      if (ran[id]) return ran[id].module.exports;
      if (entry.outside && entry.outside[id]) return entry.outside[id]();
      throw new Error("Cannot find module '" + id + "'");
    };
    require.load = function (other) {
      return ready(other).then(function () { return run(other, ran); }).then(function () { return ran[other].module.exports; });
    };
    require.give = give;
    if (page || self.location) require.url = address(file);
    var body = function () { return entry.code.call(void 0, one.module.exports, require, one.module); };
    return one.wait = waits.length ? Promise.all(waits).then(body) : body();
  };
  // Runs the entries that have all they need. One that fails does not keep the others from running.
  var wake = function () {
    for (var i = 0; i < waiting.length; i++) {
      if (missing(waiting[i][0], {}, []).length) continue;
      try { run.apply(null, waiting.splice(i, 1)[0]); } finally { wake(); }
      return;
    }
  };
  var add = function (item) {
    if (!files[item[0]]) files[item[0]] = { needs: item[1], code: item[2], outside: item[3] };
  };
  var fetch = function (file) {
    return loading[file] = loading[file] || new Promise(function (done, fail) {
      var end = function (error) {
        if (files[file]) return done();
        delete loading[file];
        error = new Error("Loading chunk " + file + " failed.\n(" + address(file) + ")");
        error.name = "ChunkLoadError";
        fail(error);
      };
      if (!page) {
        try { self.importScripts(address(file)); end(); } catch (error) { import(address(file)).then(end, end); }
        return;
      }
      var script = page.createElement("script");
      if (nonce) script.setAttribute("nonce", nonce);
      script.src = address(file);
      script.onload = script.onerror = function () { script.remove(); end(); };
      page.head.appendChild(script);
    });
  };
  var ready = function (file) {
    var list = missing(file, {}, []);
    return list.length ? Promise.all(list.map(fetch)).then(function () { return ready(file); }) : Promise.resolve();
  };
  var table = self[name] = {
    push: function (item) { add(item); wake(); },
    start: function (item, apart) {
      var file = item[0], ran = apart ? {} : shared, one;
      if (files[file]) return;
      add(item);
      if (!missing(file, {}, []).length) {
        run(file, ran);
        one = ran[file];
        return one.wait ? one.wait.then(function () { return one.module.exports; }) : one.module.exports;
      }
      waiting.push([file, ran]);
      // A file that has a tag in the page comes by itself. The page may name only the entry.
      var rest = function () {
        var tags = [].map.call(page ? page.scripts : [], function (script) { return script.src; });
        var list = missing(file, {}, []).filter(function (other) { return tags.indexOf(address(other)) < 0; });
        if (list.length) Promise.all(list.map(fetch)).then(rest);
      };
      if (page && page.readyState == "loading") page.addEventListener("DOMContentLoaded", rest);
      else rest();
    }
  };
  (before || []).forEach(add);
  return table.start(first, apart);
}
