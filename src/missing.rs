//! `require("x")` and `import("x")` of something that is nowhere. Pack warns, and the program finds out when it gets there. In the place of a tool
//! that does not go on (`RATHKIT_PLACE_OF`: esbuild, Bun, Parcel) it is an error, unless the program is ready for it: in the block of a `try`, or
//! with a `catch` on the promise. Then it is nothing to say anything about.
use crate::ast::{Ast, NodeId, NodeKind, Span};
use crate::graph::{Diagnostic, Edge, Module, Severity};
use crate::module::RequestKind;

pub fn settle(modules: &[Module], diagnostics: &mut Vec<Diagnostic>) {
    if std::env::var_os("RATHKIT_PLACE_OF").is_none() || !diagnostics.iter().any(|d| d.severity == Severity::Warning) {
        return;
    }
    diagnostics.retain_mut(|found| {
        let (Severity::Warning, Some(file), Some(pos)) = (found.severity, &found.file, found.pos) else { return true };
        let asked = modules.iter().filter(|m| &m.path == file).find_map(|m| {
            let at = m.record.requests.iter().zip(&m.edges).position(|(r, edge)| r.span.start == pos && matches!(edge, Edge::Unresolved))?;
            Some((&m.record.requests[at], &m.parsed.as_ref()?.ast))
        });
        let Some((request, ast)) = asked else { return true };
        match request.kind {
            RequestKind::Require | RequestKind::Dynamic => {}
            RequestKind::Resolve => return false,
            _ => return true,
        }
        match unguarded(ast, &request.specifier, request.kind) {
            Some(span) => {
                found.severity = Severity::Error;
                found.pos = Some(span.start);
                true
            }
            None => false,
        }
    });
}

/// The first place that asks for it where nothing catches the error.
fn unguarded(ast: &Ast, specifier: &str, kind: RequestKind) -> Option<Span> {
    let (mut blocks, mut functions, mut caught, mut awaited, mut calls) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let is_it = |node: NodeId| matches!(ast[node].kind, NodeKind::Str(s) if ast.atom(s) == specifier);
    for id in (1..=ast.node_count()).map(|i| ast.node_id(i)) {
        match ast[id].kind {
            NodeKind::Try { block, handler: Some(_), .. } => blocks.push(ast[block].span),
            NodeKind::Function { .. } => functions.push(ast[id].span),
            NodeKind::Await(promise) => awaited.push(promise),
            NodeKind::ImportCall { source, .. } if kind == RequestKind::Dynamic && is_it(source) => calls.push(id),
            NodeKind::Call { callee, args } => match ast[callee].kind {
                NodeKind::Ident(name) if kind == RequestKind::Require && ast.atom(name) == "require" => {
                    if let [only] = ast.list(args) {
                        if is_it(*only) {
                            calls.push(id);
                        }
                    }
                }
                NodeKind::Member { object, prop } => {
                    let NodeKind::PropName(name) = ast[prop].kind else { continue };
                    if ast.atom(name) == "catch" || ast.atom(name) == "then" && ast.list(args).len() > 1 {
                        caught.push(object);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
    let inside = |outer: &Span, inner: Span| outer.start <= inner.start && inner.end <= outer.end;
    calls.sort_by_key(|&id| ast[id].span.start);
    calls.into_iter().find(|id| {
        let span = ast[*id].span;
        if kind == RequestKind::Dynamic && (caught.contains(id) || !awaited.contains(id)) {
            return !caught.contains(id);
        }
        // (A function in a `try` runs when it is called, which may be later.)
        let own = functions.iter().filter(|f| inside(f, span)).map(|f| f.start).max().unwrap_or(0);
        !blocks.iter().any(|block| inside(block, span) && block.start >= own)
    }).map(|id| ast[id].span)
}
