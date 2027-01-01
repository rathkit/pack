//! One TypeScript or JSX module as JavaScript, for plugins that expect it: Vite compiles a module before the plugins without
//! `enforce: 'pre'` see it, and some of them parse what they get. Everything that is JavaScript already stays as it is written, comments too.
//! The bundler itself works on the source and does without this (see `graph`): a module no plugin changes is read as it was written.

use crate::ast::{Ast, NodeId, NodeKind};
use crate::bundle::{is_identifier_name, json_string, number_text};
use crate::enums::EnumValue;
use crate::fxhash::FastSet;
use crate::module::JsxOptions;
use crate::parser::{ParseOptions, Parsed};
use crate::sourcemap::{Builder, Origin, Positions};

enum Piece {
    Text(String),
    /// The source between two offsets, with the edits inside it.
    Range(u32, u32),
}

struct Edit {
    start: u32,
    end: u32,
    pieces: Vec<Piece>,
}

/// The code and its source map. `None` when the text does not parse, or has what only the bundler writes: decorators, a namespace with
/// values, an enum with a member that is not a constant, and with `assign_fields` a class that sets fields and parameter properties.
pub fn transpile(source: &str, path: &str, options: ParseOptions, jsx: &JsxOptions, assign_fields: bool) -> Option<(String, String)> {
    let parsed = crate::parser::parse(source, options).ok()?;
    // (Fields that are assigned are set after the parameter properties, which are in the constructor already in what this writes.)
    if assign_fields && options.ts && crate::compress::walk(&parsed.ast).order.iter().any(|&node| sets_both(&parsed.ast, node)) {
        return None;
    }
    let own = if parsed.ast.uses_jsx { jsx.of_file(source) } else { None };
    let jsx = own.as_ref().unwrap_or(jsx);
    let mut work = Work { source, path, parsed: &parsed, ast: &parsed.ast, jsx, ts: options.ts, edits: Vec::new(), runtime: Vec::new(), lines: Positions::new(source) };
    work.collect()?;
    Some(work.write())
}

/// A class whose constructor has parameter properties and that gives a field a value.
fn sets_both(ast: &Ast, class: NodeId) -> bool {
    let NodeKind::Class { members, .. } = ast[class].kind else { return false };
    let members = ast.list(members);
    members.iter().any(|&m| matches!(ast[m].kind, NodeKind::ClassField { value: Some(_), .. }) && !ast[m].has(crate::ast::flags::STATIC))
        && members.iter().any(|&m| matches!(ast[m].kind, NodeKind::ClassMethod { value, kind: crate::ast::MethodKind::Constructor, .. } if !ast.param_props_of(value).is_empty()))
}

struct Work<'a> {
    source: &'a str,
    path: &'a str,
    parsed: &'a Parsed,
    ast: &'a Ast,
    jsx: &'a JsxOptions,
    ts: bool,
    edits: Vec<Edit>,
    /// The names of the JSX runtime in use, and what they are called here.
    runtime: Vec<(&'static str, String)>,
    lines: Positions<'a>,
}

fn text(s: impl Into<String>) -> Piece {
    Piece::Text(s.into())
}

