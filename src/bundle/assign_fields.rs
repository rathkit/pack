//! Class fields of TypeScript as assignments, for `useDefineForClassFields: false` and for a `target` in tsconfig.json older than es2022.
//!
//! ```ts
//! class A extends B { x = 1; y?: number; static s = 2; #p = this.x; constructor(private z: number) { super(); } }
//! ```
//! becomes
//! ```js
//! class A extends B { static { this.s = 2; } #p; constructor(z) { super(); this.z = z; this.x = 1; this.#p = this.x; } }
//! ```
//! A definition and an assignment are not the same: an assignment calls the setter of a parent class or of a decorator, a field without a value
//! is not there at all, and the parameter properties are set before the fields are. This is for targets that have the rest of a class;
//! `lower_class` and `lower_es5_class` do the same for the others.

use super::*;
use crate::ast::MethodKind;
use crate::target::Feature;

fn text(s: &str) -> Piece {
    Piece::Text(s.to_string())
}

impl Scanner<'_, '_> {
    /// Whether the fields of this module's classes are assigned. (JavaScript means what it says.)
    pub(super) fn assigns_fields(&self) -> bool {
        self.bundler.graph.assign_fields && self.module.parsed.as_ref().is_some_and(|tree| tree.is_ts)
    }

    /// Whether `assign_fields` can write this class: it has a field, and what stays in it is known to the target.
    pub(super) fn fields_only(&self, class: NodeId) -> bool {
        let ast = self.ast;
        let NodeKind::Class { members, .. } = ast[class].kind else { return false };
        let mut fields = false;
        for &m in ast.list(members) {
            let lowered = match ast[m].kind {
                NodeKind::ClassField { key, .. } => {
                    fields = true;
                    self.is_private_key(key) && self.lowers(Feature::ClassPrivate)
                        || ast[m].has(flags::STATIC) && self.lowers(Feature::ClassStaticBlock)
                        || (ast[m].has(flags::ACCESSOR) || self.key_is_computed(m, key)) && self.lowers(Feature::ClassField)
                }
                NodeKind::ClassMethod { key, .. } => self.is_private_key(key) && self.lowers(Feature::ClassPrivate),
                NodeKind::StaticBlock(_) => self.lowers(Feature::ClassStaticBlock),
                _ => false,
            };
            if lowered {
                return false;
            }
        }
        fields
    }

    /// A key that is worked out when the class is made.
    fn key_is_computed(&self, member: NodeId, key: NodeId) -> bool {
        self.ast[member].has(flags::COMPUTED) && !matches!(self.ast[key].kind, NodeKind::Str(_) | NodeKind::Num(_))
    }

    /// `.x`, or `[key]` for a key that is no name.
    pub(super) fn member_text(&self, key: NodeId, computed: bool, pieces: Vec<Piece>) -> Vec<Piece> {
        match self.ast[key].kind {
            NodeKind::PropName(a) if !computed && is_identifier_name(self.ast.atom(a)) => vec![Piece::Text(format!(".{}", self.ast.atom(a)))],
            _ => std::iter::once(text("[")).chain(pieces).chain([text("]")]).collect(),
        }
    }

    /// `this.x = x` for the parameter properties of the constructor, which are not written by `parameter_properties` any more.
    pub(super) fn parameter_assignments(&mut self, members: &[NodeId]) -> Vec<Vec<Piece>> {
        let ast = self.ast;
        let constructor = members.iter().find_map(|&m| match ast[m].kind {
            NodeKind::ClassMethod { value, kind: MethodKind::Constructor, .. } => Some(value),
            _ => None,
        });
        let Some(constructor) = constructor else { return Vec::new() };
        self.assigned.insert(constructor);
        let name = |&prop: &NodeId| if let NodeKind::BindingIdent(a) = ast[prop].kind { Some(ast.atom(a)) } else { None };
        ast.param_props_of(constructor).iter().filter_map(name).map(|name| vec![Piece::Text(format!("this.{name} = {name}"))]).collect()
    }

    pub(super) fn assign_fields(&mut self, class: NodeId) {
        let ast = self.ast;
        let NodeKind::Class { name, superclass, members } = ast[class].kind else { return };
        let member_ids: Vec<NodeId> = ast.list(members).to_vec();
        let mut sets: Vec<Vec<Piece>> = Vec::new();
        for &m in &member_ids {
            let NodeKind::ClassField { key, value } = ast[m].kind else { continue };
            // (One with a key that is worked out stays a definition: what the key is has to be found where the class is made.)
            if ast[m].has(flags::ACCESSOR) || self.key_is_computed(m, key) {
                continue;
            }
            let (start, end) = self.span(m);
            let (ks, ke) = self.span(key);
            let private = self.is_private_key(key);
            let mut set = Vec::new();
            if let Some(value) = value {
                set.push(text("this"));
                if private {
                    set.extend([text("."), Piece::Range(ks, ke)]);
                } else {
                    set.extend(self.member_text(key, ast[m].has(flags::COMPUTED), vec![Piece::Range(ks, ke)]));
                }
                let (vs, ve) = self.span(value);
                let wrapped = ast[value].has(flags::PARENTHESIZED) || matches!(ast[value].kind, NodeKind::Sequence(_));
                set.extend([text(if wrapped { " = (" } else { " = " }), Piece::Range(vs, ve), text(if wrapped { ")" } else { "" })]);
            }
            let stays = match (ast[m].has(flags::STATIC), private) {
                // A private one has to be declared.
                (true, true) => continue,
                (false, true) => vec![Piece::Range(ks, ke), text(";")],
                (true, false) if !set.is_empty() => {
                    set.insert(0, text("static { "));
                    set.push(text("; }"));
                    std::mem::take(&mut set)
                }
                _ => Vec::new(),
            };
            if !set.is_empty() {
                sets.push(set);
            }
            self.edits.push(Edit { start, end, pieces: stays, shorthand: None, transparent: false });
        }
        if sets.is_empty() {
            return;
        }
        // A parameter with the name of something a field reads would be taken for it. TypeScript calls that an error, and the fields are set
        // from the value of a private one instead, which is outside the constructor.
        let params = member_ids.iter().find_map(|&m| match ast[m].kind {
            NodeKind::ClassMethod { value, kind: MethodKind::Constructor, .. } => match ast[value].kind {
                NodeKind::Function { params, .. } => Some(params),
                _ => None,
            },
            _ => None,
        });
        if params.is_some_and(|params| self.hidden_name(params, &member_ids).is_some()) && !self.lowers(Feature::ClassPrivate) {
            if let Some(open) = self.class_body_open(class, name, superclass) {
                let mut pieces = vec![text(" #_fields = (")];
                for set in sets {
                    pieces.extend(set);
                    pieces.push(text(", "));
                }
                pieces.push(text("void 0);"));
                // (Behind the private ones it sets.)
                let at = member_ids.last().map_or(open + 1, |&m| ast[m].span.end);
                self.edits.push(Edit { start: at, end: at, pieces, shorthand: None, transparent: false });
                return;
            }
        }
        let mut all = self.parameter_assignments(&member_ids);
        all.extend(sets);
        self.inject_constructor(class, name, superclass, &member_ids, &all);
    }
}
