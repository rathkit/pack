//! A JSON file that a program only imports becomes an ES module of the values it asks for.
//!
//! `import { version } from "./package.json"` is `const version = "1.2.3"`, and so is `import pkg from "./package.json"` when all the program does with
//! `pkg` is read `pkg.version`: the rest of the file is not in the bundle. A file whose whole value is used is `export default { ... }`.
//!
//! Everything else stays a CommonJS module that sets `module.exports`: a file that is required, loaded with `import()`, passed on with `export *`,
//! an entry, one that is used both whole and by name (a write to the whole would have to be seen by the name), and one whose text means something
//! else in JavaScript (`__proto__`) or to a module (`__esModule`).
//!
//! It is known only when all modules have been read, so the graph is changed at its end. A graph that is kept for another build is changed back
//! before its modules are used again (`undo`).

use crate::ast::{NodeId, NodeKind, UnaryOp, flags};
use crate::fxhash::FastSet as HashSet;
use crate::graph::{Edge, Graph, Memo, Module, ModuleId, ModuleKind};
use crate::json::Json;
use crate::module::{ExportSource, ImportName, ModuleRecord, RequestKind};
use crate::parser::ParseOptions;
use crate::semantic::SymbolId;
use std::sync::Arc;

/// From this size on a file that is used whole stays as it is: the wrapper is nothing beside it, and reading it as JavaScript takes time.
const BIG: usize = 256 << 10;

/// What was changed in a graph, with what was there.
#[derive(Default)]
pub struct Changed {
    /// The files, with their text.
    files: Vec<(ModuleId, Arc<String>)>,
    /// Imports of the whole that only read names of it, and are of the namespace now.
    imports: Vec<(ModuleId, usize)>,
}

impl Changed {
    /// The text of a file that was changed, as it was read.
    pub fn text_of(&self, id: ModuleId) -> Option<&Arc<String>> {
        self.files.iter().find(|(file, _)| *file == id).map(|(_, text)| text)
    }
}

/// What the modules ask of a file.
#[derive(Default)]
struct Asked {
    whole: bool,
    names: Vec<String>,
    /// The imports whose name is used as `name.field` alone.
    by_field: Vec<(ModuleId, usize)>,
}

/// Whether a module is a JSON file, changed or not.
pub fn is_json(graph: &Graph, id: ModuleId) -> bool {
    graph.modules[id.index()].kind == ModuleKind::Json || graph.json_names.files.iter().any(|(file, _)| *file == id)
}

pub fn apply(graph: &mut Graph) {
    let mut found: Vec<ModuleId> = graph.modules.iter().filter(|m| m.kind == ModuleKind::Json && !graph.entries.contains(&m.id)).map(|m| m.id).collect();
    if found.is_empty() {
        return;
    }
    // Who imports each, but for those something other than an import leads to.
    let mut importers: Vec<Vec<(ModuleId, usize)>> = vec![Vec::new(); graph.modules.len()];
    let mut refused: HashSet<ModuleId> = HashSet::default();
    for module in &graph.modules {
        for (request, (asked, edge)) in module.record.requests.iter().zip(&module.edges).enumerate() {
            let Edge::Module(to) = edge else { continue };
            if graph.modules[to.index()].kind != ModuleKind::Json {
                continue;
            }
            if module.kind != ModuleKind::Esm || asked.kind != RequestKind::Static || module.record.star_exports.contains(&request) {
                refused.insert(*to);
            }
            importers[to.index()].push((module.id, request));
        }
    }
    found.retain(|id| !refused.contains(id) && !importers[id.index()].is_empty());
    for id in found {
        let source = graph.modules[id.index()].source.clone();
        let Ok(value) = Json::parse(&source) else { continue };
        let fields: &[(String, Json)] = if let Json::Object(fields) = &value { fields } else { &[] };
        let keys: HashSet<&str> = fields.iter().map(|(key, _)| key.as_str()).collect();
        if keys.len() != fields.len() || keys.contains("__esModule") || may_name_the_prototype(&source) {
            continue;
        }
        let Some(asked) = asked_of(graph, &importers[id.index()], &keys) else { continue };
        let text = if asked.whole {
            if !asked.names.is_empty() || !asked.by_field.is_empty() || source.len() >= BIG {
                continue;
            }
            format!("export default {};\n", source.trim())
        } else {
            match text_of(fields, &asked.names) {
                Some(text) => text,
                None => continue,
            }
        };
        let Ok(parsed) = crate::parser::parse(&text, ParseOptions::new(true)) else { continue };
        let module = &mut graph.modules[id.index()];
        module.record = ModuleRecord::build(&parsed);
        module.parsed = Some(parsed.into());
        module.kind = ModuleKind::Esm;
        module.side_effects = false;
        module.source = Arc::new(text);
        module.memo = Memo::default();
        graph.json_names.files.push((id, source));
        for &(importer, import) in &asked.by_field {
            graph.modules[importer.index()].record.imports[import].name = ImportName::Namespace;
        }
        graph.json_names.imports.extend(asked.by_field);
    }
}

/// Makes the graph what it was before `apply`.
pub fn undo(graph: &mut Graph) {
    let Changed { files, imports } = std::mem::take(&mut graph.json_names);
    for (id, source) in files {
        let module = &mut graph.modules[id.index()];
        (module.kind, module.parsed, module.record) = (ModuleKind::Json, None, ModuleRecord::default());
        (module.source, module.memo, module.cut_off) = (source, Memo::default(), 0);
    }
    for (id, import) in imports {
        let module = &mut graph.modules[id.index()];
        module.record.imports[import].name = ImportName::Default;
        // What was worked out about the importer was worked out for the other import.
        module.memo = Memo::default();
    }
}

