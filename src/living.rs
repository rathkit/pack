//! What is written of an `if`, a `?:`, a `&&`, `||` or `??` with a condition that is known, when the output is not minified: only the part that
//! runs. (`--minify` leaves the rest out itself.)
//!
//! The answer is a list of cuts around the part that stays, so that everything else that is done to that part still applies. Where a cut could
//! change what the code around it means, there is none, and the caller empties the part that never runs as it is.

use crate::ast::{Ast, BinOp, NodeId, NodeKind, UnaryOp, flags};
use crate::define::{Const, Defines};
use crate::fxhash::FastMap;
use crate::semantic::Semantic;

/// A stretch of the source and what stands in its place.
pub(crate) type Cut = (u32, u32, String);

pub(crate) struct Living {
    pub cuts: Vec<Cut>,
    /// The part that runs: the only one to look into.
    pub stays: Option<NodeId>,
}

#[derive(Default)]
pub(crate) struct Folder {
    /// What stands where a node around it was.
    stands_for: FastMap<NodeId, NodeId>,
}

struct Look<'a> {
    source: &'a str,
    ast: &'a Ast,
}

impl Look<'_> {
    fn text(&self, n: NodeId) -> &str {
        let span = self.ast[n].span;
        &self.source[span.start as usize..span.end as usize]
    }

    /// Whether the statement ends where it is seen to, so that no line after it is read as more of it.
    fn closed(&self, s: NodeId) -> bool {
        match self.ast[s].kind {
            NodeKind::Block(_) | NodeKind::Try { .. } | NodeKind::Switch { .. } | NodeKind::Empty => true,
            NodeKind::Function { .. } | NodeKind::Class { .. } => true,
            NodeKind::If { cons, alt, .. } => self.closed(alt.unwrap_or(cons)),
            NodeKind::For { body, .. } | NodeKind::ForIn { body, .. } | NodeKind::ForOf { body, .. } | NodeKind::While { body, .. } | NodeKind::Labeled { body, .. } => self.closed(body),
            _ => self.text(s).ends_with(';'),
        }
    }

    /// Whether the text begins with a name or a keyword, which no line before it takes for more of itself.
    fn begins_with_word(&self, n: NodeId) -> bool {
        self.text(n).starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '_' | '$'))
    }

    /// Whether the text means something else where a statement or the body of an arrow starts.
    fn begins_badly(&self, n: NodeId) -> bool {
        let text = self.text(n);
        text.starts_with('{') || ["function", "class", "async", "let"].iter().any(|w| text.starts_with(w))
    }

    fn list_of(&self, n: NodeId) -> Option<&[NodeId]> {
        match self.ast[n].kind {
            NodeKind::Program(list) | NodeKind::Block(list) | NodeKind::StaticBlock(list) | NodeKind::Case { body: list, .. } => Some(self.ast.list(list)),
            _ => None,
        }
    }

    fn does_nothing(&self, s: NodeId) -> bool {
        match self.ast[s].kind {
            NodeKind::Empty => true,
            NodeKind::Block(list) => self.ast.list(list).iter().all(|&s| self.does_nothing(s)),
            _ => false,
        }
    }
}

impl Folder {
    /// The node right around `n`, found from the top by where `n` stands. (Asked a few hundred times in a build at most: a table of all parents
    /// takes longer to make.)
    fn parent(&self, ast: &Ast, n: NodeId) -> Option<NodeId> {
        let span = ast[n].span;
        let holds = |c: NodeId| ast[c].span.start <= span.start && span.end <= ast[c].span.end;
        let mut at = ast.root;
        loop {
            let mut next = None;
            if let NodeKind::Program(list) | NodeKind::Block(list) | NodeKind::Case { test: None, body: list } = ast[at].kind {
                let list = ast.list(list);
                let i = list.partition_point(|&s| ast[s].span.end < span.end);
                next = list.get(i).copied().filter(|&c| holds(c));
            } else {
                ast.for_each_child(at, |c| {
                    if holds(c) {
                        next = Some(c);
                    }
                });
            }
            match next? {
                c if c == n => return Some(at),
                c => at = c,
            }
        }
    }