impl Work<'_> {
    fn push(&mut self, node: NodeId, pieces: Vec<Piece>) {
        let span = self.ast[node].span;
        self.edits.push(Edit { start: span.start, end: span.end, pieces });
    }

    fn range(&self, node: NodeId) -> Piece {
        let span = self.ast[node].span;
        Piece::Range(span.start, span.end)
    }

    fn collect(&mut self) -> Option<()> {
        let ast = self.ast;
        let NodeKind::Program(body) = ast[ast.root].kind else { return None };
        // Two declarations that merge (an enum in two parts) would each export the name.
        let mut declared = FastSet::default();
        for &statement in ast.list(body) {
            let decl = match ast[statement].kind {
                NodeKind::ExportNamed(export) => ast.export(export).decl.unwrap_or(statement),
                _ => statement,
            };
            match ast[decl].kind {
                NodeKind::TsEnum { name, .. } if !declared.insert(self.parsed.semantic.symbol_of(name)) => return None,
                NodeKind::TsNamespace { .. } if ast.ts_namespace_has_values(decl) => return None,
                NodeKind::TsNamespace { .. } => self.push(statement, Vec::new()),
                NodeKind::Import(import) if self.ts => self.import(statement, import),
                _ => {}
            }
        }
        for node in crate::compress::walk(ast).order {
            if !ast.decorators_of(node).is_empty() {
                return None;
            }
            match ast[node].kind {
                NodeKind::JsxElement(_) | NodeKind::JsxFragment { .. } => self.element(node),
                NodeKind::TsEnum { .. } => self.enumeration(node)?,
                NodeKind::Function { .. } => self.parameter_properties(node),
                _ => {}
            }
        }
        let bytes = self.source.as_bytes();
        for span in ast.erased_within(0, bytes.len() as u32) {
            // A statement of types ended the one before it; its `;` does so now.
            let what = &self.source[span.start as usize..span.end as usize];
            let before = bytes[..span.start as usize].iter().rev().find(|b| !b.is_ascii_whitespace());
            let statement = ["interface", "type", "declare", "import", "export", "namespace"].iter().any(|word| what.strip_prefix(word).is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_whitespace() || c == '{')));
            let pieces = if statement && before.is_some_and(|b| !matches!(b, b'{' | b',' | b';' | b'}')) { vec![text(";")] } else { Vec::new() };
            self.edits.push(Edit { start: span.start, end: span.end, pieces });
        }
        for (span, new) in ast.rewrites_within(0, bytes.len() as u32) {
            self.edits.push(Edit { start: span.start, end: span.end, pieces: vec![text(*new)] });
        }
        self.edits.sort_by_key(|e| (e.start, std::cmp::Reverse(e.end)));
        Some(())
    }

    /// An import whose names are only used as types goes, and so does each such name of another.
    fn import(&mut self, statement: NodeId, import: crate::ast::ImportId) {
        let ast = self.ast;
        let data = *ast.import(import);
        let semantic = &self.parsed.semantic;
        let used = |local: NodeId| {
            semantic.symbol_of(local).is_some_and(|symbol| {
                let s = semantic.symbol(symbol);
                let factory = ast.uses_jsx && !self.jsx.automatic && [&self.jsx.factory, &self.jsx.fragment].iter().any(|path| path.split('.').next() == Some(ast.atom(s.name)));
                s.reads + s.writes > 0 || s.flags & crate::semantic::symbol_flags::EXPORTED != 0 || factory
            })
        };
        let all = ast.list(data.specifiers);
        let kept: Vec<NodeId> = all.iter().copied().filter(|&s| matches!(ast[s].kind, NodeKind::ImportDefault(l) | NodeKind::ImportNamespace(l) | NodeKind::ImportSpecifier { local: l, .. } if used(l))).collect();
        if kept.len() == all.len() {
            return;
        }
        if kept.is_empty() {
            return self.push(statement, vec![text(";")]);
        }
        // (With attributes it stays whole: a name too many does no harm to one that has a file.)
        if !ast.list(data.attrs).is_empty() {
            return;
        }
        let (named, whole): (Vec<NodeId>, Vec<NodeId>) = kept.into_iter().partition(|&s| matches!(ast[s].kind, NodeKind::ImportSpecifier { .. }));
        let mut pieces = vec![text("import ")];
        for (i, &s) in whole.iter().enumerate() {
            pieces.push(text(if i > 0 { ", " } else { "" }));
            pieces.push(self.range(s));
        }
        if !named.is_empty() {
            pieces.push(text(if whole.is_empty() { "{ " } else { ", { " }));
            for (i, &s) in named.iter().enumerate() {
                pieces.push(text(if i > 0 { ", " } else { "" }));
                pieces.push(self.range(s));
            }
            pieces.push(text(" }"));
        }
        pieces.push(text(format!(" from {};", json_string(ast.atom(data.source)))));
        self.push(statement, pieces);
    }

    /// `constructor(private x)` sets `this.x = x` first, after `super(...)` if there is one.
    fn parameter_properties(&mut self, function: NodeId) {
        let ast = self.ast;
        let props = ast.param_props_of(function);
        let NodeKind::Function { body, .. } = ast[function].kind else { return };
        let NodeKind::Block(statements) = ast[body].kind else { return };
        if props.is_empty() {
            return;
        }
        let calls_super = |s: NodeId| matches!(ast[s].kind, NodeKind::ExprStmt(e) if matches!(ast[e].kind, NodeKind::Call { callee, .. } if matches!(ast[callee].kind, NodeKind::Super)));
        let at = ast.list(statements).iter().find(|&&s| calls_super(s)).map_or(ast[body].span.start + 1, |&s| ast[s].span.end);
        let sets: String = props.iter().filter_map(|&p| if let NodeKind::BindingIdent(a) = ast[p].kind { Some(format!(" this.{0} = {0};", ast.atom(a))) } else { None }).collect();
        self.edits.push(Edit { start: at, end: at, pieces: vec![text(format!(";{sets}"))] });
    }

    /// `enum E { A }` as `var E = ((E) => { E[E["A"] = 0] = "A"; return E; })({});`
    fn enumeration(&mut self, node: NodeId) -> Option<()> {
        let ast = self.ast;
        let NodeKind::TsEnum { name, members } = ast[node].kind else { return None };
        let NodeKind::BindingIdent(name) = ast[name].kind else { return None };
        let name = ast.atom(name);
        let mut out = format!("var {name} = /* @__PURE__ */ (({name}) => {{");
        let mut values = Default::default();
        let mut next = Some(0.0);
        for &member in ast.list(members) {
            let NodeKind::TsEnumMember { name: key, init } = ast[member].kind else { return None };
            let (NodeKind::BindingIdent(atom) | NodeKind::Str(atom)) = ast[key].kind else { return None };
            let value = match init {
                Some(init) => crate::enums::eval(ast, &self.parsed.semantic, init, node, &values)?,
                None => EnumValue::Num(next?),
            };
            let key = json_string(ast.atom(atom));
            next = None;
            match &value {
                EnumValue::Num(n) => {
                    next = Some(n + 1.0);
                    out.push_str(&format!(" {name}[{name}[{key}] = {}] = {key};", number_text(*n)));
                }
                EnumValue::Str(s) => out.push_str(&format!(" {name}[{key}] = {};", json_string(s))),
            }
            values.insert(atom, value);
        }
        out.push_str(&format!(" return {name}; }})({{}});"));
        self.push(node, vec![text(out)]);
        Some(())
    }

    /// What `name` of the automatic runtime is called in this module.
    fn runtime(&mut self, name: &'static str) -> Piece {
        if let Some((_, local)) = self.runtime.iter().find(|(n, _)| *n == name) {
            return text(local.clone());
        }
        let base = format!("_{name}");
        let local = std::iter::once(base.clone()).chain((2..).map(|i| format!("{base}{i}"))).find(|n| self.ast.find_atom(n).is_none()).expect("one is free");
        self.runtime.push((name, local.clone()));
        text(local)
    }

    fn value(&self, value: Option<NodeId>) -> Piece {
        match value {
            None => text("true"),
            Some(v) => match self.ast[v].kind {
                NodeKind::Str(a) => text(json_string(self.ast.atom(a))),
                _ => self.range(v),
            },
        }
    }

    fn attributes(&self, attrs: &[NodeId]) -> Vec<Vec<Piece>> {
        let ast = self.ast;
        attrs
            .iter()
            .filter_map(|&a| match ast[a].kind {
                NodeKind::JsxAttr { name, value } => {
                    let name = ast.atom(name);
                    let name = if is_identifier_name(name) { name.to_string() } else { json_string(name) };
                    Some(vec![text(format!("{name}: ")), self.value(value)])
                }
                NodeKind::JsxSpreadAttr(inner) => Some(vec![text("..."), self.range(inner)]),
                _ => None,
            })
            .collect()
    }

    fn child(&self, child: NodeId) -> Vec<Piece> {
        match self.ast[child].kind {
            NodeKind::JsxText(a) => vec![text(json_string(self.ast.atom(a)))],
            NodeKind::Spread(inner) => vec![text("..."), self.range(inner)],
            _ => vec![self.range(child)],
        }
    }

    fn element(&mut self, node: NodeId) {
        let ast = self.ast;
        let (tag, attrs, children) = match ast[node].kind {
            NodeKind::JsxElement(data) => {
                let data = *ast.jsx(data);
                (Some(data.tag), ast.list(data.attrs), ast.list(data.children))
            }
            NodeKind::JsxFragment { children } => (None, &[][..], ast.list(children)),
            _ => return,
        };
        let automatic = self.jsx.automatic;
        let tag = match tag {
            Some(t) => self.value(Some(t)),
            None if automatic => self.runtime("Fragment"),
            None => text(self.jsx.fragment.clone()),
        };
        fn join(pieces: &mut Vec<Piece>, items: Vec<Vec<Piece>>) {
            for (i, item) in items.into_iter().enumerate() {
                if i > 0 {
                    pieces.push(text(", "));
                }
                pieces.extend(item);
            }
        }
        let mut children: Vec<Vec<Piece>> = children.iter().map(|&c| self.child(c)).collect();
        let mut pieces;
        if automatic {
            // `key` is passed on its own, unless a spread before it may have one.
            let spread = attrs.iter().position(|&a| matches!(ast[a].kind, NodeKind::JsxSpreadAttr(_))).unwrap_or(attrs.len());
            let is_key = |i: usize| i < spread && matches!(ast[attrs[i]].kind, NodeKind::JsxAttr { name, value: Some(_) } if ast.atom(name) == "key");
            let key = (0..attrs.len()).rev().find(|&i| is_key(i)).map(|i| match ast[attrs[i]].kind {
                NodeKind::JsxAttr { value, .. } => self.value(value),
                _ => unreachable!(),
            });
            let rest: Vec<NodeId> = (0..attrs.len()).filter(|&i| !is_key(i)).map(|i| attrs[i]).collect();
            let mut props = self.attributes(&rest);
            let many = children.len() > 1 || children.first().is_some_and(|c| matches!(&c[0], Piece::Text(t) if t == "..."));
            if many {
                let mut list = vec![text("children: [")];
                join(&mut list, children);
                list.push(text("]"));
                props.push(list);
            } else if let Some(only) = children.pop() {
                props.push(std::iter::once(text("children: ")).chain(only).collect());
            }
            pieces = vec![self.runtime(if self.jsx.dev { "jsxDEV" } else if many { "jsxs" } else { "jsx" }), text("("), tag, text(", { ")];
            join(&mut pieces, props);
            pieces.push(text(" }"));
            if self.jsx.dev {
                let (line, column) = self.lines.at(ast[node].span.start);
                pieces.push(text(", "));
                pieces.push(key.unwrap_or_else(|| text("void 0")));
                pieces.push(text(format!(", {many}, {{ fileName: {}, lineNumber: {}, columnNumber: {} }}, this", json_string(self.path), line + 1, column + 1)));
            } else if let Some(key) = key {
                pieces.push(text(", "));
                pieces.push(key);
            }
        } else {
            pieces = vec![text(self.jsx.factory.clone()), text("("), tag];
            if attrs.is_empty() {
                pieces.push(text(", null"));
            } else {
                pieces.push(text(", { "));
                join(&mut pieces, self.attributes(attrs));
                pieces.push(text(" }"));
            }
            for child in children {
                pieces.push(text(", "));
                pieces.extend(child);
            }
        }
        pieces.push(text(")"));
        self.push(node, pieces);
    }

    fn write(mut self) -> (String, String) {
        let ast = self.ast;
        let mut out = Out { text: String::with_capacity(self.source.len() * 5 / 4), marks: Vec::new() };
        let mut at = 0;
        if !self.runtime.is_empty() {
            // The import of the runtime goes after what must be first: `#!` and directives.
            if self.source.starts_with("#!") {
                at = self.source.find('\n').map_or(self.source.len(), |i| i + 1) as u32;
            }
            if let NodeKind::Program(body) = ast[ast.root].kind {
                for &s in ast.list(body).iter().take_while(|&&s| matches!(ast[s].kind, NodeKind::ExprStmt(e) if matches!(ast[e].kind, NodeKind::Str(_)))) {
                    at = ast[s].span.end;
                }
            }
            self.render(0, at, 0, &mut out);
            let names: Vec<String> = self.runtime.iter().map(|(name, local)| format!("{name} as {local}")).collect();
            let module = format!("{}/{}", self.jsx.import_source, if self.jsx.dev { "jsx-dev-runtime" } else { "jsx-runtime" });
            out.text.push_str(&format!("{}import {{ {} }} from {}; ", if at > 0 && !out.text.ends_with('\n') { "; " } else { "" }, names.join(", "), json_string(&module)));
        }
        self.render(at, self.source.len() as u32, 0, &mut out);
        let mut map = Builder::default();
        let source = map.add_source(self.path.to_string(), Some(self.source.into()));
        let mut places = Positions::new(&out.text);
        let mut last = u32::MAX;
        for (to, from) in out.marks {
            if to == last {
                continue;
            }
            last = to;
            let ((line, column), (from_line, from_column)) = (places.at(to), self.lines.at(from));
            map.add(line, column, Some(Origin { source, line: from_line, column: from_column, name: None }));
        }
        let map = map.finish("");
        (out.text, map)
    }

    /// The source from `from` to `to` with the edits from the `first` one on.
    fn render(&self, from: u32, to: u32, first: usize, out: &mut Out) {
        let mut at = from;
        let start = first.max(self.edits.partition_point(|e| e.start < from));
        for (i, edit) in self.edits.iter().enumerate().skip(start) {
            if edit.start >= to && to < self.source.len() as u32 {
                break;
            }
            if edit.start < at || edit.end > to {
                continue; // inside one that was written
            }
            out.copy(self.source, at, edit.start);
            if let Some(Piece::Text(t)) = edit.pieces.first() {
                out.keep_apart(t);
            }
            for piece in &edit.pieces {
                match piece {
                    Piece::Text(t) => {
                        out.marks.push((out.text.len() as u32, edit.start));
                        out.text.push_str(t);
                    }
                    Piece::Range(a, b) => self.render(*a, *b, i + 1, out),
                }
            }
            at = edit.end;
        }
        out.copy(self.source, at, to);
    }
}

