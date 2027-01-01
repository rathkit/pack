//! `--format iife --splitting`: a program of several files as plain scripts. Each file is written as CommonJS, and then put into a function that a
//! table on the page (`scripts.js`) runs when the files it needs are there.

use super::json_string;
use std::fmt::Write;

/// How a program of several files finds its files on the page.
#[derive(Clone, Debug, Hash)]
pub struct Scripts {
    /// The name of the table: a property of the global object, not the same for two programs of one page.
    pub name: String,
    /// What the addresses of the files start with. Without it they are where the entry is.
    pub base: Option<String>,
    /// Each entry has its own modules, also those in a file that it shares with others (webpack without `runtimeChunk: "single"`).
    pub apart: bool,
    /// What stands around an entry's exports, `self.Lib = ` and `;`: how a library gives them out.
    pub around: Option<(String, String)>,
}

/// What is known of a file when it is put into its function.
pub(super) struct ScriptFile<'t> {
    pub file: &'t str,
    /// The files it needs before it runs.
    pub needs: Vec<&'t str>,
    pub entry: bool,
    /// Something in another file needs this one, or it loads one.
    pub linked: bool,
    /// It has an `await` at the top.
    pub waits: bool,
    /// The external modules it reads, with the global each one is.
    pub outside: Vec<(&'t str, &'t str)>,
    /// Its text may name `exports` or `module`.
    pub exports: bool,
    /// The text around the exports of an entry.
    pub given: Option<(String, String)>,
}

/// The table's code, without the comments before it.
fn table() -> &'static str {
    let text = include_str!("scripts.js");
    &text[text.find("function (self").expect("the table is a function")..]
}

/// The table as it is written: `import()` is a syntax error to an engine from before it.
fn table_for(old: bool) -> String {
    if old { table().replace("import(address(file)).then(end, end);", "end();") } else { table().to_string() }
}

fn small_table(old: bool) -> &'static str {
    static TEXT: [std::sync::OnceLock<String>; 2] = [const { std::sync::OnceLock::new() }; 2];
    TEXT[usize::from(old)].get_or_init(|| {
        let settings = crate::minify::Options { whitespace: true, identifiers: true, syntax: true, legacy: true, ..Default::default() };
        let text = crate::minify::minify(&format!("({})", table_for(old)), &settings).expect("the table is JavaScript");
        text.trim_end_matches(';').to_string()
    })
}

/// `self.Name = ` or `(self.a = self.a || {}).b = `, so that a script after this one finds the exports.
pub(super) fn global(name: &str) -> (String, String) {
    let mut parts = name.split('.');
    let mut out = format!("self.{}", parts.next().unwrap_or_default());
    for part in parts {
        out = format!("({out} = {out} || {{}}).{part}");
    }
    (out + " = ", ";".to_string())
}

/// What is written before a file's text and after it.
pub(super) fn around(scripts: &Scripts, file: &ScriptFile, small: bool, old: bool) -> (String, String) {
    let code = if file.waits { "async function" } else { "function" };
    let exported = file.given.is_some();
    let (given, end) = file.given.clone().unwrap_or_else(|| (String::new(), ";".to_string()));
    if file.entry && !file.linked && file.outside.is_empty() && !file.waits {
        if !exported && !file.exports {
            let before = match (old, small) {
                (true, _) => "(function () {",
                (false, false) => "(() => {",
                (false, true) => "(()=>{",
            };
            return (before.to_string(), "})();".to_string());
        }
        // `module.exports` is set by a file whose entry is CommonJS.
        let exports = if !exported { "" } else { "return \"exports\" in module ? module.exports : exports;\n" };
        return (format!("{given}(function (exports, module) {{"), format!("{exports}}})({{}}, {{}}){end}"));
    }
    let needs: Vec<String> = file.needs.iter().map(|need| json_string(need)).collect();
    let mut outside = String::new();
    for (spec, name) in &file.outside {
        let _ = write!(outside, "{}{}: function () {{ return {name}; }}", if outside.is_empty() { ", { " } else { ", " }, json_string(spec));
    }
    if !outside.is_empty() {
        outside.push_str(" }");
    }
    let item = format!("[{}, [{}], {code} (exports, require, module) {{", json_string(file.file), needs.join(", "));
    let name = json_string(&scripts.name);
    if file.entry {
        let base = scripts.base.as_deref().map_or("null".to_string(), json_string);
        let table = if small { small_table(old).to_string() } else { format!("({})", table_for(old)) };
        // (A library may run in Node.js too.)
        let own = if exported { "typeof self != \"undefined\" ? self : globalThis" } else { "self" };
        return (format!("{given}{table}({own}, {name}, {base}, {}, {item}", u8::from(scripts.apart)), format!("}}{outside}]){end}"));
    }
    (format!("(self[{name}] = self[{name}] || []).push({item}"), format!("}}{outside}]);"))
}

/// The name that a comment in an `import()` gives the file: `/* webpackChunkName: "name" */`.
pub(super) fn chunk_name(call: &str) -> Option<&str> {
    // (`[request]` and `[index]` are for an import of a pattern.)
    comment_value(call, "webpackChunkName").filter(|name| !name.is_empty() && !name.contains('['))
}

/// The string that a comment in an `import()` gives to one of webpack's names.
pub(super) fn comment_value<'a>(call: &'a str, what: &str) -> Option<&'a str> {
    let mut rest = call;
    while let Some(start) = rest.find("/*") {
        let end = start + rest[start..].find("*/")?;
        if let Some(at) = rest[start..end].find(what) {
            let value = rest[start + at + what.len()..end].trim_start().strip_prefix(':')?.trim_start();
            let quote = value.chars().next().filter(|c| matches!(c, '"' | '\'' | '`'))?;
            return value[1..].split(quote).next();
        }
        rest = &rest[end + 2..];
    }
    None
}

#[cfg(test)]
mod tests {
    use super::chunk_name;

    #[test]
    fn reads_the_name_of_a_chunk() {
        for (call, name) in [
            (r#"import(/* webpackChunkName: "a-b" */ './x')"#, Some("a-b")),
            (r#"import(/* webpackPrefetch: true, webpackChunkName: 'pages/a' */ './x')"#, Some("pages/a")),
            ("import(/* one */ /*webpackChunkName:`c`*/ './x')", Some("c")),
            (r#"import(/* webpackChunkName: "[request]" */ './x')"#, None),
            ("import('./webpackChunkName')", None),
            ("import(/* webpackMode: \"lazy\" */ './x')", None),
        ] {
            assert_eq!(chunk_name(call), name, "{call}");
        }
    }
}
