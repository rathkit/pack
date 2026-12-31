// The table of the files of a program that is written as plain scripts (`--format iife --splitting`). An entry brings it along; the other files add
// themselves to the list of its name, before or after. `first` is the entry: its file, the files it needs, its code, and its external modules.
function (self, name, base, first) {
  var before = self[name];
  if (before && before.start) return before.start(first);
  var page = self.document, files = {}, loading = {}, waiting = [];
  var tag = page && (page.currentScript || page.scripts[page.scripts.length - 1]);
  var nonce = tag && (tag.nonce || tag.getAttribute("nonce"));
  // Without a public path the files are where this one is.
  if (base == null) {
    base = (tag ? tag.src : self.location.href).replace(/[?#].*$/, "");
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
  var run = function (file) {
    var entry = files[file];
    if (entry.ran) return entry.wait;
    entry.ran = 1;
    var waits = entry.needs.map(run).filter(Boolean);
    var require = function (id) {
      if (files[id]) return files[id].module.exports;
      if (entry.outside && entry.outside[id]) return entry.outside[id]();
      throw new Error("Cannot find module '" + id + "'");
    };
    require.load = load;
    require.url = address(file);
    var body = function () { return entry.code.call(void 0, entry.module.exports, require, entry.module); };
    return entry.wait = waits.length ? Promise.all(waits).then(body) : body();
  };
  // Runs the entries that have all they need. One that fails does not keep the others from running.
  var wake = function () {
    for (var i = 0; i < waiting.length; i++) {
      if (missing(waiting[i], {}, []).length) continue;
      try { run(waiting.splice(i, 1)[0]); } finally { wake(); }
      return;
    }
  };
  var add = function (item) {
    if (!files[item[0]]) files[item[0]] = { needs: item[1], code: item[2], outside: item[3], module: { exports: {} } };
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
  var load = function (file) {
    return ready(file).then(function () { return run(file); }).then(function () { return files[file].module.exports; });
  };
  var table = self[name] = {
    push: function (item) { add(item); wake(); },
    start: function (item) {
      var file = item[0];
      if (files[file]) return files[file].module.exports;
      add(item);
      if (!missing(file, {}, []).length) run(file);
      else {
        waiting.push(file);
        // A file that has a tag in the page comes by itself. The page may name only the entry.
        var rest = function () {
          var tags = [].map.call(page ? page.scripts : [], function (script) { return script.src; });
          var list = missing(file, {}, []).filter(function (other) { return tags.indexOf(address(other)) < 0; });
          if (list.length) Promise.all(list.map(fetch)).then(rest);
        };
        if (page && page.readyState == "loading") page.addEventListener("DOMContentLoaded", rest);
        else rest();
      }
      return files[file].module.exports;
    }
  };
  (before || []).forEach(add);
  return table.start(first);
}