struct Out {
    text: String,
    /// Offsets in the text and the source that belong together.
    marks: Vec<(u32, u32)>,
}

impl Out {
    /// A space, where the last word so far and the first of `next` would be one (`return<T>x`).
    fn keep_apart(&mut self, next: &str) {
        if next.chars().next().is_some_and(crate::bundle::in_word) && self.text.chars().next_back().is_some_and(crate::bundle::in_word) {
            self.text.push(' ');
        }
    }

    /// Source text as it is, with a mark at each word.
    fn copy(&mut self, source: &str, from: u32, to: u32) {
        let piece = &source[from as usize..to as usize];
        self.keep_apart(piece);
        let base = self.text.len() as u32;
        let mut inside = false;
        for (i, b) in piece.bytes().enumerate() {
            let word = b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | 0x80..);
            if i == 0 && !b.is_ascii_whitespace() || word && !inside {
                self.marks.push((base + i as u32, from + i as u32));
            }
            inside = word;
        }
        self.text.push_str(piece);
    }
}

/// The compiled form of module `id` for plugins, or `None` when it is JavaScript already.
pub fn for_plugins(source: &str, id: &str, jsx: &JsxOptions, assign_fields: bool) -> Option<(String, String)> {
    let file = id.split('?').next().unwrap_or(id);
    let language = |name: &str| match name.rsplit('.').next()? {
        "ts" | "mts" => Some(ParseOptions::new(true).typescript()),
        "tsx" => Some(ParseOptions::new(true).typescript().with_jsx()),
        "jsx" => Some(ParseOptions::new(true).with_jsx()),
        _ => None,
    };
    // (A block of a component is a module of its own: `Page.vue?vue&type=script&lang.ts`.)
    let options = language(file).or_else(|| language(id))?;
    transpile(source, file, options, jsx, assign_fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_js(source: &str) -> String {
        for_plugins(source, "/a/b.tsx?x", &JsxOptions::default(), false).expect("compiles").0
    }

    #[test]
    fn types_go_and_the_rest_stays() {
        assert_eq!(to_js("// one\nconst a: number = b! as any; /* two */ export function f<T>(x?: T): T { return x }"), "// one\nconst a = b; /* two */ export function f(x) { return x }");
        assert_eq!(to_js("const a = b\ninterface P {}\n(c)()"), "const a = b\n;\n(c)()");
        assert_eq!(to_js("class A { constructor(private x: number) { go() } }"), "class A { constructor( x) {; this.x = x; go() } }");
        assert_eq!(to_js("export enum E { A, B = 'b', C = 3, D }"), r#"export var E = /* @__PURE__ */ ((E) => { E[E["A"] = 0] = "A"; E["B"] = "b"; E[E["C"] = 3] = "C"; E[E["D"] = 4] = "D"; return E; })({});"#);
    }

    #[test]
    fn imports_only_used_as_types_go() {
        assert_eq!(to_js("import { A } from './a'; import B, { type C, D, e as f } from './b'; import './c'; let x: A = f(B), y: D;"), "; import B, { e as f } from \"./b\"; import './c'; let x = f(B), y;");
        assert_eq!(to_js("import { a, b } from './a' with { type: 'json' }; a;"), "import { a, b } from './a' with { type: 'json' }; a;");
    }

    #[test]
    fn elements_are_calls() {
        assert_eq!(to_js("const a = <p key=\"k\" id='i' {...r}>x{b}</p>;"), r#"import { jsxs as _jsxs } from "react/jsx-runtime"; const a = _jsxs("p", { id: "i", ...r, children: ["x", b] }, "k");"#);
        assert_eq!(to_js("'use client'\nconst _jsx = <><A.B c={<i/>} d-e/></>"), "'use client'; import { Fragment as _Fragment, jsx as _jsx2 } from \"react/jsx-runtime\"; \nconst _jsx = _jsx2(_Fragment, { children: _jsx2(A.B, { c: _jsx2(\"i\", {  }), \"d-e\": true }) })");
        let classic = JsxOptions { automatic: false, ..JsxOptions::default() };
        assert_eq!(for_plugins("import React from 'react'; <p a>x</p>", "a.tsx", &classic, false).unwrap().0, "import React from 'react'; React.createElement(\"p\", { a: true }, \"x\")");
    }

    #[test]
    fn what_only_the_bundler_writes_is_left() {
        for source in ["@a class B {}", "namespace N { export const a = 1 }", "enum E { A = f() }", "enum E { A } enum E { B = 1 }", "let let"] {
            assert!(for_plugins(source, "a.ts", &JsxOptions::default(), false).is_none(), "{source}");
        }
        assert!(for_plugins("a", "a.js", &JsxOptions::default(), false).is_none());
        // (Two words stay two.)
        assert_eq!(for_plugins("const f=(x)=>{return<any>x}", "a.ts", &JsxOptions::default(), false).unwrap().0, "const f=(x)=>{return x}");
    }

    #[test]
    fn the_map_leads_to_the_source() {
        let (code, map) = for_plugins("type A = 1;\nconst one: A = two;", "/a.ts", &JsxOptions::default(), false).unwrap();
        assert_eq!(code, "\nconst one = two;");
        // Line 2: `const` and `one` where they were, `two` 3 columns further on in the source.
        assert!(map.contains("\"sources\":[\"/a.ts\"]") && map.contains(";AACA,MAAM,MAAS\""), "{map}");
    }
}
