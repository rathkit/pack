//! What the comments of webpack in an `import()` ask for besides a name: imports with the same `webpackChunkName` are in one file, and one with
//! `webpackMode: "eager"` needs no file. Either way a module runs when it is asked for and not before, as one that `import()` loads in a build of one
//! file does (see `Bundler::compute_wrapped`).

use super::{scripts, Bundler, Code, Key, Piece};
use crate::fxhash::{FastMap as HashMap, FastSet as HashSet};
use crate::graph::{Edge, ModuleId, ModuleKind};
use crate::module::RequestKind;

#[derive(Default)]
pub(super) struct Joined {
    /// The modules loaded by `import()` that share a file: each with the first of its group, and its place in the group.
    pub(super) members: HashMap<ModuleId, (ModuleId, usize)>,
    /// Those that are in the file of whoever loads them.
    pub(super) eager: HashSet<ModuleId>,
    /// What the members start themselves, before or with their own statements.
    pub(super) lazy: HashSet<ModuleId>,
}

impl Bundler<'_> {
    /// Reads the comments, and leaves out what cannot wait until it is asked for: that keeps a file of its own.
    pub(super) fn find_joined(&self) -> Joined {
        let graph = self.graph;
        let mut names: HashMap<ModuleId, Option<&str>> = HashMap::default();
        let mut eager: HashMap<ModuleId, bool> = HashMap::default();
        for module in graph.modules.iter().filter(|m| self.included(m.id)) {
            for (request, edge) in module.record.requests.iter().zip(&module.edges) {
                let (RequestKind::Dynamic, Edge::Module(target)) = (request.kind, edge) else { continue };
                if !self.starts_chunk(request.kind, *target) || !self.included(*target) || graph.entries.contains(target) {
                    continue;
                }
                let call = module.source.get(request.span.start as usize..request.span.end as usize).unwrap_or_default();
                *eager.entry(*target).or_insert(true) &= scripts::comment_value(call, "webpackMode") == Some("eager");
                let name = names.entry(*target).or_default();
                *name = name.or(scripts::chunk_name(call));
            }
        }
        let eager: HashSet<ModuleId> = eager.into_iter().filter(|(id, eager)| *eager && self.walk(&[*id]).iter().all(|&id| self.can_wait(id))).map(|(id, _)| id).collect();
        let mut groups: std::collections::BTreeMap<&str, Vec<ModuleId>> = std::collections::BTreeMap::new();
        for (id, name) in names {
            if let (Some(name), false) = (name, eager.contains(&id)) {
                groups.entry(name).or_default().push(id);
            }
        }
        for list in groups.values_mut() {
            list.sort();
        }
        // What every entry loads has run before any of these is asked for.
        let mut before: Option<HashSet<ModuleId>> = None;
        for entry in &graph.entries {
            let loaded = self.walk(&[*entry]);
            before = Some(before.map_or(loaded.clone(), |all| &all & &loaded));
        }
        let before = before.unwrap_or_default();
        // A module that leaves its group is loaded as a file of its own, and what it uses is then used outside the group as well.
        let roots = self.roots();
        loop {
            groups.retain(|_, list| list.len() > 1);
            let member = |id: &ModuleId| groups.values().any(|list| list.contains(id));
            let alone: Vec<ModuleId> = roots.iter().copied().filter(|id| !member(id) && !eager.contains(id)).collect();
            let outside = self.walk(&alone);
            // The files of other groups load what they share with this one, too.
            let reached: HashMap<&str, HashSet<ModuleId>> = groups.iter().map(|(&name, list)| (name, self.walk(list))).collect();
            let mut out: Vec<ModuleId> = Vec::new();
            for (name, list) in &groups {
                let elsewhere = |id: &ModuleId| outside.contains(id) || reached.iter().any(|(other, all)| other != name && all.contains(id));
                let each: Vec<HashSet<ModuleId>> = list.iter().map(|&id| self.walk(&[id])).collect();
                for (id, uses) in list.iter().zip(&each) {
                    let fits = uses.iter().filter(|id| !before.contains(id)).all(|one| {
                        if elsewhere(one) { !self.does_something(*one) || each.iter().all(|uses| uses.contains(one)) } else { self.can_wait(*one) }
                    });
                    if !fits {
                        out.push(*id);
                    }
                }
            }
            if out.is_empty() {
                let mut joined = Joined { eager, ..Joined::default() };
                for (name, list) in &groups {
                    joined.members.extend(list.iter().enumerate().map(|(place, &id)| (id, (list[0], place))));
                    joined.lazy.extend(reached[name].iter().filter(|id| !before.contains(id) && !outside.contains(id) && !reached.iter().any(|(other, all)| other != name && all.contains(id))));
                }
                return joined;
            }
            groups.values_mut().for_each(|list| list.retain(|id| !out.contains(id)));
        }
    }

    /// The modules that loading `from` loads, itself among them.
    fn walk(&self, from: &[ModuleId]) -> HashSet<ModuleId> {
        let mut seen: HashSet<ModuleId> = HashSet::default();
        let mut stack = from.to_vec();
        while let Some(id) = stack.pop() {
            if seen.insert(id) {
                stack.extend(self.loaded_with(id));
            }
        }
        seen
    }

    /// Whether a module can be put into a function that runs it.
    fn can_wait(&self, id: ModuleId) -> bool {
        !self.included(id) || self.graph.module(id).kind != ModuleKind::Esm || matches!(self.code.get(&id), Some(Code::Esm(code)) if !code.has_tla && code.hoistable)
    }

    /// Whether running a module does more than give its names their values.
    fn does_something(&self, id: ModuleId) -> bool {
        let shaken = &self.shaken.modules[id.index()];
        match self.graph.module(id).kind {
            ModuleKind::Json => false,
            ModuleKind::CommonJs => shaken.included,
            ModuleKind::Esm => shaken.included && shaken.parts.iter().zip(&shaken.live).any(|(part, live)| *live && part.effects),
        }
    }

    /// What a file of several modules gives out for one of them: what starts it, and its exports.
    pub(super) fn joined_exports(&mut self, root: ModuleId, place: usize) -> Vec<(String, Vec<Piece>)> {
        if self.graph.module(root).kind != ModuleKind::Esm {
            self.register(Key::Require(root), Some(root));
            return vec![(format!("__r{place}"), vec![Piece::Name(Key::Require(root))])];
        }
        self.register(Key::Namespace(root), Some(root));
        let mut out = vec![(format!("__n{place}"), vec![Piece::Name(Key::Namespace(root))])];
        if self.joined.lazy.contains(&root) {
            self.register(Key::Init(root), Some(root));
            out.push((format!("__i{place}"), vec![Piece::Name(Key::Init(root))]));
        }
        out
    }

    /// Notes what is used by those that load a module which needs no file.
    pub(super) fn register_eager(&mut self) {
        let graph = self.graph;
        for module in graph.modules.iter().filter(|_| !self.joined.eager.is_empty()).collect::<Vec<_>>() {
            for (request, edge) in module.record.requests.iter().zip(&module.edges) {
                let (RequestKind::Dynamic, Edge::Module(target)) = (request.kind, edge) else { continue };
                if !self.included(module.id) || !self.joined.eager.contains(target) {
                    continue;
                }
                if graph.module(*target).kind == ModuleKind::Esm {
                    self.register(Key::Namespace(*target), Some(module.id));
                    self.register(Key::Init(*target), Some(module.id));
                } else {
                    self.register(Key::Require(*target), Some(module.id));
                }
            }
        }
    }

    /// `import()` of a module that needs no file.
    pub(super) fn load_eager(&self, id: ModuleId, names: &super::Names) -> String {
        let value = if self.graph.module(id).kind == ModuleKind::Esm {
            let start = if self.wrapped.contains(&id) { format!("{}(), ", names[&Key::Init(id)]) } else { String::new() };
            format!("({start}{})", names[&Key::Namespace(id)])
        } else {
            format!("({{ default: {}() }})", names[&Key::Require(id)])
        };
        format!("Promise.resolve().then({})", self.returning("", &value))
    }

    /// What follows the load of a file that holds several: the one that is asked for starts, and its exports are the answer.
    pub(super) fn of_joined(&self, id: ModuleId, place: usize) -> String {
        let value = if self.graph.module(id).kind != ModuleKind::Esm {
            format!("({{ default: m.__r{place}() }})")
        } else if self.joined.lazy.contains(&id) {
            format!("(m.__i{place}(), m.__n{place})")
        } else {
            format!("m.__n{place}")
        };
        format!(".then({})", self.returning("m", &value))
    }

    fn returning(&self, param: &str, value: &str) -> String {
        match (self.legacy, param) {
            (true, _) => format!("function ({param}) {{ return {value}; }}"),
            (false, "") => format!("() => {value}"),
            (false, _) => format!("({param}) => {value}"),
        }
    }
}
