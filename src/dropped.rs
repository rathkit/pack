//! `--drop:console`, `--drop:debugger`, `--drop:NAME` and `--drop-labels`: what a program is not to do in the build it is for.
//!
//! It is taken out of the text right after a file was read, before anything is worked out from it, so that what only a dropped call used is left out of
//! the bundle too. The text keeps its length and its lines: every position is still the one in the file, and a source map shows the file as it is.

use crate::ast::{Ast, NodeId, NodeKind};
use crate::parser::Parsed;

/// What is dropped.
#[derive(Clone, Debug, Default, Hash, PartialEq)]
pub struct Dropped {
    /// Calls of the methods of the global `console`.
    pub console: bool,
    pub debugger: bool,
    /// Calls of these globals, or of what is on them: `assert`, `log.debug`.
    pub calls: Vec<String>,
    /// Statements with one of these labels.
    pub labels: Vec<String>,
    /// The features that are on, where `feature('NAME')` of `bun:bundle` is decided by the build.
    pub features: Option<Vec<String>>,
}

impl Dropped {
    pub fn is_empty(&self) -> bool {
        *self == Dropped::default()
    }

    /// Whether a text may hold any of it: most files do not, and are not looked through.
    fn may_be_in(&self, text: &str) -> bool {
        self.console && text.contains("console")
            || self.debugger && text.contains("debugger")
            || self.calls.iter().any(|name| text.contains(name.rsplit('.').next().unwrap_or(name)))
            || self.labels.iter().any(|label| text.contains(label.as_str()))
            || self.features.is_some() && text.contains("bun:bundle")
    }

    /// The text without what is dropped, or `None` if nothing is.
    pub fn from(&self, text: &str, parsed: &Parsed) -> Option<String> {
        if self.is_empty() || !self.may_be_in(text) {
            return None;
        }
        let mut edits = Vec::new();
        let mut open = vec![parsed.ast.root];
        while let Some(node) = open.pop() {
            match self.edit(text, parsed, node) {
                Some(with) => edits.push((parsed.ast[node].span.start as usize, parsed.ast[node].span.end as usize, with)),
                None => parsed.ast.for_each_child(node, |child| open.push(child)),
            }
        }
        if edits.is_empty() {
            return None;
        }
        let mut bytes = text.as_bytes().to_vec();
        for (start, end, with) in edits {
            // (Spaces for everything but the line breaks, each character a space for each of its bytes: U+2028 is a line too, and then a space does.)
            bytes[start..end].iter_mut().filter(|b| !matches!(b, b'\n' | b'\r')).for_each(|b| *b = b' ');
            bytes[start..start + with.len()].copy_from_slice(with.as_bytes());
        }
        Some(String::from_utf8(bytes).expect("whole nodes were replaced"))
    }

    /// What is written in the place of a node that is dropped.
    fn edit(&self, text: &str, parsed: &Parsed, node: NodeId) -> Option<&'static str> {
        let ast = &parsed.ast;
        // (A word of its own on the first line of the node, which has room for it.)
        let fits = |with: &'static str| {
            let span = ast[node].span;
            text.as_bytes()[span.start as usize..span.end as usize].iter().take(with.len()).filter(|b| !matches!(b, b'\n' | b'\r')).count() == with.len()
        };
        if let (NodeKind::Call { callee, args }, Some(on)) = (ast[node].kind, &self.features) {
            let given = match ast.list(args) {
                [one] => match ast[*one].kind {
                    NodeKind::Str(name) => Some(ast.atom(name)),
                    _ => None,
                },
                _ => None,
            };
            if let Some(name) = given.filter(|_| is_feature(parsed, callee)) {
                return Some(if on.iter().any(|one| one == name) { "true" } else { "false" }).filter(|with| fits(with));
            }
        }
        match ast[node].kind {
            NodeKind::Debugger if self.debugger => Some(";"),
            NodeKind::Labeled { label, .. } if self.labels.iter().any(|one| one == ast.atom(label)) => Some(";"),
            // `if (a) console.log(1); else b()`: the whole statement, with its semicolon if it has one.
            NodeKind::ExprStmt(value) if self.is_call(parsed, value) => Some(";"),
            // `undefined` rather than `void 0`, which would need brackets before a `.`. Brackets at the start of a line would go on with the line above.
            NodeKind::Call { .. } | NodeKind::Chain(_) if self.is_call(parsed, node) => ["undefined", "0[0]"].into_iter().find(|with| fits(with)),
            // `console.log.bind(console)`: a function that does nothing.
            NodeKind::Call { callee, .. } if self.console => match ast[callee].kind {
                NodeKind::Member { object, prop } if matches!(ast[prop].kind, NodeKind::PropName(name) if ast.atom(name) == "bind") && self.is_console(parsed, object) && fits("(()=>{})") => Some("(()=>{})"),
                _ => None,
            },
            _ => None,
        }
    }

    /// A call that is dropped, or an optional chain that is one (`console?.log()`).
    fn is_call(&self, parsed: &Parsed, node: NodeId) -> bool {
        let ast = &parsed.ast;
        match ast[node].kind {
            NodeKind::Chain(inner) => self.is_call(parsed, inner),
            NodeKind::Call { callee, .. } => {
                let run = match ast[callee].kind {
                    // `console.log.call(console, 1)`
                    NodeKind::Member { object, prop } if matches!(ast[prop].kind, NodeKind::PropName(name) if matches!(ast.atom(name), "call" | "apply")) => object,
                    _ => callee,
                };
                self.console && (self.is_console(parsed, callee) || self.is_console(parsed, run)) || !self.calls.is_empty() && path(ast, parsed, callee).is_some_and(|path| self.calls.iter().any(|name| path.strip_prefix(name.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))))
            }
            _ => false,
        }
    }

    /// `console.log`, of the global `console`.
    fn is_console(&self, parsed: &Parsed, node: NodeId) -> bool {
        let object = match parsed.ast[node].kind {
            NodeKind::Member { object, .. } => object,
            _ => return false,
        };
        matches!(parsed.ast[object].kind, NodeKind::Ident(name) if parsed.ast.atom(name) == "console") && parsed.semantic.symbol_of(object).is_none()
    }
}

/// Whether a name is that of `import { feature } from 'bun:bundle'`.
fn is_feature(parsed: &Parsed, callee: NodeId) -> bool {
    let ast = &parsed.ast;
    let Some(symbol) = parsed.semantic.symbol_of(callee) else { return false };
    let mut found = false;
    ast.for_each_child(ast.root, |statement| {
        if let NodeKind::Import(import) = ast[statement].kind {
            let data = ast.import(import);
            found |= ast.atom(data.source) == "bun:bundle" && ast.list(data.specifiers).iter().any(|&one| matches!(ast[one].kind, NodeKind::ImportSpecifier { local, .. } if parsed.semantic.symbol_of(local) == Some(symbol)));
        }
    });
    found
}

/// `a.b.c` as it is written, when `a` is a global.
fn path(ast: &Ast, parsed: &Parsed, node: NodeId) -> Option<String> {
    match ast[node].kind {
        NodeKind::Ident(name) if parsed.semantic.symbol_of(node).is_none() => Some(ast.atom(name).to_string()),
        NodeKind::Member { object, prop } => match ast[prop].kind {
            NodeKind::PropName(name) => Some(format!("{}.{}", path(ast, parsed, object)?, ast.atom(name))),
            _ => None,
        },
        _ => None,
    }
}