    pub fn fold(&mut self, source: &str, ast: &Ast, sem: &Semantic, defines: &Defines, node: NodeId) -> Option<Living> {
        // A value of its own (not only "truthy"): finding it out does nothing else, so the condition can go.
        let known = |n: NodeId| defines.eval(ast, sem, n);
        let look = Look { source, ast };
        match ast[node].kind {
            NodeKind::If { test, cons, alt } => {
                let (stays, goes) = if known(test)?.truthy() { (Some(cons), alt) } else { (alt, Some(cons)) };
                if goes.is_some_and(|g| crate::compress::var_escapes(ast, sem, g)) {
                    return None;
                }
                self.statement(&look, node, stays.filter(|&s| !look.does_nothing(s)))
            }
            NodeKind::Conditional { test, cons, alt } => {
                let stays = if known(test)?.truthy() { cons } else { alt };
                // A sequence keeps the parentheses it has; nothing else needs any where a `?:` stood without them.
                let parens = matches!(ast[stays].kind, NodeKind::Sequence(_));
                self.expression(&look, node, stays, parens)
            }
            NodeKind::Binary { op: op @ (BinOp::LogAnd | BinOp::LogOr | BinOp::Nullish), left, right } => {
                let value = known(left)?;
                let takes_right = match op {
                    BinOp::LogAnd => value.truthy(),
                    BinOp::LogOr => !value.truthy(),
                    _ => value.nullish(),
                };
                if takes_right {
                    return self.expression(&look, node, right, ast[right].has(flags::PARENTHESIZED));
                }
                let text = match value {
                    Const::Bool(b) => b.to_string(),
                    Const::Null => "null".to_string(),
                    _ => return None,
                };
                Some(Living { cuts: vec![(ast[node].span.start, ast[node].span.end, text)], stays: None })
            }
            // `"production" === "production"`, `!0`: where the answer is shorter.
            NodeKind::Unary { op: UnaryOp::Not, .. } | NodeKind::Binary { op: BinOp::StrictEq | BinOp::StrictNe | BinOp::Eq | BinOp::Ne, .. } => {
                let Const::Bool(b) = known(node)? else { return None };
                let text = b.to_string();
                let span = ast[node].span;
                ((span.end - span.start) as usize > text.len()).then(|| Living { cuts: vec![(span.start, span.end, text)], stays: None })
            }
            _ => None,
        }
    }

    /// The node that `node` is written in place of, and the one around that.
    fn place(&mut self, ast: &Ast, node: NodeId) -> (NodeId, Option<NodeId>) {
        let mut at = node;
        while let Some(&outer) = self.stands_for.get(&at) {
            at = outer;
        }
        (at, self.parent(ast, at))
    }

