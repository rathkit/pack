//! Minification of a finished bundle: shorter names and no whitespace.
//!
//! The bundler's output is parsed again, which gives scopes, symbols and the tokens exactly
//! as the parser read them (so regular expressions and template parts are right). Names are
//! then chosen per scope, most-used first, and the tokens are written out with only the
//! separators that keep them apart.
//!
//! Renaming is safe by construction: a new name is never one that code inside the scope
//! reaches in an outer scope, never a global the file mentions, and never another binding of
//! the same scope. Names that must stay are left alone: bindings visible to a direct `eval`,
//! declarations exported with `export const x`, the implicit `arguments`, and, in an IIFE,
//! everything at the top level, which is global.
//!
//! Whitespace is dropped wherever it carries no meaning. Where a line break stood in for a
//! semicolon (the parser records these), a `;` takes its place, which is what the
//! automatic insertion would have produced anyway.

use std::borrow::Cow;

mod fragments;
mod leftover;
pub(crate) mod relocate;
pub use fragments::{Layout, Told, ToldStatement, REUSED_PIECES, forget_pieces, keep_pieces, minify_chunk, next_build, plain_text, skip_blank, word_spans};

type HashMap<K, V> = crate::fxhash::FastMap<K, V>;
type HashSet<K> = crate::fxhash::FastSet<K>;

use crate::ast::{Ast, Atom, NodeId, NodeKind, flags};
use crate::lexer::{Kind, Kw, Punct, Token};
use crate::compress::{Action, Plan};
use crate::parser::{self, ParseOptions};
use crate::semantic::{ScopeId, ScopeKind, Semantic, SymbolId, SymbolKind, scope_flags};

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    /// Remove whitespace, comments and semicolons that can go.
    pub whitespace: bool,
    /// Rename local bindings to short names.
    pub identifiers: bool,
    /// Write the same program shorter: `!0` for `true`, `a.b` for `a["b"]`, no braces around
    /// single statements, merged declarations, and so on (see `compress`). Output is compact.
    pub syntax: bool,
    /// The top level is global (an IIFE), so its names cannot change.
    pub keep_top_level: bool,
    /// Leave alone the names that show at run time: functions, classes, and variables that
    /// name an anonymous function or class (`const f = () => {}`).
    /// `None` leaves the choice to the caller.
    pub keep_names: Option<bool>,
    /// The output is es5: syntax of es2015 (template literals) is not written.
    pub legacy: bool,
    /// The whole output is strict code (a module, or a file that begins with `'use strict'`): the directive in a function is not written.
    pub strict: bool,
    /// The output is a file without that directive, which runs as sloppy code: see `ParseOptions::sloppy`.
    pub sloppy: bool,
    /// The output may not use `||=`, `&&=` and `??=` (es2021).
    pub old_assign: bool,
    /// The output may not use `?.` and `??` (es2020).
    pub old_null: bool,
    /// Names that stay as they are, wherever they are declared, and that no other name is changed to.
    pub reserved: &'static [String],
    /// The top level is that of this program alone, also in a script.
    pub top_level: bool,
}

impl Options {
    pub(crate) fn lacks(&self) -> crate::compress::Lacks {
        crate::compress::Lacks { assign: self.old_assign, null: self.old_null }
    }
}

impl Options {
    /// Whether the name of a class may go (`constructor.name` changes): names are being shortened anyway, and nothing asked to keep them.
    fn unnames_classes(&self) -> bool {
        self.identifiers && self.whitespace && self.syntax && self.keep_names != Some(true)
    }

    pub fn any(&self) -> bool {
        self.whitespace || self.identifiers || self.syntax
    }
}

/// Minifies `source`, an ES module. An error means the text could not be parsed, which would
/// be a bug in whatever produced it.
pub fn minify(source: &str, options: &Options) -> Result<String, String> {
    run(source, options, None, &[], None, false, None)
}

/// As `minify`, also saying which names declared inside functions the syntax rewrites left out (for `verify`).
fn minify_report(source: &str, options: &Options) -> Result<(String, crate::compress::Unused), String> {
    let mut unused = crate::compress::Unused::default();
    let out = run(source, options, None, &[], Some(&mut unused), false, None)?;
    Ok((out, unused))
}

/// Where a token of the result came from: bytes `out..out + out_len` of the result are the
/// token that stood at `inp..inp + in_len` of the input.
#[derive(Clone, Copy, Debug)]
pub struct Anchor {
    pub out: u32,
    pub out_len: u32,
    pub inp: u32,
    pub in_len: u32,
}

/// The anchors of a text that was made in pieces: a list for each piece, with how much its `out` places move by (a place can move back, so this
/// wraps). A big bundle has megabytes of them, which are not copied into one list.
#[derive(Default)]
pub struct Anchors {
    pub lists: Vec<(u32, Vec<Anchor>)>,
}

impl From<Vec<Anchor>> for Anchors {
    fn from(list: Vec<Anchor>) -> Anchors {
        Anchors { lists: vec![(0, list)] }
    }
}

impl Anchors {
    pub fn len(&self) -> usize {
        self.lists.iter().map(|(_, list)| list.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Every anchor, with its place in the whole text.
    pub fn iter(&self) -> impl Iterator<Item = Anchor> + '_ {
        self.lists.iter().flat_map(|(by, list)| list.iter().map(|a| a.moved(*by)))
    }

    /// The lists cut into ranges of `size` anchors (the last may have fewer), in order.
    pub fn ranges(&self, size: usize) -> Vec<Vec<(u32, &[Anchor])>> {
        let mut out: Vec<Vec<(u32, &[Anchor])>> = Vec::new();
        let mut room = 0;
        for (by, list) in &self.lists {
            let mut rest = list.as_slice();
            while !rest.is_empty() {
                if room == 0 {
                    out.push(Vec::new());
                    room = size.max(1);
                }
                let (now, later) = rest.split_at(room.min(rest.len()));
                out.last_mut().expect("a range").push((*by, now));
                room -= now.len();
                rest = later;
            }
        }
        out
    }
}

impl Anchor {
    pub fn moved(self, by: u32) -> Anchor {
        Anchor { out: self.out.wrapping_add(by), ..self }
    }
}

/// As `minify`, also saying where every token went (for source maps). With no option set the
/// text comes back unchanged.
pub fn minify_with_anchors(source: &str, options: &Options) -> Result<(String, Vec<Anchor>), String> {
    let mut anchors = Vec::new();
    let out = run(source, options, Some(&mut anchors), &[], None, false, None)?;
    Ok((out, anchors))
}

/// One run on a text, for what is written again. The top level is shared with other texts when `shared` is set: nothing declared there is dropped
/// or written in place.
pub(crate) fn run_text(source: &str, options: &Options, anchors: Option<&mut Vec<Anchor>>, shared: Option<&crate::compress::Outside>, more_follows: bool) -> Result<String, String> {
    // A barrier no token is at: the top level is then not private to this text (other pieces read it).
    run(source, options, anchors, if shared.is_some() { &[u32::MAX] } else { &[] }, None, more_follows, shared)
}

/// As `minify_chunk`, for a script on its own: what its top level declares is global, or in reach of a page's other scripts, so it stays and keeps its
/// name. It may also be a CommonJS module, which can `return` at its top.
pub fn minify_script(source: &str, options: &Options, anchors: Option<&mut Anchors>) -> Result<String, String> {
    let mut found = anchors.is_some().then(Vec::new);
    let out = if options.top_level { run(source, options, found.as_mut(), &[], None, false, None)? } else { run_text(source, options, found.as_mut(), Some(&crate::compress::Outside::default()), false)? };
    if let (Some(anchors), Some(found)) = (anchors, found) {
        *anchors = found.into();
    }
    Ok(out)
}

/// The places of a text made from the one `first` describes: `second` says where its tokens came from in that text, and `first` where
/// the tokens of that text came from. A token with no place of its own stands where the one before it does.
pub(crate) fn compose_anchors(first: &[Anchor], second: &mut Vec<Anchor>) {
    // How many of `first` are at or before the last place asked for. The places mostly come in order, so the next answer is a few steps on.
    let mut at = 0;
    second.retain_mut(|a| {
        if at > 0 && first[at - 1].out > a.inp {
            at = first.partition_point(|f| f.out <= a.inp);
        }
        let mut steps = 0;
        while first.get(at).is_some_and(|f| f.out <= a.inp) {
            at += 1;
            steps += 1;
            if steps == 32 {
                at += first[at..].partition_point(|f| f.out <= a.inp);
            }
        }
        let i = at;
        match i.checked_sub(1).map(|i| first[i]) {
            Some(f) => {
                a.inp = f.inp;
                a.in_len = f.in_len;
                true
            }
            None => false,
        }
    });
}

/// `barriers`: see `compress::plan`.
fn run(source: &str, options: &Options, anchors: Option<&mut Vec<Anchor>>, barriers: &[u32], unused_out: Option<&mut crate::compress::Unused>, more_follows: bool, shared: Option<&crate::compress::Outside>) -> Result<String, String> {
    run_noting(source, options, anchors, barriers, unused_out, more_follows, shared, None)
}

/// `run`, and `notes` of the tokens it writes.
#[allow(clippy::too_many_arguments)]
fn run_noting(source: &str, options: &Options, anchors: Option<&mut Vec<Anchor>>, barriers: &[u32], unused_out: Option<&mut crate::compress::Unused>, more_follows: bool, shared: Option<&crate::compress::Outside>, mut notes: Option<&mut leftover::Notes>) -> Result<String, String> {
    let timing = std::env::var_os("RATHKIT_TIMING").is_some();
    let mut clock = std::time::Instant::now();
    let mut lap = |what: &str| {
        if timing {
            eprintln!("  minify {what}: {:.1} ms{}", clock.elapsed().as_secs_f64() * 1000.0, crate::par::memory_note());
            clock = std::time::Instant::now();
        }
    };
    // A file that is not strict as a whole (a bundle with a sloppy CommonJS module in it) is read as a script when it is not a module.
    // Statements of a larger text may hold a `return` of the function they were taken from.
    let module = ParseOptions::new(true).as_sloppy(options.sloppy).with_recorded_tokens().with_line_ends();
    let mut parsed = match parser::parse(source, if shared.is_some() { module.as_fragment() } else { module }) {
        Ok(parsed) => parsed,
        Err(module_error) if !options.strict => parser::parse(source, ParseOptions::new(false).with_recorded_tokens().with_line_ends()).map_err(|_| format!("cannot minify: {module_error}"))?,
        Err(e) => return Err(format!("cannot minify: {e}")),
    };
    lap("parse");
    let gone = if options.syntax { drop_silent_else(source, &mut parsed) } else { Vec::new() };
    let tokens = &parsed.tokens;
    let mut renames = Renames::new(tokens.len());
    let mut asi = vec![false; tokens.len() + 1];
    for &i in &parsed.asi {
        asi[i] = true;
    }
    let mut facts = Facts::default();
    // Which tokens the syntax rewrites change does not depend on the names, so the two plans
    // are made side by side.
    let called: crate::compress::Handoff<Vec<(NodeId, NodeId)>> = crate::compress::Handoff::new();
    let collapsed: crate::compress::Handoff<Vec<(SymbolId, SymbolId)>> = crate::compress::Handoff::new();
    let nothing_known = crate::compress::Outside::default();
    let shared = shared.or((!barriers.is_empty()).then_some(&nothing_known));
    let syntax = || options.syntax.then(|| crate::compress::plan_handing_off(source, &parsed.ast, &parsed.semantic, tokens, barriers, options.legacy, shared, &gone, options.unnames_classes(), options.strict, options.identifiers, options.lacks(), Some(&called), Some(&collapsed)));
    let mut names = || {
        if options.any() {
            facts.collect(&parsed.ast, &parsed.semantic, source);
            lap("collect facts");
        }
        if options.identifiers {
            let prep = facts.prepare(&parsed.ast, &parsed.semantic, options);
            let avoid = facts.avoid(&parsed.ast, &prep);
            lap("prepare");
            // The plan finds them; what the names are called must not depend on when the plan is done.
            let called_in_place = if options.syntax { called.wait() } else { std::sync::Arc::new(Vec::new()) };
            let collapsed_calls = if options.syntax { collapsed.wait() } else { std::sync::Arc::new(Vec::new()) };
            facts.plan_renames(&parsed.ast, &parsed.semantic, tokens, source, &prep, &avoid, None, &called_in_place, &collapsed_calls, &[], &mut renames);
            lap("plan renames");
        }
    };
    // The names wait for what the syntax plan hands over, so it is the one to go first when no thread is free.
    let (plan, ()) = if options.syntax { crate::par::join(syntax, names) } else { (None, names()) };
    if let (Some(out), Some(plan)) = (unused_out, plan.as_ref()) {
        *out = plan.unused.clone();
        out.statements.extend(plan.dropped.iter().copied());
        out.collapsed.extend(plan.collapsed_calls.iter().copied());
        out.constants.extend(plan.constants.iter().copied());
    }
    plan_private_names(tokens, source, &parsed.semantic, options, &mut renames);
    lap("plans done");
    let out = emit(source, tokens, &renames, &asi, &facts, options, plan.as_ref(), anchors, more_follows, notes.as_deref_mut());
    if let Some(notes) = notes {
        notes.whole = leftover::seen_by_name(&parsed.semantic);
        notes.old_null = options.old_null;
    }
    lap("emit");
    Ok(out)
}

/// The text that replaces some tokens, by token index; the same text is stored once.
struct Renames {
    /// Where the last token was found: asking in source order is nearly free.
    hint: usize,
    slot: Vec<u32>,
    texts: Vec<String>,
    index: HashMap<String, u32>,
}

const NO_RENAME: u32 = u32::MAX;

impl Renames {
    fn new(tokens: usize) -> Renames {
        Renames { hint: 0, slot: vec![NO_RENAME; tokens], texts: Vec::new(), index: HashMap::default() }
    }

    fn intern(&mut self, text: &str) -> u32 {
        match self.index.get(text) {
            Some(&id) => id,
            None => {
                self.texts.push(text.to_string());
                self.index.insert(text.to_string(), self.texts.len() as u32 - 1);
                self.texts.len() as u32 - 1
            }
        }
    }

    fn set(&mut self, tokens: &[Token], start: u32, text: &str) {
        let id = self.intern(text);
        self.set_id(tokens, start, id);
    }

    fn set_id(&mut self, tokens: &[Token], start: u32, id: u32) {
        let mut at = self.hint;
        let near = tokens.get(at).is_some_and(|t| t.start <= start) && tokens.get(at + 8).is_none_or(|t| t.start >= start);
        if near {
            while tokens.get(at).is_some_and(|t| t.start < start) {
                at += 1;
            }
        } else {
            match tokens.binary_search_by_key(&start, |t| t.start) {
                Ok(i) => at = i,
                Err(_) => return,
            }
        }
        if tokens.get(at).is_none_or(|t| t.start != start) {
            return;
        }
        self.hint = at;
        self.slot[at] = id;
    }

    fn get(&self, token: usize) -> Option<&str> {
        match self.slot[token] {
            NO_RENAME => None,
            id => Some(&self.texts[id as usize]),
        }
    }
}

/// What naming starts from (see `Facts::prepare`).
struct Prep {
    /// The symbol that stands for each one: symbols that are one variable share it.
    canon: Vec<usize>,
    /// How often each (canonical) symbol is used.
    uses: Vec<u32>,
    /// Which (canonical) symbols keep their names.
    fixed: Vec<bool>,
    /// The names of the symbols that stay as they are, each once.
    kept: Vec<Atom>,
    /// Names given to an anonymous function by an assignment (`f = function () {}`) to a name that
    /// nothing in this text declares: in a bundle, the declaration is in another piece.
    inferred_outer: Vec<Atom>,
    /// See `Options::reserved`.
    reserved: &'static [String],
}

/// Names no new name may be.
struct Avoid<'a> {
    kept: HashSet<&'a str>,
    globals: HashSet<&'a str>,
}

// ---- facts about the tree -----------------------------------------------------------------

#[derive(Default)]
struct Facts {
    /// Every identifier node that denotes a symbol, with the scope it stands in.
    occurrences: Vec<(NodeId, SymbolId, ScopeId)>,
    /// Identifiers that no declaration provides, with the scope they stand in: globals, or
    /// (in a fragment of a bundle) names that another fragment declares.
    unresolved: Vec<(NodeId, ScopeId)>,
    /// Start of the key in `{ a }`, which a rename must turn into `{ a: b }`.
    shorthand: HashSet<u32>,
    /// `export { a as b }` specifiers without a source: where they start, and both names.
    export_specifiers: Vec<(u32, Atom, Atom)>,
    /// `import { a }` and `import { a as b }`: the specifier's start and its local binding.
    import_specifiers: Vec<(u32, NodeId, String)>,
    /// Names bound by `export const x`, `export function f` and the like.
    fixed_by_export: HashSet<NodeId>,
    /// Identifiers that give an anonymous function or class its `name`.
    names_inferred: Vec<NodeId>,
    /// Where `;` is an empty statement and must stay.
    empty_statements: HashSet<u32>,
    /// Where a statement of a list ends with its own `}` (a block, a function or class declaration, a loop over a block): nothing is
    /// needed after it to end it.
    braced_ends: HashSet<u32>,
    /// Every labeled statement, with how many labeled statements it stands in (the label's new name comes from that).
    labels: Vec<(NodeId, usize)>,
    /// Every `break` and `continue` that names a label, with the labeled statement it leaves or continues.
    jumps: Vec<(NodeId, NodeId)>,
}

impl Facts {
    fn collect(&mut self, ast: &Ast, sem: &Semantic, _source: &str) {
        // Scopes by the node that opens them, outermost first.
        let mut owned: HashMap<NodeId, Vec<ScopeId>> = HashMap::default();
        for (id, scope) in sem.scopes() {
            if let Some(node) = scope.node {
                owned.entry(node).or_default().push(id);
            }
        }
        let depth = |mut s: ScopeId| {
            let mut d = 0;
            while let Some(p) = sem.scope(s).parent {
                d += 1;
                s = p;
            }
            d
        };
        for list in owned.values_mut() {
            list.sort_by_key(|&s| depth(s));
        }
        enum Step {
            Enter(NodeId),
            Leave(usize),
            LeaveLabel,
        }
        let mut open_labels: Vec<NodeId> = Vec::new();
        let mut stack = vec![Step::Enter(ast.root)];
        let mut scopes: Vec<ScopeId> = vec![sem.root_scope()];
        let mut children: Vec<NodeId> = Vec::new();
        while let Some(step) = stack.pop() {
            let node = match step {
                Step::Leave(count) => {
                    scopes.truncate(scopes.len() - count);
                    continue;
                }
                Step::LeaveLabel => {
                    open_labels.pop();
                    continue;
                }
                Step::Enter(node) => node,
            };
            let mut pushed = 0;
            if let Some(list) = owned.get(&node) {
                for &s in list {
                    // The root scope is already there.
                    if scopes.last() != Some(&s) {
                        scopes.push(s);
                        pushed += 1;
                    }
                }
            }
            stack.push(Step::Leave(pushed));
            let here = *scopes.last().expect("the root scope");
            let n = &ast[node];
            match n.kind {
                NodeKind::Labeled { .. } => {
                    self.labels.push((node, open_labels.len()));
                    open_labels.push(node);
                    stack.push(Step::LeaveLabel);
                }
                NodeKind::Break(Some(label)) | NodeKind::Continue(Some(label)) => {
                    let target = open_labels.iter().rev().find(|&&l| matches!(ast[l].kind, NodeKind::Labeled { label: name, .. } if name == label));
                    if let Some(&target) = target {
                        self.jumps.push((node, target));
                    }
                }
                NodeKind::Ident(_) | NodeKind::BindingIdent(_) => match sem.symbol_of(node) {
                    Some(sym) => self.occurrences.push((node, sym, here)),
                    None if matches!(n.kind, NodeKind::Ident(_)) => self.unresolved.push((node, here)),
                    None => {}
                },
                NodeKind::Property { key, .. } | NodeKind::PatternProp { key, .. } if n.has(flags::SHORTHAND) => {
                    self.shorthand.insert(ast[key].span.start);
                }
                NodeKind::VarDeclarator { target, init: Some(init) } | NodeKind::AssignPattern { target, default: init } if names_a_value(ast, init) => {
                    if matches!(ast[target].kind, NodeKind::BindingIdent(_)) {
                        self.names_inferred.push(target);
                    }
                }
                NodeKind::Assign { target, value, .. } if names_a_value(ast, value) => {
                    if matches!(ast[target].kind, NodeKind::Ident(_)) {
                        self.names_inferred.push(target);
                    }
                }
                NodeKind::Empty => {
                    self.empty_statements.insert(n.span.start);
                }
                NodeKind::Program(list) | NodeKind::Block(list) | NodeKind::StaticBlock(list) | NodeKind::Case { body: list, .. } => {
                    for &s in ast.list(list) {
                        if ends_with_brace(ast, s) {
                            self.braced_ends.insert(ast[s].span.end - 1);
                        }
                    }
                }
                NodeKind::ExportNamed(export) => {
                    let data = ast.export(export);
                    if let Some(decl) = data.decl {
                        let mut names = Vec::new();
                        match ast[decl].kind {
                            NodeKind::VarDecl { decls, .. } => {
                                for &d in ast.list(decls) {
                                    if let NodeKind::VarDeclarator { target, .. } = ast[d].kind {
                                        crate::semantic::binding_idents(ast, target, &mut names);
                                    }
                                }
                            }
                            NodeKind::Function { name: Some(id), .. } | NodeKind::Class { name: Some(id), .. } => names.push(id),
                            _ => {}
                        }
                        self.fixed_by_export.extend(names);
                    } else if data.source.is_none() {
                        for &spec in ast.list(data.specifiers) {
                            if let NodeKind::ExportSpecifier { local, exported } = ast[spec].kind {
                                self.export_specifiers.push((ast[spec].span.start, local, exported));
                            }
                        }
                    }
                }
                NodeKind::ImportSpecifier { imported, local } => {
                    self.import_specifiers.push((n.span.start, local, ast.atom(imported).to_string()));
                }
                _ => {}
            }
            children.clear();
            ast.for_each_child(node, |c| children.push(c));
            for &c in children.iter().rev() {
                stack.push(Step::Enter(c));
            }
        }
    }

