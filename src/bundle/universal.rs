//! `--format umd` and `--format amd`: what stands around a CommonJS file so that it also runs as a plain script or with an AMD loader.
//! The file itself is a function of `exports`, `module` and `require`.

use super::is_identifier_name;
use std::fmt::Write;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Universal {
    /// Node, an AMD loader, or a plain script whose exports are a global.
    Umd,
    Amd,
}

/// The name of the global for a module that `globals` does not name: `react-dom` is `reactDom`, as Rollup guesses it.
fn guessed(spec: &str) -> String {
    let mut name = String::new();
    let mut upper = false;
    for c in spec.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '$' {
            name.extend(if upper { c.to_uppercase().collect::<Vec<_>>() } else { vec![c] });
            upper = false;
        } else {
            upper = !name.is_empty();
        }
    }
    if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
        name.insert(0, '_');
    }
    name
}

fn member(object: &str, name: &str) -> String {
    if is_identifier_name(name) { format!("{object}.{name}") } else { format!("{object}[{}]", crate::loader::quote(name)) }
}

/// The text before and after the file. `externals` are the modules it requires.
pub fn around(kind: Universal, global_name: Option<&str>, globals: &[(String, String)], externals: &[String]) -> (String, &'static str) {
    let quoted: Vec<String> = externals.iter().map(|spec| crate::loader::quote(spec)).collect();
    let pairs = |value: &dyn Fn(usize, &str) -> String| externals.iter().zip(&quoted).enumerate().map(|(i, (spec, name))| format!("{name}:{}", value(i, spec))).collect::<Vec<_>>().join(",");
    let names: String = quoted.iter().map(|name| format!(",{name}")).collect();
    // (What the loader gives comes as arguments, in the order of the names.)
    let require = if externals.is_empty() { String::new() } else { format!(",function(n){{return{{{}}}[n]}}", pairs(&|i, _| format!("d[{}]", i + 2))) };
    let amd = format!("define([\"exports\",\"module\"{names}],function(e,m){{{}f(e,m{require})}})", if externals.is_empty() { "" } else { "var d=arguments;" });
    if kind == Universal::Amd {
        return (format!("(function(f){{{amd}}})(function(exports,module,require){{\n"), "});\n");
    }
    let read = |_: usize, spec: &str| {
        let global = globals.iter().find(|(name, _)| name == spec).map_or_else(|| guessed(spec), |(_, global)| global.clone());
        global.split('.').fold("g".to_string(), |object, part| member(&object, part))
    };
    let require = if externals.is_empty() { String::new() } else { format!(",function(n){{return{{{}}}[n]}}", pairs(&read)) };
    let mut script = format!("g=typeof globalThis!==\"undefined\"?globalThis:g||self;var m={{exports:{{}}}};f(m.exports,m{require})");
    if let Some(name) = global_name {
        let mut object = "g".to_string();
        let parts: Vec<&str> = name.split('.').collect();
        for part in &parts[..parts.len() - 1] {
            object = member(&object, part);
            let _ = write!(script, ";{object}={object}||{{}}");
        }
        let _ = write!(script, ";{}=m.exports", member(&object, parts[parts.len() - 1]));
    }
    (
        format!("(function(g,f){{if(typeof exports===\"object\"&&typeof module!==\"undefined\")f(exports,module,require);else if(typeof define===\"function\"&&define.amd){amd};else{{{script}}}}})(this,function(exports,module,require){{\n"),
        "});\n",
    )
}