    fn statement(&mut self, look: &Look, node: NodeId, stays: Option<NodeId>) -> Option<Living> {
        let ast = look.ast;
        let (at, around) = self.place(ast, node);
        let around = around?;
        let span = ast[node].span;
        // In a list: where the statement before it ends for sure, any statement may stand here.
        let list = look.list_of(around);
        let follows = list.is_some_and(|list| {
            let i = list.iter().position(|&s| s == at).unwrap_or(0);
            i > 0 && look.closed(list[i - 1])
        });
        let first = list.is_some_and(|list| list.first() == Some(&at));
        let Some(stays) = stays else {
            let text = match ast[around].kind {
                // Nothing. (A string that would now begin the list would be a directive.)
                _ if (follows || first) && list.is_some_and(|l| l.iter().skip_while(|&&s| s != at).nth(1).is_none_or(|&s| look.begins_with_word(s))) => "",
                _ if list.is_some() => ";",
                // `if (a) {..} else if (false) {..}`: the `else` goes as well.
                NodeKind::If { cons, alt: Some(alt), .. } if alt == at && at == node && look.closed(cons) => {
                    return Some(Living { cuts: vec![(ast[cons].span.end, span.end, String::new())], stays: None });
                }
                _ => "{}",
            };
            return Some(Living { cuts: vec![(span.start, span.end, text.to_string())], stays: None });
        };
        let inside = ast[stays].span;
        // A declaration is not a statement: `if (a) function f() {}` has a block of its own around it.
        if matches!(ast[stays].kind, NodeKind::Function { .. } | NodeKind::Class { .. }) || !(inside.end == span.end || look.closed(stays)) {
            return None;
        }
        let block = matches!(ast[stays].kind, NodeKind::Block(_));
        if !block && !(look.begins_with_word(stays) && (list.is_none() || follows || first)) {
            return None;
        }
        // Without its braces in a list, when it declares nothing that they keep inside.
        let (mut from, mut to) = (inside.start, inside.end);
        if let (NodeKind::Block(inner), true, false) = (ast[stays].kind, follows || first, matches!(ast[around].kind, NodeKind::Program(_))) {
            let inner = ast.list(inner);
            let (start, end) = (inner[0], inner[inner.len() - 1]);
            if !crate::compress::bare_block_scoped(ast, inner) && look.begins_with_word(start) && look.closed(end) {
                (from, to) = (ast[start].span.start, ast[end].span.end);
            }
        }
        self.stands_for.insert(stays, node);
        Some(Living { cuts: vec![(span.start, from, String::new()), (to, span.end, String::new())], stays: Some(stays) })
    }

    fn expression(&mut self, look: &Look, node: NodeId, stays: NodeId, keeps_parens: bool) -> Option<Living> {
        let ast = look.ast;
        let (at, around) = self.place(ast, node);
        let around = around?;
        let wrapped = ast[node].has(flags::PARENTHESIZED) || ast[at].has(flags::PARENTHESIZED);
        // `(1 ? a.b : c)()` calls without a `this`, and `delete (1 ? a.b : c)` deletes nothing.
        match ast[around].kind {
            NodeKind::Call { callee: used, .. } | NodeKind::New { callee: used, .. } | NodeKind::TaggedTemplate { tag: used, .. } | NodeKind::Unary { arg: used, .. } if used == at => return None,
            _ => {}
        }
        // Where an expression of any kind may begin.
        let anywhere = wrapped
            || match ast[around].kind {
                NodeKind::VarDeclarator { .. } | NodeKind::Property { .. } | NodeKind::Array(_) | NodeKind::Return(_) | NodeKind::Throw(_) => true,
                NodeKind::Assign { value, .. } => value == at,
                NodeKind::Call { callee, .. } | NodeKind::New { callee, .. } => callee != at,
                _ => false,
            };
        if !anywhere && (look.begins_badly(stays) || !look.begins_with_word(stays) || matches!(ast[around].kind, NodeKind::ExprStmt(_))) {
            return None;
        }
        // `for (x = 1 ? a in b : c;;)`: an `in` that nothing holds together any more.
        let (inside, span) = (ast[stays].span, ast[node].span);
        if look.text(stays).contains(" in ") {
            let mut n = Some(around);
            while let Some(p) = n {
                match ast[p].kind {
                    NodeKind::For { .. } | NodeKind::ForIn { .. } | NodeKind::ForOf { .. } => return None,
                    NodeKind::Block(_) | NodeKind::Program(_) => break,
                    _ => n = self.parent(ast, p),
                }
            }
        }
        let cuts = if keeps_parens {
            // The parentheses it is in are found around it, past nothing but spaces.
            let before = look.source[span.start as usize..inside.start as usize].trim_end();
            let after = &look.source[inside.end as usize..span.end as usize];
            let gap = after.len() - after.trim_start().len();
            if !before.ends_with('(') || !after.trim_start().starts_with(')') || before[..before.len() - 1].trim_end().ends_with('(') {
                return None;
            }
            vec![(span.start, span.start + before.len() as u32 - 1, String::new()), (inside.end + gap as u32 + 1, span.end, String::new())]
        } else {
            vec![(span.start, inside.start, String::new()), (inside.end, span.end, String::new())]
        };
        self.stands_for.insert(stays, node);
        Some(Living { cuts, stays: Some(stays) })
    }
}