/// `None` when a module does something with the file that only its whole, writable value allows, or asks for a name it does not have.
fn asked_of(graph: &Graph, importers: &[(ModuleId, usize)], keys: &HashSet<&str>) -> Option<Asked> {
    let mut asked = Asked::default();
    let mut add = |name: &str| {
        if !asked.names.iter().any(|n| n == name) {
            asked.names.push(name.to_string());
        }
    };
    let has = |name: &str| name != "default" && keys.contains(name);
    let (mut whole, mut by_field) = (false, Vec::new());
    for &(importer, request) in importers {
        let module = &graph.modules[importer.index()];
        for export in &module.record.exports {
            if let ExportSource::Indirect { request: of, name } = &export.source {
                match name {
                    _ if *of != request => {}
                    ImportName::Default => whole = true,
                    ImportName::Named(name) if has(name) => add(name),
                    _ => return None,
                }
            }
        }
        for (index, import) in module.record.imports.iter().enumerate().filter(|(_, import)| import.request == request) {
            match &import.name {
                ImportName::Named(name) if has(name) => add(name),
                ImportName::Named(_) => return None,
                kind => match fields_read(module, import.local, &has) {
                    Some(names) => {
                        names.iter().for_each(|name| add(name));
                        if *kind == ImportName::Default {
                            by_field.push((importer, index));
                        }
                    }
                    None if *kind == ImportName::Default => whole = true,
                    None => return None,
                },
            }
        }
    }
    (asked.whole, asked.by_field) = (whole, by_field);
    Some(asked)
}

/// The fields a module reads of an import, when that is all it does with it: every mention is `name.field`, read as a value.
fn fields_read(module: &Module, local: SymbolId, has: &dyn Fn(&str) -> bool) -> Option<Vec<String>> {
    let tree = module.parsed.as_ref()?;
    if tree.evals || module.record.exports.iter().any(|e| e.source == ExportSource::Local(local)) {
        return None;
    }
    let (ast, semantic) = (&tree.ast, &tree.semantic);
    let mut names = Vec::new();
    let (mut mentions, mut reads) = (0usize, 0usize);
    let is_field = |id: NodeId| matches!(ast[id].kind, NodeKind::Member { object, .. } if semantic.symbol_of(object) == Some(local));
    for index in 1..=ast.node_count() {
        let id = ast.node_id(index);
        match ast[id].kind {
            NodeKind::Ident(_) if semantic.symbol_of(id) == Some(local) => mentions += 1,
            NodeKind::Member { prop, .. } if is_field(id) => {
                let NodeKind::PropName(name) = ast[prop].kind else { return None };
                if ast[id].has(flags::OPTIONAL) || !has(ast.atom(name)) {
                    return None;
                }
                names.push(ast.atom(name).to_string());
                reads += 1;
            }
            // Written, or removed.
            NodeKind::Assign { target, .. } | NodeKind::AssignPattern { target, .. } if is_field(target) => return None,
            NodeKind::Update { arg, .. } | NodeKind::Unary { op: UnaryOp::Delete, arg } | NodeKind::Rest(arg) if is_field(arg) => return None,
            NodeKind::ForIn { left, .. } | NodeKind::ForOf { left, .. } if is_field(left) => return None,
            NodeKind::PatternProp { value, .. } if is_field(value) => return None,
            NodeKind::ArrayPattern(list) if ast.list(list).iter().any(|&part| is_field(part)) => return None,
            _ => {}
        }
    }
    (mentions == reads).then_some(names)
}

/// The module that exports the values of some fields, in the order of the file.
fn text_of(fields: &[(String, Json)], names: &[String]) -> Option<String> {
    let mut text = String::new();
    let mut exports = Vec::new();
    for (at, (key, value)) in fields.iter().filter(|(key, _)| names.contains(key)).enumerate() {
        if !same_in_javascript(value) {
            return None;
        }
        let local = if key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') && key.starts_with(|c: char| c.is_ascii_alphabetic()) && !is_keyword(key) { key.clone() } else { format!("value{at}") };
        text.push_str(&format!("const {local} = {value};\n"));
        exports.push(if local == *key { local } else { format!("{local} as {}", Json::String(key.clone())) });
    }
    text.push_str(&format!("export {{ {} }};\n", exports.join(", ")));
    Some(text)
}

fn is_keyword(name: &str) -> bool {
    crate::parser::parse(&format!("let {name};"), ParseOptions::new(true)).is_err()
}

/// Whether a file may have a field `__proto__`, which in an object of JavaScript is not a field but its prototype.
pub fn may_name_the_prototype(source: &str) -> bool {
    source.contains("__proto__") || ["\\u005", "\\u006", "\\u007"].iter().any(|escaped| source.contains(escaped))
}

/// Whether a value is written with all it is: not a number that is out of range or `-0`, nor half of a pair of characters.
fn same_in_javascript(value: &Json) -> bool {
    match value {
        Json::Number(n) => n.is_finite() && !(*n == 0.0 && n.is_sign_negative()),
        Json::String(text) => !text.contains('\u{fffd}'),
        Json::Array(items) => items.iter().all(same_in_javascript),
        Json::Object(fields) => fields.iter().enumerate().all(|(at, (key, value))| !key.contains('\u{fffd}') && !fields[..at].iter().any(|(k, _)| k == key) && same_in_javascript(value)),
        _ => true,
    }
}