    /// What naming starts from: which symbols are one variable, how often each is used, and
    /// which keep their names.
    fn prepare(&self, ast: &Ast, sem: &Semantic, options: &Options) -> Prep {
        let symbol_count = sem.symbols().count();
        // Symbols that share one name with another: the class name inside its own class
        // declaration, a body `var` that repeats a parameter, a catch parameter and a `var`
        // of the same name. Each group is named once.
        let mut canon: Vec<usize> = (0..symbol_count).collect();
        for (id, sym) in sem.symbols() {
            match sym.kind {
                SymbolKind::ClassInner => {
                    if let Some(outer) = sym.decl.and_then(|d| sem.symbol_of(d)) {
                        if outer != id {
                            canon[id.index()] = outer.index();
                        }
                    }
                }
                SymbolKind::CatchParam | SymbolKind::CatchPatternParam => {
                    let mut scope = sem.scope(sym.scope).parent;
                    while let Some(s) = scope {
                        if sem.scope(s).kind.is_var_scope() {
                            break;
                        }
                        scope = sem.scope(s).parent;
                    }
                    if let Some(found) = scope.and_then(|s| sem.lookup_local(s, sym.name)) {
                        if matches!(sem.symbol(found).kind, SymbolKind::Var | SymbolKind::Function | SymbolKind::LexicalFunction) {
                            canon[id.index()] = found.index();
                        }
                    }
                }
                _ => {
                    let scope = sem.scope(sym.scope);
                    if scope.kind == ScopeKind::Body {
                        if let Some(parent) = scope.parent {
                            if sem.scope(parent).kind == ScopeKind::Function {
                                if let Some(param) = sem.lookup_local(parent, sym.name) {
                                    if param != id {
                                        canon[id.index()] = param.index();
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // Several symbols of one scope can be a single variable: a function declared twice,
        // or a `var` and a function of the same name. They get one name.
        for (_, scope) in sem.scopes() {
            let mut first: HashMap<Atom, usize> = HashMap::default();
            for &sym in scope.symbols() {
                let name = sem.symbol(sym).name;
                let leader = *first.entry(name).or_insert(sym.index());
                if leader != sym.index() && canon[sym.index()] == sym.index() {
                    canon[sym.index()] = leader;
                }
            }
        }
        // A function in a block is also a `var` of the enclosing function, in sloppy code.
        for (id, sym) in sem.symbols() {
            if let Some(alias) = sym.alias {
                canon[id.index()] = alias.index();
            }
        }
        for i in 0..symbol_count {
            let mut c = canon[i];
            while canon[c] != c {
                c = canon[c];
            }
            canon[i] = c;
        }
        // How often each name is used.
        let mut uses = vec![0u32; symbol_count];
        for &(_, sym, _) in &self.occurrences {
            uses[canon[sym.index()]] += 1;
        }
        for (_, local, _) in &self.export_specifiers {
            if let Some(sym) = sem.lookup_local(sem.root_scope(), *local) {
                uses[canon[sym.index()]] += 1;
            }
        }
        // Which symbols keep their names.
        let mut fixed = vec![false; symbol_count];
        let is_kept = |name: &str| options.reserved.iter().any(|one| one == name);
        let root = sem.root_scope();
        let inferred: HashSet<SymbolId> = self.names_inferred.iter().filter_map(|&n| sem.symbol_of(n)).collect();
        for (id, sym) in sem.symbols() {
            let scope = sem.scope(sym.scope);
            let keep = sym.kind == SymbolKind::Arguments
                || sym.decl.is_none()
                || scope.flags & scope_flags::HAS_EVAL != 0
                || is_kept(ast.atom(sym.name))
                || (options.keep_top_level && sym.scope == root)
                || sym.decl.is_some_and(|d| self.fixed_by_export.contains(&d))
                || (options.keep_names == Some(true)
                    && (matches!(
                        sym.kind,
                        SymbolKind::Function | SymbolKind::LexicalFunction | SymbolKind::BlockFunction | SymbolKind::Class | SymbolKind::FunctionName | SymbolKind::ClassInner
                    ) || inferred.contains(&id)));
            if keep {
                fixed[canon[id.index()]] = true;
            }
        }
        // A tied group that has a fixed member is fixed.
        for (id, _) in sem.symbols() {
            if fixed[id.index()] {
                fixed[canon[id.index()]] = true;
            }
        }
        let mut kept: Vec<Atom> = Vec::new();
        let mut seen: HashSet<Atom> = HashSet::default();
        for (id, sym) in sem.symbols() {
            if fixed[canon[id.index()]] && seen.insert(sym.name) {
                kept.push(sym.name);
            }
        }
        let mut inferred_outer = Vec::new();
        if options.keep_names == Some(true) {
            for &n in &self.names_inferred {
                if let (None, NodeKind::Ident(a)) = (sem.symbol_of(n), ast[n].kind) {
                    inferred_outer.push(a);
                }
            }
        }
        Prep { canon, uses, fixed, kept, inferred_outer, reserved: options.reserved }
    }

    /// The names a candidate may not be: those that stay as they are, and globals.
    fn avoid<'a>(&self, ast: &'a Ast, prep: &Prep) -> Avoid<'a> {
        let kept = prep.kept.iter().map(|&a| ast.atom(a)).chain(prep.reserved.iter().map(String::as_str)).collect();
        let mut atoms: HashSet<Atom> = HashSet::default();
        for &(node, _) in &self.unresolved {
            if let NodeKind::Ident(a) = ast[node].kind {
                atoms.insert(a);
            }
        }
        Avoid { kept, globals: atoms.into_iter().map(|a| ast.atom(a)).collect() }
    }

    /// Decides the new name of every renamable symbol and records, by token start, what
    /// each identifier token becomes. In a fragment of a bundle, `roots` holds the new names
    /// of the names that stand at the top level of the whole bundle.
    #[allow(clippy::too_many_arguments)]
    fn plan_renames(&self, ast: &Ast, sem: &Semantic, tokens: &[Token], source: &str, prep: &Prep, avoid: &Avoid, roots: Option<&HashMap<&str, String>>, called: &[(NodeId, NodeId)], collapsed: &[(SymbolId, SymbolId)], collapsed_outer: &[(SymbolId, Atom)], renames: &mut Renames) {
        let timing = std::env::var_os("RATHKIT_TIMING").is_some() && roots.is_none();
        let mut clock = std::time::Instant::now();
        let mut lap = |what: &str| {
            if timing {
                eprintln!("    {what}: {:.1} ms", clock.elapsed().as_secs_f64() * 1000.0);
                clock = std::time::Instant::now();
            }
        };
        let symbol_count = sem.symbols().count();
        let symbol_ids: Vec<SymbolId> = sem.symbols().map(|(id, _)| id).collect();

        let scope_count = sem.scopes().count();
        // Scopes from the outside in.
        let mut child_scopes: Vec<Vec<ScopeId>> = vec![Vec::new(); scope_count];
        let mut scope_roots = Vec::new();
        for (id, scope) in sem.scopes() {
            match scope.parent {
                Some(p) => child_scopes[p.index()].push(id),
                None => scope_roots.push(id),
            }
        }
        // A function whose parameters take the names of their arguments comes after the scope it is called in, which gives those names.
        if !collapsed.is_empty() {
            let mut after: HashMap<ScopeId, ScopeId> = HashMap::default();
            for &(param, arg) in collapsed {
                let (own, from) = (sem.symbol(param).scope, sem.symbol(arg).scope);
                let deeper = |a: ScopeId, b: ScopeId| std::iter::successors(Some(a), |&s| sem.scope(s).parent).any(|s| s == b);
                if !deeper(own, from) && after.get(&own).is_none_or(|&other| deeper(from, other)) {
                    after.insert(own, from);
                }
            }
            for (own, from) in after {
                if let Some(parent) = sem.scope(own).parent {
                    child_scopes[parent.index()].retain(|&s| s != own);
                }
                child_scopes[from.index()].push(own);
            }
        }
        let mut order = Vec::with_capacity(scope_count);
        let mut queue = std::collections::VecDeque::from(scope_roots);
        while let Some(s) = queue.pop_front() {
            order.push(s);
            queue.extend(child_scopes[s.index()].iter().copied());
        }

        // Names that other fragments declare at the top level and this one reads or writes:
        // they take part in the choice of names like any outer binding.
        let mut outer_index: HashMap<Atom, Option<usize>> = HashMap::default();
        let mut outer_names: Vec<String> = Vec::new();
        let mut outer_uses: Vec<(NodeId, usize)> = Vec::new();
        let mut captures: Vec<Vec<u32>> = vec![Vec::new(); scope_count];
        if let Some(roots) = roots {
            for &(node, here) in &self.unresolved {
                let NodeKind::Ident(atom) = ast[node].kind else { continue };
                let slot = *outer_index.entry(atom).or_insert_with(|| {
                    roots.get(ast.atom(atom)).map(|new| {
                        outer_names.push(new.clone());
                        outer_names.len() - 1
                    })
                });
                if let Some(k) = slot {
                    captures[here.index()].push((symbol_count + k) as u32);
                    outer_uses.push((node, k));
                }
            }
        }
        // A parameter of a call written as its value is named as the argument is. The place of a name of another fragment comes after those of the
        // symbols.
        let aliased: Option<(Vec<usize>, Vec<u32>)> = (!collapsed.is_empty() || !collapsed_outer.is_empty()).then(|| {
            let (mut canon, mut uses) = (prep.canon.clone(), prep.uses.clone());
            for &(param, arg) in collapsed {
                canon[param.index()] = arg.index();
            }
            for &(param, atom) in collapsed_outer {
                let slot = outer_index.entry(atom).or_insert(None);
                let k = *slot.get_or_insert_with(|| {
                    // It is written as it is.
                    outer_names.push(ast.atom(atom).to_string());
                    outer_names.len() - 1
                });
                canon[param.index()] = symbol_count + k;
            }
            for i in 0..canon.len() {
                let mut c = canon[i];
                while c < symbol_count && canon[c] != c {
                    c = canon[c];
                }
                canon[i] = c;
            }
            for &(param, _) in collapsed {
                if let Some(of) = uses.get_mut(canon[param.index()]) {
                    *of += prep.uses[param.index()];
                }
            }
            (canon, uses)
        });
        let (canon, uses, fixed) = match &aliased {
            Some((canon, uses)) => (canon, uses, &prep.fixed),
            None => (&prep.canon, &prep.uses, &prep.fixed),
        };
        // Which outer symbols each scope reaches.
        let home_of = |c: usize| (c < symbol_count).then(|| sem.symbol(symbol_ids[c]).scope);
        for &(_, sym, here) in &self.occurrences {
            let c = canon[sym.index()];
            if home_of(c) != Some(here) {
                captures[here.index()].push(c as u32);
            }
        }
        // A function written where it is called (see `functions_called_in_place`) reaches what it uses from there: the scopes in between may not
        // give those names to something else.
        if !called.is_empty() {
            let stands: HashMap<NodeId, NodeId> = called.iter().map(|&(decl, usage)| (usage, decl)).collect();
            let mut scope_of_call: HashMap<NodeId, ScopeId> = HashMap::default();
            for &(node, _, here) in &self.occurrences {
                if stands.contains_key(&node) {
                    scope_of_call.insert(node, here);
                }
            }
            // The functions by where they start, with the one that holds each (they nest or stand apart), where each is called and the scope there.
            let mut spans: Vec<(u32, u32, ScopeId, u32)> = called.iter().filter_map(|&(decl, usage)| scope_of_call.get(&usage).map(|&here| (ast[decl].span.start, ast[decl].span.end, here, ast[usage].span.start))).collect();
            spans.sort_unstable_by_key(|&(start, end, _, _)| (start, std::cmp::Reverse(end)));
            let mut outer: Vec<Option<usize>> = Vec::with_capacity(spans.len());
            let mut open: Vec<usize> = Vec::new();
            for (i, &(start, _, _, _)) in spans.iter().enumerate() {
                while open.last().is_some_and(|&o| spans[o].1 <= start) {
                    open.pop();
                }
                outer.push(open.last().copied());
                open.push(i);
            }
            // What something at `at` is written inside, going outward: the innermost function that holds it, then the one that holds where that is
            // called, and so on. `visit` says whether to go on.
            let holder = |at: u32| {
                let mut cur = spans.partition_point(|&(start, _, _, _)| start <= at).checked_sub(1);
                while let Some(k) = cur.filter(|&k| at >= spans[k].1) {
                    cur = outer[k];
                }
                cur
            };
            let caller: Vec<Option<usize>> = spans.iter().map(|&(_, _, _, usage)| holder(usage)).collect();
            let holding = |at: u32, visit: &mut dyn FnMut(usize) -> bool| {
                let mut cur = holder(at);
                for _ in 0..=spans.len() {
                    let Some(k) = cur else { return };
                    if !visit(k) {
                        return;
                    }
                    cur = caller[k];
                }
            };
            // Where neither the scope of a call nor one around it declares anything, what is reached from there keeps no name from being given: not
            // noted for a name of the top level or of another fragment. In a long row of functions that call the next, each reaches the names of all.
            let root = sem.root_scope();
            let declares = |s: ScopeId| std::iter::successors(Some(s), |&s| sem.scope(s).parent).any(|s| s != root && !sem.scope(s).symbols().is_empty());
            let matters: Vec<bool> = spans.iter().map(|&(_, _, here, _)| declares(here)).collect();
            let mut extra: Vec<(ScopeId, usize)> = Vec::new();
            let takes_name: crate::fxhash::FastSet<SymbolId> = collapsed.iter().map(|&(param, _)| param).chain(collapsed_outer.iter().map(|&(param, _)| param)).collect();
            for &(node, sym, _) in &self.occurrences {
                let at = ast[node].span.start;
                let c = canon[sym.index()];
                // A parameter that takes the name of its argument is declared where that is.
                let home = if takes_name.contains(&sym) { symbol_ids.get(c).copied() } else { Some(sym) }.and_then(|s| sem.symbol(s).decl).map(|d| ast[d].span.start);
                holding(at, &mut |k| {
                    // Declared inside the function: not what it takes from outside, and not what the function it is written in takes either.
                    if home.is_some_and(|h| h >= spans[k].0 && h < spans[k].1) {
                        return false;
                    }
                    if matters[k] || home_of(c).is_some_and(|scope| scope != root) {
                        extra.push((spans[k].2, c));
                    }
                    true
                });
            }
            for (here, c) in extra {
                captures[here.index()].push(c as u32);
            }
            if roots.is_some() {
                for &(node, _) in &self.unresolved {
                    let NodeKind::Ident(atom) = ast[node].kind else { continue };
                    let Some(&Some(k)) = outer_index.get(&atom) else { continue };
                    holding(ast[node].span.start, &mut |m| {
                        if matters[m] {
                            captures[spans[m].2.index()].push((symbol_count + k) as u32);
                        }
                        true
                    });
                }
            }
        }
        // A scope reaches what its own code and its inner scopes reach from outside it.
        // Inner scopes come after outer ones in `order`, so going backwards meets them first.
        for &s in order.iter().rev() {
            let list = &mut captures[s.index()];
            list.retain(|&c| home_of(c as usize) != Some(s));
            list.sort_unstable();
            list.dedup();
            if let Some(parent) = sem.scope(s).parent {
                let reached = std::mem::take(&mut captures[s.index()]);
                captures[parent.index()].extend_from_slice(&reached);
                captures[s.index()] = reached;
            }
        }
        lap("uses and captures");

        let root = sem.root_scope();
        let (kept_names, global_names) = (&avoid.kept, &avoid.globals);
        // The name of each symbol as its place in the row of names (`name_at`). A name that is not in the row keeps nothing from having its own: such a
        // one is only noted as `OTHER`, and is written as `others` has it.
        let mut names: Vec<u32> = vec![UNNAMED; symbol_count + outer_names.len()];
        let mut others: HashMap<usize, String> = HashMap::default();
        let mut give = |c: usize, name: &str, names: &mut [u32]| {
            names[c] = place_of(name).unwrap_or_else(|| {
                others.insert(c, name.to_string());
                OTHER
            });
        };
        for (i, name) in outer_names.iter().enumerate() {
            give(symbol_count + i, name, &mut names);
        }
        for (id, sym) in sem.symbols() {
            if canon[id.index()] != id.index() {
                continue;
            }
            // The top level of a fragment is named for the whole bundle.
            let given = roots.filter(|_| sym.scope == root).and_then(|r| r.get(ast.atom(sym.name)));
            if let Some(name) = given {
                give(id.index(), name, &mut names);
            } else if fixed[id.index()] {
                give(id.index(), ast.atom(sym.name), &mut names);
            }
        }
        // Which names of the row no scope may give: found once for each name.
        let mut closed: Vec<bool> = Vec::new();
        let is_closed = |name: &str| is_reserved(name) || kept_names.contains(name) || global_names.contains(name);
        // The names this scope may not give, and the symbols it has met: marked with the number of the scope.
        let mut blocked = Marked::default();
        let mut met: Vec<u32> = vec![0; symbol_count];
        for (turn, scope_id) in order.into_iter().enumerate() {
            let turn = turn as u32 + 1;
            let scope = sem.scope(scope_id);
            let mut todo: Vec<usize> = Vec::new();
            blocked.clear(turn);
            for &sym in scope.symbols() {
                let c = canon[sym.index()];
                if c != sym.index() || std::mem::replace(&mut met[c], turn) == turn {
                    continue;
                }
                match names[c] {
                    UNNAMED => todo.push(c),
                    name => blocked.insert(name),
                }
            }
            if todo.is_empty() {
                continue;
            }
            for &c in &captures[scope_id.index()] {
                blocked.insert(names[c as usize]);
            }
            // A function body kept apart from its parameters may not declare a name the
            // parameters declare, whether or not the body mentions the parameter.
            if scope.kind == ScopeKind::Body {
                if let Some(parent) = scope.parent {
                    for &sym in sem.scope(parent).symbols() {
                        blocked.insert(names[canon[sym.index()]]);
                    }
                }
            }
            // Where every name gets one letter, the order only decides which letter, and the
            // order they were declared in compresses best: neighbors in the text get neighbors in
            // the alphabet. Otherwise the most used names get the one-letter names, and the rest
            // go in declaration order too.
            if todo.len() > FIRST.len() {
                let position: HashMap<usize, usize> = todo.iter().enumerate().map(|(i, &c)| (c, i)).collect();
                todo.sort_by_key(|&c| std::cmp::Reverse(uses[c]));
                todo[FIRST.len()..].sort_by_key(|c| position[c]);
            }
            // The names of a module's top level are read from inside every function, and a function may not give a name to a local that it also
            // reads from outside. The commonest letters belong to the locals, which are far more, so the top level starts after them.
            let mut index = if scope_id == root && roots.is_none() { TOP_LEVEL_SKIP } else { 0 };
            let mut assigned: Vec<(usize, u32)> = Vec::with_capacity(todo.len());
            let declared: HashMap<usize, usize> = if todo.len() > FIRST.len() { scope.symbols().iter().map(|s| canon[s.index()]).enumerate().map(|(i, c)| (c, i)).fold(HashMap::default(), |mut m, (i, c)| { m.entry(c).or_insert(i); m }) } else { HashMap::default() };
            for c in todo {
                let name = loop {
                    // The names of the top level begin further on in the row.
                    while closed.len() <= index {
                        closed.push(is_closed(&name_at(closed.len())));
                    }
                    index += 1;
                    if !closed[index - 1] && !blocked.contains(index as u32 - 1) {
                        break index as u32 - 1;
                    }
                };
                assigned.push((c, name));
            }
            // Among the names of one length, the declarations get them in the order they stand in: what is near in the text gets names that are near
            // in the alphabet, which compresses better, and no name gets longer.
            if !declared.is_empty() {
                let mut start = 0;
                while start < assigned.len() {
                    let length = length_at(assigned[start].1);
                    let end = start + assigned[start..].iter().take_while(|(_, n)| length_at(*n) == length).count();
                    let mut run: Vec<usize> = assigned[start..end].iter().map(|&(c, _)| c).collect();
                    run.sort_by_key(|c| declared.get(c).copied().unwrap_or(usize::MAX));
                    for (slot, c) in assigned[start..end].iter_mut().zip(run) {
                        slot.0 = c;
                    }
                    start = end;
                }
            }
            for (c, name) in assigned {
                names[c] = name;
            }
        }

        lap("naming scopes");
        // The row as far as names were given from it; a name further on was there before (`others` has none of the row).
        let row: Vec<String> = (0..closed.len()).map(name_at).collect();
        for (c, &name) in names.iter().enumerate() {
            if name < OTHER && name as usize >= row.len() {
                others.insert(c, name_at(name as usize));
            }
        }
        let name_of = |sym: SymbolId| -> &str {
            let c = canon[sym.index()];
            match names[c] {
                UNNAMED => ast.atom(sem.symbol(sym).name),
                name => row.get(name as usize).unwrap_or_else(|| &others[&c]),
            }
        };
        // The text of each name is stored once and the tokens point to it.
        let mut text_ids = vec![NO_RENAME; names.len()];
        for &(node, sym, _) in &self.occurrences {
            let old = match ast[node].kind {
                NodeKind::Ident(a) | NodeKind::BindingIdent(a) => ast.atom(a),
                _ => continue,
            };
            let c = canon[sym.index()];
            let new = name_of(sym);
            if new == old {
                continue;
            }
            let start = ast[node].span.start;
            if self.shorthand.contains(&start) {
                renames.set(tokens, start, &format!("{}:{new}", shorthand_key(old)));
                continue;
            }
            if text_ids[c] == NO_RENAME {
                text_ids[c] = renames.intern(new);
            }
            renames.set_id(tokens, start, text_ids[c]);
        }
        let mut outer_text_ids = vec![NO_RENAME; outer_names.len()];
        for &(node, k) in &outer_uses {
            let NodeKind::Ident(a) = ast[node].kind else { continue };
            let (old, new) = (ast.atom(a), outer_names[k].as_str());
            if new == old {
                continue;
            }
            let start = ast[node].span.start;
            if self.shorthand.contains(&start) {
                renames.set(tokens, start, &format!("{}:{new}", shorthand_key(old)));
                continue;
            }
            if outer_text_ids[k] == NO_RENAME {
                outer_text_ids[k] = renames.intern(new);
            }
            renames.set_id(tokens, start, outer_text_ids[k]);
        }
        // Labels are a namespace of their own: the outermost is `e`, the one inside it `t`, and so on, and a jump takes its target's name.
        let label_name = |depth: usize| FIRST.get(depth).filter(|_| depth < 16).map(|&b| (b as char).to_string());
        let word_at = |at: usize| (tokens.get(at).filter(|t| t.kind == Kind::Ident).map(|t| &source[t.start as usize..t.end as usize]), tokens.get(at).map_or(0, |t| t.start));
        let mut depth_of: HashMap<NodeId, usize> = HashMap::default();
        for &(node, depth) in &self.labels {
            let NodeKind::Labeled { label, .. } = ast[node].kind else { continue };
            let Some(new) = label_name(depth) else { continue };
            depth_of.insert(node, depth);
            let at = tokens.partition_point(|t| t.start < ast[node].span.start);
            if let (Some(word), start) = word_at(at) {
                if word == ast.atom(label) {
                    renames.set(tokens, start, &new);
                }
            }
        }
        for &(node, target) in &self.jumps {
            let Some(&depth) = depth_of.get(&target) else { continue };
            let (Some(new), NodeKind::Break(Some(label)) | NodeKind::Continue(Some(label))) = (label_name(depth), ast[node].kind) else { continue };
            // The label is the token after `break` or `continue`.
            let at = tokens.partition_point(|t| t.start < ast[node].span.start) + 1;
            if let (Some(word), start) = word_at(at) {
                if word == ast.atom(label) {
                    renames.set(tokens, start, &new);
                }
            }
        }
        lap("apply occurrences");
        for (start, local, imported) in &self.import_specifiers {
            let start = *start;
            let Some(sym) = sem.symbol_of(*local) else { continue };
            let new = name_of(sym);
            // `import { a }` has no `as`: the local name and the imported one are one token.
            if ast[*local].span.start == start && new != imported {
                renames.set(tokens, start, &format!("{imported} as {new}"));
            }
        }
        for (start, local, exported) in &self.export_specifiers {
            let (local_text, exported) = (ast.atom(*local), ast.atom(*exported));
            let new: &str = match sem.lookup_local(root, *local) {
                Some(sym) => name_of(sym),
                None => match roots.and_then(|r| r.get(local_text)) {
                    Some(new) => new.as_str(),
                    None => continue,
                },
            };
            if new == local_text {
                continue;
            }
            // `export { a }` becomes `export { b as a }`; `export { a as c }` only changes `a`.
            let at = tokens.binary_search_by_key(start, |t| t.start).ok();
            let has_as = at.is_some_and(|i| {
                tokens.get(i + 1).is_some_and(|t| &source[t.start as usize..t.end as usize] == "as")
                    && tokens.get(i + 2).is_some_and(|t| !matches!(t.kind, Kind::Punct(Punct::Comma | Punct::RBrace)))
            });
            renames.set(tokens, *start, &if has_as { new.to_string() } else { format!("{new} as {exported}") });
        }
    }
}

/// An anonymous function, arrow or class, which takes its `name` from the binding it is assigned to.
/// The key of a shorthand property that is written out. `{__proto__:x}` would set the prototype, where `{__proto__}` makes a
/// property: the computed key makes one too.
pub(crate) fn shorthand_key(name: &str) -> &str {
    if name == "__proto__" { "[\"__proto__\"]" } else { name }
}

fn names_a_value(ast: &Ast, node: NodeId) -> bool {
    matches!(ast[node].kind, NodeKind::Function { name: None, .. } | NodeKind::Class { name: None, .. })
}

/// How many of the shortest names the top level of a bundle leaves to the locals of the functions in it.
pub(crate) const TOP_LEVEL_SKIP: usize = 3;
/// The same for the top level of a function body that holds a module (a wrapper of the bundle's modules): its names are read from the functions of one module,
/// which are many, and the next module's wrapper starts again from the shortest names.
pub(crate) const BODY_SKIP: usize = 14;
/// The letters of names, about in the order in which they are common in minified code, so that names and the text around them share their codes.
const FIRST: &[u8] = b"etnriaoslcufdphmgvybwxkjqzETNRIAOSLCUFDPHMGVYBWXKJQZ_$";
const REST: &[u8] = b"etnriaoslcufdphmgvybwxkjqzETNRIAOSLCUFDPHMGVYBWXKJQZ_$0123456789";

/// Names `#field` and `#method()` of classes: the same name everywhere in the text is written the same short way (most used first), which
/// keeps what each use refers to, as every private name is looked up in the class that declares it. Left alone where the name can be seen
/// (a direct `eval` can use it, and `keep_names` keeps what a function is called).
fn plan_private_names(tokens: &[Token], source: &str, sem: &Semantic, options: &Options, renames: &mut Renames) {
    if !options.identifiers || options.keep_names == Some(true) || sem.scope(sem.root_scope()).flags & scope_flags::HAS_EVAL != 0 {
        return;
    }
    let mut counts: HashMap<&str, (usize, usize)> = HashMap::default();
    let mut order: Vec<&str> = Vec::new();
    for tok in tokens.iter().filter(|t| t.kind == Kind::PrivateName) {
        let text = &source[tok.start as usize..tok.end as usize];
        let entry = counts.entry(text).or_insert_with(|| {
            order.push(text);
            (0, order.len())
        });
        entry.0 += 1;
    }
    if order.is_empty() {
        return;
    }
    order.sort_by_key(|n| (std::cmp::Reverse(counts[n].0), counts[n].1));
    let names: HashMap<&str, String> = order.iter().enumerate().map(|(i, &n)| (n, format!("#{}", name_at(i)))).collect();
    for tok in tokens.iter().filter(|t| t.kind == Kind::PrivateName) {
        let text = &source[tok.start as usize..tok.end as usize];
        renames.set(tokens, tok.start, &names[text]);
    }
}

/// The place of `name` in the row of names, when it is one of the first few million: `name_at(place_of(name))` is `name`.
fn place_of(name: &str) -> Option<u32> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 4 {
        return None;
    }
    let mut index = FIRST.iter().position(|&b| b == bytes[0])?;
    let mut scale = FIRST.len();
    let mut before = 0;
    // The letter after the first is the one that changes slowest.
    for &byte in bytes[1..].iter().rev() {
        before += scale;
        index += REST.iter().position(|&b| b == byte)? * scale;
        scale *= REST.len();
    }
    Some((before + index) as u32)
}

/// How long the name at `place` of the row is.
fn length_at(place: u32) -> usize {
    let (mut place, mut count, mut length) = (place as usize, FIRST.len(), 1);
    while place >= count {
        place -= count;
        count *= REST.len();
        length += 1;
    }
    length
}

/// A symbol without a new name, and one whose name is not in the row (see `place_of`).
const UNNAMED: u32 = u32::MAX;
const OTHER: u32 = u32::MAX - 1;

/// The names a scope may not give, by their place in the row. It is emptied for each scope without touching what it holds.
#[derive(Default)]
struct Marked {
    turn: u32,
    near: Vec<u32>,
    /// The names of a place that is not worth a slot.
    far: HashSet<u32>,
}

impl Marked {
    const NEAR: usize = 1 << 13;

    fn clear(&mut self, turn: u32) {
        self.near.resize(Self::NEAR, 0);
        self.turn = turn;
        if !self.far.is_empty() {
            self.far.clear();
        }
    }

    fn insert(&mut self, name: u32) {
        match self.near.get_mut(name as usize) {
            Some(slot) => *slot = self.turn,
            None if name < OTHER => {
                self.far.insert(name);
            }
            None => {}
        }
    }

    fn contains(&self, name: u32) -> bool {
        self.near.get(name as usize).map_or_else(|| self.far.contains(&name), |&slot| slot == self.turn)
    }
}

/// The `index`th name: all one-letter names, then two letters, and so on.
fn name_at(mut index: usize) -> String {
    let mut out = String::with_capacity(8);
    if index < FIRST.len() {
        out.push(FIRST[index] as char);
        return out;
    }
    index -= FIRST.len();
    let mut width = 2;
    let mut count = FIRST.len() * REST.len();
    while index >= count {
        index -= count;
        width += 1;
        count *= REST.len();
    }
    // `index` counts within names of this width. The first letter changes fastest, so
    // neighbors share their ending, which compresses better than sharing their start.
    out.push(FIRST[index % FIRST.len()] as char);
    index /= FIRST.len();
    // The last digit comes first in the name.
    let mut unit = count / FIRST.len();
    for _ in 1..width {
        unit /= REST.len();
        out.push(REST[index / unit % REST.len()] as char);
    }
    out
}

fn is_reserved(name: &str) -> bool {
    matches!(
        name,
        "do" | "if" | "in" | "of" | "as" | "is"
            | "for" | "let" | "new" | "try" | "var" | "NaN"
            | "case" | "else" | "enum" | "eval" | "this" | "true" | "void" | "with" | "null" | "from" | "async" | "await" | "yield" | "break" | "catch"
            | "class" | "const" | "false" | "super" | "throw" | "while" | "delete" | "export" | "import" | "public" | "return" | "static" | "switch" | "typeof"
            | "default" | "extends" | "finally" | "package" | "private" | "continue" | "debugger" | "function" | "arguments" | "interface" | "protected"
            | "implements" | "instanceof" | "undefined" | "Infinity"
    )
}

// ---- output ---------------------------------------------------------------------------------

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b == b'\\' || b >= 0x80
}

/// From this many tokens on a text is written on several threads, in stretches of at least `STRETCH_TOKENS`.
const MANY_TOKENS: usize = 1 << 16;
const STRETCH_TOKENS: usize = 1 << 13;

/// Where the writing of a long text can start anew: behind a `;` that is written for certain, where a line break stands for nothing, and that is in no
/// range that is written somewhere else. Nothing that `emit_stretch` carries from one token to the next is open there.
fn stretch_starts(tokens: &[Token], asi: &[bool], facts: &Facts, plan: Option<&Plan>, size: usize) -> Vec<usize> {
    let mut away: Vec<(usize, usize)> = Vec::new();
    if let Some(plan) = plan {
        away.extend(plan.moves.from.iter().map(|(&from, &to)| (from, to)));
        away.extend(plan.swaps.iter().map(|(&from, &(_, to, _))| (from, to)));
        away.sort_unstable();
        // Ranges lie in each other or apart: only the outer ones count.
        away.dedup_by(|inner, outer| inner.1 <= outer.1);
    }
    let kept = |i: usize| plan.is_none_or(|p| p.actions[i] == Action::Keep);
    let fits = |i: usize| {
        tokens[i - 1].is(Punct::Semi)
            && kept(i - 1)
            && kept(i)
            && !asi[i - 1]
            && !asi[i]
            && !tokens[i].is(Punct::RBrace)
            && !facts.empty_statements.contains(&tokens[i - 1].start)
            && away[..away.partition_point(|&(from, _)| from < i)].last().is_none_or(|&(_, to)| to < i)
            && away.binary_search_by_key(&i, |&(from, _)| from).is_err()
    };
    let mut starts = vec![0];
    while let Some(next) = (starts[starts.len() - 1] + size..tokens.len().saturating_sub(size / 2)).find(|&i| fits(i)) {
        starts.push(next);
    }
    starts
}

/// Writes the tokens: a long text in stretches side by side.
#[allow(clippy::too_many_arguments)]
fn emit(source: &str, tokens: &[Token], renames: &Renames, asi: &[bool], facts: &Facts, options: &Options, plan: Option<&Plan>, mut anchors: Option<&mut Vec<Anchor>>, more_follows: bool, mut notes: Option<&mut leftover::Notes>) -> String {
    let compact = options.whitespace || options.syntax;
    // `RATHKIT_STRETCH_BYTES` is for checking small programs.
    let (much, size) = fragments::stretch_bytes().map_or((MANY_TOKENS, STRETCH_TOKENS), |bytes| (0, (bytes / 4).max(1)));
    if compact && tokens.len() > much.max(1) && crate::par::workers() > 1 {
        let starts = stretch_starts(tokens, asi, facts, plan, size.max(tokens.len() / 32));
        if starts.len() > 1 {
            let parts = crate::par::map(starts.len(), |k| {
                let range = starts[k]..starts.get(k + 1).copied().unwrap_or(tokens.len());
                let mut found = anchors.is_some().then(Vec::new);
                let mut taken = notes.is_some().then(|| leftover::Notes::with_capacity(range.len()));
                let text = emit_stretch(source, tokens, range, renames, asi, facts, options, plan, found.as_mut(), more_follows, taken.as_mut());
                (text, found, taken)
            });
            let mut out = String::with_capacity(parts.iter().map(|p| p.0.len()).sum());
            for (k, (text, found, taken)) in parts.into_iter().enumerate() {
                // All but the first begin with the `;` before them.
                let own = usize::from(k > 0);
                let by = out.len() - own;
                out.push_str(&text[own..]);
                if let (Some(list), Some(found)) = (anchors.as_deref_mut(), found) {
                    list.extend(found.into_iter().map(|a| Anchor { out: a.out + by as u32, ..a }));
                }
                if let (Some(notes), Some(taken)) = (notes.as_deref_mut(), taken) {
                    notes.append(taken, by);
                }
            }
            return out;
        }
    }
    emit_stretch(source, tokens, 0..tokens.len(), renames, asi, facts, options, plan, anchors, more_follows, notes)
}

/// Writes the tokens of `range`. What starts behind the first token starts with the `;` before it.
/// `more_follows`: other text will be written right after this, so what ends a statement at
/// the end of this text has to be written (a `;` that would be last in a file can go). `notes`: takes down the tokens that are written.
#[allow(clippy::too_many_arguments)]
fn emit_stretch(source: &str, tokens: &[Token], range: std::ops::Range<usize>, renames: &Renames, asi: &[bool], facts: &Facts, options: &Options, plan: Option<&Plan>, mut anchors: Option<&mut Vec<Anchor>>, more_follows: bool, mut notes: Option<&mut leftover::Notes>) -> String {
    let first = range.start == 0;
    let mut out = String::with_capacity(if range.len() == tokens.len() { source.len() / 2 } else { range.len() * 4 });
    // A hashbang line is not a token.
    if first && source.starts_with("#!") {
        let end = source.find('\n').unwrap_or(source.len());
        out.push_str(&source[..end]);
        out.push('\n');
    }
    let mut prev_end = if source.starts_with("#!") { source.find('\n').unwrap_or(source.len()) as u32 } else { 0 };
    let compact = options.whitespace || options.syntax;
    // A line break that stood for `;`, waiting for the next token that is written.
    let mut pending_asi = false;
    let mut last_written = range.start.wrapping_sub(1);
    if !first {
        out.push(';');
    }
    // Where the last token written starts (`u32::MAX` when it is not one of the tokens).
    let mut last_start = if first { u32::MAX } else { tokens[range.start - 1].start };
    // The token written last is a number made of digits only, which a `.` would join.
    let mut whole_number = false;
    // The token ranges being written, each with the next token, its end and whether a `)` closes it: the text, and inside it the values
    // that are written somewhere else than where they stand.
    let moves = plan.map(|p| &p.moves);
    let mut frames: Vec<(usize, usize, usize, bool)> = vec![(range.start, range.end, usize::MAX, false)];
    // The first tokens of ranges that a swap writes second: they are not swapped again (a swap inside the range written first may nest).
    let mut skip_swap: crate::fxhash::FastSet<usize> = Default::default();
    while let Some(&(i, end, own, close)) = frames.last() {
        if i >= end {
            frames.pop();
            // What was written here from elsewhere ends an expression, even where its `}` ended a statement of its own.
            if own != usize::MAX {
                last_start = u32::MAX;
            }
            if close {
                if let Some(notes) = notes.as_deref_mut() {
                    notes.push(out.len(), leftover::K::ParenEnd);
                }
                out.push(')');
                whole_number = false;
            }
            continue;
        }
        let top = frames.len() - 1;
        if i != own {
            if let Some(&to) = moves.and_then(|m| m.from.get(&i)) {
                // A line break in front of it stood for the `;` of what comes before, here and not where the text is written.
                if asi[i] && !plan.is_some_and(|p| p.interior[i]) {
                    pending_asi = true;
                }
                frames[top].0 = to;
                continue;
            }
        }
        // Two ranges written in each other's place (see `Plan::swaps`): the second, what stands between, then the first, and on after the second.
        if skip_swap.remove(&i) {
        } else if let Some(&(y0, y1, x1)) = plan.and_then(|p| p.swaps.get(&i)) {
            frames[top].0 = y1;
            skip_swap.insert(i);
            frames.push((i, x1, usize::MAX, false));
            frames.push((x1, y0, usize::MAX, false));
            frames.push((y0, y1, usize::MAX, false));
            continue;
        }
        frames[top].0 = i + 1;
        let tok = &tokens[i];
        let moved = moves.and_then(|m| m.to.get(&i)).copied().filter(|_| plan.is_some_and(|p| p.actions[i] != Action::Skip));
        let action = plan.map_or(Action::Keep, |p| p.actions[i]);
        let text: Cow<str> = match action {
            Action::Text(id) => Cow::Borrowed(plan.map_or("", |p| p.texts[id as usize].as_str())),
            Action::Semi | Action::KeptSemi => Cow::Borrowed(";"),
            Action::Joiner => Cow::Borrowed(","),
            // A `;` that a line break stood for has the break as its text.
            Action::Keep if compact && tok.is(Punct::Semi) => Cow::Borrowed(";"),
            _ => match renames.get(i) {
                Some(new) => Cow::Borrowed(new),
                None => Cow::Borrowed(&source[tok.start as usize..tok.end as usize]),
            },
        };
        if !compact {
            out.push_str(&source[prev_end as usize..tok.start as usize]);
            if let Some(list) = anchors.as_deref_mut() {
                let at = plan.and_then(|p| p.anchor_at.get(&i)).map_or(tok.start, |&k| tokens[k].start);
                list.push(Anchor { out: out.len() as u32, out_len: text.len() as u32, inp: at, in_len: tok.end - tok.start });
            }
            out.push_str(&text);
            prev_end = tok.end;
            continue;
        }
        // A line break that stood for `;` before a token that is left out stands for it before
        // whatever is written next, except inside code that is left out whole.
        if asi[i] && i != own && !plan.is_some_and(|p| p.interior[i]) {
            pending_asi = true;
        }
        // Where a block was left out, a line break before the first statement of what stood in it stands for no `;` (that statement may itself
        // be written without its first token, as `if (a) b` is `a&&b`).
        if plan.is_some_and(|p| p.bodies[i] as usize == last_written) {
            pending_asi = false;
        }
        match action {
            Action::Skip => continue,
            Action::Joiner => pending_asi = false,
            _ => {}
        }
        // The end of a statement written in parentheses (`a&&(b=c);`): the `)` comes first, and then whatever the token is.
        let closers = plan.map_or(0, |p| p.closers[i]);
        if closers > 0 {
            for _ in 0..closers {
                if let Some(notes) = notes.as_deref_mut() {
                    notes.push(out.len(), leftover::K::ParenEnd);
                }
                out.push(')');
            }
            pending_asi = false;
            whole_number = false;
        }
        // `c?!1:y` is `!c&&y`: the `!` comes in front of what was the first token of `c`.
        if plan.is_some_and(|p| p.bangs[i]) {
            if let Some(notes) = notes.as_deref_mut() {
                notes.push(out.len(), leftover::K::Bang);
            }
            out.push('!');
            pending_asi = false;
            whole_number = false;
        }
        // A `;` that ends a statement just before `}` or the end of the text can go.
        let is_semi = match action {
            Action::Keep => tok.is(Punct::Semi) && !facts.empty_statements.contains(&tok.start),
            Action::Semi => true,
            _ => false,
        };
        if is_semi {
            let mut j = i + 1;
            while j < tokens.len() {
                match moves.and_then(|m| m.from.get(&j)) {
                    Some(&to) => j = to,
                    None if plan.is_some_and(|p| p.actions[j] == Action::Skip) => j += 1,
                    None => break,
                }
            }
            let next = tokens.get(j).map(|t| (j, t));
            let ends = match next {
                None => !more_follows,
                // A `;` the plan wrote for a statement that became an expression (an arrow body: `e=>c?a:b`) goes before `)`, `]` and `,` too; the
                // `;` of a `for (;;)` is a token of the source, and stays.
                Some((j, t)) => {
                    let kept = plan.is_none_or(|p| p.actions[j] == Action::Keep);
                    kept && (t.is(Punct::RBrace) || (action == Action::Semi && (t.is(Punct::RParen) || t.is(Punct::RBracket) || t.is(Punct::Comma))))
                }
            };
            if ends {
                continue;
            }
        }
        // A function written where it is called (see `functions_called_in_place`) that comes to stand at the start of a statement, which another
        // rewrite decided (a `let` that nothing reads, whose value is all that is left): it would be read as a declaration.
        let shorthand = moves.is_some_and(|m| m.keyed.contains(&i));
        let moved = moved.filter(|_| !shorthand).map_or(moved, |(from, to, parens)| {
            let function = tokens[from].kind == Kind::Keyword(Kw::Function) || (tokens[from].kind == Kind::Ident && source[tokens[from].start as usize..tokens[from].end as usize] == *"async");
            let before = out.as_bytes();
            let starts = pending_asi || before.last().is_none_or(|&b| matches!(b, b';' | b'{' | b'}' | b')')) || before.ends_with(b" else") || before.ends_with(b";else") || before.ends_with(b"}else") || before.ends_with(b")else");
            Some((from, to, parens || (function && starts)))
        });
        let keyed = moved.is_some() && moves.is_some_and(|m| m.keyed.contains(&i));
        let bytes: &[u8] = match moved {
            _ if keyed => &source.as_bytes()[tok.start as usize..tok.end as usize],
            Some((_, _, true)) => b"(",
            Some((from, _, false)) => &source.as_bytes()[tokens[from].start as usize..tokens[from].end as usize],
            None => text.as_bytes(),
        };
        if let (Some(&last), Some(&first)) = (out.as_bytes().last(), bytes.first()) {
            // A `;` is not needed before the `}` that ends a block.
            if pending_asi && !matches!(last, b';' | b'{' | b':' | b'?' | b'(' | b'[' | b',' | b'=' | b'&' | b'|' | b'^' | b'*' | b'%' | b'<' | b'>' | b'!' | b'~') && first != b'}' && !(last == b'}' && (facts.braced_ends.contains(&last_start) || moves.is_some_and(|m| m.blocks.contains(&last_written)))) && !matches!(action, Action::Semi | Action::KeptSemi) {
                if let Some(notes) = notes.as_deref_mut() {
                    notes.push(out.len(), leftover::K::Semi);
                }
                out.push(';');
            } else if !matches!(moved, Some((_, _, false)) if !keyed) && separator_needed(last, first, &out, whole_number) {
                // (What is written from elsewhere asks for its own space: its first token may be another by then.)
                out.push(' ');
            }
        }
        pending_asi = false;
        if let Some((from, to, parens)) = moved {
            if keyed {
                if let Some(notes) = notes.as_deref_mut() {
                    notes.push(out.len(), leftover::K::Name);
                    notes.push(out.len() + (tok.end - tok.start) as usize, leftover::K::Colon);
                }
                out.push_str(&source[tok.start as usize..tok.end as usize]);
                out.push(':');
            }
            if parens {
                if let Some(notes) = notes.as_deref_mut() {
                    notes.push(out.len(), leftover::K::Paren);
                }
                out.push('(');
            }
            whole_number = false;
            last_start = u32::MAX;
            frames.push((from, to, from, parens));
            continue;
        }
        whole_number = tok.kind == Kind::Number && text.bytes().all(|b| b.is_ascii_digit());
        // Punctuation is found from the word before it; mapping every one of them makes a map
        // about 1.7 times as long as it needs to be.
        if let (Some(list), false) = (anchors.as_deref_mut(), matches!(tok.kind, Kind::Punct(_))) {
            let at = plan.and_then(|p| p.anchor_at.get(&i)).map_or(tok.start, |&k| tokens[k].start);
            list.push(Anchor { out: out.len() as u32, out_len: text.len() as u32, inp: at, in_len: tok.end - tok.start });
        }
        if let Some(notes) = notes.as_deref_mut() {
            match action {
                Action::Text(_) => notes.text(out.len(), &text),
                Action::Semi | Action::KeptSemi => notes.push(out.len(), leftover::K::Semi),
                Action::Joiner => notes.push(out.len(), leftover::K::Comma),
                _ => notes.token(out.len(), tok.kind, &text),
            }
        }
        out.push_str(&text);
        last_start = tok.start;
        last_written = i;
    }
    if !compact {
        out.push_str(&source[prev_end as usize..]);
    } else if range.end == tokens.len() && more_follows && (pending_asi || asi[tokens.len()]) && !out.is_empty() && !out.ends_with(';') {
        if let Some(notes) = notes.as_deref_mut() {
            notes.push(out.len(), leftover::K::Semi);
        }
        out.push(';');
    }
    out
}

/// Whether the text before and the token after would run together without a space.
fn separator_needed(last: u8, first: u8, out: &str, whole_number: bool) -> bool {
    if is_word_byte(last) && is_word_byte(first) {
        return true;
    }
    match (last, first) {
        (b'+', b'+') | (b'-', b'-') | (b'/', b'/') | (b'<', b'!') | (b'?', b'.') => true,
        (b'-', b'>') => out.ends_with("--"),
        // `1 .x`: a dot after a whole number would be read as its decimal point.
        (_, b'.') => whole_number,
        _ => false,
    }
}

// ---- checking a result ----------------------------------------------------------------------

/// An `if` whose branches return, written as the conditional `e`: what pairs of nodes to compare, and `Some(None)` when the chain ends in an `else`, or
/// `Some(Some(last))` when it goes on in the branch `last` (the statement after the `if` is what that branch returns). `None` when the shapes differ.
/// What a tree is, apart from where its nodes are: the kind of each, in order, with the numbers that name other nodes and places left out.
fn tree_signature(ast: &Ast, n: NodeId) -> String {
    // `NodeId(12)` and `List { start: 3, len: 4 }` name other nodes (the children are visited on their own); a number is a value.
    fn mask(text: &str, open: &str, close: char, out: &mut String) {
        let mut rest = text;
        while let Some(at) = rest.find(open) {
            out.push_str(&rest[..at]);
            out.push('#');
            let after = &rest[at + open.len()..];
            rest = after.find(close).map_or("", |c| &after[c + 1..]);
        }
        out.push_str(rest);
    }
    let mut out = String::new();
    let mut todo = vec![n];
    while let Some(x) = todo.pop() {
        let (mut one, mut two) = (String::new(), String::new());
        mask(&format!("{:?}", ast[x].kind), "NodeId(", ')', &mut one);
        mask(&one, "List { ", '}', &mut two);
        out.push_str(&two);
        out.push('/');
        out.push_str(&ast[x].flags.to_string());
        out.push('|');
        let mut children = Vec::new();
        ast.for_each_child(x, |c| children.push(c));
        todo.extend(children.into_iter().rev());
    }
    out
}

fn walk(a: &parser::Parsed, b: &parser::Parsed, s: NodeId, e: NodeId, out: &mut Vec<(Side, Side)>) -> Option<Option<NodeId>> {
    let NodeKind::If { test, cons, alt } = a.ast[s].kind else { return None };
    let NodeKind::Conditional { test: ct, cons: cc, alt: ca } = b.ast[e].kind else { return None };
    out.push((Side::node(test), Side::node(ct)));
    if !branch_pairs(a, b, cons, cc, out) {
        return None;
    }
    match alt {
        None => Some(Some(ca)),
        Some(alt) if matches!(a.ast[alt].kind, NodeKind::If { .. }) => walk(a, b, alt, ca, out),
        Some(alt) => {
            if !branch_pairs(a, b, alt, ca, out) {
                return None;
            }
            Some(None)
        }
    }
}

/// A branch of an `if` that returns (`return a;`, perhaps in a block) as what the conditional `e` has in its place: the value, or, when the branch is
/// `{ b(); return c; }` that went with a sequence, the parts of the sequence `(b(), c)`.
fn branch_pairs(a: &parser::Parsed, b: &parser::Parsed, s: NodeId, e: NodeId, out: &mut Vec<(Side, Side)>) -> bool {
    let single = match a.ast[s].kind {
        NodeKind::Return(Some(arg)) => Some(arg),
        NodeKind::Block(list) if a.ast.list(list).len() == 1 => match a.ast[a.ast.list(list)[0]].kind {
            NodeKind::Return(Some(arg)) => Some(arg),
            _ => None,
        },
        _ => None,
    };
    if let Some(arg) = single {
        out.push((Side::node(arg), Side::node(e)));
        return true;
    }
    let NodeKind::Block(list) = a.ast[s].kind else { return false };
    let items = a.ast.list(list);
    let Some((&last, before)) = items.split_last() else { return false };
    let mut from = Vec::new();
    for &item in before {
        match a.ast[item].kind {
            NodeKind::ExprStmt(x) if !a.ast[item].has(flags::DIRECTIVE) => flatten_sequence(&a.ast, x, &mut from),
            // An `if` that is an expression of its own is one part of the sequence.
            NodeKind::If { .. } => from.push(item),
            _ => return false,
        }
    }
    let NodeKind::Return(Some(arg)) = a.ast[last].kind else { return false };
    flatten_sequence(&a.ast, arg, &mut from);
    let mut to = Vec::new();
    flatten_sequence(&b.ast, e, &mut to);
    if from.len() != to.len() || from.len() < 2 {
        return false;
    }
    out.extend(from.into_iter().zip(to).map(|(x, y)| (Side::node(x), Side::node(y))));
    true
}

/// An arrow function body `{ a(); if (b) return c; return d; }` written as the expression `(a(), b ? c : d)`: pushes the pairs to compare (the statements
/// before the returns with the parts of the sequence, the returns with the conditional that ends it). Whether the shapes match.
fn arrow_joined(a: &parser::Parsed, b: &parser::Parsed, items: &[NodeId], expr: NodeId, out: &mut Vec<(Side, Side)>) -> bool {
    // The statements before the first `if` that returns, which are the parts of a sequence.
    let returns = |s: NodeId| matches!(a.ast[s].kind, NodeKind::If { cons, .. } if matches!(a.ast[cons].kind, NodeKind::Return(_)) || matches!(a.ast[cons].kind, NodeKind::Block(l) if a.ast.list(l).last().is_some_and(|&x| matches!(a.ast[x].kind, NodeKind::Return(_)))));
    let Some(at) = items.iter().position(|&s| returns(s)) else { return false };
    let mut from = Vec::new();
    for &s in &items[..at] {
        match a.ast[s].kind {
            NodeKind::ExprStmt(e) if !a.ast[s].has(flags::DIRECTIVE) => flatten_sequence(&a.ast, e, &mut from),
            NodeKind::If { .. } => from.push(s),
            _ => return false,
        }
    }
    let mut to = Vec::new();
    flatten_sequence(&b.ast, expr, &mut to);
    if to.len() != from.len() + 1 {
        return false;
    }
    let sides: Vec<Side> = items[at..].iter().map(|&s| Side::node(s)).collect();
    let Some((pairs, extra)) = join_returns_model(a, b, &sides, 0, to[from.len()]) else { return false };
    if 1 + extra != sides.len() {
        return false;
    }
    out.extend(from.into_iter().zip(to.iter().copied()).map(|(x, y)| (Side::node(x), Side::node(y))));
    out.extend(pairs);
    true
}

/// A statement nothing of which is written: what `removable` takes out of a list, or a block of those.
fn silent(parsed: &parser::Parsed, defines: &crate::define::Defines, n: NodeId) -> bool {
    match parsed.ast[n].kind {
        NodeKind::Block(list) => parsed.ast.list(list).iter().all(|&item| silent(parsed, defines, item)),
        _ => removable(parsed, defines, n),
    }
}

/// Takes away the `else` branches of which nothing is written, before anything else looks at the tree, so that every rule sees an `if` without
/// one. Returns the text that goes with them, `else` included. The `if` is in a list of statements (or ends an `else if` chain that is), so no
/// outer `else` can take the place; what stays ends in a `;` or is a block, so nothing is left without its end; a condition that is constant is
/// for the rule that drops branches.
fn drop_silent_else(source: &str, parsed: &mut parser::Parsed) -> Vec<(u32, u32)> {
    let defines = crate::define::Defines::default();
    let candidates: Vec<NodeId> = (1..=parsed.ast.node_count())
        .map(|i| parsed.ast.node_id(i))
        .filter(|&n| match parsed.ast[n].kind {
            NodeKind::If { test, cons, alt: Some(alt) } => {
                let ended = matches!(parsed.ast[cons].kind, NodeKind::Block(_)) || source[..parsed.ast[cons].span.end as usize].ends_with(';');
                ended && silent(parsed, &defines, alt) && defines.eval(&parsed.ast, &parsed.semantic, test).is_none()
            }
            _ => false,
        })
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    let parent = crate::compress::walk(&parsed.ast).parent;
    let mut gone = Vec::new();
    for n in candidates {
        let chain = |ast: &Ast, n: NodeId| parent[n.index()].filter(|&p| matches!(ast[p].kind, NodeKind::If { alt: Some(alt), .. } if alt == n));
        let mut top = n;
        while let Some(p) = chain(&parsed.ast, top) {
            top = p;
        }
        if !parent[top.index()].is_some_and(|p| matches!(parsed.ast[p].kind, NodeKind::Program(_) | NodeKind::Block(_) | NodeKind::StaticBlock(_) | NodeKind::Case { .. })) {
            continue;
        }
        let NodeKind::If { cons, .. } = parsed.ast[n].kind else { continue };
        let (from, to) = (parsed.ast[cons].span.end, parsed.ast[n].span.end);
        gone.push((from, to));
        if let NodeKind::If { alt, .. } = &mut parsed.ast.node_mut(n).kind {
            *alt = None;
        }
        // The `if` and the chain it ends now end where the branch does.
        let mut at = Some(n);
        while let Some(node) = at {
            parsed.ast.node_mut(node).span.end = from;
            at = chain(&parsed.ast, node);
        }
    }
    gone
}

/// Takes the statements that never run out of the lists inside functions and blocks, as the minifier does.
fn drop_unreachable(parsed: &mut parser::Parsed, defines: &crate::define::Defines) {
    // All are decided on the tree as written: a `var` counts the reads that stand elsewhere, taken out or not.
    // What is inside an `if` that goes as a whole stays as written, since whether it goes depends on those reads too.
    let whole: Vec<crate::ast::Span> = (1..=parsed.ast.node_count())
        .map(|i| parsed.ast.node_id(i))
        .filter(|&n| matches!(parsed.ast[n].kind, NodeKind::If { .. }) && removable(parsed, defines, n))
        .map(|n| parsed.ast[n].span)
        .collect();
    let shorter: Vec<(NodeId, Vec<NodeId>)> = (1..=parsed.ast.node_count())
        .map(|i| parsed.ast.node_id(i))
        .filter(|&n| !whole.iter().any(|w| w.start <= parsed.ast[n].span.start && parsed.ast[n].span.end <= w.end))
        .filter_map(|n| {
            let (NodeKind::Block(list) | NodeKind::StaticBlock(list) | NodeKind::Case { body: list, .. }) = parsed.ast[n].kind else { return None };
            let items = parsed.ast.list(list);
            let gone = crate::compress::unreachable_statements(&parsed.ast, &parsed.semantic, defines, items);
            (!gone.is_empty()).then(|| (n, items.iter().copied().filter(|item| !gone.contains(item)).collect()))
        })
        .collect();
    for (n, stay) in shorter {
        let stay = parsed.ast.alloc_list(&stay);
        match &mut parsed.ast.node_mut(n).kind {
            NodeKind::Block(list) | NodeKind::StaticBlock(list) | NodeKind::Case { body: list, .. } => *list = stay,
            _ => unreachable!(),
        }
    }
}

/// Takes the items that do nothing out of the sequences the minifier takes them out of.
fn drop_idle(parsed: &mut parser::Parsed, defines: &crate::define::Defines) {
    for i in 1..=parsed.ast.node_count() {
        let n = parsed.ast.node_id(i);
        let (Some(value), idle) = crate::compress::idle_items(&parsed.ast, &parsed.semantic, defines, n) else { continue };
        let NodeKind::Sequence(list) = parsed.ast[value].kind else { continue };
        if idle.is_empty() {
            continue;
        }
        let stay: Vec<NodeId> = parsed.ast.list(list).iter().copied().filter(|item| !idle.contains(item)).collect();
        if let [only] = stay[..] {
            match &mut parsed.ast.node_mut(n).kind {
                NodeKind::Return(Some(v)) | NodeKind::Throw(v) | NodeKind::ExprStmt(v) => *v = only,
                _ => unreachable!(),
            }
        } else {
            let stay = parsed.ast.alloc_list(&stay);
            parsed.ast.node_mut(value).kind = NodeKind::Sequence(stay);
        }
    }
}

/// An `if` with nothing in either branch (`{}`).
fn empty_if(a: &parser::Parsed, defines: &crate::define::Defines, cons: NodeId, alt: Option<NodeId>) -> bool {
    let empty = |s: NodeId| matches!(a.ast[s].kind, NodeKind::Block(_)) && silent(a, defines, s);
    empty(cons) && alt.is_none_or(empty)
}

/// What a sum ends in when that is a string: the sum before it (none when all of it is constant), the text, and how many constants make it.
/// `x + 1 + "a" + 2` is `x + 1` and then `a2`: from the first constant that is a string on, `+` only puts texts together. (`inlined`: the
/// declarators of the names whose value is written where they are read.)
fn string_tail(parsed: &parser::Parsed, defines: &crate::define::Defines, n: NodeId, inlined: &HashMap<NodeId, NodeId>) -> Option<(Option<NodeId>, String, usize)> {
    use crate::define::Const;
    let ast = &parsed.ast;
    let constant = |n: NodeId| {
        let written = match inlined.get(&n).map(|d| &ast[*d].kind) {
            Some(NodeKind::VarDeclarator { init: Some(init), .. }) => *init,
            _ => n,
        };
        defines.fold(ast, &parsed.semantic, written)
    };
    // The constants at the end, last first, each with what is before it.
    let (mut at, mut run) = (n, Vec::new());
    loop {
        match ast[at].kind {
            NodeKind::Binary { op: crate::ast::BinOp::Add, left, right } if at == n || !ast[at].has(flags::PARENTHESIZED) => {
                let Some(value) = constant(right) else { break };
                run.push((Some(left), value));
                at = left;
            }
            _ => {
                run.extend(constant(at).map(|value| (None, value)));
                break;
            }
        }
    }
    let first = run.iter().rposition(|(_, value)| matches!(value, Const::Str(_)))?;
    let text = run[..=first].iter().rev().map(|(_, value)| value.to_text()).collect::<Option<String>>()?;
    Some((run[first].0, text, first + 1))
}

/// The `if` at `items[at]` and the statements after it, written as the `return` of the conditional `joined`: the pairs to compare, and how many statements
/// after the `if` it took. `None` when the shapes differ.
fn join_returns_model(a: &parser::Parsed, b: &parser::Parsed, items: &[Side], at: usize, joined: NodeId) -> Option<(Vec<(Side, Side)>, usize)> {
    let item = items.get(at)?;
    if item.declarators.is_some() {
        return None;
    }
    let i = at + 1;
    let NodeKind::If { test, cons, alt } = a.ast[item.id].kind else { return None };
    let NodeKind::Conditional { test: ct, cons: cc, alt: ca_ } = b.ast[joined].kind else { return None };
    // `if (a) return 1; else if (b) return 2; return 3;`: the `else if` chain goes on in the branch, the return after it ends it.
    if let Some(alt_if) = alt.filter(|x| matches!(a.ast[*x].kind, NodeKind::If { .. })) {
        let mut pairs = vec![(Side::node(test), Side::node(ct))];
        if branch_pairs(a, b, cons, cc, &mut pairs) {
            let extra = match walk(a, b, alt_if, ca_, &mut pairs) {
                Some(None) => Some(0),
                Some(Some(mut target)) => {
                    // What follows is a return, or another `if` that returns (which goes on in the last branch).
                    let mut taken = 0;
                    loop {
                        match items.get(i + taken) {
                            Some(next) if next.declarators.is_none() => match a.ast[next.id].kind {
                                NodeKind::Return(Some(arg)) => {
                                    pairs.push((Side::node(arg), Side::node(target)));
                                    break Some(taken + 1);
                                }
                                NodeKind::If { .. } => match walk(a, b, next.id, target, &mut pairs) {
                                    Some(None) => break Some(taken + 1),
                                    Some(Some(more)) => {
                                        target = more;
                                        taken += 1;
                                    }
                                    None => break None,
                                },
                                _ => break None,
                            },
                            _ => break None,
                        }
                    }
                }
                None => None,
            };
            if let Some(extra) = extra {
                return Some((pairs, extra));
            }
        }
    }
    let mut both = vec![(Side::node(test), Side::node(ct))];
    if branch_pairs(a, b, cons, cc, &mut both) {
        let extra = match alt {
            Some(alt) => branch_pairs(a, b, alt, ca_, &mut both).then_some(0),
            None => items.get(i).and_then(|next| match a.ast[next.id].kind {
                NodeKind::Return(Some(arg)) if next.declarators.is_none() => {
                    both.push((Side::node(arg), Side::node(ca_)));
                    Some(1)
                }
                _ => None,
            }),
        };
        if let Some(extra) = extra {
            return Some((both, extra));
        }
    }
    // `if (a) return 1; if (b) return 2; return 3;`: the conditional goes on in its last branch.
    if alt.is_none() {
        let mut pairs = vec![(Side::node(test), Side::node(ct))];
        let (mut k, mut target) = (i, ca_);
        if branch_pairs(a, b, cons, cc, &mut pairs) {
            let done = loop {
                let Some(next) = items.get(k) else { break false };
                if next.declarators.is_some() {
                    break false;
                }
                match a.ast[next.id].kind {
                    NodeKind::Return(Some(arg)) => {
                        pairs.push((Side::node(arg), Side::node(target)));
                        k += 1;
                        break true;
                    }
                    NodeKind::If { .. } => match walk(a, b, next.id, target, &mut pairs) {
                        Some(None) => {
                            k += 1;
                            break true;
                        }
                        Some(Some(more)) => {
                            target = more;
                            k += 1;
                        }
                        None => match guarded_run(a, b, items, k, target, &mut pairs) {
                            Some(end) => {
                                k = end;
                                break true;
                            }
                            None => break false,
                        },
                    },
                    NodeKind::ExprStmt(_) => match guarded_run(a, b, items, k, target, &mut pairs) {
                        Some(end) => {
                            k = end;
                            break true;
                        }
                        None => break false,
                    },
                    _ => break false,
                }
            };
            if done {
                return Some((pairs, k - i));
            }
        }
    }
    None
}

/// `if (a) return b; c(); d(); return e;` is `return a ? b : (c(), d(), e);`: the statements from `from` on, up to a return, are the parts of the sequence
/// `target`. The pairs to compare, and where the statements end (after the return).
fn guarded_run(a: &parser::Parsed, b: &parser::Parsed, items: &[Side], from: usize, target: NodeId, out: &mut Vec<(Side, Side)>) -> Option<usize> {
    let mut parts = Vec::new();
    let mut m = from;
    let mut to = Vec::new();
    flatten_sequence(&b.ast, target, &mut to);
    while let Some(item) = items.get(m).filter(|item| item.declarators.is_none()) {
        match a.ast[item.id].kind {
            NodeKind::ExprStmt(e) if !a.ast[item.id].has(flags::DIRECTIVE) => flatten_sequence(&a.ast, e, &mut parts),
            NodeKind::If { .. } => {
                // An `if` with the return after it (`if (c) return x; return y;`) is the conditional that ends the sequence.
                if m > from && parts.len() + 1 == to.len() {
                    if let Some((pairs, extra)) = join_returns_model(a, b, items, m, to[parts.len()]) {
                        out.extend(parts.iter().copied().zip(to.iter().copied()).map(|(x, y)| (Side::node(x), Side::node(y))));
                        out.extend(pairs);
                        return Some(m + 1 + extra);
                    }
                }
                // An `if` that is an expression of its own is one part of the sequence.
                parts.push(item.id)
            }
            _ => break,
        }
        m += 1;
    }
    if m == from {
        return None;
    }
    let last = items.get(m).filter(|item| item.declarators.is_none())?;
    let NodeKind::Return(Some(arg)) = a.ast[last.id].kind else { return None };
    flatten_sequence(&a.ast, arg, &mut parts);
    if parts.len() != to.len() {
        return None;
    }
    out.extend(parts.into_iter().zip(to).map(|(x, y)| (Side::node(x), Side::node(y))));
    Some(m + 1)
}

/// One side of a pair being compared: a node, or (when declarations were merged) the
/// declarators of a run of `var`/`let`/`const` statements standing for one statement.
#[derive(Clone)]
struct Side {
    id: NodeId,
    declarators: Option<Vec<NodeId>>,
    /// A `return` that stands for a declaration and the `return` after it (`let n = x; return n;`): what it returns instead of the name.
    returns: Option<NodeId>,
}

impl Side {
    fn node(id: NodeId) -> Side {
        Side { id, declarators: None, returns: None }
    }
}

/// `true` or `false` as written, or as `!0`/`!1` after minifying.
fn truth(ast: &Ast, n: NodeId) -> Option<bool> {
    match ast[n].kind {
        NodeKind::Bool(v) => Some(v),
        NodeKind::Unary { op: crate::ast::UnaryOp::Not, arg } => match ast[arg].kind {
            NodeKind::Num(v) if v.get() == 0.0 => Some(true),
            NodeKind::Num(v) if v.get() == 1.0 => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// Whether a condition is the same every time: `true`, `!1`, `"a" === "a"`.
fn constant_test(parsed: &parser::Parsed, defines: &crate::define::Defines, n: NodeId) -> Option<bool> {
    truth(&parsed.ast, n)
        .or_else(|| defines.eval(&parsed.ast, &parsed.semantic, n).map(|c| c.truthy()))
        .or_else(|| defines.fold(&parsed.ast, &parsed.semantic, n).map(|c| c.truthy()))
        .or_else(|| defines.builtin_function(&parsed.ast, &parsed.semantic, n).then_some(true))
        .or_else(|| match parsed.ast[n].kind {
            // `a || b` and `a && b` when both are the same every time.
            NodeKind::Binary { op: op @ (crate::ast::BinOp::LogOr | crate::ast::BinOp::LogAnd), left, right } => {
                let (l, r) = (constant_test(parsed, defines, left)?, constant_test(parsed, defines, right)?);
                Some(if op == crate::ast::BinOp::LogOr { l || r } else { l && r })
            }
            // `!Reflect.construct` is false when `Reflect.construct` is a built-in function.
            NodeKind::Unary { op: crate::ast::UnaryOp::Not, arg } => constant_test(parsed, defines, arg).map(|t| !t),
            _ => None,
        })
}

/// A statement the minifier removes from a list: `;` and `if (false) ...;` without an `else`.
fn removable(parsed: &parser::Parsed, defines: &crate::define::Defines, n: NodeId) -> bool {
    match parsed.ast[n].kind {
        NodeKind::Empty => true,
        NodeKind::ExprStmt(e) => !parsed.ast[n].has(flags::DIRECTIVE) && defines.fold(&parsed.ast, &parsed.semantic, e).is_some(),
        NodeKind::If { test, cons, alt: None } => constant_test(parsed, defines, test) == Some(false) && !crate::compress::var_escapes(&parsed.ast, &parsed.semantic, cons),
        _ => false,
    }
}

fn is_undefined(parsed: &parser::Parsed, n: NodeId) -> bool {
    matches!(parsed.ast[n].kind, NodeKind::Ident(a) if parsed.ast.atom(a) == "undefined") && parsed.semantic.symbol_of(n).is_none()
}

/// The parts of a comma expression, however it is nested.
fn flatten_sequence(ast: &Ast, e: NodeId, out: &mut Vec<NodeId>) {
    match ast[e].kind {
        NodeKind::Sequence(list) => {
            for &item in ast.list(list) {
                flatten_sequence(ast, item, out);
            }
        }
        _ => out.push(e),
    }
}

/// The arguments of a call of a function written where it is called whose body is empty, and whose parameters are plain names: the call that
/// the minifier leaves as its arguments.
fn empty_function_call_arguments(parsed: &parser::Parsed, callee: NodeId, args: crate::ast::List) -> Option<()> {
    let ast = &parsed.ast;
    let NodeKind::Function { name: None, params, body } = ast[callee].kind else { return None };
    let plain = ast.list(params).iter().all(|&p| matches!(ast[p].kind, NodeKind::BindingIdent(_)));
    let empty = matches!(ast[body].kind, NodeKind::Block(list) if ast.list(list).is_empty());
    let spread = ast.list(args).iter().any(|&a| matches!(ast[a].kind, NodeKind::Spread(_)));
    (plain && empty && !spread && !ast.list(args).is_empty()).then_some(())
}

/// The global `Infinity`, which the minifier writes `1/0`.
fn is_global_infinity(parsed: &parser::Parsed, n: NodeId) -> bool {
    matches!(parsed.ast[n].kind, NodeKind::Ident(a) if parsed.ast.atom(a) == "Infinity") && parsed.semantic.symbol_of(n).is_none()
}

/// `Number.<name>` where `Number` is the global.
fn is_global_number_member(parsed: &parser::Parsed, n: NodeId, name: &str) -> bool {
    let NodeKind::Member { object, prop } = parsed.ast[n].kind else { return false };
    !parsed.ast[n].has(crate::ast::flags::COMPUTED)
        && matches!(parsed.ast[object].kind, NodeKind::Ident(a) if parsed.ast.atom(a) == "Number")
        && parsed.semantic.symbol_of(object).is_none()
        && matches!(parsed.ast[prop].kind, NodeKind::PropName(k) if parsed.ast.atom(k) == name)
}

fn is_one_over_zero(ast: &Ast, n: NodeId) -> bool {
    matches!(ast[n].kind, NodeKind::Binary { op: crate::ast::BinOp::Div, left, right } if matches!(ast[left].kind, NodeKind::Num(v) if v.get() == 1.0) && matches!(ast[right].kind, NodeKind::Num(v) if v.get() == 0.0))
}

fn is_void_zero(ast: &Ast, n: NodeId) -> bool {
    matches!(ast[n].kind, NodeKind::Unary { op: crate::ast::UnaryOp::Void, arg } if matches!(ast[arg].kind, NodeKind::Num(v) if v.get() == 0.0))
}

/// The statements at the start of `items` that are written as the sequence with the parts `to`, and how many of them there are: expression
/// statements, and an `if` that became an expression.
fn sequence_model(a: &parser::Parsed, b: &parser::Parsed, da: &crate::define::Defines, items: &[Side], to: &[NodeId]) -> Option<(Vec<(NodeId, NodeId)>, usize)> {
    let mut from = Vec::new();
    for (k, item) in items.iter().enumerate() {
        if item.declarators.is_some() {
            return None;
        }
        match a.ast[item.id].kind {
            _ if removable(a, da, item.id) => continue,
            // `if (true) { a(); b(); }`: what is in the branch that runs.
            NodeKind::If { test, cons, alt } if constant_test(a, da, test).is_some() => {
                let taken = if constant_test(a, da, test) == Some(true) { Some(cons) } else { alt };
                let Some(taken) = taken else { continue };
                let inner: Vec<Side> = match a.ast[taken].kind {
                    NodeKind::Block(list) => a.ast.list(list).iter().map(|&s| Side::node(s)).collect(),
                    _ => vec![Side::node(taken)],
                };
                for one in inner {
                    match a.ast[one.id].kind {
                        NodeKind::ExprStmt(e) => flatten_sequence(&a.ast, e, &mut from),
                        NodeKind::If { .. } => from.push(one.id),
                        _ => return None,
                    }
                }
            }
            NodeKind::ExprStmt(e) if !a.ast[item.id].has(flags::DIRECTIVE) => flatten_sequence(&a.ast, e, &mut from),
            // `if (a) return; b();` at the end of the list is `a || b()`, the last part.
            NodeKind::If { test, cons, alt: None } if from.len() + 1 == to.len() && items[k + 1..].iter().all(|r| r.declarators.is_none()) => {
                let rest: Vec<NodeId> = items[k + 1..].iter().map(|r| r.id).collect();
                if let Some(guarded) = guard_pairs(a, b, test, cons, &rest, *to.last().expect("a part")) {
                    let pairs = from.into_iter().zip(to.iter().copied()).chain(guarded).collect();
                    return Some((pairs, items.len()));
                }
                from.push(item.id);
            }
            NodeKind::If { .. } => from.push(item.id),
            _ => return None,
        }
        if from.len() == to.len() {
            return Some((from.into_iter().zip(to.iter().copied()).collect(), k + 1));
        }
        if from.len() > to.len() {
            return None;
        }
    }
    None
}

/// The body `s` written as the expression `e`: its statements are the parts of it.
fn sequence_of(a: &parser::Parsed, b: &parser::Parsed, da: &crate::define::Defines, s: NodeId, e: NodeId) -> Option<Vec<(NodeId, NodeId)>> {
    let items: Vec<Side> = match a.ast[s].kind {
        NodeKind::Block(list) => a.ast.list(list).iter().map(|&s| Side::node(s)).collect(),
        _ => vec![Side::node(s)],
    };
    // One statement is the whole expression, whether that is a sequence or not.
    let only: Vec<&Side> = items.iter().filter(|i| !removable(a, da, i.id)).collect();
    if let [one] = only[..] {
        match a.ast[one.id].kind {
            NodeKind::ExprStmt(x) if !a.ast[one.id].has(flags::DIRECTIVE) => return Some(vec![(x, e)]),
            NodeKind::If { .. } => return Some(vec![(one.id, e)]),
            _ => return None,
        }
    }
    let mut to = Vec::new();
    flatten_sequence(&b.ast, e, &mut to);
    let (pairs, used) = sequence_model(a, b, da, &items, &to)?;
    items[used..].iter().all(|i| removable(a, da, i.id)).then_some(pairs)
}

/// The children of `side` in source order; with `syntax`, runs of declarations of one kind in
/// `if (a) return; b(); c();` written as the expression statement `a||(b(),c())`: the pairs of nodes that must match, if it is that.
fn guard_pairs(a: &parser::Parsed, b: &parser::Parsed, test: NodeId, cons: NodeId, rest: &[NodeId], ey: NodeId) -> Option<Vec<(NodeId, NodeId)>> {
    use crate::ast::BinOp::{LogAnd, LogOr};
    let plain = |s: NodeId| matches!(a.ast[s].kind, NodeKind::Return(None) | NodeKind::Continue(None));
    let jump = match a.ast[cons].kind {
        NodeKind::Block(list) => matches!(a.ast.list(list), [only] if plain(*only)),
        _ => plain(cons),
    };
    let NodeKind::Binary { op: op @ (LogOr | LogAnd), left, right } = b.ast[ey].kind else { return None };
    if !jump || rest.is_empty() || rest.iter().any(|&r| !matches!(a.ast[r].kind, NodeKind::ExprStmt(_) | NodeKind::If { .. }) || a.ast[r].has(flags::DIRECTIVE)) {
        return None;
    }
    let mut from = Vec::new();
    for &r in rest {
        match a.ast[r].kind {
            NodeKind::ExprStmt(e) => flatten_sequence(&a.ast, e, &mut from),
            // An `if` that is an expression of its own is one part of the sequence.
            _ => from.push(r),
        }
    }
    let mut to = Vec::new();
    flatten_sequence(&b.ast, right, &mut to);
    let condition = if op == LogAnd { crate::compress::opposite(&a.ast, test)? } else { test };
    if from.len() != to.len() {
        return None;
    }
    let mut pairs = vec![(condition, left)];
    pairs.extend(from.into_iter().zip(to));
    Some(pairs)
}

/// a statement list count as one declaration (the minifier joins them).
/// Whether a statement ends with a `}` of its own rather than a `;` (or a line break standing for one).
pub(crate) fn ends_with_brace(ast: &crate::ast::Ast, mut s: NodeId) -> bool {
    loop {
        match ast[s].kind {
            NodeKind::If { cons, alt, .. } => s = alt.unwrap_or(cons),
            NodeKind::For { body, .. } | NodeKind::ForIn { body, .. } | NodeKind::ForOf { body, .. } | NodeKind::While { body, .. } | NodeKind::With { body, .. } | NodeKind::Labeled { body, .. } => s = body,
            NodeKind::Block(_) | NodeKind::Function { .. } | NodeKind::Class { .. } | NodeKind::Switch { .. } | NodeKind::Try { .. } => return true,
            _ => return false,
        }
    }
}

/// The texts of a template and the expressions between them, with the constants that can stand in the text as part of it.
fn joined_template(parsed: &parser::Parsed, defines: &crate::define::Defines, quasis: crate::ast::List, exprs: crate::ast::List) -> (Vec<String>, Vec<NodeId>) {
    let ast = &parsed.ast;
    // As written, which decides what can stand after it, and what it says, which is compared.
    let part = |q: NodeId| match ast[q].kind {
        NodeKind::TemplateElement { raw, cooked } => (ast.atom(raw), cooked.map_or(ast.atom(raw), |c| ast.atom(c))),
        _ => ("", ""),
    };
    let quasis = ast.list(quasis);
    let (raw, text) = part(quasis[0]);
    let (mut raw, mut texts, mut left) = (raw.to_string(), vec![text.to_string()], Vec::new());
    for (&e, &q) in ast.list(exprs).iter().zip(&quasis[1..]) {
        let next = part(q);
        match defines.fold(ast, &parsed.semantic, e).and_then(|v| v.to_text()).filter(|c| crate::compress::stands_in_template(&raw, c)) {
            Some(constant) => {
                raw = format!("{raw}{constant}{}", next.0);
                let last = texts.last_mut().expect("a text");
                last.push_str(&constant);
                last.push_str(next.1);
            }
            None => {
                left.push(e);
                raw = next.0.to_string();
                texts.push(next.1.to_string());
            }
        }
    }
    (texts, left)
}

fn children(parsed: &parser::Parsed, side: &Side, syntax: bool, original: bool, legacy: bool, inlined: &HashMap<NodeId, NodeId>, unused: &crate::compress::Unused, defines: &crate::define::Defines) -> Vec<Side> {
    let ast = &parsed.ast;
    if let Some(list) = &side.declarators {
        return list.iter().map(|&c| Side::node(c)).collect();
    }
    if let Some(value) = side.returns {
        return vec![Side::node(value)];
    }
    let mut kids = Vec::new();
    ast.for_each_child(side.id, |c| kids.push(c));
    // `catch (e)` is `catch` when nothing uses `e`.
    if let (true, true, false, NodeKind::Catch { param: Some(param), body }) = (syntax, original, legacy, ast[side.id].kind) {
        if crate::compress::catch_param_unused(ast, &parsed.semantic, param, body) {
            kids.retain(|k| *k != param);
        }
    }
    if let (true, true, NodeKind::Switch { cases, .. }) = (syntax, original, ast[side.id].kind) {
        // `case 1: default:` is `default:`.
        let gone = crate::compress::redundant_cases(ast, cases);
        kids.retain(|k| !gone.contains(k));
    }
    // A field that is given `undefined` is one without a value.
    if let (true, NodeKind::ClassField { value: Some(value), .. }) = (syntax, ast[side.id].kind) {
        if crate::compress::is_undefined(ast, &parsed.semantic, value) {
            kids.retain(|k| *k != value);
        }
    }
    let is_list = matches!(ast[side.id].kind, NodeKind::Program(_) | NodeKind::Block(_) | NodeKind::StaticBlock(_) | NodeKind::Case { .. });
    if !(syntax && is_list) {
        return kids.into_iter().map(Side::node).collect();
    }
    // A block that stands as a statement and declares nothing scoped to it is written without its braces.
    if original {
        let mut flat = Vec::with_capacity(kids.len());
        let mut stack: Vec<NodeId> = kids.iter().rev().copied().collect();
        while let Some(c) = stack.pop() {
            match ast[c].kind {
                NodeKind::Block(list) if !crate::compress::bare_block_scoped(ast, ast.list(list)) => stack.extend(ast.list(list).iter().rev().copied()),
                _ => flat.push(c),
            }
        }
        kids = flat;
    }
    let mut out: Vec<Side> = Vec::new();
    let mut run_kind = None;
    let mut index = 0;
    while index < kids.len() {
        let c = kids[index];
        index += 1;
        // Statements the minifier removes leave their neighbors next to each other.
        if original && removable(parsed, defines, c) {
            continue;
        }
        // A class that is written where it is created leaves its neighbors next to each other too.
        if original && inlined.contains_key(&c) {
            continue;
        }
        // A function or class nothing uses is not there either.
        if original && unused.statements.contains(&c) {
            run_kind = None;
            continue;
        }
        // A declaration of names that are written where they are read, or that nothing reads: it is not there. The result side reads neighbors
        // of one kind as one run whether or not the minifier joined them, so the original side does the same across the gap.
        if let (true, NodeKind::VarDecl { decls, .. }) = (original, ast[c].kind) {
            if ast.list(decls).iter().all(|d| inlined.contains_key(d) || unused.declarators.contains(d)) {
                continue;
            }
        }
        // `let n = x; return n;` is `return x;`.
        if let (true, Some(&next)) = (original, kids.get(index)) {
            if let Some(value) = crate::compress::inline_returned(ast, &parsed.semantic, c, next) {
                out.push(Side { id: next, declarators: None, returns: Some(value) });
                run_kind = None;
                index += 1;
                continue;
            }
        }
        if let NodeKind::VarDecl { kind, decls } = ast[c].kind {
            // A `const` nobody assigns to is written `let`, and so is a `var` that means the same.
            let kind = if original && (unused.lets.contains(&c) || kind == crate::ast::VarKind::Const && crate::compress::const_is_let(ast, &parsed.semantic, c)) { crate::ast::VarKind::Let } else { kind };
            let own: Vec<NodeId> = ast.list(decls).iter().copied().filter(|d| !(original && (inlined.contains_key(d) || unused.declarators.contains(d)))).collect();
            if run_kind == Some(kind) {
                out.last_mut().and_then(|s| s.declarators.as_mut()).expect("a run").extend(own);
            } else {
                run_kind = Some(kind);
                out.push(Side { id: c, declarators: Some(own), returns: None });
            }
        } else {
            run_kind = None;
            out.push(Side::node(c));
        }
    }
    out
}

/// Minifies `source` and checks that the result is the same program with other names: the
/// trees have the same shape and literals, globals keep their names, and every identifier
/// that denoted a binding still denotes the one binding it did, with no two merged.
///
/// With `options.syntax` the trees may also differ by the rewrites `compress` makes: `!0` for
/// `true`, `void 0` for `undefined`, other spellings of a number, `a.b` for `a["b"]`, a
/// statement without braces, joined declarations, an expression body for a `return`, `return`
/// for `return undefined`, and the branch that runs for `if (true)` and `true ? a : b`.
pub fn verify(source: &str, options: &Options) -> Result<(), String> {
    let (minified, unused) = minify_report(source, options)?;
    let syntax = options.syntax;
    let mut a = parser::parse(source, ParseOptions::new(true).as_sloppy(options.sloppy)).map_err(|e| format!("original: {e}"))?;
    let b = parser::parse(&minified, ParseOptions::new(true).as_sloppy(options.sloppy)).map_err(|e| format!("minified: {e}"))?;
    let constants: Vec<(NodeId, Vec<NodeId>)> = if syntax { crate::compress::inlinable_constants(&a.ast, &a.semantic, &crate::compress::walk(&a.ast), None).into_iter().filter(|(d, _)| unused.constants.contains(d)).collect() } else { Vec::new() };
    let aliases: Vec<(NodeId, (Vec<NodeId>, crate::semantic::SymbolId))> = if syntax { crate::compress::inlinable_aliases(&a.ast, &a.semantic, &crate::compress::walk(&a.ast), None, false).into_iter().filter(|(d, _)| unused.constants.contains(d)).collect() } else { Vec::new() };
    let inlined: HashMap<NodeId, NodeId> = constants.iter().map(|(d, uses)| (*d, uses[0])).chain(aliases.iter().map(|(d, (uses, _))| (*d, uses[0]))).collect();
    let inlined_uses: HashMap<NodeId, NodeId> = constants.iter().flat_map(|(d, uses)| uses.iter().map(move |&u| (u, *d))).collect();
    // Values written where the name that held them was read.
    let mut inlined = inlined;
    let mut moved: HashMap<NodeId, NodeId> = HashMap::default();
    // A name that stands for another one, written as that one.
    for (declarator, (uses, _)) in &aliases {
        if let NodeKind::VarDeclarator { init: Some(init), .. } = a.ast[*declarator].kind {
            moved.extend(uses.iter().map(|&u| (u, init)));
        }
    }
    if syntax {
        let mut gone: crate::fxhash::FastSet<NodeId> = inlined.keys().copied().collect();
        gone.extend(unused.declarators.iter().chain(unused.statements.iter()).copied());
        for (declarator, usage) in crate::compress::movable_values(&a.ast, &a.semantic, &crate::compress::walk(&a.ast), &crate::define::Defines::default(), &gone, None) {
            let NodeKind::VarDeclarator { init: Some(init), .. } = a.ast[declarator].kind else { continue };
            inlined.insert(declarator, usage);
            moved.insert(usage, init);
        }
    }
    let mut relocated: Vec<(NodeId, NodeId, NodeId)> = Vec::new();
    // Classes written where they are created, without their names.
    let mut unnamed: crate::fxhash::FastSet<NodeId> = Default::default();
    if options.unnames_classes() {
        for (class, usage) in crate::compress::single_use_classes(&a.ast, &a.semantic, &crate::compress::walk(&a.ast), None) {
            moved.insert(usage, class);
            inlined.insert(class, usage);
            unnamed.insert(class);
        }
        unnamed.extend(crate::compress::unread_names(&a.ast, &a.semantic, &crate::compress::walk(&a.ast)).into_iter().map(|(n, _)| n));
        for (decl, value, usage) in crate::compress::single_use_values(&a.ast, &a.semantic, &crate::compress::walk(&a.ast), None) {
            if moved.contains_key(&usage) || inlined.contains_key(&decl) {
                continue;
            }
            relocated.push((decl, value, usage));
            moved.insert(usage, value);
            if value == decl {
                inlined.insert(decl, usage);
                unnamed.insert(decl);
            } else if let NodeKind::VarDecl { decls, .. } = a.ast[decl].kind {
                inlined.insert(a.ast.list(decls)[0], usage);
            }
        }
    }
    // Calls written as their value: the call stands for the value, and a parameter for the argument.
    let collapsible: HashMap<NodeId, crate::compress::Collapse> = if syntax { {
        let tree = crate::compress::walk(&a.ast);
        crate::compress::collapsible_calls(&crate::compress::Locals::new(&a.ast, &a.semantic, &tree, None), &relocated)
    }.into_iter().map(|c| (c.call, c)).collect() } else { HashMap::default() };
    let mut arguments: HashMap<NodeId, NodeId> = HashMap::default();
    let mut missing: crate::fxhash::FastSet<NodeId> = Default::default();
    // A function that is given nothing: neither it nor the call has any of that left.
    for c in collapsible.values().filter(|c| c.body && unused.collapsed.contains(&c.call)) {
        let NodeKind::Call { callee, .. } = a.ast[c.call].kind else { continue };
        let function = inlined.iter().find(|&(_, &usage)| usage == callee).map_or(callee, |(&decl, _)| decl);
        if let NodeKind::Function { params, .. } = &mut a.ast.node_mut(function).kind {
            *params = Default::default();
        }
        if let NodeKind::Call { args, .. } = &mut a.ast.node_mut(c.call).kind {
            *args = Default::default();
        }
        arguments.extend(c.uses.iter().chain(&c.values).copied());
        missing.extend(c.missing.iter().copied());
    }
    // A call that is a statement of its own and is written as `a, b`: its parts are joined with the statements around it. And one that is written as
    // `a || b` or `a && b`: that is part of the conditions around it.
    let parent = if collapsible.is_empty() { Vec::new() } else { crate::compress::walk(&a.ast).parent };
    for c in collapsible.values().filter(|c| !c.body && unused.collapsed.contains(&c.call)) {
        // The value may be such a call too.
        let mut chain = vec![c];
        while let Some(next) = collapsible.get(&chain[chain.len() - 1].value).filter(|c| !c.body && unused.collapsed.contains(&c.call)) {
            chain.push(next);
        }
        let value = chain[chain.len() - 1].value;
        let statement = parent[c.call.index()].filter(|&s| matches!(a.ast[s].kind, NodeKind::ExprStmt(_)));
        match (a.ast[value].kind, statement) {
            (NodeKind::Sequence(_), Some(s)) => a.ast.node_mut(s).kind = NodeKind::ExprStmt(value),
            (kind @ NodeKind::Binary { .. }, _) => a.ast.node_mut(c.call).kind = kind,
            _ => continue,
        }
        for c in chain {
            arguments.extend(c.uses.iter().chain(&c.values).copied());
            missing.extend(c.missing.iter().copied());
        }
    }
    let no_inlined: HashMap<NodeId, NodeId> = HashMap::default();
    // What decides a condition in the original: the values that names inside a function have; in the result, only what is written.
    let da = if syntax { crate::define::Defines::default().with_idents(std::sync::Arc::new(crate::compress::local_values(&a.ast, &a.semantic, &crate::compress::walk(&a.ast)))).with_builtins(!options.legacy) } else { crate::define::Defines::default() };
    let db = crate::define::Defines::default().with_builtins(syntax && !options.legacy);
    // (Before what is moved or left out is taken from the lists: the parts of it are compared where they are written.)
    let double_nots: HashMap<NodeId, NodeId> = if syntax {
        let tree = crate::compress::walk(&a.ast);
        tree.order.iter().filter_map(|&n| Some((n, crate::compress::double_not(&a.ast, &tree.parent, n)?))).collect()
    } else {
        HashMap::default()
    };
    if syntax {
        drop_silent_else(source, &mut a);
        drop_unreachable(&mut a, &da);
        drop_idle(&mut a, &da);
    }
    // What is not written is not compared: the statements that moved or that nothing reads are not in the lists either.
    if syntax {
        a.ast.drop_statements(&|ast, s| {
            inlined.contains_key(&s) || unused.statements.contains(&s) || matches!(ast[s].kind, NodeKind::VarDecl { decls, .. } if ast.list(decls).iter().all(|d| inlined.contains_key(d) || unused.declarators.contains(d)))
        });
    }
    let no_unused = crate::compress::Unused::default();
    let mut forward: HashMap<SymbolId, SymbolId> = HashMap::default();
    let mut backward: HashMap<SymbolId, SymbolId> = HashMap::default();
    let mut private_forward: HashMap<&str, &str> = HashMap::default();
    let mut private_backward: HashMap<&str, &str> = HashMap::default();
    // The block of the arrow function that `n` calls with nothing, as a statement, a `return` or a value: it may be written there itself.
    let called_block = |ast: &Ast, n: NodeId| {
        let call = match ast[n].kind {
            NodeKind::Return(Some(e)) | NodeKind::ExprStmt(e) => e,
            _ => n,
        };
        let NodeKind::Call { callee, args } = ast[call].kind else { return None };
        match ast[moved.get(&callee).copied().unwrap_or(callee)].kind {
            NodeKind::Function { params, body, .. } if args.is_empty() && params.is_empty() && matches!(ast[body].kind, NodeKind::Block(_)) => Some(body),
            _ => None,
        }
    };
    let is_double_not = |ast: &Ast, n: NodeId| {
        let not = |n: NodeId| match ast[n].kind {
            NodeKind::Unary { op: crate::ast::UnaryOp::Not, arg } => Some(arg),
            _ => None,
        };
        not(n).and_then(not).is_some()
    };
    let mut stack = vec![(Side::node(a.ast.root), Side::node(b.ast.root))];
    'pairs: while let Some((mut sx, sy)) = stack.pop() {
        let ny = &b.ast[sy.id];
        if syntax && sx.declarators.is_none() {
            // Reduce the original to what the minifier leaves of it.
            loop {
                let nx = &a.ast[sx.id];
                match nx.kind {
                    NodeKind::Return(Some(_)) | NodeKind::ExprStmt(_) | NodeKind::Call { .. } if matches!(ny.kind, NodeKind::Block(_)) && called_block(&a.ast, sx.id).is_some() => {
                        // In two pairs of braces where a name of it is a parameter's too.
                        if let (NodeKind::Block(list), true) = (ny.kind, matches!(nx.kind, NodeKind::Call { .. })) {
                            if let [only] = *b.ast.list(list) {
                                if matches!(b.ast[only].kind, NodeKind::Block(_)) {
                                    stack.push((sx, Side::node(only)));
                                    continue 'pairs;
                                }
                            }
                        }
                        sx = Side::node(called_block(&a.ast, sx.id).expect("a block"));
                    }
                    NodeKind::If { test, cons, alt } if constant_test(&a, &da, test).is_some() && !matches!(ny.kind, NodeKind::If { test: t, .. } if constant_test(&b, &db, t).is_some()) => {
                        let v = constant_test(&a, &da, test).expect("constant");
                        match (v, alt) {
                            (true, _) => sx = Side::node(cons),
                            (false, Some(alt)) => sx = Side::node(alt),
                            (false, None) if matches!(ny.kind, NodeKind::Empty) => continue 'pairs,
                            (false, None) => return Err(format!("`if (false)` at {} is not an empty statement in the result", nx.span.start)),
                        }
                    }
                    NodeKind::Conditional { test, cons, alt } if constant_test(&a, &da, test).is_some() && !matches!(ny.kind, NodeKind::Conditional { test: t, .. } if constant_test(&b, &db, t).is_some()) => {
                        let v = constant_test(&a, &da, test).expect("constant");
                        sx = Side::node(if v { cons } else { alt });
                    }
                    // `0 || x`, `1 && x` and `null ?? x` are written as the side that decides them.
                    NodeKind::Binary { op: op @ (crate::ast::BinOp::LogAnd | crate::ast::BinOp::LogOr | crate::ast::BinOp::Nullish), left, right }
                        if da.fold(&a.ast, &a.semantic, left).is_some() && (da.fold(&a.ast, &a.semantic, sx.id).is_none() || db.fold(&b.ast, &b.semantic, sy.id).is_none()) && !matches!(ny.kind, NodeKind::Binary { op: o2, left: l2, .. } if o2 == op && db.fold(&b.ast, &b.semantic, l2).is_some()) =>
                    {
                        let v = da.fold(&a.ast, &a.semantic, left).expect("constant");
                        let takes_right = match op {
                            crate::ast::BinOp::LogAnd => v.truthy(),
                            crate::ast::BinOp::LogOr => !v.truthy(),
                            _ => matches!(v, crate::define::Const::Null | crate::define::Const::Undefined),
                        };
                        sx = Side::node(if takes_right { right } else { left });
                    }
                    NodeKind::Block(list) if !matches!(ny.kind, NodeKind::Block(_)) && a.ast.list(list).len() == 1 => sx = Side::node(a.ast.list(list)[0]),
                    // `!!a` where only its being true or not is asked.
                    NodeKind::Unary { .. } if double_nots.contains_key(&sx.id) && !is_double_not(&b.ast, sy.id) => sx = Side::node(double_nots[&sx.id]),
                    NodeKind::Ident(_) if moved.contains_key(&sx.id) => sx = Side::node(moved[&sx.id]),
                    // A parameter that the call gives nothing.
                    NodeKind::Ident(_) if missing.contains(&sx.id) => match ny.kind {
                        NodeKind::Unary { op: crate::ast::UnaryOp::Void, arg } if matches!(b.ast[arg].kind, NodeKind::Num(_)) => continue 'pairs,
                        _ => return Err(format!("the parameter at {} is not `void 0` in the result", nx.span.start)),
                    },
                    NodeKind::Ident(_) if arguments.contains_key(&sx.id) => sx = Side::node(arguments[&sx.id]),
                    NodeKind::Call { .. } if collapsible.get(&sx.id).is_some_and(|c| !c.body) && unused.collapsed.contains(&sx.id) => {
                        let c = &collapsible[&sx.id];
                        arguments.extend(c.uses.iter().chain(&c.values).copied());
                        missing.extend(c.missing.iter().copied());
                        sx = Side::node(c.value);
                    }
                    _ => break,
                }
            }
        }
        let (x, y) = (sx.id, sy.id);
        let (nx, ny) = (&a.ast[x], &b.ast[y]);
        if syntax && sx.declarators.is_none() && sy.declarators.is_none() {
            let rewritten = match (&nx.kind, &ny.kind) {
                (NodeKind::Bool(v), _) => truth(&b.ast, y) == Some(*v) && matches!(ny.kind, NodeKind::Unary { .. }),
                // A name written as the literal it was declared with, where it is read.
                (NodeKind::Ident(_), NodeKind::Num(_) | NodeKind::Str(_)) if inlined_uses.contains_key(&x) => {
                    let NodeKind::VarDeclarator { init: Some(init), .. } = a.ast[inlined_uses[&x]].kind else { unreachable!() };
                    match (a.ast[init].kind, ny.kind) {
                        (NodeKind::Num(na), NodeKind::Num(nb)) => na.get().to_bits() == nb.get().to_bits(),
                        (NodeKind::Str(sa), NodeKind::Str(sb)) => a.ast.atom(sa) == b.ast.atom(sb),
                        _ => false,
                    }
                }
                (NodeKind::Ident(_), _) => (is_undefined(&a, x) && is_void_zero(&b.ast, y)) || (is_global_infinity(&a, x) && is_one_over_zero(&b.ast, y)),
                (NodeKind::Str(sa), NodeKind::PropName(pb)) => a.ast.atom(*sa) == b.ast.atom(*pb),
                // The same text in the quote that needs the fewest escapes.
                (NodeKind::Str(sa), NodeKind::Str(sb)) => a.ast.atom(*sa) == b.ast.atom(*sb),
                // A string written as a template with nothing in it to fill in: the same text.
                (NodeKind::Str(sa), NodeKind::Template { quasis, exprs }) => {
                    b.ast.list(*exprs).is_empty()
                        && matches!(b.ast.list(*quasis), [q] if matches!(b.ast[*q].kind, NodeKind::TemplateElement { cooked: Some(c), .. } if b.ast.atom(c) == a.ast.atom(*sa)))
                }
                (NodeKind::Num(na), NodeKind::Num(nb)) => na.get().to_bits() == nb.get().to_bits(),
                // An expression of constants written as the value it has.
                (NodeKind::Binary { .. } | NodeKind::Unary { .. } | NodeKind::Template { .. } | NodeKind::Conditional { .. }, _) => {
                    matches!((da.fold(&a.ast, &a.semantic, x), db.fold(&b.ast, &b.semantic, y)), (Some(left), Some(right)) if left == right)
                }
                _ => false,
            };
            if rewritten {
                continue;
            }
            // `if` written as an expression statement, `typeof x === "undefined"` as `typeof x > "u"`, `while (true)` as `for (;;)`.
            // `if (a) {} else {}` is `a`: an expression statement, a part of a sequence, or the end of a conditional.
            if let NodeKind::If { test, cons, alt } = nx.kind {
                if empty_if(&a, &da, cons, alt) && !matches!(ny.kind, NodeKind::Block(_) | NodeKind::If { .. } | NodeKind::Return(_) | NodeKind::Throw(_) | NodeKind::Empty) {
                    let target = match ny.kind {
                        NodeKind::ExprStmt(e) => e,
                        _ => y,
                    };
                    // Comparing with a literal tells nothing when the result is not used.
                    let value = crate::compress::strict_comparison_with_literal(&a.ast, test).map_or(test, |(left, _)| left);
                    stack.push((Side::node(value), Side::node(target)));
                    continue;
                }
            }
            // Constants of a template that are part of its text.
            if let (NodeKind::Template { quasis: qa, exprs: ea }, NodeKind::Template { quasis: qb, exprs: eb }) = (&nx.kind, &ny.kind) {
                if qa.len() != qb.len() {
                    // A constant that is still read by its name is in the text of neither.
                    let named = db.clone().with_idents(std::sync::Arc::new(crate::compress::local_values(&b.ast, &b.semantic, &crate::compress::walk(&b.ast))));
                    let ((ta, ea), (tb, eb)) = (joined_template(&a, &da, *qa, *ea), joined_template(&b, &named, *qb, *eb));
                    if ta != tb || ea.len() != eb.len() {
                        return Err(format!("the template at {} has another text: {ta:?} became {tb:?}", nx.span.start));
                    }
                    stack.extend(ea.into_iter().zip(eb).map(|(x, y)| (Side::node(x), Side::node(y))));
                    continue;
                }
            }
            // `!(a === b)` is `a !== b`.
            if let (Some((arg, inverse, _)), NodeKind::Binary { op, left, right }) = (crate::compress::negated_equality(&a.ast, x), &ny.kind) {
                if let (true, NodeKind::Binary { left: from, right: to, .. }) = (*op == inverse, a.ast[arg].kind) {
                    stack.push((Side::node(from), Side::node(*left)));
                    stack.push((Side::node(to), Side::node(*right)));
                    continue;
                }
            }
            // `a ? a : b` is `a || b`, and `a ? b : a` is `a && b`.
            if let (NodeKind::Conditional { test, cons, alt }, NodeKind::Binary { op, left, right }) = (&nx.kind, &ny.kind) {
                let same = |e: NodeId| matches!((a.ast[*test].kind, a.ast[e].kind), (NodeKind::Ident(_), NodeKind::Ident(_))) && crate::compress::same_declared(&a.semantic, *test, e);
                let other = match op {
                    crate::ast::BinOp::LogOr if same(*cons) => Some(*alt),
                    crate::ast::BinOp::LogAnd if same(*alt) => Some(*cons),
                    _ => None,
                };
                if let Some(other) = other {
                    stack.push((Side::node(*test), Side::node(*left)));
                    stack.push((Side::node(other), Side::node(*right)));
                    continue;
                }
            }
            // `!a ? b : c` is `a ? c : b`.
            if let (NodeKind::Conditional { test, cons, alt }, NodeKind::Conditional { test: t2, cons: c2, alt: a2 }) = (&nx.kind, &ny.kind) {
                if let (Some(arg), false) = (crate::compress::opposite(&a.ast, *test), double_nots.contains_key(test)) {
                    if crate::compress::opposite(&b.ast, *t2).is_none() {
                        stack.push((Side::node(arg), Side::node(*t2)));
                        stack.push((Side::node(*cons), Side::node(*a2)));
                        stack.push((Side::node(*alt), Side::node(*c2)));
                        continue;
                    }
                }
            }
            // `c ? false : y` is `!c && y`, and `c ? y : true` is `!c || y`.
            if let (NodeKind::Conditional { test, cons, alt }, NodeKind::Binary { op, left, right }) = (&nx.kind, &ny.kind) {
                let literal = |e: NodeId| match a.ast[e].kind {
                    NodeKind::Bool(v) => Some(v),
                    NodeKind::Unary { op: crate::ast::UnaryOp::Not, arg } => match a.ast[arg].kind {
                        NodeKind::Num(n) if n.get() == 1.0 => Some(false),
                        NodeKind::Num(n) if n.get() == 0.0 => Some(true),
                        _ => None,
                    },
                    _ => None,
                };
                if let NodeKind::Unary { op: crate::ast::UnaryOp::Not, arg } = b.ast[*left].kind {
                    let other = match op {
                        crate::ast::BinOp::LogAnd if literal(*cons) == Some(false) => Some(*alt),
                        crate::ast::BinOp::LogOr if literal(*alt) == Some(true) => Some(*cons),
                        _ => None,
                    };
                    if let Some(other) = other {
                        stack.push((Side::node(*test), Side::node(arg)));
                        stack.push((Side::node(other), Side::node(*right)));
                        continue;
                    }
                }
            }
            // The expression an `if` became: the one of an expression statement, or a part of a sequence (an `if` joined to the statements around it).
            let if_target = match ny.kind {
                NodeKind::ExprStmt(e) => Some(e),
                NodeKind::Binary { op: crate::ast::BinOp::LogAnd | crate::ast::BinOp::LogOr, .. } | NodeKind::Conditional { .. } => Some(y),
                _ => None,
            };
            // `if (!a) a = b;` as `a ||= b;`.
            let own = match ny.kind {
                NodeKind::ExprStmt(e) => e,
                _ => y,
            };
            if let (NodeKind::If { test, cons, alt: None }, NodeKind::Assign { op: crate::ast::AssignOp::Op(op @ (crate::ast::BinOp::LogOr | crate::ast::BinOp::LogAnd)), target, value }) = (&nx.kind, &b.ast[own].kind) {
                let operand = match a.ast[*test].kind {
                    NodeKind::Unary { op: crate::ast::UnaryOp::Not, arg } if *op == crate::ast::BinOp::LogOr => Some(arg),
                    _ if *op == crate::ast::BinOp::LogAnd => Some(*test),
                    _ => None,
                };
                let mut body = *cons;
                while let NodeKind::Block(list) = a.ast[body].kind {
                    let [only] = *a.ast.list(list) else { break };
                    body = only;
                }
                if let (Some(operand), NodeKind::ExprStmt(e)) = (operand, a.ast[body].kind) {
                    if let NodeKind::Assign { op: crate::ast::AssignOp::Assign, target: from, value: given } = a.ast[e].kind {
                        if !options.old_assign && crate::compress::same_place(&a.ast, &a.semantic, operand, from, &|_| true) {
                            stack.push((Side::node(operand), Side::node(*target)));
                            stack.push((Side::node(given), Side::node(*value)));
                            continue;
                        }
                    }
                }
            }
            match (&nx.kind, &ny.kind) {
                (NodeKind::If { test, cons, alt }, _) if if_target.is_some() => match (&b.ast[if_target.expect("a target")].kind, alt) {
                    (NodeKind::Binary { op: crate::ast::BinOp::LogAnd, left, right }, None) => {
                        if let Some(body) = sequence_of(&a, &b, &da, *cons, *right) {
                            stack.push((Side::node(*test), Side::node(*left)));
                            stack.extend(body.into_iter().map(|(x, y)| (Side::node(x), Side::node(y))));
                            continue;
                        }
                    }
                    (NodeKind::Binary { op: crate::ast::BinOp::LogOr, left, right }, None) => {
                        if let (Some(body), Some(arg)) = (sequence_of(&a, &b, &da, *cons, *right), crate::compress::opposite(&a.ast, *test)) {
                            stack.push((Side::node(arg), Side::node(*left)));
                            stack.extend(body.into_iter().map(|(x, y)| (Side::node(x), Side::node(y))));
                            continue;
                        }
                    }
                    (NodeKind::Conditional { test: ct, cons: cc, alt: ca_ }, Some(alt)) => {
                        // A body of several expression statements is a sequence in parentheses, and an `else if` the last branch: `a?b:c?d:e`.
                        if let (Some(c), Some(e)) = (sequence_of(&a, &b, &da, *cons, *cc), sequence_of(&a, &b, &da, *alt, *ca_)) {
                            stack.push((Side::node(*test), Side::node(*ct)));
                            stack.extend(c.into_iter().chain(e).map(|(x, y)| (Side::node(x), Side::node(y))));
                            continue;
                        }
                    }
                    _ => {}
                },
                // `a === null || a === void 0` as `a == null`.
                (NodeKind::Binary { op: crate::ast::BinOp::LogOr | crate::ast::BinOp::LogAnd, .. }, NodeKind::Binary { op: crate::ast::BinOp::Eq | crate::ast::BinOp::Ne, left: lb, right: rb })
                    if crate::compress::nullish_pair(&a.ast, &a.semantic, x).is_some() && (matches!(b.ast[*rb].kind, NodeKind::Null) || matches!(b.ast[*lb].kind, NodeKind::Null)) =>
                {
                    let pair = crate::compress::nullish_pair(&a.ast, &a.semantic, x).expect("a pair");
                    let name = if matches!(b.ast[*rb].kind, NodeKind::Null) { *lb } else { *rb };
                    stack.push((Side::node(pair.operand), Side::node(name)));
                    continue;
                }
                // `a == null ? void 0 : a.b` as `a?.b`: the same links after the name, of which the first one is optional.
                (NodeKind::Conditional { cons, alt, .. }, NodeKind::Chain(inner))
                    if syntax && !options.old_null && crate::compress::null_form(&a.ast, &a.semantic, x).is_some_and(|f| f.link.is_some()) =>
                {
                    let form = crate::compress::null_form(&a.ast, &a.semantic, x).expect("a form");
                    let mut from = if form.null_first { *alt } else { *cons };
                    if let NodeKind::Chain(inside) = a.ast[from].kind {
                        from = inside;
                    }
                    let (mut to, mut same) = (*inner, true);
                    let shape = flags::COMPUTED;
                    while same {
                        let (p, q) = match (a.ast[from].kind, b.ast[to].kind) {
                            (NodeKind::Member { object, prop }, NodeKind::Member { object: ob, prop: pb }) => {
                                stack.push((Side::node(prop), Side::node(pb)));
                                (object, ob)
                            }
                            (NodeKind::Call { callee, args }, NodeKind::Call { callee: cb, args: ab }) => {
                                let (args, ab) = (a.ast.list(args), b.ast.list(ab));
                                same = args.len() == ab.len();
                                stack.extend(args.iter().zip(ab).map(|(&p, &q)| (Side::node(p), Side::node(q))));
                                (callee, cb)
                            }
                            _ => {
                                same = false;
                                break;
                            }
                        };
                        let first = Some(p) == form.link;
                        same &= a.ast[from].has(shape) == b.ast[to].has(shape) && b.ast[to].has(flags::OPTIONAL) == (first || a.ast[from].has(flags::OPTIONAL));
                        (from, to) = (p, q);
                        if first {
                            break;
                        }
                    }
                    if same {
                        stack.push((Side::node(form.operand), Side::node(to)));
                        continue;
                    }
                }
                // `a != null ? a : b` as `a ?? b`.
                (NodeKind::Conditional { .. }, NodeKind::Binary { op: crate::ast::BinOp::Nullish, left, right })
                    if syntax && !options.old_null && crate::compress::null_form(&a.ast, &a.semantic, x).is_some_and(|f| f.other.is_some()) =>
                {
                    let form = crate::compress::null_form(&a.ast, &a.semantic, x).expect("a form");
                    stack.push((Side::node(form.operand), Side::node(*left)));
                    stack.push((Side::node(form.other.expect("a value")), Side::node(*right)));
                    continue;
                }
                // `(a & 16) === 0` as `!(a & 16)`, and `(a & 16) !== 0` as `a & 16`.
                (NodeKind::Binary { .. }, NodeKind::Unary { op: crate::ast::UnaryOp::Not, arg }) if crate::compress::bit_zero_test(&a.ast, x).is_some_and(|t| t.2) => {
                    let (operand, ..) = crate::compress::bit_zero_test(&a.ast, x).expect("a test");
                    stack.push((Side::node(operand), Side::node(*arg)));
                    continue;
                }
                (NodeKind::Binary { .. }, NodeKind::Binary { op: ob @ (crate::ast::BinOp::BitAnd | crate::ast::BinOp::BitOr | crate::ast::BinOp::BitXor), .. })
                    if crate::compress::bit_zero_test(&a.ast, x).is_some_and(|t| !t.2 && matches!(a.ast[t.0].kind, NodeKind::Binary { op, .. } if op == *ob)) =>
                {
                    let (operand, ..) = crate::compress::bit_zero_test(&a.ast, x).expect("a test");
                    stack.push((Side::node(operand), sy));
                    continue;
                }
                // `a || (a = b)` as `a ||= b`.
                (NodeKind::Binary { op, left, .. }, NodeKind::Assign { op: crate::ast::AssignOp::Op(ob), target, value }) if op == ob && !options.old_assign && crate::compress::assigns_itself(&a.ast, &a.semantic, x, &|_| true).is_some() => {
                    stack.push((Side::node(*left), Side::node(*target)));
                    stack.push((Side::node(crate::compress::assigns_itself(&a.ast, &a.semantic, x, &|_| true).expect("a value")), Side::node(*value)));
                    continue;
                }
                // `x + "a" + "b"` as `x + "ab"`: the same text after the same sum.
                (NodeKind::Binary { op: crate::ast::BinOp::Add, .. }, NodeKind::Binary { op: crate::ast::BinOp::Add, .. })
                    if syntax && string_tail(&a, &da, x, &inlined_uses).is_some_and(|(head, text, parts)| parts > 1 && string_tail(&b, &db, y, &no_inlined).is_some_and(|(before, other, _)| other == text && before.is_some() == head.is_some())) =>
                {
                    let (from, to) = (string_tail(&a, &da, x, &inlined_uses).expect("a string"), string_tail(&b, &db, y, &no_inlined).expect("a string"));
                    if let (Some(from), Some(to)) = (from.0, to.0) {
                        stack.push((Side::node(from), Side::node(to)));
                    }
                    continue;
                }
                (NodeKind::Binary { op, left, right }, NodeKind::Binary { op: ob, left: lb, right: rb }) => {
                    use crate::ast::BinOp::*;
                    // `typeof a === "string"` as `"string" == typeof a`, and `typeof a === "undefined"` as `"u" < typeof a`.
                    let is_typeof = |ast: &Ast, n: NodeId| matches!(ast[n].kind, NodeKind::Unary { op: crate::ast::UnaryOp::Typeof, .. });
                    if let (true, true, NodeKind::Str(from), NodeKind::Str(to)) = (is_typeof(&a.ast, *left), is_typeof(&b.ast, *rb), a.ast[*right].kind, b.ast[*lb].kind) {
                        let (from, to) = (a.ast.atom(from), b.ast.atom(to));
                        let same = from == to && matches!((op, ob), (StrictEq | Eq, StrictEq | Eq) | (StrictNe | Ne, StrictNe | Ne));
                        let undefined = from == "undefined" && to == "u" && matches!((op, ob), (StrictEq | Eq, Lt) | (StrictNe | Ne, Gt));
                        if same || undefined {
                            stack.push((Side::node(*left), Side::node(*rb)));
                            continue;
                        }
                    }
                    let is_undefined_text = matches!(a.ast[*right].kind, NodeKind::Str(t) if a.ast.atom(t) == "undefined") && matches!(b.ast[*rb].kind, NodeKind::Str(t) if b.ast.atom(t) == "u");
                    if is_undefined_text && matches!(a.ast[*left].kind, NodeKind::Unary { op: crate::ast::UnaryOp::Typeof, .. }) && matches!((op, ob), (StrictEq | Eq, Gt) | (StrictNe | Ne, Lt)) {
                        stack.push((Side::node(*left), Side::node(*lb)));
                        continue;
                    }
                }
                // `{ var a; var b; }` as `var a, b;`.
                (NodeKind::Block(_), NodeKind::VarDecl { kind: crate::ast::VarKind::Var, .. }) => {
                    if let [only] = &children(&a, &sx, syntax, true, options.legacy, &inlined, &unused, &da)[..] {
                        if only.declarators.is_some() || matches!(a.ast[only.id].kind, NodeKind::VarDecl { .. }) {
                            stack.push((only.clone(), sy));
                            continue;
                        }
                    }
                }
                // `{ a(); b(); }` as `a(), b();`, and `{ a(); return b; }` as `return a(), b;` (`throw` too): the statements are the parts of a sequence.
                (NodeKind::Block(list), NodeKind::ExprStmt(ey))
                    if matches!(a.ast.list(*list).first().map(|&f| &a.ast[f].kind), Some(NodeKind::If { alt: None, .. })) && {
                        let items = a.ast.list(*list);
                        matches!(a.ast[items[0]].kind, NodeKind::If { test, cons, .. } if guard_pairs(&a, &b, test, cons, &items[1..], *ey).is_some())
                    } =>
                {
                    let items = a.ast.list(*list);
                    if let NodeKind::If { test, cons, .. } = a.ast[items[0]].kind {
                        for (p, q) in guard_pairs(&a, &b, test, cons, &items[1..], *ey).expect("a guard") {
                            stack.push((Side::node(p), Side::node(q)));
                        }
                    }
                    continue;
                }
                // `{ if (a) return b; return c; }` as `return a ? b : c;`: the guards and the return that follows them are the parts of the conditional.
                (NodeKind::Block(list), NodeKind::Return(Some(ey)))
                    if matches!(a.ast.list(*list).first().map(|&f| &a.ast[f].kind), Some(NodeKind::If { .. }))
                        && matches!(b.ast[*ey].kind, NodeKind::Conditional { .. })
                        && {
                            let sides: Vec<Side> = a.ast.list(*list).iter().map(|&s| Side::node(s)).collect();
                            join_returns_model(&a, &b, &sides, 0, *ey).is_some_and(|(_, extra)| extra + 1 == sides.len())
                        } =>
                {
                    let sides: Vec<Side> = a.ast.list(*list).iter().map(|&s| Side::node(s)).collect();
                    let (pairs, _) = join_returns_model(&a, &b, &sides, 0, *ey).expect("joined returns");
                    stack.extend(pairs);
                    continue;
                }
                (NodeKind::Block(list), NodeKind::ExprStmt(_) | NodeKind::Return(Some(_)) | NodeKind::Throw(_)) if a.ast.list(*list).len() > 1 => {
                    let joined = match ny.kind {
                        NodeKind::ExprStmt(e) | NodeKind::Return(Some(e)) | NodeKind::Throw(e) => e,
                        _ => unreachable!(),
                    };
                    let mut from = Vec::new();
                    let items = a.ast.list(*list);
                    for (i, &s) in items.iter().enumerate() {
                        let last = i + 1 == items.len();
                        match (&a.ast[s].kind, &ny.kind) {
                            (NodeKind::ExprStmt(e), _) if !a.ast[s].has(flags::DIRECTIVE) => flatten_sequence(&a.ast, *e, &mut from),
                            // An `if` that is an expression of its own is one part of the sequence.
                            (NodeKind::If { .. }, _) if !last || matches!(ny.kind, NodeKind::ExprStmt(_)) => from.push(s),
                            (NodeKind::Return(Some(e)), NodeKind::Return(_)) if last => flatten_sequence(&a.ast, *e, &mut from),
                            (NodeKind::Throw(e), NodeKind::Throw(_)) if last => flatten_sequence(&a.ast, *e, &mut from),
                            _ => return Err(format!("block at {} became {:?}", nx.span.start, ny.kind)),
                        }
                    }
                    let mut to = Vec::new();
                    flatten_sequence(&b.ast, joined, &mut to);
                    if from.len() != to.len() {
                        return Err(format!("block at {} has {} parts in its sequence, then {}", nx.span.start, from.len(), to.len()));
                    }
                    for (x, y) in from.into_iter().zip(to) {
                        stack.push((Side::node(x), Side::node(y)));
                    }
                    continue;
                }
                // `if (c) return a; else return b;` that stands alone (the body of an `else`) written as `return c ? a : b;`, and an `else if` that is
                // joined the same way is the conditional in its place.
                (NodeKind::If { alt: Some(_), .. }, NodeKind::Return(Some(joined))) => {
                    fn pairs(a: &parser::Parsed, b: &parser::Parsed, s: NodeId, e: NodeId, out: &mut Vec<(Side, Side)>) -> bool {
                        match a.ast[s].kind {
                            NodeKind::Block(list) if matches!(a.ast.list(list), [only] if matches!(a.ast[*only].kind, NodeKind::If { .. })) => pairs(a, b, a.ast.list(list)[0], e, out),
                            NodeKind::If { test, cons, alt: Some(alt) } => match b.ast[e].kind {
                                NodeKind::Conditional { test: ct, cons: cc, alt: ca } => {
                                    out.push((Side::node(test), Side::node(ct)));
                                    pairs(a, b, cons, cc, out) && pairs(a, b, alt, ca, out)
                                }
                                _ => false,
                            },
                            _ => branch_pairs(a, b, s, e, out),
                        }
                    }
                    let mut found = Vec::new();
                    if matches!(b.ast[*joined].kind, NodeKind::Conditional { .. }) && pairs(&a, &b, x, *joined, &mut found) {
                        stack.extend(found);
                        continue;
                    }
                }
                // `Number.POSITIVE_INFINITY` as `1/0`, `Number.NEGATIVE_INFINITY` as `-1/0`, `Number.MAX_SAFE_INTEGER` and `Number.MIN_SAFE_INTEGER` as their digits.
                (NodeKind::Member { .. }, NodeKind::Binary { op: crate::ast::BinOp::Div, left, right })
                    if matches!(b.ast[*right].kind, NodeKind::Num(v) if v.get() == 0.0)
                        && ((is_global_number_member(&a, x, "POSITIVE_INFINITY") && matches!(b.ast[*left].kind, NodeKind::Num(v) if v.get() == 1.0))
                            || (is_global_number_member(&a, x, "NEGATIVE_INFINITY")
                                && matches!(b.ast[*left].kind, NodeKind::Unary { op: crate::ast::UnaryOp::Neg, arg: one } if matches!(b.ast[one].kind, NodeKind::Num(v) if v.get() == 1.0)))) =>
                {
                    continue;
                }
                (NodeKind::Member { .. }, NodeKind::Num(v)) if v.get() == 9007199254740991.0 && is_global_number_member(&a, x, "MAX_SAFE_INTEGER") => {
                    continue;
                }
                (NodeKind::Member { .. }, NodeKind::Unary { op: crate::ast::UnaryOp::Neg, arg })
                    if is_global_number_member(&a, x, "MIN_SAFE_INTEGER") && matches!(b.ast[*arg].kind, NodeKind::Num(v) if v.get() == 9007199254740991.0) =>
                {
                    continue;
                }
                // `-Infinity` as `-1/0`: the sign goes with the one.
                (NodeKind::Unary { op, arg }, NodeKind::Binary { op: crate::ast::BinOp::Div, left, right })
                    if matches!(op, crate::ast::UnaryOp::Neg | crate::ast::UnaryOp::Pos)
                        && is_global_infinity(&a, *arg)
                        && matches!(b.ast[*left].kind, NodeKind::Unary { op: o2, arg: one } if o2 == *op && matches!(b.ast[one].kind, NodeKind::Num(v) if v.get() == 1.0))
                        && matches!(b.ast[*right].kind, NodeKind::Num(v) if v.get() == 0.0) =>
                {
                    continue;
                }
                // `(a => {})(g(), h())` as a statement is `g(), h()`: the function does nothing, the arguments still run.
                (NodeKind::Call { callee, args }, _)
                    if empty_function_call_arguments(&a, *callee, *args).is_some()
                        && !matches!(ny.kind, NodeKind::Call { callee: c, .. } if matches!(b.ast[c].kind, NodeKind::Function { .. })) =>
                {
                    let list = a.ast.list(*args);
                    match (&ny.kind, list.len()) {
                        (_, 1) => stack.push((Side::node(list[0]), Side::node(y))),
                        (NodeKind::Sequence(items), n) if b.ast.list(*items).len() == n => {
                            stack.extend(list.iter().zip(b.ast.list(*items)).map(|(&p, &q)| (Side::node(p), Side::node(q))));
                        }
                        _ => return Err(format!("shape differs at {}: {:?} vs {:?}", nx.span.start, nx.kind, ny.kind)),
                    }
                    continue;
                }
                // `new Error(m)` as `Error(m)`.
                (NodeKind::New { callee: c1, args: a1 }, NodeKind::Call { callee: c2, args: a2 }) if crate::compress::builtin_callable_without_new(&a.ast, &a.semantic, *c1, a.ast.list(*a1)) && a.ast.list(*a1).len() == b.ast.list(*a2).len() => {
                    stack.push((Side::node(*c1), Side::node(*c2)));
                    stack.extend(a.ast.list(*a1).iter().zip(b.ast.list(*a2)).map(|(&x, &y)| (Side::node(x), Side::node(y))));
                    continue;
                }
                (NodeKind::While { test, body }, NodeKind::For { init: None, test: None, update: None, body: bb }) if matches!(a.ast[*test].kind, NodeKind::Bool(true)) => {
                    stack.push((Side::node(*body), Side::node(*bb)));
                    continue;
                }
                _ => {}
            }
        }
        // A shorthand `{__proto__}` that was renamed is written with a computed key, which is a string there.
        if let (NodeKind::PropName(na), NodeKind::Str(nb)) = (nx.kind, ny.kind) {
            if a.ast.atom(na) == "__proto__" && b.ast.atom(nb) == "__proto__" && !source[nx.span.end as usize..].trim_start().starts_with(':') && minified[..ny.span.start as usize].ends_with('[') {
                continue;
            }
        }
        if std::mem::discriminant(&nx.kind) != std::mem::discriminant(&ny.kind) {
            return Err(format!("shape differs at {}: {:?} vs {:?}", nx.span.start, nx.kind, ny.kind));
        }
        match nx.kind {
            NodeKind::Ident(na) | NodeKind::BindingIdent(na) => {
                let (NodeKind::Ident(nb) | NodeKind::BindingIdent(nb)) = ny.kind else { unreachable!() };
                match (a.semantic.symbol_of(x), b.semantic.symbol_of(y)) {
                    (None, None) => {
                        if a.ast.atom(na) != b.ast.atom(nb) {
                            return Err(format!("global `{}` became `{}`", a.ast.atom(na), b.ast.atom(nb)));
                        }
                    }
                    (Some(sa), Some(sb)) => {
                        if *forward.entry(sa).or_insert(sb) != sb || *backward.entry(sb).or_insert(sa) != sa {
                            return Err(format!("`{}` at {} no longer denotes the same binding (now `{}`)", a.ast.atom(na), nx.span.start, b.ast.atom(nb)));
                        }
                    }
                    _ => return Err(format!("`{}` at {} lost or gained a binding", a.ast.atom(na), nx.span.start)),
                }
            }
            NodeKind::ExportSpecifier { exported, .. } => {
                let NodeKind::ExportSpecifier { exported: eb, .. } = ny.kind else { unreachable!() };
                if a.ast.atom(exported) != b.ast.atom(eb) {
                    return Err(format!("export name `{}` became `{}`", a.ast.atom(exported), b.ast.atom(eb)));
                }
            }
            NodeKind::ImportSpecifier { imported, .. } => {
                let NodeKind::ImportSpecifier { imported: ib, .. } = ny.kind else { unreachable!() };
                if a.ast.atom(imported) != b.ast.atom(ib) {
                    return Err(format!("import name `{}` became `{}`", a.ast.atom(imported), b.ast.atom(ib)));
                }
            }
            NodeKind::Num(na) if syntax => {
                let NodeKind::Num(nb) = ny.kind else { unreachable!() };
                if na.get().to_bits() != nb.get().to_bits() {
                    return Err(format!("number {} became {}", na.get(), nb.get()));
                }
            }
            NodeKind::PrivateName(_) if options.identifiers => {
                let (ta, tb) = (&source[nx.span.start as usize..nx.span.end as usize], &minified[ny.span.start as usize..ny.span.end as usize]);
                if private_forward.entry(ta).or_insert(tb) != &tb || private_backward.entry(tb).or_insert(ta) != &ta {
                    return Err(format!("private name `{ta}` at {} no longer denotes the same name (now `{tb}`)", nx.span.start));
                }
            }
            // A tag can read how its template is written, not only what it says.
            NodeKind::TaggedTemplate { quasi: qa, .. } => {
                let NodeKind::TaggedTemplate { quasi: qb, .. } = ny.kind else { unreachable!() };
                if let (NodeKind::Template { quasis: la, .. }, NodeKind::Template { quasis: lb, .. }) = (a.ast[qa].kind, b.ast[qb].kind) {
                    for (&pa, &pb) in a.ast.list(la).iter().zip(b.ast.list(lb)) {
                        if let (NodeKind::TemplateElement { raw: ra, .. }, NodeKind::TemplateElement { raw: rb, .. }) = (a.ast[pa].kind, b.ast[pb].kind) {
                            if a.ast.atom(ra) != b.ast.atom(rb) {
                                return Err(format!("the text `{}` that a tag reads became `{}`", a.ast.atom(ra), b.ast.atom(rb)));
                            }
                        }
                    }
                }
            }
            NodeKind::TemplateElement { cooked: Some(ca), .. } if options.syntax && matches!(ny.kind, NodeKind::TemplateElement { cooked: Some(_), .. }) => {
                let NodeKind::TemplateElement { cooked: Some(cb), .. } = ny.kind else { unreachable!() };
                if a.ast.atom(ca) != b.ast.atom(cb) {
                    return Err(format!("text `{}` became `{}`", a.ast.atom(ca), b.ast.atom(cb)));
                }
            }
            NodeKind::PropName(_) | NodeKind::PrivateName(_) | NodeKind::Str(_) | NodeKind::Num(_) | NodeKind::BigInt(_) | NodeKind::Regex | NodeKind::TemplateElement { .. } | NodeKind::Bool(_) => {
                let (ta, tb) = (&source[nx.span.start as usize..nx.span.end as usize], &minified[ny.span.start as usize..ny.span.end as usize]);
                if ta != tb {
                    return Err(format!("literal `{ta}` became `{tb}`"));
                }
            }
            _ => {}
        }
        let mut ca = children(&a, &sx, syntax, true, options.legacy, &inlined, &unused, &da);
        let mut cb = children(&b, &sy, syntax, false, options.legacy, &no_inlined, &no_unused, &db);
        if unnamed.contains(&x) {
            let (NodeKind::Class { name, .. } | NodeKind::Function { name, .. }) = nx.kind else { unreachable!() };
            ca.retain(|c| Some(c.id) != name);
        }
        if syntax {
            match (&nx.kind, &ny.kind) {
                // `=> { return x; }` and `=> x`.
                (NodeKind::Function { .. }, NodeKind::Function { .. }) if !nx.has(flags::EXPR_BODY) && ny.has(flags::EXPR_BODY) => {
                    if let Some(last) = ca.pop() {
                        let body = &a.ast[last.id];
                        match body.kind {
                            NodeKind::Block(list) if a.ast.list(list).len() == 1 && matches!(a.ast[a.ast.list(list)[0]].kind, NodeKind::Return(Some(_))) => {
                                let NodeKind::Return(Some(arg)) = a.ast[a.ast.list(list)[0]].kind else { unreachable!() };
                                ca.push(Side::node(arg));
                            }
                            // `{ a(); if (b) return c; return d; }` and `(a(), b ? c : d)`: the statements before the returns are parts of a sequence, and the
                            // returns are the conditional that is its last part.
                            NodeKind::Block(list) if cb.last().is_some_and(|expr| arrow_joined(&a, &b, a.ast.list(list), expr.id, &mut stack)) => {
                                cb.pop();
                            }
                            // `{ a(); return b; }` and `(a(), b)`: the statements become the parts of a sequence.
                            NodeKind::Block(list) => {
                                let Some(joined) = cb.pop() else { return Err(format!("arrow at {} lost its body", nx.span.start)) };
                                let mut from = Vec::new();
                                for &s in a.ast.list(list) {
                                    match a.ast[s].kind {
                                        NodeKind::ExprStmt(e) if !a.ast[s].has(flags::DIRECTIVE) => flatten_sequence(&a.ast, e, &mut from),
                                        NodeKind::Return(Some(e)) => flatten_sequence(&a.ast, e, &mut from),
                                        // An `if` that is an expression of its own is one part of the sequence.
                                        NodeKind::If { .. } => from.push(s),
                                        _ => return Err(format!("arrow at {} lost its block", nx.span.start)),
                                    }
                                }
                                let mut to = Vec::new();
                                flatten_sequence(&b.ast, joined.id, &mut to);
                                if from.len() != to.len() {
                                    return Err(format!("arrow at {} has {} parts in its sequence, then {}", nx.span.start, from.len(), to.len()));
                                }
                                for (x, y) in from.into_iter().zip(to) {
                                    stack.push((Side::node(x), Side::node(y)));
                                }
                            }
                            _ => return Err(format!("arrow at {} lost its block", nx.span.start)),
                        }
                    }
                }
                // `return undefined` and `return`.
                (NodeKind::Return(Some(arg)), NodeKind::Return(None)) => {
                    if !(is_undefined(&a, *arg) || is_void_zero(&a.ast, *arg)) {
                        return Err(format!("`return` at {} lost its value", nx.span.start));
                    }
                    ca.clear();
                }
                _ => {}
            }
            // Statements the minifier removed: `if (false) ...;` without an `else`.
            let mut aligned = Vec::with_capacity(ca.len());
            let mut j = 0;
            let in_list = matches!(nx.kind, NodeKind::Program(_) | NodeKind::Block(_) | NodeKind::StaticBlock(_) | NodeKind::Case { .. });
            let mut i = 0;
            while i < ca.len() {
                let mut item = ca[i].clone();
                i += 1;
                // A `var` that is a `let` in the result (see `called_body`) is one run there with the `let`s next to it.
                if let (Some(declarators), Some(Some(run)), true) = (&mut item.declarators, cb.get(j).map(|other| other.declarators.as_ref()), in_list) {
                    while declarators.len() < run.len() && ca.get(i).is_some_and(|next| next.declarators.is_some()) {
                        declarators.extend(ca.remove(i).declarators.expect("declarators"));
                    }
                }
                let removable = item.declarators.is_none() && removable(&a, &da, item.id);
                if removable && in_list {
                    continue;
                }
                // `return a ? b : (() => { c(); return d })()` as `if (a) return b; c(); return d`.
                if in_list && item.declarators.is_none() {
                    let whole = if let NodeKind::Return(Some(e)) = a.ast[item.id].kind { e } else { item.id };
                    if let (NodeKind::Conditional { test, cons, alt }, Some(NodeKind::If { test: test2, cons: cons2, alt: None })) = (a.ast[whole].kind, cb.get(j).map(|other| b.ast[other.id].kind)) {
                        let mut last = alt;
                        while let NodeKind::Conditional { alt, .. } = a.ast[last].kind {
                            last = alt;
                        }
                        if let (NodeKind::Return(Some(value)), true) = (b.ast[cons2].kind, called_block(&a.ast, last).is_some()) {
                            aligned.push((Side::node(test), Side::node(test2)));
                            aligned.push((Side::node(cons), Side::node(value)));
                            i -= 1;
                            ca[i] = Side::node(alt);
                            j += 1;
                            continue;
                        }
                    }
                }
                // `return (() => { a(); return b })()` as `a(); return b`.
                if let Some(body) = called_block(&a.ast, item.id).filter(|_| in_list && item.declarators.is_none()) {
                    // Not where the result has a call like it: that call, and not one its first statement makes (whose function has all the names of properties
                    // that are in it).
                    fn properties<'a>(ast: &'a Ast, n: NodeId, out: &mut crate::fxhash::FastSet<&'a str>) {
                        if let NodeKind::PropName(a) = ast[n].kind {
                            out.insert(ast.atom(a));
                        }
                        ast.for_each_child(n, |c| properties(ast, c, out));
                    }
                    let first = if let NodeKind::Block(list) = a.ast[body].kind { a.ast.list(list).first().and_then(|&s| called_block(&a.ast, s)) } else { None };
                    let same = cb.get(j).is_some_and(|other| {
                        let mut stack = vec![other.id];
                        while let Some(n) = stack.pop() {
                            match b.ast[n].kind {
                                NodeKind::Call { callee, args } if args.is_empty() && matches!(b.ast[callee].kind, NodeKind::Function { .. }) => {
                                    let (NodeKind::Function { body: written, .. }, Some(first)) = (b.ast[callee].kind, first) else { return true };
                                    let (mut of_first, mut of_written) = (Default::default(), Default::default());
                                    properties(&a.ast, first, &mut of_first);
                                    properties(&b.ast, written, &mut of_written);
                                    return !of_written.is_subset(&of_first);
                                }
                                NodeKind::Block(_) if n == other.id => return true,
                                NodeKind::Function { .. } => continue,
                                _ => b.ast.for_each_child(n, |c| stack.push(c)),
                            }
                        }
                        false
                    });
                    if !same {
                        let inner = children(&a, &Side::node(body), syntax, true, options.legacy, &inlined, &unused, &da);
                        ca.splice(i - 1..i, inner);
                        i -= 1;
                        continue;
                    }
                }
                let Some(other) = cb.get(j) else {
                    return Err(format!("{:?} at {} has more children than the result", nx.kind, nx.span.start));
                };
                // `a(); if (b) c(); d();` as `a(), b && c(), d();`: the statements that stand next to each other and are expressions, or an `if` that
                // became one, are the parts of one sequence.
                if in_list && item.declarators.is_none() {
                    if let NodeKind::ExprStmt(ey) = b.ast[other.id].kind {
                        if matches!(b.ast[ey].kind, NodeKind::Sequence(_)) {
                            let mut to = Vec::new();
                            flatten_sequence(&b.ast, ey, &mut to);
                            if let Some((pairs, used)) = sequence_model(&a, &b, &da, &ca[i - 1..], &to) {
                                aligned.extend(pairs.into_iter().map(|(x, y)| (Side::node(x), Side::node(y))));
                                i += used - 1;
                                j += 1;
                                continue;
                            }
                        }
                    }
                }
                // `var a = 1; while (c) body` as `for (var a = 1; c;) body`.
                if in_list && item.declarators.is_some() {
                    if let (NodeKind::VarDecl { kind: crate::ast::VarKind::Var, .. }, Some(next), NodeKind::For { init: Some(init), test: Some(test2), update: None, body: body2 }) = (&a.ast[item.id].kind, ca.get(i), &b.ast[other.id].kind) {
                        if let (NodeKind::While { test, body }, None) = (&a.ast[next.id].kind, &next.declarators) {
                            if matches!(b.ast[*init].kind, NodeKind::VarDecl { kind: crate::ast::VarKind::Var, .. }) {
                                aligned.push((item, Side::node(*init)));
                                aligned.push((Side::node(*test), Side::node(*test2)));
                                aligned.push((Side::node(*body), Side::node(*body2)));
                                i += 1;
                                j += 1;
                                continue;
                            }
                        }
                    }
                }
                // `if (a) return; b(); c();` at the end of a body written as `a||(b(),c());`, and `continue` the same way.
                if in_list && item.declarators.is_none() {
                    if let (NodeKind::If { test, cons, alt: None }, NodeKind::ExprStmt(ey)) = (&a.ast[item.id].kind, &b.ast[other.id].kind) {
                        let rest: Vec<NodeId> = ca[i..].iter().filter(|r| r.declarators.is_none()).map(|r| r.id).collect();
                        if rest.len() == ca.len() - i {
                            if let Some(pairs) = guard_pairs(&a, &b, *test, *cons, &rest, *ey) {
                                aligned.extend(pairs.into_iter().map(|(x, y)| (Side::node(x), Side::node(y))));
                                i = ca.len();
                                j += 1;
                                continue;
                            }
                        }
                    }
                }
                // `if (c) return a; return b;` and `if (c) return a; else return b;` written as `return c ? a : b;`.
                if in_list && item.declarators.is_none() {
                    if let NodeKind::Return(Some(joined)) = &b.ast[other.id].kind {
                        if let Some((pairs, extra)) = join_returns_model(&a, &b, &ca, i - 1, *joined) {
                            aligned.extend(pairs);
                            i += extra;
                            j += 1;
                            continue;
                        }
                    }
                }
                // `if (a) return; else if (b) return 1; return 2;` is `if (a) return; else return b ? 1 : 2;`: the chain after the `else` is a conditional.
                if in_list && item.declarators.is_none() {
                    if let (NodeKind::If { test, cons, alt: Some(alt) }, NodeKind::If { test: t2, cons: c2, alt: Some(alt2) }) = (&a.ast[item.id].kind, &b.ast[other.id].kind) {
                        if let (NodeKind::If { .. }, NodeKind::Return(Some(joined))) = (&a.ast[*alt].kind, &b.ast[*alt2].kind) {
                            let mut pairs = vec![(Side::node(*test), Side::node(*t2)), (Side::node(*cons), Side::node(*c2))];
                            if let Some(Some(target)) = walk(&a, &b, *alt, *joined, &mut pairs) {
                                if let Some(NodeKind::Return(Some(arg))) = ca.get(i).filter(|n| n.declarators.is_none()).map(|n| a.ast[n.id].kind) {
                                    pairs.push((Side::node(arg), Side::node(target)));
                                    aligned.extend(pairs);
                                    i += 1;
                                    j += 1;
                                    continue;
                                }
                            }
                        }
                    }
                }
                // `if (a) return b; else c();` as `if (a) return b; c();`: the `else` goes when the first branch leaves, and what was in it follows.
                if in_list && item.declarators.is_none() {
                    if let (NodeKind::If { test, cons, alt: Some(alt) }, NodeKind::If { test: t2, cons: c2, alt: None }) = (a.ast[item.id].kind, b.ast[other.id].kind) {
                        // (A constant condition is for the rule that drops branches: only one of the two is written.)
                        if crate::compress::statement_leaves(&a.ast, cons) && constant_test(&a, &da, test).is_none() {
                            aligned.push((Side::node(test), Side::node(t2)));
                            aligned.push((Side::node(cons), Side::node(c2)));
                            ca.insert(i, Side::node(alt));
                            j += 1;
                            continue;
                        }
                    }
                }
                // `if (a) { f(); continue } if (b) { f(); continue }` as `if (a || b) { f(); continue }`: guards with one body.
                if in_list && item.declarators.is_none() {
                    if let (NodeKind::If { test: t1, cons: c1, alt: None }, NodeKind::If { test: tt, cons: cc, alt: None }) = (a.ast[item.id].kind, b.ast[other.id].kind) {
                        // The tests of the guards, `a`, `b`, `c`, are the operands of `a || b || c`, each one rewritten as it stands.
                        fn operands(a: &parser::Parsed, b: &parser::Parsed, tests: &[NodeId], whole: NodeId) -> Option<Vec<(Side, Side)>> {
                            // The operands of a chain of `||`, each with the `||` it is an operand of.
                            fn leaves(p: &parser::Parsed, n: NodeId, owner: NodeId, out: &mut Vec<(NodeId, NodeId)>) {
                                if let NodeKind::Binary { op: crate::ast::BinOp::LogOr, left, right } = p.ast[n].kind {
                                    leaves(p, left, n, out);
                                    leaves(p, right, n, out);
                                } else {
                                    out.push((n, owner));
                                }
                            }
                            let (mut from, mut to) = (Vec::new(), Vec::new());
                            for &t in tests {
                                leaves(a, t, t, &mut from);
                            }
                            leaves(b, whole, whole, &mut to);
                            let (mut i, mut j) = (0, 0);
                            let mut pairs = Vec::new();
                            while i < from.len() && j < to.len() {
                                let (x, owner) = from[i];
                                let y = to[j].0;
                                let sibling = i + 1 < from.len() && from[i + 1].1 == owner && owner != x;
                                if sibling && matches!(a.ast[x].kind, NodeKind::Binary { op: crate::ast::BinOp::StrictEq, .. }) && matches!(b.ast[y].kind, NodeKind::Binary { op: crate::ast::BinOp::Eq, .. }) {
                                    // `x === null || x === void 0` is `x == null`.
                                    pairs.push((Side::node(owner), Side::node(y)));
                                    i += 2;
                                } else if std::mem::discriminant(&a.ast[x].kind) == std::mem::discriminant(&b.ast[y].kind)
                                    // `!!a` is `a` there, and `!(a === b)` is `a !== b`.
                                    || matches!(a.ast[x].kind, NodeKind::Unary { op: crate::ast::UnaryOp::Not, arg } if matches!(a.ast[arg].kind, NodeKind::Unary { op: crate::ast::UnaryOp::Not, .. }))
                                    || crate::compress::negated_equality(&a.ast, x).is_some_and(|(_, inverse, _)| matches!(b.ast[y].kind, NodeKind::Binary { op, .. } if op == inverse))
                                    || matches!(a.ast[x].kind, NodeKind::Ident(_) | NodeKind::Call { .. }) || (matches!(b.ast[y].kind, NodeKind::Unary { op: crate::ast::UnaryOp::Not, .. }) && crate::compress::bit_zero_test(&a.ast, x).is_some_and(|t| t.2)) {
                                    pairs.push((Side::node(x), Side::node(y)));
                                    i += 1;
                                } else {
                                    return None;
                                }
                                j += 1;
                            }
                            (i == from.len() && j == to.len()).then_some(pairs)
                        }
                        // The longest run of guards, and the most of it that is one condition.
                        let mut tests = vec![t1];
                        let mut bodies = vec![c1];
                        let mut k = i;
                        while crate::compress::statement_leaves(&a.ast, *bodies.last().expect("a body")) && ca.get(k).is_some_and(|n| n.declarators.is_none()) {
                            let NodeKind::If { test, cons, alt: None } = a.ast[ca[k].id].kind else { break };
                            // One body: the same tree, not only the same number of statements.
                            if tree_signature(&a.ast, cons) != tree_signature(&a.ast, c1) && !crate::compress::same_jump(&a.ast, cons, c1) {
                                break;
                            }
                            tests.push(test);
                            bodies.push(cons);
                            k += 1;
                        }
                        let mut found = None;
                        for count in (2..=bodies.len()).rev() {
                            if let Some(pairs) = operands(&a, &b, &tests[..count], tt) {
                                tests.truncate(count);
                                bodies.truncate(count);
                                found = Some((pairs, i + count - 1));
                                break;
                            }
                        }
                        if let Some((pairs, end)) = found {
                            aligned.extend(pairs);
                            aligned.extend(bodies.into_iter().map(|c| (Side::node(c), Side::node(cc))));
                            i = end;
                            j += 1;
                            continue;
                        }
                    }
                }
                aligned.push((item, other.clone()));
                j += 1;
            }
            if j != cb.len() {
                return Err(format!("{:?} at {} has {} children, then {}", nx.kind, nx.span.start, j, cb.len()));
            }
            stack.extend(aligned);
            continue;
        }
        if ca.len() != cb.len() {
            return Err(format!("{:?} at {} has {} children, then {}", nx.kind, nx.span.start, ca.len(), cb.len()));
        }
        stack.extend(ca.into_iter().zip(cb));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_found_at_its_place_in_the_row() {
        for i in (0..20_000).chain([54 + 54 * 64 - 1, 54 + 54 * 64, 230_000, 9_000_000]) {
            let name = name_at(i);
            assert_eq!(place_of(&name), Some(i as u32), "{name}");
            assert_eq!(length_at(i as u32), name.len(), "{name}");
        }
        for none in ["", "1a", "a-b", "\u{e9}", "abcde"] {
            assert_eq!(place_of(none), None);
        }
    }

    const ALL: Options = Options { whitespace: true, identifiers: true, syntax: false, keep_top_level: false, keep_names: None, legacy: false, strict: false, sloppy: false, old_assign: false, old_null: false, reserved: &[], top_level: false };
    const SYNTAX: Options = Options { whitespace: true, identifiers: true, syntax: true, keep_top_level: false, keep_names: None, legacy: false, strict: false, sloppy: false, old_assign: false, old_null: false, reserved: &[], top_level: false };

    fn min(source: &str) -> String {
        verify(source, &ALL).unwrap_or_else(|e| panic!("{e}\n{source}"));
        minify(source, &ALL).unwrap()
    }

    #[test]
    fn composed_places_are_the_ones_a_search_for_each_finds() {
        let mut seed = 11u32;
        let mut next = move |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % n
        };
        for round in 0..3_000 {
            // Tokens of a first text (some at the same place, some far apart), and places in it that mostly go up, with jumps both ways.
            let (mut out, mut place) = (next(4), 0);
            let first: Vec<super::Anchor> = (0..next(200))
                .map(|i| {
                    out += next(3) * (1 + next(5));
                    super::Anchor { out, out_len: 1, inp: i * 7, in_len: 1 + i }
                })
                .collect();
            let second: Vec<super::Anchor> = (0..next(60))
                .map(|i| {
                    place = if next(8) == 0 { next(out + 10) } else { place + next(6) };
                    super::Anchor { out: i, out_len: 2, inp: place, in_len: 0 }
                })
                .collect();
            let told = |list: &[super::Anchor]| list.iter().map(|a| (a.out, a.out_len, a.inp, a.in_len)).collect::<Vec<_>>();
            let searched: Vec<super::Anchor> =
                second.iter().filter_map(|a| first.iter().rev().find(|f| f.out <= a.inp).map(|f| super::Anchor { inp: f.inp, in_len: f.in_len, ..*a })).collect();
            let mut composed = second.clone();
            super::compose_anchors(&first, &mut composed);
            assert_eq!(told(&composed), told(&searched), "round {round}");
        }
    }

    #[test]
    fn labels_take_short_names_by_how_deep_they_are() {
        let out = min("function f(list) { outer: for (const a of list) { inner: for (const b of a) { if (b) continue outer; if (a) break inner; } } done: { if (list) break done; } }");
        assert!(out.contains("e:for") && out.contains("t:for") && out.contains("continue e") && out.contains("break t") && out.contains("e:{"), "{out}");
        assert!(out.contains("break e}"), "{out}");
        assert!(!out.contains("outer") && !out.contains("inner") && !out.contains("done"), "{out}");
        // A label named like a variable is still a label.
        let out = min("function f(a) { a: for (;;) { if (a) break a; } }");
        assert!(!out.contains("break a"), "{out}");
    }

    #[test]
    fn ranges_of_anchors_hold_each_once_in_order() {
        let anchor = |out: u32| Anchor { out, out_len: 1, inp: out, in_len: 1 };
        // A list that moves back, an empty one and lists longer and shorter than a range.
        let anchors = Anchors { lists: vec![(4u32.wrapping_neg(), (4..11).map(anchor).collect()), (7, Vec::new()), (7, vec![anchor(0)]), (8, (0..9).map(anchor).collect())] };
        let all: Vec<u32> = anchors.iter().map(|a| a.out).collect();
        assert_eq!(all, (0..17).collect::<Vec<_>>());
        for size in 1..20 {
            let ranges = anchors.ranges(size);
            let lens: Vec<usize> = ranges.iter().map(|r| r.iter().map(|(_, list)| list.len()).sum()).collect();
            assert!(lens[..lens.len() - 1].iter().all(|&n| n == size) && lens.iter().sum::<usize>() == anchors.len(), "{size}: {lens:?}");
            let found: Vec<u32> = ranges.iter().flatten().flat_map(|&(by, list)| list.iter().map(move |a| a.moved(by).out)).collect();
            assert_eq!(found, all, "{size}");
        }
        assert!(Anchors::default().ranges(3).is_empty() && Anchors::default().is_empty());
    }

    #[test]
    fn anchors_say_where_each_token_went() {
        let source = "function add(first, second) {\n  return first + second; // sum\n}\nadd(1, 2);\n";
        let (out, anchors) = minify_with_anchors(source, &ALL).unwrap();
        assert_eq!(out, minify(source, &ALL).unwrap());
        assert!(!anchors.is_empty());
        for a in &anchors {
            let before = &source[a.inp as usize..(a.inp + a.in_len) as usize];
            let after = &out[a.out as usize..(a.out + a.out_len) as usize];
            // Only parameter and local names change; everything else is the same token.
            assert!(before == after || (before.chars().all(char::is_alphabetic) && after.chars().all(char::is_alphabetic)), "{before} -> {after}");
        }
        // Without options the text is untouched, and the anchors still describe it.
        let (same, plain) = minify_with_anchors(source, &Options::default()).unwrap();
        assert_eq!(same, source);
        assert!(plain.iter().all(|a| a.out == a.inp && a.out_len == a.in_len));
    }

    #[test]
    fn punctuation_is_found_from_the_word_before_it() {
        let source = "function add(first, second) { return first + second; }\nadd(1, 2);\n";
        let (out, anchors) = minify_with_anchors(source, &ALL).unwrap();
        // Words and numbers are anchored; `(`, `,`, `;` and the like are not.
        assert!(anchors.iter().all(|a| out[a.out as usize..(a.out + a.out_len) as usize].chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$')), "{out}");
        assert!(anchors.len() >= 10);
    }

    fn syntax(source: &str) -> String {
        let options = Options { whitespace: true, syntax: true, ..Options::default() };
        verify(source, &options).unwrap_or_else(|e| panic!("{e}\n{source}"));
        minify(source, &options).unwrap()
    }

    #[test]
    fn a_value_a_sequence_throws_away_is_left_out() {
        assert_eq!(syntax("function f(c) { return (void 0 || void 0) && (c.x = 1), g(c), c; }"), "function f(c){return g(c),c}");
        assert_eq!(syntax("function f(c) { return !1, c; }"), "function f(c){return c}");
        assert_eq!(syntax("function f(c) { throw void 0, 1, c; }"), "function f(c){throw c}");
        assert_eq!(syntax("function f(c) { g(), false && c(), c(); }"), "function f(c){g(),c()}");
        // The first item of a statement stays, and so does a sequence that is not all of its statement.
        assert_eq!(syntax("function f(c) { void 0, { a: c }.a; }"), "function f(c){void 0,{a:c}.a}");
        assert_eq!(syntax("function f(c) { return (0, c.f)() + g((0, c)); }"), "function f(c){return(0,c.f)()+g((0,c))}");
        assert_eq!(syntax("function f(c) { return (0, eval)(c); }"), "function f(c){return(0,eval)(c)}");
        // A value is only known when working it out runs nothing: whatever calls something stays.
        assert_eq!(syntax("function f(c) { return void g(), c; }"), "function f(c){return void g(),c}");
        assert_eq!(syntax("function f(c) { return !g(), typeof g(), c; }"), "function f(c){return!g(),typeof g(),c}");
        assert_eq!(syntax("function f(c) { return g() && false, g() == 1, c; }"), "function f(c){return g()&&!1,g()==1,c}");
    }

    #[test]
    fn what_comes_after_a_statement_that_leaves_is_left_out() {
        assert_eq!(syntax("function f(a) { return a; g(); h(a); }"), "function f(a){return a}");
        assert_eq!(syntax("export function f(a) { if (!false) throw a; if (a) g(); return a.then(f); }"), "export function f(a){throw a}");
        assert_eq!(syntax("function f(a) { { a(); return; } g(); }"), "function f(a){a();return}");
        assert_eq!(syntax("function f(a) { if (a) return 1; else return 2; g(); }"), "function f(a){return a?1:2}");
        assert_eq!(syntax("function f(a) { for (;;) { if (a) { continue; g(); } break; h(); } }"), "function f(a){for(;;){if(a)continue;break}}");
        // A switch keeps its other cases, and a label what is inside it.
        assert_eq!(syntax("function f(a) { switch (a) { case 1: return 2; g(); case 3: h(); break; g(); } }"), "function f(a){switch(a){case 1:return 2;case 3:h()}}");
        // What declares a name is found by the rest of the function, run or not.
        assert_eq!(syntax("function f() { return g(); function g() { return 1; } }"), "function f(){return g();function g(){return 1}}");
        assert_eq!(syntax("function f() { h = () => x; return h; let x = 1; }"), "function f(){h=()=>x;return h;let x=1}");
        assert_eq!(syntax("function f() { return x; var x; }"), "function f(){return x;var x}");
        assert_eq!(syntax("function f() { return; var y = 1; y(); }"), "function f(){}");
        assert_eq!(syntax("function f() { if (0) { return; (v); var v } }"), "function f(){}");
        // A branch that never runs, before an `else if`: what is written is the other `if` alone.
        assert_eq!(syntax("function f(b) { if (!1) return; else if (b) { l: ; } else {} }"), "function f(b){if(b){l:;}}");
        assert_eq!(syntax("function f(a) { if (false) return; else if (a) throw 1; }"), "function f(a){if(a)throw 1}");
        // A block with one statement left loses its braces, and the statement keeps a `;` before what follows.
        assert_eq!(syntax("function f(a) { while (a) { continue; g(); } k(); }"), "function f(a){while(a)continue;k()}");
        assert_eq!(syntax("function f(a) { for (;a;) { break; g(); } k(); }"), "function f(a){for(;a;)break;k()}");
        assert_eq!(syntax("function f(a) { for (;a;) { break\n g() } k(); }"), "function f(a){for(;a;)break;k()}");
        // A `var` whose only reads are never run goes with them.
        assert_eq!(syntax("function f() { return; { { var v; return } g(v) } }"), "function f(){}");
        // The top level is left alone.
        assert_eq!(syntax("throw 1; g();"), "throw 1;g()");
    }

    #[test]
    fn an_else_after_a_branch_that_leaves_goes() {
        assert_eq!(syntax("function f(a) { if (a) { g(); return 1; } else { h(); } k(); }"), "function f(a){if(a)return g(),1;h();k()}");
        assert_eq!(syntax("function f(a, b) { g(); if (a) return 1; else if (b) throw 2; else return h(a, b); }"), "function f(a,b){g();if(a)return 1;if(b)throw 2;return h(a,b)}");
        assert_eq!(syntax("function f(a) {\n if (a) return g()\n else k = 2\n m()\n}"), "function f(a){if(a)return g();k=2;m()}");
        // A branch that can fall through, a declaration, or a body that is one statement of a loop keeps its `else`.
        let kept = syntax("function f(a, c) { if (a) g(); else return 1; for (;;) { if (c) break; else h(); } }");
        assert!(kept.contains("else"), "{kept}");
        assert!(syntax("function f(a, b) { if (a) if (b) return 1; else return 2; }").contains("else"));
        assert!(syntax("function f(a) { for (;;) { if (a) return 1; else g(); } }").contains("else"));
    }

    #[test]
    fn a_name_with_one_value_decides_branches_and_goes_when_nothing_else_reads_it() {
        assert_eq!(syntax("function f(x) { const mode = 'fast'; if (mode === 'slow') { g(x); } return x; }"), "function f(x){return x}");
        assert_eq!(syntax("function f(x) { var h = null; h && setTimeout(function () { return h(x); }); return x; }"), "function f(x){return x}");
        assert_eq!(syntax("function f(x) { const a = 'date', b = a !== 'time'; if (b) { g(x) } if (a !== 'date') { h(x) } return x; }"), "function f(x){g(x);return x}");
        // A read the folds do not reach keeps the declaration; so does a read in a function declaration, which can run before it.
        assert_eq!(syntax("function f(x) { const mode = 'fast'; if (mode === 'slow') { g(x); } return [x, mode]; }"), "function f(x){let mode=\"fast\";return[x,mode]}");
        assert!(syntax("function f(x) { g(); var h = null; function g() { return h === null; } return x; }").contains("null"));
        // A name written again is not one value.
        assert!(syntax("function f(x) { let m = 'fast'; if (x) m = 'slow'; if (m === 'slow') { g(x); } return x; }").contains("slow"));
    }

    #[test]
    fn a_constant_read_once_is_written_where_it_is_read() {
        assert_eq!(syntax("function f(x) { const k = 864e5; return x / k; } f(1);"), "function f(x){return x/864e5}f(1)");
        assert_eq!(syntax("function f(x) { const a = 'one', b = x, c = 'two'; return [a, b, c]; } f(1);"), "function f(x){let b=x;return[\"one\",b,\"two\"]}f(1)");
        // Read twice, assigned, read before the declaration, or by a member of a number: not touched.
        assert!(syntax("function f(x) { const k = 123456; return [k, k, x]; } f(1);").contains("let"));
        // Read twice, and both reads decide a sum: the sum is worked out and the declaration is not needed.
        assert_eq!(syntax("function f(x) { const k = 5; return k + k + x; } f(1);"), "function f(x){return 10+x}f(1)");
        assert!(syntax("function f(x) { let k = 5; k = x; return k; } f(1);").contains("let"));
        // `{ k }` gets its key back, but `{ __proto__ }` is no `{ __proto__: 5 }`.
        assert_eq!(syntax("function f(x) { const k = 5; return { k }; } f(1);"), "function f(x){return{k:5}}f(1)");
        assert!(syntax("function f(x) { const __proto__ = 5; return { __proto__ }; } f(1);").contains("let"));
        assert!(syntax("function f(x) { const k = 5; return k.toFixed(x); } f(1);").contains("let"));
        assert!(syntax("function f(x) { const g = () => k; const k = 5; return g(); } f(1);").contains("let"));
        // Several declarations of one statement, some of them gone.
        assert_eq!(syntax("function f(x) { var a = 1, b = x, c = 2; return a + b + c; } f(1);"), "function f(x){var b=x;return 1+b+2}f(1)");
    }

    #[test]
    fn a_string_with_line_breaks_is_a_template_when_that_is_shorter() {
        // A line break and a tab are one byte in a template, two in a string; a quote needs no escape.
        assert_eq!(syntax(r#"x = "a\nb\t\"c\"";"#), "x=`a\nb\t\"c\"`");
        assert_eq!(syntax(r#"f("one\n\ntwo", ["a\n\nb"], {k: "c\n\nd"});"#), "f(`one\n\ntwo`,[`a\n\nb`],{k:`c\n\nd`})");
        // One byte saved is left as it is: a string that saves one byte costs more in compression than it gains.
        assert_eq!(syntax(r#"f("one\ntwo");"#), r#"f("one\ntwo")"#);
        // Not shorter, or not the same in a template: left as written.
        assert_eq!(syntax(r#"x = "a\x41b";"#), r#"x="a\x41b""#);
        assert_eq!(syntax(r#"x = "a\0b\n\n";"#), "x=`a\\0b\n\n`");
        // `\r` stays an escape (a raw carriage return would be read as a line feed).
        assert_eq!(syntax(r#"x = "a\r\n\nb";"#), "x=`a\\r\n\nb`");
        // A backtick or `${` is escaped, which can cost as much as it saves.
        assert_eq!(syntax(r#"x = "a\n${b}";"#), r#"x="a\n${b}""#);
        assert_eq!(syntax(r#"x = "a\n\n\n${b}";"#), "x=`a\n\n\n\\${b}`");
        // Places a template would not do: a directive, a key, a module name, what `require` is given, an operand.
        assert_eq!(syntax(r#"function f() { "use strict\n"; return 1 }"#), r#"function f(){"use strict\n";return 1}"#);
        assert_eq!(syntax(r#"x = {"a\nb": 1};"#), r#"x={"a\nb":1}"#);
        assert_eq!(syntax(r#"x = require("a\nb");"#), r#"x=require("a\nb")"#);
        assert_eq!(syntax(r#"x = "a\nb" + y;"#), r#"x="a\nb"+y"#);
    }

    #[test]
    fn a_body_of_expression_statements_is_one_sequence() {
        assert_eq!(syntax("function f(a, b) { if (a) { b(); a(); } }"), "function f(a,b){if(a)b(),a()}");
        assert_eq!(syntax("function f(a, b) { if (a) { b(); return a(); } return 1 }"), "function f(a,b){return a?(b(),a()):1}");
        assert_eq!(syntax("function f(a, b) { if (a) { b(); throw new Error('x'); } }"), "function f(a,b){if(a)throw b(),Error(\"x\")}");
        assert_eq!(syntax("function f(a, b) { for (let i = 0; i < 3; i++) { a(i); b(i) } d(); }"), "function f(a,b){for(let i=0;i<3;i++)a(i),b(i);d()}");
        // A line break that ends a statement is as good as a `;`. Not when a statement is not an expression.
        assert_eq!(syntax("function f(a, b) { if (a) { b(); var c = 1; } return c; }"), "function f(a,b){if(a){b();var c=1}return c}");
        assert_eq!(syntax("function f(a, b) { if (a) { b()\n a() } }"), "function f(a,b){if(a)b(),a()}");
    }

    #[test]
    fn an_arrow_whose_last_statement_is_written_elsewhere_ends_well() {
        for (source, expected) in [
            ("x = (e) => { return y(e, h()); function h() { return e.a } }; z();", "x=e=>y(e,e.a);z()"),
            ("x = (e) => { y(e); return h(e); function h(a) { for (;;) y(a) } }; z();", "x=e=>(y(e),(()=>{for(;;)y(e)})());z()"),
            ("x = (e) => { if (e) return y; return h(e); function h(a) { for (;;) y(a) } }; z();", "x=e=>e?y:(()=>{for(;;)y(e)})();z()"),
        ] {
            verify(source, &SYNTAX).unwrap_or_else(|e| panic!("{e}\n{source}"));
            assert_eq!(minify(source, &SYNTAX).unwrap(), expected);
        }
    }

    /// `{ return 1 }` at the end of an arrow function's body: its `}` stands for a `;`, which nothing after the function wants.
    #[test]
    fn an_arrow_whose_last_statement_is_a_block_ends_without_a_semicolon() {
        let f = "k => { if (k) { return 1 } else { return 2 } }";
        for (source, expected) in [
            (format!("const f = {f}; const g = h(); f(g, g, f)"), "let r=e=>e?1:2,i=h();r(i,i,r)"),
            (format!("const f = {f}\nconst g = h(); f(g, g, f)"), "let r=e=>e?1:2,i=h();r(i,i,r)"),
            (format!("a.f = {f}; h()"), "a.f=e=>e?1:2;h()"),
            (format!("h({f}, [{f}], {{ f: {f}, g: {f} }})"), "h(e=>e?1:2,[e=>e?1:2],{f:e=>e?1:2,g:e=>e?1:2})"),
            (format!("if (h) {{ a.f = {f} }} b()"), "h&&(a.f=e=>e?1:2);b()"),
            (format!("if (h) {{ a.f = {f} }} else {{ a.g = {f} }} b()"), "h?a.f=e=>e?1:2:a.g=e=>e?1:2;b()"),
            (format!("h ? {f} : {f}; `${{{f}}}`"), "h?e=>e?1:2:e=>e?1:2;`${e=>e?1:2}`"),
            (format!("for (a = {f}; ; ) b()"), "for(a=e=>{return e?1:2};;)b()"),
            (format!("h(...[{f}])"), "h(...[e=>e?1:2])"),
        ] {
            verify(&source, &SYNTAX).unwrap_or_else(|e| panic!("{e}\n{source}"));
            assert_eq!(minify(&source, &SYNTAX).unwrap(), expected, "{source}");
        }
    }

    /// `if (a) { .. } if (b) { .. }` with one body: nothing is written of the first body, whatever its own statements would become.
    #[test]
    fn guards_with_one_body_of_several_statements_are_one() {
        for (source, expected) in [
            ("function f(a, b, p, c) { if (a) { if (p) return c(1); return c(); } if (b) { if (p) return c(1); return c(); } p(); a(b) }", "function r(e,t,n,i){if(e||t)return n?i(1):i();n();e(t)}"),
            ("function f(a, b, p, c) { if (a) { if (p) c(1); else c(); return } if (b) { if (p) c(1); else c(); return } p(); a(b) }", "function r(e,t,n,i){if(e||t){n?i(1):i();return}n();e(t)}"),
            ("function f(a, b, p, c) { for (;;) { if (a) { c(1); if (p) { c(2); c(3) } continue } if (b) { c(1); if (p) { c(2); c(3) } continue } a(b) } }", "function r(e,t,n,i){for(;;){if(e||t){i(1);if(n)i(2),i(3);continue}e(t)}}"),
            ("function f(a, b, p, c) { if (a) { let k = c(1); throw k } if (b) { let k = c(1); throw k } if (p) { let k = c(1); throw k } a(b) }", "function r(e,t,n,i){if(e||t||n)throw i(1);e(t)}"),
        ] {
            verify(source, &SYNTAX).unwrap_or_else(|e| panic!("{e}\n{source}"));
            assert_eq!(minify(source, &SYNTAX).unwrap(), expected);
        }
    }

    #[test]
    fn declarations_that_never_run_go_when_nothing_else_mentions_them() {
        assert_eq!(syntax("function f(e) { return e.a; let k = e.b; const [q] = e; class Z { x = k } var v = 5; e.c(k, q, Z, v) }"), "function f(e){return e.a}");
        assert_eq!(syntax("function f(e) { for (;;) { e(); break; const x = 1; e(x) } }"), "function f(e){for(;;){e();break}}");
        // A function that is called before, and what that function mentions.
        assert!(syntax("function f(e) { h(); return e.a; let k = 1; function h() { k = e.b } }").contains("let"));
        assert!(syntax("function f(e) { v(e); return v; var v }").contains("var"));
        assert!(syntax("function f(e) { return () => k; const k = e.b }").contains("k="));
        // What `eval` may name, and a function in a block of sloppy code, which is a name of the function around it.
        assert!(syntax("function f(e) { eval(e); return; let k = e.b }").contains("let"));
        // A `case` is entered past the declaration of another.
        assert!(syntax("function f(e) { switch (e) { case 1: return 2; let k; case 2: k = 3; e(k) } }").contains("let"));
    }

    #[test]
    fn a_function_that_is_called_where_it_stands_is_an_arrow() {
        assert_eq!(syntax("(function () { x.y(); for (;;) z(); }());"), "(()=>{x.y();for(;;)z()})()");
        assert_eq!(syntax("(function (a) { for (;;) z(a); }(x)).b();"), "((a=>{for(;;)z(a)})(x)).b()");
    }

    #[test]
    fn code_without_semicolons_gets_the_same_rewrites() {
        let same = |with: &str| {
            let without = with.replace(";\n", "\n");
            assert_ne!(with, without);
            assert_eq!(syntax(with), syntax(&without), "{without}");
        };
        same("function f(a, b) {\n let c = a.b;\n const d = 5;\n if (a) return b;\n b(c, d);\n return a }\nf(1);\n");
        same("function f(a) {\n var x = 1;\n while (a()) x++;\n return x;\n }\nf(1);\n");
        same("function f(a) {\n do { a() } while (a.b)\n a.c();\n throw a;\n }\n");
        same("class A {\n x = 1;\n static y = 2;\n m() { return 1 }\n }\n");
        // The break after a comment, and the one that is in it.
        assert_eq!(syntax("function f(a) { a() // one\n a.b() /* two\n */ a.c() }"), "function f(a){a();a.b();a.c()}");
        assert_eq!(syntax("function f(a) { return\n a() }"), syntax("function f(a) { return; a() }"));
        assert_eq!(syntax("a\n++b"), "a;++b");
        assert_eq!(syntax("a = b\n(c)"), "a=b(c)");
    }

    #[test]
    fn two_bodies_of_expression_statements_are_a_conditional_expression() {
        assert_eq!(syntax("function f(a, b, c) { if (a) { b(); c(); } else { c(); b(); } }"), "function f(a,b,c){a?(b(),c()):(c(),b())}");
        assert_eq!(syntax("function f(a, b, c) { if (a) b(); else { c(); b(); } d(); }"), "function f(a,b,c){a?b():(c(),b());d()}");
        assert_eq!(syntax("function f(a, b, c) { if (a) { b(); c(); } else c(); d(); }"), "function f(a,b,c){a?(b(),c()):c();d()}");
        // A body that is not only expressions keeps the `if`.
        assert_eq!(syntax("function f(a, b, c) { if (a) { b(); c(); } else { return b(); } }"), "function f(a,b,c){if(a)b(),c();else return b()}");
    }

    #[test]
    fn a_run_of_returns_after_conditions_is_one_conditional() {
        assert_eq!(syntax("function f(a, b) { if (a) return 1; if (b) return 2; return 3; }"), "function f(a,b){return a?1:b?2:3}");
        assert_eq!(syntax("function f(a, b, c) { if (a) return 1; if (b) { return 2 } if (c) return 3; return 4 }"), "function f(a,b,c){return a?1:b?2:c?3:4}");
        // A statement in between goes in the sequence of the other branch; a missing final return leaves the run as it was.
        assert_eq!(syntax("function f(a, b) { if (a) return 1; g(); if (b) return 2; return 3; }"), "function f(a,b){return a?1:(g(),b?2:3)}");
        assert_eq!(syntax("function f(a, b) { if (a) return 1; if (b) return 2; g(); }"), "function f(a,b){if(a)return 1;if(b)return 2;g()}");
    }

    #[test]
    fn a_string_takes_the_quote_that_needs_the_fewest_escapes() {
        assert_eq!(syntax(r#"x = "say \"hi\"" + y + "\"b\"";"#), r#"x='say "hi"'+y+'"b"'"#);
        assert_eq!(syntax(r#"x = 'it\'s' + y + "it's";"#), r#"x="it's"+y+"it's""#);
        // A tie keeps the quote it has; a string that has both quotes takes the one it has fewer of.
        assert_eq!(syntax(r#"x = 'a"b\'c' + y + "a\"b'c\"d";"#), r#"x="a\"b'c"+y+'a"b\'c"d'"#);
        // Other escapes stay as they are, and a backslash in front of the quote is its own escape.
        assert_eq!(syntax(r#"x = f("\\\"\n" + y + "a");"#), r#"x=f('\\"\n'+y+"a")"#);
        // A directive keeps its quotes.
        assert_eq!(syntax(r#"function f() { "use \"x\""; }"#), r#"function f(){"use \"x\""}"#);
    }

    #[test]
    fn a_text_holds_the_characters_its_escapes_stand_for() {
        assert_eq!(syntax(r#"x = '\u064A\u0645\xe9' + y + "\u{1F600}\uD83D\uDE00\u0915\u093F'";"#), r#"x="يمé"+y+"😀😀कि'""#);
        assert_eq!(syntax(r#"x = { "\u064A\u0645\u0643": 1, "inv\xe1lida": 2 };"#), r#"x={"يمك":1,"inválida":2}"#);
        // Templates too, but not one that a tag reads.
        assert_eq!(syntax(r#"x = f(`inv\xe1lida ${y} \u064A\u0645\u0643 ${z} caf\xe9`, `caf\xe9`, String.raw`caf\xe9`);"#), r#"x=f(`inválida ${y} يمك ${z} café`,"café",String.raw`caf\xe9`)"#);
        // ASCII, what cannot be seen, half of a pair, and an escaped backslash stay as they are.
        assert_eq!(syntax(r#"x = f("\u064A\u0645\u0643\x3c\xa0\u200b\u2028\ufeff\u202e\u0000\ud83d \ude00\\u00e9");"#), r#"x=f("يمك\x3c\xa0\u200b\u2028\ufeff\u202e\u0000\ud83d \ude00\\u00e9")"#);
        // Latin text with accents of several blocks, short words, and words of East Asian writing.
        assert_eq!(syntax(r#"x = f("Sz\u0171r\xE9s", "m\xE9s", "B\u1ED9 l\u1ECDc", "\u691C\u7D22", "\uAC80\uC0C9", "\u062A\u0635\u0641\u064A\u0627\u062A");"#), r#"x=f("Szűrés","més","Bộ lọc","検索","검색","تصفيات")"#);
        // A vowel sign or an accent of its own goes with the letter before it, whatever the compiler that built this thinks of it.
        assert_eq!(syntax(r#"x = f("\u0928\u092E\u0938\u094D\u0924\u0947", "cafe\u0301s");"#), "x=f(\"\u{928}\u{92e}\u{938}\u{94d}\u{924}\u{947}\",\"cafe\u{301}s\")");
        assert_eq!(syntax(r#"x = f("\u3400-\u4DBF", "a\xDF-\xF6");"#), r#"x=f("\u3400-\u4DBF","a\xDF-\xF6")"#);
        // Characters that go up nearly every time are a table; patterns and directives are not strings.
        assert_eq!(syntax(r#"x = f("a-z\xaa\xb5\xc0-\xd6\u0370-\u0374", "\xe9", "\u2242\u0338");"#), r#"x=f("a-z\xaa\xb5\xc0-\xd6\u0370-\u0374","\xe9","\u2242\u0338")"#);
        assert_eq!(syntax(r#"function f() { "use caf\u00e9"; return /caf\u00e9/ }"#), r#"function f(){"use caf\u00e9";return/caf\u00e9/}"#);
    }

    #[test]
    fn a_catch_binding_nothing_uses_is_left_out() {
        assert_eq!(syntax("try { f() } catch (e) { g() }"), "try{f()}catch{g()}");
        // Used, assigned, destructured, or reachable by an `eval` or a `var` of its own name: kept.
        assert_eq!(syntax("try { f() } catch (e) { g(e) }"), "try{f()}catch(e){g(e)}");
        assert_eq!(syntax("try { f() } catch (e) { e = 1; g() }"), "try{f()}catch(e){e=1;g()}");
        assert_eq!(syntax("try { f() } catch ({ message }) { g() }"), "try{f()}catch({message}){g()}");
        assert_eq!(syntax("try { f() } catch (e) { eval('e') }"), "try{f()}catch(e){eval(\"e\")}");
        assert_eq!(syntax("try { f() } catch (e) { var e = 2; g() }"), "try{f()}catch(e){var e=2;g()}");
        // es5 has no catch without a binding.
        let legacy = Options { whitespace: true, syntax: true, legacy: true, ..Options::default() };
        verify("try { f() } catch (e) { g() }", &legacy).unwrap();
        assert_eq!(minify("try { f() } catch (e) { g() }", &legacy).unwrap(), "try{f()}catch(e){g()}");
    }

    #[test]
    fn an_if_that_is_an_expression_joins_the_statements_around_it() {
        assert_eq!(syntax("function f(a, b, c) { if (a) { b(); if (c) b(); } }"), "function f(a,b,c){if(a)b(),c&&b()}");
        assert_eq!(syntax("function f(a, b, c) { for (;;) { a(); if (b) c(); else a(); } }"), "function f(a,b,c){for(;;)a(),b?c():a()}");
        assert_eq!(syntax("function f(a, b, c) { if (a) { if (b) { c(); b(); } else { b(); c(); } a(); } else b(); }"), "function f(a,b,c){a?(b?(c(),b()):(b(),c()),a()):b()}");
        // The braces of an inner block that goes do not leave a second `;` behind.
        assert_eq!(syntax("function f(a, b, c) { if (a) { b(); if (c) { b(); } } else { c(); } }"), "function f(a,b,c){a?(b(),c&&b()):c()}");
        // An `if` that stays a statement keeps its place.
        assert_eq!(syntax("function f(a, b, c) { if (a) { b(); if (c) return 1; } }"), "function f(a,b,c){if(a){b();if(c)return 1}}");
    }

    #[test]
    fn an_else_if_chain_may_end_in_a_sequence() {
        assert_eq!(
            syntax("function f(a, b, c, d) { if (a) b(); else if (c) d(); else { b(); d(); } }"),
            "function f(a,b,c,d){a?b():c?d():(b(),d())}"
        );
        assert_eq!(
            syntax("function f(a, b, c, d) { if (a) { b(); c(); } else if (c) d(); else { b(); d(); } }"),
            "function f(a,b,c,d){a?(b(),c()):c?d():(b(),d())}"
        );
    }

    #[test]
    fn returns_after_an_else_if_chain_and_a_return_of_nothing_are_checked() {
        // The `else if` goes on as the conditional in a branch; a return of nothing keeps its own `if`.
        assert_eq!(
            syntax("function f(a, b, c) { if (a) { return void 0; } else if (b) { return 1; } return c; }"),
            "function f(a,b,c){if(a)return;return b?1:c}"
        );
        assert_eq!(
            syntax("function f(a, b, c, d) { if (a) { return 0; } if (b) { return 1; } else { return c; } }"),
            "function f(a,b,c,d){return a?0:b?1:c}"
        );
        assert_eq!(
            syntax("function f(a, b, c, d) { if (a) { return 0; } if (b) { return 1; } else if (c) { return 2; } return d; }"),
            "function f(a,b,c,d){return a?0:b?1:c?2:d}"
        );
    }

    #[test]
    fn a_guard_before_expressions_that_include_an_if_is_one_expression() {
        assert_eq!(
            syntax("function f(a, b, c) { for (const x of a) { if (b(x)) continue; if (c) delete a[x]; } }"),
            "function f(a,b,c){for(let x of a)b(x)||(c&&delete a[x])}"
        );
        assert_eq!(
            syntax("function f(a, b, c) { if (!a) return; b(); if (c) b(c); else a(); }"),
            "function f(a,b,c){a&&(b(),c?b(c):a())}"
        );
        // A statement that is not an expression stops it.
        assert_eq!(syntax("function f(a, b) { if (a) return; b(); if (b) return 1; }"), "function f(a,b){if(a)return;b();if(b)return 1}");
    }

    #[test]
    fn a_guard_return_with_statements_before_the_last_return_is_one_conditional() {
        assert_eq!(syntax("function f(a, b, n) { if (a) return n; b(n); return n; }"), "function f(a,b,n){return a?n:(b(n),n)}");
        assert_eq!(syntax("function f(a, b, c, n) { if (a) return 1; if (b) return 2; c(n); c(a); return 3; }"), "function f(a,b,c,n){return a?1:b?2:(c(n),c(a),3)}");
        assert_eq!(syntax("function f(a, b, c) { if (a) return 1; if (b) c(); else a(); return 3; }"), "function f(a,b,c){return a?1:(b?c():a(),3)}");
        // Not when what follows the last return is a statement (the parenthesis ends where the `;` was), or something in between is not an expression.
        assert_eq!(syntax("function f(a, b) { if (a) return 1; b(); return g; function g() {} }"), "function f(a,b){if(a)return 1;b();return g;function g(){}}");
        assert_eq!(syntax("function f(a, b) { if (a) return 1; var c = b(); return c; }"), "function f(a,b){if(a)return 1;return b()}");
        assert_eq!(syntax("function f(a, b) { if (a) return 1; b(); return 2 }"), "function f(a,b){if(a)return 1;b();return 2}");
    }

    #[test]
    fn a_value_read_once_first_thing_in_the_next_statement_is_written_there() {
        assert_eq!(syntax("function f(a) { let c = g(); a(c); }"), "function f(a){a(g())}");
        assert_eq!(syntax("function f(a) { var c = a.x; if (c) return 1; }"), "function f(a){if(a.x)return 1}");
        // What is put there keeps its meaning among the operators around it.
        assert_eq!(syntax("function f(a) { const c = a + 1; return c * 2; }"), "function f(a){return(a+1)*2}");
        assert_eq!(syntax("function f(a) { const c = new Date; return c.getTime(); }"), "function f(a){return(new Date).getTime()}");
        // Not past a read that could see it, not into a place that runs twice or not at all, and not a method that is then called.
        assert_eq!(syntax("function f(a) { let c = g(); h(c); }"), "function f(a){let c=g();h(c)}");
        assert_eq!(syntax("function f(a) { let c = g(); return a && c; }"), "function f(a){let c=g();return a&&c}");
        assert_eq!(syntax("function f(a) { let c = a.m; return c(); }"), "function f(a){let c=a.m;return c()}");
    }

    #[test]
    fn a_name_that_is_only_returned_is_not_declared() {
        assert_eq!(syntax("function f(a) { let n = a.map(x => x + 1); return n; }"), "function f(a){return a.map(x=>x+1)}");
        assert_eq!(syntax("function f(a) { const n = a(); return n; }"), "function f(a){return a()}");
        assert_eq!(syntax("function f(a) { var r = g(); var n = a(r); return n; }"), "function f(a){return a(g())}");
        // Read twice, written again, used before, a function or class (which would lose its name), or something else in between: kept.
        assert_eq!(syntax("function f(a) { let n = a(); return n || n; }"), "function f(a){let n=a();return n||n}");
        assert_eq!(syntax("function f(a) { let n = a(); n = 2; return n; }"), "function f(a){let n=a();n=2;return n}");
        assert_eq!(syntax("function f(a) { const n = () => 1; return n; }"), "function f(a){let n=()=>1;return n}");
        assert_eq!(syntax("function f(a) { let n = a(); a(); return n; }"), "function f(a){let n=a();a();return n}");
        assert_eq!(syntax("function f(a) { let n = a(() => n); return n; }"), "function f(a){let n=a(()=>n);return n}");
        assert_eq!(syntax("function f(a) { let n = a(); return eval('n'); }"), "function f(a){let n=a();return eval(\"n\")}");
    }

    #[test]
    fn a_function_that_comes_to_stand_first_keeps_its_parentheses() {
        assert_eq!(syntax("function f(a) { if ((function () { this.z })()) a(); }"), "function f(a){(function(){this.z})()&&a()}");
        assert_eq!(syntax("function f(a) { if (!(function () { this.z })()) a(); }"), "function f(a){(function(){this.z})()||a()}");
        // The verifier does not model these two folds, so only the text is compared.
        assert_eq!(minify("function f(a) { false || (function () { this.z })(); }", &SYNTAX).unwrap(), "function r(e){(function(){this.z})()}");
        assert_eq!(minify("function f(a) { true ? (function () { this.z })() : a(); }", &SYNTAX).unwrap(), "function r(e){(function(){this.z})()}");
        assert_eq!(syntax("function f(a) { if ((function () { this.z })()) a = 1; else a = 2; return a }"), "function f(a){(function(){this.z})()?a=1:a=2;return a}");
    }

    #[test]
    fn an_if_with_nothing_in_it_is_its_condition() {
        assert_eq!(syntax("function f(a, b) { if (a) {} else {} b(); }"), "function f(a,b){a;b()}");
        // What is never written leaves a block empty and an `else` with nothing to say.
        assert_eq!(syntax("function f(a, b) { if (a) { false && g(); } b(); }"), "function f(a,b){a;b()}");
        assert_eq!(syntax("function f(a, b) { if (a) b(), b(); else false && g(); [1].map(b); }"), "function f(a,b){if(a)b(),b();[1].map(b)}");
        assert_eq!(syntax("function f(a, b) { if (a) b(); else if (false) g(); return a; }"), "function f(a,b){a&&b();return a}");
        assert_eq!(syntax("function f(a, b) { if (a) b(); else { false && g(); } return a; }"), "function f(a,b){a&&b();return a}");
        // The `;` before the `else` that went is the one that ends the block.
        assert_eq!(syntax("function f(a, c) { if (c) { g(1); if (a) g(2); else {} } else g(3); }"), "function f(a,c){c?(g(1),a&&g(2)):g(3)}");
        assert_eq!(syntax("function f(a, c) { if (c) if (true) { g(1); if (a) g(2); else {} } else {} else g(3); }"), "function f(a,c){if(c)g(1),a&&g(2);else g(3)}");
        // Without its empty `else`, an `if` would take an `else` that follows the braces around it.
        assert_eq!(syntax("function f(a, b) { if (a) { if (b) return 1; else {} } else g(); }"), "function f(a,b){if(a){if(b)return 1}else g()}");
        assert_eq!(syntax("function f(a, b) { if (a) { for (;;) { if (b) return 1; else {} } } else g(); }"), "function f(a,b){if(a){for(;;)if(b)return 1}else g()}");
        assert_eq!(syntax("function f(a, b) { if (a) for (;;) { if (b) return 1; else {} } else g(); }"), "function f(a,b){if(a)for(;;){if(b)return 1}else g()}");
        assert_eq!(syntax("function f(a, b) { if (a.x === 'y') {} b(); }"), "function f(a,b){a.x;b()}");
        assert_eq!(syntax("function f(a, b) { if (a !== 3) {} else {} b(); }"), "function f(a,b){a;b()}");
        // At the end of an else-if chain it is the last branch of the conditional.
        assert_eq!(
            syntax("function f(a, b, c) { if (a) b(); else if (c.t === 'p') b(1); else if (c.t === 'q') {} else {} }"),
            "function f(a,b,c){a?b():c.t===\"p\"?b(1):c.t}"
        );
        // A body with something in it, or a condition that is not a comparison with a literal only, stays whole.
        assert_eq!(syntax("function f(a, b) { if (a) {} else { b(); } }"), "function f(a,b){if(a){}else b()}");
        assert_eq!(syntax("function f(a, b) { if (a == 'y') {} b(); }"), "function f(a,b){a==\"y\";b()}");
    }

    #[test]
    fn a_guard_that_returns_a_sequence_is_part_of_the_conditional() {
        assert_eq!(syntax("function f(a, b, c) { if (a) { b(); return c; } return b; }"), "function f(a,b,c){return a?(b(),c):b}");
        assert_eq!(syntax("function f(a, b, c) { if (a) { b(); c(); return a; } if (c) { return b; } return c; }"), "function f(a,b,c){return a?(b(),c(),a):c?b:c}");
        assert_eq!(syntax("function f(a, b, c) { if (a) { b(); if (c) c(); return b; } else { return c; } }"), "function f(a,b,c){return a?(b(),c&&c(),b):c}");
        assert_eq!(syntax("function f(a, b, c) { if (a) { if (b) { c(); return 1; } else { return 2; } } return 3; }"), "function f(a,b,c){if(a)return b?(c(),1):2;return 3}");
        // A sequence that does not end in a return keeps its `if`.
        assert_eq!(syntax("function f(a, b, c) { if (a) { b(); c(); } return b; }"), "function f(a,b,c){if(a)b(),c();return b}");
    }

    #[test]
    fn an_arrow_body_that_returns_through_ifs_is_an_expression() {
        assert_eq!(syntax("const f = (a, b, c) => { if (a) return b; return c; };"), "let f=(a,b,c)=>a?b:c");
        assert_eq!(syntax("const f = (a, b) => { if (a) return 1; if (b) { return 2 } return {}; };"), "let f=(a,b)=>a?1:b?2:{}");
        assert_eq!(syntax("const f = (a, b) => { if (a) { return 1; } else { return b; } };"), "let f=(a,b)=>a?1:b");
        assert_eq!(syntax("const f = (a, b, c) => { c(); if (a) return b; return c; };"), "let f=(a,b,c)=>(c(),a?b:c)");
        assert_eq!(syntax("const f = (a, b) => { if (a) b(); return b; };"), "let f=(a,b)=>(a&&b(),b)");
        assert_eq!(syntax("const f = (a, b) => { if (a) b.x = 1; return b; };"), "let f=(a,b)=>(a&&(b.x=1),b)");
        // A statement that is not an expression, or a return of nothing, keeps its block.
        assert_eq!(syntax("const f = (a, b) => { if (a) return; return b; };"), "let f=(a,b)=>{if(a)return;return b}");
        assert_eq!(syntax("const f = (a, b) => { let c = b(); if (a) return c; return 1; };"), "let f=(a,b)=>{let c=b();return a?c:1}");
    }

    #[test]
    fn number_constants_are_written_as_their_values() {
        assert_eq!(syntax("x = [Number.POSITIVE_INFINITY, Number.MAX_SAFE_INTEGER]; y = a ?? Number.NEGATIVE_INFINITY;"), "x=[1/0,9007199254740991];y=a??-1/0");
        // Beside an operator that binds tighter, or a sign, they stay as written or take parentheses.
        assert_eq!(syntax("x = a * Number.POSITIVE_INFINITY; y = a - Number.NEGATIVE_INFINITY; z = Number.MAX_SAFE_INTEGER.toString();"), "x=a*(1/0);y=a-Number.NEGATIVE_INFINITY;z=Number.MAX_SAFE_INTEGER.toString()");
        // Another `Number`, an assignment and a call are not touched.
        assert_eq!(syntax("function f(Number) { return Number.POSITIVE_INFINITY } Number.MAX_SAFE_INTEGER = 1; g(Number.MIN_SAFE_INTEGER);"), "function f(Number){return Number.POSITIVE_INFINITY}Number.MAX_SAFE_INTEGER=1;g(-9007199254740991)");
    }

    #[test]
    fn infinity_is_one_over_zero() {
        assert_eq!(syntax("x = [Infinity, -Infinity, +Infinity]; y = a + Infinity; z = Infinity;"), "x=[1/0,-1/0,+1/0];y=a+1/0;z=1/0");
        // Where an operator binds tighter than `/`, or a form takes it as an operand, it is in parentheses.
        assert_eq!(syntax("x = a / Infinity; y = a * -Infinity; z = typeof Infinity; w = Infinity.toString();"), "x=a/(1/0);y=a*-(1/0);z=typeof(1/0);w=(1/0).toString()");
        // Not when something declares it, or when it is a shorthand property.
        assert_eq!(syntax("function f(Infinity) { return Infinity }"), "function f(Infinity){return Infinity}");
        assert_eq!(syntax("x = { Infinity };"), "x={Infinity}");
    }

    #[test]
    fn literals_are_written_short() {
        assert_eq!(syntax("x = [true, false, undefined, 1000, 0.5]"), "x=[!0,!1,void 0,1e3,.5]");
        // A property of a literal needs it in parentheses; a local `undefined` is its own.
        assert_eq!(syntax("true.toString(); (undefined)()"), "(!0).toString();(void 0)()");
        assert_eq!(syntax("function f(undefined) { return undefined + 1 }"), "function f(undefined){return undefined+1}");
        assert_eq!(syntax("x = { undefined, true: 1 }"), "x={undefined,true:1}");
        assert_eq!(syntax("x = 1.0.toFixed()"), "x=1 .toFixed()");
    }

    #[test]
    fn property_names_lose_their_quotes() {
        assert_eq!(syntax("a['b']; a?.['c']; a['d-e']; x = { 'k': 1, 'k-k': 2 }"), "a.b;a?.c;a[\"d-e\"];x={k:1,\"k-k\":2}");
    }

    #[test]
    fn new_keeps_its_parentheses_where_they_matter() {
        assert_eq!(syntax("new A(); new A().b; new A()(); new A.b()"), "new A;new A().b;new A()();new A.b");
    }

    #[test]
    fn braces_go_unless_an_else_would_move() {
        assert_eq!(syntax("if (a) { b() } else { c() }"), "a?b():c()");
        assert_eq!(syntax("if (a) { if (b) c() } else d()"), "if(a)b&&c();else d()");
        assert_eq!(syntax("if (a) { for (;;) { if (b) c() } } else d()"), "if(a){for(;;)b&&c()}else d()");
        assert_eq!(syntax("if (a) { let x = h(); f(x) }"), "if(a){let x=h();f(x)}");
        assert_eq!(syntax("if (a) { let x = 1; f(x); g(x) }"), "if(a)f(1),g(1)");
        assert_eq!(syntax("for (;;) { x() }\ny()"), "for(;;)x();y()");
        assert_eq!(syntax("do { x() } while (y)"), "do x();while(y)");
    }

    #[test]
    fn conditions_become_expressions() {
        assert_eq!(syntax("if (a) b(); if (!a) b(); if (a) b(); else c()"), "a&&b();a||b();a?b():c()");
        assert_eq!(syntax("if (a) { b() } else { c() }"), "a?b():c()");
        // An assignment is put in parentheses (as long as the statement it replaces, but a comma or a chain can join it); a condition that binds
        // too loosely, or a sequence, is left alone.
        assert_eq!(syntax("if (a || b) c(); if (a) b = 1; if (a) b(), c()"), "if(a||b)c();a&&(b=1);if(a)b(),c()");
        assert_eq!(syntax("if (!a) b = 1; if (a) { b = 1 } c()"), "a||(b=1);a&&(b=1);c()");
        assert_eq!(syntax("if (a) b(); else if (c) d()"), "a?b():c&&d()");
    }

    #[test]
    fn a_body_with_an_assignment_is_in_parentheses_to_join_a_chain() {
        assert_eq!(syntax("function f(a, b, c, i) { if (a) i.x = !1; else if (b) i.x = c; }"), "function f(a,b,c,i){a?i.x=!1:b&&(i.x=c)}");
        assert_eq!(syntax("function f(a, b, c, i) { for (const x of a) { if (b) i.x = 1; if (!c) i.y = 2; } }"), "function f(a,b,c,i){for(let x of a)b&&(i.x=1),c||(i.y=2)}");
        assert_eq!(syntax("function f(a, i) { if (a) { i.x = 1 } return i }"), "function f(a,i){a&&(i.x=1);return i}");
    }

    #[test]
    fn else_if_chains_are_one_expression() {
        assert_eq!(syntax("function f(a, b) { if (a) x(); else if (b) y(); else z(); }"), "function f(a,b){a?x():b?y():z()}");
        assert_eq!(syntax("function f(a, b) { if (a) x(); else if (b) y(); }"), "function f(a,b){a?x():b&&y()}");
        assert_eq!(syntax("function f(a, b) { if (a) return 1; else if (b) return 2; else return 3; }"), "function f(a,b){return a?1:b?2:3}");
        assert_eq!(syntax("function f(a, b) { if (a) return 1; else if (b) return 2; return 3; }"), "function f(a,b){return a?1:b?2:3}");
    }

    #[test]
    fn cases_that_fall_into_default_go() {
        assert_eq!(syntax("function f(x) { switch (x) { case 'a': case 'b': default: return 1; case 'c': return 2 } }"), "function f(x){switch(x){default:return 1;case\"c\":return 2}}");
        // Not when something stands between, or the case has code, or is not a plain literal, or default comes first.
        assert_eq!(syntax("function f(x) { switch (x) { case 'a': g(); case 'b': default: return 1 } }"), "function f(x){switch(x){case\"a\":g();default:return 1}}");
        assert_eq!(syntax("function f(x) { switch (x) { case y: default: return 1 } }"), "function f(x){switch(x){case y:default:return 1}}");
        assert_eq!(syntax("function f(x) { switch (x) { default: case 'a': return 1 } }"), "function f(x){switch(x){default:case\"a\":return 1}}");
    }

    #[test]
    fn a_guard_at_the_end_of_a_body_is_a_condition() {
        assert_eq!(syntax("function f(a, b) { if (a) return; b(); c(); }"), "function f(a,b){a||(b(),c())}");
        assert_eq!(syntax("function f(a, b) { if (!a) return; b(); }"), "function f(a,b){a&&b()}");
        assert_eq!(syntax("function f(a, b) { x(); if (a === 1) return; b = 2; }"), "function f(a,b){x();a===1||(b=2)}");
        assert_eq!(syntax("function f(a, b) { for (const x of a) { if (x.skip) continue; b(x); } }"), "function f(a,b){for(let x of a)x.skip||b(x)}");
        assert_eq!(syntax("function f(a, b) { for (const x of a) { if (!x) continue; b(x); b(x + 1); } }"), "function f(a,b){for(let x of a)x&&(b(x),b(x+1))}");
        assert_eq!(syntax("function f(a, b) { for (const x of a) { g(x); if (!x) continue; b(x); } }"), "function f(a,b){for(let x of a){g(x);x&&b(x)}}");
        // Not when something other than expressions follows, with a value, with a label, or where `return` would not be the end.
        assert_eq!(syntax("function f(a, b) { if (a) return; let c = g(); b(c); b(c); }"), "function f(a,b){if(a)return;let c=g();b(c);b(c)}");
        assert_eq!(syntax("function f(a, b) { if (a) return 1; b(); }"), "function f(a,b){if(a)return 1;b()}");
        assert_eq!(syntax("function f(a, b) { for (const x of a) { if (x) return; b(x); } }"), "function f(a,b){for(let x of a){if(x)return;b(x)}}");
        assert_eq!(syntax("function f(a, b) { l: for (const x of a) { if (x) continue l; b(x); } }"), "function f(a,b){l:for(let x of a){if(x)continue l;b(x)}}");
        assert_eq!(syntax("function f(a, b) { if (a ?? b) return; b(); }"), "function f(a,b){if(a??b)return;b()}");
    }

    #[test]
    fn returns_join() {
        assert_eq!(syntax("function f() { if (a) return 1; return 2 }"), "function f(){return a?1:2}");
        assert_eq!(syntax("function f() { if (a) { return 1 } else { return 2 } }"), "function f(){return a?1:2}");
        assert_eq!(syntax("function f() { if (a) return 1; return }"), "function f(){if(a)return 1}");
    }

    #[test]
    fn typeof_undefined_is_compared_by_order() {
        assert_eq!(syntax("x = typeof a === 'undefined'; y = typeof b != \"undefined\"; z = typeof c === 'string'"), "x=\"u\"<typeof a;y=\"u\">typeof b;z=\"string\"==typeof c");
    }

    #[test]
    fn a_value_assigned_where_it_is_missing_is_a_short_assignment() {
        assert_eq!(syntax("function f(a, b) { a || (a = b); a && (a = b); a ?? (a = b); return a }"), "function f(a,b){a||=b;a&&=b;a??=b;return a}");
        assert_eq!(syntax("function f(a, b) { return a.b || (a.b = b) }"), "function f(a,b){return a.b||=b}");
        assert_eq!(syntax("function f(a, b) { if (!a) a = b; if (a.c) { a.c = 1 } return a }"), "function f(a,b){a||=b;a.c&&=1;return a}");
        assert_eq!(syntax("function f(a) { if (!a.b) a.b = 2; if (a.c) { a.c = 1 } return a }"), "function f(a){a.b||=2;a.c&&=1;return a}");
        // An assignment stands in fewer places than `||`.
        assert_eq!(syntax("function f(a, b) { return b && (a || (a = b)) }"), "function f(a,b){return b&&(a||=b)}");
        assert_eq!(syntax("function f(a, b) { return a || (a = b) ? 1 : 2 }"), "function f(a,b){return a||(a=b)?1:2}");
        // `a` changes: a getter could make the second `a.b` a property of something else. Another name, another key, and a target that has no `||=`.
        assert_eq!(syntax("function f(a, b) { function g() { a = b } return a.b || (a.b = g) }"), "function f(a,b){function g(){a=b}return a.b||(a.b=g)}");
        assert_eq!(syntax("function f(a, b) { a = a.c || b; return a.b || (a.b = b) }"), "function f(a,b){a=a.c||b;return a.b||=b}");
        assert_eq!(syntax("function f(a, b) { return a || (b = a) }"), "function f(a,b){return a||(b=a)}");
        assert_eq!(syntax("function f(a, b) { return a.b || (a.c = b) }"), "function f(a,b){return a.b||(a.c=b)}");
        let old = Options { whitespace: true, syntax: true, old_assign: true, old_null: true, ..Options::default() };
        assert_eq!(minify("function f(a, b) { return a || (a = b) }", &old).unwrap(), "function f(a,b){return a||(a=b)}");
    }

    #[test]
    fn a_var_in_a_catch_of_its_name_is_not_a_let() {
        // The `var` sets the parameter; `catch (e) { let e = c }` is an error.
        let out = minify("export function f(a, b) { return ((c, d) => { try { var t = a(c); a(t) } catch (e) { var e = d } return d })(b, b) }", &Options { sloppy: true, ..SYNTAX }).unwrap();
        assert!(!out.contains("{let"), "{out}");
        parser::parse(&out, ParseOptions::new(true)).expect("the output is a program");
    }

    #[test]
    fn guards_with_the_same_jump_are_one_in_braces_or_not() {
        assert_eq!(syntax("for (const o of l) { if (e[o]) continue; if (r(o)) { continue; } let q = a(o); a(q, q) }"), "for(let o of l){if(e[o]||r(o))continue;let q=a(o);a(q,q)}");
        assert_eq!(syntax("for (const o of l) { if (e[o]) continue; // faster\n if (r(o)) continue; let q = a(o); a(q, q) }"), "for(let o of l){if(e[o]||r(o))continue;let q=a(o);a(q,q)}");
        assert_eq!(syntax("p: for (;;) for (const o of l) { if (e[o]) continue p; if (r(o)) { continue; } let q = a(o); a(q, q) }"), "p:for(;;)for(let o of l){if(e[o])continue p;if(r(o))continue;let q=a(o);a(q,q)}");
    }

    #[test]
    fn strict_equality_of_two_strings_is_loose() {
        assert_eq!(syntax("x = typeof a === 'string' || 'number' === typeof b || typeof a !== 'object' || typeof a === typeof b"), "x=\"string\"==typeof a||\"number\"==typeof b||\"object\"!=typeof a||typeof a==typeof b");
        // A value that is not known to be a string keeps the strict operator.
        assert_eq!(syntax("x = a === 'string' || typeof a === b || (typeof a) === 'x'"), "x=a===\"string\"||typeof a===b||typeof a===\"x\"");
    }

    #[test]
    fn strings_in_a_sum_are_joined() {
        assert_eq!(syntax("f(x + 'a' + 'b', x + 1 + 2 + 'a' + 3)"), "f(x+\"ab\",x+1+2+\"a3\")");
        verify("function f(x) { const n = 256; return x + '(' + n + ')' + '$'; }", &ALL).unwrap();
    }

    /// The check of a sum: the text after the last part that is not known, and what is before it.
    #[test]
    fn a_sum_ends_in_one_text() {
        let tail = |source: &str| {
            let parsed = parser::parse(source, ParseOptions::new(true)).unwrap();
            let NodeKind::Program(list) = parsed.ast[parsed.ast.root].kind else { unreachable!() };
            let NodeKind::ExprStmt(e) = parsed.ast[parsed.ast.list(list)[0]].kind else { unreachable!() };
            let defines = crate::define::Defines::default();
            string_tail(&parsed, &defines, e, &HashMap::default()).map(|(head, text, _)| (head.map_or(String::new(), |head| source[parsed.ast[head].span.start as usize..parsed.ast[head].span.end as usize].to_string()), text))
        };
        let is = |head: &str, text: &str| Some((head.to_string(), text.to_string()));
        assert_eq!(tail("x + 'a' + 'b'"), is("x", "ab"));
        assert_eq!(tail("x + 1 + 2 + 'a' + 3"), is("x + 1 + 2", "a3"));
        assert_eq!(tail("x + 'a' + y + 'b'"), is("x + 'a' + y", "b"));
        assert_eq!(tail("x + 'a' - 1 + 'b'"), is("x + 'a' - 1", "b"));
        assert_eq!(tail("'a' + 1 + 'b'"), is("", "a1b"));
        assert_eq!(tail("1 + 2 + 'b'"), is("1 + 2", "b"));
        assert_eq!(tail("x + 1 + 2"), None);
        assert_eq!(tail("x + 'a' + y"), None);
    }

    #[test]
    fn trailing_commas_go_but_holes_stay() {
        assert_eq!(syntax("f(a, b,); x = {a: 1, b: 2,}; y = [1, 2,]; z = [1, , ]; w = [, ]; function g(a, b,) {}"), "f(a,b);x={a:1,b:2};y=[1,2];z=[1,,];w=[,];function g(a,b){}");
    }

    #[test]
    fn a_number_key_in_brackets_is_a_plain_key() {
        assert_eq!(syntax("x = {[0]: 'a', [1.5]: 'b', ['s']: 'c', [k]: 'd'}"), "x={0:\"a\",1.5:\"b\",[\"s\"]:\"c\",[k]:\"d\"}");
    }

    #[test]
    fn private_names_get_short_names() {
        let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
        let source = "class A { #count = 0; #items = []; static #made = 0; #bump() { this.#count++; } add(x) { this.#items.push(x); this.#bump(); return #count in this; } }";
        verify(source, &options).unwrap_or_else(|e| panic!("{e}"));
        let out = minify(source, &options).unwrap();
        assert!(!out.contains("#count") && !out.contains("#items") && !out.contains("#bump") && !out.contains("#made"), "{out}");
        // The same name is written the same way, and different names differently.
        let kept = minify(source, &Options { keep_names: Some(true), ..options }).unwrap();
        assert!(kept.contains("#count"), "{kept}");
        let with_eval = minify("class A { #x = 1; get() { return eval('this.#x'); } }", &options).unwrap();
        assert!(with_eval.contains("#x"), "{with_eval}");
    }

    #[test]
    fn two_nots_in_a_condition() {
        assert_eq!(syntax("if (!!a) throw b; while (!!a.b) c(); for (; !!a;) c(); do c(); while (!!a)"), "if(a)throw b;while(a.b)c();for(;a;)c();do c();while(a)");
        assert_eq!(syntax("x = !!a ? b : c; y = !!!a; z = !!!!a; w = !(!!a && !!b)"), "x=a?b:c;y=!a;z=!!a;w=!(a&&b)");
        assert_eq!(syntax("if (!!a && (b || !!c)) throw d"), "if(a&&(b||c))throw d");
        // What it is is asked.
        assert_eq!(syntax("x = !!a; y = !!a && b; f(!!a); z = !!a === b; w = a ? !!b : c"), "x=!!a;y=!!a&&b;f(!!a);z=!!a===b;w=a?!!b:c");
        // In a function that is written where it is used.
        let moved = "function f(a, b) { var x = !!a.c ? b : 1; return [x, x] } export function g(a) { for (const k of a) if (!!k) h(f(k, a), function () { return !!a ? 1 : 2 }) }";
        let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
        verify(moved, &options).unwrap_or_else(|e| panic!("{e}"));
        // A body that becomes an expression keeps its meaning, and a statement does not start with `function`.
        for source in ["if (!!a) b()", "if (!!a) b(); else c()", "if (!!(a, b)) c()", "if (!!function () {}.a) b()", "if (!!{}.a && b) c()", "function f() { if (!!a) return 1; return 2 }", "function f() { if (!!a) return; b(); c() }", "x = () => { if (!!a) return b; return c }", "x = !!a ? true : b", "x = !!a ? false : b"] {
            syntax(source);
        }
    }

    #[test]
    fn a_jump_to_what_follows_anyway_is_left_out() {
        assert_eq!(syntax("switch(a){case 1:b();break;case 2:c();break}d()"), "switch(a){case 1:b();break;case 2:c()}d()");
        assert_eq!(syntax("switch(a){case 1:b();break;default:{let e=f();c(e,e);break}}d()"), "switch(a){case 1:b();break;default:{let e=f();c(e,e)}}d()");
        assert_eq!(syntax("switch(a){case 1:b();break;default:break}d()"), "switch(a){case 1:b();break;default:}d()");
        assert_eq!(syntax("for(;a;){b();while(c){let e=f();c(e,e);continue}d();continue}"), "for(;a;){b();while(c){let e=f();c(e,e)}d()}");
        // One that goes somewhere else stays, and so does the only statement of a block.
        assert_eq!(syntax("for(;;){b();break}"), "for(;;){b();break}");
        assert_eq!(syntax("for(;;)switch(a){case 1:b();continue}"), "for(;;)switch(a){case 1:b();continue}");
        assert_eq!(syntax("x:switch(a){case 1:b();break x}"), "x:switch(a){case 1:b();break x}");
        assert_eq!(syntax("switch(a){case 1:for(;;){b();break}case 2:c();break;case 3:d()}"), "switch(a){case 1:for(;;){b();break}case 2:c();break;case 3:d()}");
        for source in ["for(;a;){continue}", "for(;a;){const b=1;continue}", "switch(a){case 1:{break}}", "switch(a){case 1:if(b)break;c();break}", "do{a();continue}while(b)"] {
            syntax(source);
        }
    }

    #[test]
    fn a_conditional_that_gives_its_own_test() {
        assert_eq!(syntax("function f(a,b){x=a?a:b;y=a?b:a;z=(a?a:b).c}"), "function f(a,b){x=a||b;y=a&&b;z=(a||b).c}");
        // Not a value that may be worked out twice, not a global that is not declared, and not beside an operator that needs parentheses.
        assert_eq!(syntax("function f(a,b){x=a.b?a.b:b;y=c?c:b;z=a?a:b?1:2;w=a?a:b??1}"), "function f(a,b){x=a.b?a.b:b;y=c?c:b;z=a?a:b?1:2;w=a?a:b??1}");
    }

    #[test]
    fn a_comparison_that_is_negated_says_the_opposite() {
        assert_eq!(syntax("if(!(a===b))throw c;x=!(a==b)&&d;y=!(a!==b)?1:2;while(!(a!=b))c()"), "if(a!==b)throw c;x=a!=b&&d;y=a!==b?2:1;while(a==b)c()");
        assert_eq!(syntax("function f(a,b){return !(a===b)}"), "function f(a,b){return a!==b}");
        assert_eq!(syntax("x=1+!(a===b);y=!!(a===b);z=!(a<b);w=!(a===b)===c;v=c===!(a===b)"), "x=1+!(a===b);y=!!(a===b);z=!(a<b);w=a!==b===c;v=c===!(a===b)");
        for source in ["function f(a,b){let c=!(a===b);return 1+c}", "export function g(a){return 1+f(a,2)}function f(a,b){return !(a===b)}", "if(!({}===a))b(),c();else throw 1", "x=!(typeof a===\"string\")&&b", "x=!(typeof a===\"undefined\")&&b", "x=!((a&4)===0)&&b", "x=!(a===null)&&b", "if(!(a===b))c()", "function f(a){if(!(a===1))return 2;return 3}", "function f(a,b){if(!(a===1))return;if(!!b.c)return;if(a&&!(b===2))return;for(;;)g()}"] {
            syntax(source);
        }
    }

    #[test]
    fn a_new_object_is_read_without_parentheses() {
        assert_eq!(syntax("x = (new A(1)).b; y = (new A(1)).b(2); (new a.b(1))[c]"), "x=new A(1).b;y=new A(1).b(2);new a.b(1)[c]");
        assert_eq!(syntax("x = (new A).b; new (new A(1)).b(2)"), "x=(new A).b;new(new A(1)).b(2)");
    }

    #[test]
    fn a_field_of_undefined_has_no_value() {
        assert_eq!(syntax("class A { a = void 0; #b = undefined; static c = void 0; ['d'] = void 0; e = null }"), "class A{a;#b;static c;[\"d\"];e=null}");
        assert_eq!(syntax("class A { get = void 0; static = void 0; async = void 0; b() {} }"), "class A{get=void 0;static=void 0;async=void 0;b(){}}");
        assert_eq!(syntax("class A { a = void 0\n b() {} }"), "class A{a;b(){}}");
        assert_eq!(syntax("function f(undefined) { return class { a = undefined } }"), "function f(undefined){return class{a=undefined}}");
    }

    #[test]
    fn constants_in_a_template_are_its_text() {
        assert_eq!(syntax("x = `<${'[?'}${n}-->`; y = `${a}${1}${'b'}c${d}`; z = `${a}${'b'}`"), "x=`<[?${n}-->`;y=`${a}1bc${d}`;z=`${a}b`");
        // A constant that keeps its name, beside one that does not.
        assert_eq!(syntax("function f(){let U='[^/]',V=`[^./]`;return[`(${U}${V}${U}*)`,U,V]}"), "function f(){let U=\"[^/]\",V=\"[^./]\";return[`([^/]${V}[^/]*)`,U,V]}");
        // Not where it would be read as something else, and not what a tag is called with.
        assert_eq!(syntax("x = `${a}$${'{b}'}`; y = `${a}\\0${1}`; z = tag`${a}${'b'}`; w = `${a}${'`'}`"), "x=`${a}$${\"{b}\"}`;y=`${a}\\0${1}`;z=tag`${a}${\"b\"}`;w=`${a}${\"`\"}`");
    }

    #[test]
    fn endless_loops_and_parentheses() {
        assert_eq!(syntax("while (true) { x() }"), "for(;;)x()");
        assert_eq!(syntax("x = ((a % b) + b) % b; y = (a, b); z = (a && b) || c; w = a && (b || c); v = (-a) ** 2; u = -(-a)"), "x=(a%b+b)%b;y=(a,b);z=a&&b||c;w=a&&(b||c);v=(-a)**2;u=-(-a)");
        assert_eq!(syntax("a = (b = 1); c = [(d = 2), (e, f)]; (g = 1), (h = 2); new (i.j)(k); new (l())(); (m.n)(); (o?.p)()"), "a=b=1;c=[d=2,(e,f)];g=1,h=2;new i.j(k);new(l());m.n();(o?.p)()");
    }

    #[test]
    fn declarations_join() {
        assert_eq!(syntax("var a = 1; var b = 2\nlet c; let d; const e = 3"), "var a=1,b=2;let c,d,e=3");
        assert_eq!(syntax("var a = 1; f(); var b = 2"), "var a=1;f();var b=2");
    }

    #[test]
    fn declarations_before_a_while_start_the_loop() {
        assert_eq!(syntax("var a = -1; while (c(a)) a++"), "for(var a=-1;c(a);)a++");
        assert_eq!(syntax("var a = 1; var b; while (a < b) { a++ }"), "for(var a=1,b;a<b;)a++");
        // A function body, and a loop that is the only statement of another loop.
        assert_eq!(syntax("function f(n) { var i = 0; while (i < n) i += 2; return i }"), "function f(n){for(var i=0;i<n;)i+=2;return i}");
        // `let` and `const` are scoped to the loop then, and `in` would read as a `for-in`; a statement between them keeps them apart.
        assert_eq!(syntax("let a = 1; while (a < 5) a++; use(a)"), "let a=1;while(a<5)a++;use(a)");
        assert_eq!(syntax("var k = 'a' in o; while (k) k = f()"), "var k=\"a\"in o;while(k)k=f()");
        assert_eq!(syntax("var a = 1; f(); while (a) a--"), "var a=1;f();while(a)a--");
        // A labeled loop is not a statement that follows.
        assert_eq!(syntax("var a = 1; l: while (a) { a--; continue l }"), "var a=1;l:while(a){a--;continue l}");
    }

    #[test]
    fn a_function_called_where_it_is_written_needs_no_parentheses_inside_an_expression() {
        assert_eq!(syntax("var a = (function (b) { return this.b; }(1)); var c = (function () { return 2; })(); d = (function () { this.z })()"), "var a=function(b){return this.b}(1),c=2;d=function(){this.z}()");
        // At the start of a statement or of an arrow's body it would be a declaration or a block.
        assert_eq!(syntax("(function () { f(this); })(); (function () { g(this); })() || h(); var k = () => (function () { this.z })()"), "(function(){f(this)})();(function(){g(this)})()||h();var k=()=>(function(){this.z})()");
    }

    #[test]
    fn built_ins_that_make_the_same_object_without_new_are_called() {
        assert_eq!(syntax("throw new TypeError('x'); new Array(3); new Object(); new Function('a', 'return a')"), "throw TypeError(\"x\");Array(3);Object();Function(\"a\",\"return a\")");
        // Without arguments in parentheses `new` is what calls it; other classes, shadowed names and parenthesized callees keep it.
        assert_eq!(syntax("new Error; new Foo(1); new (Error)('x'); function f(Error) { return new Error(1) }"), "new Error;new Foo(1);new Error(\"x\");function f(Error){return new Error(1)}");
    }

    #[test]
    fn constants_nobody_assigns_are_written_let() {
        assert_eq!(syntax("const a = 1; const b = 2; for (const k of z) k(); const { p, q = 5 } = r"), "let a=1,b=2;for(let k of z)k();let{p,q=5}=r");
        // An assignment to a constant is an error that `let` would hide.
        assert_eq!(syntax("const a = 1; a = 2"), "const a=1;a=2");
    }

    #[test]
    fn arrows_with_one_return_take_an_expression() {
        assert_eq!(syntax("f = () => { return 1 }; g = () => { return { a: 1 } }; h = () => { return a, b }"), "f=()=>1;g=()=>({a:1});h=()=>(a,b)");
        assert_eq!(syntax("f = () => { return (a, b) }; g = () => { return undefined }"), "f=()=>(a,b);g=()=>void 0");
    }

    #[test]
    fn arrows_with_several_statements_take_a_sequence() {
        assert_eq!(syntax("f = (e) => { e.x = 1; e.y(2); return e }"), "f=e=>(e.x=1,e.y(2),e)");
        assert_eq!(syntax("f = async (a) => { await a; g(a); return a + 1 }"), "f=async a=>(await a,g(a),a+1)");
        // Not with a default, a pattern, a directive, or a lost value.
        assert_eq!(syntax("f = (a = 1) => { a(); return a }"), "f=(a=1)=>(a(),a)");
        assert_eq!(syntax("f = ([a]) => { a(); return a }"), "f=([a])=>(a(),a)");
        assert_eq!(syntax("f = (a) => { 'use strict'; a(); return a }"), "f=a=>{'use strict';a();return a}");
        assert_eq!(syntax("f = (a) => { a(); return undefined }"), "f=a=>{a()}");
        assert_eq!(syntax("f = (a) => { a()\n return { a } }"), "f=a=>(a(),{a})");
    }

    #[test]
    fn decided_branches_are_dropped() {
        assert_eq!(syntax("if (true) a(); else b()"), "a()");
        assert_eq!(syntax("if (false) a(); else b()"), "b()");
        assert_eq!(syntax("x(); if (false) { a() } y()"), "x();y()");
        assert_eq!(syntax("if (c) if (false) a()"), "if(c);");
        // A `var` in the dropped code still declares its name, when anything else mentions the name.
        assert_eq!(syntax("if (false) { var v = 1 } f(v)"), "if(!1)var v=1;f(v)");
        assert_eq!(syntax("function g() { if (false) { var v = 1 } return v }"), "function g(){if(!1)var v=1;return v}");
        // And when nothing else does, it goes with the code.
        assert_eq!(syntax("if (false) { var v = 1 }"), "");
        assert_eq!(syntax("function g(a) { if (false) { var v = a; for (var i = 0; i < v; i++) h(i) } return 1 }"), "function g(a){return 1}");
        assert_eq!(syntax("x = true ? a : b; y = false ? a : b"), "x=a;y=b");
        // A statement that is a value runs nothing; a directive is not one.
        assert_eq!(syntax("function f(a) { null && a(); 1; void 0; 'x' + 'y'; return a }"), "function f(a){return a}");
        assert_eq!(syntax("function f(a) { 'use strict'; return a }"), "function f(a){'use strict';return a}");
        // A statement that is not written is not a part of a run of expressions: nothing is joined to it with a comma.
        assert_eq!(syntax("function f(a, b) { if (a) { b = 1 } else { b = 2; false && g(); } if (a && b) { c() } }"), "function f(a,b){if(a)b=1;else{b=2}a&&b&&c()}");
        assert_eq!(syntax("function f(a, b) { a(); !!(1 > 2) && 0; b(); return a }"), "function f(a,b){a();b();return a}");
        // The only statement of a block, so the block is empty and still needed in front of an `else`.
        assert_eq!(syntax("function f(a) { if (a) { false && g(); } else { h(); } }"), "function f(a){if(a){}else h()}");
        assert_eq!(syntax("function f(a) { while (a()) { null; } for (;;) { void 0 || 1; break } }"), "function f(a){while(a()){}for(;;){break}}");
        assert_eq!(syntax("function f() { if (a) if (true) return 1; else return 2; else return 3 }"), "function f(){if(a)return 1;else return 3}");
        assert_eq!(syntax("function f() { return undefined; return void 0 }"), "function f(){}");
    }

    #[test]
    fn a_line_break_that_stood_for_a_semicolon_survives() {
        assert_eq!(syntax("a = 1\nif (true) b()\nc()"), "a=1;b();c()");
        assert_eq!(syntax("a = () => { return 1 }\n(b)"), "a=()=>1;b");
    }

    fn spaces(source: &str) -> String {
        minify(source, &Options { whitespace: true, ..Options::default() }).unwrap()
    }

    #[test]
    fn whitespace_between_words_stays() {
        assert_eq!(spaces("let a = 1;\nconst b = typeof a;"), "let a=1;const b=typeof a");
        assert_eq!(spaces("x = a in b; y = a instanceof B"), "x=a in b;y=a instanceof B");
    }

    #[test]
    fn operators_do_not_merge() {
        assert_eq!(spaces("x = a + +b; y = a - -b; z = a+ ++b; w = a - --b"), "x=a+ +b;y=a- -b;z=a+ ++b;w=a- --b");
        assert_eq!(spaces("x = a / /re/.source"), "x=a/ /re/.source");
    }

    #[test]
    fn a_dot_after_a_whole_number_keeps_its_space() {
        assert_eq!(spaces("(1).toString(); 1..toString(); 1.5.toFixed()"), "(1).toString();1..toString();1.5.toFixed()");
        assert_eq!(spaces("x = 1 .toString()"), "x=1 .toString()");
    }

    #[test]
    fn line_breaks_that_ended_statements_become_semicolons() {
        assert_eq!(spaces("a = 1\nb = 2\nc()"), "a=1;b=2;c()");
        assert_eq!(spaces("function f() {\n  return\n  1\n}"), "function f(){return;1}");
        assert_eq!(spaces("let v = 1\nv\n++v"), "let v=1;v;++v");
        assert_eq!(spaces("if (a)\n  b()\nelse\n  c()"), "if(a)b();else c()");
    }

    #[test]
    fn line_breaks_that_did_nothing_just_go() {
        assert_eq!(spaces("a = b\n+ c\n(d)"), "a=b+c(d)");
        assert_eq!(spaces("f(\n  a,\n  b\n)"), "f(a,b)");
    }

    #[test]
    fn semicolons_before_a_closing_brace_go_but_not_empty_statements() {
        assert_eq!(spaces("function f() { a(); b(); }"), "function f(){a();b()}");
        assert_eq!(spaces("if (a) {;} for (;;) {}"), "if(a){;}for(;;){}");
        assert_eq!(spaces("while (a);"), "while(a);");
    }

    #[test]
    fn comments_go_and_strings_stay() {
        assert_eq!(spaces("/* c */ a = '  x  ' // tail\n"), "a='  x  '");
        assert_eq!(spaces("a = `x ${ b } y`"), "a=`x ${b} y`");
    }

    #[test]
    fn names_get_short_and_shorthand_survives() {
        let out = min("function outer(first, second) { const total = first + second; return { first, total }; }");
        assert!(out.contains("first:") && out.contains("total:"), "{out}");
        assert!(!out.contains("second") && !out.contains("const total"), "{out}");
    }

    #[test]
    fn inner_names_can_reuse_outer_ones_they_do_not_touch() {
        let out = min("const a1 = 1; const a2 = 2; function f(p) { return p; } function g(q) { return q + a1 + a2; }");
        // Each function's parameter can be the shortest name not captured, so both reuse names.
        verify("function f(p) { return p; } function g(q) { return q; }", &ALL).unwrap();
        assert!(out.len() < 100, "{out}");
    }

    #[test]
    fn a_global_the_file_mentions_is_never_taken() {
        let out = min("function f(a, b, c, d, e, g) { return a + b + c + d + e + g + Math.max(a, b); }");
        assert!(out.contains("Math.max"), "{out}");
        let out = min("function f(v) { return v + e; } var e = 1;");
        assert!(out.contains("+e") || out.contains("+"), "{out}");
    }

    #[test]
    fn direct_eval_keeps_the_names_it_can_see() {
        let out = min("function f(visible) { return eval('visible'); } function g(hidden) { return hidden; }");
        assert!(out.contains("visible"), "{out}");
        assert!(!out.contains("hidden"), "{out}");
    }

    #[test]
    fn exports_keep_their_public_names() {
        let out = min("function internal() {} const value = 1; export { internal, value as other };");
        assert!(out.contains("as internal"), "{out}");
        assert!(out.contains(" as other"), "{out}");
        let out = min("export const stays = 1; export function alsoStays() {}");
        assert!(out.contains("stays") && out.contains("alsoStays"), "{out}");
    }

    #[test]
    fn imports_keep_the_imported_name() {
        let out = min("import { thing } from 'x'; import other, * as ns from 'y'; thing(other, ns);");
        assert!(out.contains("thing as "), "{out}");
    }

    #[test]
    fn a_class_declaration_is_one_name_inside_and_out() {
        min("class Node { static make() { return new Node(); } next() { return Node.make(); } } new Node();");
    }

    #[test]
    fn a_body_may_not_redeclare_a_parameter() {
        min("function f(a, b = () => a) { let c = 1; var d = 2; return [a, b, c, d]; }");
    }

    #[test]
    fn a_catch_parameter_and_its_var_stay_together() {
        min("function f() { try { g(); } catch (e) { var e = 1; return e; } }");
    }

    #[test]
    fn keep_names_leaves_functions_and_classes_alone() {
        let out = minify("function work() {} class Thing {} const arrow = () => 1; let plain = 2; work(Thing, arrow, plain);", &Options { keep_names: Some(true), ..ALL }).unwrap();
        assert!(out.contains("work") && out.contains("Thing") && out.contains("arrow"), "{out}");
        assert!(!out.contains("plain"), "{out}");
    }

    #[test]
    fn an_iife_keeps_its_top_level() {
        let out = minify("var Lib = (() => { var inner = 1; return { inner }; })();", &Options { keep_top_level: true, ..ALL }).unwrap();
        assert!(out.starts_with("var Lib="), "{out}");
    }

    #[test]
    fn many_names_still_unique() {
        let mut source = String::new();
        for i in 0..400 {
            source.push_str(&format!("const value{i} = {i};\n"));
        }
        source.push_str("console.log(");
        for i in 0..400 {
            source.push_str(&format!("value{i}{}", if i < 399 { "," } else { "" }));
        }
        source.push_str(");\n");
        min(&source);
    }

    #[test]
    fn name_sequence_has_no_duplicates() {
        let names: Vec<String> = (0..20000).map(name_at).collect();
        let unique: HashSet<&String> = names.iter().collect();
        assert_eq!(unique.len(), names.len());
        assert_eq!(names[0], "e");
        assert!(names[..54].iter().all(|n| n.len() == 1));
        assert!(names[54].len() == 2);
    }

    #[test]
    fn a_guard_then_statements_then_an_if_return_pair_is_one_return() {
        assert_eq!(
            syntax("function f(e) { if (!e) return 0; e = g(e); if (e === 1) { return 2; } return e; }"),
            "function f(e){return!e?0:(e=g(e),e===1?2:e)}"
        );
        // A statement that is not an expression in between keeps the guard.
        assert_eq!(
            syntax("function f(e) { if (!e) return 0; for (;;) g(e); if (e === 1) { return 2; } return e; }"),
            "function f(e){if(!e)return 0;for(;;)g(e);return e===1?2:e}"
        );
    }

    #[test]
    fn the_name_that_stands_where_new_was_is_anchored_at_new() {
        // A stack trace gives the position of `new`, which a source map has to find again.
        let options = Options { whitespace: true, syntax: true, ..Options::default() };
        let source = "function f(m) { throw new Error(m) }";
        let (out, anchors) = minify_with_anchors(source, &options).unwrap();
        assert_eq!(out, "function f(m){throw Error(m)}");
        let at = out.find("Error").unwrap() as u32;
        let anchor = anchors.iter().find(|a| a.out == at).expect("an anchor for the name");
        assert_eq!(anchor.inp, source.find("new").unwrap() as u32);
    }
}
