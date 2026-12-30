//! Syntax-level shrinking for the minifier: shorter ways to write the same program.
//!
//! The minifier writes out the tokens of the parsed text, so every rewrite here is a decision
//! about tokens, made from the syntax tree: leave one out, write other text in its place, or
//! turn a `;` into a `,`. Nothing is rebuilt from the tree. The decisions are collected into a
//! [`Plan`] with one [`Action`] per token, which the writer follows.
//!
//! The rewrites:
//! - `true` and `false` become `!0` and `!1`, `undefined` becomes `void 0`
//! - numbers take their shortest spelling (`1000` is `1e3`, `0.5` is `.5`, `0x10` is `16`)
//! - `a["b"]` is `a.b` and `{ "b": 1 }` is `{ b: 1 }`
//! - `new X()` is `new X` where nothing follows that would change its meaning
//! - braces around a single statement go, unless an `else` could then attach to the wrong `if`
//! - `var a = 1; var b = 2;` is `var a = 1, b = 2;` (also `let` and `const`)
//! - `() => { return x; }` is `() => x`
//! - `return undefined` is `return`
//! - `if (true)`/`if (false)` and `true ? a : b` keep the branch that runs, if dropping the
//!   other cannot change which names are declared
//!
//! Each is exact: the result parses to the program the rewrite started from, and the checks in
//! `minify::verify` compare the trees knowing these rules.

use crate::ast::{Ast, NodeId, NodeKind, UnaryOp, VarKind, flags};
use crate::lexer::{Kind, Kw, Punct, Token};
use crate::semantic::Semantic;

/// What the writer does with one token.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Action {
    /// Write it as it is.
    Keep,
    /// Leave it out.
    Skip,
    /// Write this instead: an index into `Plan::texts`.
    Text(u32),
    /// A `;` that can go when a `}` or the end follows (it replaces a `}` that was dropped).
    Semi,
    /// A `;` that stands for an empty statement and must stay.
    KeptSemi,
    /// A `,` that joins two declarations: the `;` before it is gone, and so is any line-break
    /// semicolon.
    Joiner,
}

pub(crate) struct Plan {
    pub actions: Vec<Action>,
    /// Tokens inside code that is left out, other than its first token. A line break there
    /// belonged to code that is gone.
    pub interior: Vec<bool>,
    /// The texts `Action::Text` points to.
    pub texts: Vec<String>,
    /// Tokens that a `)` is written in front of (the end of a statement that was put in parentheses).
    pub closers: Vec<u8>,
    /// Tokens that a `!` is written in front of (`c?!1:y` is `!c&&y`).
    pub bangs: Vec<bool>,
    /// For the first token of a statement that stands where a block was (`if (a) { b }` is `if(a)b`): the token before the block, `)` or `else`.
    /// A line break before the statement stands for no `;` when that is the last thing written.
    pub bodies: Vec<u32>,
    /// The names declared inside functions that the plan leaves out.
    pub unused: Unused,
    /// Values written somewhere else than where they stand (see `movable_values`).
    pub moves: Moves,
    /// The `return;` statements that end a function body and are not written.
    pub dropped: Vec<NodeId>,
    /// A token that stands where another one was, for a source map: `Error` of `Error(m)` is where `new` of `new Error(m)` was (that is the
    /// position a stack trace gives).
    pub anchor_at: crate::fxhash::FastMap<usize, usize>,
    /// The functions written where they are called, with the name that calls them (see `functions_called_in_place`).
    pub called: Vec<(NodeId, NodeId)>,
    /// The parameters of calls that are written as their value (see `collapsible_calls`), each with the name it takes from the argument.
    pub collapsed: Vec<(crate::semantic::SymbolId, crate::semantic::SymbolId)>,
    /// The calls written as their value.
    pub collapsed_calls: Vec<NodeId>,
    /// As `collapsed`, for names that other pieces of the bundle declare.
    pub collapsed_outer: Vec<(crate::semantic::SymbolId, crate::ast::Atom)>,
    /// The declarators of constants written at their reads.
    pub constants: Vec<NodeId>,
    /// Two token ranges written in each other's place, by the first token of the first: where the second starts and ends, and where the
    /// first ends (the tokens between them stay between them: `!a ? b : c` is `a ? c : b`).
    pub swaps: crate::fxhash::FastMap<usize, (usize, usize, usize)>,
}

/// A value that one thread makes and another waits for.
pub(crate) struct Handoff<T> {
    slot: std::sync::Mutex<Option<std::sync::Arc<T>>>,
    ready: std::sync::Condvar,
}

impl<T: Default> Handoff<T> {
    pub fn new() -> Handoff<T> {
        Handoff { slot: std::sync::Mutex::new(None), ready: std::sync::Condvar::new() }
    }

    fn put(&self, value: T) {
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some(std::sync::Arc::new(value));
        }
        self.ready.notify_all();
    }

    pub fn wait(&self) -> std::sync::Arc<T> {
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(value) = slot.as_ref() {
                return value.clone();
            }
            slot = self.ready.wait(slot).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// Puts an empty value in a handoff that was not filled, so that a thread that fails does not leave another waiting.
struct Filler<'a, T: Default>(&'a Handoff<T>);

impl<T: Default> Drop for Filler<'_, T> {
    fn drop(&mut self) {
        self.0.put(T::default());
    }
}

/// Syntax the target of the output does not have.
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Lacks {
    /// `||=`, `&&=`, `??=`.
    pub assign: bool,
    /// `?.` and `??`.
    pub null: bool,
}

#[derive(Default)]
pub(crate) struct Moves {
    /// By the token that is written as the value: the value's tokens and whether it goes in parentheses.
    pub to: crate::fxhash::FastMap<usize, (usize, usize, bool)>,
    /// By the first token of a value that is written elsewhere: where it ends.
    pub from: crate::fxhash::FastMap<usize, usize>,
    /// The tokens of `to` that are a shorthand property: the key stays, and the value is written after it.
    pub keyed: crate::fxhash::FastSet<usize>,
    /// By the token that is written as a value: the node of the name that read it.
    pub sites: crate::fxhash::FastMap<usize, NodeId>,
    /// The `}` of function bodies that are statements where they are written: no `;` comes after one (`if(a){..};else` is an error).
    pub blocks: crate::fxhash::FastSet<usize>,
}

/// `barriers` are source offsets (in order) where declarations on either side are not merged.
/// Whether a `const` declaration can be written `let`: nothing assigns to its names (an assignment to a
/// constant is an error that `let` would swallow), and no `eval` can reach them. `let` is two letters shorter.
pub(crate) fn const_is_let(ast: &Ast, sem: &Semantic, decl: NodeId) -> bool {
    let NodeKind::VarDecl { kind: VarKind::Const, decls } = ast[decl].kind else { return false };
    let mut stack: Vec<NodeId> = ast.list(decls).iter().filter_map(|&d| if let NodeKind::VarDeclarator { target, .. } = ast[d].kind { Some(target) } else { None }).collect();
    while let Some(n) = stack.pop() {
        if matches!(ast[n].kind, NodeKind::BindingIdent(_)) {
            let Some(sym) = sem.symbol_of(n) else { return false };
            let symbol = sem.symbol(sym);
            if symbol.writes > 1 || symbol.flags & crate::semantic::symbol_flags::DYNAMIC != 0 || sem.scope(symbol.scope).flags & crate::semantic::scope_flags::HAS_EVAL != 0 {
                return false;
            }
        } else {
            ast.for_each_child(n, |c| stack.push(c));
        }
    }
    true
}

/// Whether the binding of a `catch (e)` is never used, so `catch` can stand without it (es2019): no read, no assignment, no `eval` that could look.
pub(crate) fn catch_param_unused(ast: &Ast, sem: &Semantic, param: NodeId, body: NodeId) -> bool {
    // A `var e` in the body assigns to the parameter (and a function named `e` too), so the parameter stays.
    if declares_var(ast, body) {
        return false;
    }
    if !matches!(ast[param].kind, NodeKind::BindingIdent(_)) {
        return false;
    }
    let Some(sym) = sem.symbol_of(param) else { return false };
    let symbol = sem.symbol(sym);
    symbol.reads == 0 && symbol.writes == 0 && symbol.flags & crate::semantic::symbol_flags::DYNAMIC == 0 && sem.scope(symbol.scope).flags & crate::semantic::scope_flags::HAS_EVAL == 0
}

/// `let n = x; return n;`: the value a declaration gives a name that nothing else reads, when the next statement returns that name. `x` is what the
/// `return` is written with then. Not for a function or class (it would lose the name the declaration gives it).
pub(crate) fn inline_returned(ast: &Ast, sem: &Semantic, decl: NodeId, ret: NodeId) -> Option<NodeId> {
    let NodeKind::VarDecl { kind: VarKind::Var | VarKind::Let | VarKind::Const, decls } = ast[decl].kind else { return None };
    let [declarator] = ast.list(decls) else { return None };
    let NodeKind::VarDeclarator { target, init: Some(init) } = ast[*declarator].kind else { return None };
    let NodeKind::Return(Some(arg)) = ast[ret].kind else { return None };
    if !matches!(ast[target].kind, NodeKind::BindingIdent(_)) || !matches!(ast[arg].kind, NodeKind::Ident(_)) || ast[arg].has(flags::PARENTHESIZED) {
        return None;
    }
    if matches!(ast[init].kind, NodeKind::Function { .. } | NodeKind::Class { .. }) {
        return None;
    }
    let (sym, used) = (sem.symbol_of(target)?, sem.symbol_of(arg)?);
    let symbol = sem.symbol(sym);
    let single = sym == used && symbol.reads == 1 && symbol.writes == 1 && symbol.flags & crate::semantic::symbol_flags::DYNAMIC == 0 && sem.scope(symbol.scope).flags & crate::semantic::scope_flags::HAS_EVAL == 0;
    single.then_some(init)
}

/// What a text that is a piece of a bundle is told of the bundle's top level.
#[derive(Default)]
pub(crate) struct Outside {
    /// The top-level names of the piece that nothing else declares or reads.
    pub own: crate::fxhash::FastSet<String>,
    /// Names declared outside the piece that have their value before anything in it runs, and keep it.
    pub settled: crate::fxhash::FastSet<String>,
    /// The text is some of the statements of a function, and not of a bundle's top level.
    pub inside: bool,
    /// It is part of a text that is too small for its statements to be joined with commas.
    pub small: bool,
    /// The names of the piece are chosen with the names of the others at hand: a parameter may take the name of a settled one.
    pub naming: bool,
}

/// The size of a text from which the expression statements of a block are joined with commas. Over 200 packages the smallest fifth of the
/// outputs (under 5 KB) grew by 0.04% in gzip with it, the next fifth by 0.01%, and the rest shrank by 0.02% to 0.03%: a small file has a short
/// table of codes, and moving a `;` to a `,` costs it more than it saves. A bundle that is cut into pieces is always large.
pub(crate) fn join_min() -> usize {
    std::env::var("RATHKIT_JOIN_MIN").ok().and_then(|v| v.parse().ok()).unwrap_or(28_000)
}

/// `let a = f(); g(a);` is `g(f());`: declarations of a name inside a function that is read once, first thing in the statement that follows.
/// The declarator (the last of its declaration) by the node that reads the name; the value is written there and the declarator is left out.
///
/// The value must be evaluated at the same point as before, as far as the program can tell: between the start of the next statement and the
/// read there are only literals, function expressions and reads of locals that already have their value and keep it. The read is evaluated
/// exactly once. A function or class is left alone (it would lose its name), and a method value is not called (it would get another `this`).
///
/// The same within one declaration: `var p = Object.prototype, has = p.hasOwnProperty;` is `var has = Object.prototype.hasOwnProperty;`.
///
/// `gone`: declarators and statements that are not written for other reasons. `shared_top`: as for `single_use_values`, the top-level
/// names that only this text reads.
pub(crate) fn movable_values(ast: &Ast, sem: &Semantic, tree: &Walk, defines: &crate::define::Defines, gone: &crate::fxhash::FastSet<NodeId>, shared_top: Option<&Outside>) -> crate::fxhash::FastMap<NodeId, NodeId> {
    use crate::semantic::{ScopeKind, SymbolKind, scope_flags, symbol_flags};
    let root = sem.root_scope();
    let module = sem.scope(root).kind == ScopeKind::Module;
    let captured = std::sync::OnceLock::new();
    // The functions whose parameters can change through `arguments`.
    let with_arguments = functions_with_arguments(sem);
    // Whether the declarator `d` of the declaration `declaration` can move into `first`, the expression that runs next.
    let consider = |out: &mut crate::fxhash::FastMap<NodeId, NodeId>, declaration: NodeId, d: NodeId, first: NodeId| {
        let NodeKind::VarDeclarator { target, init: Some(init) } = ast[d].kind else { return };
        if !matches!(ast[target].kind, NodeKind::BindingIdent(_)) || matches!(ast[init].kind, NodeKind::Function { .. } | NodeKind::Class { .. }) || defines.fold(ast, sem, init).is_some() {
            return;
        }
        let Some(sym) = sem.symbol_of(target) else { return };
        let symbol = sem.symbol(sym);
        // A top-level name of a script is a property of the global object; one that another piece reads is not this text's to remove.
        let kept = symbol.scope == root && (!module || shared_top.is_some_and(|top| !top.own.contains(ast.atom(symbol.name))));
        if kept || symbol.reads != 1 || symbol.writes != 1 || !matches!(symbol.kind, SymbolKind::Var | SymbolKind::Let | SymbolKind::Const) || symbol.flags & (symbol_flags::DYNAMIC | symbol_flags::EXPORTED) != 0 || sem.scope(symbol.scope).flags & scope_flags::HAS_EVAL != 0 {
            return;
        }
        let search = Search { ast, sem, tree, shared_top, with_arguments: &with_arguments, sym, before: ast[declaration].span.start, init, captured: &captured };
        if let Reached::Use(usage) = search.visit(first, 0) {
            out.insert(d, usage);
        }
    };
    // What is found for one list says nothing of another.
    let found = crate::par::gather(tree.order.len(), MANY_NODES, |stretch| {
        let mut out = crate::fxhash::FastMap::default();
        for &n in &tree.order[stretch] {
            let list = match ast[n].kind {
                NodeKind::Program(list) | NodeKind::Block(list) => list,
                NodeKind::Case { body, .. } => body,
                _ => continue,
            };
            for &statement in ast.list(list) {
                let NodeKind::VarDecl { kind: VarKind::Var | VarKind::Let | VarKind::Const, decls } = ast[statement].kind else { continue };
                let decls = ast.list(decls);
                if gone.contains(&statement) || decls.iter().any(|d| gone.contains(d)) {
                    continue;
                }
                for pair in decls.windows(2) {
                    if let NodeKind::VarDeclarator { init: Some(next), .. } = ast[pair[1]].kind {
                        consider(&mut out, statement, pair[0], next);
                    }
                }
            }
            // From the last declaration to the first, so that what is known of the later ones is there for the earlier ones: `let a = f(); let b = g(); h(a, b);`
            // moves `b` into the call, and then `a` stands next to it. The statement right after is always tried first, as it was before.
            let statements = ast.list(list);
            for at in (0..statements.len().saturating_sub(1)).rev() {
                let mut next = at + 1;
                let mut tries = vec![next];
                while next + 1 < statements.len() && moved_declaration(ast, statements[next], &out) {
                    next += 1;
                    tries = vec![at + 1, next];
                }
                for next in tries {
                    let pair = [statements[at], statements[next]];
                    let NodeKind::VarDecl { kind: VarKind::Var | VarKind::Let | VarKind::Const, decls } = ast[pair[0]].kind else { break };
                    let decls = ast.list(decls);
                    let Some(&declarator) = decls.last() else { break };
                    if gone.contains(&pair[0]) || gone.contains(&pair[1]) || decls.iter().any(|d| gone.contains(d)) {
                        continue;
                    }
                    // `let n = x; return n;` has its own rule (`inline_returned`).
                    if inline_returned(ast, sem, pair[0], pair[1]).is_some() {
                        continue;
                    }
                    let first = match ast[pair[1]].kind {
                        NodeKind::Return(Some(arg)) | NodeKind::Throw(arg) => arg,
                        NodeKind::ExprStmt(e) if !ast[pair[1]].has(flags::DIRECTIVE) => e,
                        NodeKind::If { test, .. } => test,
                        NodeKind::VarDecl { kind: VarKind::Var | VarKind::Let | VarKind::Const, decls } => {
                            let Some(&d) = ast.list(decls).first() else { continue };
                            let NodeKind::VarDeclarator { init: Some(i), .. } = ast[d].kind else { continue };
                            if gone.contains(&d) {
                                continue;
                            }
                            i
                        }
                        _ => continue,
                    };
                    // Not when the others have moved into it: the declaration would be left with nothing.
                    if decls.len() > 1 && decls[..decls.len() - 1].iter().all(|d| out.contains_key(d)) {
                        continue;
                    }
                    consider(&mut out, pair[0], declarator, first);
                    if out.contains_key(&declarator) {
                        break;
                    }
                }
            }
        }
        out.into_iter().collect()
    });
    found.into_iter().collect()
}

/// A declaration of one name whose value is written where the name is read (`movable_values`), so it runs no earlier than there.
fn moved_declaration(ast: &Ast, statement: NodeId, out: &crate::fxhash::FastMap<NodeId, NodeId>) -> bool {
    let NodeKind::VarDecl { kind: VarKind::Var | VarKind::Let | VarKind::Const, decls } = ast[statement].kind else { return false };
    matches!(ast.list(decls), [only] if out.contains_key(only))
}

/// How far the evaluation of an expression gets on the way to the read of a name.
enum Reached {
    /// The read, which nothing observable came before.
    Use(NodeId),
    /// All of the expression, which did nothing a value evaluated before it could notice.
    Past,
    /// Something that could.
    Stop,
}

struct Search<'a> {
    ast: &'a Ast,
    sem: &'a Semantic,
    tree: &'a Walk,
    shared_top: Option<&'a Outside>,
    with_arguments: &'a crate::fxhash::FastSet<crate::semantic::ScopeId>,
    sym: crate::semantic::SymbolId,
    /// Where the declaration that is to be moved starts.
    before: u32,
    init: NodeId,
    /// By symbol, whether a function other than the one that declares it reads or writes it (worked out when a search first needs them).
    captured: &'a std::sync::OnceLock<Vec<bool>>,
}

/// By symbol, whether a function other than the one that declares it reads or writes it: nothing that runs in between can change the others.
fn captured_names(ast: &Ast, sem: &Semantic, tree: &Walk) -> Vec<bool> {
    // The function, class or static block each node is in. The walk comes to a node after the one it is in.
    let mut home: Vec<Option<NodeId>> = vec![None; tree.parent.len()];
    for &n in &tree.order {
        home[n.index()] = tree.parent[n.index()].and_then(|p| match ast[p].kind {
            NodeKind::Function { .. } | NodeKind::Class { .. } | NodeKind::StaticBlock(_) => Some(p),
            _ => home[p.index()],
        });
    }
    let mut out = vec![false; sem.symbols().count()];
    for &n in &tree.order {
        if !matches!(ast[n].kind, NodeKind::Ident(_) | NodeKind::BindingIdent(_)) {
            continue;
        }
        let Some(sym) = sem.symbol_of(n) else { continue };
        // A parameter is declared in its function, not outside it: its declaration is inside the function that holds it.
        if home[n.index()] != sem.symbol(sym).decl.and_then(|d| home[d.index()]) {
            out[sym.index()] = true;
        }
    }
    out
}

/// What the search for calls that can be written as their value needs to know of a text, worked out when it is first asked for.
pub(crate) struct Locals<'a> {
    ast: &'a Ast,
    sem: &'a Semantic,
    tree: &'a Walk,
    shared_top: Option<&'a Outside>,
    captured: std::sync::OnceLock<Vec<bool>>,
    with_arguments: std::sync::OnceLock<crate::fxhash::FastSet<crate::semantic::ScopeId>>,
    reads: std::sync::OnceLock<Reads>,
    /// The calls of a function that is written there, as `collapsible_calls` came to them.
    in_place: std::sync::OnceLock<Vec<NodeId>>,
}

/// Where each symbol is named in an expression: `nodes[starts[s]..starts[s + 1]]`.
struct Reads {
    starts: Vec<u32>,
    nodes: Vec<NodeId>,
}

impl Reads {
    fn new(ast: &Ast, sem: &Semantic, tree: &Walk) -> Reads {
        let named = || tree.order.iter().filter(|n| matches!(ast[**n].kind, NodeKind::Ident(_))).filter_map(|&n| Some((sem.symbol_of(n)?.index(), n)));
        let mut starts = vec![0u32; sem.symbols().count() + 2];
        named().for_each(|(s, _)| starts[s + 2] += 1);
        for i in 2..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut nodes = vec![ast.root; starts[starts.len() - 1] as usize];
        for (s, n) in named() {
            nodes[starts[s + 1] as usize] = n;
            starts[s + 1] += 1;
        }
        Reads { starts, nodes }
    }

    fn of(&self, sym: crate::semantic::SymbolId) -> &[NodeId] {
        &self.nodes[self.starts[sym.index()] as usize..self.starts[sym.index() + 1] as usize]
    }
}

impl<'a> Locals<'a> {
    pub fn new(ast: &'a Ast, sem: &'a Semantic, tree: &'a Walk, shared_top: Option<&'a Outside>) -> Locals<'a> {
        Locals { ast, sem, tree, shared_top, captured: Default::default(), with_arguments: Default::default(), reads: Default::default(), in_place: Default::default() }
    }

    /// The functions whose parameters can change through `arguments`.
    fn with_arguments(&self) -> &crate::fxhash::FastSet<crate::semantic::ScopeId> {
        self.with_arguments.get_or_init(|| functions_with_arguments(self.sem))
    }

    /// Whether `sym` is a local that only the function it is declared in touches: nothing a call runs can change it.
    fn untouched(&self, sym: crate::semantic::SymbolId) -> bool {
        use crate::semantic::SymbolKind;
        let symbol = self.sem.symbol(sym);
        matches!(symbol.kind, SymbolKind::Var | SymbolKind::Let | SymbolKind::Const | SymbolKind::Param)
            && symbol.scope != self.sem.root_scope()
            && self.captured.get().map_or_else(|| self.in_its_function(sym), |captured| !captured[sym.index()])
            && !self.with_arguments().contains(&symbol.scope)
    }

    fn reads(&self) -> &Reads {
        self.reads.get_or_init(|| Reads::new(self.ast, self.sem, self.tree))
    }

    /// The same as `captured_names` has, for one symbol.
    fn in_its_function(&self, sym: crate::semantic::SymbolId) -> bool {
        let home = |mut n: NodeId| loop {
            n = self.tree.parent[n.index()]?;
            if matches!(self.ast[n].kind, NodeKind::Function { .. } | NodeKind::Class { .. } | NodeKind::StaticBlock(_)) {
                return Some(n);
            }
        };
        let own = self.sem.symbol(sym).decl.and_then(home);
        self.reads().of(sym).iter().all(|&n| home(n) == own)
    }

    /// Whether `value` reads the parameter `param` before anything in it could notice that `arg` has not been evaluated yet.
    fn reads_first(&self, value: NodeId, param: crate::semantic::SymbolId, arg: NodeId, call: NodeId) -> bool {
        let search = Search { ast: self.ast, sem: self.sem, tree: self.tree, shared_top: self.shared_top, with_arguments: self.with_arguments(), sym: param, before: self.ast[call].span.start, init: arg, captured: &self.captured };
        matches!(search.visit(value, 0), Reached::Use(_))
    }
}

fn functions_with_arguments(sem: &Semantic) -> crate::fxhash::FastSet<crate::semantic::ScopeId> {
    use crate::semantic::SymbolKind;
    sem.symbols().filter(|(_, s)| s.kind == SymbolKind::Arguments && s.reads > 0).map(|(_, s)| s.scope).collect()
}

impl Search<'_> {
    /// Whether reading `n` cannot throw and gives the same before the moved value is evaluated as after.
    fn stable(&self, n: NodeId) -> bool {
        use crate::semantic::{SymbolKind, symbol_flags};
        let Some(s) = self.sem.symbol_of(n) else {
            return self.shared_top.is_some_and(|top| matches!(self.ast[n].kind, NodeKind::Ident(name) if top.settled.contains(self.ast.atom(name))));
        };
        let symbol = self.sem.symbol(s);
        if symbol.flags & symbol_flags::DYNAMIC != 0 {
            return false;
        }
        match symbol.kind {
            // A parameter of a sloppy function can also change through `arguments`.
            SymbolKind::Param => symbol.writes == 0 && !self.with_arguments.contains(&symbol.scope),
            SymbolKind::Function | SymbolKind::LexicalFunction | SymbolKind::Import => symbol.writes == 0,
            SymbolKind::Var | SymbolKind::Let | SymbolKind::Const => {
                // Written once, by its own declaration, which is over before the moved one starts; a `case` can be entered past it.
                let Some(target) = symbol.decl else { return false };
                let Some(declarator) = self.tree.parent[target.index()] else { return false };
                let NodeKind::VarDeclarator { target: t, init: Some(_) } = self.ast[declarator].kind else { return false };
                let statement = self.tree.parent[declarator.index()];
                symbol.writes == 1 && t == target && self.ast[declarator].span.end <= self.before && statement.and_then(|s| self.tree.parent[s.index()]).is_some_and(|o| !matches!(self.ast[o].kind, NodeKind::Case { .. }))
            }
            _ => false,
        }
    }

    /// See `captured_names`.
    fn captured(&self) -> &[bool] {
        self.captured.get_or_init(|| captured_names(self.ast, self.sem, self.tree))
    }

    /// Whether `target` of a compound assignment is a local that nothing but this function touches, and the value that moves does not write.
    fn private_local(&self, target: NodeId) -> bool {
        use crate::semantic::{SymbolKind, symbol_flags};
        if !matches!(self.ast[target].kind, NodeKind::Ident(_)) {
            return false;
        }
        let Some(s) = self.sem.symbol_of(target) else { return false };
        let symbol = self.sem.symbol(s);
        // A name of the top level can also be reached from outside the text (a script's globals), so only names of functions are looked at.
        if s == self.sym || symbol.flags & symbol_flags::DYNAMIC != 0 || symbol.scope == self.sem.root_scope() || self.captured()[s.index()] {
            return false;
        }
        match symbol.kind {
            SymbolKind::Var | SymbolKind::Let => {}
            SymbolKind::Param if !self.with_arguments.contains(&symbol.scope) => {}
            _ => return false,
        }
        // The value is evaluated after the read of the name instead of before it: it must not write it.
        let mut stack = vec![self.init];
        while let Some(n) = stack.pop() {
            match self.ast[n].kind {
                NodeKind::Assign { target: t, .. } if self.sem.symbol_of(t) == Some(s) => return false,
                NodeKind::Update { arg, .. } if self.sem.symbol_of(arg) == Some(s) => return false,
                _ => {}
            }
            self.ast.for_each_child(n, |c| stack.push(c));
        }
        true
    }

    /// The read is `n` or in it, or nothing.
    fn only(&self, n: NodeId, depth: u16) -> Reached {
        match self.visit(n, depth) {
            Reached::Past => Reached::Stop,
            other => other,
        }
    }

    /// `items` in the order they are evaluated.
    fn each(&self, items: &[NodeId], depth: u16) -> Reached {
        for &item in items {
            let reached = match self.ast[item].kind {
                NodeKind::Hole => Reached::Past,
                // Spreading runs an iterator.
                NodeKind::Spread(arg) => self.only(arg, depth),
                _ => self.visit(item, depth),
            };
            if !matches!(reached, Reached::Past) {
                return reached;
            }
        }
        Reached::Past
    }

    fn visit(&self, n: NodeId, depth: u16) -> Reached {
        use crate::ast::{AssignOp, BinOp, PropKind, UnaryOp};
        use Reached::{Past, Stop, Use};
        let ast = self.ast;
        if depth > 40 {
            return Stop;
        }
        let depth = depth + 1;
        match ast[n].kind {
            NodeKind::Ident(_) if self.sem.symbol_of(n) == Some(self.sym) => Use(n),
            NodeKind::Ident(_) => if self.stable(n) { Past } else { Stop },
            NodeKind::Str(_) | NodeKind::Num(_) | NodeKind::Null | NodeKind::Bool(_) | NodeKind::BigInt(_) | NodeKind::Regex | NodeKind::Function { .. } => Past,
            NodeKind::Unary { op: UnaryOp::Not | UnaryOp::Typeof | UnaryOp::Void, arg } => self.visit(arg, depth),
            NodeKind::Unary { op: UnaryOp::Delete, .. } => Stop,
            // The other operators can run `valueOf`.
            NodeKind::Unary { arg, .. } => self.only(arg, depth),
            NodeKind::Binary { op: BinOp::LogAnd | BinOp::LogOr | BinOp::Nullish, left, .. } => self.only(left, depth),
            NodeKind::Binary { op, left, right } => match self.visit(left, depth) {
                Past => match self.visit(right, depth) {
                    Past if !matches!(op, BinOp::StrictEq | BinOp::StrictNe) => Stop,
                    other => other,
                },
                other => other,
            },
            NodeKind::Conditional { test, .. } => self.only(test, depth),
            NodeKind::Sequence(list) => self.each(ast.list(list), depth),
            // `a += v`: `a` is read first, so a value that is evaluated later cannot change it when nothing else reaches it.
            NodeKind::Assign { op: AssignOp::Op(op), target, value } if !matches!(op, BinOp::LogAnd | BinOp::LogOr | BinOp::Nullish) && self.private_local(target) => self.only(value, depth),
            NodeKind::Assign { op: AssignOp::Assign, target, value } => match ast[target].kind {
                NodeKind::Ident(_) | NodeKind::BindingIdent(_) if self.sem.symbol_of(target).is_some_and(|s| self.sem.symbol(s).flags & crate::semantic::symbol_flags::DYNAMIC == 0) => self.only(value, depth),
                NodeKind::Member { object, prop } => match self.visit(object, depth) {
                    Past if ast[target].has(flags::COMPUTED) => match self.visit(prop, depth) {
                        Past => self.only(value, depth),
                        other => other,
                    },
                    Past => self.only(value, depth),
                    other => other,
                },
                _ => Stop,
            },
            NodeKind::Member { object, prop } => match self.visit(object, depth) {
                Past if ast[n].has(flags::COMPUTED) => self.only(prop, depth),
                Past => Stop,
                other => other,
            },
            NodeKind::Call { callee, args } | NodeKind::New { callee, args } => {
                if ast[n].has(flags::OPTIONAL) {
                    return self.only(callee, depth);
                }
                // A method is looked up, which can run a getter, before its arguments are evaluated.
                let reached = match ast[callee].kind {
                    NodeKind::Member { .. } => self.only(callee, depth),
                    _ => self.visit(callee, depth),
                };
                match reached {
                    // Calling a method value by itself changes what `this` is.
                    Use(usage) if usage == callee && matches!(ast[self.init].kind, NodeKind::Member { .. } | NodeKind::Chain(_)) => Stop,
                    Past => match self.each(ast.list(args), depth) {
                        Past => Stop,
                        other => other,
                    },
                    other => other,
                }
            }
            NodeKind::Array(list) => self.each(ast.list(list), depth),
            NodeKind::Object(list) => {
                for &p in ast.list(list) {
                    let reached = match ast[p].kind {
                        NodeKind::Spread(arg) => self.only(arg, depth),
                        _ if ast[p].has(flags::COMPUTED) => Stop,
                        // `{ a }` has no place to write a value.
                        NodeKind::Property { value, .. } if ast[p].has(flags::SHORTHAND) => {
                            if self.sem.symbol_of(value) != Some(self.sym) && self.stable(value) { Past } else { Stop }
                        }
                        NodeKind::Property { value, kind: PropKind::Init, .. } => self.visit(value, depth),
                        NodeKind::Property { .. } => Past,
                        _ => Stop,
                    };
                    if !matches!(reached, Past) {
                        return reached;
                    }
                }
                Past
            }
            // The first value is turned into a string before the second is evaluated.
            NodeKind::Template { exprs, .. } => ast.list(exprs).first().map_or(Past, |&e| self.only(e, depth)),
            NodeKind::Await(arg) | NodeKind::Yield(Some(arg)) => self.only(arg, depth),
            _ => Stop,
        }
    }
}

/// Whether both are the same `continue` or `break`, or a `return` of nothing, in a block of its own or not.
pub(crate) fn same_jump(ast: &Ast, a: NodeId, b: NodeId) -> bool {
    let only = |s: NodeId| match ast[s].kind {
        NodeKind::Block(list) if ast.list(list).len() == 1 => ast.list(list)[0],
        _ => s,
    };
    match (ast[only(a)].kind, ast[only(b)].kind) {
        (NodeKind::Return(None), NodeKind::Return(None)) => true,
        (NodeKind::Continue(x), NodeKind::Continue(y)) | (NodeKind::Break(x), NodeKind::Break(y)) => x == y,
        _ => false,
    }
}

/// Whether control never goes on past the statement `s`: it is a `return`, `throw`, `break` or `continue`, or a block that ends in one.
/// `return;` and `continue;`, alone or alone in a block.
fn bare_jump(ast: &Ast, s: NodeId) -> bool {
    match ast[s].kind {
        NodeKind::Return(None) | NodeKind::Continue(None) => true,
        NodeKind::Block(list) => matches!(ast.list(list), [only] if bare_jump(ast, *only)),
        _ => false,
    }
}

pub(crate) fn statement_leaves(ast: &Ast, s: NodeId) -> bool {
    match ast[s].kind {
        NodeKind::Return(_) | NodeKind::Throw(_) | NodeKind::Break(_) | NodeKind::Continue(_) => true,
        NodeKind::Block(list) => ast.list(list).last().is_some_and(|&last| statement_leaves(ast, last)),
        _ => false,
    }
}

const LARGE_CLASS: u32 = 2048;

/// A class declared once and named once, in `new X`: it is written where it is created, without the name (`class X{}; a(new X)` is
/// `a(new class{})`). By class, the node that names it. The class is created once either way: nothing that runs again stands between the two.
///
/// Creating the class must run nothing, so it extends nothing and has no computed key, static field or static block. A large one stays: it
/// compresses against the code around it, and moved away it costs more gzip bytes than its name did.
pub(crate) fn single_use_classes(ast: &Ast, sem: &Semantic, tree: &Walk, shared_top: Option<&Outside>) -> Vec<(NodeId, NodeId)> {
    use crate::semantic::{ScopeKind, scope_flags, symbol_flags};
    let (parent, order) = (&tree.parent, &tree.order);
    let root = sem.root_scope();
    let mut found = Vec::new();
    for &n in order.iter() {
        let NodeKind::Class { name: Some(name), superclass: None, members } = ast[n].kind else { continue };
        if !ast[n].has(flags::DECL) || !parent[n.index()].is_some_and(|p| matches!(ast[p].kind, NodeKind::Program(_) | NodeKind::Block(_))) {
            continue;
        }
        let inert = ast.list(members).iter().all(|&m| match ast[m].kind {
            NodeKind::ClassMethod { .. } => !ast[m].has(flags::COMPUTED),
            NodeKind::ClassField { .. } => !ast[m].has(flags::COMPUTED) && !ast[m].has(flags::STATIC),
            _ => false,
        });
        let Some(sym) = sem.symbol_of(name) else { continue };
        let symbol = sem.symbol(sym);
        let global = symbol.scope == root && sem.scope(root).kind != ScopeKind::Module;
        let elsewhere = symbol.scope == root && shared_top.is_some_and(|top| !top.own.contains(ast.atom(symbol.name)));
        if ast[n].span.end - ast[n].span.start > LARGE_CLASS {
            continue;
        }
        if !inert || global || elsewhere || symbol.flags & (symbol_flags::DYNAMIC | symbol_flags::EXPORTED) != 0 || sem.scope(symbol.scope).flags & scope_flags::HAS_EVAL != 0 {
            continue;
        }
        found.push((n, name));
    }
    if found.is_empty() {
        return found;
    }
    // Counted by the name, not the symbol: inside its body a class is another symbol, and that one has no name to find once the class has none.
    let mut named: crate::fxhash::FastMap<crate::ast::Atom, Vec<NodeId>> = Default::default();
    for &(_, name) in &found {
        if let NodeKind::Ident(a) | NodeKind::BindingIdent(a) = ast[name].kind {
            named.entry(a).or_default();
        }
    }
    for &n in order.iter() {
        if let NodeKind::Ident(a) | NodeKind::BindingIdent(a) = ast[n].kind {
            if let Some(list) = named.get_mut(&a) {
                list.push(n);
            }
        }
    }
    found
        .into_iter()
        .filter_map(|(class, name)| {
            let (NodeKind::Ident(a) | NodeKind::BindingIdent(a)) = ast[name].kind else { return None };
            let mut others = named[&a].iter().copied().filter(|&n| n != name);
            let (usage, None) = (others.next()?, others.next()) else { return None };
            let created = parent[usage.index()]?;
            let is_callee = matches!(ast[created].kind, NodeKind::New { callee, .. } if callee == usage);
            if !is_callee || ast[usage].has(flags::PARENTHESIZED) || ast[usage].span.start < ast[class].span.end {
                return None;
            }
            let list = parent[class.index()]?;
            let mut up = parent[created.index()]?;
            while up != list {
                if matches!(ast[up].kind, NodeKind::Function { .. } | NodeKind::Class { .. } | NodeKind::Block(_) | NodeKind::Switch { .. } | NodeKind::Catch { .. } | NodeKind::For { .. } | NodeKind::ForIn { .. } | NodeKind::ForOf { .. } | NodeKind::While { .. } | NodeKind::DoWhile { .. }) {
                    return None;
                }
                up = parent[up.index()]?;
            }
            Some((class, usage))
        })
        .collect()
}

/// Function and class expressions whose name nothing reads (`x = function f() {}`): the name is left out.
pub(crate) fn unread_names(ast: &Ast, sem: &Semantic, tree: &Walk) -> Vec<(NodeId, NodeId)> {
    use crate::semantic::symbol_flags;
    let mut out = Vec::new();
    for &n in &tree.order {
        let (NodeKind::Function { name: Some(name), .. } | NodeKind::Class { name: Some(name), .. }) = ast[n].kind else { continue };
        if ast[n].has(flags::DECL) || tree.parent[n.index()].is_some_and(|p| matches!(ast[p].kind, NodeKind::ExportDefault(_))) {
            continue;
        }
        let Some(sym) = sem.symbol_of(name) else { continue };
        let symbol = sem.symbol(sym);
        if symbol.reads == 0 && symbol.writes == 0 && symbol.flags & (symbol_flags::DYNAMIC | symbol_flags::EXPORTED) == 0 {
            out.push((n, name));
        }
    }
    out
}

/// Functions, objects and arrays declared once and named once: they are written where that name stands (`function f(){}
/// a.filter(f)` is `a.filter(function(){})`, `let o={k:1};g({o:o})` is `g({o:{k:1}})`). By declaration (a function, or a `let`,
/// `const` or `var` with one declarator), the value that moves and the name that reads it.
///
/// The value is made once either way: no function, loop or block stands between the declaration and the read, and the read
/// comes after it. Making it runs nothing, and what it reads at once keeps its value. A function stays where it is called.
pub(crate) fn single_use_values(ast: &Ast, sem: &Semantic, tree: &Walk, shared_top: Option<&Outside>) -> Vec<(NodeId, NodeId, NodeId)> {
    use crate::semantic::{ScopeKind, SymbolKind, scope_flags, symbol_flags};
    let parent = &tree.parent;
    let root = sem.root_scope();
    // The declarations that could move, by symbol.
    let mut found: crate::fxhash::FastMap<crate::semantic::SymbolId, (NodeId, NodeId)> = Default::default();
    for &n in &tree.order {
        let Some(list) = parent[n.index()] else { continue };
        let body = match ast[list].kind {
            NodeKind::Program(_) => true,
            NodeKind::Block(_) => parent[list.index()].is_some_and(|p| matches!(ast[p].kind, NodeKind::Function { .. })),
            _ => false,
        };
        if !body {
            continue;
        }
        let (name, value) = match ast[n].kind {
            NodeKind::Function { name: Some(name), .. } if ast[n].has(flags::DECL) => (name, n),
            NodeKind::VarDecl { kind: VarKind::Var | VarKind::Let | VarKind::Const, decls } => {
                let [declarator] = *ast.list(decls) else { continue };
                let NodeKind::VarDeclarator { target, init: Some(init) } = ast[declarator].kind else { continue };
                if !matches!(ast[target].kind, NodeKind::BindingIdent(_)) || !(matches!(ast[init].kind, NodeKind::Function { name: None, .. } | NodeKind::Object(_) | NodeKind::Array(_) | NodeKind::Regex) || matches!(ast[init].kind, NodeKind::Str(_) | NodeKind::Template { .. })) || ast[init].has(flags::PARENTHESIZED) {
                    continue;
                }
                (target, init)
            }
            _ => continue,
        };
        let Some(sym) = sem.symbol_of(name) else { continue };
        let symbol = sem.symbol(sym);
        let written = if value == n { 0 } else { 1 };
        let global = symbol.scope == root && sem.scope(root).kind != ScopeKind::Module;
        let elsewhere = symbol.scope == root && shared_top.is_some_and(|top| !top.own.contains(ast.atom(symbol.name)));
        if symbol.reads != 1 || symbol.writes != written || global || elsewhere || symbol.kind == SymbolKind::Import || symbol.flags & (symbol_flags::DYNAMIC | symbol_flags::EXPORTED) != 0 || sem.scope(symbol.scope).flags & scope_flags::HAS_EVAL != 0 {
            continue;
        }
        if value != n && !inert(ast, sem, tree, value, ast[n].span.start) {
            continue;
        }
        found.insert(sym, (n, value));
    }
    let mut out = Vec::new();
    if found.is_empty() {
        return out;
    }
    let mut scopes = NameScopes::default();
    let mut free_of: crate::fxhash::FastMap<NodeId, Vec<Free>> = Default::default();
    // A name declared twice (`function f(){} function f(){}`, `var a; var a = []`) stays: which declaration counts is not looked at.
    let mut declared: crate::fxhash::FastSet<crate::semantic::SymbolId> = Default::default();
    for &n in &tree.order {
        if matches!(ast[n].kind, NodeKind::BindingIdent(_)) {
            if let Some(sym) = sem.symbol_of(n) {
                if found.contains_key(&sym) && !declared.insert(sym) {
                    found.remove(&sym);
                }
            }
        }
    }
    for &usage in &tree.order {
        if !matches!(ast[usage].kind, NodeKind::Ident(_)) || ast[usage].has(flags::PARENTHESIZED) {
            continue;
        }
        let Some(sym) = sem.symbol_of(usage) else { continue };
        let Some(&(decl, value)) = found.get(&sym) else { continue };
        let Some(holder) = parent[usage.index()] else { continue };
        // A function that is called there and nowhere else is written where it is called, however deep that is: making it where it
        // is called runs nothing, and nothing can tell the closures of two calls apart, as nothing else holds it.
        if value == decl && matches!(ast[holder].kind, NodeKind::Call { callee, .. } if callee == usage) && !ast[holder].has(flags::OPTIONAL) {
            if called_in_place(ast, parent, decl, holder) {
                let here = scope_at(sem, parent, usage, &mut scopes);
                let free = free_names(ast, sem, decl, &scopes);
                // What the names mean where it is written.
                if free.iter().all(|&(name, sym, _)| sem.lookup(here, name) == sym) {
                    free_of.insert(decl, free);
                    out.push((decl, value, usage));
                }
            }
            continue;
        }
        if ast[usage].span.start < ast[decl].span.end {
            continue;
        }
        // Where a function, an object or an array may stand as it is written. None of these places begins a statement.
        match ast[holder].kind {
            NodeKind::Call { callee, .. } | NodeKind::New { callee, .. } if callee == usage => continue,
            NodeKind::Call { .. } | NodeKind::New { .. } | NodeKind::Array(_) | NodeKind::Return(_) | NodeKind::Throw(_) => (),
            NodeKind::VarDeclarator { init: Some(i), .. } if i == usage => (),
            NodeKind::Assign { value: v, .. } if v == usage => (),
            NodeKind::Conditional { cons, alt, .. } if (cons == usage || alt == usage) => (),
            // An arrow function needs parentheses as an operand.
            NodeKind::Binary { right, .. } if right == usage && !ast[value].has(flags::ARROW) => (),
            // `{a}` is a shorthand: its one token is the key too, and `{__proto__:x}` would set the prototype where `{__proto__}` does not.
            NodeKind::Property { key, value: v, .. } if v == usage && (ast[key].span.start != ast[usage].span.start || !matches!(ast[usage].kind, NodeKind::Ident(a) if ast.atom(a) == "__proto__")) => (),
            _ => continue,
        }
        let list = parent[decl.index()];
        let mut up = holder;
        let once = loop {
            if Some(up) == list {
                break true;
            }
            if matches!(ast[up].kind, NodeKind::Function { .. } | NodeKind::Class { .. } | NodeKind::Block(_) | NodeKind::Switch { .. } | NodeKind::Catch { .. } | NodeKind::For { .. } | NodeKind::ForIn { .. } | NodeKind::ForOf { .. } | NodeKind::While { .. } | NodeKind::DoWhile { .. }) {
                break false;
            }
            let Some(next) = parent[up.index()] else { break false };
            up = next;
        };
        if once {
            out.push((decl, value, usage));
        }
    }
    // Two functions that are each called in the other would be written in each other.
    let mut next: crate::fxhash::FastMap<NodeId, NodeId> = Default::default();
    let called: crate::fxhash::FastSet<NodeId> = out.iter().filter(|&&(d, v, _)| d == v).map(|&(d, _, _)| d).collect();
    for &(d, v, usage) in &out {
        if d != v {
            continue;
        }
        let mut up = parent[usage.index()];
        while let Some(p) = up {
            if called.contains(&p) {
                next.insert(d, p);
                break;
            }
            up = parent[p.index()];
        }
    }
    // Each is written in one other at most, so a walk outward ends or comes to where a walk was: a circle, when that was this one.
    let mut cyclic: crate::fxhash::FastSet<NodeId> = Default::default();
    let mut walked: crate::fxhash::FastMap<NodeId, usize> = Default::default();
    for (turn, &start) in next.keys().enumerate() {
        let mut at = start;
        let met = loop {
            match walked.get(&at) {
                Some(&t) => break t == turn,
                None => walked.insert(at, turn),
            };
            match next.get(&at) {
                Some(&n) => at = n,
                None => break false,
            }
        };
        while met && cyclic.insert(at) {
            at = next[&at];
        }
    }
    out.retain(|(d, _, _)| !cyclic.contains(d));
    // What a function holds that is written in it (called there) is written where it is, so the names of those mean the same there as well.
    // A name that no inner scope declares means the same everywhere.
    let mut inner: crate::fxhash::FastSet<crate::ast::Atom> = Default::default();
    if !next.is_empty() {
        inner.extend(sem.symbols().filter(|(_, s)| s.scope != sem.root_scope()).map(|(_, s)| s.name));
    }
    let usage_of: crate::fxhash::FastMap<NodeId, NodeId> = out.iter().filter(|&&(d, v, _)| d == v).map(|&(d, _, usage)| (d, usage)).collect();
    let mut scope_of_usage: crate::fxhash::FastMap<NodeId, crate::semantic::ScopeId> = Default::default();
    let mut bad: crate::fxhash::FastSet<NodeId> = Default::default();
    for &m in next.keys().filter(|m| !cyclic.contains(m)) {
        for &(name, sym, _) in free_of.get(&m).into_iter().flatten() {
            if !inner.contains(&name) && sem.lookup(sem.root_scope(), name) == sym {
                continue;
            }
            // The functions that hold the declaration of the name, and those these are written in: what is written in one of them has the name with it.
            let mut with_it: crate::fxhash::FastSet<NodeId> = Default::default();
            let declared = sym.and_then(|s| sem.symbol(s).decl);
            for holder in std::iter::successors(declared, |n| parent[n.index()]).filter(|n| called.contains(n)) {
                let mut at = Some(holder);
                while let Some(n) = at.filter(|&n| with_it.insert(n)) {
                    at = next.get(&n).copied();
                }
            }
            let mut around = next.get(&m).copied();
            while let Some(d) = around.filter(|d| !cyclic.contains(d) && !with_it.contains(d)) {
                around = next.get(&d).copied();
                let Some(&usage) = usage_of.get(&d).filter(|_| !bad.contains(&d)) else { continue };
                let here = *scope_of_usage.entry(d).or_insert_with(|| scope_at(sem, parent, usage, &mut scopes));
                if sem.lookup(here, name) != sym {
                    bad.insert(d);
                }
            }
        }
    }
    out.retain(|(d, _, _)| !bad.contains(d));
    out
}

/// The scope each node that makes one stands for, and the references of names that mean a global: built when the first function asks.
#[derive(Default)]
struct NameScopes {
    scope_of: Option<crate::fxhash::FastMap<NodeId, crate::semantic::ScopeId>>,
    global: crate::fxhash::FastSet<NodeId>,
}

/// The scope that holds `node`: the innermost one made by it or by what it is in.
fn scope_at(sem: &Semantic, parent: &[Option<NodeId>], node: NodeId, cache: &mut NameScopes) -> crate::semantic::ScopeId {
    if cache.scope_of.is_none() {
        let mut map: crate::fxhash::FastMap<NodeId, crate::semantic::ScopeId> = Default::default();
        for (id, scope) in sem.scopes() {
            if let Some(n) = scope.node {
                // Inner scopes come after the outer ones that stand for the same node: the innermost wins.
                map.insert(n, id);
            }
        }
        cache.scope_of = Some(map);
        cache.global = sem.unresolved().iter().copied().collect();
    }
    let scope_of = cache.scope_of.as_ref().expect("built");
    let mut up = parent[node.index()];
    loop {
        match up {
            Some(n) => match scope_of.get(&n) {
                Some(&s) => return s,
                None => up = parent[n.index()],
            },
            None => return sem.root_scope(),
        }
    }
}

/// What a name the function at `decl` uses from outside stands for: the name, its symbol (`None` for a global), and where that was declared.
type Free = (crate::ast::Atom, Option<crate::semantic::SymbolId>, u32);

fn free_names(ast: &Ast, sem: &Semantic, decl: NodeId, cache: &NameScopes) -> Vec<Free> {
    let inside = |at: u32| at >= ast[decl].span.start && at < ast[decl].span.end;
    let mut out = Vec::new();
    // The functions (not arrows) inside, by their span: `arguments` in one of them is its own, not a name from outside.
    let mut own_arguments: Vec<(u32, u32)> = Vec::new();
    let mut stack = vec![decl];
    while let Some(n) = stack.pop() {
        if n != decl && matches!(ast[n].kind, NodeKind::Function { .. }) && !ast[n].has(flags::ARROW) {
            own_arguments.push((ast[n].span.start, ast[n].span.end));
        }
        if let NodeKind::Ident(name) = ast[n].kind {
            if ast.atom(name) == "arguments" && own_arguments.iter().any(|&(a, b)| ast[n].span.start >= a && ast[n].span.end <= b) {
                continue;
            }
            match sem.symbol_of(n) {
                Some(sym) => {
                    let at = sem.symbol(sym).decl.map_or(u32::MAX, |d| ast[d].span.start);
                    if !inside(at) {
                        out.push((name, Some(sym), at));
                    }
                }
                None if cache.global.contains(&n) => out.push((name, None, u32::MAX)),
                None => {}
            }
        }
        ast.for_each_child(n, |c| stack.push(c));
    }
    out
}

/// A call of a function that is only `return` of a value: the call is that value, with the arguments where the parameters were
/// (`(function (a, b) { return f(a, b, 1) })(x, y)` is `f(x, y, 1)`). An argument is a name that still has the same value where the parameter is
/// read, a `this`, or a value that is read once, before anything could notice that it was not evaluated yet.
pub(crate) struct Collapse {
    pub call: NodeId,
    pub value: NodeId,
    /// Where a parameter is read, and the argument name that stands there instead.
    pub uses: Vec<(NodeId, NodeId)>,
    /// The parameters that are read, with the symbols of the arguments.
    pub symbols: Vec<(crate::semantic::SymbolId, crate::semantic::SymbolId)>,
    /// The same for arguments that another piece of the bundle declares, by name.
    pub outer: Vec<(crate::semantic::SymbolId, crate::ast::Atom)>,
    /// Where a parameter is read, and the argument that is written there: a value, or a `this`.
    pub values: Vec<(NodeId, NodeId)>,
    /// Where a parameter is read that the call gives nothing.
    pub missing: Vec<NodeId>,
    /// The function has more to it than a value (`value` is its block): it stays a function, one that is given nothing.
    pub body: bool,
}

pub(crate) fn collapsible_calls(locals: &Locals, relocated: &[(NodeId, NodeId, NodeId)]) -> Vec<Collapse> {
    let (ast, tree) = (locals.ast, locals.tree);
    let (mut out, mut in_place) = (Vec::new(), Vec::new());
    for &call in &tree.order {
        let NodeKind::Call { callee, .. } = ast[call].kind else { continue };
        if matches!(ast[callee].kind, NodeKind::Function { name: None, .. }) {
            in_place.push(call);
            out.extend(collapse_shape(locals, call, callee));
        }
    }
    let _ = locals.in_place.set(in_place);
    // A function that is called once, where it is written (see `single_use_values`).
    for &(decl, value, usage) in relocated {
        let Some(call) = tree.parent[usage.index()] else { continue };
        if decl == value && matches!(ast[call].kind, NodeKind::Call { callee, .. } if callee == usage) {
            out.extend(collapse_shape(locals, call, decl));
        }
    }
    out
}

/// What is evaluated first in an expression, before anything else in it happens.
fn first_evaluated(ast: &Ast, mut n: NodeId) -> NodeId {
    loop {
        n = match ast[n].kind {
            NodeKind::New { callee, .. } | NodeKind::Call { callee, .. } => callee,
            NodeKind::Member { object, .. } => object,
            NodeKind::Binary { left, .. } => left,
            NodeKind::Conditional { test, .. } => test,
            NodeKind::Sequence(list) => ast.list(list)[0],
            _ => return n,
        };
    }
}

/// Whether the `var` declaration `decl` of `name` is in a `catch` that has that name: `catch (e) { { var e = 1 } }` sets the parameter, and a `let`
/// is an error or another name there.
fn sets_caught(ast: &Ast, parent: &[Option<NodeId>], decl: NodeId, name: crate::ast::Atom) -> bool {
    std::iter::successors(parent[decl.index()], |p| parent[p.index()])
        .take_while(|&p| !matches!(ast[p].kind, NodeKind::Function { .. }))
        .any(|p| matches!(ast[p].kind, NodeKind::Catch { param: Some(param), .. } if matches!(ast[param].kind, NodeKind::BindingIdent(other) if other == name)))
}

/// The `var`s in functions that would mean the same as a `let`: each name is declared once, and what reads it comes after that and in the same
/// block (or, for the head of a `for`, in the loop). A function that is declared there may be called before, so none reads it. In a loop a `let` is
/// a new variable each time around, so there it is given a value and no function keeps it.
fn vars_that_are_lets(locals: &Locals) -> crate::fxhash::FastSet<NodeId> {
    use crate::semantic::{SymbolKind, scope_flags, symbol_flags};
    let (ast, sem, tree) = (locals.ast, locals.sem, locals.tree);
    let mut found = crate::fxhash::FastSet::default();
    let (mut vars, mut others) = (Vec::new(), 0);
    for &n in &tree.order {
        match ast[n].kind {
            NodeKind::VarDecl { kind: VarKind::Var, .. } => vars.push(n),
            NodeKind::VarDecl { kind: VarKind::Let | VarKind::Const, .. } => others += 1,
            _ => {}
        }
    }
    // Only where most are `let` already: text that is `var` throughout compresses better as it is.
    if vars.is_empty() || others < vars.len() {
        return found;
    }
    let up = |n: NodeId| tree.parent[n.index()];
    // `named`: where the name is read or written after its declaration; `None` when that is not only in the region given.
    let is_let = |decl: NodeId, named: &mut dyn FnMut(crate::semantic::SymbolId, bool) -> Option<Vec<NodeId>>| -> Option<()> {
        let NodeKind::VarDecl { decls, .. } = ast[decl].kind else { return None };
        let region = up(decl)?;
        let owner = up(region)?;
        let (from, given, body) = match ast[region].kind {
            NodeKind::Block(list) => {
                let body = matches!(ast[owner].kind, NodeKind::Function { .. });
                // `if (a) { var b = 1 }` is shorter without the braces, and in `catch (e) { var e }` the names are two.
                if (!body && ast.list(list).len() == 1) || matches!(ast[owner].kind, NodeKind::Catch { .. }) {
                    return None;
                }
                (0, false, body)
            }
            NodeKind::For { init: Some(d), .. } if d == decl => (0, false, false),
            NodeKind::ForIn { left, body, .. } | NodeKind::ForOf { left, body, .. } if left == decl => (ast[body].span.start, true, false),
            _ => return None,
        };
        // Whether it can run more than once in a call.
        let head = !matches!(ast[region].kind, NodeKind::Block(_));
        let again = head || !body && {
            let mut n = owner;
            loop {
                match ast[n].kind {
                    NodeKind::Function { .. } | NodeKind::Class { .. } | NodeKind::Program(_) => break false,
                    NodeKind::For { .. } | NodeKind::ForIn { .. } | NodeKind::ForOf { .. } | NodeKind::While { .. } | NodeKind::DoWhile { .. } => break true,
                    _ => n = up(n)?,
                }
            }
        };
        for &d in ast.list(decls) {
            let NodeKind::VarDeclarator { target, init } = ast[d].kind else { return None };
            if (given && init.is_some()) || (again && !given && init.is_none()) {
                return None;
            }
            // `var f = function () { f() }`: it has its value when the function is called.
            let made = init.filter(|&i| matches!(ast[i].kind, NodeKind::Function { .. })).map(|i| ast[i].span);
            let mut stack = vec![target];
            while let Some(n) = stack.pop() {
                if let NodeKind::BindingIdent(name) = ast[n].kind {
                    let sym = sem.symbol_of(n)?;
                    let symbol = sem.symbol(sym);
                    let plain = symbol.kind == SymbolKind::Var && symbol.decl == Some(n) && symbol.scope != sem.root_scope();
                    let caught = sets_caught(ast, &tree.parent, decl, name);
                    if !plain || caught || symbol.flags & (symbol_flags::DYNAMIC | symbol_flags::EXPORTED | symbol_flags::DECLARED_AGAIN) != 0 || sem.scope(symbol.scope).flags & scope_flags::HAS_EVAL != 0 || matches!(ast.atom(name), "let" | "arguments") {
                        return None;
                    }
                    for read in named(sym, given || init.is_some())? {
                        let span = ast[read].span;
                        let after = span.start >= from.max(ast[d].span.end) || made.is_some_and(|m| m.start <= span.start && span.end <= m.end);
                        if !after || span.end > ast[region].span.end {
                            return None;
                        }
                        let mut p = up(read)?;
                        while p != region {
                            if matches!(ast[p].kind, NodeKind::Function { .. } | NodeKind::Class { .. }) && (again || ast[p].has(flags::DECL)) {
                                return None;
                            }
                            p = up(p)?;
                        }
                    }
                }
                if !matches!(ast[n].kind, NodeKind::Function { .. }) {
                    ast.for_each_child(n, |c| stack.push(c));
                }
            }
        }
        Some(())
    };
    // First without a look at the reads. Then the blocks that hold what is left are searched for them, each once: they are little of the text.
    let mut number = vec![0u32; sem.symbols().count()];
    let mut count = 0;
    let likely: Vec<NodeId> = vars
        .iter()
        .copied()
        .filter(|&decl| {
            let mut names = Vec::new();
            let fine = is_let(decl, &mut |sym, _| {
                names.push(sym);
                Some(Vec::new())
            });
            if fine.is_some() {
                for sym in names {
                    count += 1;
                    number[sym.index()] = count;
                }
            }
            fine.is_some()
        })
        .collect();
    let mut places: Vec<(Vec<NodeId>, u32, u32)> = vec![Default::default(); count as usize + 1];
    let mut searched = 0;
    // In the order of the text, so a block comes before those in it.
    let mut regions: Vec<NodeId> = likely.iter().filter_map(|&decl| up(decl)).collect();
    regions.sort_by_key(|&r| (ast[r].span.start, std::cmp::Reverse(ast[r].span.end)));
    for region in regions {
        if ast[region].span.start < searched {
            continue;
        }
        searched = ast[region].span.end;
        let mut stack = vec![region];
        while let Some(n) = stack.pop() {
            if matches!(ast[n].kind, NodeKind::Ident(_)) {
                if let Some(sym) = sem.symbol_of(n).filter(|s| number[s.index()] != 0) {
                    let (nodes, reads, writes) = &mut places[number[sym.index()] as usize];
                    let assigned = ast[n].has(flags::ASSIGNED);
                    nodes.push(n);
                    *reads += (!assigned || ast[n].has(flags::READ_ALSO)) as u32;
                    *writes += assigned as u32;
                }
            }
            ast.for_each_child(n, |c| stack.push(c));
        }
    }
    found.extend(likely.into_iter().filter(|&decl| {
        let all = |sym: crate::semantic::SymbolId, given: bool| {
            let (nodes, reads, writes) = std::mem::take(&mut places[number[sym.index()] as usize]);
            (sem.symbol(sym).reads == reads && sem.symbol(sym).writes == writes + given as u32).then_some(nodes)
        };
        is_let(decl, &mut { all }).is_some()
    }));
    // One that is joined to a `var` beside it, or stands in the head of the loop after it, is shorter as it is.
    loop {
        let split: Vec<NodeId> = vars.iter().copied().filter(|&decl| found.contains(&decl)).filter(|&decl| {
            let Some(region) = up(decl) else { return false };
            let NodeKind::Block(list) = ast[region].kind else { return false };
            let list = ast.list(list);
            let Some(at) = list.iter().position(|&s| s == decl) else { return false };
            let var = |s: &NodeId| matches!(ast[*s].kind, NodeKind::VarDecl { kind: VarKind::Var, .. }) && !found.contains(s);
            let next = list.get(at + 1);
            let head = next.is_some_and(|&s| match ast[s].kind {
                NodeKind::While { .. } => true,
                NodeKind::For { init, .. } => init.is_none_or(|i| var(&i)),
                _ => false,
            });
            head || next.is_some_and(var) || at > 0 && var(&list[at - 1])
        }).collect();
        if split.is_empty() {
            break;
        }
        for decl in split {
            found.remove(&decl);
        }
    }
    found
}

/// Whether something may read the value of the expression `n`: it is not all of a statement, nor a part of one whose value goes nowhere.
fn result_read(ast: &Ast, tree: &Walk, mut n: NodeId) -> bool {
    while let Some(p) = tree.parent[n.index()] {
        match ast[p].kind {
            NodeKind::ExprStmt(_) => return ast[p].has(flags::DIRECTIVE),
            NodeKind::Sequence(list) if ast.list(list).last() != Some(&n) => return false,
            NodeKind::Sequence(_) => {}
            NodeKind::Binary { op: crate::ast::BinOp::LogAnd | crate::ast::BinOp::LogOr | crate::ast::BinOp::Nullish, right, .. } if right == n => {}
            NodeKind::Conditional { cons, alt, .. } if cons == n || alt == n => {}
            _ => return true,
        }
        n = p;
    }
    true
}

/// `call` calls `func`: whether the call is its value, and what stands for what.
pub(crate) fn collapse_shape(locals: &Locals, call: NodeId, func: NodeId) -> Option<Collapse> {
    use crate::semantic::{SymbolKind, scope_flags, symbol_flags};
    let (ast, sem, tree) = (locals.ast, locals.sem, locals.tree);
    let NodeKind::Call { args, .. } = ast[call].kind else { return None };
    let NodeKind::Function { params, body, .. } = ast[func].kind else { return None };
    if ast[call].has(flags::OPTIONAL) || ast[func].has(flags::ASYNC) || ast[func].has(flags::GENERATOR) {
        return None;
    }
    let (value, whole) = if ast[func].has(flags::EXPR_BODY) {
        (body, false)
    } else {
        let NodeKind::Block(list) = ast[body].kind else { return None };
        match *ast.list(list) {
            [only] if matches!(ast[only].kind, NodeKind::Return(Some(_))) => {
                let NodeKind::Return(Some(value)) = ast[only].kind else { unreachable!() };
                (value, false)
            }
            // `a && (() => { b() })()` is `a && b()` where nothing reads what the call gives, which is nothing.
            [only] if matches!(ast[only].kind, NodeKind::ExprStmt(_)) && !ast[only].has(flags::DIRECTIVE) && !result_read(ast, tree, call) => {
                let NodeKind::ExprStmt(value) = ast[only].kind else { unreachable!() };
                (value, false)
            }
            _ => (body, true),
        }
    };
    let (params, args) = (ast.list(params), ast.list(args));
    if args.len() > params.len() || (whole && params.is_empty()) {
        return None;
    }
    // Nothing in the value may mean something else where the call stands. (A function in it may have a name that is the argument's: the naming
    // sees the argument read in there.) Each read goes with whether a function in the value holds it.
    let mut stack = vec![(value, false)];
    let mut reads: Vec<(NodeId, crate::semantic::SymbolId, bool)> = Vec::new();
    if whole {
        // A long body is not walked for each call: what its parameters are read by is looked up. First what tells most calls apart.
        let simple = |&arg: &NodeId| matches!(ast[arg].kind, NodeKind::Ident(_) | NodeKind::This | NodeKind::Num(_) | NodeKind::Str(_) | NodeKind::Null | NodeKind::Bool(_));
        let own = |&param: &NodeId| sem.symbol_of(param).filter(|&s| matches!(ast[param].kind, NodeKind::BindingIdent(_)) && sem.symbol(s).writes == 0);
        if !args.iter().all(simple) || !params.iter().all(|p| own(p).is_some()) {
            return None;
        }
        let scope = sem.symbol(own(&params[0])?).scope;
        if sem.scope(scope).flags & scope_flags::HAS_EVAL != 0 || locals.with_arguments().contains(&scope) {
            return None;
        }
        let index = locals.reads();
        for sym in params.iter().filter_map(own) {
            for &n in index.of(sym) {
                let mut up = tree.parent[n.index()];
                while up.is_some_and(|p| p != func && !matches!(ast[p].kind, NodeKind::Function { .. } | NodeKind::Class { .. })) {
                    up = up.and_then(|p| tree.parent[p.index()]);
                }
                reads.push((n, sym, up != Some(func)));
            }
        }
        stack.clear();
    }
    while let Some((n, inner)) = stack.pop() {
        match ast[n].kind {
            NodeKind::Class { .. } | NodeKind::This | NodeKind::Super | NodeKind::NewTarget | NodeKind::Yield(_) | NodeKind::Await(_) if !whole => return None,
            NodeKind::Ident(a) => {
                if matches!(ast.atom(a), "arguments" | "eval") {
                    return None;
                }
                if let Some(sym) = sem.symbol_of(n) {
                    reads.push((n, sym, inner));
                }
            }
            _ => {}
        }
        let inner = inner || matches!(ast[n].kind, NodeKind::Function { .. } | NodeKind::Class { .. });
        ast.for_each_child(n, |c| stack.push((c, inner)));
    }
    // A read that is itself an argument of a function written there may be read later, by a function in that one.
    let handed_on = |n: NodeId| {
        tree.parent[n.index()].is_some_and(|p| match ast[p].kind {
            NodeKind::Call { callee, .. } if callee != n => match ast[callee].kind {
                // Only a function that is declared, or the value of a variable, is written where it is called: see `single_use_values`.
                NodeKind::Ident(_) => sem.symbol_of(callee).is_some_and(|s| {
                    let symbol = sem.symbol(s);
                    symbol.reads == 1
                        && symbol.kind != SymbolKind::Import
                        && symbol.decl.and_then(|d| tree.parent[d.index()]).is_none_or(|d| !matches!(ast[d].kind, NodeKind::VarDeclarator { init: Some(init), .. } if !matches!(ast[init].kind, NodeKind::Function { .. })))
                }),
                NodeKind::Member { .. } => false,
                _ => true,
            },
            _ => false,
        })
    };
    let mut found = Collapse { call, value, uses: Vec::new(), symbols: Vec::new(), outer: Vec::new(), values: Vec::new(), missing: Vec::new(), body: whole };
    // The argument that is evaluated later than it was, and whether every other one keeps its value whatever that one does.
    let (mut late, mut all_steady) = (None, true);
    for (i, &param) in params.iter().enumerate() {
        let NodeKind::BindingIdent(_) = ast[param].kind else { return None };
        let psym = sem.symbol_of(param)?;
        let symbol = sem.symbol(psym);
        if symbol.writes != 0 || symbol.flags & (symbol_flags::DYNAMIC | symbol_flags::EXPORTED) != 0 {
            return None;
        }
        let here: Vec<(NodeId, bool)> = reads.iter().filter(|&&(_, s, _)| s == psym).map(|&(n, _, inner)| (n, inner)).collect();
        // `const self = param`: the name stands for the parameter wherever it is read, which only another name can take the place of.
        let renamed = here.iter().any(|&(n, _)| tree.parent[n.index()].is_some_and(|p| matches!(ast[p].kind, NodeKind::VarDeclarator { .. })));
        let Some(&arg) = args.get(i) else {
            if renamed || here.iter().any(|&(n, _)| handed_on(n)) {
                return None;
            }
            found.missing.extend(here.into_iter().map(|(n, _)| n));
            continue;
        };
        let literal = matches!(ast[arg].kind, NodeKind::Num(_) | NodeKind::Str(_) | NodeKind::Null | NodeKind::Bool(_));
        if here.is_empty() {
            // A name that is not read is still evaluated by the call (a name not yet declared throws, which a parameter in front of it is not).
            let has_value = matches!(ast[arg].kind, NodeKind::Ident(_))
                && sem.symbol_of(arg).map(|s| sem.symbol(s)).is_some_and(|s| s.kind == SymbolKind::Param && s.flags & symbol_flags::DYNAMIC == 0 && s.decl.is_some_and(|d| ast[d].span.end <= ast[call].span.start));
            if literal || has_value || matches!(ast[arg].kind, NodeKind::This) {
                continue;
            }
            return None;
        }
        if ast[arg].has(flags::PARENTHESIZED) {
            return None;
        }
        // Read once, in the value itself, and by nothing that keeps it for later.
        let once = here.len() == 1 && !here[0].1 && !handed_on(here[0].0);
        match ast[arg].kind {
            NodeKind::Ident(name) => {
                let at_once = once && first_evaluated(ast, value) == here[0].0 && ast.atom(name) != "eval";
                let Some(asym) = sem.symbol_of(arg) else {
                    // One that may not have its value yet is read at the same moment when the value begins with it.
                    if !locals.shared_top.is_some_and(|top| top.naming && (at_once || top.settled.contains(ast.atom(name)))) {
                        return None;
                    }
                    all_steady &= !at_once;
                    found.uses.extend(here.into_iter().map(|(n, _)| (n, arg)));
                    found.outer.push((psym, name));
                    continue;
                };
                let target = sem.symbol(asym);
                if target.flags & (symbol_flags::DYNAMIC | symbol_flags::EXPORTED) != 0 || sem.scope(target.scope).flags & scope_flags::HAS_EVAL != 0 || asym == psym {
                    return None;
                }
                // One that is declared further on has no value yet: giving it to the function throws, before the value does anything.
                let lexical = matches!(target.kind, SymbolKind::Let | SymbolKind::Const | SymbolKind::Class);
                if lexical && !at_once && target.scope != sem.root_scope() && target.decl.is_some_and(|d| ast[d].span.start > ast[call].span.start) {
                    return None;
                }
                // A name that nothing assigns, and that no other rewrite takes the value of (a name that is read once is moved or inlined).
                let steady = match target.kind {
                    SymbolKind::Param => target.writes == 0 && !locals.with_arguments().contains(&target.scope),
                    SymbolKind::Const => target.writes <= 1 && target.reads >= 2,
                    SymbolKind::Import | SymbolKind::Function | SymbolKind::LexicalFunction => target.writes == 0 && target.reads >= 2,
                    SymbolKind::Class => target.writes == 0,
                    _ => false,
                };
                if !steady {
                    // What a call gives to a name of the top level stays where it is: only what is declared beside a read moves to it.
                    let stays = target.reads >= 2 || target.scope == sem.root_scope() && target.decl.and_then(|d| tree.parent[d.index()]).is_some_and(|d| matches!(ast[d].kind, NodeKind::VarDeclarator { init: Some(init), .. } if matches!(ast[init].kind, NodeKind::Call { .. } | NodeKind::New { .. })) && !same_function(ast, tree, d, call));
                    let plain = matches!(target.kind, SymbolKind::Var | SymbolKind::Let | SymbolKind::Const | SymbolKind::Param);
                    let kept = target.reads >= 2 && here.iter().all(|&(n, inner)| !inner && !handed_on(n)) && locals.untouched(asym);
                    if renamed || !(plain && stays && (at_once || kept)) {
                        return None;
                    }
                    all_steady = false;
                }
                found.uses.extend(here.into_iter().map(|(n, _)| (n, arg)));
                found.symbols.push((psym, asym));
            }
            // It is the same in the value, and in the arrow functions of the value.
            NodeKind::This => {
                if renamed || here.iter().any(|&(n, inner)| inner || handed_on(n)) {
                    return None;
                }
                found.values.extend(here.into_iter().map(|(n, _)| (n, arg)));
            }
            _ if literal && once && !renamed => found.values.push((here[0].0, arg)),
            NodeKind::Spread(_) | NodeKind::Sequence(_) | NodeKind::Assign { .. } | NodeKind::Yield(_) | NodeKind::Await(_) | NodeKind::Class { .. } => return None,
            _ if once && late.is_none() && !whole => {
                late = Some((psym, arg));
                found.values.push((here[0].0, arg));
            }
            _ => return None,
        }
    }
    if let Some((psym, arg)) = late {
        if !all_steady || !locals.reads_first(value, psym, arg, call) {
            return None;
        }
    }
    Some(found)
}

/// Whether the two nodes are in one function.
fn same_function(ast: &Ast, tree: &Walk, a: NodeId, b: NodeId) -> bool {
    let holder = |mut n: NodeId| loop {
        n = tree.parent[n.index()]?;
        if matches!(ast[n].kind, NodeKind::Function { .. } | NodeKind::Class { .. } | NodeKind::StaticBlock(_)) {
            return Some(n);
        }
    };
    holder(a) == holder(b)
}

/// Whether the function declared at `decl` may be written where `call` calls it: the call is not inside the function, and no `with`, `eval` or
/// `new` stands in the way (what a name means, or what a callee is, would change).
fn called_in_place(ast: &Ast, parent: &[Option<NodeId>], decl: NodeId, call: NodeId) -> bool {
    let mut cur = call;
    while let Some(p) = parent[cur.index()] {
        match ast[p].kind {
            NodeKind::With { .. } => return false,
            NodeKind::New { callee, .. } if callee == cur => return false,
            _ => {}
        }
        if p == decl {
            return false;
        }
        cur = p;
    }
    true
}

/// Whether making the value of `n` runs nothing and gives the same wherever after `before` it is made.
fn inert(ast: &Ast, sem: &Semantic, tree: &Walk, n: NodeId, before: u32) -> bool {
    use crate::semantic::{SymbolKind, symbol_flags};
    match ast[n].kind {
        NodeKind::Num(_) | NodeKind::BigInt(_) | NodeKind::Str(_) | NodeKind::Bool(_) | NodeKind::Null | NodeKind::Regex | NodeKind::Function { .. } => true,
        NodeKind::Template { exprs, .. } => ast.list(exprs).is_empty(),
        NodeKind::Unary { op: crate::ast::UnaryOp::Neg | crate::ast::UnaryOp::Void, arg } => matches!(ast[arg].kind, NodeKind::Num(_)),
        NodeKind::Array(items) => ast.list(items).iter().all(|&i| inert(ast, sem, tree, i, before)),
        NodeKind::Object(properties) => ast.list(properties).iter().all(|&p| match ast[p].kind {
            NodeKind::Property { key, value, .. } => !ast[p].has(flags::COMPUTED) && !ast[key].has(flags::COMPUTED) && inert(ast, sem, tree, value, before),
            _ => false,
        }),
        NodeKind::Ident(_) => {
            let Some(s) = sem.symbol_of(n) else { return false };
            let symbol = sem.symbol(s);
            if symbol.flags & symbol_flags::DYNAMIC != 0 {
                return false;
            }
            match symbol.kind {
                SymbolKind::Function | SymbolKind::LexicalFunction => symbol.writes == 0,
                // Written once, by its own declaration's value, which is there before the moved one is; a `case` can be entered past
                // it. An import is a live binding, which its module can change.
                SymbolKind::Var | SymbolKind::Let | SymbolKind::Const => {
                    let Some(target) = symbol.decl else { return false };
                    let Some(declarator) = tree.parent[target.index()] else { return false };
                    let NodeKind::VarDeclarator { target: t, init: Some(_) } = ast[declarator].kind else { return false };
                    let holder = tree.parent[declarator.index()].and_then(|statement| tree.parent[statement.index()]);
                    symbol.writes == 1 && t == target && ast[declarator].span.end <= before && holder.is_some_and(|o| !matches!(ast[o].kind, NodeKind::Case { .. }))
                }
                _ => false,
            }
        }
        _ => false,
    }
}

/// Whether nothing after the statement `s` in its list can run: it leaves, it is a block with a statement that does, or it is an `if`
/// that leaves whichever branch its condition picks.
fn never_goes_on(ast: &Ast, sem: &Semantic, defines: &crate::define::Defines, s: NodeId) -> bool {
    let leaves = |s: NodeId| never_goes_on(ast, sem, defines, s);
    match ast[s].kind {
        NodeKind::Return(_) | NodeKind::Throw(_) | NodeKind::Break(_) | NodeKind::Continue(_) => true,
        NodeKind::Block(list) => ast.list(list).iter().any(|&item| leaves(item)),
        NodeKind::If { test, cons, alt } => match defines.eval(ast, sem, test).map(|v| v.truthy()) {
            Some(true) => leaves(cons),
            Some(false) => alt.is_some_and(leaves),
            None => alt.is_some_and(|alt| leaves(cons) && leaves(alt)),
        },
        _ => false,
    }
}

/// The statements of a list in a function that never run and can be left out: those after one that never goes on, but for the ones that
/// declare a name that is mentioned in what stays (a function that is called before, a `var` used elsewhere).
pub(crate) fn unreachable_statements(ast: &Ast, sem: &Semantic, defines: &crate::define::Defines, list: &[NodeId]) -> Vec<NodeId> {
    let Some(at) = list.iter().position(|&s| never_goes_on(ast, sem, defines, s)) else { return Vec::new() };
    let mut gone: Vec<NodeId> = list[at + 1..].to_vec();
    if gone.is_empty() {
        return gone;
    }
    let mut names: Vec<Option<Vec<crate::semantic::SymbolId>>> = gone.iter().map(|&s| declared_by(ast, sem, s)).collect();
    // A statement that stays may mention names of others, which then stay as well.
    loop {
        let mut stays: Vec<bool> = names.iter().map(Option::is_none).collect();
        let mut inside: crate::fxhash::FastMap<crate::semantic::SymbolId, (u32, u32)> = Default::default();
        for (&s, _) in gone.iter().zip(&stays).filter(|(_, stay)| !**stay) {
            count_mentions(ast, sem, s, &mut inside);
        }
        for (stay, names) in stays.iter_mut().zip(&names) {
            *stay |= names.iter().flatten().any(|&name| {
                let (symbol, &(reads, writes)) = (sem.symbol(name), inside.get(&name).unwrap_or(&(0, 0)));
                symbol.reads > reads || symbol.writes > writes
            });
        }
        if !stays.contains(&true) {
            return gone;
        }
        let mut stay = stays.iter();
        gone.retain(|_| !*stay.next().expect("one for each"));
        let mut stay = stays.iter();
        names.retain(|_| !*stay.next().expect("one for each"));
    }
}

/// Counts the reads and the writes of every name in `root`, the values its declarations give included, closures in it too.
fn count_mentions(ast: &Ast, sem: &Semantic, root: NodeId, counts: &mut crate::fxhash::FastMap<crate::semantic::SymbolId, (u32, u32)>) {
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        match ast[n].kind {
            NodeKind::Ident(_) => {
                if let Some(name) = sem.symbol_of(n) {
                    let count = counts.entry(name).or_default();
                    let assigned = ast[n].has(flags::ASSIGNED);
                    count.0 += (!assigned || ast[n].has(flags::READ_ALSO)) as u32;
                    count.1 += assigned as u32;
                }
            }
            NodeKind::VarDeclarator { target, init: Some(_) } => {
                let mut bound = Vec::new();
                crate::semantic::binding_idents(ast, target, &mut bound);
                for name in bound.into_iter().filter_map(|b| sem.symbol_of(b)) {
                    counts.entry(name).or_default().1 += 1;
                }
            }
            _ => {}
        }
        ast.for_each_child(n, |c| stack.push(c));
    }
}

/// The names that a statement of a list declares for what is around it. `None` when it has to stay whoever mentions them.
fn declared_by(ast: &Ast, sem: &Semantic, s: NodeId) -> Option<Vec<crate::semantic::SymbolId>> {
    use crate::semantic::{ScopeKind, SymbolKind, scope_flags, symbol_flags};
    let mut bound = Vec::new();
    let mut inside = vec![s];
    match ast[s].kind {
        // It is there from the start, and mostly after the `return` because it is called before. Looking for that in all of what such functions hold
        // would cost more than the rest of the step does.
        NodeKind::Function { .. } if ast[s].has(flags::DECL) => return None,
        NodeKind::VarDecl { kind, decls } if kind != VarKind::Var => {
            for &d in ast.list(decls) {
                let NodeKind::VarDeclarator { target, .. } = ast[d].kind else { return None };
                crate::semantic::binding_idents(ast, target, &mut bound);
            }
        }
        NodeKind::Class { name, .. } if ast[s].has(flags::DECL) => bound.extend(name),
        _ => {}
    }
    let lexical = bound.len();
    while let Some(n) = inside.pop() {
        match ast[n].kind {
            NodeKind::VarDecl { kind: VarKind::Var, decls } => {
                for &d in ast.list(decls) {
                    let NodeKind::VarDeclarator { target, .. } = ast[d].kind else { return None };
                    crate::semantic::binding_idents(ast, target, &mut bound);
                }
            }
            // In sloppy code a function in a block is also a `var` of the function around it.
            NodeKind::Function { .. } if ast[n].has(flags::DECL) => return None,
            NodeKind::Function { .. } | NodeKind::StaticBlock(_) => continue,
            _ => {}
        }
        ast.for_each_child(n, |c| inside.push(c));
    }
    let root = sem.root_scope();
    let mut names = Vec::with_capacity(bound.len());
    for (k, &binding) in bound.iter().enumerate() {
        let name = sem.symbol_of(binding)?;
        let symbol = sem.symbol(name);
        let fits = if k < lexical {
            matches!(symbol.kind, SymbolKind::Let | SymbolKind::Const | SymbolKind::Class)
        } else {
            symbol.kind == SymbolKind::Var
        };
        let global = symbol.scope == root && sem.scope(root).kind != ScopeKind::Module;
        if !fits || global || symbol.flags & (symbol_flags::DYNAMIC | symbol_flags::EXPORTED) != 0 || sem.scope(symbol.scope).flags & scope_flags::HAS_EVAL != 0 {
            return None;
        }
        names.push(name);
    }
    Some(names)
}

/// The items of a comma sequence that is all of a `return`, `throw` or expression statement and that do nothing: a value that is known
/// without running anything, whose result the sequence throws away. (A callee such as `(0, o.f)` needs its sequence, and the first item of
/// a statement keeps what follows from starting it with `{`.)
pub(crate) fn idle_items(ast: &Ast, sem: &Semantic, defines: &crate::define::Defines, statement: NodeId) -> (Option<NodeId>, Vec<NodeId>) {
    let (value, from) = match ast[statement].kind {
        NodeKind::Return(Some(value)) | NodeKind::Throw(value) => (value, 0),
        NodeKind::ExprStmt(value) => (value, 1),
        _ => return (None, Vec::new()),
    };
    let NodeKind::Sequence(list) = ast[value].kind else { return (None, Vec::new()) };
    let items = ast.list(list);
    let Some((_, before)) = items.split_last() else { return (None, Vec::new()) };
    let idle = before.iter().skip(from).copied().filter(|&item| !ast[item].has(flags::PARENTHESIZED) && defines.eval(ast, sem, item).is_some()).collect();
    (Some(value), idle)
}

/// Declarations `const name = 5;` (a number or a string) of a name that is read once, after the declaration, and never assigned: the declarator
/// by the node that reads it. The reader is written as the literal and the declarator is left out.
///
/// `shared_top`: the text is a piece of a bundle, so what it declares at its top level may be read by the other pieces, and the one read
/// this text holds is not all of them. Such names are left alone, except those it lists: names no other piece declares or reads.
pub(crate) fn inlinable_constants(ast: &Ast, sem: &Semantic, tree: &Walk, shared_top: Option<&Outside>) -> crate::fxhash::FastMap<NodeId, Vec<NodeId>> {
    use crate::semantic::{ScopeKind, SymbolKind, scope_flags, symbol_flags};
    let (parent, order) = (&tree.parent, &tree.order);
    let root = sem.root_scope();
    let mut candidates: crate::fxhash::FastMap<crate::semantic::SymbolId, NodeId> = Default::default();
    for &n in order.iter() {
        let NodeKind::VarDeclarator { target, init: Some(init) } = ast[n].kind else { continue };
        if !matches!(ast[target].kind, NodeKind::BindingIdent(_)) || !matches!(ast[init].kind, NodeKind::Num(_) | NodeKind::Str(_)) || ast[init].has(flags::PARENTHESIZED) {
            continue;
        }
        let Some(decl) = parent[n.index()] else { continue };
        if !matches!(ast[decl].kind, NodeKind::VarDecl { .. }) {
            continue;
        }
        let NodeKind::VarDecl { kind: decl_kind, .. } = ast[decl].kind else { continue };
        // A `var` in a branch may not run before a read elsewhere (a dead `if`): only the top of a program or a function body is sure.
        let sure = parent[decl.index()].is_some_and(|o| match ast[o].kind {
            NodeKind::Program(_) => true,
            NodeKind::Block(_) => decl_kind != crate::ast::VarKind::Var || parent[o.index()].is_some_and(|f| matches!(ast[f].kind, NodeKind::Function { .. })),
            _ => false,
        });
        if !sure {
            continue;
        }
        let Some(sym) = sem.symbol_of(target) else { continue };
        let symbol = sem.symbol(sym);
        if symbol.scope == root && shared_top.is_some_and(|top| !top.own.contains(ast.atom(symbol.name))) {
            continue;
        }
        let global = symbol.scope == root && sem.scope(root).kind != ScopeKind::Module;
        if global || symbol.reads == 0 || (symbol.reads > 1 && !repeatable(ast, init, symbol.reads)) || symbol.writes != 1 || !matches!(symbol.kind, SymbolKind::Var | SymbolKind::Let | SymbolKind::Const) || symbol.flags & (symbol_flags::DYNAMIC | symbol_flags::EXPORTED) != 0 || sem.scope(symbol.scope).flags & scope_flags::HAS_EVAL != 0 {
            continue;
        }
        candidates.insert(sym, n);
    }
    let mut out: crate::fxhash::FastMap<NodeId, Vec<NodeId>> = crate::fxhash::FastMap::default();
    let mut bad: crate::fxhash::FastSet<NodeId> = Default::default();
    if candidates.is_empty() {
        return out;
    }
    for &n in order.iter() {
        if !matches!(ast[n].kind, NodeKind::Ident(_)) {
            continue;
        }
        let Some(&declarator) = sem.symbol_of(n).and_then(|sym| candidates.get(&sym)) else { continue };
        let NodeKind::VarDeclarator { init: Some(init), .. } = ast[declarator].kind else { continue };
        if ast[n].span.start < ast[declarator].span.end || ast[n].has(flags::PARENTHESIZED) {
            bad.insert(declarator);
            continue;
        }
        // A `var` read in a function declaration: the function is there from the start and may run before the declaration does.
        if sem.symbol_of(n).is_some_and(|sym| sem.symbol(sym).kind == SymbolKind::Var) {
            let mut holder = parent[declarator.index()];
            while let Some(p) = holder {
                if matches!(ast[p].kind, NodeKind::Function { .. }) {
                    break;
                }
                holder = parent[p.index()];
            }
            let mut up = parent[n.index()];
            let mut hoisted = false;
            while let Some(p) = up {
                if Some(p) == holder {
                    break;
                }
                if matches!(ast[p].kind, NodeKind::Function { .. }) && ast[p].has(flags::DECL) {
                    hoisted = true;
                    break;
                }
                up = parent[p.index()];
            }
            if hoisted {
                bad.insert(declarator);
                continue;
            }
        }
        let ok = parent[n.index()].is_some_and(|p| match ast[p].kind {
            NodeKind::ExportSpecifier { .. } | NodeKind::ImportSpecifier { .. } => false,
            // `{ k }` is written `{k:5}`. `{ __proto__ }` is a property, and with a value after it something else.
            NodeKind::Property { .. } => !ast[p].has(flags::SHORTHAND) || !matches!(ast[n].kind, NodeKind::Ident(a) if ast.atom(a) == "__proto__"),
            // `5.x` is not a member of 5.
            NodeKind::Member { object, .. } => object != n || !matches!(ast[init].kind, NodeKind::Num(_)),
            _ => true,
        });
        if ok {
            out.entry(declarator).or_default().push(n);
        } else {
            bad.insert(declarator);
        }
    }
    // Every read goes or none does.
    out.retain(|d, uses| {
        !bad.contains(d)
            && match ast[*d].kind {
                NodeKind::VarDeclarator { target, .. } => sem.symbol_of(target).is_some_and(|sym| sem.symbol(sym).reads as usize == uses.len()),
                _ => false,
            }
    });
    out
}

/// Whether the declaration of `name` gives it its value. The one write of a `let x;` is an assignment that comes later: `let p = x; x = 1; use(p)`
/// reads what `x` was before.
fn set_where_declared(ast: &Ast, parent: &[Option<NodeId>], name: NodeId) -> bool {
    std::iter::successors(Some(name), |n| parent[n.index()])
        .find_map(|n| match ast[n].kind {
            NodeKind::VarDeclarator { init: Some(_), .. } => Some(true),
            NodeKind::VarDeclarator { init: None, .. } => Some(parent[n.index()].and_then(|decl| parent[decl.index()]).is_some_and(|l| matches!(ast[l].kind, NodeKind::ForIn { .. } | NodeKind::ForOf { .. }))),
            _ => None,
        })
        .unwrap_or(false)
}

/// Declarations `let n = t;` of a name that is read more than once and never assigned, where `t` is a name that is never assigned either (a
/// parameter, or a `let` or `const` that is set where it is declared and comes before): the declarator by the nodes that read `n` and the
/// symbol of `t`. Every read is the name `t`, and the declarator is left out; the names are tied so that both are written alike.
pub(crate) fn inlinable_aliases(ast: &Ast, sem: &Semantic, tree: &Walk, shared_top: Option<&Outside>, strict: bool) -> crate::fxhash::FastMap<NodeId, (Vec<NodeId>, crate::semantic::SymbolId)> {
    use crate::semantic::{ScopeKind, SymbolKind, scope_flags, symbol_flags};
    let (parent, order) = (&tree.parent, &tree.order);
    let root = sem.root_scope();
    let mut candidates: crate::fxhash::FastMap<crate::semantic::SymbolId, (NodeId, crate::semantic::SymbolId)> = Default::default();
    for &n in order.iter() {
        let NodeKind::VarDeclarator { target, init: Some(init) } = ast[n].kind else { continue };
        if !matches!(ast[target].kind, NodeKind::BindingIdent(_)) || !matches!(ast[init].kind, NodeKind::Ident(_)) || ast[init].has(flags::PARENTHESIZED) {
            continue;
        }
        let Some(decl) = parent[n.index()] else { continue };
        let NodeKind::VarDecl { kind: decl_kind, .. } = ast[decl].kind else { continue };
        // A `var` in a branch may not run before a read elsewhere (a dead `if`): only the top of a program or a function body is sure.
        let sure = parent[decl.index()].is_some_and(|o| match ast[o].kind {
            NodeKind::Program(_) => true,
            NodeKind::Block(_) => decl_kind != crate::ast::VarKind::Var || parent[o.index()].is_some_and(|f| matches!(ast[f].kind, NodeKind::Function { .. })),
            _ => false,
        });
        if !sure {
            continue;
        }
        let (Some(sym), Some(src)) = (sem.symbol_of(target), sem.symbol_of(init)) else { continue };
        if sym == src {
            continue;
        }
        let (symbol, source) = (sem.symbol(sym), sem.symbol(src));
        // The alias: set once, here, read more than once, and nothing else can see it.
        if symbol.scope == root && (shared_top.is_some_and(|top| !top.own.contains(ast.atom(symbol.name))) || sem.scope(root).kind != ScopeKind::Module) {
            continue;
        }
        if symbol.reads == 0 || symbol.writes != 1 || !matches!(symbol.kind, SymbolKind::Var | SymbolKind::Let | SymbolKind::Const) || (symbol.flags | source.flags) & (symbol_flags::EXPORTED | symbol_flags::DYNAMIC) != 0 {
            continue;
        }
        if sem.scope(symbol.scope).flags & scope_flags::HAS_EVAL != 0 || sem.scope(source.scope).flags & scope_flags::HAS_EVAL != 0 {
            continue;
        }
        // The source: never assigned after it is set. A parameter of a function that is not strict is its `arguments` too.
        let fixed = match source.kind {
            SymbolKind::Param => source.writes == 0 && (strict || (sem.scope(root).kind == ScopeKind::Module && sem.scope(root).flags & scope_flags::SLOPPY == 0) || sem.scope(source.scope).flags & scope_flags::ARROW != 0),
            SymbolKind::Const | SymbolKind::Let => {
                // Read here and somewhere else: a name read only here is written where it is read (see `movable_values`), and its declaration is not there.
                source.reads >= 2 && source.writes == 1 && !(source.scope == root && sem.scope(root).kind != ScopeKind::Module) && source.decl.is_some_and(|d| ast[d].span.end <= ast[n].span.start && (source.kind == SymbolKind::Const || set_where_declared(ast, parent, d)))
            }
            _ => false,
        };
        if fixed {
            candidates.insert(sym, (n, src));
        }
    }
    let mut out: crate::fxhash::FastMap<NodeId, (Vec<NodeId>, crate::semantic::SymbolId)> = crate::fxhash::FastMap::default();
    if candidates.is_empty() {
        return out;
    }
    let mut bad: crate::fxhash::FastSet<NodeId> = Default::default();
    let mut scopes = NameScopes::default();
    for &n in order.iter() {
        // A `var` declared again (`var a; ... var a = b;`): the other declaration would be left without the name's reads.
        if matches!(ast[n].kind, NodeKind::BindingIdent(_)) {
            if let Some(&(declarator, _)) = sem.symbol_of(n).and_then(|sym| candidates.get(&sym)) {
                if !matches!(ast[declarator].kind, NodeKind::VarDeclarator { target, .. } if target == n) {
                    bad.insert(declarator);
                }
            }
            continue;
        }
        if !matches!(ast[n].kind, NodeKind::Ident(_)) {
            continue;
        }
        let Some(&(declarator, src)) = sem.symbol_of(n).and_then(|sym| candidates.get(&sym)) else { continue };
        if ast[n].span.start < ast[declarator].span.end || ast[n].has(flags::PARENTHESIZED) {
            bad.insert(declarator);
            continue;
        }
        // A `var` read in a function declaration: the function is there from the start and may run before the declaration does.
        if sem.symbol_of(n).is_some_and(|sym| sem.symbol(sym).kind == SymbolKind::Var) {
            let mut holder = parent[declarator.index()];
            while let Some(p) = holder {
                if matches!(ast[p].kind, NodeKind::Function { .. }) {
                    break;
                }
                holder = parent[p.index()];
            }
            let mut up = parent[n.index()];
            let mut hoisted = false;
            while let Some(p) = up {
                if Some(p) == holder {
                    break;
                }
                if matches!(ast[p].kind, NodeKind::Function { .. }) && ast[p].has(flags::DECL) {
                    hoisted = true;
                    break;
                }
                up = parent[p.index()];
            }
            if hoisted {
                bad.insert(declarator);
                continue;
            }
        }
        let fine = parent[n.index()].is_some_and(|p| !matches!(ast[p].kind, NodeKind::ExportSpecifier { .. } | NodeKind::ImportSpecifier { .. } | NodeKind::Property { .. } if ast[p].has(flags::SHORTHAND) || matches!(ast[p].kind, NodeKind::ExportSpecifier { .. } | NodeKind::ImportSpecifier { .. })));
        // What the name of the source means where `n` is read.
        let here = scope_at(sem, parent, n, &mut scopes);
        if !fine || sem.lookup(here, sem.symbol(src).name) != Some(src) {
            bad.insert(declarator);
            continue;
        }
        out.entry(declarator).or_insert_with(|| (Vec::new(), src)).0.push(n);
    }
    out.retain(|d, (uses, _)| {
        !bad.contains(d)
            && match ast[*d].kind {
                NodeKind::VarDeclarator { target, .. } => sem.symbol_of(target).is_some_and(|sym| sem.symbol(sym).reads as usize == uses.len()),
                _ => false,
            }
    });
    out
}

/// A literal that is written at each of its `reads` reads, and still costs less than the declaration it makes unneeded: one or two characters,
/// as a name is.
fn repeatable(ast: &Ast, init: NodeId, reads: u32) -> bool {
    match ast[init].kind {
        NodeKind::Num(v) => {
            let v = v.get();
            let len = if v.fract() == 0.0 && (0.0..10.0).contains(&v) { 1 } else if v.fract() == 0.0 && (10.0..100.0).contains(&v) { 2 } else { return false };
            len == 1 || reads <= 4
        }
        _ => false,
    }
}



/// `a === "x"` (or `!==`) with a literal on the right: the left side and the literal. `a` is all that matters when the result is not used.
pub(crate) fn strict_comparison_with_literal(ast: &Ast, test: NodeId) -> Option<(NodeId, NodeId)> {
    let NodeKind::Binary { op: crate::ast::BinOp::StrictEq | crate::ast::BinOp::StrictNe, left, right } = ast[test].kind else { return None };
    let literal = matches!(ast[right].kind, NodeKind::Str(_) | NodeKind::Num(_) | NodeKind::Bool(_) | NodeKind::Null) && !ast[right].has(flags::PARENTHESIZED);
    (literal && !ast[test].has(flags::PARENTHESIZED) && !ast[left].has(flags::PARENTHESIZED) && self_precedence_ok(ast, left)).then_some((left, right))
}

/// What stands where a comparison's left side stood must keep its meaning alone: not a lower-precedence expression (it was bound by the comparison).
fn self_precedence_ok(ast: &Ast, left: NodeId) -> bool {
    !matches!(ast[left].kind, NodeKind::Sequence(_) | NodeKind::Assign { .. } | NodeKind::Conditional { .. } | NodeKind::Yield(_) | NodeKind::Function { .. })
}

/// The nodes of a tree in the order a walk finds them, and the node each one is in.
pub(crate) struct Walk {
    pub parent: Vec<Option<NodeId>>,
    pub order: Vec<NodeId>,
}

pub(crate) fn walk(ast: &Ast) -> Walk {
    let mut parent: Vec<Option<NodeId>> = vec![None; ast.node_count() + 1];
    let mut order = Vec::with_capacity(ast.node_count());
    let mut stack = vec![ast.root];
    while let Some(n) = stack.pop() {
        order.push(n);
        ast.for_each_child(n, |c| {
            parent[c.index()] = Some(n);
            stack.push(c);
        });
    }
    Walk { parent, order }
}

/// Names inside a function that hold one value for as long as the function runs, and each read of one: `const mode = 'fast'` and the reads
/// of `mode` that come after it. Only what the function's own statements decide is looked at: the declaration is a statement of the function
/// body, the name is written only by it, `eval` and `with` cannot reach it, and the value is one that folds (a literal, or what the names
/// before it make). A read in a function declaration inside (it could run before the declaration does), or before the declaration, is not
/// listed. The result is the values for the decisions of the minifier (`if (mode === 'slow')`); the reads stay as they are written.
pub(crate) fn local_values(ast: &Ast, sem: &Semantic, tree: &Walk) -> crate::fxhash::FastMap<NodeId, crate::define::Const> {
    use crate::semantic::{SymbolId, SymbolKind, scope_flags, symbol_flags};
    let (parent, order) = (&tree.parent, &tree.order);
    let root = sem.root_scope();
    let mut declarators: Vec<(NodeId, NodeId, SymbolId, NodeId)> = Vec::new();
    for &n in order.iter() {
        let NodeKind::VarDeclarator { target, init: Some(init) } = ast[n].kind else { continue };
        if !matches!(ast[target].kind, NodeKind::BindingIdent(_)) {
            continue;
        }
        let Some(decl) = parent[n.index()] else { continue };
        let NodeKind::VarDecl { .. } = ast[decl].kind else { continue };
        // A statement of a function body: whatever comes after it in the text runs after it.
        let Some(block) = parent[decl.index()] else { continue };
        let Some(function) = parent[block.index()] else { continue };
        if !matches!(ast[block].kind, NodeKind::Block(_)) || !matches!(ast[function].kind, NodeKind::Function { body, .. } if body == block) {
            continue;
        }
        let Some(sym) = sem.symbol_of(target) else { continue };
        let symbol = sem.symbol(sym);
        if symbol.scope == root || !matches!(symbol.kind, SymbolKind::Var | SymbolKind::Let | SymbolKind::Const) || symbol.writes != 1 || symbol.flags & symbol_flags::DYNAMIC != 0 || sem.scope(symbol.scope).flags & scope_flags::HAS_EVAL != 0 {
            continue;
        }
        declarators.push((n, init, sym, function));
    }
    let mut values: crate::fxhash::FastMap<NodeId, crate::define::Const> = Default::default();
    if declarators.is_empty() {
        return values;
    }
    declarators.sort_by_key(|&(n, ..)| ast[n].span.start);
    // The value of each name that has one, in the order of the text (so that a name can be made from the ones before it).
    // The reads of the names whose initializers fold, found in one pass over the tree once the names are known.
    let mut wanted: crate::fxhash::FastSet<SymbolId> = Default::default();
    for &(_, _, sym, _) in &declarators {
        wanted.insert(sym);
    }
    let mut by_symbol: crate::fxhash::FastMap<SymbolId, Vec<NodeId>> = Default::default();
    for &r in order.iter() {
        if matches!(ast[r].kind, NodeKind::Ident(_)) && !ast[r].has(flags::ASSIGNED) {
            if let Some(sym) = sem.symbol_of(r).filter(|s| wanted.contains(s)) {
                by_symbol.entry(sym).or_default().push(r);
            }
        }
    }
    for (declarator, init, sym, function) in declarators {
        // What the value is made of: names that have values are only looked up when the initializer has a name in it.
        let mut has_name = false;
        let mut sub = vec![init];
        while let Some(w) = sub.pop() {
            has_name |= matches!(ast[w].kind, NodeKind::Ident(_));
            ast.for_each_child(w, |c| sub.push(c));
        }
        let defines = if has_name { crate::define::Defines::default().with_idents(std::sync::Arc::new(values.clone())) } else { crate::define::Defines::default() };
        let Some(value) = defines.fold(ast, sem, init) else { continue };
        let end = ast[declarator].span.end;
        for &r in by_symbol.get(&sym).map(|v| v.as_slice()).unwrap_or(&[]) {
            if ast[r].span.start < end {
                continue;
            }
            // Up to the function that holds the declaration: a function declaration on the way may be called before the declaration runs.
            let mut up = parent[r.index()];
            let mut hoisted = false;
            while let Some(p) = up {
                if p == function {
                    break;
                }
                if matches!(ast[p].kind, NodeKind::Function { .. }) && ast[p].has(flags::DECL) {
                    hoisted = true;
                    break;
                }
                up = parent[p.index()];
            }
            if !hoisted && up == Some(function) {
                values.insert(r, value.clone());
            }
        }
    }
    values
}

/// What `unused_locals` finds: the declarators and the function and class statements that go.
#[derive(Default, Clone)]
pub(crate) struct Unused {
    pub declarators: crate::fxhash::FastSet<NodeId>,
    pub statements: crate::fxhash::FastSet<NodeId>,
    /// The calls the plan wrote as their value (only filled for the verifier).
    pub collapsed: crate::fxhash::FastSet<NodeId>,
    /// The declarators of constants the plan wrote at their reads (only filled for the verifier).
    pub constants: crate::fxhash::FastSet<NodeId>,
    /// The `var`s the plan wrote as `let`s (only filled for the verifier).
    pub lets: crate::fxhash::FastSet<NodeId>,
}

/// Names declared inside a function that nothing reads (`unused_items`, then `unused_from`): `const t = 'x';` that no code uses, a helper function nobody calls, a class never
/// made. They go when what they hold has no effect (the rules of `purity`), and what they alone read can go with them: the reads are counted
/// again without the removed code until no more names fall out.
///
/// Only names of a function or block scope are considered, never the top of a program: those are the shaker's, because other modules of the
/// bundle may read them. A name that is read, written after its declaration (`let q; q = 3;`), reached by a `with` or an `eval`, or
/// declared twice is left alone. Only a statement in a list (a block, a `case`) can go: `if (a) var b = 1;` is not one.
/// A name inside a function that may go (see `unused_items`).
#[derive(Clone)]
pub(crate) struct Item {
    stmt: NodeId,
    /// The declarator, for a `var`/`let`/`const`; `None` for a function or class statement.
    declarator: Option<NodeId>,
    sym: crate::semantic::SymbolId,
    /// Where the code that goes with it is (the initializer, or the whole function or class).
    code: NodeId,
    writes: u32,
    gone: bool,
}

/// The names inside functions that could go when nothing reads them: found once, then asked about with `unused_from`.
pub(crate) fn unused_items(source: &str, ast: &Ast, sem: &Semantic, tree: &Walk) -> Vec<Item> {
    use crate::semantic::{ScopeKind, SymbolKind};
    // The top level of a module is private to it, but for what it exports.
    let module = sem.scope(sem.root_scope()).kind == ScopeKind::Module;
    let purity = crate::purity::Purity { source, ast, semantic: sem, defines: None, pure_calls: &[], functions: None, consts: None, world: None, depth: std::cell::Cell::new(0), primitives: Vec::new() };
    let mut items: Vec<Item> = Vec::new();
    for &n in &tree.order {
        let list = match ast[n].kind {
            NodeKind::Block(list) => list,
            NodeKind::Case { body, .. } => body,
            NodeKind::Program(list) if module => list,
            _ => continue,
        };
        for &stmt in ast.list(list) {
            match ast[stmt].kind {
                NodeKind::VarDecl { kind: VarKind::Var | VarKind::Let | VarKind::Const, decls } => {
                    for &d in ast.list(decls) {
                        let NodeKind::VarDeclarator { target, init } = ast[d].kind else { continue };
                        if !matches!(ast[target].kind, NodeKind::BindingIdent(_)) || init.is_some_and(|i| !purity.expr_is_pure(i)) {
                            continue;
                        }
                        let Some(sym) = sem.symbol_of(target) else { continue };
                        if !matches!(sem.symbol(sym).kind, SymbolKind::Var | SymbolKind::Let | SymbolKind::Const) {
                            continue;
                        }
                        items.push(Item { stmt, declarator: Some(d), sym, code: init.unwrap_or(d), writes: init.is_some() as u32, gone: false });
                    }
                }
                NodeKind::Function { name: Some(name), .. } | NodeKind::Class { name: Some(name), .. } => {
                    let Some(sym) = sem.symbol_of(name) else { continue };
                    let symbol = sem.symbol(sym);
                    let kind_ok = match ast[stmt].kind {
                        NodeKind::Class { .. } => symbol.kind == SymbolKind::Class,
                        _ => matches!(symbol.kind, SymbolKind::Function | SymbolKind::LexicalFunction | SymbolKind::BlockFunction) && symbol.alias.is_none(),
                    };
                    if kind_ok && purity.statement_is_pure(stmt) {
                        items.push(Item { stmt, declarator: None, sym, code: stmt, writes: 0, gone: false });
                    }
                }
                _ => {}
            }
        }
    }
    items.sort_by_key(|i| (ast[i.code].span.start, std::cmp::Reverse(ast[i.code].span.end)));
    items
}

/// Which of `items` go, when the reads in `gone` (a name read by code the minifier leaves out) are not counted.
pub(crate) fn unused_from(items: &[Item], ast: &Ast, sem: &Semantic, gone: &crate::fxhash::FastSet<NodeId>, shared_top: Option<&Outside>) -> Unused {
    use crate::semantic::{SymbolId, scope_flags, symbol_flags};
    let root = sem.root_scope();
    let mut items: Vec<Item> = items.to_vec();
    let mut gone_reads: crate::fxhash::FastMap<SymbolId, u32> = Default::default();
    for &n in gone {
        if let Some(sym) = sem.symbol_of(n) {
            *gone_reads.entry(sym).or_insert(0) += 1;
        }
    }
    let mut out = Unused::default();
    if items.is_empty() {
        return out;
    }
    let mut reads: crate::fxhash::FastMap<SymbolId, u32> = Default::default();
    let mut changed = true;
    while changed {
        changed = false;
        for k in 0..items.len() {
            if items[k].gone {
                continue;
            }
            let symbol = sem.symbol(items[k].sym);
            let left = reads.get(&items[k].sym).copied().unwrap_or_else(|| symbol.reads.saturating_sub(gone_reads.get(&items[k].sym).copied().unwrap_or(0)));
            // A top-level name that another piece reads is not this text's to remove.
            let elsewhere = symbol.scope == root && shared_top.is_some_and(|top| !top.own.contains(ast.atom(symbol.name)));
            // At the top level only what was read and no longer is: what nothing ever read is tree shaking's to judge.
            // A script's top level is the global object: what it declares can be read by anything that runs after it.
            let global = symbol.scope == root && sem.scope(root).kind != crate::semantic::ScopeKind::Module;
            if elsewhere || global || (symbol.scope == root && symbol.reads == 0) || left != 0 || symbol.writes != items[k].writes || symbol.flags & (symbol_flags::DYNAMIC | symbol_flags::EXPORTED) != 0 || sem.scope(symbol.scope).flags & scope_flags::HAS_EVAL != 0 {
                continue;
            }
            items[k].gone = true;
            changed = true;
            // What it read is read no more. A name that is only written there is not counted as read.
            let mut inner = vec![items[k].code];
            let mut targets: crate::fxhash::FastSet<NodeId> = Default::default();
            let (from, to) = (ast[items[k].code].span.start, ast[items[k].code].span.end);
            while let Some(n) = inner.pop() {
                if let NodeKind::Assign { target, .. } = ast[n].kind {
                    targets.insert(target);
                }
                if matches!(ast[n].kind, NodeKind::Ident(_)) && !targets.contains(&n) && !gone.contains(&n) {
                    if let Some(sym) = sem.symbol_of(n) {
                        let r = reads.entry(sym).or_insert_with(|| sem.symbol(sym).reads.saturating_sub(gone_reads.get(&sym).copied().unwrap_or(0)));
                        *r = r.saturating_sub(1);
                    }
                }
                ast.for_each_child(n, |c| inner.push(c));
            }
            // Items inside the code that went are gone with it (their reads were counted above).
            for other in items.iter_mut().skip(k + 1) {
                if ast[other.code].span.start >= to {
                    break;
                }
                if ast[other.code].span.start >= from && ast[other.code].span.end <= to {
                    other.gone = true;
                }
            }
        }
    }
    for item in items.iter().filter(|i| i.gone) {
        match item.declarator {
            Some(d) => {
                out.declarators.insert(d);
            }
            None => {
                out.statements.insert(item.stmt);
            }
        }
    }
    out
}

/// Whether the bare block with the statements `list` declares something that is scoped to it (`let`, `const`, a class or a function), or has a
/// labeled statement that might: its braces stay.
pub(crate) fn bare_block_scoped(ast: &Ast, statements: &[NodeId]) -> bool {
    statements.iter().any(|&t| match ast[t].kind {
        NodeKind::VarDecl { kind, .. } => kind != VarKind::Var,
        NodeKind::Class { .. } | NodeKind::Function { .. } | NodeKind::Labeled { .. } => true,
        _ => false,
    })
}

pub(crate) fn plan(source: &str, ast: &Ast, sem: &Semantic, tokens: &[Token], barriers: &[u32], legacy: bool, shared_top: Option<&Outside>, gone: &[(u32, u32)], unnamed: bool, strict: bool, renames: bool, lacks: Lacks) -> Plan {
    plan_handing_off(source, ast, sem, tokens, barriers, legacy, shared_top, gone, unnamed, strict, renames, lacks, None, None)
}

/// As `plan`; the functions it writes where they are called are also given to `handoff` as soon as they are known.
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_handing_off(source: &str, ast: &Ast, sem: &Semantic, tokens: &[Token], barriers: &[u32], legacy: bool, shared_top: Option<&Outside>, gone: &[(u32, u32)], unnamed: bool, strict: bool, renames: bool, lacks: Lacks, handoff: Option<&Handoff<Vec<(NodeId, NodeId)>>>, collapse: Option<&Handoff<Vec<(crate::semantic::SymbolId, crate::semantic::SymbolId)>>>) -> Plan {
    let _filler = handoff.map(Filler);
    let _collapse_filler = collapse.map(Filler);
    let tree = walk(ast);
    // None of these reads what another finds, or changes from one plan of the text to the next.
    let single = || {
        let uses = if unnamed { single_use_values(ast, sem, &tree, shared_top) } else { Vec::new() };
        let called: Vec<(NodeId, NodeId)> = uses.iter().filter(|&&(d, v, _)| d == v).map(|&(d, _, usage)| (d, usage)).collect();
        if let Some(h) = handoff {
            h.put(called.clone());
        }
        (uses, called)
    };
    let values = || std::sync::Arc::new(local_values(ast, sem, &tree));
    let items = || unused_items(source, ast, sem, &tree);
    let constants = || {
        let mut found: Vec<(NodeId, Vec<NodeId>)> = inlinable_constants(ast, sem, &tree, shared_top).into_iter().collect();
        found.sort_by_key(|(d, _)| d.index());
        found
    };
    let aliases = || {
        // The reads keep their names and are tied to the source's by the renamer: without one the declaration would be missing.
        let mut found: Vec<(NodeId, (Vec<NodeId>, crate::semantic::SymbolId))> = if renames { inlinable_aliases(ast, sem, &tree, shared_top, strict).into_iter().collect() } else { Vec::new() };
        found.sort_by_key(|(d, _)| d.index());
        found
    };
    let unread = || if unnamed { (unread_names(ast, sem, &tree), single_use_classes(ast, sem, &tree, shared_top)) } else { Default::default() };
    let locals = Locals::new(ast, sem, &tree, shared_top);
    let calls = || collapsible_calls(&locals, &[]);
    let lets = || if legacy { Default::default() } else { vars_that_are_lets(&locals) };
    let (((uses, called), values), ((items, constants), ((aliases, lets), ((unread, classes), calls)))) = if source.len() >= SIDE_BY_SIDE {
        use crate::par::join;
        join(|| join(single, values), || join(|| join(items, constants), || join(|| join(aliases, lets), || join(unread, calls))))
    } else {
        ((single(), values()), ((items(), constants()), ((aliases(), lets()), (unread(), calls()))))
    };
    let (starts, ends) = (block_index(tokens, source.len(), |t, edge| t.start < edge).into(), block_index(tokens, source.len(), |t, edge| t.end <= edge).into());
    let shared = Shared { starts, ends, classes: &classes, tree: &tree, values: &values, items: &items, uses: &uses, constants: &constants, aliases: &aliases, unread: &unread, calls: &calls, locals: &locals, lets: &lets, collapse, renames, lacks };
    let (first, late) = plan_with(source, ast, sem, tokens, barriers, legacy, shared_top, &shared, &Unused::default(), gone, unnamed, strict);
    // Names that were read only by code the plan left out or folded (`const mode = 'fast'` and `if (mode === 'slow')`) are unused now: the
    // plan is made again with them left out, because the rewrites around a declaration that goes (joined declarations) are decided with it.
    let mut plan = match late {
        Some(late) if late.declarators.len() + late.statements.len() > first.unused.declarators.len() + first.unused.statements.len() => plan_with(source, ast, sem, tokens, barriers, legacy, shared_top, &shared, &late, gone, unnamed, strict).0,
        _ => first,
    };
    plan.called = called;
    plan.unused.lets = lets;
    plan
}

/// From this many nodes on they are looked at on several threads.
const MANY_NODES: usize = 100_000;

/// The size in bytes from which what a plan needs to know of a text is found on several threads.
const SIDE_BY_SIDE: usize = 64 << 10;

/// What every plan of one text needs.
struct Shared<'a> {
    locals: &'a Locals<'a>,
    /// See `vars_that_are_lets`.
    lets: &'a crate::fxhash::FastSet<NodeId>,
    /// `Ctx::tok_start_at` and `Ctx::tok_end_at`.
    starts: std::sync::Arc<[u32]>,
    ends: std::sync::Arc<[u32]>,
    /// What `single_use_classes` found.
    classes: &'a [(NodeId, NodeId)],
    tree: &'a Walk,
    values: &'a std::sync::Arc<crate::fxhash::FastMap<NodeId, crate::define::Const>>,
    items: &'a [Item],
    /// What `single_use_values` found.
    uses: &'a [(NodeId, NodeId, NodeId)],
    /// What `inlinable_constants` and `inlinable_aliases` found, in the order of the declarators.
    constants: &'a [(NodeId, Vec<NodeId>)],
    aliases: &'a [(NodeId, (Vec<NodeId>, crate::semantic::SymbolId))],
    /// What `unread_names` found.
    unread: &'a [(NodeId, NodeId)],
    /// What `collapsible_calls` found.
    calls: &'a [Collapse],
    /// Where the names of collapsed calls go as soon as they are known.
    collapse: Option<&'a Handoff<Vec<(crate::semantic::SymbolId, crate::semantic::SymbolId)>>>,
    /// Names are chosen afterward: a parameter can take the name of its argument.
    lacks: Lacks,
    renames: bool,
}

/// The plan, and (for the first plan of a text) the names that would be unused once the reads the plan leaves out are not counted.
#[allow(clippy::too_many_arguments)]
fn plan_with(source: &str, ast: &Ast, sem: &Semantic, tokens: &[Token], barriers: &[u32], legacy: bool, shared_top: Option<&Outside>, shared: &Shared, extra: &Unused, gone: &[(u32, u32)], unnamed: bool, strict: bool) -> (Plan, Option<Unused>) {
    let mut ctx = Ctx { typeofs: Vec::new(), own_assigns: Vec::new(), null_forms: Vec::new(), lacks: shared.lacks, locals: shared.locals, lets: shared.lets, legacy, strict, shared_top, defines: crate::define::Defines::default().with_idents(shared.values.clone()).with_builtins(!legacy), source, ast, sem, tokens, tok_start_at: shared.starts.clone(), tok_end_at: shared.ends.clone(), barriers, parent: &shared.tree.parent, actions: Slots::new(Action::Keep, tokens.len()), locked: Slots::new(false, tokens.len()), dead: Vec::new(), gone: Slots::new(false, tokens.len()), folded: Vec::new(), kept_semi: Vec::new(), done: Default::default(), visited: Default::default(), as_expr: Default::default(), levels: Default::default(), inlined: Default::default(), seq_returns: Default::default(), closers: Slots::new(0, tokens.len()), bangs: Slots::new(false, tokens.len()), aliased: Default::default(), landings: Default::default(), bodies: Slots::new(u32::MAX, tokens.len()), listed: Default::default(), joined_ifs: Default::default(), merged_guards: Default::default(), consumed: Default::default(), removed: Default::default(), texts: Vec::new(), texts_from: 0, text_index: Default::default(), dropped: Vec::new(), moved: Default::default(), collapsed: Vec::new(), collapsed_calls: Vec::new(), collapsed_outer: Vec::new(), stands: Default::default(), place: Default::default(), away: Default::default(), starts_as: Default::default(), rescued: Default::default(), arrow_decls: Default::default(), emptied: Default::default(), renames: shared.renames, anchor_at: Default::default(), swaps: Default::default(), zero_tests: Default::default() };
    for &(from, to) in gone {
        let (from, to) = (ctx.first_tok(from), ctx.last_tok(to) + 1);
        ctx.leave_out(from, to);
    }
    // Both leave out declarators, so what goes is decided before any of it is cut: two cuts in one statement would overlap.
    let mut wanted = ctx.inline_constants(shared.constants);
    ctx.inline_aliases(shared.aliases, &mut wanted);
    let constants: Vec<NodeId> = wanted.iter().copied().collect();
    let mut unused = unused_from(shared.items, ast, sem, &Default::default(), shared_top);
    unused.declarators.extend(extra.declarators.iter().copied());
    unused.statements.extend(extra.statements.iter().copied());
    wanted.extend(ctx.remove_unused_locals(&unused));
    if !wanted.is_empty() {
        ctx.drop_declarators(&wanted);
    }
    let mut moves = ctx.move_values(shared.tree, wanted, &unused);
    ctx.moved = moves.from.keys().copied().collect();
    // `unnamed`: what a class is called may change.
    if unnamed {
        ctx.move_classes(shared.classes, &mut moves);
        ctx.move_single_uses(shared.uses, &mut moves);
        for &(_, name) in shared.unread {
            let at = ctx.first_tok(ctx.ast[name].span.start);
            if !ctx.locked[at] {
                ctx.dead.push((at, at + 1));
            }
        }
    }
    // Where a value is written in place of a name: a `!` in front of the name would only reach the start of the value.
    let collapsed = ctx.collapse_calls(shared.calls, &mut moves);
    ctx.landings = moves.to.keys().copied().collect();
    if let Some(h) = shared.collapse {
        h.put(collapsed.clone());
    }
    // The rewrites below look for the last token of a statement that is written.
    for (from, to) in ctx.dead.clone() {
        ctx.gone.fill(from..to.min(tokens.len()), true);
    }
    ctx.visit_all(&shared.tree.order);
    // A `,` right before the `}`, `]` or `)` that closes a list is not needed. Not after a hole (`[a,,]` has two elements) or in `[,]`.
    for i in 1..tokens.len().saturating_sub(1) {
        if tokens[i].is(Punct::Comma) && ctx.actions[i] == Action::Keep && ctx.actions[i + 1] == Action::Keep {
            let closes = matches!(tokens[i + 1].kind, Kind::Punct(Punct::RBrace | Punct::RBracket | Punct::RParen));
            let after_hole = tokens[i - 1].is(Punct::Comma) || tokens[i - 1].is(Punct::LBracket);
            if closes && !after_hole {
                ctx.actions[i] = Action::Skip;
            }
        }
    }
    // What a rewrite leaves out wins over anything decided inside it.
    let mut interior = vec![false; tokens.len()];
    for &(from, to) in &ctx.dead {
        let to = to.min(tokens.len());
        ctx.actions.fill(from..to, Action::Skip);
        for flag in interior.iter_mut().take(to).skip(from + 1) {
            *flag = true;
        }
        // A line break that stood for the `;` of a statement that is gone, in front of the `else` after it: that `;`
        // would end up behind a block, where it is an error.
        if tokens.get(to).is_some_and(|t| t.kind == Kind::Keyword(Kw::Else)) {
            interior[to] = true;
        }
    }
    // A `;` kept where a whole statement went only counts if that statement is not inside a larger one that went.
    let mut outer: Vec<(usize, usize)> = ctx.dead.clone();
    outer.sort_unstable_by_key(|&(from, to)| (from, std::cmp::Reverse(to)));
    let mut tops: Vec<(usize, usize)> = Vec::new();
    for (from, to) in outer {
        if tops.last().is_none_or(|&(_, last_to)| from >= last_to) {
            tops.push((from, to));
        }
    }
    for &i in &ctx.kept_semi {
        let at = tops.partition_point(|&(from, _)| from <= i);
        let nested = at > 0 && tops[at - 1].0 != i && i < tops[at - 1].1;
        if !nested {
            ctx.actions[i] = Action::KeptSemi;
        }
    }
    ctx.swap_branches(&shared.tree.order);
    let nots: Vec<NodeId> = shared.tree.order.iter().copied().filter(|&n| matches!(ast[n].kind, NodeKind::Unary { op: UnaryOp::Not, .. })).collect();
    ctx.drop_double_nots(&nots);
    ctx.not_equal(&nots);
    ctx.join_expressions(&shared.tree.order);
    ctx.called_bodies(shared.uses, &mut moves);
    ctx.texts_before_typeof();
    ctx.own_assignments();
    ctx.null_checks(&moves);
    // The reads the plan leaves out or writes as something else, of the names that could go.
    let late = (extra.declarators.is_empty() && extra.statements.is_empty() && !shared.items.is_empty()).then(|| {
        // A declaration that became the `return` of its value is used: the read that went is the one it was written for.
        // By symbol: the walk comes to every name of the text, and few of them are of these.
        let mut could_go = vec![false; sem.symbols().count()];
        shared.items.iter().filter(|i| !ctx.inlined.contains(&i.stmt)).for_each(|i| could_go[i.sym.index()] = true);
        let (actions, rescued) = (&ctx.actions.all, &ctx.rescued);
        let gone = crate::par::gather(shared.tree.order.len(), MANY_NODES, |stretch| {
            let left_out = |&n: &NodeId| {
                matches!(ast[n].kind, NodeKind::Ident(_)) && !ast[n].has(flags::ASSIGNED) && sem.symbol_of(n).is_some_and(|s| could_go[s.index()]) && !rescued.contains(&n) && {
                    let at = tokens.partition_point(|t| t.start < ast[n].span.start);
                    at < tokens.len() && matches!(actions[at], Action::Skip | Action::Text(_))
                }
            };
            shared.tree.order[stretch].iter().copied().filter(left_out).collect()
        });
        let gone: crate::fxhash::FastSet<NodeId> = gone.into_iter().collect();
        unused_from(shared.items, ast, sem, &gone, shared_top)
    });
    (Plan { actions: ctx.actions.all, interior, texts: ctx.texts, closers: ctx.closers.all, bangs: ctx.bangs.all, bodies: ctx.bodies.all, unused, moves, dropped: ctx.dropped, anchor_at: ctx.anchor_at, called: Vec::new(), collapsed, collapsed_calls: ctx.collapsed_calls, collapsed_outer: ctx.collapsed_outer, constants, swaps: ctx.swaps }, late)
}

const BLOCK_BITS: u32 = 5;

/// For each block of the text, where in the tokens (sorted, not overlapping) the answer to `before(token, start of the block)` stops being true: the
/// first index for which it is false. The answer for a position inside the block is that index or a little after it.
fn block_index(tokens: &[Token], len: usize, before: impl Fn(&Token, u32) -> bool) -> Vec<u32> {
    let blocks = (len >> BLOCK_BITS) + 2;
    let mut out = Vec::with_capacity(blocks);
    let mut i = 0;
    for b in 0..blocks {
        let edge = (b as u32) << BLOCK_BITS;
        while i < tokens.len() && before(&tokens[i], edge) {
            i += 1;
        }
        out.push(i as u32);
    }
    out
}

/// One value for each token. In a context that visits a stretch of a long list (`Ctx::visit_side_by_side`) only the values of that stretch and a few
/// around it are held, and what is looked at outside the stretch is noted.
struct Slots<T> {
    /// The values from `from` on.
    all: Vec<T>,
    from: usize,
    /// The tokens of the whole text.
    len: usize,
    /// The tokens this context may change.
    own: std::ops::Range<usize>,
    /// The tokens after `own` that were looked at: what stands there is visited first when one thread visits everything.
    looked: std::sync::Mutex<Vec<usize>>,
    /// Something outside of `own` was changed, or outside of what is held looked at: what this context decided is not used.
    strayed: std::sync::atomic::AtomicBool,
}

/// How many values on each side of a stretch are held.
const AROUND: usize = 64;

impl<T: Copy + PartialEq> Slots<T> {
    fn new(value: T, len: usize) -> Slots<T> {
        Slots { all: vec![value; len], from: 0, len, own: 0..len, looked: Default::default(), strayed: Default::default() }
    }

    /// The values for a context that visits only `own`, which is not empty.
    fn stretch(&self, own: std::ops::Range<usize>) -> Slots<T> {
        let from = own.start.saturating_sub(AROUND);
        let to = (own.end + AROUND).min(self.len);
        Slots { all: self.all[from..to].to_vec(), from, len: self.len, own, looked: Default::default(), strayed: Default::default() }
    }

    /// Whether what each of `parts` (in the order they are visited by one thread) decided stands: it changed nothing outside its stretch, and what it
    /// looked at after it is still as it was when the parts before it are done.
    fn agree<'p>(parts: impl Iterator<Item = &'p Slots<T>>) -> bool
    where
        T: 'p,
    {
        let parts: Vec<&Slots<T>> = parts.collect();
        parts.iter().enumerate().all(|(k, part)| {
            let as_seen = |&i: &usize| parts[..k].iter().rev().find(|p| p.own.contains(&i)).is_none_or(|p| p.all[i - p.from] == part.all[i - part.from]);
            !part.strayed.load(std::sync::atomic::Ordering::Relaxed) && part.looked.lock().expect("looked").iter().all(as_seen)
        })
    }

    fn take(&mut self, part: &Slots<T>) {
        self.all[part.own.clone()].copy_from_slice(&part.all[part.own.start - part.from..part.own.end - part.from]);
    }

    fn get(&self, i: usize) -> Option<&T> {
        (i < self.len).then(|| &self[i])
    }

    fn get_mut(&mut self, i: usize) -> Option<&mut T> {
        (i < self.len).then(|| &mut self[i])
    }

    fn fill(&mut self, range: std::ops::Range<usize>, value: T) {
        if range.is_empty() {
            return;
        }
        if range.start < self.own.start || range.end > self.own.end {
            assert!(range.end <= self.len);
            self.strayed.store(true, std::sync::atomic::Ordering::Relaxed);
            return;
        }
        self.all[range.start - self.from..range.end - self.from].fill(value);
    }

    #[cold]
    fn outside(&self, i: usize) -> usize {
        assert!(i < self.len);
        if i < self.from || i - self.from >= self.all.len() {
            self.strayed.store(true, std::sync::atomic::Ordering::Relaxed);
            return 0;
        }
        if i >= self.own.end {
            self.looked.lock().expect("looked").push(i);
        }
        i - self.from
    }
}

impl<T: Copy + PartialEq> std::ops::Index<usize> for Slots<T> {
    type Output = T;
    fn index(&self, i: usize) -> &T {
        if self.own.contains(&i) { &self.all[i - self.from] } else { &self.all[self.outside(i)] }
    }
}

impl<T: Copy + PartialEq> std::ops::IndexMut<usize> for Slots<T> {
    fn index_mut(&mut self, i: usize) -> &mut T {
        if self.own.contains(&i) {
            &mut self.all[i - self.from]
        } else {
            self.strayed.store(true, std::sync::atomic::Ordering::Relaxed);
            let at = self.outside(i);
            &mut self.all[at]
        }
    }
}

/// The size in bytes from which the statements of one list are visited on several threads.
const LONG_LIST: usize = 256 << 10;

/// The bytes of the text that `n` is.
fn ast_size(ast: &Ast, n: NodeId) -> usize {
    (ast[n].span.end - ast[n].span.start) as usize
}

/// `RATHKIT_PLAN_BYTES`: another `LONG_LIST` (for checking small programs).
fn long_list() -> usize {
    static BYTES: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *BYTES.get_or_init(|| std::env::var("RATHKIT_PLAN_BYTES").ok().and_then(|v| v.parse().ok()).unwrap_or(LONG_LIST))
}

struct Ctx<'a> {
    /// The `var`s that are written `let`.
    lets: &'a crate::fxhash::FastSet<NodeId>,
    locals: &'a Locals<'a>,
    /// What decides a condition: nothing the build defined, and the names that have one value inside a function (`local_values`).
    defines: crate::define::Defines,
    /// The output is es5.
    legacy: bool,
    /// All of the output is strict code already: `'use strict'` in a function says nothing.
    strict: bool,
    source: &'a str,
    ast: &'a Ast,
    sem: &'a Semantic,
    tokens: &'a [Token],
    /// For each block of 32 bytes of the text, the first token that starts at or after it, and the number of tokens that end at or before it: where
    /// `first_tok` and `last_tok` start looking, instead of a binary search over every token.
    tok_start_at: std::sync::Arc<[u32]>,
    tok_end_at: std::sync::Arc<[u32]>,
    barriers: &'a [u32],
    /// The text is a piece of a bundle: its top-level names may be read by other pieces (see `inlinable_constants`).
    shared_top: Option<&'a Outside>,
    parent: &'a [Option<NodeId>],
    actions: Slots<Action>,
    /// Tokens a rewrite has decided on, which later rules (visiting the children) must not change.
    locked: Slots<bool>,
    /// Token ranges `[from, to)` that are left out whatever else was decided.
    dead: Vec<(usize, usize)>,
    /// The tokens of the `else` branches taken out of the tree and of what never runs or does nothing, when there are any: a look back over the text passes them.
    gone: Slots<bool>,
    /// Token ranges written as one value (`fold_constant`): what is inside is not rewritten again.
    folded: Vec<(usize, usize)>,
    kept_semi: Vec<usize>,
    /// Where a `typeof` starts that is compared with a text, and where the text is.
    typeofs: Vec<(usize, usize)>,
    /// The `a || (a = b)` to write as `a ||= b`.
    own_assigns: Vec<NodeId>,
    /// See `null_checks`.
    null_forms: Vec<NodeId>,
    lacks: Lacks,
    /// `if` statements already turned into expressions, as the `else` of another.
    done: crate::fxhash::FastSet<NodeId>,
    /// `if` statements whose rewrites have been decided (a body that wants to know whether an `if` inside it is an expression decides it first).
    visited: crate::fxhash::FastSet<NodeId>,
    /// `if` statements written as one expression (`a&&b();`, `a?b():c();`).
    as_expr: crate::fxhash::FastSet<NodeId>,
    /// Declarations that are written as the `return` after them.
    inlined: crate::fxhash::FastSet<NodeId>,
    /// Blocks written as `return a, b;` (the braces and the `;` of each statement but the last are replaced; see `block_sequence`).
    seq_returns: crate::fxhash::FastSet<NodeId>,
    aliased: crate::fxhash::FastSet<NodeId>,
    closers: Slots<u8>,
    /// How tight the expression is that an `if` became, as `precedence` tells of others.
    levels: crate::fxhash::FastMap<NodeId, u8>,
    bangs: Slots<bool>,
    landings: crate::fxhash::FastSet<usize>,
    bodies: Slots<u32>,
    /// Statement lists (by their block or `case`) whose statements have been rewritten (an arrow function decides the list of its body before its own turn).
    listed: crate::fxhash::FastSet<NodeId>,
    /// `if` statements that were joined into a `return` of a conditional.
    joined_ifs: crate::fxhash::FastSet<NodeId>,
    /// The guards that `merge_guards` made one with the one beside them.
    merged_guards: crate::fxhash::FastSet<NodeId>,
    /// Statements that a rewrite wrote as part of the one before them (the `return` an `if` was joined with).
    consumed: crate::fxhash::FastSet<NodeId>,
    /// Statements that are all declarations of names written at their one use (see `inlinable_constants`).
    removed: crate::fxhash::FastSet<NodeId>,
    /// The `return;` statements that end a function body and are not written (see `drop_trailing_return`).
    dropped: Vec<NodeId>,
    anchor_at: crate::fxhash::FastMap<usize, usize>,
    swaps: crate::fxhash::FastMap<usize, (usize, usize, usize)>,
    /// `(a & 16) === 0` written as `!(a & 16)`: its two parentheses (see `opposite_zero_test`).
    zero_tests: crate::fxhash::FastMap<NodeId, (usize, usize)>,
    /// The first tokens of the values `move_values` takes to where a name is read.
    moved: crate::fxhash::FastSet<usize>,
    /// Parameters that take the name of their argument (see `collapsible_calls`).
    collapsed: Vec<(crate::semantic::SymbolId, crate::semantic::SymbolId)>,
    collapsed_calls: Vec<NodeId>,
    /// A call that is written as a value (see `collapsible_calls`), by the call: what stands there binds as the value does, not as a call.
    stands: crate::fxhash::FastMap<NodeId, NodeId>,
    /// The values that calls are written as.
    away: crate::fxhash::FastSet<NodeId>,
    /// Where a value is written that does not stand where it was, when nothing is put around it: the call or the name it is written for.
    place: crate::fxhash::FastMap<NodeId, NodeId>,
    /// The first token of a call that is written as a value, and that of the value.
    starts_as: crate::fxhash::FastMap<usize, usize>,
    collapsed_outer: Vec<(crate::semantic::SymbolId, crate::ast::Atom)>,
    /// The arguments of calls that were written as their value: the parameter's reads stand for them, so the name is still read.
    rescued: crate::fxhash::FastSet<NodeId>,
    /// Function declarations written as arrow functions where they are called.
    arrow_decls: crate::fxhash::FastSet<NodeId>,
    /// Functions that are written without their parameters (see `give_nothing`).
    emptied: crate::fxhash::FastSet<NodeId>,
    /// Names are chosen afterward.
    renames: bool,
    texts: Vec<String>,
    /// The number of the first of `texts`.
    texts_from: u32,
    text_index: crate::fxhash::FastMap<String, u32>,
}

impl<'a> Ctx<'a> {
    /// A context as this one is now, that visits the statements which are the tokens `own`.
    fn stretch(&self, own: std::ops::Range<usize>) -> Ctx<'a> {
        Ctx {
            lets: self.lets,
            locals: self.locals,
            defines: self.defines.clone(),
            legacy: self.legacy,
            strict: self.strict,
            source: self.source,
            ast: self.ast,
            sem: self.sem,
            tokens: self.tokens,
            tok_start_at: self.tok_start_at.clone(),
            tok_end_at: self.tok_end_at.clone(),
            barriers: self.barriers,
            shared_top: self.shared_top,
            parent: self.parent,
            actions: self.actions.stretch(own.clone()),
            locked: self.locked.stretch(own.clone()),
            dead: Vec::new(),
            gone: self.gone.stretch(own.clone()),
            folded: self.folded.clone(),
            kept_semi: Vec::new(),
            typeofs: Vec::new(),
            own_assigns: Vec::new(),
            null_forms: Vec::new(),
            lacks: self.lacks,
            done: self.done.clone(),
            visited: self.visited.clone(),
            as_expr: self.as_expr.clone(),
            levels: self.levels.clone(),
            inlined: self.inlined.clone(),
            seq_returns: self.seq_returns.clone(),
            aliased: self.aliased.clone(),
            closers: self.closers.stretch(own.clone()),
            bangs: self.bangs.stretch(own.clone()),
            landings: self.landings.clone(),
            bodies: self.bodies.stretch(own),
            listed: self.listed.clone(),
            joined_ifs: self.joined_ifs.clone(),
            merged_guards: self.merged_guards.clone(),
            consumed: self.consumed.clone(),
            removed: self.removed.clone(),
            dropped: Vec::new(),
            anchor_at: Default::default(),
            swaps: Default::default(),
            zero_tests: Default::default(),
            moved: self.moved.clone(),
            collapsed: Vec::new(),
            collapsed_calls: self.collapsed_calls.clone(),
            stands: self.stands.clone(),
            place: self.place.clone(),
            away: self.away.clone(),
            starts_as: self.starts_as.clone(),
            collapsed_outer: Vec::new(),
            rescued: self.rescued.clone(),
            arrow_decls: self.arrow_decls.clone(),
            emptied: self.emptied.clone(),
            renames: self.renames,
            texts: Vec::new(),
            texts_from: self.texts_from + self.texts.len() as u32,
            text_index: Default::default(),
        }
    }
}

impl Ctx<'_> {
    /// `const k = 5; f(k);` is `f(5);`: see `inlinable_constants`. The use is written as the literal and the declarator goes.
    fn inline_constants(&mut self, found: &[(NodeId, Vec<NodeId>)]) -> crate::fxhash::FastSet<NodeId> {
        let (ast, tokens) = (self.ast, self.tokens);
        let mut wanted: crate::fxhash::FastSet<NodeId> = Default::default();
        for &(declarator, ref usages) in found {
            let NodeKind::VarDeclarator { init: Some(init), .. } = ast[declarator].kind else { continue };
            let lit = self.first_tok(ast[init].span.start);
            if !matches!(tokens[lit].kind, Kind::Number | Kind::String) {
                continue;
            }
            // Every read is written as the literal, or the declaration stays.
            let spots: Vec<(usize, NodeId)> = usages.iter().map(|&u| (self.first_tok(ast[u].span.start), u)).collect();
            if spots.iter().any(|&(at, u)| tokens[at].kind != Kind::Ident || self.last_tok(ast[u].span.end) != at || self.locked[at]) {
                continue;
            }
            // A read that is part of an expression of constants is worked out with the others (`k + k` is `10`), not written as the literal.
            if usages.len() > 1 && usages.iter().any(|&u| self.parent[u.index()].is_some_and(|p| matches!(ast[p].kind, NodeKind::Binary { .. } | NodeKind::Unary { .. } | NodeKind::Conditional { .. } | NodeKind::Template { .. }) && self.defines.fold(ast, self.sem, p).is_some())) {
                continue;
            }
            let text = self.text(lit).to_string();
            for (at, usage) in spots {
                let better = match tokens[lit].kind {
                    Kind::Number => shorten_number(&text),
                    // A template stays one (its line breaks cost one byte, not two).
                    _ if text.starts_with('`') => None,
                    _ => best_string(&text, self.string_may_be_template(usage)),
                }
                .unwrap_or_else(|| text.clone());
                if self.is_shorthand_value(usage) {
                    let property = format!("{}:{better}", self.text(at));
                    self.force_text(at, &property);
                } else {
                    self.force_text(at, &better);
                }
            }
            wanted.insert(declarator);
        }
        wanted
    }

    /// `let n = t; f(n); g(n);` is `f(t); g(t);`: see `inlinable_aliases`. The names are tied, so the reads stay as they are.
    fn inline_aliases(&mut self, found: &[(NodeId, (Vec<NodeId>, crate::semantic::SymbolId))], wanted: &mut crate::fxhash::FastSet<NodeId>) {
        for &(declarator, (ref uses, src)) in found {
            let NodeKind::VarDeclarator { target, .. } = self.ast[declarator].kind else { continue };
            let Some(sym) = self.sem.symbol_of(target) else { continue };
            // The reads are written with the name of the source, so each must be one token that nothing else holds.
            if uses.iter().any(|&u| { let at = self.first_tok(self.ast[u].span.start); self.tokens[at].kind != Kind::Ident || self.last_tok(self.ast[u].span.end) != at || self.locked[at] }) {
                continue;
            }
            // A constant that is written at its reads has no declaration to take the name from.
            let source_declarator = self.sem.symbol(src).decl.and_then(|d| self.parent[d.index()]);
            if source_declarator.is_some_and(|d| wanted.contains(&d)) {
                continue;
            }
            self.collapsed.push((sym, src));
            self.aliased.insert(declarator);
            wanted.insert(declarator);
            // The read that goes with the declarator is the one the reads of the alias stand in for: the source is not unused for it.
            if let NodeKind::VarDeclarator { init: Some(init), .. } = self.ast[declarator].kind {
                self.rescued.insert(init);
            }
        }
    }

    /// Whether `node` is a part of what a `new` is applied to: the callee itself, or the object of a member, the callee of a call or the
    /// tag of a template inside it.
    fn in_new_callee(&self, node: NodeId) -> bool {
        let ast = self.ast;
        let mut cur = node;
        while let Some(parent) = self.parent[cur.index()] {
            match ast[parent].kind {
                NodeKind::New { callee, .. } if callee == cur => return true,
                NodeKind::Member { object, .. } if object == cur => cur = parent,
                NodeKind::Call { callee, .. } if callee == cur => cur = parent,
                NodeKind::TaggedTemplate { tag, .. } if tag == cur => cur = parent,
                NodeKind::Chain(inner) if inner == cur => cur = parent,
                _ => return false,
            }
        }
        false
    }

    /// `class X{}; new X` is `new class{}`: see `single_use_classes`.
    fn move_classes(&mut self, found: &[(NodeId, NodeId)], moves: &mut Moves) {
        for &(class, usage) in found {
            let NodeKind::Class { name: Some(name), .. } = self.ast[class].kind else { continue };
            let (from, to) = (self.first_tok(self.ast[class].span.start), self.last_tok(self.ast[class].span.end) + 1);
            let (named, at) = (self.first_tok(self.ast[name].span.start), self.first_tok(self.ast[usage].span.start));
            if self.locked[at] || moves.from.contains_key(&from) || moves.to.contains_key(&at) {
                continue;
            }
            self.dead.push((named, named + 1));
            self.removed.insert(class);
            moves.to.insert(at, (from, to, false));
            moves.from.insert(from, to);
        }
    }

    /// What is written for `n`: the value, for a call that is written as one.
    fn standing(&self, mut n: NodeId) -> NodeId {
        while let Some(&value) = self.stands.get(&n) {
            n = value;
        }
        n
    }

    /// The first token that is written of `n`, where the calls that are written as their value begin with that.
    fn first_written(&self, n: NodeId) -> usize {
        let mut first = self.first_tok(self.ast[n].span.start);
        while let Some(&next) = self.starts_as.get(&first) {
            first = next;
        }
        first
    }

    /// Notes that `call` is written as `value`, in parentheses or not.
    fn stand_for(&mut self, call: NodeId, value: NodeId, parens: bool) {
        self.collapsed_calls.push(call);
        self.away.insert(value);
        if parens {
            return;
        }
        self.stands.insert(call, value);
        self.place.insert(value, call);
        self.starts_as.insert(self.first_tok(self.ast[call].span.start), self.first_tok(self.ast[value].span.start));
    }

    /// Whether the value of a collapsed call can stand where the call stands (see `collapsible_calls`), and then whether it needs parentheses. The
    /// call may itself be a value that is written somewhere else, with nothing around it: it has to stand there too.
    fn collapse_fits(&self, call: NodeId, value: NodeId) -> Option<bool> {
        let (mut slot, mut parens) = (call, false);
        loop {
            parens |= !self.collapse_fits_at(slot, value)?;
            match self.place.get(&slot) {
                Some(&next) => slot = next,
                None => return Some(parens),
            }
        }
    }

    /// Whether the value can stand there as it is, or `None` when it cannot in parentheses either.
    fn collapse_fits_at(&self, call: NodeId, value: NodeId) -> Option<bool> {
        let ast = self.ast;
        let parent = self.parent[call.index()]?;
        // Where the value would be called or deleted, or would be read for something else than its value.
        let blocked = match ast[parent].kind {
            NodeKind::Call { callee, .. } | NodeKind::New { callee, .. } => callee == call,
            NodeKind::TaggedTemplate { tag, .. } => tag == call,
            NodeKind::Unary { op: crate::ast::UnaryOp::Delete, .. } => true,
            _ => false,
        };
        if blocked || self.in_new_callee(call) || self.in_for_head(call) {
            return None;
        }
        let first = self.first_written(value);
        let starts_a_declaration = matches!(self.text(first), "function" | "class" | "{" | "async" | "let");
        if starts_a_declaration && self.starts_statement(call) {
            return Some(false);
        }
        // The value stands where the call stood: what is written around it was decided for a call.
        let value = self.standing(value);
        // `undefined` and `Infinity` are names here, and `void 0` and `1/0` in the output.
        if let NodeKind::Ident(name) = ast[value].kind {
            let written = match ast.atom(name) {
                _ if self.sem.symbol_of(value).is_some() => 0,
                "undefined" => 1,
                "Infinity" => 2,
                _ => 0,
            };
            let holds = match ast[parent].kind {
                NodeKind::Member { object, .. } => object == call,
                NodeKind::Binary { op: crate::ast::BinOp::Exp, left, .. } if written == 1 => left == call,
                NodeKind::Binary { op, .. } => written == 2 && !matches!(op, crate::ast::BinOp::LogAnd | crate::ast::BinOp::LogOr | crate::ast::BinOp::Nullish),
                NodeKind::Unary { .. } => written == 2,
                _ => false,
            };
            if written != 0 && holds {
                return Some(false);
            }
        }
        Some(self.fits(value, call, parent) && !matches!(ast[value].kind, NodeKind::Sequence(_) | NodeKind::Yield { .. }) || match ast[value].kind {
            NodeKind::Ident(_) | NodeKind::Str(_) | NodeKind::Num(_) | NodeKind::Template { .. } | NodeKind::Array(_) => true,
            NodeKind::Member { .. } | NodeKind::Call { .. } => !self.has_chain_or_new(value),
            // Conditions, and what is returned or thrown, take any expression.
            _ => match ast[parent].kind {
                NodeKind::If { test: at, .. } | NodeKind::While { test: at, .. } | NodeKind::DoWhile { test: at, .. } | NodeKind::Switch { disc: at, .. } | NodeKind::Return(Some(at)) | NodeKind::Throw(at) => at == call,
                NodeKind::ExprStmt(_) => matches!(ast[value].kind, NodeKind::Sequence(_)),
                _ => false,
            },
        })
    }

    /// The arguments of a collapsed call that are written where its parameters are read; the rest of `list`, the tokens that hold the arguments,
    /// goes. Nothing is changed when one does not fit.
    fn place_arguments(&mut self, c: &Collapse, list: (usize, usize), moves: &mut Moves) -> bool {
        let ast = self.ast;
        let mut placed: Vec<(usize, NodeId, NodeId, (usize, usize, bool))> = Vec::new();
        for &(read, arg) in &c.values {
            let at = self.first_tok(ast[read].span.start);
            let (from, to) = (self.first_tok(ast[arg].span.start), self.last_tok(ast[arg].span.end) + 1);
            if self.locked[at] || moves.to.contains_key(&at) || moves.from.contains_key(&from) || moves.keyed.contains(&at) {
                return false;
            }
            let Some(parent) = self.parent[read.index()] else { return false };
            if self.in_for_head(read) || self.is_shorthand_value(read) {
                return false;
            }
            let opens = matches!(self.text(self.first_written(arg)), "function" | "class" | "{" | "async" | "let");
            let whole = if read == c.value { self.collapse_fits(c.call, arg) } else { Some(true) };
            if opens && self.first_tok(ast[c.value].span.start) == at || whole.is_none() {
                return false;
            }
            let plain = whole == Some(false) || whole == Some(true) && read != c.value && !self.in_new_callee(read) && !ast[read].has(flags::PARENTHESIZED) && self.fits(arg, read, parent) || matches!(ast[arg].kind, NodeKind::This);
            placed.push((at, read, arg, (from, to, !plain)));
        }
        for &read in &c.missing {
            let fits = self.parent[read.index()].is_some_and(|p| match ast[p].kind {
                NodeKind::Call { callee, .. } | NodeKind::New { callee, .. } => callee != read,
                NodeKind::Property { .. } => !self.is_shorthand_value(read),
                NodeKind::Array(_) | NodeKind::Return(_) | NodeKind::Conditional { .. } | NodeKind::Template { .. } => true,
                NodeKind::Function { body, .. } => body == read,
                _ => false,
            });
            let at = self.first_tok(ast[read].span.start);
            if !fits || self.locked[at] || moves.to.contains_key(&at) {
                return false;
            }
        }
        for &read in &c.missing {
            self.force_text(self.first_tok(ast[read].span.start), "void 0");
        }
        let mut from = list.0;
        placed.sort_unstable_by_key(|p| p.3.0);
        for &(at, read, arg, to) in &placed {
            if matches!(ast[arg].kind, NodeKind::This) {
                self.force_text(at, "this");
                continue;
            }
            self.dead.push((from, to.0));
            from = to.1;
            moves.to.insert(at, to);
            moves.sites.insert(at, read);
            moves.from.insert(to.0, to.1);
            if !to.2 {
                self.place.insert(arg, read);
                self.stands.insert(read, arg);
                self.starts_as.insert(at, to.0);
            }
        }
        self.dead.push((from, list.1));
        true
    }

    /// A call of a function that is only its returned value is written as the value: see `collapsible_calls`. The parameters that stand for
    /// arguments, with those.
    fn collapse_calls(&mut self, found: &[Collapse], moves: &mut Moves) -> Vec<(crate::semantic::SymbolId, crate::semantic::SymbolId)> {
        let ast = self.ast;
        let mut out = std::mem::take(&mut self.collapsed);
        for c in found {
            let (call, value) = (c.call, c.value);
            if !self.renames && !(c.symbols.is_empty() && c.outer.is_empty()) {
                continue;
            }
            if c.body {
                if let NodeKind::Call { callee, .. } = ast[call].kind {
                    // Only an arrow function has the `this` of the call.
                    let this = c.values.iter().any(|&(_, arg)| matches!(ast[arg].kind, NodeKind::This));
                    if (!this || ast[callee].has(flags::ARROW)) && self.give_nothing(c, callee, moves) {
                        out.extend(c.symbols.iter().copied());
                    }
                }
                continue;
            }
            let Some(parens) = self.collapse_fits(call, value) else { continue };
            let lead = (self.first_tok(ast[call].span.start), self.first_tok(ast[value].span.start));
            let trail = (self.last_tok(ast[value].span.end) + 1, self.last_tok(ast[call].span.end) + 1);
            if lead.0 >= lead.1 || trail.0 >= trail.1 || (lead.0..lead.1).chain(trail.0..trail.1).any(|i| self.locked[i]) {
                continue;
            }
            if !self.place_arguments(c, (trail.0, trail.1 - usize::from(parens)), moves) {
                continue;
            }
            self.dead.push((lead.0 + usize::from(parens), lead.1));
            if parens {
                self.force_text(lead.0, "(");
                self.force_text(trail.1 - 1, ")");
            }
            self.stand_for(call, value, parens);
            self.rescued.extend(c.uses.iter().map(|&(_, arg)| arg));
            out.extend(c.symbols.iter().copied());
            self.collapsed_outer.extend(c.outer.iter().copied());
        }
        out
    }

    /// `((a, b) => { .. })(x, y)` is `(() => { .. })()` with `x` and `y` in the body, where they are the same as the parameters.
    fn give_nothing(&mut self, c: &Collapse, function: NodeId, moves: &mut Moves) -> bool {
        let ast = self.ast;
        let (NodeKind::Function { params, body, .. }, NodeKind::Call { callee, args, .. }) = (ast[function].kind, ast[c.call].kind) else { return false };
        let (Some(&first), Some(&last)) = (ast.list(params).first(), ast.list(params).last()) else { return false };
        let (from, to) = (self.first_tok(ast[first].span.start), self.last_tok(ast[last].span.end) + 1);
        // One name in front of `=>`, without parentheses.
        let bare = from == 0 || !self.is(from - 1, Punct::LParen) || self.first_tok(ast[function].span.start) == from;
        let to = if self.is(to, Punct::Comma) { to + 1 } else { to };
        let body = self.first_tok(ast[body].span.start);
        if (from..to).any(|i| self.locked[i] || moves.to.contains_key(&i)) || (bare && (to != from + 1 || !self.is(to, Punct::Arrow))) || (!bare && !self.is(to, Punct::RParen)) || to >= body {
            return false;
        }
        let mut open = self.last_tok(ast[callee].span.end) + 1;
        while self.is(open, Punct::RParen) {
            open += 1;
        }
        let close = self.last_tok(ast[c.call].span.end);
        if !self.is(open, Punct::LParen) || !self.is(close, Punct::RParen) || (open..=close).any(|i| self.locked[i]) || (args.is_empty() && open + 1 != close) || !self.place_arguments(c, (open + 1, close), moves) {
            return false;
        }
        if bare {
            self.force_text(from, "()");
        } else {
            // They stay: only what has one name in them is written without.
            if ast[function].has(flags::ARROW) {
                self.force(from - 1, Action::Keep);
                self.force(to, Action::Keep);
            }
            self.dead.push((from, to));
        }
        self.emptied.insert(function);
        self.collapsed_calls.push(c.call);
        self.rescued.extend(c.uses.iter().map(|&(_, arg)| arg));
        self.collapsed_outer.extend(c.outer.iter().copied());
        true
    }

    /// A function that is called once, where it is written (see `single_use_values`), and is only its returned value: the value is written there,
    /// with the call's arguments for its parameters.
    fn collapse_relocated(&mut self, decl: NodeId, usage: NodeId, moves: &mut Moves) -> bool {
        let ast = self.ast;
        let Some(call) = self.parent[usage.index()] else { return false };
        if !matches!(ast[call].kind, NodeKind::Call { callee, .. } if callee == usage) {
            return false;
        }
        let Some(c) = collapse_shape(self.locals, call, decl).filter(|c| !c.body) else { return false };
        if !self.renames && !(c.symbols.is_empty() && c.outer.is_empty()) {
            return false;
        }
        let Some(parens) = self.collapse_fits(call, c.value) else { return false };
        let (from, to) = (self.first_tok(ast[c.value].span.start), self.last_tok(ast[c.value].span.end) + 1);
        let (start, end) = (self.first_tok(ast[decl].span.start), self.last_tok(ast[decl].span.end) + 1);
        let at = self.first_tok(ast[usage].span.start);
        let rest = (at + 1, self.last_tok(ast[call].span.end) + 1);
        if rest.0 >= rest.1 || (rest.0..rest.1).any(|i| self.locked[i]) || moves.from.contains_key(&from) || moves.to.keys().any(|&k| k >= rest.0 && k < rest.1) {
            return false;
        }
        if !self.place_arguments(&c, rest, moves) {
            return false;
        }
        self.dead.push((start, from));
        self.dead.push((to, end));
        self.removed.insert(decl);
        moves.to.insert(at, (from, to, parens));
        moves.from.insert(from, to);
        self.collapsed.extend(c.symbols.iter().copied());
        self.stand_for(call, c.value, parens);
        self.collapsed_outer.extend(c.outer.iter().copied());
        self.rescued.extend(c.uses.iter().map(|&(_, arg)| arg));
        true
    }

    /// A function, object or array that is named once is written there: see `single_use_values`.
    fn move_single_uses(&mut self, uses: &[(NodeId, NodeId, NodeId)], moves: &mut Moves) {
        let by_start: crate::fxhash::FastMap<usize, usize> = moves.to.iter().map(|(&at, &(from, _, _))| (from, at)).collect();
        for &(decl, value, usage) in uses {
            let (from, to) = (self.first_tok(self.ast[value].span.start), self.last_tok(self.ast[value].span.end) + 1);
            let (start, end) = (self.first_tok(self.ast[decl].span.start), self.last_tok(self.ast[decl].span.end) + 1);
            let at = self.first_tok(self.ast[usage].span.start);
            if self.locked[at] || self.removed.contains(&decl) || moves.from.contains_key(&from) || moves.to.contains_key(&at) {
                continue;
            }
            if value == decl && self.collapse_relocated(decl, usage, moves) {
                continue;
            }
            if value == decl {
                let NodeKind::Function { name: Some(name), .. } = self.ast[decl].kind else { continue };
                let named = self.first_tok(self.ast[name].span.start);
                self.dead.push((named, named + 1));
            } else {
                self.dead.push((start, from));
                self.dead.push((to, end));
            }
            self.removed.insert(decl);
            if self.ast[usage].has(flags::SHORTHAND) || self.parent[usage.index()].is_some_and(|p| matches!(self.ast[p].kind, NodeKind::Property { key, .. } if self.ast[key].span.start == self.ast[usage].span.start)) {
                moves.keyed.insert(at);
            }
            // A function that is called where it stands: at the start of a statement it would be read as a declaration.
            let called = value == decl && self.parent[usage.index()].is_some_and(|p| matches!(self.ast[p].kind, NodeKind::Call { callee, .. } if callee == usage));
            let parens = called && {
                // Where the call is written, if it is a value that moves and starts with the name: a call that starts a statement there.
                let mut site = usage;
                loop {
                    let first = self.first_tok(self.ast[site].span.start);
                    match by_start.get(&first).copied().filter(|&a| a != at) {
                        Some(a) => match (moves.to.get(&a), moves.sites.get(&a)) {
                            (Some(&(_, _, parenthesized)), Some(&next)) if !parenthesized && next != site => site = next,
                            _ => break false,
                        },
                        None => break self.starts_statement(site),
                    }
                }
            };
            // A function that is only called where it is written is an arrow function (in parentheses, as the callee of its call).
            let arrow = called && self.arrowed(decl, false);
            if arrow {
                self.arrow_decls.insert(decl);
            }
            if called {
                let given = self.parent[usage.index()].and_then(|call| collapse_shape(self.locals, call, decl)).filter(|c| c.body && (self.renames || c.symbols.is_empty() && c.outer.is_empty()));
                if let Some(c) = given.filter(|c| arrow || !c.values.iter().any(|&(_, arg)| matches!(self.ast[arg].kind, NodeKind::This))) {
                    if self.give_nothing(&c, decl, moves) {
                        self.collapsed.extend(c.symbols.iter().copied());
                        if arrow {
                            self.empty_head(decl);
                        }
                    }
                }
            }
            moves.to.insert(at, (from, to, parens || arrow));
            moves.from.insert(from, to);
        }
    }

    /// `let a = f(); g(a);` is `g(f());`: see `movable_values`.
    fn move_values(&mut self, tree: &Walk, mut gone: crate::fxhash::FastSet<NodeId>, unused: &Unused) -> Moves {
        let ast = self.ast;
        gone.extend(unused.declarators.iter().copied());
        gone.extend(unused.statements.iter().copied());
        let mut found: Vec<(NodeId, NodeId)> = movable_values(ast, self.sem, tree, &crate::define::Defines::default(), &gone, self.shared_top).into_iter().collect();
        found.sort_unstable_by_key(|&(d, _)| d.index());
        let moved: crate::fxhash::FastSet<NodeId> = found.iter().map(|&(d, _)| d).collect();
        let mut moves = Moves::default();
        for (declarator, usage) in found {
            let (Some(statement), NodeKind::VarDeclarator { init: Some(init), .. }) = (self.parent[declarator.index()], ast[declarator].kind) else { continue };
            let NodeKind::VarDecl { decls, .. } = ast[statement].kind else { continue };
            let (from, to) = (self.first_tok(ast[init].span.start), self.last_tok(ast[init].span.end) + 1);
            let at = self.first_tok(ast[usage].span.start);
            if ast.list(decls).len() == 1 {
                self.dead.push((self.first_tok(ast[statement].span.start), from));
                self.dead.push((to, self.last_tok(ast[statement].span.end) + 1));
                self.removed.insert(statement);
            } else {
                let (start, end) = (self.first_tok(ast[declarator].span.start), self.last_tok(ast[declarator].span.end) + 1);
                // The comma that goes is the one toward a declarator that stays: after this one if any does there, else before it.
                if ast.list(decls).iter().skip_while(|&&d| d != declarator).skip(1).any(|d| !moved.contains(d)) {
                    self.dead.push((start, from));
                    self.dead.push((to, end + 1));
                } else {
                    self.dead.push((start - 1, from));
                    self.dead.push((to, end));
                }
            }
            // Anything but a name, a plain member or call, a string or an array is put in parentheses: what is written around the read
            // was decided for a name.
            // Inside what `new` is applied to, a call that is written there ends the callee: `new (a().b)()` is not `new a().b()`.
            let in_new_callee = self.in_new_callee(usage);
            // Where the read stands at the start of a statement (`if (!a) f()` is `a || f()`), a value that starts with `function`, `class` or `{`
            // would be read as a declaration or a block.
            let starts_a_declaration = {
                let first = self.first_tok(ast[init].span.start);
                matches!(self.text(first), "function" | "class" | "{" | "async")
            };
            // Where the read stands, what the parent allows decides whether the value needs them.
            let fits = !in_new_callee && !(starts_a_declaration && self.starts_statement(usage)) && !ast[usage].has(flags::PARENTHESIZED) && !self.in_for_head(usage) && self.parent[usage.index()].is_some_and(|p| self.fits(init, usage, p) && !matches!(ast[init].kind, NodeKind::Sequence(_) | NodeKind::Yield { .. }));
            let plain = fits || match ast[init].kind {
                NodeKind::Ident(_) => true,
                _ if in_new_callee || starts_a_declaration => false,
                NodeKind::Str(_) | NodeKind::Template { .. } | NodeKind::Array(_) => true,
                NodeKind::Member { .. } | NodeKind::Call { .. } => !self.has_chain_or_new(init),
                _ => false,
            };
            moves.to.insert(at, (from, to, !plain));
            moves.sites.insert(at, usage);
            if plain {
                self.place.insert(init, usage);
            }
            moves.from.insert(from, to);
        }
        moves
    }

    /// Names declared inside a function that nothing reads: see `unused_items`.
    fn remove_unused_locals(&mut self, unused: &Unused) -> crate::fxhash::FastSet<NodeId> {
        let ast = self.ast;
        for &stmt in &unused.statements {
            let (from, to) = (self.first_tok(ast[stmt].span.start), self.last_tok(ast[stmt].span.end) + 1);
            self.dead.push((from, to));
            self.removed.insert(stmt);
        }
        unused.declarators.clone()
    }

    /// Leave out the declarators in `wanted`: a statement whose declarators all go is left out whole, and in one that keeps some the
    /// declarators that go are cut with their commas.
    fn drop_declarators(&mut self, wanted: &crate::fxhash::FastSet<NodeId>) {
        let ast = self.ast;
        let mut statements: Vec<NodeId> = wanted.iter().filter_map(|d| self.parent[d.index()]).filter(|&p| matches!(ast[p].kind, NodeKind::VarDecl { .. })).collect();
        statements.sort_unstable_by_key(|s| s.index());
        statements.dedup();
        for stmt in statements {
            let NodeKind::VarDecl { decls, .. } = ast[stmt].kind else { continue };
            let list = ast.list(decls);
            let gone: Vec<bool> = list.iter().map(|d| wanted.contains(d)).collect();
            if gone.iter().all(|&g| g) {
                let (from, to) = (self.first_tok(ast[stmt].span.start), self.last_tok(ast[stmt].span.end) + 1);
                self.dead.push((from, to));
                self.removed.insert(stmt);
                continue;
            }
            for (k, &d) in list.iter().enumerate() {
                if !gone[k] {
                    continue;
                }
                let (start, end) = (self.first_tok(ast[d].span.start), self.last_tok(ast[d].span.end) + 1);
                let kept_after = gone[k + 1..].iter().any(|&g| !g);
                if kept_after {
                    let next = self.first_tok(ast[list[k + 1]].span.start);
                    self.dead.push((start, next));
                } else if start > 0 && self.is(start - 1, Punct::Comma) {
                    self.dead.push((start - 1, end));
                }
            }
        }
    }

    fn first_tok(&self, pos: u32) -> usize {
        let mut i = self.tok_start_at.get((pos >> BLOCK_BITS) as usize).map_or(self.tokens.len(), |&b| b as usize);
        while i < self.tokens.len() && self.tokens[i].start < pos {
            i += 1;
        }
        i
    }

    fn last_tok(&self, end: u32) -> usize {
        let mut i = self.tok_end_at.get((end >> BLOCK_BITS) as usize).map_or(self.tokens.len(), |&b| b as usize);
        while i < self.tokens.len() && self.tokens[i].end <= end {
            i += 1;
        }
        i.saturating_sub(1)
    }

    fn text(&self, i: usize) -> &str {
        let t = &self.tokens[i];
        &self.source[t.start as usize..t.end as usize]
    }

    fn is(&self, i: usize, p: Punct) -> bool {
        self.tokens.get(i).is_some_and(|t| t.is(p))
    }

    fn kw(&self, i: usize, k: Kw) -> bool {
        self.tokens.get(i).is_some_and(|t| t.kind == Kind::Keyword(k))
    }

    /// Whether the string `n` stands where a template literal means the same: the value of a variable or property, an assignment, an array
    /// element, a returned value or an argument. Not a directive, a key, a module name or the operand of an operator, and not what
    /// `require` is given (other tools read that as a string).
    fn string_may_be_template(&self, n: NodeId) -> bool {
        // An es5 output has no template literals.
        if self.legacy {
            return false;
        }
        let Some(parent) = self.parent[n.index()] else { return false };
        match self.ast[parent].kind {
            NodeKind::VarDeclarator { init, .. } => init == Some(n),
            NodeKind::Assign { value, .. } | NodeKind::Property { value, .. } => value == n && !self.ast[parent].has(flags::SHORTHAND),
            NodeKind::Array(_) | NodeKind::Return(_) => true,
            NodeKind::Call { callee, .. } => callee != n && !matches!(self.ast[callee].kind, NodeKind::Ident(a) if self.ast.atom(a) == "require"),
            _ => false,
        }
    }

    /// Whether a template at `n` is where a string stands as a value and cannot be taken for a directive or a key.
    fn template_stands_as_value(&self, n: NodeId) -> bool {
        let Some(parent) = self.parent[n.index()] else { return false };
        match self.ast[parent].kind {
            NodeKind::VarDeclarator { init, .. } => init == Some(n),
            NodeKind::Assign { value, .. } | NodeKind::Property { value, .. } => value == n && !self.ast[parent].has(flags::SHORTHAND),
            NodeKind::Array(_) | NodeKind::Return(_) => true,
            NodeKind::Call { callee, .. } => callee != n,
            _ => false,
        }
    }

    /// The action that writes `text` in place of a token.
    fn text_action(&mut self, text: &str) -> Action {
        if let Some(&id) = self.text_index.get(text) {
            return Action::Text(id);
        }
        self.texts.push(text.to_string());
        let id = self.texts_from + self.texts.len() as u32 - 1;
        self.text_index.insert(text.to_string(), id);
        Action::Text(id)
    }

    fn set_text(&mut self, i: usize, text: &str) {
        let action = self.text_action(text);
        self.set(i, action);
    }

    fn set(&mut self, i: usize, action: Action) {
        if self.locked.get(i) == Some(&true) {
            return;
        }
        if let Some(slot) = self.actions.get_mut(i) {
            *slot = action;
        }
    }

    /// As `set`, and nothing set later changes it.
    fn force(&mut self, i: usize, action: Action) {
        if let Some(slot) = self.actions.get_mut(i) {
            *slot = action;
            self.locked[i] = true;
        }
    }

    fn force_text(&mut self, i: usize, text: &str) {
        let action = self.text_action(text);
        self.force(i, action);
    }

    /// An expression of constants only (`1 << 4`, `"a" + "b"`, `` `x${"y"}` ``, `2 > 1`) written as the one value it has, when that is shorter.
    fn fold_constant(&mut self, n: NodeId) -> bool {
        let (ast, tokens) = (self.ast, self.tokens);
        let node = &ast[n];
        if !matches!(node.kind, NodeKind::Binary { .. } | NodeKind::Unary { .. } | NodeKind::Template { .. } | NodeKind::Conditional { .. } | NodeKind::Chain(_)) {
            return false;
        }
        // The template of a tagged template is what the tag is called with: its strings, not a value.
        if matches!(node.kind, NodeKind::Template { .. }) && self.parent[n.index()].is_some_and(|p| matches!(ast[p].kind, NodeKind::TaggedTemplate { .. })) {
            return false;
        }
        let Some(value) = self.defines.fold(ast, self.sem, n) else { return false };
        use crate::define::Const;
        let text = match value {
            Const::Num(v) if v.is_finite() && v.is_sign_negative() && v != 0.0 => format!("-{}", shortest(-v)),
            Const::Num(v) if v.is_finite() && !v.is_sign_negative() => shortest(v),
            Const::Num(_) => return false,
            Const::Str(s) => self.sum_as_written(n).unwrap_or_else(|| string_literal(&s)),
            Const::Bool(b) => (if b { "!0" } else { "!1" }).to_string(),
            Const::Null => "null".to_string(),
            Const::Undefined => "void 0".to_string(),
        };
        let (first, last) = (self.first_tok(node.span.start), self.last_tok(node.span.end));
        if last < first || last >= tokens.len() || self.locked[first] || self.folded.iter().any(|&(a, b)| a <= first && last <= b) {
            return false;
        }
        let original: usize = (first..=last).map(|i| (tokens[i].end - tokens[i].start) as usize).sum();
        if text.len() >= original {
            return false;
        }
        // A sign next to a sign would read as `--`; a unary expression where a member access, a call or `**` follows needs parentheses.
        let unary = !text.starts_with(|c: char| c.is_ascii_digit() || c == '"' || c == '\'' || c == 'n');
        if text.starts_with('-') && first > 0 && (self.is(first - 1, Punct::Minus) || self.is(first - 1, Punct::MinusMinus)) {
            return false;
        }
        let wrap = unary && (tokens.get(last + 1).is_some_and(|t| matches!(t.kind, Kind::Punct(Punct::Dot | Punct::QuestionDot | Punct::LBracket | Punct::LParen | Punct::StarStar) | Kind::NoSubTemplate | Kind::TemplateHead)) || (first > 0 && (self.kw(first - 1, Kw::Extends) || self.kw(first - 1, Kw::New))));
        // A number is followed by `.` only inside parentheses already.
        let text = if wrap { format!("({text})") } else { text };
        self.force_text(first, &text);
        if last > first {
            self.dead.push((first + 1, last + 1));
        }
        self.folded.push((first, last));
        true
    }

    /// The strings of a sum of strings only, as one string with the text they are written with (see `strings_as_written`).
    fn sum_as_written(&self, n: NodeId) -> Option<String> {
        let (mut parts, mut at) = (Vec::new(), n);
        while let NodeKind::Binary { op: crate::ast::BinOp::Add, left, right } = self.ast[at].kind {
            parts.push(right);
            at = left;
        }
        if parts.is_empty() {
            return None;
        }
        parts.push(at);
        parts.reverse();
        self.strings_as_written(&parts)
    }

    /// String literals as one, each with its escapes as they are: a table of `\xaa` and `\u02c1` compresses better than the characters do.
    fn strings_as_written(&self, parts: &[NodeId]) -> Option<String> {
        let mut text = String::new();
        for &part in parts {
            let NodeKind::Str(_) = self.ast[part].kind else { return None };
            let i = self.first_tok(self.ast[part].span.start);
            let token = self.tokens.get(i).filter(|t| t.kind == Kind::String).map(|_| self.text(i))?;
            let token = requote(token).unwrap_or_else(|| token.to_string());
            if text.is_empty() {
                text = token;
            } else {
                text = join_literals(&text, &token)?;
            }
        }
        Some(text)
    }

    /// `x + "a" + "b"` is `x + "ab"`: the constants at the end of a sum, from the first that is a string, are one string. (A sum of constants
    /// only is a constant, see `fold_constant`.)
    fn join_strings(&mut self, n: NodeId) {
        use crate::{ast::BinOp, define::Const};
        let (ast, tokens) = (self.ast, self.tokens);
        let sum = |n: NodeId| match ast[n].kind {
            NodeKind::Binary { op: BinOp::Add, left, right } => Some((left, right)),
            _ => None,
        };
        // (Most sums end in a name: asked first, before anything is worked out.)
        let constant = |n: NodeId| !matches!(ast[n].kind, NodeKind::Ident(_) | NodeKind::Call { .. } | NodeKind::Member { .. }) && !ast[n].has(flags::PARENTHESIZED);
        let Some((mut left, last)) = sum(n) else { return };
        if !constant(last) || sum(left).is_none() || ast[left].has(flags::PARENTHESIZED) {
            return;
        }
        // The sum that goes on with another constant is looked at instead of this one.
        if let Some(p) = self.parent[n.index()] {
            if !ast[n].has(flags::PARENTHESIZED) && sum(p).is_some_and(|(l, r)| l == n && constant(r) && self.defines.fold(ast, self.sem, r).is_some()) {
                return;
            }
        }
        let Some(end) = self.defines.fold(ast, self.sem, last) else { return };
        let mut run = vec![(last, end)];
        while let Some((l, r)) = sum(left).filter(|&(_, r)| !ast[left].has(flags::PARENTHESIZED) && constant(r)) {
            let Some(value) = self.defines.fold(ast, self.sem, r) else { break };
            run.push((r, value));
            left = l;
        }
        while run.last().is_some_and(|(_, value)| !matches!(value, Const::Str(_))) {
            run.pop();
        }
        if run.len() < 2 {
            return;
        }
        let mut joined = String::new();
        for (_, value) in run.iter().rev() {
            let Some(text) = value.to_text() else { return };
            joined.push_str(&text);
        }
        let parts: Vec<NodeId> = run.iter().rev().map(|&(part, _)| part).collect();
        let text = self.strings_as_written(&parts).unwrap_or_else(|| string_literal(&joined));
        let (first, last) = (self.first_tok(ast[run[run.len() - 1].0].span.start), self.last_tok(ast[last].span.end));
        if last < first || last >= tokens.len() || (first..=last).any(|i| self.locked[i]) || self.folded.iter().any(|&(a, b)| a <= last && first <= b) {
            return;
        }
        let original: usize = (first..=last).map(|i| (tokens[i].end - tokens[i].start) as usize).sum();
        if text.len() >= original {
            return;
        }
        self.force_text(first, &text);
        self.dead.push((first + 1, last + 1));
        self.folded.push((first, last));
    }

    /// `a || b`, `a && b` and `a ?? b` where `a` is a constant: the one operand that is the value. `undefined || x` is `x`, `1 || f()` is `1`.
    fn fold_logical(&mut self, n: NodeId) -> bool {
        let (ast, tokens) = (self.ast, self.tokens);
        let NodeKind::Binary { op: op @ (crate::ast::BinOp::LogAnd | crate::ast::BinOp::LogOr | crate::ast::BinOp::Nullish), left, right } = ast[n].kind else { return false };
        let (first_token, last_token) = (self.first_tok(ast[n].span.start), self.last_tok(ast[n].span.end));
        if self.folded.iter().any(|&(a, b)| a <= first_token && last_token <= b) {
            return false;
        }
        let Some(c) = self.defines.fold(ast, self.sem, left) else { return false };
        // Where the value is used as a reference (`this` of a call, what `delete` deletes), the operand alone would mean something else.
        if let Some(parent) = self.parent[n.index()] {
            match ast[parent].kind {
                NodeKind::Call { callee, .. } | NodeKind::New { callee, .. } if callee == n => return false,
                NodeKind::TaggedTemplate { tag, .. } if tag == n => return false,
                NodeKind::Unary { op: UnaryOp::Delete, .. } => return false,
                _ => {}
            }
        }
        let keeps_left = match op {
            crate::ast::BinOp::LogAnd => !c.truthy(),
            crate::ast::BinOp::LogOr => c.truthy(),
            _ => !c.nullish(),
        };
        // The operator: after the `)` that close the parentheses the left operand is written in.
        let mut at = self.last_tok(ast[left].span.end) + 1;
        let mut closers = 0;
        while self.is(at, Punct::RParen) {
            closers += 1;
            at += 1;
        }
        if !(self.is(at, Punct::PipePipe) || self.is(at, Punct::AmpAmp) || self.is(at, Punct::QuestionQuestion)) || self.locked[at] {
            return false;
        }
        if keeps_left {
            // The right operand, in the parentheses it has, goes. (Those in front of it: the first `(` of `(f)(x)` is its own.)
            let opens = self.first_tok(ast[right].span.start).saturating_sub(at + 1);
            let end = self.last_tok(ast[right].span.end) + opens;
            if end >= tokens.len() {
                return false;
            }
            self.dead.push((at, end + 1));
        } else {
            let first = self.first_tok(ast[left].span.start).saturating_sub(closers);
            if first > at {
                return false;
            }
            // What starts a statement or an arrow's body would be read as a declaration or a block: `false || { a: 1 }` stays.
            if self.is_bad_start(at + 1) && self.starts(n, self.is(at + 1, Punct::LBrace)) {
                return false;
            }
            self.dead.push((first, at + 1));
        }
        true
    }

    /// Visits every node in `order`, the order of `walk`: a node, then what is in it, the last first.
    fn visit_all(&mut self, order: &[NodeId]) {
        let long = long_list();
        let Some((owner, list)) = (self.source.len() >= long && crate::par::workers() > 1).then(|| self.longest_list(long)).flatten() else {
            order.iter().for_each(|&n| self.visit(n));
            return;
        };
        let at = order.iter().position(|&n| n == owner).expect("a node of the tree");
        order[..=at].iter().for_each(|&n| self.visit(n));
        let inside = &order[at + 1..];
        // A few for each thread: one that has a long statement does not hold up the rest.
        let size = (ast_size(self.ast, owner) / (crate::par::workers() * 3)).max(long / 8);
        let done = self.visit_side_by_side(list, inside, size);
        inside[done..].iter().for_each(|&n| self.visit(n));
    }

    /// The block (or program) whose statements are worth sharing out: the first on the way to the biggest statement where no statement is most of it.
    fn longest_list(&self, long: usize) -> Option<(NodeId, crate::ast::List)> {
        let ast = self.ast;
        let size = |n: NodeId| ast_size(ast, n);
        let mut n = ast.root;
        while size(n) >= long {
            let mut biggest: Option<NodeId> = None;
            ast.for_each_child(n, |c| if biggest.is_none_or(|b| size(c) > size(b)) { biggest = Some(c) });
            let biggest = biggest?;
            if let NodeKind::Program(list) | NodeKind::Block(list) = ast[n].kind {
                if size(biggest) <= size(n) / 2 {
                    return Some((n, list));
                }
            }
            n = biggest;
        }
        None
    }

    /// Visits the statements of `list`, whose nodes `inside` starts with, in stretches: a context of its own for each, and what they decided is put
    /// together here. How many nodes were visited: none if a stretch turned out to depend on what another decided.
    fn visit_side_by_side(&mut self, list: crate::ast::List, inside: &[NodeId], bytes: usize) -> usize {
        let ast = self.ast;
        let items = ast.list(list);
        // Where the nodes of each statement begin in `inside`: the last statement comes first.
        let mut begins = vec![0; items.len()];
        let mut at = 0;
        for (k, &item) in items.iter().enumerate().rev() {
            while inside[at] != item {
                at += 1;
            }
            begins[k] = at;
        }
        let mut stack = vec![items[0]];
        while let Some(n) = stack.pop() {
            at += 1;
            ast.for_each_child(n, |c| stack.push(c));
        }
        let end = at;
        // The stretches, as they are visited: from the last statement to the first.
        let mut stretches: Vec<std::ops::Range<usize>> = Vec::new();
        let start_of = |k: usize| ast[items[k]].span.start as usize;
        let mut to = items.len();
        for k in (0..items.len()).rev() {
            let stop = if to == items.len() { ast[items[to - 1]].span.end as usize } else { start_of(to) };
            if k == 0 || stop.saturating_sub(start_of(k)) >= bytes {
                stretches.push(k..to);
                to = k;
            }
        }
        if stretches.len() < 2 {
            return 0;
        }
        let seed = &*self;
        let parts: Vec<Ctx> = crate::par::map(stretches.len(), |i| {
            let s = &stretches[i];
            let to = if s.end == items.len() { seed.last_tok(ast[items[s.end - 1]].span.end) + 1 } else { seed.first_tok(ast[items[s.end]].span.start) };
            let mut ctx = seed.stretch(seed.first_tok(ast[items[s.start]].span.start)..to);
            let nodes = begins[s.end - 1]..if s.start == 0 { end } else { begins[s.start - 1] };
            inside[nodes].iter().for_each(|&n| ctx.visit(n));
            ctx
        });
        let agree = Slots::agree(parts.iter().map(|p| &p.actions))
            && Slots::agree(parts.iter().map(|p| &p.locked))
            && Slots::agree(parts.iter().map(|p| &p.gone))
            && Slots::agree(parts.iter().map(|p| &p.closers))
            && Slots::agree(parts.iter().map(|p| &p.bangs))
            && Slots::agree(parts.iter().map(|p| &p.bodies));
        if !agree {
            return 0;
        }
        let first_text = self.texts_from + self.texts.len() as u32;
        for part in parts {
            self.actions.take(&part.actions);
            self.locked.take(&part.locked);
            self.gone.take(&part.gone);
            self.closers.take(&part.closers);
            self.bangs.take(&part.bangs);
            self.bodies.take(&part.bodies);
            // The numbers of the texts are the part's own.
            let numbers: Vec<Action> = part.texts.iter().map(|text| self.text_action(text)).collect();
            for action in &mut self.actions.all[part.actions.own.clone()] {
                if let Action::Text(id) = *action {
                    if id >= first_text {
                        *action = numbers[(id - first_text) as usize];
                    }
                }
            }
            self.dead.extend(part.dead);
            self.folded.extend(part.folded);
            self.kept_semi.extend(part.kept_semi);
            self.typeofs.extend(part.typeofs);
            self.own_assigns.extend(part.own_assigns);
            self.null_forms.extend(part.null_forms);
            self.dropped.extend(part.dropped);
            self.anchor_at.extend(part.anchor_at);
            self.swaps.extend(part.swaps);
            self.done.extend(part.done);
            self.visited.extend(part.visited);
            self.as_expr.extend(part.as_expr);
            self.levels.extend(part.levels);
            self.inlined.extend(part.inlined);
            self.seq_returns.extend(part.seq_returns);
            self.listed.extend(part.listed);
            self.joined_ifs.extend(part.joined_ifs);
            self.merged_guards.extend(part.merged_guards);
            self.consumed.extend(part.consumed);
            self.removed.extend(part.removed);
        }
        end
    }

    fn visit(&mut self, n: NodeId) {
        let ast = self.ast;
        let node = &ast[n];
        if self.fold_constant(n) || self.fold_logical(n) {
            return;
        }
        if node.has(flags::PARENTHESIZED) {
            self.drop_parens(n);
        }
        if let NodeKind::Function { params, .. } = node.kind {
            if node.has(flags::ARROW) {
                self.arrow_parameter(n, params);
            }
        }
        match node.kind {
            NodeKind::Bool(_) if self.parent[n.index()].is_some_and(|p| matches!(ast[p].kind, NodeKind::While { test, .. } if test == n)) => {}
            NodeKind::Bool(value) => {
                let i = self.first_tok(node.span.start);
                if matches!(self.tokens.get(i).map(|t| t.kind), Some(Kind::Keyword(Kw::True | Kw::False))) {
                    let text = if value { "!0" } else { "!1" };
                    self.write_unary(i, text);
                }
            }
            NodeKind::Ident(name) if ast.atom(name) == "undefined" => {
                if self.is_global_undefined(n) && !self.is_shorthand_value(n) {
                    let i = self.first_tok(node.span.start);
                    self.write_unary(i, "void 0");
                }
            }
            // The global `Infinity`, read only: `1/0`, in parentheses where an operator that binds tighter than `/` stands beside it.
            NodeKind::Ident(name) if ast.atom(name) == "Infinity" && self.is_global_undefined(n) && !self.is_shorthand_value(n) => {
                let i = self.first_tok(node.span.start);
                if self.tokens.get(i).is_some_and(|t| t.kind == Kind::Ident) {
                    let text = if self.division_may_stand_here(n) { "1/0" } else { "(1/0)" };
                    self.set_text(i, text);
                }
            }
            NodeKind::Empty if self.in_statement_list(n) => {
                let i = self.first_tok(node.span.start);
                if self.is(i, Punct::Semi) {
                    self.dead.push((i, i + 1));
                }
            }
            // A statement that is a value (`null;`, what `null && f()` came to): nothing runs, so it is not written.
            NodeKind::ExprStmt(_) if self.is_void_statement(n) => {
                let (from, to) = (self.first_tok(node.span.start), self.last_tok(node.span.end) + 1);
                self.dead.push((from, to));
            }
            // A template with nothing in it is a string where one stands as a value, when that is no longer.
            NodeKind::Template { exprs, .. } if ast.list(exprs).is_empty() && self.template_stands_as_value(n) => {
                let i = self.first_tok(node.span.start);
                if self.tokens.get(i).is_some_and(|t| t.kind == Kind::NoSubTemplate) && self.actions.get(i) == Some(&Action::Keep) {
                    let text = self.text(i);
                    let string = template_as_string(text).map(|s| plain_characters(&s).unwrap_or(s)).or_else(|| plain_characters(text));
                    if let Some(string) = string {
                        self.set_text(i, &string);
                    }
                }
            }
            // The parts of any other template (but a tag can read how its template is written).
            NodeKind::Template { quasis, .. } if !self.parent[n.index()].is_some_and(|p| matches!(ast[p].kind, NodeKind::TaggedTemplate { .. })) => {
                self.constants_in_template(n);
                for &part in ast.list(quasis) {
                    let i = self.first_tok(ast[part].span.start);
                    if self.tokens.get(i).is_some_and(|t| matches!(t.kind, Kind::NoSubTemplate | Kind::TemplateHead | Kind::TemplateMiddle | Kind::TemplateTail)) && self.actions.get(i) == Some(&Action::Keep) {
                        if let Some(plain) = plain_characters(self.text(i)) {
                            self.set_text(i, &plain);
                        }
                    }
                }
            }
            NodeKind::Num(_) => {
                let i = self.first_tok(node.span.start);
                if self.tokens.get(i).is_some_and(|t| t.kind == Kind::Number) {
                    if let Some(short) = shorten_number(self.text(i)) {
                        self.set_text(i, &short);
                    }
                }
            }
            // (The flag of a directive means something else on other nodes: `a["b"]` is a computed member.)
            NodeKind::Str(_) if !self.parent[n.index()].is_some_and(|p| matches!(ast[p].kind, NodeKind::ExprStmt(_)) && ast[p].has(flags::DIRECTIVE)) => {
                let i = self.first_tok(node.span.start);
                // A token something else has already written (a property name, `"u"` for `"undefined"`) is left as it is.
                if self.tokens.get(i).is_some_and(|t| t.kind == Kind::String) && self.actions.get(i) == Some(&Action::Keep) {
                    let text = self.text(i);
                    if let Some(better) = best_string(text, self.string_may_be_template(n)) {
                        self.set_text(i, &better);
                    }
                }
            }
            // `Number.POSITIVE_INFINITY` is `1/0`, `Number.NEGATIVE_INFINITY` is `-1/0` and `Number.MAX_SAFE_INTEGER` is its digits, where the global
            // `Number` is read and the value stands in a place that takes them as they are.
            NodeKind::Member { object, prop } if !node.has(flags::COMPUTED) && !node.has(flags::OPTIONAL) && self.number_constant(n, object, prop) => {}
            NodeKind::Member { prop, .. } if node.has(flags::COMPUTED) => self.dot_access(prop),
            NodeKind::Property { key, .. } if !node.has(flags::COMPUTED) && !node.has(flags::SHORTHAND) => {
                if let NodeKind::Str(_) = ast[key].kind {
                    let i = self.first_tok(ast[key].span.start);
                    if let Some(name) = self.plain_name(i, key) {
                        let name = name.to_string();
                        self.set_text(i, &name);
                    }
                }
            }
            // `{ [0]: "a" }` is `{ 0: "a" }`: a number names the property the same way inside brackets or not.
            NodeKind::Property { key, .. } if node.has(flags::COMPUTED) && !node.has(flags::SHORTHAND) && matches!(ast[key].kind, NodeKind::Num(_)) && !ast[key].has(flags::PARENTHESIZED) => {
                let k = self.first_tok(ast[key].span.start);
                if k > 0 && self.is(k - 1, Punct::LBracket) && self.is(k + 1, Punct::RBracket) && self.tokens[k].kind == Kind::Number {
                    self.set(k - 1, Action::Skip);
                    self.set(k + 1, Action::Skip);
                }
            }
            // `#a = void 0` is `#a`: a field without a value is `undefined`. Not one whose name would be read as the start of the member after it.
            NodeKind::ClassField { key, value: Some(value) } if is_undefined(ast, self.sem, value) && !ast[value].has(flags::PARENTHESIZED) => {
                let (from, to) = (self.first_tok(ast[value].span.start) - 1, self.last_tok(ast[value].span.end));
                let word = matches!(ast[key].kind, NodeKind::PropName(_)) && matches!(self.text(self.last_tok(ast[key].span.end)), "get" | "set" | "static" | "async" | "accessor");
                if self.is(from, Punct::Eq) && !word {
                    for i in from..=to {
                        self.force(i, Action::Skip);
                    }
                }
            }
            NodeKind::Switch { cases, .. } => {
                for c in redundant_cases(ast, cases) {
                    let from = self.first_tok(ast[c].span.start);
                    let to = self.last_tok(ast[c].span.end) + 1;
                    if self.kw(from, Kw::Case) && self.is(to - 1, Punct::Colon) {
                        self.dead.push((from, to));
                    }
                }
            }
            // `new Error(m)` is `Error(m)`: these built-ins make the same object called as a function.
            NodeKind::New { callee, args } if builtin_callable_without_new(ast, self.sem, callee, ast.list(args)) && self.drop_new(n, callee) => {}
            NodeKind::New { callee, args } if ast.list(args).is_empty() => self.new_without_parens(n, callee),
            NodeKind::VarDecl { kind: VarKind::Var, .. } if self.lets.contains(&n) => {
                let i = self.first_tok(ast[n].span.start);
                if self.kw(i, Kw::Var) && self.actions[i] == Action::Keep {
                    self.set_text(i, "let");
                }
            }
            NodeKind::VarDecl { kind: VarKind::Const, .. } if const_is_let(ast, self.sem, n) => {
                let i = self.first_tok(node.span.start);
                // Not when the declaration was joined to the one before it: its keyword is gone.
                if self.kw(i, Kw::Const) && self.actions[i] == Action::Keep {
                    self.set_text(i, "let");
                }
            }
            NodeKind::If { .. } => self.visit_if(n),
            NodeKind::While { test, body } if matches!(ast[test].kind, NodeKind::Bool(true)) && !ast[test].has(flags::PARENTHESIZED) => {
                self.unbrace(body);
                // `while (true)` is `for (;;)`.
                let w = self.first_tok(node.span.start);
                let t = self.first_tok(ast[test].span.start);
                if self.kw(w, Kw::While) && self.is(w + 1, Punct::LParen) && t == w + 2 && self.is(t + 1, Punct::RParen) {
                    self.set_text(w, "for");
                    self.set_text(t, ";;");
                }
            }
            // `catch (e) {}` is `catch {}` when nothing reads `e`.
            NodeKind::Catch { param: Some(param), body } if !self.legacy && catch_param_unused(ast, self.sem, param, body) => {
                let catch = self.first_tok(node.span.start);
                let open = catch + 1;
                let close = self.last_tok(ast[param].span.end) + 1;
                if self.kw(catch, Kw::Catch) && self.is(open, Punct::LParen) && self.is(close, Punct::RParen) {
                    self.dead.push((open, close + 1));
                }
            }
            NodeKind::Binary { op, left, right } => {
                if self.own_assign(n) {
                    self.own_assigns.push(n);
                }
                self.typeof_undefined(op, left, right);
                self.loose_string_equality(op, left, right);
                self.zero_bit_test(n);
                self.nullish_check(n);
                self.join_strings(n);
            }
            NodeKind::For { body, .. } | NodeKind::ForIn { body, .. } | NodeKind::ForOf { body, .. } | NodeKind::While { body, .. } | NodeKind::DoWhile { body, .. } => self.unbrace(body),
            NodeKind::Program(list) | NodeKind::Block(list) | NodeKind::StaticBlock(list) => {
                self.rewrite_statements(n, ast.list(list));
                if matches!(node.kind, NodeKind::Block(_)) {
                    self.tail_guard(n, ast.list(list));
                }
            }
            NodeKind::Case { body, .. } => self.rewrite_statements(n, ast.list(body)),
            NodeKind::Return(_) | NodeKind::Throw(_) | NodeKind::ExprStmt(_) if self.leave_out_idle(n) => {}
            NodeKind::Function { body, .. } if node.has(flags::ARROW) && !node.has(flags::EXPR_BODY) => self.written_arrow_body(n, body),
            NodeKind::Function { body, .. } if self.arrow_decls.contains(&n) => self.written_arrow_body(n, body),
            NodeKind::Function { name: None, .. } if !node.has(flags::ARROW) && !node.has(flags::DECL) => self.iife_arrow(n),
            NodeKind::Return(Some(arg)) => self.return_nothing(n, arg),
            NodeKind::Call { callee, args } => {
                if !self.empty_function_call(n, callee, args) {
                    self.bare_arrow_call(n, callee, args)
                }
            }
            NodeKind::Conditional { test, cons, alt } => {
                if let Some(value) = self.constant(test) {
                    self.dead_conditional(n, value, test, cons, alt);
                } else {
                    self.boolean_conditional(test, cons, alt);
                    self.same_conditional(test, cons, alt);
                    if !self.lacks.null && null_form(ast, self.sem, n).is_some() {
                        self.null_forms.push(n);
                    }
                }
            }
            _ => {}
        }
    }

    /// Leaves out the tokens `[from, to)`, which a look back over the text is to pass.
    fn leave_out(&mut self, from: usize, to: usize) {
        self.dead.push((from, to));
        self.gone.fill(from..to, true);
    }

    /// Marks the items of a sequence that do nothing as left out, with their commas. Never claims the statement: the other rules see it.
    fn leave_out_idle(&mut self, statement: NodeId) -> bool {
        let (_, idle) = idle_items(self.ast, self.sem, &self.defines, statement);
        for item in idle {
            let span = self.ast[item].span;
            let comma = self.last_tok(span.end) + 1;
            if self.is(comma, Punct::Comma) {
                let from = self.first_tok(span.start);
                self.leave_out(from, comma + 1);
            }
        }
        false
    }

    /// The statements of `owner`'s list that never run. The top level is left as it is: its `export` statements are more than code.
    fn unreachable(&self, owner: NodeId, items: &[NodeId]) -> Vec<NodeId> {
        if matches!(self.ast[owner].kind, NodeKind::Program(_)) {
            return Vec::new();
        }
        unreachable_statements(self.ast, self.sem, &self.defines, items)
    }

    /// Marks what never runs as left out, and returns the statements that stay.
    fn leave_out_unreachable(&mut self, owner: NodeId, items: &[NodeId]) -> Vec<NodeId> {
        let gone = self.unreachable(owner, items);
        for &s in &gone {
            let span = self.ast[s].span;
            let (from, to) = (self.first_tok(span.start), self.last_tok(span.end) + 1);
            self.leave_out(from, to);
        }
        items.iter().copied().filter(|s| !gone.contains(s)).collect()
    }

    /// The statements of `list` that are written: not a declaration whose value moved away or that nothing reads, nor a `return` that an `if` took in.
    fn written(&self, list: &[NodeId]) -> Vec<NodeId> {
        list.iter().copied().filter(|s| !self.removed.contains(s) && !self.consumed.contains(s)).collect()
    }

    /// `{ a(); b(); }` standing as a statement of a list is `a(); b();` when it declares nothing that is scoped to it (`let`, `const`, a class or a function).
    fn unwrap_bare_blocks(&mut self, items: &[NodeId]) {
        for &s in items {
            let NodeKind::Block(list) = self.ast[s].kind else { continue };
            let inner = self.written(self.ast.list(list));
            if bare_block_scoped(self.ast, &inner) {
                continue;
            }
            let open = self.first_tok(self.ast[s].span.start);
            let close = self.last_tok(self.ast[s].span.end);
            if !self.is(open, Punct::LBrace) || !self.is(close, Punct::RBrace) || open >= close || self.locked[open] || self.locked[close] || self.actions[open] != Action::Keep || self.actions[close] != Action::Keep {
                continue;
            }
            self.set(open, Action::Skip);
            let ends = match inner.last() {
                Some(&last) => self.is(self.last_tok(self.ast[last].span.end), Punct::Semi) || !self.needs_semicolon(last),
                None => true,
            };
            self.set(close, if ends { Action::Skip } else { Action::Semi });
        }
    }

    /// The boolean a literal stands for: `false`, `true`, `!1`, `!0`.
    fn bool_literal(&self, n: NodeId) -> Option<bool> {
        if self.ast[n].has(flags::PARENTHESIZED) {
            return None;
        }
        match self.ast[n].kind {
            NodeKind::Bool(b) => Some(b),
            NodeKind::Unary { op: crate::ast::UnaryOp::Not, arg } if !self.ast[arg].has(flags::PARENTHESIZED) => match self.ast[arg].kind {
                NodeKind::Num(v) if v.get() == 1.0 => Some(false),
                NodeKind::Num(v) if v.get() == 0.0 => Some(true),
                _ => None,
            },
            _ => None,
        }
    }

    /// `c ? false : y` is `!c && y`, and `c ? y : true` is `!c || y`: the same value, one byte shorter. Only where `!c` needs no parentheses
    /// (a name, a member, a call, a `!`) and `y` binds tighter than the operator, so the tree keeps its shape.
    fn boolean_conditional(&mut self, test: NodeId, cons: NodeId, alt: NodeId) {
        let ast = self.ast;
        // A parenthesis that is there may be left out by the rule for the child, so only what stands without one counts.
        let tight = |me: &Self, e: NodeId, least: u8| !ast[e].has(flags::PARENTHESIZED) && me.precedence(e) >= least;
        let (false_first, operator) = match (self.bool_literal(cons), self.bool_literal(alt)) {
            (Some(false), _) if tight(self, alt, 7) => (true, "&&"),
            (_, Some(true)) if tight(self, cons, 6) => (false, "||"),
            _ => return,
        };
        if ast[test].has(flags::PARENTHESIZED) || !matches!(ast[test].kind, NodeKind::Ident(_) | NodeKind::Member { .. } | NodeKind::Call { .. } | NodeKind::This | NodeKind::Unary { op: crate::ast::UnaryOp::Not, .. }) || self.precedence(test) < 16 {
            return;
        }
        let first = self.first_tok(ast[test].span.start);
        let question = self.last_tok(ast[test].span.end) + 1;
        if !self.is(question, Punct::Question) || self.locked[first] || self.actions[first] != Action::Keep || self.bangs[first] || self.landings.contains(&first) {
            return;
        }
        // The tokens of the literal and the `:` that go.
        let (from, to) = if false_first {
            (question + 1, self.last_tok(ast[cons].span.end) + 2)
        } else {
            (self.last_tok(ast[cons].span.end) + 1, self.last_tok(ast[alt].span.end) + 1)
        };
        if from >= to || !(from..to).all(|i| !self.locked[i] && self.actions[i] == Action::Keep) {
            return;
        }
        // Nothing but the literal and the `:` (and a parenthesis of `y`) stands there.
        let colon = if false_first { self.last_tok(ast[cons].span.end) + 1 } else { from };
        if !self.is(colon, Punct::Colon) || self.locked[question] || self.actions[question] != Action::Keep {
            return;
        }
        let literal = if false_first { (question + 1, colon) } else { (colon + 1, to) };
        if (literal.0..literal.1).any(|i| !matches!(self.tokens[i].kind, Kind::Keyword(Kw::True | Kw::False) | Kind::Number | Kind::Punct(Punct::Bang))) {
            return;
        }
        self.bangs[first] = true;
        self.force_text(question, operator);
        if false_first {
            for i in question + 1..to {
                self.force(i, Action::Skip);
            }
        } else {
            for i in colon..to {
                self.force(i, Action::Skip);
            }
        }
    }

    /// The rewrites that look at the statements of one list, once: names returned, declarations joined, returns joined.
    fn rewrite_statements(&mut self, owner: NodeId, items: &[NodeId]) {
        if !self.listed.insert(owner) {
            return;
        }
        let items = &self.leave_out_unreachable(owner, items)[..];
        let items = &self.written(items)[..];
        self.drop_strict_directive(owner, items);
        let items = &self.written(items)[..];
        self.inline_returned_values(items);
        self.merge_declarations(items);
        self.declarations_into_loops(items);
        self.merge_guards(items);
        self.merge_returns(items);
        self.unwrap_bare_blocks(items);
        if let Some(&last) = items.last() {
            self.drop_trailing_return(owner, last);
            self.drop_trailing_jump(owner, last, items.len());
        }

        // A block of one statement may lose its braces (a loop body, a branch), and the statements must then stay one.
        let braces_stay = items.len() > 1 || matches!(self.ast[owner].kind, NodeKind::Program(_) | NodeKind::Case { .. }) || self.parent[owner.index()].is_some_and(|p| matches!(self.ast[p].kind, NodeKind::Function { .. }));
        for &s in items {
            if braces_stay && matches!(self.ast[s].kind, NodeKind::If { alt: Some(_), .. }) {
                self.drop_else(s);
            }
        }
    }

    /// `if (a) { f(); continue } if (b) { f(); continue }` is `if (a || b) { f(); continue }`: when the first body always leaves, the second
    /// condition is only looked at where the first one was false, so two guards that do the same are one. The bodies are the same text.
    fn merge_guards(&mut self, items: &[NodeId]) {
        use crate::ast::BinOp;
        let ast = self.ast;
        let tight = |s: &Self, t: NodeId| -> bool {
            // Written beside `||` without parentheses: `a || b` and what binds tighter, no `??`, and no parentheses of its own that a rewrite may drop.
            !ast[t].has(flags::PARENTHESIZED) && s.precedence(t) >= 5 && !matches!(ast[s.standing(t)].kind, NodeKind::Binary { op: BinOp::Nullish, .. })
        };
        for (i, pair) in items.windows(2).enumerate() {
            let (a, b) = (pair[0], pair[1]);
            let (NodeKind::If { test: ta, cons: ca, alt: None }, NodeKind::If { test: tb, cons: cb, alt: None }) = (ast[a].kind, ast[b].kind) else { continue };
            if !statement_leaves(ast, ca) || !tight(self, ta) || !tight(self, tb) || self.constant(ta).is_some() || self.constant(tb).is_some() {
                continue;
            }
            // The last guard of a body that goes on with expressions is made the start of them (`a||b()`): the same length.
            if !items[i + 2..].is_empty() && items[i + 2..].iter().all(|&x| matches!(ast[x].kind, NodeKind::ExprStmt(_))) && bare_jump(ast, cb) {
                continue;
            }
            // A `return` is joined with the `return` after it by another rewrite, which must find the `if` as it stands.
            if matches!(ast[cb].kind, NodeKind::Return(_)) || matches!(ast[cb].kind, NodeKind::Block(l) if ast.list(l).iter().any(|&x| matches!(ast[x].kind, NodeKind::Return(_)))) {
                if items[i + 2..].iter().any(|&x| matches!(ast[x].kind, NodeKind::Return(Some(_)))) {
                    continue;
                }
            }
            let text = |n: NodeId| &self.source[ast[n].span.start as usize..ast[n].span.end as usize];
            // Next to each other in the source too: what stood between them, and went elsewhere, may have been read by the second condition.
            let same = text(ca) == text(cb) || same_jump(ast, ca, cb);
            if !same || self.last_tok(ast[a].span.end) + 1 != self.first_tok(ast[b].span.start) {
                continue;
            }
            if [a, b].iter().any(|s| self.done.contains(s) || self.consumed.contains(s) || self.joined_ifs.contains(s) || self.as_expr.contains(s) || self.removed.contains(s)) {
                continue;
            }
            let (if_a, if_b) = (self.first_tok(ast[a].span.start), self.first_tok(ast[b].span.start));
            let (close_a, close_b) = (self.first_tok(ast[ca].span.start).wrapping_sub(1), self.first_tok(ast[cb].span.start).wrapping_sub(1));
            let body = self.first_tok(ast[ca].span.start)..self.last_tok(ast[ca].span.end) + 1;
            let ok = self.kw(if_a, Kw::If) && self.kw(if_b, Kw::If) && self.is(if_a + 1, Punct::LParen) && self.is(if_b + 1, Punct::LParen) && self.is(close_a, Punct::RParen) && self.is(close_b, Punct::RParen);
            let free = [if_b, if_b + 1, close_a].iter().chain(body.clone().collect::<Vec<_>>().iter()).all(|&k| self.actions[k] == Action::Keep && !self.locked[k]);
            if !ok || !free {
                continue;
            }
            self.force_text(close_a, "||");
            self.force(if_b, Action::Skip);
            self.force(if_b + 1, Action::Skip);
            // (Its statements are still looked at, and what they become is not written.)
            self.leave_out(body.start, body.end);
            for k in body {
                self.force(k, Action::Skip);
            }
            self.done.insert(a);
            self.merged_guards.extend([a, b]);
        }
    }

    /// `'use strict';` at the start of a function body, in output that is strict as a whole.
    fn drop_strict_directive(&mut self, owner: NodeId, items: &[NodeId]) {
        let ast = self.ast;
        if !self.strict || !self.parent[owner.index()].is_some_and(|p| matches!(ast[p].kind, NodeKind::Function { .. })) {
            return;
        }
        for &s in items {
            if !ast[s].has(flags::DIRECTIVE) || !matches!(ast[s].kind, NodeKind::ExprStmt(_)) {
                return;
            }
            if !self.is_plain_strict_directive(s) {
                continue;
            }
            let (from, to) = (self.first_tok(ast[s].span.start), self.last_tok(ast[s].span.end) + 1);
            if (from..to).any(|i| self.actions[i] != Action::Keep || self.locked[i]) || self.removed.contains(&s) || self.done.contains(&s) {
                continue;
            }
            self.leave_out(from, to);
            self.removed.insert(s);
            self.dropped.push(s);
        }
    }

    /// `'use strict'` in its plain spelling: with an escape in it, it would not be the directive.
    fn is_plain_strict_directive(&self, s: NodeId) -> bool {
        let NodeKind::ExprStmt(e) = self.ast[s].kind else { return false };
        matches!(self.ast[e].kind, NodeKind::Str(text) if self.ast.atom(text) == "use strict") && self.ast[e].span.end - self.ast[e].span.start == 12
    }

    /// A `return;` that ends the body of a function does what the end of the body does: it is not written. Not when another rewrite took it.
    fn drop_trailing_return(&mut self, owner: NodeId, last: NodeId) {
        let ast = self.ast;
        // `return;`, `return undefined;` and `return void 0;` (the last two are what `return_nothing` would shorten to the first).
        let nothing = match ast[last].kind {
            NodeKind::Return(None) => true,
            // A value that is written somewhere else is needed there.
            NodeKind::Return(Some(arg)) => !ast[arg].has(flags::PARENTHESIZED) && !self.away.contains(&arg) && self.is_nothing(arg),
            _ => false,
        };
        let Some(function) = self.parent[owner.index()].filter(|&p| matches!(ast[p].kind, NodeKind::Function { .. })) else { return };
        // The only statement of an arrow is its body (`() => undefined`): that is for the rewrite of arrows.
        if !nothing || (ast[function].has(flags::ARROW) && matches!(ast[owner].kind, NodeKind::Block(l) if ast.list(l).len() == 1)) {
            return;
        }
        if self.removed.contains(&last) || self.consumed.contains(&last) || self.done.contains(&last) || self.joined_ifs.contains(&last) {
            return;
        }
        let (from, to) = (self.first_tok(ast[last].span.start), self.last_tok(ast[last].span.end) + 1);
        if (from..to).any(|i| self.actions[i] != Action::Keep || self.locked[i]) {
            return;
        }
        self.leave_out(from, to);
        self.removed.insert(last);
        self.dropped.push(last);
    }

    /// The `break;` that ends the last case of a `switch`, and the `continue;` that ends the body of a loop: what follows is where they go. `last` is the
    /// last of the `count` statements that are written of `owner`.
    fn drop_trailing_jump(&mut self, owner: NodeId, last: NodeId, count: usize) {
        let ast = self.ast;
        // (A block of one statement may have lost its braces, and something has to stand there.)
        if !matches!(ast[last].kind, NodeKind::Break(None) | NodeKind::Continue(None)) || (count < 2 && !matches!(ast[owner].kind, NodeKind::Case { .. })) || !self.ends_there(owner, last) {
            return;
        }
        if self.removed.contains(&last) || self.consumed.contains(&last) || self.done.contains(&last) || self.joined_ifs.contains(&last) {
            return;
        }
        let (from, to) = (self.first_tok(ast[last].span.start), self.last_tok(ast[last].span.end) + 1);
        if (from..to).any(|i| self.actions[i] != Action::Keep || self.locked[i] || self.closers[i] != 0) {
            return;
        }
        self.leave_out(from, to);
        self.removed.insert(last);
        self.dropped.push(last);
    }

    /// Whether the jump that ends `owner` goes to where the program is after `owner` anyway.
    fn ends_there(&self, owner: NodeId, jump: NodeId) -> bool {
        let ast = self.ast;
        let breaks = matches!(ast[jump].kind, NodeKind::Break(None));
        let mut at = owner;
        loop {
            let Some(p) = self.parent[at.index()] else { return false };
            match (ast[at].kind, ast[p].kind) {
                (NodeKind::Case { .. }, NodeKind::Switch { cases, .. }) => return breaks && ast.list(cases).last() == Some(&at),
                (NodeKind::Block(_), NodeKind::For { body, .. } | NodeKind::ForIn { body, .. } | NodeKind::ForOf { body, .. } | NodeKind::While { body, .. } | NodeKind::DoWhile { body, .. }) => return !breaks && body == at,
                // A block in the list of another, as its last statement.
                (NodeKind::Block(_), NodeKind::Block(list) | NodeKind::Case { body: list, .. }) if ast.list(list).last() == Some(&at) => at = p,
                _ => return false,
            }
        }
    }

    /// `a ? a : b` is `a || b`, and `a ? b : a` is `a && b`, for a name that is declared: the one read or the other, the value is the same.
    fn same_conditional(&mut self, test: NodeId, cons: NodeId, alt: NodeId) {
        let ast = self.ast;
        let same = |me: &Self, e: NodeId| matches!((ast[test].kind, ast[e].kind), (NodeKind::Ident(_), NodeKind::Ident(_))) && same_declared(me.sem, test, e) && !ast[e].has(flags::PARENTHESIZED);
        let tight = |me: &Self, e: NodeId, least: u8| !ast[e].has(flags::PARENTHESIZED) && me.precedence(e) >= least;
        if ast[test].has(flags::PARENTHESIZED) {
            return;
        }
        let question = self.last_tok(ast[test].span.end) + 1;
        let colon = self.last_tok(ast[cons].span.end) + 1;
        let end = self.last_tok(ast[alt].span.end);
        let (operator, gone) = if same(self, cons) && tight(self, alt, 6) {
            ("||", question + 1..colon + 1)
        } else if same(self, alt) && tight(self, cons, 7) {
            ("&&", colon..end + 1)
        } else {
            return;
        };
        let first = self.first_tok(ast[test].span.start);
        let plain = |i: usize| self.actions[i] == Action::Keep && !self.locked[i] && self.closers[i] == 0 && !self.bangs[i];
        if gone.len() != 2 || !self.is(question, Punct::Question) || !self.is(colon, Punct::Colon) || !plain(first) || !plain(question) || !gone.clone().all(plain) {
            return;
        }
        self.force_text(question, operator);
        for i in gone {
            self.force(i, Action::Skip);
        }
    }

    /// `!(a === b)` is `a !== b`, where that needs no parentheses. Done last, as the rewrites of an `if` take a `!` away.
    fn not_equal(&mut self, order: &[NodeId]) {
        let ast = self.ast;
        for &n in order {
            let Some((arg, _, text)) = negated_equality(ast, n) else { continue };
            let NodeKind::Binary { left, .. } = ast[arg].kind else { continue };
            let Some(parent) = self.parent[n.index()] else { continue };
            // Not a value that may be written somewhere else (one that is declared, given to a call or returned): what is around it there was decided
            // for a `!`, which binds tighter.
            let fits = match ast[parent].kind {
                NodeKind::If { test, .. } | NodeKind::While { test, .. } | NodeKind::DoWhile { test, .. } => test == n,
                NodeKind::Binary { .. } | NodeKind::Conditional { .. } | NodeKind::Assign { .. } => self.fits_as(self.precedence(arg), n, n, parent),
                NodeKind::Return(_) => !self.away.contains(&n),
                _ => false,
            };
            let (bang, open, close) = (self.first_tok(ast[n].span.start), self.first_tok(ast[arg].span.start).wrapping_sub(1), self.last_tok(ast[arg].span.end) + 1);
            let operator = self.last_tok(ast[left].span.end) + 1;
            let plain = |i: usize| i < self.tokens.len() && self.actions[i] == Action::Keep && !self.locked[i] && self.closers[i] == 0 && !self.bangs[i];
            if !fits || open != bang + 1 || !self.is(bang, Punct::Bang) || !self.is(open, Punct::LParen) || !self.is(close, Punct::RParen) || ![bang, open, operator, close].into_iter().all(plain) || self.begins_badly(left) {
                continue;
            }
            if !matches!(self.text(operator), "==" | "===" | "!=" | "!==") {
                continue;
            }
            for i in [bang, open, close] {
                self.force(i, Action::Skip);
            }
            self.force_text(operator, text);
        }
    }

    /// `if (a) return b; else c();` is `if (a) return b; c();` in a list of statements: when the first branch always leaves, the `else` is not
    /// needed, and an `else if` that follows is then a statement of the list too.
    fn drop_else(&mut self, s: NodeId) {
        let ast = self.ast;
        let mut cur = s;
        loop {
            self.visit_if(cur);
            let NodeKind::If { test, cons, alt: Some(alt) } = ast[cur].kind else { return };
            if self.as_expr.contains(&cur) || self.joined_ifs.contains(&cur) || self.done.contains(&cur) || self.consumed.contains(&cur) || self.constant(test).is_some() || !statement_leaves(ast, cons) {
                return;
            }
            // What stands where the `else` was must be a statement that means the same in a list.
            let declares = matches!(ast[alt].kind, NodeKind::Function { .. } | NodeKind::Class { .. } | NodeKind::VarDecl { .. } | NodeKind::Labeled { .. });
            let else_tok = self.first_tok(ast[alt].span.start).wrapping_sub(1);
            if declares || !self.kw(else_tok, Kw::Else) || self.actions[else_tok] != Action::Keep || self.locked[else_tok] {
                return;
            }
            self.set(else_tok, Action::Skip);
            if matches!(ast[alt].kind, NodeKind::If { .. }) {
                cur = alt;
            } else {
                return;
            }
        }
    }

    /// The rewrites of one `if` statement, decided once (a body that is about to become a sequence decides the `if` statements in it first).
    fn visit_if(&mut self, n: NodeId) {
        if !self.visited.insert(n) {
            return;
        }
        let NodeKind::If { test, cons, alt } = self.ast[n].kind else { return };
        self.unbrace(cons);
        // The body may be an `if` without braces, whose expression the outer one takes.
        if matches!(self.ast[cons].kind, NodeKind::If { .. }) {
            self.visit_if(cons);
        }
        if let Some(alt) = alt {
            self.unbrace(alt);
        }
        if let Some(value) = self.constant(test) {
            self.dead_if(n, value, cons, alt);
        } else if !self.done.contains(&n) && self.if_to_expression(n, test, cons, alt) {
            self.as_expr.insert(n);
        }
    }

    /// A statement that is a value and nothing else (`null;`, what `null && f()` came to): it is not written, and so it is not part of a run of
    /// expressions either. Not one whose value is written where its function is called: `a && (() => { null })()` needs it there.
    fn is_void_statement(&self, s: NodeId) -> bool {
        let NodeKind::ExprStmt(e) = self.ast[s].kind else { return false };
        !self.ast[s].has(flags::DIRECTIVE) && self.in_statement_list(s) && !self.away.contains(&e) && self.defines.fold(self.ast, self.sem, e).is_some()
    }

    /// Whether statement `s` is written as one expression followed by a `;`: an expression statement, or an `if` that became one.
    fn is_expression_statement(&self, s: NodeId) -> bool {
        match self.ast[s].kind {
            NodeKind::ExprStmt(_) => !self.ast[s].has(flags::DIRECTIVE) && !self.is_void_statement(s),
            NodeKind::If { .. } => self.as_expr.contains(&s),
            _ => false,
        }
    }

    /// The token that ends the expression statement `s` with a `;`, if it can be turned into a `,`: a `;` that is written, or the `}` that
    /// stands for one.
    fn expression_terminator(&self, s: NodeId) -> Option<usize> {
        match self.ast[s].kind {
            NodeKind::ExprStmt(_) if self.is_void_statement(s) => None,
            NodeKind::ExprStmt(_) => self.semi_of(s).filter(|&semi| self.actions[semi] == Action::Keep),
            _ => {
                let start = self.first_tok(self.ast[s].span.start);
                let mut i = self.last_tok(self.ast[s].span.end);
                // (`else { a(); const unused = 1; }` ends at `a();`: what is written at a token that is left out later goes with it.)
                while i > start && (self.actions[i] == Action::Skip || self.gone.get(i) == Some(&true)) {
                    i -= 1;
                }
                let ends = (self.is(i, Punct::Semi) && self.actions[i] == Action::Keep) || (self.is(i, Punct::RBrace) && self.actions[i] == Action::Semi);
                ends.then_some(i)
            }
        }
    }

    /// Writes `text` (a unary expression) for the token at `i`, in parentheses where the
    /// syntax around it needs a primary expression.
    fn write_unary(&mut self, i: usize, text: &str) {
        let after = self.tokens.get(i + 1).is_some_and(|t| {
            matches!(t.kind, Kind::Punct(Punct::Dot | Punct::QuestionDot | Punct::LBracket | Punct::LParen | Punct::StarStar) | Kind::NoSubTemplate | Kind::TemplateHead)
        });
        let before = i > 0 && (self.kw(i - 1, Kw::Extends) || self.kw(i - 1, Kw::New));
        if after || before {
            self.set_text(i, &format!("({text})"));
        } else {
            self.set_text(i, text);
        }
    }

    /// `Number.POSITIVE_INFINITY` and its kin written as the value they hold, when that is shorter and reads the same where it stands. Returns
    /// whether the member was rewritten.
    fn number_constant(&mut self, n: NodeId, object: NodeId, prop: NodeId) -> bool {
        let ast = self.ast;
        let (NodeKind::Ident(name), NodeKind::PropName(key)) = (ast[object].kind, ast[prop].kind) else { return false };
        if ast.atom(name) != "Number" || !self.is_global_undefined(object) || ast[object].has(flags::PARENTHESIZED) || ast[n].has(flags::PARENTHESIZED) {
            return false;
        }
        let Some(parent) = self.parent[n.index()] else { return false };
        // Not where something is written to it, called, or read a member of.
        let used_as_value = match ast[parent].kind {
            NodeKind::Member { object: o, .. } => o != n,
            NodeKind::Call { callee, .. } | NodeKind::New { callee, .. } => callee != n,
            NodeKind::Assign { target, .. } => target != n,
            NodeKind::Update { .. } | NodeKind::TaggedTemplate { .. } | NodeKind::Unary { op: UnaryOp::Delete, .. } => false,
            NodeKind::Unary { .. } | NodeKind::Spread(_) | NodeKind::Template { .. } => false,
            _ => true,
        };
        if !used_as_value {
            return false;
        }
        // A sign in front of a sign or after one reads as a different operator, so a negative value stands only where nothing like that is beside it.
        let negative_ok = match ast[parent].kind {
            NodeKind::Binary { op, .. } => !matches!(op, crate::ast::BinOp::Add | crate::ast::BinOp::Sub | crate::ast::BinOp::Exp | crate::ast::BinOp::Mul | crate::ast::BinOp::Div | crate::ast::BinOp::Rem),
            _ => true,
        };
        let text = match ast.atom(key) {
            "POSITIVE_INFINITY" => {
                if self.division_may_stand_here(n) {
                    "1/0"
                } else {
                    "(1/0)"
                }
            }
            "NEGATIVE_INFINITY" if negative_ok && self.division_may_stand_here(n) => "-1/0",
            "MAX_SAFE_INTEGER" => "9007199254740991",
            "MIN_SAFE_INTEGER" if negative_ok && !matches!(ast[parent].kind, NodeKind::Binary { op: crate::ast::BinOp::Exp, .. }) => "-9007199254740991",
            _ => return false,
        };
        let first = self.first_tok(ast[n].span.start);
        let last = self.last_tok(ast[n].span.end);
        // `Number`, `.`, and the name: three tokens that are written as one.
        if last != first + 2 || !self.is(first + 1, Punct::Dot) || self.tokens[first].kind != Kind::Ident {
            return false;
        }
        self.set_text(first, text);
        self.set(first + 1, Action::Skip);
        self.set(first + 2, Action::Skip);
        true
    }

    /// Whether `a / b` can stand where `n` stands without parentheses: its parent is not an operator or a form that binds tighter than `/`.
    /// A sign in front (`-Infinity`) goes before the whole division, which reads the same, so that sign's own parent decides.
    fn division_may_stand_here(&self, n: NodeId) -> bool {
        let Some(mut parent) = self.parent[n.index()] else { return false };
        let mut child = n;
        if let NodeKind::Unary { op: UnaryOp::Neg | UnaryOp::Pos, .. } = self.ast[parent].kind {
            // `-1/0` is `(-1)/0`, which is the same value as `-(1/0)`.
            child = parent;
            let Some(grand) = self.parent[parent.index()] else { return false };
            parent = grand;
        }
        match self.ast[parent].kind {
            NodeKind::VarDeclarator { init, .. } => init == Some(child),
            NodeKind::Assign { value, .. } | NodeKind::Property { value, .. } => value == child,
            NodeKind::Array(_) | NodeKind::Return(_) | NodeKind::Sequence(_) => true,
            NodeKind::Call { callee, .. } | NodeKind::New { callee, .. } => callee != child,
            NodeKind::Conditional { .. } => true,
            NodeKind::Binary { op, .. } => {
                use crate::ast::BinOp::*;
                !matches!(op, Mul | Div | Rem | Exp)
            }
            _ => false,
        }
    }

    /// `undefined` that no declaration provides and the code only reads.
    fn is_global_undefined(&self, n: NodeId) -> bool {
        let node = &self.ast[n];
        self.sem.symbol_of(n).is_none() && !node.has(flags::ASSIGNED)
    }

    fn is_shorthand_value(&self, n: NodeId) -> bool {
        self.parent[n.index()].is_some_and(|p| matches!(self.ast[p].kind, NodeKind::Property { .. } | NodeKind::PatternProp { .. }) && self.ast[p].has(flags::SHORTHAND))
    }

    /// The text of the string token at `i` without quotes, if it is a plain identifier name
    /// that the string node `node` really holds.
    fn plain_name(&self, i: usize, node: NodeId) -> Option<&str> {
        let t = self.tokens.get(i)?;
        if t.kind != Kind::String {
            return None;
        }
        let text = self.text(i);
        let inner = text.get(1..text.len().checked_sub(1)?)?;
        let NodeKind::Str(atom) = self.ast[node].kind else { return None };
        (is_plain_identifier(inner) && self.ast.atom(atom) == inner).then_some(inner)
    }

    /// `a["b"]` is `a.b`.
    fn dot_access(&mut self, prop: NodeId) {
        let NodeKind::Str(_) = self.ast[prop].kind else { return };
        let i = self.first_tok(self.ast[prop].span.start);
        if i == 0 || !self.is(i - 1, Punct::LBracket) || !self.is(i + 1, Punct::RBracket) {
            return;
        }
        let Some(name) = self.plain_name(i, prop) else { return };
        let name = name.to_string();
        if i >= 2 && self.is(i - 2, Punct::QuestionDot) {
            self.set(i - 1, Action::Skip);
        } else {
            self.set_text(i - 1, ".");
        }
        self.set_text(i, &name);
        self.set(i + 1, Action::Skip);
    }

    /// Leaves out the `new` of `new Error(m)` when the arguments are written in parentheses.
    fn drop_new(&mut self, n: NodeId, callee: NodeId) -> bool {
        let keyword = self.first_tok(self.ast[n].span.start);
        let open = self.last_tok(self.ast[callee].span.end) + 1;
        if !self.kw(keyword, Kw::New) || !self.is(open, Punct::LParen) || self.locked[keyword] {
            return false;
        }
        self.set(keyword, Action::Skip);
        let callee_tok = self.first_tok(self.ast[callee].span.start);
        self.anchor_at.insert(callee_tok, keyword);
        true
    }

    /// `new X()` is `new X` unless a `.`, call or the like follows, which would then belong
    /// to `X` and not to the new object.
    fn new_without_parens(&mut self, n: NodeId, callee: NodeId) {
        let end = self.last_tok(self.ast[n].span.end);
        let callee_end = self.last_tok(self.ast[callee].span.end);
        if end < 1 || !self.is(end, Punct::RParen) || !self.is(end - 1, Punct::LParen) || end - 1 <= callee_end {
            return;
        }
        let follows = self.tokens.get(end + 1).is_some_and(|t| {
            matches!(t.kind, Kind::Punct(Punct::Dot | Punct::QuestionDot | Punct::LBracket | Punct::LParen) | Kind::NoSubTemplate | Kind::TemplateHead)
        });
        if !follows {
            self.set(end - 1, Action::Skip);
            self.set(end, Action::Skip);
        }
    }

    // ---- statements ----------------------------------------------------------------------

    // ---- `if` as an expression --------------------------------------------------------------

    /// The expression of a statement that is one, looking through a block whose braces went.
    fn sole_expression(&self, s: NodeId) -> Option<NodeId> {
        match self.ast[s].kind {
            NodeKind::ExprStmt(e) if !self.ast[s].has(flags::DIRECTIVE) && !self.is_void_statement(s) => Some(e),
            // An `if` that became one: `precedence` knows how tight it is.
            NodeKind::If { .. } if self.levels.contains_key(&s) && !self.joined_ifs.contains(&s) && self.expression_terminator(s).is_some() => Some(s),
            NodeKind::Block(list) => {
                let written = self.written(self.ast.list(list));
                let [only] = &written[..] else { return None };
                let open = self.first_tok(self.ast[s].span.start);
                if self.actions.get(open) == Some(&Action::Skip) { self.sole_expression(*only) } else { None }
            }
            _ => None,
        }
    }

    /// The last `return` of a block that `block_sequence` wrote as `return a, b;`, and what it returns.
    fn sequence_return(&self, block: NodeId) -> Option<(NodeId, NodeId)> {
        let NodeKind::Block(list) = self.ast[block].kind else { return None };
        let last = *self.ast.list(list).last()?;
        match self.ast[last].kind {
            NodeKind::Return(Some(arg)) if self.seq_returns.contains(&block) => Some((last, arg)),
            _ => None,
        }
    }

    /// The `return` argument of a statement that is one, looking through a block whose braces went.
    fn sole_return(&self, s: NodeId) -> Option<(NodeId, NodeId)> {
        match self.ast[s].kind {
            NodeKind::Return(Some(arg)) => Some((s, arg)),
            NodeKind::Block(list) => {
                let written = self.written(self.ast.list(list));
                let [only] = &written[..] else { return None };
                let open = self.first_tok(self.ast[s].span.start);
                if self.actions.get(open) == Some(&Action::Skip) { self.sole_return(*only) } else { None }
            }
            _ => None,
        }
    }

    /// The `;` that ends statement `s`, if it is written.
    fn semi_of(&self, s: NodeId) -> Option<usize> {
        let last = self.last_tok(self.ast[s].span.end);
        if self.is(last, Punct::Semi) { Some(last) } else { None }
    }

    fn starts_statement_badly(&self, n: NodeId) -> bool {
        self.is_bad_start(self.first_written(n))
    }

    /// For a body that becomes the right side of `&&` or `||`: `Some(None)` when it stands there as it is (`tight`), and `Some(Some(semi))` when it goes in
    /// parentheses, closed in front of the `;` at `semi`. `None` when it needs them and has no `;` that is written to close them.
    fn paren_closer(&self, body: NodeId, tight: bool) -> Option<Option<usize>> {
        if tight {
            return Some(None);
        }
        let semi = self.sole_statement_semi(body)?;
        // Without a `;` of its own the statement ends at the `}` of its block, which is then written as the `;` (after the parenthesis).
        let ends = (self.is(semi, Punct::Semi) && self.actions[semi] == Action::Keep) || (self.is(semi, Punct::RBrace) && matches!(self.actions[semi], Action::Skip | Action::Semi));
        ends.then_some(Some(semi))
    }

    /// Writes the `)` that closes what `paren_closer` found, in front of the token at `semi`.
    fn set_closer(&mut self, semi: usize) {
        self.closers[semi] += 1;
        if self.is(semi, Punct::RBrace) {
            self.force(semi, Action::Semi);
        }
    }

    /// Whether nothing of statement `s` is written: `;`, a value nothing reads (what `DEBUG && log()` came to), or a block of those.
    fn writes_nothing(&self, s: NodeId) -> bool {
        match self.ast[s].kind {
            NodeKind::Empty => true,
            NodeKind::ExprStmt(e) => !self.ast[s].has(flags::DIRECTIVE) && self.defines.fold(self.ast, self.sem, e).is_some(),
            NodeKind::Block(list) => self.ast.list(list).iter().all(|&item| self.removed.contains(&item) || self.writes_nothing(item)),
            NodeKind::If { test, cons, alt: None } => self.constant(test) == Some(false) && !var_escapes(self.ast, self.sem, cons),
            _ => false,
        }
    }

    fn is_empty_block(&self, s: NodeId) -> bool {
        matches!(self.ast[s].kind, NodeKind::Block(_)) && self.writes_nothing(s)
    }

    /// `if (a) {} else {}` is `a;`: the condition still runs, and nothing follows from it. At the end of an `else if` chain it is the last branch
    /// of the conditional (`b?c():a`).
    fn if_with_nothing_to_do(&mut self, n: NodeId, test: NodeId, cons: NodeId, alt: Option<NodeId>) -> bool {
        let ast = self.ast;
        let if_tok = self.first_tok(ast[n].span.start);
        let open = if_tok + 1;
        let close = self.first_tok(ast[cons].span.start).wrapping_sub(1);
        let last = self.last_tok(ast[n].span.end);
        // `{ }` and `else { }`: the tokens after the condition are all left out, and the last one stands for the `;`.
        let apart = alt.is_some_and(|alt| self.first_tok(ast[alt].span.start) != self.last_tok(ast[cons].span.end) + 2);
        if apart || !self.kw(if_tok, Kw::If) || !self.is(open, Punct::LParen) || !self.is(close, Punct::RParen) || !self.is(close + 1, Punct::LBrace) || !self.is(last, Punct::RBrace) || self.precedence(test) < 2 || self.starts_statement_badly(test) {
            return false;
        }
        // Comparing with a literal tells nothing when the result is not used: what is compared still runs.
        if let Some((left, _)) = strict_comparison_with_literal(ast, test) {
            let from = self.last_tok(ast[left].span.end) + 1;
            for i in from..close {
                self.force(i, Action::Skip);
            }
        }
        self.force(if_tok, Action::Skip);
        self.force(open, Action::Skip);
        for i in close..last {
            self.force(i, Action::Skip);
        }
        self.force(last, Action::Semi);
        true
    }

    /// `if (!a) a = b;` is `a||=b;`, and `if (a) a = b;` is `a&&=b;`: the statement `n`, where `ce` is the assignment.
    fn if_own_assign(&mut self, n: NodeId, operand: NodeId, cons: NodeId, ce: NodeId, text: &str) -> bool {
        let ast = self.ast;
        let NodeKind::Assign { op: crate::ast::AssignOp::Assign, target, .. } = ast[ce].kind else { return false };
        if self.lacks.assign || ast[ce].has(flags::PARENTHESIZED) || self.standing(ce) != ce || !same_place(ast, self.sem, operand, target, &|s| self.keeps_value(s)) {
            return false;
        }
        let close = self.first_tok(ast[cons].span.start).wrapping_sub(1);
        let (from, assign) = (self.first_tok(ast[target].span.start), self.last_tok(ast[target].span.end) + 1);
        let named = self.first_tok(ast[operand].span.start)..self.last_tok(ast[operand].span.end) + 1;
        let plain = |i: usize| self.actions[i] == Action::Keep && self.closers[i] == 0 && !self.bangs[i];
        if !self.is(assign, Punct::Eq) || !(from..=assign).chain(named).all(plain) || !matches!(self.paren_closer(cons, true), Some(None)) {
            return false;
        }
        let if_tok = self.first_tok(ast[n].span.start);
        self.force(if_tok, Action::Skip);
        self.force(if_tok + 1, Action::Skip);
        self.force_text(close, text);
        for i in from..=assign {
            self.force(i, Action::Skip);
        }
        self.levels.insert(n, 2);
        true
    }

    /// `if (a) b();` is `a&&b();`, `if (!a) b();` is `a||b();` and `if (a) b(); else c();` is `a?b():c();`.
    fn if_to_expression(&mut self, n: NodeId, test: NodeId, cons: NodeId, alt: Option<NodeId>) -> bool {
        let ast = self.ast;
        if self.is_empty_block(cons) && alt.is_none_or(|a| self.is_empty_block(a)) {
            return self.if_with_nothing_to_do(n, test, cons, alt);
        }
        // An `else` with nothing to write is left out. Only in a list: elsewhere the `else` of an outer `if` could move to this one.
        let alt = match alt {
            other => other,
        };
        let Some(ce) = self.sole_expression(cons) else {
            if let Some(alt) = alt {
                if self.if_else_sequences(n, test, cons, alt) {
                    self.as_expr.insert(n);
                    return true;
                }
            }
            return false;
        };
        let if_tok = self.first_tok(ast[n].span.start);
        let open = if_tok + 1;
        let close = self.first_tok(ast[cons].span.start).wrapping_sub(1);
        if !self.kw(if_tok, Kw::If) || !self.is(open, Punct::LParen) || !self.is(close, Punct::RParen) || self.starts_statement_badly(test) {
            return false;
        }
        let keeps_parens = ast[test].has(flags::PARENTHESIZED);
        let test_precedence = self.precedence(test);
        match alt {
            None => {
                let ce_precedence = self.precedence(ce);
                if let (NodeKind::Unary { op: crate::ast::UnaryOp::Not, arg }, false) = (ast[test].kind, keeps_parens) {
                    let bang = self.first_tok(ast[test].span.start);
                    let arg_precedence = self.precedence(arg);
                    let arg_nullish = matches!(ast[self.standing(arg)].kind, NodeKind::Binary { op: crate::ast::BinOp::Nullish, .. }) && !ast[arg].has(flags::PARENTHESIZED);
                    if arg_precedence >= 6 && !arg_nullish && ce_precedence >= 2 && !self.starts_statement_badly(arg) && self.is(bang, Punct::Bang) {
                        if self.if_own_assign(n, arg, cons, ce, "||=") {
                            self.force(bang, Action::Skip);
                            return true;
                        }
                        // What is not tight enough to stand beside `||` is put in parentheses, closed where its `;` is.
                        let Some(closer) = self.paren_closer(cons, ce_precedence >= 6) else { return false };
                        self.force(if_tok, Action::Skip);
                        self.force(open, Action::Skip);
                        self.force(bang, Action::Skip);
                        // What `!` needed parentheses for stands beside `||` without them.
                        let (inner_open, inner_close) = (self.first_tok(ast[arg].span.start).wrapping_sub(1), self.last_tok(ast[arg].span.end) + 1);
                        if ast[arg].has(flags::PARENTHESIZED) && self.is(inner_open, Punct::LParen) && self.is(inner_close, Punct::RParen) && inner_open > bang {
                            self.force(inner_open, Action::Skip);
                            self.force(inner_close, Action::Skip);
                        }
                        self.force_text(close, if closer.is_some() { "||(" } else { "||" });
                        if let Some(semi) = closer {
                            self.set_closer(semi);
                        }
                        self.levels.insert(n, 5);
                        return true;
                    }
                } else if let Some((inner_open, inner_close)) = (!keeps_parens && ce_precedence >= 2).then(|| self.opposite_zero_test(test)).flatten() {
                    // `if ((a & 16) === 0) b();` is `a&16||b();`.
                    let Some(closer) = self.paren_closer(cons, ce_precedence >= 6) else { return false };
                    for i in [if_tok, open, inner_open, inner_close] {
                        self.force(i, Action::Skip);
                    }
                    self.force_text(close, if closer.is_some() { "||(" } else { "||" });
                    if let Some(semi) = closer {
                        self.set_closer(semi);
                    }
                    self.levels.insert(n, 5);
                    return true;
                } else if test_precedence >= 6 && !keeps_parens && ce_precedence >= 2 {
                    if self.if_own_assign(n, test, cons, ce, "&&=") {
                        return true;
                    }
                    let Some(closer) = self.paren_closer(cons, ce_precedence >= 7) else { return false };
                    self.force(if_tok, Action::Skip);
                    self.force(open, Action::Skip);
                    self.force_text(close, if closer.is_some() { "&&(" } else { "&&" });
                    if let Some(semi) = closer {
                        self.set_closer(semi);
                    }
                    self.levels.insert(n, 6);
                    return true;
                }
                false
            }
            Some(alt) => {
                // A body that is a sequence (`a(), b()`) goes in parentheses.
                if self.precedence(ce) < 2 || self.sole_expression(alt).is_some_and(|ae| self.precedence(ae) < 2) {
                    return self.if_else_sequences(n, test, cons, alt);
                }
                // An `else if` that is an expression of its own is what the conditional's last branch is: `a?b:c?d:e`.
                let mut chained = false;
                if let NodeKind::If { test: t2, cons: c2, alt: a2 } = ast[alt].kind {
                    if self.constant(t2).is_none() && !self.done.contains(&alt) {
                        self.done.insert(alt);
                        self.unbrace(c2);
                        if let Some(a2) = a2 {
                            self.unbrace(a2);
                        }
                        chained = self.if_to_expression(alt, t2, c2, a2);
                    }
                }
                let ae = if chained { None } else { self.sole_expression(alt) };
                if !chained && ae.is_none() {
                    if self.if_else_sequences(n, test, cons, alt) {
                        self.as_expr.insert(n);
                        return true;
                    }
                    return false;
                }
                let Some(cons_semi) = self.sole_statement_semi(cons) else { return false };
                let else_tok = self.last_tok(ast[cons].span.end) + 1;
                if !self.kw(else_tok, Kw::Else) || self.precedence(ce) < 2 || ae.is_some_and(|ae| self.precedence(ae) < 2) {
                    return false;
                }
                self.force(if_tok, Action::Skip);
                if keeps_parens || test_precedence <= 3 {
                    self.force_text(close, ")?");
                } else {
                    self.force(open, Action::Skip);
                    self.force_text(close, "?");
                }
                self.force_text(cons_semi, ":");
                self.force(else_tok, Action::Skip);
                self.levels.insert(n, 3);
                true
            }
        }
    }

    /// The `;` written right before the `}` at `close` (the braces of a block that opens at `open`), looking back over tokens that are left out: a `;`
    /// that is kept, or a `}` that is written as one.
    fn written_semi_before(&self, open: usize, close: usize) -> Option<usize> {
        let mut k = close.checked_sub(1)?;
        while k > open && (self.actions[k] == Action::Skip || self.gone.get(k) == Some(&true)) {
            k -= 1;
        }
        let ends = k > open && ((self.is(k, Punct::Semi) && self.actions[k] == Action::Keep) || (self.is(k, Punct::RBrace) && self.actions[k] == Action::Semi));
        ends.then_some(k)
    }

    /// A body that `block_sequence` made one comma expression: the block, its statements (at least two, all expressions), the `;` of the
    /// last one and the braces.
    fn expression_block(&self, s: NodeId) -> Option<(usize, usize, usize)> {
        let NodeKind::Block(list) = self.ast[s].kind else { return None };
        let items = self.written(self.ast.list(list));
        let (&last, before) = items.split_last()?;
        if before.is_empty() || !self.is_expression_statement(last) || before.iter().any(|&b| !self.is_expression_statement(b)) {
            return None;
        }
        let open = self.first_tok(self.ast[s].span.start);
        let close = self.last_tok(self.ast[s].span.end);
        // Its braces were taken off; the `;` of the last statement is written, so there is one to turn into the closing parenthesis.
        if self.actions[open] != Action::Skip || !self.is(close, Punct::RBrace) || close == 0 {
            return None;
        }
        let semi = self.written_semi_before(open, close)?;
        // A statement after the last written one that is left out later (a declaration nothing reads) still has its `;` kept at this point, and
        // that one would be written as the `)`. The last written statement's own `;` is the one.
        let end = self.last_tok(self.ast[last].span.end);
        let semi = if semi > end {
            if !(self.is(end, Punct::Semi) && self.actions[end] == Action::Keep) {
                return None;
            }
            end
        } else {
            semi
        };
        Some((open, semi, close))
    }

    /// `if (a) { b(); c(); } else { d(); }` is `a?(b(),c()):d();`: each body is one expression, in parentheses when it is a sequence.
    fn if_else_sequences(&mut self, n: NodeId, test: NodeId, cons: NodeId, alt: NodeId) -> bool {
        let ast = self.ast;
        // How each body is written: a sequence block, or a single expression statement.
        let cons_block = self.expression_block(cons);
        let alt_block = self.expression_block(alt);
        let (ce, ae) = (self.sole_expression(cons), self.sole_expression(alt));
        // A body that is one statement holding a sequence is written in parentheses too.
        let cons_seq = cons_block.is_none() && ce.is_some_and(|e| self.precedence(e) < 2);
        let alt_seq = alt_block.is_none() && ae.is_some_and(|e| self.precedence(e) < 2);
        // An `else if` that is an expression of its own is what the `else` holds: `a?(b(),c()):d?e():f()`.
        let mut chained = false;
        if alt_block.is_none() && !alt_seq && (cons_block.is_some() || cons_seq) {
            if let NodeKind::If { test: t2, cons: c2, alt: a2 } = ast[alt].kind {
                if self.constant(t2).is_none() && !self.done.contains(&alt) {
                    self.done.insert(alt);
                    self.unbrace(c2);
                    if let Some(a2) = a2 {
                        self.unbrace(a2);
                    }
                    chained = self.if_to_expression(alt, t2, c2, a2);
                }
            }
        }
        if cons_block.is_none() && alt_block.is_none() && !cons_seq && !alt_seq {
            return false;
        }
        if (cons_block.is_none() && !cons_seq && ce.is_none_or(|e| self.precedence(e) < 2)) || (alt_block.is_none() && !alt_seq && !chained && ae.is_none_or(|e| self.precedence(e) < 2)) {
            return false;
        }
        let cons_end = match cons_block {
            Some((_, semi, close)) => (semi, close),
            None => match self.sole_statement_semi(cons) {
                Some(semi) => (semi, semi),
                None => return false,
            },
        };
        let alt_semi = if alt_seq { self.paren_closer(alt, false).flatten() } else { None };
        if alt_seq && alt_semi.is_none() {
            return false;
        }
        let if_tok = self.first_tok(ast[n].span.start);
        let open = if_tok + 1;
        let close = self.first_tok(ast[cons].span.start).wrapping_sub(1);
        let else_tok = self.last_tok(ast[cons].span.end) + 1;
        if !self.kw(if_tok, Kw::If) || !self.is(open, Punct::LParen) || !self.is(close, Punct::RParen) || self.starts_statement_badly(test) || !self.kw(else_tok, Kw::Else) {
            return false;
        }
        // `{` is the first token of a block body, which is where the `(` goes; a body that is a sequence has no braces left.
        let keeps_parens = ast[test].has(flags::PARENTHESIZED);
        self.force(if_tok, Action::Skip);
        let alt_lead = if alt_seq { "(" } else { "" };
        let lead = if cons_seq { "(" } else { "" };
        if keeps_parens || self.precedence(test) <= 3 {
            self.force_text(close, &format!(")?{lead}"));
        } else {
            self.force(open, Action::Skip);
            self.force_text(close, &format!("?{lead}"));
        }
        match cons_block {
            Some((brace, semi, end)) => {
                self.force_text(brace, "(");
                self.force_text(semi, ")");
                self.force(end, Action::Skip);
                self.force_text(else_tok, &format!(":{alt_lead}"));
            }
            None if cons_seq => {
                self.force_text(cons_end.0, &format!("):{alt_lead}"));
                self.force(else_tok, Action::Skip);
            }
            None => {
                self.force_text(cons_end.0, &format!(":{alt_lead}"));
                self.force(else_tok, Action::Skip);
            }
        }
        if let Some(semi) = alt_semi {
            // The alternative's `(` goes where the `:` is, and its `;` is written after the `)`.
            self.set_closer(semi);
        }
        if let Some((brace, semi, end)) = alt_block {
            self.force_text(brace, "(");
            self.force_text(semi, ")");
            self.force(end, Action::Semi);
        }
        self.levels.insert(n, 3);
        true
    }

    /// The `;` of the only statement in `s` (a statement, or a block that holds one).
    fn sole_statement_semi(&self, s: NodeId) -> Option<usize> {
        match self.ast[s].kind {
            NodeKind::Block(list) => {
                let written = self.written(self.ast.list(list));
                let [only] = &written[..] else { return None };
                if self.levels.contains_key(only) {
                    return self.expression_terminator(*only);
                }
                // Without a `;` of its own, the `}` of the block is what ends the statement.
                self.semi_of(*only).or_else(|| {
                    let close = self.last_tok(self.ast[s].span.end);
                    if self.is(close, Punct::RBrace) { Some(close) } else { None }
                })
            }
            _ if self.levels.contains_key(&s) => self.expression_terminator(s),
            _ => self.semi_of(s),
        }
    }

    /// `if (a) return b; return c;` is `return a?b:c;`, and so is `if (a) return b; else return c;`.
    fn merge_returns(&mut self, list: &[NodeId]) {
        // From the end, so that `if (a) return 1; if (b) return 2; return 3;` is `return a?1:b?2:3;`: the pair at the end is joined first, and the
        // statement before it is then followed by a return (the joined pair).
        let mut joined: Vec<NodeId> = Vec::new();
        for (i, &s) in list.iter().enumerate().rev() {
            let next = list.get(i + 1).copied();
            if !self.join_returns(s, next, &mut joined) {
                self.join_guarded_return(list, i, &mut joined);
            }
        }
    }

    /// `if (a) return b; c(); return d;` is `return a?b:(c(),d);`: what stands between the guard and the last return is expression statements, which
    /// become the parts of a sequence in the other branch. The last `;` is the closing parenthesis, so a `}` has to follow it.
    fn join_guarded_return(&mut self, list: &[NodeId], i: usize, joined: &mut Vec<NodeId>) -> bool {
        let ast = self.ast;
        let s = list[i];
        let NodeKind::If { test, cons, alt: None } = ast[s].kind else { return false };
        if self.constant(test).is_some() || ast[s].has(flags::PARENTHESIZED) || self.merged_guards.contains(&s) {
            return false;
        }
        let mut j = i + 1;
        // What ends the run can be an `if` that was joined with the return after it (`if (c) return x; return y;`): it is one expression then.
        let mut ends_joined = false;
        while j < list.len() && matches!(ast[list[j]].kind, NodeKind::ExprStmt(_) | NodeKind::If { .. }) {
            if let NodeKind::If { alt: None, .. } = ast[list[j]].kind {
                if j > i + 1 && joined.contains(&list[j]) && list.get(j + 1).is_some_and(|&r| matches!(ast[r].kind, NodeKind::Return(Some(_))) && self.consumed.contains(&r)) {
                    ends_joined = true;
                    break;
                }
            }
            if matches!(ast[list[j]].kind, NodeKind::If { .. }) {
                self.visit_if(list[j]);
            }
            if !self.is_expression_statement(list[j]) {
                return false;
            }
            j += 1;
        }
        if j == i + 1 || j >= list.len() {
            return false;
        }
        // The last statement of the run: a return, or the return after a joined `if`.
        let last = if ends_joined { list[j + 1] } else { list[j] };
        let NodeKind::Return(Some(b)) = ast[last].kind else { return false };
        let Some((cons_return, a)) = self.sole_return(cons) else { return false };
        if self.precedence(a) < 2 || self.is_nothing(a) || (!ends_joined && self.is_nothing(b)) {
            return false;
        }
        let mut commas = Vec::with_capacity(j - i - 1);
        for &r in &list[i + 1..j] {
            match self.expression_terminator(r) {
                Some(semi) => commas.push(semi),
                None => return false,
            }
        }
        let if_tok = self.first_tok(ast[s].span.start);
        let open = if_tok + 1;
        let close = self.first_tok(ast[cons].span.start).wrapping_sub(1);
        let Some(cons_semi) = self.sole_statement_semi(cons) else { return false };
        let second_return = self.first_tok(ast[list[j]].span.start);
        let Some(last_semi) = self.semi_of(last) else { return false };
        if !self.kw(if_tok, Kw::If) || !self.is(open, Punct::LParen) || !self.is(close, Punct::RParen) || self.starts_statement_badly(test) {
            return false;
        }
        let first_return = self.first_tok(ast[cons_return].span.start);
        // A joined `if` has `return` as the text of its `if`; either way that token is what goes.
        let second_ok = if ends_joined { self.kw(second_return, Kw::If) } else { self.kw(second_return, Kw::Return) };
        if !self.kw(first_return, Kw::Return) || !second_ok || self.actions[last_semi] != Action::Keep || !self.is(last_semi + 1, Punct::RBrace) || self.actions[last_semi + 1] != Action::Keep {
            return false;
        }
        self.force_text(if_tok, "return");
        if ast[test].has(flags::PARENTHESIZED) || self.precedence(test) <= 3 {
            self.force_text(close, ")?");
        } else {
            self.force(open, Action::Skip);
            self.force_text(close, "?");
        }
        self.force(first_return, Action::Skip);
        self.force_text(cons_semi, ":(");
        for semi in commas {
            self.force_text(semi, ",");
        }
        self.force(second_return, Action::Skip);
        self.force_text(last_semi, ")");
        self.consumed.extend(list[i + 1..=if ends_joined { j + 1 } else { j }].iter().copied());
        joined.push(s);
        self.joined_ifs.insert(s);
        self.joined_ifs.insert(s);
        true
    }

    /// One `if` of a list (`next` is the statement after it): joined with the return that follows it, or with the one in its `else`. An `else if` that
    /// is joined the same way is what the first `else` holds, so `if (a) return 1; else if (b) return 2; else return 3;` is `return a?1:b?2:3;`.
    fn join_returns(&mut self, s: NodeId, next: Option<NodeId>, joined: &mut Vec<NodeId>) -> bool {
        let ast = self.ast;
        let NodeKind::If { test, cons, alt } = ast[s].kind else { return false };
        // Two guards that were made one are one `if` over the tokens of both.
        if self.constant(test).is_some() || ast[s].has(flags::PARENTHESIZED) || self.merged_guards.contains(&s) {
            return false;
        }
        // The braces of a one-statement body are about to go (the `if` is visited after its list).
        self.unbrace(cons);
        if let Some(alt) = alt {
            self.unbrace(alt);
        }
        let (cons_return, a, seq_last) = match self.sole_return(cons) {
            Some((r, a)) => (r, a, None),
            None => match self.sequence_return(cons) {
                Some((last, arg)) => (cons, arg, Some(last)),
                None => return false,
            },
        };
        let (other_return, b, else_tok) = match alt {
            Some(alt) => match self.sole_return(alt) {
                Some((r, b)) => (r, b, Some(self.last_tok(ast[cons].span.end) + 1)),
                // An `else if` that stands for a return of its own.
                None if matches!(ast[alt].kind, NodeKind::If { .. }) && self.join_returns(alt, next, joined) => (alt, alt, Some(self.last_tok(ast[cons].span.end) + 1)),
                None => return false,
            },
            None => match next.map(|next| (next, ast[next].kind)) {
                Some((next, NodeKind::Return(Some(b)))) => (next, b, None),
                // The next statement was joined into a return of its own: its `return` is the one that goes.
                Some((next, NodeKind::If { .. })) if joined.contains(&next) => (next, next, None),
                _ => return false,
            },
        };
        let chained = other_return == b;
        // `return undefined` is written as `return`, which has no value to put in a condition.
        if self.precedence(a) < 2 || (!chained && (self.precedence(b) < 2 || self.is_nothing(b))) || self.is_nothing(a) {
            return false;
        }
        let if_tok = self.first_tok(ast[s].span.start);
        let open = if_tok + 1;
        let close = self.first_tok(ast[cons].span.start).wrapping_sub(1);
        // A body that is a sequence of statements ends with the `;` of its last return, and its braces are already gone.
        let cons_semi = match seq_last {
            Some(last) => self.semi_of(last).filter(|&semi| self.actions[semi] == Action::Keep),
            None => self.sole_statement_semi(cons),
        };
        let Some(cons_semi) = cons_semi else { return false };
        if !self.kw(if_tok, Kw::If) || !self.is(open, Punct::LParen) || !self.is(close, Punct::RParen) || self.starts_statement_badly(test) {
            return false;
        }
        let first_return = self.first_tok(ast[cons_return].span.start);
        let second_return = self.first_tok(ast[other_return].span.start);
        // For a sequence, `first_return` is the `{`, which `block_sequence` made `return`; the closing `}` is left out.
        let first_ok = if seq_last.is_some() { self.is(first_return, Punct::LBrace) && self.actions[self.last_tok(ast[cons].span.end)] == Action::Skip } else { self.kw(first_return, Kw::Return) };
        if !first_ok || !(self.kw(second_return, Kw::Return) || (chained && self.kw(second_return, Kw::If))) {
            return false;
        }
        if let Some(e) = else_tok {
            if !self.kw(e, Kw::Else) {
                return false;
            }
            self.force(e, Action::Skip);
        }
        self.force_text(if_tok, "return");
        if ast[test].has(flags::PARENTHESIZED) || self.precedence(test) <= 3 {
            self.force_text(close, ")?");
        } else {
            self.force(open, Action::Skip);
            self.force_text(close, "?");
        }
        if seq_last.is_some() {
            self.force_text(first_return, "(");
            self.force_text(cons_semi, "):");
        } else {
            self.force(first_return, Action::Skip);
            self.force_text(cons_semi, ":");
        }
        self.force(second_return, Action::Skip);
        // The `return` after the `if` (or the `if` after it, joined already) is written as part of it.
        if else_tok.is_none() {
            self.consumed.insert(other_return);
        }
        joined.push(s);
        self.joined_ifs.insert(s);
        true
    }

    /// `typeof x === "undefined"` is `typeof x>"u"`: of every `typeof` result only "undefined" sorts after "u".
    fn typeof_undefined(&mut self, op: crate::ast::BinOp, left: NodeId, right: NodeId) {
        use crate::ast::BinOp::*;
        let ast = self.ast;
        let equal = matches!(op, StrictEq | Eq);
        if !(equal || matches!(op, StrictNe | Ne)) || !matches!(ast[left].kind, NodeKind::Unary { op: crate::ast::UnaryOp::Typeof, .. }) {
            return;
        }
        let NodeKind::Str(text) = ast[right].kind else { return };
        if ast.atom(text) != "undefined" || ast[right].has(flags::PARENTHESIZED) || ast[left].has(flags::PARENTHESIZED) {
            return;
        }
        let value = self.first_tok(ast[right].span.start);
        let operator = value.wrapping_sub(1);
        let wanted = match (op, self.tokens.get(operator).map(|t| t.kind)) {
            (StrictEq, Some(Kind::Punct(Punct::EqEqEq))) | (Eq, Some(Kind::Punct(Punct::EqEq))) | (StrictNe, Some(Kind::Punct(Punct::NotEqEq))) | (Ne, Some(Kind::Punct(Punct::NotEq))) => true,
            _ => false,
        };
        if wanted && self.tokens.get(value).is_some_and(|t| t.kind == Kind::String) {
            self.set_text(operator, if equal { ">" } else { "<" });
            self.set_text(value, "\"u\"");
            self.typeofs.push((self.first_tok(ast[left].span.start), value));
        }
    }

    /// `a === null || a === void 0` is `a == null`, and `a !== null && a !== void 0` is `a != null`: the side with `null` stays, with the shorter operator.
    fn nullish_check(&mut self, n: NodeId) {
        let ast = self.ast;
        let Some(pair) = nullish_pair(ast, self.sem, n) else { return };
        let NodeKind::Binary { op, left, right } = ast[n].kind else { return };
        let (kept, dead) = if pair.null_first {
            (left, (self.last_tok(ast[left].span.end) + 1, self.last_tok(ast[right].span.end) + 1))
        } else {
            (right, (self.first_tok(ast[left].span.start), self.first_tok(ast[right].span.start)))
        };
        // What stays is written `a === null` (or the other way round): three tokens, or more for `(a = b) === null`.
        let first = self.first_tok(ast[kept].span.start);
        let operator = if name_of(ast, pair.kept) == pair.kept { first + 1 } else { self.last_tok(ast[pair.kept].span.end) + 2 };
        if self.last_tok(ast[kept].span.end) != operator + 1 {
            return;
        }
        let (strict, text) = if op == crate::ast::BinOp::LogOr { (Punct::EqEqEq, "==") } else { (Punct::NotEqEq, "!=") };
        if !self.is(operator, strict) {
            return;
        }
        self.force_text(operator, text);
        self.dead.push(dead);
    }

    /// The end of a function body or a loop body: `if (a) return; b(); c();` is `a||(b(),c());` (`continue` in a loop the same way), and `if (!a) return;`
    /// is `a&&`. What follows the `if` is only expression statements, so nothing is left to skip.
    fn tail_guard(&mut self, block: NodeId, list: &[NodeId]) {
        let ast = self.ast;
        let gone = self.unreachable(block, list);
        let list = &list.iter().copied().filter(|s| !gone.contains(s)).collect::<Vec<_>>()[..];
        let Some(parent) = self.parent[block.index()] else { return };
        let (in_function, in_loop) = match ast[parent].kind {
            NodeKind::Function { body, .. } => (body == block && !ast[parent].has(flags::EXPR_BODY), false),
            NodeKind::For { body, .. } | NodeKind::ForIn { body, .. } | NodeKind::ForOf { body, .. } | NodeKind::While { body, .. } | NodeKind::DoWhile { body, .. } => (false, body == block),
            _ => (false, false),
        };
        if !in_function && !in_loop {
            return;
        }
        // An `if` in the list may be an expression of its own, which is one more statement of the kind the guard takes.
        for &s in list {
            if matches!(ast[s].kind, NodeKind::If { .. }) {
                self.visit_if(s);
            }
        }
        let Some(k) = list.iter().rposition(|&s| !self.is_expression_statement(s)) else { return };
        let rest = &list[k + 1..];
        let NodeKind::If { test, cons, alt: None } = ast[list[k]].kind else { return };
        if rest.is_empty() || self.constant(test).is_some() {
            return;
        }
        self.unbrace(cons);
        let Some(jump) = self.sole_jump(cons, in_function) else { return };
        let if_tok = self.first_tok(ast[list[k]].span.start);
        let open = if_tok + 1;
        let close = self.first_tok(ast[cons].span.start).wrapping_sub(1);
        let jump_tok = self.first_tok(ast[jump].span.start);
        let Some(jump_semi) = self.semi_of(jump) else { return };
        if !self.kw(if_tok, Kw::If) || !self.is(open, Punct::LParen) || !self.is(close, Punct::RParen) || self.starts_statement_badly(test) || self.actions[jump_semi] != Action::Keep {
            return;
        }
        // A guard that another rewrite took as the second of two (`merge_guards`) is not this one's to write again.
        if self.locked[if_tok] || self.actions[if_tok] != Action::Keep {
            return;
        }
        // Every statement after it ends with a `;` that is written.
        let mut semis = Vec::with_capacity(rest.len());
        for &r in rest {
            match self.expression_terminator(r) {
                Some(semi) => semis.push(semi),
                _ => return,
            }
        }
        let keeps_parens = ast[test].has(flags::PARENTHESIZED);
        let negated = match (ast[test].kind, keeps_parens) {
            (NodeKind::Unary { op: crate::ast::UnaryOp::Not, arg }, false) => {
                let nullish = matches!(ast[self.standing(arg)].kind, NodeKind::Binary { op: crate::ast::BinOp::Nullish, .. }) && !ast[arg].has(flags::PARENTHESIZED);
                let bang = self.first_tok(ast[test].span.start);
                if self.precedence(arg) >= 6 && !nullish && !self.starts_statement_badly(arg) && self.is(bang, Punct::Bang) { Some((bang, bang)) } else { None }
            }
            (_, false) => self.opposite_zero_test(test),
            _ => None,
        };
        // `a||rest` needs `a` to bind at least as tight as `||` (and not be `??`); `a&&rest` needs it tighter.
        if negated.is_none() && (keeps_parens || self.precedence(test) < 5 || self.precedence(test) == 4) {
            return;
        }
        let connector = if negated.is_some() { "&&" } else { "||" };
        let [first, ..] = rest else { return };
        let single_ok = rest.len() == 1 && match ast[*first].kind {
            NodeKind::ExprStmt(e) => self.precedence(e) >= if negated.is_some() { 7 } else { 6 },
            _ => false,
        };
        // The jump and its `;` are not written; the `if` becomes the condition.
        self.force(if_tok, Action::Skip);
        self.force(open, Action::Skip);
        if let Some((from, to)) = negated {
            self.force(from, Action::Skip);
            self.force(to, Action::Skip);
        }
        self.force(jump_tok, Action::Skip);
        self.force(jump_semi, Action::Skip);
        // A loop body of nothing else loses its braces (`for (...) a || b;`).
        let (o, c) = (self.first_tok(ast[block].span.start), self.last_tok(ast[block].span.end));
        let unbraced = in_loop && k == 0 && self.is(o, Punct::LBrace) && self.is(c, Punct::RBrace) && self.actions[o] == Action::Keep && self.actions[c] == Action::Keep && {
            self.force(o, Action::Skip);
            true
        };
        if single_ok {
            if unbraced {
                self.force(c, Action::Skip);
            }
            self.force_text(close, connector);
            return;
        }
        // The `;` that ends the loop (the last statement's own is the parenthesis now) is written when something follows it.
        if unbraced {
            self.force(c, Action::Semi);
        }
        self.force_text(close, &format!("{connector}("));
        let last = semis.len() - 1;
        for (i, &semi) in semis.iter().enumerate() {
            if i < last {
                self.force_text(semi, ",");
            } else {
                self.force_text(semi, ")");
            }
        }
    }

    /// The `return;` (or `continue;`, in a loop) that is all of `s`, looking through a block whose braces went.
    fn sole_jump(&self, s: NodeId, in_function: bool) -> Option<NodeId> {
        match self.ast[s].kind {
            NodeKind::Return(None) if in_function => Some(s),
            NodeKind::Continue(None) if !in_function => Some(s),
            NodeKind::Block(list) => {
                let written = self.written(self.ast.list(list));
                let [only] = &written[..] else { return None };
                let open = self.first_tok(self.ast[s].span.start);
                if self.actions.get(open) == Some(&Action::Skip) { self.sole_jump(*only, in_function) } else { None }
            }
            _ => None,
        }
    }

    /// `(a & 16) === 0` is `!(a & 16)`, and `(a & 16) !== 0` is `a & 16` where only whether it is zero matters.
    fn zero_bit_test(&mut self, n: NodeId) {
        let Some((operand, zero_first, equal)) = bit_zero_test(self.ast, n) else { return };
        let tested = !equal && self.tested(n);
        if !equal && !tested {
            return;
        }
        let open = self.first_tok(self.ast[operand].span.start).wrapping_sub(1);
        let close = self.last_tok(self.ast[operand].span.end) + 1;
        if !self.is(open, Punct::LParen) || !self.is(close, Punct::RParen) || self.locked[open] || self.locked[close] {
            return;
        }
        // The tokens of the comparison that go: `0 ===` before the operand, or `=== 0` after it.
        let (from, to) = if zero_first { (open - 2, open) } else { (close + 1, close + 3) };
        if from + 2 != to || to > self.tokens.len() || (from..to).any(|i| self.locked[i] || self.actions[i] != Action::Keep) {
            return;
        }
        if equal {
            self.force_text(open, "!(");
            self.zero_tests.insert(n, (open, close));
        } else if self.parent[n.index()].is_some_and(|p| !matches!(self.ast[p].kind, NodeKind::Unary { .. })) {
            // The bit operation binds tighter than `&&`, `||`, `?:` and the condition's own parentheses.
            self.force(open, Action::Skip);
            self.force(close, Action::Skip);
        }
        for i in from..to {
            self.force(i, Action::Skip);
        }
    }

    /// The parentheses of the bit operation when `test` is `(a & 16) === 0`, written as `!(a & 16)`: without them it is the opposite test.
    fn opposite_zero_test(&mut self, test: NodeId) -> Option<(usize, usize)> {
        let (operand, _, equal) = bit_zero_test(self.ast, test)?;
        if !equal || self.starts_statement_badly(operand) {
            return None;
        }
        self.zero_bit_test(test);
        self.zero_tests.get(&test).copied()
    }

    /// Whether only the truthiness of `n` is used: a condition, an operand of `!`, a statement of its own, or an operand of `&&` or `||` that is.
    fn tested(&self, n: NodeId) -> bool {
        let Some(p) = self.parent[n.index()] else { return false };
        match self.ast[p].kind {
            NodeKind::ExprStmt(_) => true,
            NodeKind::If { test, .. } | NodeKind::While { test, .. } | NodeKind::DoWhile { test, .. } | NodeKind::Conditional { test, .. } => test == n,
            NodeKind::For { test, .. } => test == Some(n),
            NodeKind::Unary { op: UnaryOp::Not, .. } => true,
            NodeKind::Binary { op: crate::ast::BinOp::LogAnd | crate::ast::BinOp::LogOr, .. } => !self.ast[p].has(flags::PARENTHESIZED) && self.tested(p),
            _ => false,
        }
    }

    /// `typeof x === "string"` is `typeof x == "string"`: both sides are strings, so `==` and `===` agree and the operator is a byte shorter.
    fn loose_string_equality(&mut self, op: crate::ast::BinOp, left: NodeId, right: NodeId) {
        use crate::ast::BinOp::*;
        let ast = self.ast;
        if !matches!(op, StrictEq | StrictNe | Eq | Ne) || ast[left].has(flags::PARENTHESIZED) || ast[right].has(flags::PARENTHESIZED) {
            return;
        }
        let is_typeof = |n: NodeId| matches!(ast[n].kind, NodeKind::Unary { op: UnaryOp::Typeof, .. });
        let is_text = |n: NodeId| matches!(ast[n].kind, NodeKind::Str(_));
        // `typeof x === "undefined"` is written another way, by `typeof_undefined`.
        let undefined = |n: NodeId| matches!(ast[n].kind, NodeKind::Str(t) if ast.atom(t) == "undefined");
        if !(is_typeof(left) || is_typeof(right)) || !(is_typeof(left) || is_text(left)) || !(is_typeof(right) || is_text(right)) || undefined(left) || undefined(right) {
            return;
        }
        let operator = self.last_tok(ast[left].span.end) + 1;
        match self.tokens.get(operator).map(|t| t.kind) {
            Some(Kind::Punct(Punct::EqEqEq)) if op == StrictEq => self.set_text(operator, "=="),
            Some(Kind::Punct(Punct::NotEqEq)) if op == StrictNe => self.set_text(operator, "!="),
            _ => {}
        }
        if is_typeof(left) && is_text(right) {
            self.typeofs.push((self.first_tok(ast[left].span.start), operator + 1));
        }
    }

    /// `typeof a == "string"` is `"string" == typeof a`: a text compresses better between a sign and a word than behind a name, and `return` needs no
    /// space before it. This comes last: other rewrites find the operator where it was.
    fn texts_before_typeof(&mut self) {
        for (start, value) in std::mem::take(&mut self.typeofs) {
            let operator = value - 1;
            let written = |i: usize| match self.actions[i] {
                Action::Keep => Some(self.text(i)),
                Action::Text(id) => Some(self.texts[id as usize].as_str()),
                _ => None,
            };
            let plain = |i: usize| self.closers[i] == 0 && !self.bangs[i] && !self.swaps.contains_key(&i);
            let (Some(text), Some(sign)) = (written(value), written(operator)) else { continue };
            let sign = match sign {
                "==" | "!=" | "===" | "!==" => sign,
                "<" => ">",
                ">" => "<",
                _ => continue,
            };
            if self.actions[start] != Action::Keep || self.tokens[value].kind != Kind::String || ![start, operator, value].into_iter().all(plain) {
                continue;
            }
            let all = format!("{text}{sign}typeof");
            self.force_text(start, &all);
            self.force(operator, Action::Skip);
            self.force(value, Action::Skip);
        }
    }

    /// Whether `n` is an `a || (a = b)` that is written `a ||= b`, which stands only where an assignment may.
    fn own_assign(&self, n: NodeId) -> bool {
        let ast = self.ast;
        !self.lacks.assign
            && assigns_itself(ast, self.sem, n, &|s| self.keeps_value(s)).is_some()
            && (ast[n].has(flags::PARENTHESIZED) || self.parent[n.index()].is_some_and(|parent| self.fits_as(2, n, n, parent) || self.condition_of(parent) == Some(n)))
    }

    /// Whether `sym` has the same value after a property of it was read. Reading one can run a getter, which could only give another value to a
    /// variable that a function around or in the one it belongs to writes. One that is written once has its value by then.
    fn keeps_value(&self, sym: crate::semantic::SymbolId) -> bool {
        use crate::semantic::{SymbolKind, symbol_flags};
        let symbol = self.sem.symbol(sym);
        let once = match symbol.kind {
            SymbolKind::Var | SymbolKind::Let | SymbolKind::Const | SymbolKind::Class => symbol.writes <= 1,
            _ => symbol.writes == 0,
        };
        once || symbol.flags & symbol_flags::DYNAMIC == 0 && symbol.scope != self.sem.root_scope() && !self.locals.with_arguments().contains(&symbol.scope) && self.locals.in_its_function(sym)
    }

    /// What stands in the parentheses of a condition, or behind `return` and `throw`.
    fn condition_of(&self, parent: NodeId) -> Option<NodeId> {
        match self.ast[parent].kind {
            NodeKind::If { test: at, .. } | NodeKind::While { test: at, .. } | NodeKind::DoWhile { test: at, .. } | NodeKind::Switch { disc: at, .. } | NodeKind::Return(Some(at)) | NodeKind::Throw(at) => Some(at),
            _ => None,
        }
    }

    /// `a || (a = b)` is `a ||= b`, and `&&` and `??` the same way. Last, as `texts_before_typeof`.
    fn own_assignments(&mut self) {
        for n in std::mem::take(&mut self.own_assigns) {
            let ast = self.ast;
            let NodeKind::Binary { op, left, right } = ast[n].kind else { continue };
            let NodeKind::Assign { target, .. } = ast[right].kind else { continue };
            let start = self.first_tok(ast[left].span.start);
            let operator = self.last_tok(ast[left].span.end) + 1;
            let assign = self.last_tok(ast[target].span.end) + 1;
            let close = self.last_tok(ast[right].span.end) + 1;
            let whole = self.first_tok(ast[target].span.start) == operator + 2 && self.is(operator + 1, Punct::LParen) && self.is(assign, Punct::Eq) && self.is(close, Punct::RParen);
            let plain = |i: usize| self.actions[i] == Action::Keep && self.closers[i] == 0 && !self.bangs[i] && !self.swaps.contains_key(&i);
            if !whole || !(start..=assign).all(plain) || !plain(close) {
                continue;
            }
            self.force_text(operator, match op {
                crate::ast::BinOp::LogOr => "||=",
                crate::ast::BinOp::LogAnd => "&&=",
                _ => "??=",
            });
            for i in (operator + 1..=assign).chain([close]) {
                self.force(i, Action::Skip);
            }
        }
    }

    /// `a == null ? void 0 : a.b` is `a?.b`, and `a != null ? a : b` is `a ?? b` (see `null_form`). Last, as `own_assignments`.
    fn null_checks(&mut self, moves: &Moves) {
        let plain_pair = |me: &Self, open: usize, close: usize| [open, close].iter().all(|&i| me.actions[i] == Action::Keep && me.closers[i] == 0 && !me.bangs[i] && !me.swaps.contains_key(&i));
        if self.null_forms.is_empty() {
            return;
        }
        let mut moved: Vec<usize> = moves.from.keys().copied().collect();
        moved.sort_unstable();
        for n in std::mem::take(&mut self.null_forms) {
            let ast = self.ast;
            let NodeKind::Conditional { test, cons, alt } = ast[n].kind else { continue };
            let Some(form) = null_form(ast, self.sem, n) else { continue };
            if form.link.is_some() && self.may_be_called(n, &moved) {
                continue;
            }
            let first = self.first_tok(ast[n].span.start);
            let question = self.last_tok(ast[test].span.end) + 1;
            let colon = self.last_tok(ast[cons].span.end) + 1;
            let last = self.last_tok(ast[alt].span.end);
            // The value that is checked, with the parentheses of `(a = b)`.
            let wide = ast[form.operand].has(flags::PARENTHESIZED) as usize;
            let (from, to) = (self.first_tok(ast[form.operand].span.start) - wide, self.last_tok(ast[form.operand].span.end) + wide);
            if !self.is(question, Punct::Question) || !self.is(colon, Punct::Colon) || from < first || to >= question {
                continue;
            }
            let bare = |i: usize| self.closers[i] == 0 && !self.bangs[i] && !self.swaps.contains_key(&i);
            let plain = |i: usize| self.actions[i] == Action::Keep && bare(i);
            let keeps_operand = if wide == 1 { plain(from) && plain(to) } else { from == to && plain(from) };
            if !keeps_operand || !(first..from).chain(to + 1..question).all(bare) || !plain(question) || !plain(colon) {
                continue;
            }
            // What goes besides the rest of the test, and what is written in place of a token.
            let (gone, texts): (Vec<std::ops::Range<usize>>, Vec<(usize, &str)>) = match (form.link, form.other) {
                (Some(base), _) => {
                    let base = self.first_tok(ast[base].span.start);
                    // `?.` takes the place of a `.`, and stands before a `(` or `[`.
                    let link = if self.is(base + 1, Punct::Dot) { base + 1 } else { base };
                    let other = if form.null_first { question..base + 1 } else { colon..last + 1 };
                    // (`undefined` may be `void 0` by now.)
                    if !plain(base) || !plain(base + 1) || !other.clone().all(bare) {
                        continue;
                    }
                    let mut gone = vec![other];
                    if !form.null_first {
                        gone.push(question..base + 1);
                    }
                    (gone, vec![(link, "?.")])
                }
                (None, Some(_)) => {
                    let name = if form.null_first { colon..last + 1 } else { question + 1..colon + 1 };
                    // Something moves to where `b` is, with parentheses for the place as it was: what it is there is seen when the text is read again.
                    let b = self.first_tok(ast[form.other.expect("a value")].span.start);
                    if !name.clone().all(plain) || moves.to.contains_key(&b) {
                        continue;
                    }
                    (vec![name], vec![(question, "??")])
                }
                _ => continue,
            };
            for i in (first..from).chain(to + 1..question).chain(gone.into_iter().flatten()) {
                self.force(i, Action::Skip);
            }
            for (i, text) in texts {
                self.force_text(i, text);
            }
            // `(a == null ? void 0 : a.b) && c` needs no parentheses any more.
            let open = first.wrapping_sub(1);
            if form.link.is_some() && self.is(open, Punct::LParen) && self.is(last + 1, Punct::RParen) && plain_pair(self, open, last + 1) && self.link_stands_alone(n) {
                self.force(open, Action::Skip);
                self.force(last + 1, Action::Skip);
            }
        }
    }

    /// Whether the conditional `n`, written as `a?.b`, is beside an operator that stays: a link binds tighter than all of them. (Not where it is what is
    /// called or read from, nor where it could take the place of what is around it.)
    fn link_stands_alone(&self, n: NodeId) -> bool {
        use crate::ast::BinOp;
        let ast = self.ast;
        let Some(parent) = self.parent[n.index()] else { return false };
        match ast[parent].kind {
            NodeKind::Binary { op: BinOp::LogOr | BinOp::LogAnd | BinOp::Nullish, left, right } => [left, right].iter().all(|&side| side == n || self.constant(side).is_none()),
            NodeKind::Binary { .. } => true,
            NodeKind::Unary { op, .. } => op != crate::ast::UnaryOp::Delete,
            NodeKind::Conditional { test, .. } => test == n,
            _ => false,
        }
    }

    /// Whether the value of `n` may be what is called, or what `delete` is given, where it is written: `(a == null ? void 0 : a.b)()` calls `a.b` without a
    /// `this`, and `(a?.b)()` with one. `moved`: where values start that are written in another place, in order.
    fn may_be_called(&self, mut n: NodeId, moved: &[usize]) -> bool {
        use crate::ast::BinOp;
        let ast = self.ast;
        let starts_moved = |i: usize| moved.binary_search(&i).is_ok();
        loop {
            let first = self.first_tok(ast[n].span.start);
            if starts_moved(first) || first > 0 && starts_moved(first - 1) {
                return true;
            }
            let Some(parent) = self.parent[n.index()] else { return true };
            match ast[parent].kind {
                NodeKind::Call { callee, .. } | NodeKind::New { callee, .. } => return callee == n,
                NodeKind::TaggedTemplate { .. } | NodeKind::Unary { op: crate::ast::UnaryOp::Delete, .. } => return true,
                NodeKind::Conditional { test, .. } if test == n => return false,
                NodeKind::Conditional { .. } | NodeKind::Sequence(_) | NodeKind::Binary { op: BinOp::LogOr | BinOp::LogAnd | BinOp::Nullish, .. } | NodeKind::Chain(_) => n = parent,
                // The result of a function that is written where it is called.
                NodeKind::Return(_) | NodeKind::Function { .. } => {
                    let mut function = parent;
                    while !matches!(ast[function].kind, NodeKind::Function { .. }) {
                        let Some(p) = self.parent[function.index()] else { return true };
                        function = p;
                    }
                    let start = self.first_tok(ast[function].span.start);
                    let at = moved.partition_point(|&m| m < start);
                    return moved.get(at).is_some_and(|&m| m <= first);
                }
                _ => return false,
            }
        }
    }

    // ---- parentheses that change nothing -------------------------------------------------

    /// Takes the parentheses off an expression that does not need them where it stands.
    fn drop_parens(&mut self, n: NodeId) {
        let ast = self.ast;
        let Some(parent) = self.parent[n.index()] else { return };
        // `true` and `undefined` are written as unary expressions that choose their own parentheses.
        if matches!(ast[n].kind, NodeKind::Bool(_)) || matches!(ast[n].kind, NodeKind::Ident(name) if ast.atom(name) == "undefined") {
            return;
        }
        let open = self.first_tok(ast[n].span.start).wrapping_sub(1);
        let close = self.last_tok(ast[n].span.end) + 1;
        if !self.is(open, Punct::LParen) || !self.is(close, Punct::RParen) {
            return;
        }
        // What starts a statement or an arrow body would be read as something else.
        let starts_badly = self.begins_badly(n);
        // A value that is moved to where a name is read may start a statement there.
        if (starts_badly && (self.starts_statement(n) || self.moved.contains(&open))) || self.in_for_head(n) || !(self.parens_unneeded(n, parent) || self.in_condition(n, parent)) {
            return;
        }
        // `((x))`: the outer pair may be needed, unless it is the one the parent has to have (`if ((x))`, `f((x))`).
        if self.is(open.wrapping_sub(1), Punct::LParen) && self.is(close + 1, Punct::RParen) && !self.parent_owns(n, parent, open - 1) {
            return;
        }
        self.set(open, Action::Skip);
        self.set(close, Action::Skip);
    }

    /// Whether the token at `first` is one that a statement or an arrow's body cannot start with and still be an expression.
    fn is_bad_start(&self, first: usize) -> bool {
        match self.tokens.get(first) {
            Some(t) => matches!(t.kind, Kind::Punct(Punct::LBrace) | Kind::Keyword(Kw::Function | Kw::Class)) || (t.kind == Kind::Ident && matches!(self.text(first), "async" | "let")),
            None => true,
        }
    }

    /// Whether the expression `n` is written with `{`, `function`, `class`, `async` or `let` first, which is read as something else where a
    /// statement or an arrow's body starts.
    fn begins_badly(&self, n: NodeId) -> bool {
        self.is_bad_start(self.first_written(n))
    }

    /// Whether `n` is the condition of an `if`, a loop or a `switch`, or what is returned or thrown: written with parentheses of its own, so that a
    /// comma stands there too. Not the same as fitting there: a value that is moved to such a place, or a condition that becomes `a&&b()`,
    /// may need them again.
    fn in_condition(&self, n: NodeId, parent: NodeId) -> bool {
        match self.ast[parent].kind {
            NodeKind::If { test: at, .. } | NodeKind::While { test: at, .. } | NodeKind::DoWhile { test: at, .. } | NodeKind::Switch { disc: at, .. } | NodeKind::With { object: at, .. } => at == n,
            // What is returned: not a sequence (the rewrites that follow take it for one expression), and not what starts with `{`, `function`
            // or `class` (an arrow written from the `return` puts it where a statement could start).
            NodeKind::Return(Some(at)) | NodeKind::Throw(at) => at == n && self.precedence(n) >= 2 && !self.begins_badly(n),
            _ => false,
        }
    }

    /// Whether the `(` at `at`, right before the node `n`, is one that its `parent` is written with: the parentheses of a condition, or
    /// of the call that has `n` for its only argument.
    fn parent_owns(&self, n: NodeId, parent: NodeId, at: usize) -> bool {
        match self.ast[parent].kind {
            NodeKind::If { test, .. } | NodeKind::While { test, .. } | NodeKind::DoWhile { test, .. } => test == n,
            NodeKind::Switch { disc, .. } => disc == n,
            NodeKind::With { object, .. } => object == n,
            NodeKind::Call { callee, args } | NodeKind::New { callee, args } => {
                let args = self.ast.list(args);
                args.len() == 1 && args[0] == n && self.last_tok(self.ast[callee].span.end) + 1 == at
            }
            _ => false,
        }
    }

    /// Whether what `n` begins with can be the first thing of a statement or of an arrow's expression body, where a `function`, `class` or
    /// `{` would be read as a declaration or a block. The tree from `n` up is followed while `n` is at the left of it, or where a rewrite
    /// can put it there by leaving out what is written in front: `false||f` is `f`, `if(!f)g()` is `f||g()`.
    fn starts_statement(&self, n: NodeId) -> bool {
        self.starts(n, false)
    }

    /// `starts_statement`, and with `returned` also whether `n` begins what a `return` gives, which an arrow's body may be made of.
    fn starts(&self, n: NodeId, returned: bool) -> bool {
        use crate::ast::{BinOp, UnaryOp};
        let mut at = n;
        loop {
            let Some(p) = self.parent[at.index()] else { return true };
            let left = match self.ast[p].kind {
                NodeKind::ExprStmt(_) => return true,
                NodeKind::Return(_) => return returned,
                NodeKind::If { test, .. } => return test == at,
                NodeKind::ExportDefault(value) => return value == at,
                NodeKind::Function { body, .. } => return self.ast[p].has(flags::ARROW) && body == at,
                NodeKind::Call { callee, .. } => callee == at,
                NodeKind::Member { object, .. } => object == at,
                NodeKind::TaggedTemplate { tag, .. } => tag == at,
                NodeKind::Update { .. } => !self.ast[p].has(flags::PREFIX),
                NodeKind::Assign { target, .. } => target == at,
                NodeKind::Sequence(_) => true,
                NodeKind::Binary { op: BinOp::LogAnd | BinOp::LogOr | BinOp::Nullish, left, .. } => left == at || self.defines.fold(self.ast, self.sem, left).is_some(),
                NodeKind::Binary { left, .. } => left == at,
                NodeKind::Conditional { test, .. } => test == at || self.constant(test).is_some(),
                NodeKind::Unary { op: UnaryOp::Not, .. } => true,
                _ => false,
            };
            if !left {
                return false;
            }
            at = p;
        }
    }

    /// Inside the head of a `for`, an `in` must stay inside parentheses.
    fn in_for_head(&self, mut n: NodeId) -> bool {
        while let Some(p) = self.parent[n.index()] {
            if let NodeKind::For { init: Some(init), .. } = self.ast[p].kind {
                if init == n {
                    return true;
                }
            }
            n = p;
        }
        false
    }

    /// How tightly an expression binds (higher is tighter); the precedence levels of the language.
    fn precedence(&self, n: NodeId) -> u8 {
        use crate::ast::BinOp::*;
        let n = self.standing(n);
        match self.ast[n].kind {
            NodeKind::Sequence(_) => 1,
            NodeKind::Assign { .. } | NodeKind::Yield(_) => 2,
            NodeKind::Function { .. } if self.ast[n].has(flags::ARROW) => 2,
            NodeKind::Conditional { .. } => 3,
            NodeKind::If { .. } => self.levels.get(&n).copied().unwrap_or(0),
            NodeKind::Binary { op: LogOr | LogAnd | Nullish, .. } if self.own_assign(n) => 2,
            NodeKind::Binary { op, .. } => op.precedence(),
            NodeKind::Unary { .. } | NodeKind::Await(_) => 16,
            NodeKind::Update { .. } => 17,
            NodeKind::New { .. } | NodeKind::Call { .. } | NodeKind::Member { .. } | NodeKind::TaggedTemplate { .. } | NodeKind::Chain(_) | NodeKind::ImportCall { .. } => 19,
            _ => 20,
        }
    }

    /// Whether `n`, written without its parentheses, still parses as `n` in the place its parent puts it.
    fn parens_unneeded(&self, n: NodeId, parent: NodeId) -> bool {
        self.fits(n, n, parent)
    }

    /// Whether `n` fits without parentheses in the place `slot` has under `parent`: `slot` is `n` itself, or a name that a value moves to.
    fn fits(&self, n: NodeId, slot: NodeId, parent: NodeId) -> bool {
        let n = self.standing(n);
        self.fits_as(self.precedence(n), n, slot, parent)
    }

    /// As `fits`, for an `n` that binds as tightly as `p`.
    fn fits_as(&self, p: u8, n: NodeId, slot: NodeId, parent: NodeId) -> bool {
        let ast = self.ast;
        // A logical operator mixed with `??` needs them either way.
        let mixes_nullish = |a: crate::ast::BinOp, b: crate::ast::BinOp| {
            use crate::ast::BinOp::*;
            (a == Nullish && matches!(b, LogOr | LogAnd)) || (b == Nullish && matches!(a, LogOr | LogAnd))
        };
        match ast[parent].kind {
            NodeKind::Binary { op, left, .. } => {
                if let NodeKind::Binary { op: inner, .. } = ast[n].kind {
                    if mixes_nullish(op, inner) {
                        return false;
                    }
                }
                let own = self.precedence(parent);
                if op == crate::ast::BinOp::Exp {
                    // `(-1) ** 2` and `(await x) ** 2` are errors without them; the operator groups to the right.
                    if slot == left {
                        return p > own && !matches!(ast[n].kind, NodeKind::Unary { .. } | NodeKind::Await(_));
                    }
                    return p >= own;
                }
                // `a + (b + c)` is not `a + b + c` for strings and floats: the right side needs strictly tighter.
                if slot == left { p >= own } else { p > own }
            }
            NodeKind::Unary { op, .. } => {
                if p < 16 {
                    return false;
                }
                // `-(-x)` and `+(+x)` would become `--x` and `++x`.
                let first = self.first_tok(ast[n].span.start);
                let sign = |c: char| self.tokens.get(first).is_some_and(|t| self.source[t.start as usize..].starts_with(c));
                !(matches!(op, crate::ast::UnaryOp::Neg) && sign('-') || matches!(op, crate::ast::UnaryOp::Pos) && sign('+'))
            }
            NodeKind::Await(_) => p >= 16,
            NodeKind::Update { .. } => false,
            NodeKind::Conditional { test, .. } => {
                if slot == test {
                    p > 3
                } else {
                    p >= 2 && !matches!(ast[n].kind, NodeKind::Sequence(_))
                }
            }
            NodeKind::Assign { target, .. } => slot != target && p >= 2,
            // An argument, element or value is an assignment expression: a comma would split it.
            NodeKind::Call { callee, .. } => {
                if slot == callee {
                    // `(a?.b)()` and `(a.b)()` differ from `a?.b()` only for chains; a call or member is fine.
                    matches!(ast[n].kind, NodeKind::Ident(_)) || (matches!(ast[n].kind, NodeKind::Function { .. }) && !ast[n].has(flags::ARROW)) || (matches!(ast[n].kind, NodeKind::Member { .. } | NodeKind::Call { .. }) && !self.has_chain_or_new(n))
                } else {
                    p >= 2
                }
            }
            NodeKind::New { callee, .. } => {
                if slot == callee {
                    // `new (a.b)()` is `new a.b()`, but a call or an optional link inside would change what is built.
                    matches!(ast[n].kind, NodeKind::Ident(_)) || (matches!(ast[n].kind, NodeKind::Member { .. }) && !self.has_call_or_chain(n))
                } else {
                    p >= 2
                }
            }
            NodeKind::Member { object, prop } => {
                if slot == prop {
                    false
                } else if slot == object {
                    // `(1).x` would read `1.x`; `(new A).x` is `new A.x`; chains end where the parentheses end;
                    // and under `new`, `new (f()).x()` is not `new f().x()`.
                    matches!(ast[n].kind, NodeKind::Ident(_) | NodeKind::This | NodeKind::Str(_) | NodeKind::Array(_) | NodeKind::Template { .. }) || (matches!(ast[n].kind, NodeKind::Member { .. } | NodeKind::Call { .. } | NodeKind::New { .. }) && !self.has_chain_or_new(n) && !self.under_new(parent))
                } else {
                    false
                }
            }
            NodeKind::Array(_) | NodeKind::ObjectPattern(_) | NodeKind::ArrayPattern(_) => p >= 2,
            NodeKind::Property { value, .. } => slot == value && p >= 2 && !ast[parent].has(flags::COMPUTED),
            NodeKind::ExprStmt(_) => !ast[parent].has(flags::DIRECTIVE),
            NodeKind::VarDeclarator { init, .. } => init == Some(slot) && p >= 2,
            NodeKind::Function { body, .. } if ast[parent].has(flags::ARROW) && ast[parent].has(flags::EXPR_BODY) => body == slot && p >= 2,
            NodeKind::Spread(_) => p >= 2,
            NodeKind::Template { .. } => true,
            NodeKind::Sequence(_) => p >= 1,
            _ => false,
        }
    }

    /// Whether the member chain `n` is (the end of) what a `new` constructs.
    fn under_new(&self, mut n: NodeId) -> bool {
        while let Some(p) = self.parent[n.index()] {
            match self.ast[p].kind {
                NodeKind::Member { object, .. } if object == n => n = p,
                NodeKind::New { callee, .. } => return callee == n,
                _ => return false,
            }
        }
        false
    }

    /// Whether an optional link or a `new` without arguments sits in the chain of members and calls under `n`.
    fn has_chain_or_new(&self, mut n: NodeId) -> bool {
        loop {
            n = self.standing(n);
            let node = &self.ast[n];
            if node.has(flags::OPTIONAL) {
                return true;
            }
            match node.kind {
                NodeKind::Member { object, .. } => n = object,
                NodeKind::Call { callee, .. } => n = callee,
                NodeKind::New { args, .. } => return self.ast.list(args).is_empty(),
                NodeKind::Chain(_) => return true,
                _ => return false,
            }
        }
    }

    fn has_call_or_chain(&self, mut n: NodeId) -> bool {
        loop {
            match self.ast[n].kind {
                NodeKind::Member { object, .. } => {
                    if self.ast[n].has(flags::OPTIONAL) {
                        return true;
                    }
                    n = object;
                }
                NodeKind::Ident(_) | NodeKind::This => return false,
                _ => return true,
            }
        }
    }

    /// Whether `s` is a statement that can stand alone as the body of an `if` or loop without
    /// braces, with the same meaning.
    fn can_stand_alone(&self, s: NodeId) -> bool {
        let node = &self.ast[s];
        match node.kind {
            // Not written, so there would be nothing left for the `if` or loop to run: its braces stay.
            NodeKind::ExprStmt(_) => !node.has(flags::DIRECTIVE) && !self.is_void_statement(s),
            // A declaration that is left out is not written either: the braces stay, or the `if` would take the next statement.
            NodeKind::VarDecl { kind, .. } => kind == VarKind::Var && !self.lets.contains(&s) && !self.removed.contains(&s),
            NodeKind::If { .. } | NodeKind::For { .. } | NodeKind::ForIn { .. } | NodeKind::ForOf { .. } | NodeKind::While { .. } | NodeKind::DoWhile { .. } => true,
            NodeKind::Return(_) | NodeKind::Break(_) | NodeKind::Continue(_) | NodeKind::Throw(_) | NodeKind::Try { .. } | NodeKind::Switch { .. } | NodeKind::Debugger => true,
            _ => false,
        }
    }

    /// Whether the statement ends with a `;` (or a line break standing for one) rather than a
    /// `}`: it is a simple statement, or its last part is (`if (a) b; else c` ends like `c`).
    fn needs_semicolon(&self, mut s: NodeId) -> bool {
        loop {
            match self.ast[s].kind {
                NodeKind::If { cons, alt, .. } => s = alt.unwrap_or(cons),
                NodeKind::For { body, .. } | NodeKind::ForIn { body, .. } | NodeKind::ForOf { body, .. } | NodeKind::While { body, .. } | NodeKind::With { body, .. } | NodeKind::Labeled { body, .. } => s = body,
                NodeKind::ExprStmt(_) | NodeKind::VarDecl { .. } | NodeKind::Return(_) | NodeKind::Break(_) | NodeKind::Continue(_) | NodeKind::Throw(_) | NodeKind::DoWhile { .. } | NodeKind::Debugger => return true,
                _ => return false,
            }
        }
    }

    /// Whether the statement ends in an `if` without `else`, which would take an `else` that
    /// comes right after it.
    fn ends_open(&self, mut s: NodeId) -> bool {
        loop {
            match self.ast[s].kind {
                NodeKind::If { .. } if self.joined_ifs.contains(&s) || self.as_expr.contains(&s) => return false,
                NodeKind::If { alt: None, .. } => return true,
                NodeKind::If { alt: Some(alt), .. } => s = alt,
                NodeKind::For { body, .. } | NodeKind::ForIn { body, .. } | NodeKind::ForOf { body, .. } | NodeKind::While { body, .. } | NodeKind::With { body, .. } | NodeKind::Labeled { body, .. } => s = body,
                // A block of one statement may lose its braces too, so look inside.
                NodeKind::Block(list) => match &self.written(self.ast.list(list))[..] {
                    [only] => s = *only,
                    _ => return false,
                },
                _ => return false,
            }
        }
    }

    /// Whether an `else` follows `n` once the statements around it are written without
    /// braces: `n` ends the `then` part of an `if` that has an `else`.
    fn else_follows(&self, n: NodeId) -> bool {
        let mut child = n;
        loop {
            let Some(p) = self.parent[child.index()] else { return false };
            match self.ast[p].kind {
                NodeKind::If { cons, alt, .. } => {
                    if child == cons && alt.is_some() {
                        return true;
                    }
                }
                NodeKind::For { body, .. } | NodeKind::ForIn { body, .. } | NodeKind::ForOf { body, .. } | NodeKind::While { body, .. } | NodeKind::With { body, .. } | NodeKind::Labeled { body, .. } if child == body => {}
                _ => return false,
            }
            child = p;
        }
    }

    /// `if (a) { b; }` is `if (a) b;`.
    fn unbrace(&mut self, block: NodeId) {
        let NodeKind::Block(list) = self.ast[block].kind else { return };
        let all = self.ast.list(list);
        let gone = self.unreachable(block, all);
        let reachable: Vec<NodeId> = all.iter().copied().filter(|item| !gone.contains(item)).collect();
        // What the block's own statements come to (a guard and a return joined) decides whether it is one.
        self.rewrite_statements(block, all);
        let items = self.written(&reachable);
        // Declarations that were joined are one statement, which ends like the last of them.
        let joined = |s: &NodeId| matches!(self.ast[*s].kind, NodeKind::VarDecl { kind: VarKind::Var, .. }) && !self.lets.contains(s) && !self.removed.contains(s) && !self.inlined.contains(s);
        let one = items.len() > 1 && items.iter().all(joined) && items[1..].iter().all(|&s| self.actions[self.first_tok(self.ast[s].span.start)] == Action::Joiner);
        let (s, last) = match &items[..] {
            [s] => (*s, *s),
            [s, .., last] if one => (*s, *last),
            _ => return self.block_sequence(block),
        };
        // An `if` that is written as an expression (`if (a) b()` is `a&&b()`) does not end open, so the `else` after it stays its own.
        if matches!(self.ast[s].kind, NodeKind::If { .. }) {
            self.visit_if(s);
        }
        if !self.can_stand_alone(s) || (self.ends_open(s) && self.else_follows(block)) {
            return;
        }
        // A decided `if` may vanish, and a body must not.
        if matches!(self.ast[s].kind, NodeKind::If { test, .. } if self.constant(test).is_some()) {
            return;
        }
        let open = self.first_tok(self.ast[block].span.start);
        let close = self.last_tok(self.ast[block].span.end);
        if !self.is(open, Punct::LBrace) || !self.is(close, Punct::RBrace) || close <= open + 1 {
            return;
        }
        self.set(open, Action::Skip);
        let at = self.first_tok(self.ast[s].span.start);
        self.bodies[at] = open.wrapping_sub(1) as u32;
        // The statement's own `;` stays; one that a line break or the `}` stood for is written. The last token of the statement is not always the
        // one before the `}`: an empty `else` that was taken out lies between them.
        let ends = if self.joined_ifs.contains(&s) { self.written_semi_before(open, close).is_some() } else { self.is(self.last_tok(self.ast[last].span.end), Punct::Semi) || !self.needs_semicolon(last) };
        if ends {
            self.set(close, Action::Skip);
        } else {
            self.set(close, Action::Semi);
        }
    }

    /// `if (a) { b(); c(); }` is `if (a) b(), c();` and `if (a) { b(); return c; }` is `if (a) return b(), c;`: a body of expression statements
    /// (and perhaps a `return` or `throw` at the end) is one comma expression, which needs no braces.
    fn block_sequence(&mut self, block: NodeId) {
        let ast = self.ast;
        let NodeKind::Block(list) = ast[block].kind else { return };
        let items = &self.written(ast.list(list))[..];
        let Some((&last, before)) = items.split_last() else { return };
        if before.is_empty() {
            return;
        }
        // An `if` among the statements may be an expression of its own, which a comma can join.
        for &s in items {
            if matches!(ast[s].kind, NodeKind::If { .. }) {
                self.visit_if(s);
            }
        }
        let mut commas = Vec::with_capacity(before.len());
        for &s in before {
            if !self.is_expression_statement(s) {
                return;
            }
            // A line break that stood for the `;` has no token to become a comma.
            match self.expression_terminator(s) {
                Some(semi) => commas.push(semi),
                _ => return,
            }
        }
        if self.starts_statement_badly(before[0]) {
            return;
        }
        // The last statement decides what the sequence is: an expression, a returned value or a thrown one.
        let keyword = match ast[last].kind {
            _ if self.is_expression_statement(last) => None,
            NodeKind::Return(Some(arg)) if !self.is_nothing(arg) => Some(Kw::Return),
            NodeKind::Throw(_) => Some(Kw::Throw),
            _ => return,
        };
        let open = self.first_tok(ast[block].span.start);
        let close = self.last_tok(ast[block].span.end);
        if !self.is(open, Punct::LBrace) || !self.is(close, Punct::RBrace) {
            return;
        }
        let first_at = self.first_tok(ast[before[0]].span.start);
        if let Some(kw) = keyword {
            let at = self.first_tok(ast[last].span.start);
            if !self.kw(at, kw) || self.actions[at] != Action::Keep {
                return;
            }
            // The `{` is written as `return` (or `throw`), so what was written before the first statement is that.
            self.bodies[first_at] = open as u32;
            if kw == Kw::Return {
                self.seq_returns.insert(block);
            }
            self.set_text(open, if kw == Kw::Return { "return" } else { "throw" });
            self.set(at, Action::Skip);
        } else {
            self.bodies[first_at] = open.wrapping_sub(1) as u32;
            self.set(open, Action::Skip);
        }
        for semi in commas {
            self.force_text(semi, ",");
        }
        // The last statement's own `;` stays (so does the one a `}` inside it stands for); one that a line break or the `}` stood for is written.
        if self.written_semi_before(open, close).is_some() {
            self.set(close, Action::Skip);
        } else {
            self.set(close, Action::Semi);
        }
    }

    /// `let n = x; return n;` is `return x;`.
    fn inline_returned_values(&mut self, items: &[NodeId]) {
        let ast = self.ast;
        for pair in items.windows(2) {
            if self.removed.contains(&pair[0]) || inline_returned(ast, self.sem, pair[0], pair[1]).is_none() {
                continue;
            }
            let NodeKind::VarDecl { decls, .. } = ast[pair[0]].kind else { continue };
            let NodeKind::VarDeclarator { target, .. } = ast[ast.list(decls)[0]].kind else { continue };
            let NodeKind::Return(Some(arg)) = ast[pair[1]].kind else { continue };
            let keyword = self.first_tok(ast[pair[0]].span.start);
            let name = self.first_tok(ast[target].span.start);
            let equals = name + 1;
            let Some(semi) = self.semi_of(pair[0]) else { continue };
            let ret = self.first_tok(ast[pair[1]].span.start);
            let returned = self.first_tok(ast[arg].span.start);
            let single_token = |s: &Self, i: usize| s.tokens.get(i).is_some_and(|t| t.kind == Kind::Ident);
            if !self.tokens.get(keyword).is_some_and(|_| matches!(self.text(keyword), "let" | "const" | "var"))
                || name != keyword + 1
                || !single_token(self, name)
                || !self.is(equals, Punct::Eq)
                || !self.kw(ret, Kw::Return)
                || returned != ret + 1
                || !single_token(self, returned)
                || self.actions[semi] != Action::Keep
                || semi + 1 != ret
            {
                continue;
            }
            self.force_text(keyword, "return");
            self.force(name, Action::Skip);
            self.force(equals, Action::Skip);
            self.force(semi, Action::Skip);
            self.force(ret, Action::Skip);
            self.force(returned, Action::Skip);
            self.inlined.insert(pair[0]);
        }
    }

    /// `var a = 1; while (c) body` is `for (var a = 1; c;) body`: the declarations before a `while` (merged into one, when they are several) become
    /// the start of the loop. Only `var`, which is the same wherever it is written, and not where the text of an initializer holds an `in`
    /// (the start of a `for` reads it as the head of a `for-in`).
    fn declarations_into_loops(&mut self, items: &[NodeId]) {
        let ast = self.ast;
        for (at, pair) in items.windows(2).enumerate() {
            let (NodeKind::VarDecl { kind: VarKind::Var, .. }, NodeKind::While { test, .. }) = (ast[pair[0]].kind, ast[pair[1]].kind) else { continue };
            if self.lets.contains(&pair[0]) || self.removed.contains(&pair[0]) || self.inlined.contains(&pair[0]) || self.consumed.contains(&pair[1]) || matches!(ast[test].kind, NodeKind::Bool(true)) || ast[test].has(flags::PARENTHESIZED) {
                continue;
            }
            // The first declaration of the run that was joined into one.
            let mut first = at;
            while first > 0 && self.actions[self.first_tok(ast[items[first]].span.start)] == Action::Joiner {
                first -= 1;
            }
            if items[first..=at].iter().any(|&d| self.removed.contains(&d) || self.inlined.contains(&d) || contains_in_operator(ast, d)) {
                continue;
            }
            let keyword = self.first_tok(ast[items[first]].span.start);
            let (Some(semi), w) = (self.semi_of(pair[0]), self.first_tok(ast[pair[1]].span.start)) else { continue };
            let open = w + 1;
            let close = self.last_tok(ast[test].span.end) + 1;
            if self.actions[keyword] != Action::Keep || !self.kw(keyword, Kw::Var) || self.actions[semi] != Action::Keep || semi + 1 != w || !self.kw(w, Kw::While) || !self.is(open, Punct::LParen) || !self.is(close, Punct::RParen) || self.actions[w] != Action::Keep || self.locked[keyword] || self.locked[close] {
                continue;
            }
            self.force_text(keyword, "for(var");
            self.force(w, Action::Skip);
            self.force(open, Action::Skip);
            self.force_text(close, ";)");
        }
    }

    /// Whether every statement of the list between `a` and `b` is not written, and nothing else stands there: `last` is the last token of `a`,
    /// `next` the first of `b`.
    fn only_unwritten_between(&self, a: NodeId, b: NodeId, last: usize, next: usize) -> bool {
        let Some(owner) = self.parent[a.index()] else { return false };
        let list = match self.ast[owner].kind {
            NodeKind::Program(l) | NodeKind::Block(l) | NodeKind::StaticBlock(l) => l,
            NodeKind::Case { body, .. } => body,
            _ => return false,
        };
        let (end, start) = (self.ast[a].span.end, self.ast[b].span.start);
        let between: Vec<NodeId> = self.ast.list(list).iter().copied().filter(|s| self.ast[*s].span.start >= end && self.ast[*s].span.end <= start).collect();
        let (Some(&first), Some(&final_)) = (between.first(), between.last()) else { return false };
        between.iter().all(|s| self.removed.contains(s) || self.consumed.contains(s)) && self.first_tok(self.ast[first].span.start) - last <= 2 && next - self.last_tok(self.ast[final_].span.end) <= 2
    }

    /// `!a ? b : c` is `a ? c : b`: the same value for one byte less. Done last, over what the other rewrites left standing.
    fn swap_branches(&mut self, order: &[NodeId]) {
        let ast = self.ast;
        for &n in order {
            let NodeKind::Conditional { test, cons, alt } = ast[n].kind else { continue };
            let Some(arg) = opposite(ast, test) else { continue };
            if ast[n].has(flags::PARENTHESIZED) || ast[test].has(flags::PARENTHESIZED) || ast[cons].has(flags::PARENTHESIZED) || ast[alt].has(flags::PARENTHESIZED) || matches!(ast[arg].kind, NodeKind::Unary { op: UnaryOp::Not, .. }) {
                continue;
            }
            // What goes: the `!`, or the two parentheses of `!(a & 16)` that `(a & 16) === 0` is written as.
            let zero = self.zero_tests.get(&test).copied();
            let bang = self.first_tok(ast[test].span.start);
            let (x0, x1) = (self.first_tok(ast[cons].span.start), self.last_tok(ast[cons].span.end) + 1);
            let (y0, y1) = (self.first_tok(ast[alt].span.start), self.last_tok(ast[alt].span.end) + 1);
            let plain = (x0..y1).all(|i| !self.locked[i] && !matches!(self.actions[i], Action::Skip | Action::Text(_)));
            let stands = match zero {
                Some((open, close)) => matches!(self.actions[open], Action::Text(_)) && self.actions[close] == Action::Keep && !self.locked[close] && !self.starts_statement_badly(arg),
                None => self.is(bang, Punct::Bang) && self.actions[bang] == Action::Keep && !self.locked[bang] && !self.bangs[bang],
            };
            if !stands || !self.is(x1, Punct::Colon) || y0 != x1 + 1 || !plain || x0 == 0 || !self.is(x0 - 1, Punct::Question) || self.swaps.contains_key(&x0) {
                continue;
            }
            let (from, to) = zero.unwrap_or((bang, bang));
            self.force(from, Action::Skip);
            self.force(to, Action::Skip);
            // The parentheses that the `!` needed: `!(a && b) ? c : d` is `a && b ? d : c`.
            let (open, close) = (bang + 1, self.last_tok(ast[arg].span.end) + 1);
            let around = zero.is_none() && ast[arg].has(flags::PARENTHESIZED) && self.first_tok(ast[arg].span.start) == open + 1 && self.is(open, Punct::LParen) && self.is(close, Punct::RParen);
            if around && self.precedence(arg) > 3 && !self.starts_statement_badly(arg) && [open, close].iter().all(|&i| !self.locked[i] && self.actions[i] == Action::Keep) {
                self.force(open, Action::Skip);
                self.force(close, Action::Skip);
            }
            self.swaps.insert(x0, (y0, y1, x1));
        }
    }

    /// `if (!!a)` is `if (a)`: see `double_not`. Done last, as the rewrites of an `if` and of a conditional take a `!` away or put one in front.
    fn drop_double_nots(&mut self, order: &[NodeId]) {
        for &n in order {
            let Some(value) = double_not(self.ast, &self.parent, n) else { continue };
            let first = self.first_tok(self.ast[n].span.start);
            let plain = |i: usize| self.is(i, Punct::Bang) && self.actions[i] == Action::Keep && !self.locked[i] && !self.bangs[i] && self.closers[i] == 0;
            if plain(first) && plain(first + 1) && !self.begins_badly(value) {
                self.force(first, Action::Skip);
                self.force(first + 1, Action::Skip);
            }
        }
    }

    /// `` `<!--${"[?"}${n}-->` `` is `` `<!--[?${n}-->` ``: a constant in a template is part of its text, where it is written the same way there.
    fn constants_in_template(&mut self, n: NodeId) {
        let ast = self.ast;
        let NodeKind::Template { quasis, exprs } = ast[n].kind else { return };
        let (quasis, exprs) = (ast.list(quasis), ast.list(exprs));
        let parts: Vec<usize> = quasis.iter().map(|&q| self.first_tok(ast[q].span.start)).collect();
        let is_part = |i: usize| matches!(self.tokens[i].kind, Kind::TemplateHead | Kind::TemplateMiddle | Kind::TemplateTail) && self.actions[i] == Action::Keep && !self.locked[i];
        if exprs.is_empty() || !parts.iter().all(|&i| is_part(i)) {
            return;
        }
        // The part that is being written, with the constants after it and the parts after those: one token, as the text of a template is.
        let (mut head, mut written) = (parts[0], self.text(parts[0]).to_string());
        let mut grown = false;
        for (k, &e) in exprs.iter().enumerate() {
            let (at, next) = (parts[k] + 1, parts[k + 1]);
            let after = self.text(next).to_string();
            let constant = (at + 1 == next && matches!(self.tokens[at].kind, Kind::Ident | Kind::String | Kind::Number | Kind::Keyword(_)))
                .then(|| self.defines.fold(ast, self.sem, e).and_then(|v| v.to_text()))
                .flatten()
                // A name whose declaration may stay is read where that is no longer than its value.
                .filter(|c| self.tokens[at].kind != Kind::Ident || self.locked[at] || c.len() <= 4);
            let text = written.strip_suffix("${").expect("a template goes on after its text");
            if let Some(constant) = constant.filter(|c| stands_in_template(text, c)) {
                written = format!("{text}{constant}{}", &after[1..]);
                self.force(at, Action::Skip);
                self.force(next, Action::Skip);
                grown = true;
                continue;
            }
            if grown {
                self.force_text(head, &plain_characters(&written).unwrap_or(written));
            }
            (head, written, grown) = (next, after, false);
        }
        if grown {
            self.force_text(head, &plain_characters(&written).unwrap_or(written));
        }
    }

    /// `a(); b();` is `a(), b();`: the `;` between two expression statements that stand next to each other is a `,`. Done last, when every
    /// rewrite has had its say about the statements around (an `if` that became a conditional, an arrow function that became its value).
    fn join_expressions(&mut self, order: &[NodeId]) {
        // Only in text that is not small.
        if self.shared_top.map_or_else(|| self.source.len() < join_min(), |top| top.small) {
            return;
        }
        let ast = self.ast;
        for &owner in order {
            // The statements of a block that is written as one. The top of a program and the cases of a `switch` are left as they are: joined
            // there they make the text worse for brotli.
            let list = match ast[owner].kind {
                NodeKind::Block(list) => {
                    let (open, close) = (self.first_tok(ast[owner].span.start), self.last_tok(ast[owner].span.end));
                    if self.actions[open] != Action::Keep || self.actions[close] != Action::Keep {
                        continue;
                    }
                    list
                }
                NodeKind::Program(list) if self.shared_top.is_some_and(|top| top.inside) => list,
                _ => continue,
            };
            // Those of which something is written, and where that starts.
            let written = |ctx: &Self, s: NodeId| {
                let (from, to) = (ctx.first_tok(ast[s].span.start), ctx.last_tok(ast[s].span.end));
                (from..=to).find(|&i| ctx.actions[i] != Action::Skip)
            };
            let items: Vec<(NodeId, usize)> = ast.list(list).iter().filter_map(|&s| Some((s, written(self, s)?))).collect();
            for pair in items.windows(2) {
                let [(a, _), (b, next)] = [pair[0], pair[1]];
                // An `if` that became an expression is one too, unless a `return` took it in.
                let joins = |s: NodeId| self.is_expression_statement(s) && !self.inlined.contains(&s) && !self.removed.contains(&s) && !self.consumed.contains(&s) && !self.joined_ifs.contains(&s);
                if !joins(a) || !joins(b) {
                    continue;
                }
                let Some(last) = self.expression_terminator(a) else { continue };
                if next <= last || (self.locked[last] && matches!(ast[a].kind, NodeKind::ExprStmt(_))) || (last + 1..next).any(|i| self.actions[i] != Action::Skip) {
                    continue;
                }
                let (end, start) = (ast[a].span.end, ast[b].span.start);
                let at = self.barriers.partition_point(|&b| b < end);
                if self.barriers.get(at).is_some_and(|&b| b <= start) {
                    continue;
                }
                self.force_text(last, ",");
            }
        }
    }

    /// `var a = 1; var b = 2;` is `var a = 1, b = 2;`.
    fn merge_declarations(&mut self, items: &[NodeId]) {
        for pair in items.windows(2) {
            let (NodeKind::VarDecl { kind: mut k1, .. }, NodeKind::VarDecl { kind: mut k2, .. }) = (self.ast[pair[0]].kind, self.ast[pair[1]].kind) else { continue };
            // A declaration that became a `return`, or that is not written, joins nothing.
            if self.inlined.contains(&pair[0]) || self.inlined.contains(&pair[1]) || self.removed.contains(&pair[0]) || self.removed.contains(&pair[1]) {
                continue;
            }
            // A `const` or `var` that is written `let` joins its neighbors.
            if self.lets.contains(&pair[0]) {
                k1 = VarKind::Let;
            }
            if self.lets.contains(&pair[1]) {
                k2 = VarKind::Let;
            }
            if k1 == VarKind::Const && const_is_let(self.ast, self.sem, pair[0]) {
                k1 = VarKind::Let;
            }
            if k2 == VarKind::Const && const_is_let(self.ast, self.sem, pair[1]) {
                k2 = VarKind::Let;
            }
            if k1 != k2 {
                continue;
            }
            let last = self.last_tok(self.ast[pair[0]].span.end);
            let next = self.first_tok(self.ast[pair[1]].span.start);
            if next <= last {
                continue;
            }
            // Next to each other, or with only statements that are not written between them (a function that is written where it is called).
            let apart = next - last > 2 && self.only_unwritten_between(pair[0], pair[1], last, next);
            if next - last > 2 && !apart {
                continue;
            }
            let (end, start) = (self.ast[pair[0]].span.end, self.ast[pair[1]].span.start);
            let at = self.barriers.partition_point(|&b| b < end);
            if self.barriers.get(at).is_some_and(|&b| b <= start) {
                continue;
            }
            // Between them there is a `;` or nothing (a line break stood for it).
            let semi = if self.is(last, Punct::Semi) {
                Some(last)
            } else if self.is(last + 1, Punct::Semi) && last + 1 < next {
                Some(last + 1)
            } else {
                None
            };
            if semi.is_none() && next != last + 1 && !apart {
                continue;
            }
            if let Some(semi) = semi {
                self.set(semi, Action::Skip);
            }
            self.set(next, Action::Joiner);
        }
    }

    /// A function that is called where it is written is an arrow function: `function (a) { return b }(c)` is `((a) => b)(c)`. Nothing can make it
    /// anything but a call, so a missing `prototype` and a different `this` matter only where the body reads them. `wrap`: it is not in parentheses
    /// yet. Writes the head; the body is the caller's.
    fn arrowed(&mut self, f: NodeId, wrap: bool) -> bool {
        let ast = self.ast;
        if self.legacy {
            return false;
        }
        let NodeKind::Function { name, params, body } = ast[f].kind else { return false };
        if ast[f].has(flags::GENERATOR) || ast[f].has(flags::ARROW) {
            return false;
        }
        let NodeKind::Block(list) = ast[body].kind else { return false };
        // A directive that is dropped (see `drop_strict_directive`) changes nothing.
        let mut directives = ast.list(list).iter().take_while(|&&s| ast[s].has(flags::DIRECTIVE) && matches!(ast[s].kind, NodeKind::ExprStmt(_)));
        if !directives.all(|&s| self.strict && self.is_plain_strict_directive(s)) {
            return false;
        }
        // What an arrow takes from the outside instead of having of its own.
        let mut stack = vec![f];
        while let Some(n) = stack.pop() {
            match ast[n].kind {
                NodeKind::This | NodeKind::Super | NodeKind::NewTarget => return false,
                NodeKind::Ident(a) | NodeKind::BindingIdent(a) if matches!(ast.atom(a), "arguments" | "eval") => return false,
                // What a function inside has of its own is not looked at, but a class may read the outer ones in its heritage and keys.
                NodeKind::Function { .. } if n != f && !ast[n].has(flags::ARROW) => continue,
                _ => {}
            }
            ast.for_each_child(n, |c| stack.push(c));
        }
        let first = self.first_tok(ast[f].span.start);
        let is_async = ast[f].has(flags::ASYNC);
        let kw = first + usize::from(is_async);
        let open = self.first_tok(ast[body].span.start);
        let lparen = kw + 1 + usize::from(name.is_some());
        if open == 0 || !self.kw(kw, Kw::Function) || !self.is(lparen, Punct::LParen) || !self.is(open - 1, Punct::RParen) || !self.is(open, Punct::LBrace) {
            return false;
        }
        let rparen = open - 1;
        let touched = [first, kw, lparen, rparen];
        if touched.iter().any(|&i| self.locked[i] || self.actions[i] != Action::Keep) {
            return false;
        }
        let plain = matches!(ast.list(params), [p] if matches!(ast[*p].kind, NodeKind::BindingIdent(_))) && self.is(lparen + 2, Punct::RParen);
        if wrap {
            if is_async {
                self.set_text(first, "(async");
                self.set(kw, Action::Skip);
            } else {
                self.set_text(kw, "(");
            }
        } else {
            self.set(kw, Action::Skip);
        }
        if plain && !self.emptied.contains(&f) {
            self.set(lparen, Action::Skip);
            self.set_text(rparen, "=>");
        } else {
            self.set_text(rparen, ")=>");
        }
        true
    }

    /// The head of a function that `arrowed` wrote as `a=>`, and that has no parameters after all.
    fn empty_head(&mut self, f: NodeId) {
        let NodeKind::Function { body, .. } = self.ast[f].kind else { return };
        let rparen = self.first_tok(self.ast[body].span.start) - 1;
        let lparen = self.first_tok(self.ast[f].span.start) + 1 + usize::from(self.ast[f].has(flags::ASYNC)) + usize::from(matches!(self.ast[f].kind, NodeKind::Function { name: Some(_), .. }));
        self.force_text(lparen, "(");
        self.force_text(rparen, ")=>");
    }

    /// `(() => f(x))()` is `f(x)`: an arrow function without parameters, called without arguments, whose body is one call, name or member
    /// is the value of that body (an arrow function has the `this` of where it stands, so nothing changes). Not where the call is itself a
    /// callee, which would take the `this` of a member away or give it one, and not where the value starts a statement.
    fn bare_arrow_call(&mut self, call: NodeId, callee: NodeId, args: crate::ast::List) {
        let ast = self.ast;
        if !ast.list(args).is_empty() || ast[call].has(flags::OPTIONAL) || !ast[callee].has(flags::PARENTHESIZED) || !ast[callee].has(flags::ARROW) || !ast[callee].has(flags::EXPR_BODY) || ast[callee].has(flags::ASYNC) {
            return;
        }
        let NodeKind::Function { name: None, params, body } = ast[callee].kind else { return };
        if !ast.list(params).is_empty() || ast[body].has(flags::PARENTHESIZED) || ast[body].has(flags::OPTIONAL) {
            return;
        }
        let Some(parent) = self.parent[call.index()] else { return };
        // A call, a name or a literal fits wherever the call stood; a member, an operation or an assignment only where nothing around it binds tighter.
        let loose = match ast[body].kind {
            NodeKind::Call { .. } | NodeKind::Ident(_) | NodeKind::Str(_) | NodeKind::Num(_) => false,
            NodeKind::Member { .. } | NodeKind::Unary { .. } | NodeKind::Binary { .. } | NodeKind::Conditional { .. } | NodeKind::Assign { .. } => true,
            _ => return,
        };
        if loose
            && !match ast[parent].kind {
                NodeKind::If { test, .. } | NodeKind::While { test, .. } | NodeKind::DoWhile { test, .. } => test == call,
                NodeKind::ExprStmt(_) | NodeKind::Return(_) => true,
                NodeKind::VarDeclarator { init, .. } => init == Some(call),
                _ => false,
            }
        {
            return;
        }
        if matches!(ast[parent].kind, NodeKind::Call { callee: c, .. } | NodeKind::New { callee: c, .. } if c == call) || matches!(ast[parent].kind, NodeKind::TaggedTemplate { .. }) {
            return;
        }
        if self.starts_statement_badly(body) && matches!(ast[parent].kind, NodeKind::ExprStmt(_)) {
            return;
        }
        let open = self.first_tok(ast[callee].span.start);
        let (before, after) = (open.wrapping_sub(1), self.last_tok(ast[callee].span.end) + 1);
        let end = self.last_tok(ast[call].span.end);
        if !self.is(before, Punct::LParen) || !self.is(open, Punct::LParen) || !self.is(open + 1, Punct::RParen) || !self.is(open + 2, Punct::Arrow) || self.first_tok(ast[body].span.start) != open + 3 || !self.is(after, Punct::RParen) || !self.is(after + 1, Punct::LParen) || !self.is(after + 2, Punct::RParen) || end != after + 2 {
            return;
        }
        let touched: Vec<usize> = vec![before, open, open + 1, open + 2, after, after + 1, after + 2];
        if touched.iter().any(|&i| self.locked[i] || self.actions[i] != Action::Keep) || (open + 3..after).any(|i| self.locked[i] && false) {
            return;
        }
        for i in touched {
            self.force(i, Action::Skip);
        }
    }

    /// `(e => {})(g());` as a statement: a function written where it is called whose body is empty does nothing but evaluate its arguments, so the
    /// statement is the arguments, `g();` (`a(), b();` for several). Parameters are plain names, so nothing in the call can run code of its own.
    fn empty_function_call(&mut self, call: NodeId, callee: NodeId, args: crate::ast::List) -> bool {
        let ast = self.ast;
        let list = ast.list(args);
        if list.is_empty()
            || ast[call].has(flags::OPTIONAL)
            || !ast[callee].has(flags::PARENTHESIZED)
            || ast[callee].has(flags::ASYNC)
            || ast[callee].has(flags::GENERATOR)
            || ast[callee].has(flags::DECL)
            || list.iter().any(|&a| matches!(ast[a].kind, NodeKind::Spread(_)))
        {
            return false;
        }
        let NodeKind::Function { name: None, params, body } = ast[callee].kind else { return false };
        if !ast.list(params).iter().all(|&p| matches!(ast[p].kind, NodeKind::BindingIdent(_))) || !matches!(ast[body].kind, NodeKind::Block(_)) || !self.is_empty_block(body) {
            return false;
        }
        if ast[callee].has(flags::EXPR_BODY) {
            return false;
        }
        let Some(parent) = self.parent[call.index()] else { return false };
        if !matches!(ast[parent].kind, NodeKind::ExprStmt(_)) || ast[parent].has(flags::DIRECTIVE) || ast[call].has(flags::PARENTHESIZED) {
            return false;
        }
        if self.starts_statement_badly(list[0]) {
            return false;
        }
        let (before, after) = (self.first_tok(ast[callee].span.start).wrapping_sub(1), self.last_tok(ast[callee].span.end) + 1);
        let end = self.last_tok(ast[call].span.end);
        if !self.is(before, Punct::LParen) || !self.is(after, Punct::RParen) || !self.is(after + 1, Punct::LParen) || !self.is(end, Punct::RParen) || self.is(end - 1, Punct::Comma) {
            return false;
        }
        // Nothing else may have claimed a token of the part that goes, and the first argument must follow the opening parenthesis of the call.
        if self.first_tok(ast[list[0]].span.start) != after + 2 || (before..=after + 1).any(|i| self.locked[i] || self.actions[i] != Action::Keep) || self.locked[end] || self.actions[end] != Action::Keep {
            return false;
        }
        for i in (before..=after + 1).chain(std::iter::once(end)) {
            self.force(i, Action::Skip);
        }
        true
    }

    /// A function that is written where it is called (`(function () { ... })()`) is an arrow function: see `arrowed`.
    fn iife_arrow(&mut self, f: NodeId) {
        let ast = self.ast;
        let Some(call) = self.parent[f.index()] else { return };
        if !matches!(ast[call].kind, NodeKind::Call { callee, .. } if callee == f) || ast[call].has(flags::OPTIONAL) {
            return;
        }
        let wrap = !ast[f].has(flags::PARENTHESIZED);
        let (before, after) = (self.first_tok(ast[f].span.start).wrapping_sub(1), self.last_tok(ast[f].span.end) + 1);
        let args = if wrap { after } else { after + 1 };
        if wrap && (!self.is(args, Punct::LParen) || self.locked[args] || self.actions[args] != Action::Keep) {
            return;
        }
        // The parentheses that stand there already are the ones an arrow needs.
        if !wrap && !(self.is(before, Punct::LParen) && self.is(after, Punct::RParen) && self.is(args, Punct::LParen)) {
            return;
        }
        let NodeKind::Function { body, .. } = ast[f].kind else { return };
        if !self.arrowed(f, wrap) {
            return;
        }
        if wrap {
            self.set_text(args, ")(");
            // `(function () {}())` had them for the function to be no declaration.
            let statement = self.parent[call.index()].is_some_and(|p| matches!(ast[p].kind, NodeKind::ExprStmt(_)));
            let end = self.last_tok(ast[call].span.end) + 1;
            if statement && ast[call].has(flags::PARENTHESIZED) && self.is(before, Punct::LParen) && self.is(end, Punct::RParen) {
                let free = |i: usize| !self.locked[i] && self.actions[i] == Action::Keep;
                if free(before) && free(end) {
                    self.set(before, Action::Skip);
                    self.set(end, Action::Skip);
                }
            }
        } else {
            self.force(before, Action::Keep);
            self.force(after, Action::Keep);
        }
        self.written_arrow_body(f, body);
    }

    /// The body of an arrow function: `{ return y }` is `y`. What ended the last statement is not written either, as nothing
    /// follows it (the statement the arrow stands in has its own end).
    fn written_arrow_body(&mut self, f: NodeId, body: NodeId) {
        self.arrow_expression(f, body);
        let open = self.first_tok(self.ast[body].span.start);
        if !matches!(self.actions[open], Action::Skip | Action::Text(_)) {
            return;
        }
        let close = self.last_tok(self.ast[body].span.end);
        let mut k = close;
        while k > open + 1 {
            k -= 1;
            match self.actions[k] {
                Action::Skip => {}
                Action::Semi => {
                    self.force(k, Action::Skip);
                    break;
                }
                _ => break,
            }
        }
    }

    /// `x => { return y; }` is `x => y`.
    fn arrow_expression(&mut self, f: NodeId, body: NodeId) {
        let NodeKind::Block(list) = self.ast[body].kind else { return };
        // The body's own statements first: `if (a) return b; return c;` is one `return` of a conditional, which is all there is to the body.
        self.rewrite_statements(body, self.ast.list(list));
        let items: Vec<NodeId> = self.ast.list(list).iter().copied().filter(|s| !self.consumed.contains(s) && !self.removed.contains(s)).collect();
        if items.len() > 1 {
            return self.arrow_sequence(f, body);
        }
        let [s] = &items[..] else { return };
        let joined = matches!(self.ast[*s].kind, NodeKind::If { .. }) && self.joined_ifs.contains(s);
        let arg = match self.ast[*s].kind {
            NodeKind::Return(Some(arg)) => Some(arg),
            _ if joined => None,
            _ => return,
        };
        if self.in_declaration_head(f) {
            return;
        }
        let open = self.first_tok(self.ast[body].span.start);
        let close = self.last_tok(self.ast[body].span.end);
        let ret = self.first_tok(self.ast[*s].span.start);
        // A joined `if` has its `return` written in place of the `if` (and its own parentheses, so no object literal starts it).
        let returns = if joined { self.actions[ret] != Action::Keep } else { self.kw(ret, Kw::Return) };
        if !self.is(open, Punct::LBrace) || !self.is(close, Punct::RBrace) || !returns || ret != open + 1 {
            return;
        }
        let wrap = arg.is_some_and(|arg| {
            let arg_node = &self.ast[arg];
            // An object literal would read as a block, a sequence as several arguments.
            !arg_node.has(flags::PARENTHESIZED) && (matches!(self.ast[self.standing(arg)].kind, NodeKind::Sequence(_)) || self.is(self.first_written(arg), Punct::LBrace))
        });
        if wrap {
            self.set_text(open, "(");
            self.set_text(close, ")");
        } else {
            self.set(open, Action::Skip);
            self.set(close, Action::Skip);
        }
        self.force(ret, Action::Skip);
        if let Some(semi) = self.trailing_semi(ret, self.end_of_written(body, close)) {
            self.set(semi, Action::Skip);
        }
    }

    /// Where what is written of the statements of `body` ends: at its `}`, or before the statements at its end that are written elsewhere.
    fn end_of_written(&self, body: NodeId, close: usize) -> usize {
        let NodeKind::Block(list) = self.ast[body].kind else { return close };
        let gone = self.ast.list(list).iter().rev().take_while(|s| self.removed.contains(s)).last();
        gone.map_or(close, |&s| self.first_tok(self.ast[s].span.start))
    }

    /// The `;` that is written last before the `}` at `close`, looking back over tokens that are left out, as long as it is after `from`.
    fn trailing_semi(&self, from: usize, close: usize) -> Option<usize> {
        let mut k = close.checked_sub(1)?;
        while k > from && self.actions[k] == Action::Skip {
            k -= 1;
        }
        (k > from && self.is(k, Punct::Semi) && self.actions[k] == Action::Keep).then_some(k)
    }

    /// `=> { a(); b(); return c; }` is `=> (a(), b(), c)`.
    fn arrow_sequence(&mut self, f: NodeId, body: NodeId) {
        let ast = self.ast;
        let NodeKind::Block(list) = ast[body].kind else { return };
        let items: Vec<NodeId> = ast.list(list).iter().copied().filter(|s| !self.consumed.contains(s) && !self.removed.contains(s)).collect();
        let Some((&last, before)) = items.split_last() else { return };
        // The last statement is a `return`, or an `if` that was joined into one.
        let joined = matches!(ast[last].kind, NodeKind::If { .. }) && self.joined_ifs.contains(&last);
        if !joined {
            let NodeKind::Return(Some(arg)) = ast[last].kind else { return };
            // `return undefined` loses its value to `return_nothing`, which would leave the sequence unfinished.
            if self.is_nothing(arg) {
                return;
            }
        }
        if self.in_declaration_head(f) {
            return;
        }
        // An `if` among the statements may be an expression of its own, which a comma can join.
        for &s in before {
            if matches!(ast[s].kind, NodeKind::If { .. }) {
                self.visit_if(s);
            }
        }
        let mut commas = Vec::with_capacity(before.len());
        for &s in before {
            if !self.is_expression_statement(s) {
                return;
            }
            // A line break that stood for the `;` has no token to become a comma.
            match self.expression_terminator(s) {
                Some(semi) => commas.push(semi),
                None => return,
            }
        }
        let open = self.first_tok(ast[body].span.start);
        let close = self.last_tok(ast[body].span.end);
        let ret = self.first_tok(ast[last].span.start);
        let returns = if joined { self.actions[ret] != Action::Keep } else { self.kw(ret, Kw::Return) };
        if !self.is(open, Punct::LBrace) || !self.is(close, Punct::RBrace) || !returns {
            return;
        }
        self.set_text(open, "(");
        self.set_text(close, ")");
        for semi in commas {
            self.force_text(semi, ",");
        }
        self.force(ret, Action::Skip);
        if let Some(semi) = self.trailing_semi(ret, self.end_of_written(body, close)) {
            self.set(semi, Action::Skip);
        }
    }

    /// `(e) => e` is `e => e`.
    fn arrow_parameter(&mut self, _f: NodeId, params: crate::ast::List) {
        let ast = self.ast;
        let [param] = ast.list(params) else { return };
        if !matches!(ast[*param].kind, NodeKind::BindingIdent(_)) {
            return;
        }
        let name = self.first_tok(ast[*param].span.start);
        if name == 0 || !self.is(name - 1, Punct::LParen) || !self.is(name + 1, Punct::RParen) || !self.is(name + 2, Punct::Arrow) {
            return;
        }
        self.set(name - 1, Action::Skip);
        self.set(name + 1, Action::Skip);
    }

    /// Whether `n` is inside the head of a `for` loop, where an `in` operator would be taken
    /// for the `for ... in` form (and so is not written where an expression body would put it).
    fn in_declaration_head(&self, n: NodeId) -> bool {
        let mut child = n;
        while let Some(p) = self.parent[child.index()] {
            match self.ast[p].kind {
                NodeKind::For { init: Some(init), .. } if init == child => return true,
                NodeKind::ForIn { left, .. } | NodeKind::ForOf { left, .. } if left == child => return true,
                _ => {}
            }
            child = p;
        }
        false
    }

    /// `return (() => { .. })();` is the `..`: see `called_body`. Done last, when it is known which statements are written as they stand.
    fn called_bodies(&mut self, uses: &[(NodeId, NodeId, NodeId)], moves: &mut Moves) {
        let ast = self.ast;
        if self.legacy {
            return;
        }
        let locals = self.locals;
        let there = locals.in_place.get().into_iter().flatten().filter_map(|&call| match ast[call].kind {
            NodeKind::Call { callee, .. } if ast[callee].has(flags::ARROW) => Some((call, callee)),
            _ => None,
        });
        let elsewhere: Vec<(NodeId, NodeId)> = uses.iter().filter(|(decl, value, _)| decl == value && self.arrow_decls.contains(decl)).filter_map(|&(decl, _, usage)| Some((self.parent[usage.index()]?, decl))).collect();
        for (call, function) in there.chain(elsewhere) {
            // `return a ? b : (() => { .. })();`: `if (a) return b; ..`
            let (mut at, mut top) = (self.parent[call.index()], call);
            while let Some(NodeKind::Conditional { alt, .. }) = at.map(|n| ast[n].kind) {
                if alt != top {
                    break;
                }
                (at, top) = (self.parent[at.expect("a conditional").index()], at.expect("a conditional"));
            }
            let Some(at) = at else { continue };
            if top != call && !matches!(ast[at].kind, NodeKind::Return(_)) {
                continue;
            }
            let fits = match ast[at].kind {
                NodeKind::Return(_) => true,
                NodeKind::ExprStmt(_) => !ast[at].has(flags::DIRECTIVE),
                NodeKind::Function { body, .. } => body == call,
                _ => false,
            };
            if fits {
                self.called_body(at, call, function, moves);
            }
        }
    }

    /// The `var`s of a body (`decls`), when each can be a `let` where it stands: its name is declared once, and all that reads it comes after that, in
    /// the same block or, for the head of a `for`, in the loop. Where that is not the body itself, which runs once, it is also given a value there, and
    /// no function reads it. With each, the `while` it was made the head of, if it was.
    fn vars_as_lets(&self, body: NodeId, vars: &[NodeId]) -> Option<Vec<(NodeId, Option<NodeId>)>> {
        let (ast, reads) = (self.ast, self.locals.reads());
        let mut out = Vec::new();
        let mut seen = Vec::new();
        for &decl in vars {
            let NodeKind::VarDecl { decls, .. } = ast[decl].kind else { return None };
            let region = self.parent[decl.index()]?;
            // `from`: where the names have a value (`for (var k in k)` reads one that has none).
            let (in_loop, given, from) = match ast[region].kind {
                NodeKind::Block(_) => (false, false, 0),
                NodeKind::For { init: Some(d), .. } if d == decl => (true, false, 0),
                NodeKind::ForIn { left, body, .. } | NodeKind::ForOf { left, body, .. } if left == decl => (true, true, ast[body].span.start),
                _ => return None,
            };
            for &d in ast.list(decls) {
                let NodeKind::VarDeclarator { target, init } = ast[d].kind else { return None };
                if region != body && !given && init.is_none() {
                    return None;
                }
                let mut stack = vec![target];
                while let Some(n) = stack.pop() {
                    if let NodeKind::BindingIdent(name) = ast[n].kind {
                        if sets_caught(ast, self.parent, decl, name) {
                            return None;
                        }
                        let sym = self.sem.symbol_of(n)?;
                        let fine = |&n: &NodeId| ast[n].span.start >= from.max(ast[d].span.end) && ast[n].span.end <= ast[region].span.end;
                        if seen.contains(&sym) || !reads.of(sym).iter().all(fine) || (region != body && !self.locals.in_its_function(sym)) {
                            return None;
                        }
                        seen.push(sym);
                    }
                    if !matches!(ast[n].kind, NodeKind::Function { .. }) {
                        ast.for_each_child(n, |c| stack.push(c));
                    }
                }
            }
            let keyword = self.first_tok(ast[decl].span.start);
            // A block that is written without its braces cannot hold a `let`.
            if !in_loop && region != body && [self.first_tok(ast[region].span.start), self.last_tok(ast[region].span.end)].iter().any(|&i| self.actions[i] != Action::Keep) {
                return None;
            }
            match &self.actions[keyword] {
                Action::Keep if self.kw(keyword, Kw::Var) => out.push((decl, None)),
                Action::Joiner | Action::Skip => {}
                Action::Text(_) if !in_loop => {
                    let NodeKind::Block(list) = ast[region].kind else { return None };
                    let next = ast.list(list).iter().copied().skip_while(|&n| n != decl).find(|&n| !matches!(ast[n].kind, NodeKind::VarDecl { .. }))?;
                    let NodeKind::While { .. } = ast[next].kind else { return None };
                    if self.actions[self.first_tok(ast[next].span.start)] != Action::Skip {
                        return None;
                    }
                    out.push((decl, Some(next)));
                }
                _ => return None,
            }
        }
        Some(out)
    }

    /// The body of an arrow function that is given nothing, in place of its call, where what it returns is returned: `return (() => { .. })();`, or
    /// `() => (() => { .. })()`, or a call that is a statement when the body returns nothing. `at`: the statement, or the function the call is the
    /// value of. `function`: what is called, there or (see `single_use_values`) declared elsewhere.
    fn called_body(&mut self, at: NodeId, call: NodeId, function: NodeId, moves: &mut Moves) -> Option<()> {
        let ast = self.ast;
        let (NodeKind::Call { callee, args }, NodeKind::Function { params, body, .. }) = (ast[call].kind, ast[function].kind) else { return None };
        let NodeKind::Block(list) = ast[body].kind else { return None };
        let has = |n: NodeId, flag| ast[n].has(flag);
        let given = !(ast.list(args).is_empty() && ast.list(params).is_empty()) && !self.emptied.contains(&function);
        if given || has(call, flags::OPTIONAL) || has(call, flags::PARENTHESIZED) || has(function, flags::EXPR_BODY) || has(function, flags::ASYNC) || self.away.contains(&call) || self.stands.contains_key(&call) {
            return None;
        }
        // The tokens around the body, each still written as it stands.
        let arrow = matches!(ast[at].kind, NodeKind::Function { .. });
        let statement = matches!(ast[at].kind, NodeKind::ExprStmt(_));
        let first = self.first_tok(ast[at].span.start);
        let head = self.first_tok(ast[call].span.start);
        let (open, close) = (self.first_tok(ast[body].span.start), self.last_tok(ast[body].span.end));
        let end = self.last_tok(ast[call].span.end);
        let semi = if arrow { None } else { self.semi_of(at) };
        let elsewhere = function != callee;
        let mut goes = Vec::with_capacity(12);
        let mut guards = Vec::new();
        if arrow {
            if head == 0 || !self.is(head - 1, Punct::Arrow) || self.actions[head - 1] != Action::Keep {
                return None;
            }
        } else if !statement {
            if !self.kw(first, Kw::Return) {
                return None;
            }
            goes.push(first);
            // The conditionals it is the last part of: (`return` or `:` before it, `?`, `:`).
            let NodeKind::Return(Some(mut part)) = ast[at].kind else { return None };
            let mut before = first;
            while part != call {
                let NodeKind::Conditional { test, cons, alt } = ast[part].kind else { return None };
                let (mark, colon) = (self.last_tok(ast[test].span.end) + 1, self.last_tok(ast[cons].span.end) + 1);
                if has(part, flags::PARENTHESIZED) || self.first_tok(ast[part].span.start) != before + 1 || !self.is(mark, Punct::Question) || !self.is(colon, Punct::Colon) {
                    return None;
                }
                goes.extend([mark, colon]);
                guards.push((before, mark, colon, self.first_tok(ast[test].span.start)));
                (before, part) = (colon, alt);
            }
            if before + 1 != head {
                return None;
            }
        }
        if elsewhere {
            let whole = (self.first_tok(ast[function].span.start), close + 1);
            if self.first_tok(ast[callee].span.start) != head || self.actions[head] != Action::Keep || moves.to.get(&head).is_none_or(|&(from, to, _)| (from, to) != whole) || moves.keyed.contains(&head) || !self.is(head + 1, Punct::LParen) {
                return None;
            }
            goes.extend([head + 1, end]);
        } else {
            let mut args = close + 1;
            while self.is(args, Punct::RParen) {
                args += 1;
            }
            if !self.is(head, Punct::LParen) || args != close + 2 || !self.is(args, Punct::LParen) || self.actions[open - 1] != Action::Keep {
                return None;
            }
            goes.extend([head, close + 1, args, end]);
        }
        let stands = |ctx: &Self, i: usize| ctx.actions[i] == Action::Keep && ctx.closers[i] == 0 && !ctx.bangs[i] && !ctx.swaps.contains_key(&i);
        if goes.iter().chain([&open, &close]).chain(semi.as_ref()).any(|&i| !stands(self, i)) || (!arrow && semi.is_none() && self.kw(end + 1, Kw::Else)) || !self.is(end, Punct::RParen) {
            return None;
        }
        // It is a statement still, not a part of `a && f()` or `a(), f()`: what is written before it says so.
        if statement {
            let before = (0..head).rev().find(|&i| self.actions[i] != Action::Skip);
            let starts = |i: usize| match self.actions[i] {
                Action::Keep => matches!(self.tokens[i].kind, Kind::Punct(Punct::Semi | Punct::LBrace | Punct::RBrace | Punct::RParen | Punct::Colon) | Kind::Keyword(Kw::Else)) && self.closers[i] == 0,
                Action::Semi | Action::KeptSemi => true,
                _ => false,
            };
            if !before.is_none_or(starts) {
                return None;
            }
        }
        let list = ast.list(list);
        let (&last, parent) = (list.last()?, self.parent[at.index()]?);
        if arrow && (matches!(ast[parent].kind, NodeKind::Call { callee, .. } if callee == at) || self.away.contains(&at)) {
            return None;
        }
        // What belongs to the function, and would to the one around it.
        let (mut returns, mut vars) = (Vec::new(), Vec::new());
        let mut stack: Vec<(NodeId, bool)> = list.iter().map(|&s| (s, false)).collect();
        while let Some((n, inner)) = stack.pop() {
            match ast[n].kind {
                NodeKind::VarDecl { kind: VarKind::Var, .. } if !inner && !self.lets.contains(&n) => vars.push(n),
                NodeKind::Labeled { .. } | NodeKind::With { .. } if !inner => return None,
                NodeKind::Function { .. } if has(n, flags::DECL) && !inner => return None,
                NodeKind::Function { .. } if !has(n, flags::ARROW) => continue,
                NodeKind::ExprStmt(_) if has(n, flags::DIRECTIVE) && !inner => return None,
                NodeKind::Ident(a) if ast.atom(a) == "eval" => return None,
                NodeKind::Return(value) if !inner => returns.push(value),
                _ => {}
            }
            let inner = inner || matches!(ast[n].kind, NodeKind::Function { .. });
            ast.for_each_child(n, |c| stack.push((c, inner)));
        }
        // Whether the function around it ends there: otherwise what follows would run where the body goes on to its end.
        let ends = arrow || (matches!(ast[parent].kind, NodeKind::Block(l) if ast.list(l).last() == Some(&at)) && self.parent[parent.index()].is_some_and(|f| matches!(ast[f].kind, NodeKind::Function { .. })));
        let fine = match statement {
            true => returns.is_empty() || (ends && returns.iter().all(|value| value.is_none())),
            false => ends || (list.iter().any(|&s| never_goes_on(ast, self.sem, &self.defines, s)) && returns.iter().all(|value| value.is_some_and(|v| !self.is_nothing(v)))),
        };
        if !fine {
            return None;
        }
        let lets = self.vars_as_lets(body, &vars)?;
        // `e => (() => { let e = .. })()`: what the body declares would stand beside the parameters. Its names are known when nothing is renamed.
        let mut declared = Vec::new();
        for &s in list {
            match ast[s].kind {
                NodeKind::VarDecl { decls, .. } => declared.extend(ast.list(decls).iter().copied()),
                NodeKind::Class { .. } => declared.push(s),
                _ => {}
            }
        }
        let beside = arrow && !declared.is_empty() && {
            if self.renames {
                return None;
            }
            let names = |n: NodeId| {
                let (mut names, mut stack) = (Vec::new(), vec![n]);
                while let Some(n) = stack.pop() {
                    if let NodeKind::BindingIdent(a) = ast[n].kind {
                        names.push(ast.atom(a));
                    }
                    if !matches!(ast[n].kind, NodeKind::Function { .. }) {
                        ast.for_each_child(n, |c| stack.push(c));
                    }
                }
                names
            };
            let NodeKind::Function { params: outer, .. } = ast[at].kind else { unreachable!() };
            let taken: Vec<&str> = ast.list(outer).iter().flat_map(|&p| names(p)).collect();
            declared.iter().flat_map(|&d| names(d)).any(|name| taken.contains(&name))
        };
        // Without the braces among other statements, when the last one ends as this one does. (Not in a block that is written without its own.)
        let list_of = match ast[parent].kind {
            NodeKind::Program(_) | NodeKind::Case { .. } => true,
            NodeKind::Block(_) => stands(self, self.first_tok(ast[parent].span.start)) && self.actions[self.last_tok(ast[parent].span.end)] == Action::Keep,
            _ => false,
        };
        if !guards.is_empty() && !list_of {
            return None;
        }
        for (decl, head_of) in lets {
            self.force_text(self.first_tok(ast[decl].span.start), "let");
            if let Some(NodeKind::While { test, .. }) = head_of.map(|w| ast[w].kind) {
                let w = self.first_tok(ast[head_of.expect("a loop")].span.start);
                for i in [w, w + 1, self.last_tok(ast[test].span.end) + 1] {
                    self.force(i, Action::Keep);
                }
            }
        }
        for i in goes {
            self.force(i, Action::Skip);
        }
        for (at, &(before, mark, colon, test)) in guards.iter().enumerate() {
            // See `swap_branches`: the two are written in their order again.
            if self.swaps.remove(&(mark + 1)).is_some() {
                self.force(test, Action::Keep);
            }
            self.force_text(before, if at == 0 { "if(" } else { ";if(" });
            self.force_text(mark, ")return");
            self.force_text(colon, ";");
        }
        if !elsewhere {
            for i in head + 1..open {
                self.force(i, Action::Skip);
            }
        }
        let ended = self.is(close - 1, Punct::Semi);
        let plain = matches!(ast[last].kind, NodeKind::Return(_) | NodeKind::Throw(_) | NodeKind::ExprStmt(_)) && stands(self, close - 1);
        let mut from = open;
        if beside {
            self.force_text(open, "{{");
            self.force_text(close, "}}");
        } else if !arrow && declared.is_empty() && list_of && plain && close > open + 2 {
            self.force(open, Action::Skip);
            self.force(close, Action::Skip);
            if ended {
                self.force(close - 1, Action::Skip);
            }
            from = open + 1;
        } else {
            if let Some(semi) = semi {
                self.force(semi, Action::Skip);
            }
            if !arrow {
                moves.blocks.insert(close);
            }
            // What ends with it, up to a block that is written without braces: that one's `}` stood for the `;`, unless that is the one of a statement
            // after this.
            let (mut ends_at, mut around) = (semi.unwrap_or(end), Some(parent));
            while let Some(n) = around.filter(|_| !arrow) {
                let last = self.last_tok(ast[n].span.end);
                match ast[n].kind {
                    NodeKind::Block(_) if (ends_at + 1..last).all(|i| self.actions[i] == Action::Skip) => match self.actions[last] {
                        Action::Semi => {
                            self.force(last, Action::Skip);
                            break;
                        }
                        Action::Skip => ends_at = last,
                        _ => break,
                    },
                    NodeKind::Function { .. } | NodeKind::Block(_) => break,
                    _ if last == ends_at => {}
                    _ => break,
                }
                around = self.parent[n.index()];
            }
        }
        if elsewhere {
            moves.to.insert(head, (from, close + 1, false));
        }
        Some(())
    }

    /// `undefined` or `void 0`: what `return_nothing` leaves out.
    fn is_nothing(&self, arg: NodeId) -> bool {
        match self.ast[arg].kind {
            NodeKind::Ident(name) => self.ast.atom(name) == "undefined" && self.is_global_undefined(arg),
            NodeKind::Unary { op: UnaryOp::Void, arg: inner } => matches!(self.ast[inner].kind, NodeKind::Num(v) if v.get() == 0.0),
            _ => false,
        }
    }

    fn return_nothing(&mut self, n: NodeId, arg: NodeId) {
        let node = &self.ast[arg];
        // The body of `() => undefined` is a return statement too, with no `return` written.
        if node.has(flags::PARENTHESIZED) || !self.kw(self.first_tok(self.ast[n].span.start), Kw::Return) {
            return;
        }
        // What the function returned is written where it is called (see `collapsible_calls`).
        if self.away.contains(&arg) {
            return;
        }
        // The only statement of an arrow becomes its body, `() => undefined`, not an empty one.
        if let Some(block) = self.parent[n.index()] {
            if matches!(self.ast[block].kind, NodeKind::Block(l) if self.ast.list(l).len() == 1) && self.parent[block.index()].is_some_and(|f| self.ast[f].has(flags::ARROW) && matches!(self.ast[f].kind, NodeKind::Function { .. })) {
                return;
            }
        }
        let nothing = match node.kind {
            NodeKind::Ident(name) => self.ast.atom(name) == "undefined" && self.is_global_undefined(arg),
            NodeKind::Unary { op: UnaryOp::Void, arg: inner } => matches!(self.ast[inner].kind, NodeKind::Num(v) if v.get() == 0.0),
            _ => false,
        };
        if nothing {
            let from = self.first_tok(node.span.start);
            let to = self.last_tok(node.span.end) + 1;
            self.dead.push((from, to));
        }
    }

    // ---- branches that are decided ahead of time -----------------------------------------

    fn declares_var(&self, root: NodeId) -> bool {
        var_escapes(self.ast, self.sem, root)
    }

    fn in_statement_list(&self, n: NodeId) -> bool {
        self.parent[n.index()].is_some_and(|p| matches!(self.ast[p].kind, NodeKind::Program(_) | NodeKind::Block(_) | NodeKind::StaticBlock(_) | NodeKind::Case { .. }))
    }

    /// What a condition is when it is the same every time (`true`, `"a" === "a"`, `!0`).
    fn constant(&self, test: NodeId) -> Option<bool> {
        if let NodeKind::Bool(value) = self.ast[test].kind {
            return Some(value);
        }
        if let Some(value) = self.defines.eval(self.ast, self.sem, test) {
            return Some(value.truthy());
        }
        // The condition goes with the branch, so one that only its truthiness is known of has to do nothing when it runs.
        self.defines.truthiness(self.ast, self.sem, test).filter(|_| self.only_reads(test))
    }

    /// Whether evaluating `n` can neither change anything nor throw: literals, `var` and function names, joined by `!`, `&&` and `||`.
    fn only_reads(&self, n: NodeId) -> bool {
        match self.ast[n].kind {
            NodeKind::Ident(_) => self.sem.symbol_of(n).is_some_and(|s| {
                let symbol = self.sem.symbol(s);
                matches!(symbol.kind, crate::semantic::SymbolKind::Var | crate::semantic::SymbolKind::Function | crate::semantic::SymbolKind::LexicalFunction) && symbol.flags & crate::semantic::symbol_flags::DYNAMIC == 0
            }),
            NodeKind::Member { .. } if self.defines.builtin_function(self.ast, self.sem, n) => true,
            NodeKind::Unary { op: crate::ast::UnaryOp::Not, arg } => self.only_reads(arg),
            NodeKind::Binary { op: crate::ast::BinOp::LogAnd | crate::ast::BinOp::LogOr, left, right } => self.only_reads(left) && self.only_reads(right),
            _ => self.defines.eval(self.ast, self.sem, n).is_some(),
        }
    }

    /// `if (true) a; else b;` is `a;`, and `if (false) a;` is nothing.
    fn dead_if(&mut self, n: NodeId, value: bool, cons: NodeId, alt: Option<NodeId>) {
        let (keep, drop) = if value { (Some(cons), alt) } else { (alt, Some(cons)) };
        if drop.is_some_and(|d| self.declares_var(d)) {
            return;
        }
        let start = self.first_tok(self.ast[n].span.start);
        let end = self.last_tok(self.ast[n].span.end);
        let Some(keep) = keep else {
            self.dead.push((start, end + 1));
            if !self.in_statement_list(n) {
                self.kept_semi.push(start);
            }
            return;
        };
        if self.ends_open(keep) && self.else_follows(n) {
            return;
        }
        let keep_first = self.first_tok(self.ast[keep].span.start);
        if value && alt.is_some() {
            let mut j = self.last_tok(self.ast[keep].span.end) + 1;
            while self.is(j, Punct::Semi) {
                j += 1;
            }
            if !self.kw(j, Kw::Else) {
                return;
            }
            self.dead.push((j, end + 1));
        }
        self.dead.push((start, keep_first));
        self.body_follows_header_before(n, keep, keep_first);
    }

    /// The braces of `keep` were taken off (`unbrace`), and the `if` that held it is left out up to them: what stood before the braces is no
    /// longer written, so the one statement in it follows whatever is written before that `if` (the `)` of the header it is the body of).
    fn body_follows_header_before(&mut self, n: NodeId, keep: NodeId, keep_first: usize) {
        // Only a body that is not in a list has nothing before it but its header: among statements, the one before may end with a line break.
        let NodeKind::Block(list) = self.ast[keep].kind else { return };
        if self.in_statement_list(n) {
            return;
        }
        let Some(before) = self.first_tok(self.ast[n].span.start).checked_sub(1) else { return };
        let Some(open) = keep_first.checked_sub(1) else { return };
        let items = self.written(self.ast.list(list));
        let [only] = &items[..] else { return };
        let at = self.first_tok(self.ast[*only].span.start);
        if self.actions[keep_first] == Action::Skip && self.bodies[at] == open as u32 {
            self.bodies[at] = before as u32;
        }
    }

    /// `true ? a : b` is `a`.
    fn dead_conditional(&mut self, n: NodeId, value: bool, test: NodeId, cons: NodeId, alt: NodeId) {
        if self.ast[test].has(flags::PARENTHESIZED) {
            return;
        }
        let start = self.first_tok(self.ast[n].span.start);
        let end = self.last_tok(self.ast[n].span.end);
        let mut q = self.last_tok(self.ast[test].span.end) + 1;
        while self.is(q, Punct::RParen) {
            q += 1;
        }
        let mut c = self.last_tok(self.ast[cons].span.end) + 1;
        while self.is(c, Punct::RParen) {
            c += 1;
        }
        if !self.is(q, Punct::Question) || !self.is(c, Punct::Colon) {
            return;
        }
        let kept_first = if value { q + 1 } else { c + 1 };
        let _ = alt;
        // What starts a statement or arrow body would read differently on its own.
        let starts_badly = match self.tokens.get(kept_first) {
            Some(t) => matches!(t.kind, Kind::Punct(Punct::LBrace) | Kind::Keyword(Kw::Function | Kw::Class)) || (t.kind == Kind::Ident && matches!(self.text(kept_first), "async" | "let")),
            None => true,
        };
        if starts_badly {
            return;
        }
        if value {
            self.dead.push((start, q + 1));
            self.dead.push((c, end + 1));
        } else {
            self.dead.push((start, c + 1));
        }
    }
}

/// Whether running `root` could declare a `var` visible outside it, which removing the code
/// would change.
/// The `case` clauses of a `switch` that can go: a literal in front of nothing that falls through into `default`, as `default` is what runs for it anyway.
pub(crate) fn redundant_cases(ast: &Ast, cases: crate::ast::List) -> Vec<NodeId> {
    let list = ast.list(cases);
    let mut out = Vec::new();
    for (i, &c) in list.iter().enumerate() {
        let NodeKind::Case { test: Some(t), body } = ast[c].kind else { continue };
        if !ast.list(body).is_empty() || !matches!(ast[t].kind, NodeKind::Str(_) | NodeKind::Num(_) | NodeKind::Bool(_) | NodeKind::Null) {
            continue;
        }
        // Only empty clauses stand between it and `default`.
        let mut k = i + 1;
        while k < list.len() && matches!(ast[list[k]].kind, NodeKind::Case { test: Some(_), body } if ast.list(body).is_empty()) {
            k += 1;
        }
        if k < list.len() && matches!(ast[list[k]].kind, NodeKind::Case { test: None, .. }) {
            out.push(c);
        }
    }
    out
}

/// `a === null || a === void 0` (either order, `undefined` too) or `a !== null && a !== void 0`, where `a` is a name: the check of `a` for both.
/// `(a & 16) === 0` (or `0 == (a | b)`): a bit operation with a number written in it is a number that is never `NaN`, so comparing it with
/// `0` is `!` of it, and `!== 0` of it, where only whether it is zero is asked, is it. The operand, whether the `0` is written first, and whether
/// the test is for equal.
pub(crate) fn bit_zero_test(ast: &Ast, n: NodeId) -> Option<(NodeId, bool, bool)> {
    use crate::ast::BinOp::*;
    let NodeKind::Binary { op: op @ (StrictEq | Eq | StrictNe | Ne), left, right } = ast[n].kind else { return None };
    if ast[n].has(flags::PARENTHESIZED) {
        return None;
    }
    let zero = |x: NodeId| matches!(ast[x].kind, NodeKind::Num(v) if v.get() == 0.0) && !ast[x].has(flags::PARENTHESIZED);
    let (operand, zero_first) = match (zero(left), zero(right)) {
        (false, true) => (left, false),
        (true, false) => (right, true),
        _ => return None,
    };
    // Written in parentheses: the operators bind more loosely than a comparison, so they are there when the operand is one of them.
    let NodeKind::Binary { op: BitAnd | BitOr | BitXor, left: l, right: r } = ast[operand].kind else { return None };
    let number = |x: NodeId| is_number(ast, x);
    (ast[operand].has(flags::PARENTHESIZED) && (number(l) || number(r))).then_some((operand, zero_first, matches!(op, StrictEq | Eq)))
}

/// A number written out, or arithmetic on nothing but numbers (`16 | 2`, `1 << 4`).
fn is_number(ast: &Ast, x: NodeId) -> bool {
    use crate::ast::BinOp::*;
    match ast[x].kind {
        NodeKind::Num(_) => true,
        NodeKind::Unary { op: UnaryOp::Neg | UnaryOp::Pos | UnaryOp::BitNot, arg } => is_number(ast, arg),
        NodeKind::Binary { op: Add | Sub | Mul | Div | Rem | Exp | BitAnd | BitOr | BitXor | Shl | Shr | UShr, left, right } => is_number(ast, right) && is_number(ast, left),
        _ => false,
    }
}

/// The test that is true where `test` is false, when it is a part of it: `a` for `!a`, and `a & 16` for `(a & 16) === 0`.
pub(crate) fn opposite(ast: &Ast, test: NodeId) -> Option<NodeId> {
    match ast[test].kind {
        NodeKind::Unary { op: UnaryOp::Not, arg } => Some(arg),
        _ => bit_zero_test(ast, test).and_then(|(operand, _, equal)| equal.then_some(operand)),
    }
}

/// For `a || (a = b)`, `a && (a = b)` and `a ?? (a = b)`: the value `b`. `a` is a name, or a property of `this` or of a name that keeps its
/// value: it is looked up twice as written, and once in `a ||= b`.
pub(crate) fn assigns_itself(ast: &Ast, sem: &Semantic, n: NodeId, keeps: &dyn Fn(crate::semantic::SymbolId) -> bool) -> Option<NodeId> {
    use crate::ast::BinOp::*;
    let NodeKind::Binary { op: LogOr | LogAnd | Nullish, left, right } = ast[n].kind else { return None };
    let NodeKind::Assign { op: crate::ast::AssignOp::Assign, target, value } = ast[right].kind else { return None };
    (ast[right].has(flags::PARENTHESIZED) && same_place(ast, sem, left, target, keeps)).then_some(value)
}

/// Whether `left` and `target` are one variable, or one property. `keeps`: whether a variable has the same value after a property of it was read.
pub(crate) fn same_place(ast: &Ast, sem: &Semantic, left: NodeId, target: NodeId, keeps: &dyn Fn(crate::semantic::SymbolId) -> bool) -> bool {
    if ast[left].has(flags::PARENTHESIZED) || ast[target].has(flags::PARENTHESIZED) {
        return false;
    }
    let same_name = |a: NodeId, b: NodeId| match (ast[a].kind, ast[b].kind) {
        (NodeKind::Ident(x), NodeKind::Ident(y)) => match (sem.symbol_of(a), sem.symbol_of(b)) {
            (Some(s), Some(t)) => s == t,
            (None, None) => x == y,
            _ => false,
        },
        _ => false,
    };
    match (ast[left].kind, ast[target].kind) {
        (NodeKind::Member { object: a, prop: p }, NodeKind::Member { object: b, prop: q }) => {
            let plain = |m: NodeId| !ast[m].has(flags::COMPUTED) && !ast[m].has(flags::OPTIONAL);
            let object = matches!((ast[a].kind, ast[b].kind), (NodeKind::This, NodeKind::This)) || same_name(a, b) && sem.symbol_of(a).is_none_or(keeps);
            let prop = match (ast[p].kind, ast[q].kind) {
                (NodeKind::PropName(x), NodeKind::PropName(y)) | (NodeKind::PrivateName(x), NodeKind::PrivateName(y)) => x == y,
                _ => false,
            };
            plain(left) && plain(target) && object && prop && !ast[a].has(flags::PARENTHESIZED) && !ast[b].has(flags::PARENTHESIZED)
        }
        _ => same_name(left, target),
    }
}

pub(crate) struct NullishPair {
    /// The name that is checked, on the first side.
    pub operand: NodeId,
    /// The first side is the one that has `null`.
    pub null_first: bool,
    /// The name (or `(a = b)`) of the side that has `null`.
    pub kept: NodeId,
}

/// For `(a = b)` the name `a`, else the node itself.
fn name_of(ast: &Ast, n: NodeId) -> NodeId {
    match ast[n].kind {
        NodeKind::Assign { op: crate::ast::AssignOp::Assign, target, .. } if ast[n].has(flags::PARENTHESIZED) && matches!(ast[target].kind, NodeKind::Ident(_)) => target,
        _ => n,
    }
}

/// Whether both are names of one variable.
fn same_name(ast: &Ast, sem: &Semantic, a: NodeId, b: NodeId) -> bool {
    match (ast[a].kind, ast[b].kind) {
        (NodeKind::Ident(x), NodeKind::Ident(y)) => match (sem.symbol_of(a), sem.symbol_of(b)) {
            (Some(s), Some(t)) => s == t,
            (None, None) => x == y,
            _ => false,
        },
        _ => false,
    }
}

/// A conditional that asks whether a name is `null` or `undefined`, and could say so with `?.` or `??`.
pub(crate) struct NullForm {
    /// What is checked: a name, or `(a = b)`.
    pub operand: NodeId,
    /// The branch for `null` is the first one.
    pub null_first: bool,
    /// For `a == null ? void 0 : a.b.c()`: the `a` that the other branch begins with.
    pub link: Option<NodeId>,
    /// For `a != null ? a : b`: the `b`.
    pub other: Option<NodeId>,
}

pub(crate) fn null_form(ast: &Ast, sem: &Semantic, n: NodeId) -> Option<NullForm> {
    use crate::ast::BinOp::*;
    let NodeKind::Conditional { test, cons, alt } = ast[n].kind else { return None };
    if [test, cons, alt].iter().any(|&x| ast[x].has(flags::PARENTHESIZED)) {
        return None;
    }
    let NodeKind::Binary { op, left, right } = ast[test].kind else { return None };
    let (operand, null_first) = match op {
        Eq | Ne => {
            let null = |x: NodeId| !ast[x].has(flags::PARENTHESIZED) && (matches!(ast[x].kind, NodeKind::Null) || is_undefined(ast, sem, x));
            let operand = if null(right) { left } else if null(left) { right } else { return None };
            if ast[operand].has(flags::PARENTHESIZED) && name_of(ast, operand) == operand {
                return None;
            }
            (operand, op == Eq)
        }
        LogOr | LogAnd => (nullish_pair(ast, sem, test)?.kept, op == LogOr),
        _ => return None,
    };
    let name = name_of(ast, operand);
    if !matches!(ast[name].kind, NodeKind::Ident(_)) {
        return None;
    }
    let (when_null, value) = if null_first { (cons, alt) } else { (alt, cons) };
    if same_name(ast, sem, name, value) {
        // `??` binds more loosely than all but a few operators, and does not stand beside `||` and `&&`.
        let tight = match ast[when_null].kind {
            NodeKind::Binary { op, .. } => !matches!(op, LogOr | LogAnd | Nullish),
            NodeKind::Function { .. } => !ast[when_null].has(flags::ARROW),
            NodeKind::Conditional { .. } | NodeKind::Assign { .. } | NodeKind::Yield(_) | NodeKind::Sequence(_) => false,
            _ => true,
        };
        return tight.then_some(NullForm { operand, null_first, link: None, other: Some(when_null) });
    }
    if !is_undefined(ast, sem, when_null) {
        return None;
    }
    let mut at = value;
    if let NodeKind::Chain(inner) = ast[at].kind {
        at = inner;
    }
    loop {
        let inner = match ast[at].kind {
            NodeKind::Member { object, .. } => object,
            NodeKind::Call { callee, .. } => callee,
            _ => return None,
        };
        if ast[inner].has(flags::PARENTHESIZED) {
            return None;
        }
        if same_name(ast, sem, name, inner) {
            // `eval(a)` sees the names around it, and `eval?.(a)` does not.
            let direct = matches!(ast[inner].kind, NodeKind::Ident(x) if ast.atom(x) == "eval");
            return (!ast[at].has(flags::OPTIONAL) && !direct).then_some(NullForm { operand, null_first, link: Some(inner), other: None });
        }
        at = inner;
    }
}

/// The value of `!!value`, where only its being true or not is asked: the condition of an `if`, a loop or a conditional, what `!` negates, and the
/// operands of `&&` and `||` there.
pub(crate) fn double_not(ast: &Ast, parent: &[Option<NodeId>], n: NodeId) -> Option<NodeId> {
    let not = |n: NodeId| match ast[n].kind {
        NodeKind::Unary { op: UnaryOp::Not, arg } => Some(arg),
        _ => None,
    };
    let inner = not(n)?;
    let value = not(inner).filter(|_| !ast[inner].has(flags::PARENTHESIZED))?;
    let mut at = n;
    loop {
        let p = parent[at.index()]?;
        match ast[p].kind {
            NodeKind::Unary { op: UnaryOp::Not, .. } => return Some(value),
            NodeKind::If { test, .. } | NodeKind::Conditional { test, .. } | NodeKind::While { test, .. } | NodeKind::DoWhile { test, .. } | NodeKind::For { test: Some(test), .. } => return (test == at).then_some(value),
            NodeKind::Binary { op: crate::ast::BinOp::LogAnd | crate::ast::BinOp::LogOr, .. } => at = p,
            _ => return None,
        }
    }
}

/// Whether two reads are of one declared name.
pub(crate) fn same_declared(sem: &Semantic, a: NodeId, b: NodeId) -> bool {
    sem.symbol_of(a).is_some() && sem.symbol_of(a) == sem.symbol_of(b)
}

/// The comparison in `!(a === b)`, with the operator that says the opposite.
pub(crate) fn negated_equality(ast: &Ast, n: NodeId) -> Option<(NodeId, crate::ast::BinOp, &'static str)> {
    use crate::ast::BinOp::*;
    let NodeKind::Unary { op: UnaryOp::Not, arg } = ast[n].kind else { return None };
    match ast[arg].kind {
        NodeKind::Binary { op: Eq, .. } => Some((arg, Ne, "!=")),
        NodeKind::Binary { op: StrictEq, .. } => Some((arg, StrictNe, "!==")),
        NodeKind::Binary { op: Ne, .. } => Some((arg, Eq, "==")),
        NodeKind::Binary { op: StrictNe, .. } => Some((arg, StrictEq, "===")),
        _ => None,
    }
}

/// Whether `constant` reads as itself after `text` in a template, whatever comes next: nothing in it is escaped, and the two do not make an escape
/// or the start of an expression together.
pub(crate) fn stands_in_template(text: &str, constant: &str) -> bool {
    !constant.contains(['\\', '`', '$', '\r']) && !text.ends_with('$') && !text.ends_with("\\0")
}

/// `void 0`, or the global `undefined`.
pub(crate) fn is_undefined(ast: &Ast, sem: &Semantic, x: NodeId) -> bool {
    match ast[x].kind {
        NodeKind::Unary { op: UnaryOp::Void, arg } => matches!(ast[arg].kind, NodeKind::Num(_)),
        NodeKind::Ident(a) => ast.atom(a) == "undefined" && sem.symbol_of(x).is_none() && !ast[x].has(flags::ASSIGNED),
        _ => false,
    }
}

pub(crate) fn nullish_pair(ast: &Ast, sem: &Semantic, n: NodeId) -> Option<NullishPair> {
    use crate::ast::BinOp::*;
    let NodeKind::Binary { op: outer, left, right } = ast[n].kind else { return None };
    let inner = match outer {
        LogOr => StrictEq,
        LogAnd => StrictNe,
        _ => return None,
    };
    if ast[left].has(flags::PARENTHESIZED) || ast[right].has(flags::PARENTHESIZED) {
        return None;
    }
    // Which of `null` and `undefined` a node is, if it is either.
    let literal = |x: NodeId| -> Option<bool> {
        match ast[x].kind {
            NodeKind::Null => Some(true),
            NodeKind::Unary { op: UnaryOp::Void, arg } if matches!(ast[arg].kind, NodeKind::Num(_)) => Some(false),
            NodeKind::Ident(a) if ast.atom(a) == "undefined" && sem.symbol_of(x).is_none() && !ast[x].has(flags::ASSIGNED) => Some(false),
            _ => None,
        }
    };
    // One side: the name and whether it is compared with `null`.
    let side = |s: NodeId| -> Option<(NodeId, bool)> {
        let NodeKind::Binary { op, left, right } = ast[s].kind else { return None };
        if op != inner || ast[left].has(flags::PARENTHESIZED) && name_of(ast, left) == left || ast[right].has(flags::PARENTHESIZED) {
            return None;
        }
        match (literal(left), literal(right)) {
            (None, Some(is_null)) if matches!(ast[left].kind, NodeKind::Ident(_)) || name_of(ast, left) != left => Some((left, is_null)),
            (Some(is_null), None) if matches!(ast[right].kind, NodeKind::Ident(_)) => Some((right, is_null)),
            _ => None,
        }
    };
    let ((first, first_null), (second, second_null)) = (side(left)?, side(right)?);
    // `(a = b) === null || a === void 0`: what is assigned is looked at first.
    if first_null == second_null || name_of(ast, second) != second || (name_of(ast, first) != first && !first_null) {
        return None;
    }
    same_name(ast, sem, name_of(ast, first), second).then_some(NullishPair { operand: first, null_first: first_null, kept: if first_null { first } else { second } })
}

pub(crate) fn declares_var(ast: &Ast, root: NodeId) -> bool {
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        match ast[n].kind {
            NodeKind::VarDecl { kind: VarKind::Var, .. } => return true,
            NodeKind::Function { .. } | NodeKind::StaticBlock(_) => continue,
            _ => {}
        }
        ast.for_each_child(n, |c| stack.push(c));
    }
    false
}

/// Whether a `var` declared in `root` is seen from outside it, so that leaving `root` out would change what the rest of the program finds:
/// a name read or written elsewhere (it is `undefined` there when `root` never runs, and a function-wide `var` makes the name exist), a
/// property of the global object at the top of a script, a name `eval` or `with` can reach, or one that is not a plain `var` of its own
/// (a parameter that is declared again, a pattern). A `var` that only `root` itself mentions goes with it.
pub(crate) fn var_escapes(ast: &Ast, sem: &Semantic, root: NodeId) -> bool {
    use crate::semantic::{ScopeKind, SymbolKind, scope_flags, symbol_flags};
    if !declares_var(ast, root) {
        return false;
    }
    let mut inside: crate::fxhash::FastMap<crate::semantic::SymbolId, (u32, u32)> = Default::default();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        match ast[n].kind {
            NodeKind::VarDecl { kind: VarKind::Var, decls } => {
                for &d in ast.list(decls) {
                    let NodeKind::VarDeclarator { target, init } = ast[d].kind else { return true };
                    let NodeKind::BindingIdent(_) = ast[target].kind else { return true };
                    let Some(sym) = sem.symbol_of(target) else { return true };
                    let counts = inside.entry(sym).or_insert((0, 0));
                    counts.1 += init.is_some() as u32;
                }
            }
            NodeKind::Function { .. } | NodeKind::StaticBlock(_) => continue,
            _ => {}
        }
        ast.for_each_child(n, |c| stack.push(c));
    }
    let root_scope = sem.root_scope();
    for (&sym, _) in inside.iter() {
        let symbol = sem.symbol(sym);
        if symbol.kind != SymbolKind::Var || symbol.flags & (symbol_flags::DYNAMIC | symbol_flags::EXPORTED) != 0 || sem.scope(symbol.scope).flags & scope_flags::HAS_EVAL != 0 || (symbol.scope == root_scope && sem.scope(root_scope).kind != ScopeKind::Module) {
            return true;
        }
    }
    // Every mention of the names inside `root`, closures in it included.
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if matches!(ast[n].kind, NodeKind::Ident(_)) {
            if let Some(counts) = sem.symbol_of(n).and_then(|s| inside.get_mut(&s)) {
                if ast[n].has(flags::ASSIGNED) {
                    counts.1 += 1;
                    counts.0 += ast[n].has(flags::READ_ALSO) as u32;
                } else {
                    counts.0 += 1;
                }
            }
        }
        ast.for_each_child(n, |c| stack.push(c));
    }
    inside.iter().any(|(&sym, &(reads, writes))| {
        let symbol = sem.symbol(sym);
        symbol.reads > reads || symbol.writes > writes
    })
}

/// Whether something outside these statements of a block may refer to a name that they declare, or that cannot be told.
pub(crate) fn names_escape(ast: &Ast, sem: &Semantic, statements: &[NodeId]) -> bool {
    use crate::semantic::{scope_flags, symbol_flags};
    // Reads and writes of each name inside.
    let mut inside: crate::fxhash::FastMap<crate::semantic::SymbolId, (u32, u32)> = Default::default();
    let mut stack: Vec<(NodeId, bool)> = statements.iter().map(|&s| (s, true)).collect();
    while let Some((n, own)) = stack.pop() {
        let name = match ast[n].kind {
            NodeKind::VarDecl { kind, decls } if own || kind == VarKind::Var => {
                for &d in ast.list(decls) {
                    let NodeKind::VarDeclarator { target, init } = ast[d].kind else { return true };
                    let (NodeKind::BindingIdent(_), Some(sym)) = (ast[target].kind, sem.symbol_of(target)) else { return true };
                    inside.entry(sym).or_default().1 += init.is_some() as u32;
                }
                None
            }
            // A function declared in a block inside may be a name of the whole function in code that is not strict.
            NodeKind::Function { name, .. } if ast[n].has(flags::DECL) => {
                if !own {
                    return true;
                }
                name
            }
            NodeKind::Class { name, .. } if own => name,
            NodeKind::TsEnum { .. } | NodeKind::TsNamespace { .. } => return true,
            _ => None,
        };
        if let Some(name) = name {
            let Some(sym) = sem.symbol_of(name) else { return true };
            inside.entry(sym).or_default();
        }
        if !matches!(ast[n].kind, NodeKind::Function { .. } | NodeKind::Class { .. }) {
            ast.for_each_child(n, |c| stack.push((c, false)));
        }
    }
    if inside.is_empty() {
        return false;
    }
    if inside.keys().any(|&sym| sem.symbol(sym).flags & (symbol_flags::DYNAMIC | symbol_flags::EXPORTED) != 0 || sem.scope(sem.symbol(sym).scope).flags & scope_flags::HAS_EVAL != 0) {
        return true;
    }
    // Every mention of the names inside, in functions too.
    let mut stack = statements.to_vec();
    while let Some(n) = stack.pop() {
        if matches!(ast[n].kind, NodeKind::Ident(_)) {
            if let Some(counts) = sem.symbol_of(n).and_then(|s| inside.get_mut(&s)) {
                counts.1 += ast[n].has(flags::ASSIGNED) as u32;
                counts.0 += (!ast[n].has(flags::ASSIGNED) || ast[n].has(flags::READ_ALSO)) as u32;
            }
        }
        ast.for_each_child(n, |c| stack.push(c));
    }
    inside.iter().any(|(&sym, &(reads, writes))| sem.symbol(sym).reads > reads || sem.symbol(sym).writes > writes)
}

fn is_plain_identifier(text: &str) -> bool {
    let mut bytes = text.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_' || b == b'$') && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$')
}

/// The shortest way to write the number `text`, if shorter than `text`.
pub(crate) fn shorten_number(text: &str) -> Option<String> {
    // Nearly every number is a whole one that is as short as it gets: an exponent pays from three zeros at the end (`1000` is `1e3`, `100`
    // stays). Up to 15 digits every whole number is a different value, so none has a shorter spelling that reads back the same.
    let digits = text.as_bytes();
    if digits.len() <= 15 && digits.iter().all(u8::is_ascii_digit) && (digits.len() == 1 || digits[0] != b'0') && !digits.ends_with(b"000") {
        return None;
    }
    spell_shorter(text)
}

fn spell_shorter(text: &str) -> Option<String> {
    let clean: String = text.chars().filter(|&c| c != '_').collect();
    let b = clean.as_bytes();
    // `017` and `08` mean other things in sloppy code; leave them.
    if b.len() > 1 && b[0] == b'0' && b[1].is_ascii_digit() {
        return None;
    }
    let value = if b.len() > 2 && b[0] == b'0' && matches!(b[1], b'x' | b'X' | b'o' | b'O' | b'b' | b'B') {
        let radix = match b[1] {
            b'x' | b'X' => 16,
            b'o' | b'O' => 8,
            _ => 2,
        };
        let v = u64::from_str_radix(&clean[2..], radix).ok()?;
        if v >= 1 << 53 {
            return None;
        }
        v as f64
    } else {
        clean.parse::<f64>().ok()?
    };
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let best = shortest(value);
    (best.len() < text.len()).then_some(best)
}

/// The text of a string literal for `value`, in the quote that needs the fewest escapes.
/// Two string literals with the same quote as one, by their text. `None` when the quotes differ, and when the text would mean something else
/// put together: `'\0' + '1'` would be the octal escape `\01`.
pub(crate) fn join_literals(a: &str, b: &str) -> Option<String> {
    let quote = a.chars().next().filter(|q| matches!(q, '"' | '\''))?;
    let (head, tail) = (a.strip_suffix(quote).filter(|head| !head.is_empty())?, b.strip_prefix(quote).filter(|tail| tail.ends_with(quote))?);
    if tail.starts_with(|c: char| c.is_ascii_digit()) {
        if let Some(before) = head.strip_suffix('0') {
            if before.bytes().rev().take_while(|&c| c == b'\\').count() % 2 == 1 {
                return None;
            }
        }
    }
    Some(format!("{head}{tail}"))
}

fn string_literal(value: &str) -> String {
    let (singles, doubles) = (value.matches('\'').count(), value.matches('"').count());
    let quote = if doubles <= singles { '"' } else { '\'' };
    let mut out = String::with_capacity(value.len() + 2);
    out.push(quote);
    let chars: Vec<char> = value.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            '\0' if !chars.get(i + 1).is_some_and(|d| d.is_ascii_digit()) => out.push_str("\\0"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn shortest(v: f64) -> String {
    if v == 0.0 {
        return "0".to_string();
    }
    // Rust prints the fewest digits that read back as the same number: `1.5e-7`.
    let scientific = format!("{v:e}");
    let (mantissa, exponent) = scientific.split_once('e').expect("an exponent");
    let exp: i32 = exponent.parse().expect("an exponent number");
    let digits: String = mantissa.chars().filter(|&c| c != '.').collect();
    let n = digits.len() as i32;
    let plain = if exp >= 0 {
        if n <= exp + 1 {
            format!("{digits}{}", "0".repeat((exp + 1 - n) as usize))
        } else {
            format!("{}.{}", &digits[..(exp + 1) as usize], &digits[(exp + 1) as usize..])
        }
    } else {
        format!(".{}{digits}", "0".repeat((-exp - 1) as usize))
    };
    let shift = exp - (n - 1);
    let exponential = if shift == 0 { digits.clone() } else { format!("{digits}e{shift}") };
    if exponential.len() < plain.len() { exponential } else { plain }
}

#[cfg(test)]
mod tests {
    use super::shorten_number;

    #[test]
    fn whole_numbers_left_alone_have_no_shorter_spelling() {
        let edges = (1..=15).flat_map(|n| {
            let top = 10u64.pow(n);
            [top - 1, top, top + 1, top.saturating_sub(100), top + 100, top - 10, top + 10, top / 2, top / 8 * 3]
        });
        for n in (0..200_000).chain(edges) {
            let text = n.to_string();
            assert_eq!(shorten_number(&text), super::spell_shorter(&text), "{text}");
        }
    }

    #[test]
    fn numbers_take_their_shortest_spelling() {
        let cases = [
            ("1000", "1e3"),
            ("0.5", ".5"),
            ("1.0", "1"),
            ("0x10", "16"),
            ("1_000_000", "1e6"),
            ("0.00015", "15e-5"),
            ("1500000", "15e5"),
            ("100", "100"),
            ("1e3", "1e3"),
            ("0.0", "0"),
            ("5.", "5"),
            ("0b11", "3"),
            ("123456789", "123456789"),
            ("1.5e10", "15e9"),
        ];
        for (input, want) in cases {
            let got = shorten_number(input).unwrap_or_else(|| input.to_string());
            assert_eq!(got, want, "{input}");
        }
        // Leave legacy octal and anything too big to be exact alone.
        assert_eq!(shorten_number("017"), None);
        assert_eq!(shorten_number("0xFFFFFFFFFFFFFFFFF"), None);
    }
}


/// A string literal (quotes included) as a template literal, when that is shorter: a line break or a tab is one byte there where the string
/// needs two, and a quote needs none. `None` when the string has an escape a template does not allow (an octal one), a carriage return (a
/// template would read it as a line feed), a `${` or a backtick that would need an escape of its own more than it saves, or when the result is
/// not shorter.
pub(crate) fn as_template(token: &str) -> Option<String> {
    let body = token.get(1..token.len().checked_sub(1)?)?;
    if !body.contains('\\') || body.contains('\r') {
        return None;
    }
    let mut out = String::with_capacity(token.len());
    out.push('`');
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                q @ ('"' | '\'') => out.push(q),
                // `\0` followed by a digit, and `\1` to `\9`, are octal escapes (or worse) that a template refuses.
                '0' if !chars.peek().is_some_and(char::is_ascii_digit) => out.push_str("\\0"),
                '1'..='9' | '0' => return None,
                // A line continuation: a template reads it the same way, unless a carriage return is involved (ruled out above).
                other => {
                    out.push('\\');
                    out.push(other);
                }
            },
            '`' => out.push_str("\\`"),
            '$' if chars.peek() == Some(&'{') => out.push_str("\\$"),
            other => out.push(other),
        }
    }
    out.push('`');
    // One byte saved is not worth it: the many strings that save a single byte (`"\n"`) make a program that is smaller by that byte and
    // worse for gzip and brotli, which match a string quote as well as the rest of a line.
    (out.len() + 2 <= token.len()).then_some(out)
}

/// A template literal with no substitution (backticks included) as a string literal, when that is not longer: the text of a template that
/// has no line break and no escape of its own is the same in quotes. `None` when it would be longer (a line break is `\n` in a string),
/// holds a carriage return or a line continuation, or is already written best.
pub(crate) fn template_as_string(token: &str) -> Option<String> {
    let body = token.get(1..token.len().checked_sub(1)?)?;
    if body.contains('\r') {
        return None;
    }
    let mut out = String::with_capacity(token.len() + 2);
    out.push('"');
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next()? {
                '\n' | '\r' | '\u{2028}' | '\u{2029}' => return None,
                '`' => out.push('`'),
                '$' => out.push('$'),
                '"' => out.push_str("\\\""),
                other => {
                    out.push('\\');
                    out.push(other);
                }
            },
            '\n' => out.push_str("\\n"),
            '"' => out.push_str("\\\""),
            other => out.push(other),
        }
    }
    out.push('"');
    // A string that would need the other quote stays a template: a program with one kind of quote compresses better.
    if best_quote(&out).is_some() {
        return None;
    }
    (out.len() <= token.len()).then_some(out)
}

/// A string token with the characters its escapes stand for: `"\u00e9\u{1f600}"` is `"é😀"`, as the output keeps text that is not ASCII
/// anyway. What cannot be seen in an editor (a space other than ` `, a mark that joins or turns text, half of a pair) stays an escape, and
/// so does ASCII. Only text is written so: mostly one script, with letters inside a word or several that go up and down, or as many ASCII letters. A table of characters (what may stand in a
/// name, by range) goes up nearly every time, and its escapes compress better than the characters. `None` when there is nothing to change.
fn plain_characters(token: &str) -> Option<String> {
    if !token.contains('\\') || !(token.contains("\\u") || token.contains("\\x")) {
        return None;
    }
    // Four hexadecimal digits, two, or as many as stand in braces: the number, and what is behind them.
    fn number(rest: &str) -> Option<(u32, &str)> {
        let (digits, after) = if let Some(rest) = rest.strip_prefix("u{") {
            rest.split_once('}')?
        } else {
            let len = if rest.starts_with('u') { 4 } else { 2 };
            (rest.get(1..1 + len)?, &rest[1 + len..])
        };
        digits.bytes().all(|b| b.is_ascii_hexdigit()).then(|| u32::from_str_radix(digits, 16).ok()).flatten().map(|n| (n, after))
    }
    let shown = |c: char| !c.is_ascii() && crate::unicode::is_seen(c);
    let mut out = String::with_capacity(token.len());
    let mut rest = token;
    // How often the next character is a higher one, and a lower one.
    let (mut last, mut up, mut down) = ('\0', 0usize, 0usize);
    // Characters beside others of their script (from U+3000 on scripts are longer than 256 characters).
    let mut together = 0usize;
    let script = |c: char| (c as u32 >> 8).min(0x30);
    let mut in_word = false;
    // `\u00c0-\u00d6` is a range of characters.
    let mut ranged = false;
    // Kana, Han and Hangul.
    let mut east = 0usize;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        let escape = &rest[at + 1..];
        if escape.starts_with(['u', 'x']) {
            let found = number(escape).and_then(|(n, after)| match n {
                0xD800..=0xDBFF => {
                    let (low, after) = number(after.strip_prefix('\\').filter(|low| low.starts_with('u'))?)?;
                    (0xDC00..=0xDFFF).contains(&low).then(|| (0x10000 + ((n - 0xD800) << 10) + (low - 0xDC00), after))
                }
                n => Some((n, after)),
            });
            if let Some((c, after)) = found.and_then(|(n, after)| Some((char::from_u32(n).filter(|c| shown(*c))?, after))) {
                out.push(c);
                // `inv\\xe1lida`: two letters in front or behind.
                let letter = |b: &u8| b.is_ascii_alphabetic();
                in_word |= out.len() > 2 && out.as_bytes()[..out.len() - c.len_utf8()].iter().rev().take(2).filter(|b| letter(b)).count() == 2;
                in_word |= after.as_bytes().iter().take(2).filter(|b| letter(b)).count() == 2;
                ranged |= after.starts_with('-');
                east += matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7a3}') as usize;
                rest = after;
                match c.cmp(&last) {
                    std::cmp::Ordering::Less => down += 1,
                    _ => up += 1,
                }
                together += (script(last) == script(c)) as usize;
                last = c;
                continue;
            }
        }
        // Another escape stays, with the character it is about.
        let len = escape.chars().next().map_or(0, char::len_utf8);
        out.push_str(&rest[at..at + 1 + len]);
        rest = &escape[len..];
    }
    out.push_str(rest);
    let count = up + down;
    // `S\u0171r\xe9s`, `m\xe9s`: Latin text, whose accents are of several blocks, has more letters without one.
    let latin = || !ranged && out.bytes().filter(u8::is_ascii_alphabetic).count() >= count;
    // `\u691c\u7d22`: a word of East Asian writing, or a short one of another script (`\u062a\u0635\u0641\u064a\u0627\u062a`), which goes down somewhere.
    let word = !ranged && together * 2 >= count - 1 && (east > 1 && east == count || count > 3 && count <= 12 && down > 0);
    (count > 0 && (word || together * 2 >= count - 1 && (in_word || count > 2 && down * 3 >= up - 1) || latin())).then_some(out)
}

/// How a string token is written: as a template where that may stand and is shorter, or with `requote`. `None` when it is that already.
fn best_string(token: &str, may_be_template: bool) -> Option<String> {
    let plain = plain_characters(token);
    let text = plain.as_deref().unwrap_or(token);
    let better = if may_be_template { as_template(text) } else { None }.or_else(|| best_quote(text));
    better.or(plain)
}

/// A string token as it is written: with the characters its escapes stand for, and with the best quote. `None` when it is that already.
pub(crate) fn requote(token: &str) -> Option<String> {
    if !token.starts_with(['"', '\'']) {
        return None;
    }
    match plain_characters(token) {
        Some(plain) => best_quote(&plain).or(Some(plain)),
        None => best_quote(token),
    }
}

/// A string token with the quote that needs the fewest escapes: `"say \"hi\""` is `'say "hi"'`. A tie goes to `"`, so that a program has one
/// kind of quote where it can, which compresses better. `None` when the token is already written that way.
fn best_quote(token: &str) -> Option<String> {
    let quote = token.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let body = token.get(1..token.len().checked_sub(1)?)?;
    if !body.contains('"') && !body.contains('\'') {
        if quote == '"' {
            return None;
        }
        return Some(format!("\"{body}\""));
    }
    // What each quote would cost, counting every quote character in the value (escaped or not).
    let (mut doubles, mut singles) = (0usize, 0usize);
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next()? {
                '"' => doubles += 1,
                '\'' => singles += 1,
                _ => {}
            },
            '"' => doubles += 1,
            '\'' => singles += 1,
            _ => {}
        }
    }
    let other = if doubles <= singles { '"' } else { '\'' };
    if other == quote {
        return None;
    }
    let mut out = String::with_capacity(token.len());
    out.push(other);
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next()? {
                q @ ('"' | '\'') if q != other => out.push(q),
                q => {
                    out.push('\\');
                    out.push(q);
                }
            },
            q if q == other => {
                out.push('\\');
                out.push(q);
            }
            q => out.push(q),
        }
    }
    out.push(other);
    Some(out)
}

/// Whether the tree under `n` holds the operator `in`.
fn contains_in_operator(ast: &Ast, n: NodeId) -> bool {
    let mut stack = vec![n];
    while let Some(n) = stack.pop() {
        if matches!(ast[n].kind, NodeKind::Binary { op: crate::ast::BinOp::In, .. }) {
            return true;
        }
        ast.for_each_child(n, |c| stack.push(c));
    }
    false
}

/// Whether the value of `n` is a string, whatever the names in it stand for.
fn surely_string(ast: &Ast, n: NodeId) -> bool {
    match ast[n].kind {
        NodeKind::Str(_) | NodeKind::Template { .. } => true,
        NodeKind::Binary { op: crate::ast::BinOp::Add, left, right } => surely_string(ast, left) || surely_string(ast, right),
        NodeKind::Conditional { cons, alt, .. } => surely_string(ast, cons) && surely_string(ast, alt),
        _ => false,
    }
}

/// A global function that makes the same object called without `new`: the error types, `Array`, `Object` and `Function`, and `RegExp` where
/// it is given a string or flags (a regular expression alone it would give back, and not copy).
pub(crate) fn builtin_callable_without_new(ast: &Ast, sem: &Semantic, callee: NodeId, args: &[NodeId]) -> bool {
    let NodeKind::Ident(name) = ast[callee].kind else { return false };
    if ast.atom(name) == "RegExp" {
        let copies = match *args {
            [pattern] => surely_string(ast, pattern),
            [pattern, given, ..] => !matches!(ast[pattern].kind, NodeKind::Spread(_)) && surely_string(ast, given) || surely_string(ast, pattern),
            [] => true,
        };
        return copies && !ast[callee].has(flags::PARENTHESIZED) && sem.symbol_of(callee).is_none();
    }
    !ast[callee].has(flags::PARENTHESIZED)
        && sem.symbol_of(callee).is_none()
        && matches!(ast.atom(name), "Error" | "TypeError" | "RangeError" | "SyntaxError" | "ReferenceError" | "EvalError" | "URIError" | "AggregateError" | "Array" | "Object" | "Function")
}

#[cfg(test)]
mod regexp_tests {
    fn small(code: &str) -> String {
        crate::minify::minify(code, &crate::minify::Options { syntax: true, ..Default::default() }).expect("minifies")
    }

    #[test]
    fn regexp_is_called_where_it_makes_a_new_one() {
        for code in ["new RegExp('a')", "new RegExp(`a${b}`)", "new RegExp(a+'b')", "new RegExp(a?'b':`c`)", "new RegExp(a,'u')", "new RegExp('a',b)"] {
            let out = small(&format!("x({code})"));
            assert!(out.contains("RegExp(") && !out.contains("new"), "{code}: {out}");
        }
        for code in ["new RegExp(a)", "new RegExp(a+b)", "new RegExp(a?'b':c)", "new RegExp(a,b)", "new RegExp(...a,'u')"] {
            let out = small(&format!("x({code})"));
            assert!(out.contains("new RegExp("), "{code}: {out}");
        }
        assert!(small("export function f(RegExp){return new RegExp('a')}").contains("new "));
    }
}

#[cfg(test)]
mod slots_tests {
    use super::*;

    /// Two stretches of ten tokens, as one thread visits them: the later tokens first.
    fn two(all: &Slots<u32>) -> (Slots<u32>, Slots<u32>) {
        (all.stretch(5..10), all.stretch(0..5))
    }

    #[test]
    fn stretches_that_keep_to_themselves_agree() {
        let mut all = Slots::new(0u32, 10);
        let (mut late, mut early) = two(&all);
        late[7] = 1;
        early[4] = 2;
        // Looked at, and not changed there; a look back is at what was there before.
        assert_eq!((early[5], late[4]), (0, 0));
        assert!(Slots::agree([&late, &early].into_iter()));
        all.take(&late);
        all.take(&early);
        assert_eq!(all.all, [0, 0, 0, 0, 2, 0, 0, 1, 0, 0]);
    }

    #[test]
    fn a_look_at_what_another_stretch_changed_is_noticed() {
        let all = Slots::new(0u32, 10);
        let (mut late, early) = two(&all);
        late[5] = 1;
        assert_eq!(early.get(5), Some(&0));
        assert!(!Slots::agree([&late, &early].into_iter()));
    }

    #[test]
    fn a_change_outside_a_stretch_is_noticed() {
        let all = Slots::new(0u32, 10);
        let (mut late, early) = two(&all);
        late[4] = 1;
        assert!(!Slots::agree([&late, &early].into_iter()));
        let (late, mut early) = two(&all);
        early.fill(3..6, 1);
        assert!(!Slots::agree([&late, &early].into_iter()));
    }

    #[test]
    fn a_look_at_what_a_stretch_does_not_hold_is_noticed() {
        let all = Slots::new(0u32, 1000);
        let part = all.stretch(400..500);
        assert_eq!(part.get(1000), None);
        assert!(Slots::agree([&part].into_iter()));
        assert_eq!(part.get(10), Some(&0));
        assert!(!Slots::agree([&part].into_iter()));
    }
}
