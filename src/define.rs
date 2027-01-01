//! `--define`: global expressions replaced by constants (`process.env.NODE_ENV` by
//! `"production"`), and the folding of constants that tells which branch of an `if`, a `?:` or
//! a `&&` can never run. Code behind a branch that never runs is left out of the bundle, and
//! so are the modules only it loads.

use crate::ast::{flags, Ast, BinOp, NodeId, NodeKind, UnaryOp};
use crate::semantic::Semantic;

/// A value known while bundling.
#[derive(Clone, Debug, PartialEq)]
pub enum Const {
    Undefined,
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
}

/// `ToInt32`: the number as a 32-bit integer, wrapping.
pub(crate) fn to_int32(n: f64) -> i32 {
    if !n.is_finite() {
        return 0;
    }
    (n.trunc().rem_euclid(4294967296.0) as u64 as u32) as i32
}

/// The value of `left op right` for two constants, when JavaScript's answer is the plain one: numbers, and `+` on two strings or a string and an integer.
pub(crate) fn arithmetic(op: BinOp, l: &Const, r: &Const) -> Option<Const> {
    if let (BinOp::Add, Const::Str(_), _) | (BinOp::Add, _, Const::Str(_)) = (op, l, r) {
        let (a, b) = (l.to_text()?, r.to_text()?);
        return Some(Const::Str(a + &b));
    }
    let (Const::Num(a), Const::Num(b)) = (l, r) else { return None };
    let (a, b) = (*a, *b);
    let num = |v: f64| Some(Const::Num(v));
    match op {
        BinOp::Add => num(a + b),
        BinOp::Sub => num(a - b),
        BinOp::Mul => num(a * b),
        BinOp::Div => num(a / b),
        BinOp::Rem => num(a % b),
        // `**` has cases where JavaScript and Rust differ (`1 ** Infinity`, `NaN ** 0`): whole numbers only.
        BinOp::Exp => (a.fract() == 0.0 && b.fract() == 0.0 && (0.0..=64.0).contains(&b) && a.abs() <= 1e6).then(|| Const::Num(crate::pow::pow(a, b))),
        BinOp::BitOr => num((to_int32(a) | to_int32(b)) as f64),
        BinOp::BitAnd => num((to_int32(a) & to_int32(b)) as f64),
        BinOp::BitXor => num((to_int32(a) ^ to_int32(b)) as f64),
        BinOp::Shl => num((to_int32(a).wrapping_shl(to_int32(b) as u32 & 31)) as f64),
        BinOp::Shr => num((to_int32(a) >> (to_int32(b) as u32 & 31)) as f64),
        BinOp::UShr => num(((to_int32(a) as u32) >> (to_int32(b) as u32 & 31)) as f64),
        BinOp::Lt => Some(Const::Bool(a < b)),
        BinOp::Le => Some(Const::Bool(a <= b)),
        BinOp::Gt => Some(Const::Bool(a > b)),
        BinOp::Ge => Some(Const::Bool(a >= b)),
        _ => None,
    }
}

impl Const {
    /// The value as the text `String(value)` gives, where that is plain: strings, `true`, `false`, `null`, `undefined`, and whole numbers.
    pub fn to_text(&self) -> Option<String> {
        match self {
            Const::Str(s) => Some(s.clone()),
            Const::Bool(b) => Some(b.to_string()),
            Const::Null => Some("null".to_string()),
            Const::Undefined => Some("undefined".to_string()),
            Const::Num(n) if n.fract() == 0.0 && n.abs() < 9007199254740992.0 => Some(format!("{}", *n as i64)),
            Const::Num(_) => None,
        }
    }

    pub fn truthy(&self) -> bool {
        match self {
            Const::Undefined | Const::Null => false,
            Const::Bool(b) => *b,
            Const::Num(n) => *n != 0.0 && !n.is_nan(),
            Const::Str(s) => !s.is_empty(),
        }
    }

    pub fn nullish(&self) -> bool {
        matches!(self, Const::Undefined | Const::Null)
    }

    fn type_name(&self) -> &'static str {
        match self {
            Const::Undefined => "undefined",
            Const::Null => "object",
            Const::Bool(_) => "boolean",
            Const::Num(_) => "number",
            Const::Str(_) => "string",
        }
    }

    /// `===`. Numbers compare as numbers, so NaN differs from itself.
    fn strictly_equals(&self, other: &Const) -> bool {
        match (self, other) {
            (Const::Num(a), Const::Num(b)) => a == b,
            (a, b) => a == b,
        }
    }

    /// `==`, where the answer is plain; `None` where the types differ in a way that needs
    /// JavaScript's conversions.
    fn loosely_equals(&self, other: &Const) -> Option<bool> {
        if std::mem::discriminant(self) == std::mem::discriminant(other) {
            return Some(self.strictly_equals(other));
        }
        match (self.nullish(), other.nullish()) {
            (true, true) => Some(true),
            (true, false) | (false, true) => Some(false),
            _ => None,
        }
    }
}

/// One definition: the expression `path` stands for `text`.
#[derive(Clone, Debug)]
pub struct Define {
    path: Vec<String>,
    /// The replacement, as source.
    pub text: String,
    /// The replacement is not a single token or name, so it goes in parentheses.
    pub wrap: bool,
    /// What the replacement is, when it is a constant.
    pub value: Option<Const>,
}

impl Define {
    /// `key` is a name or a dotted chain (`process.env.NODE_ENV`, `import.meta.env.MODE`);
    /// `value` is a JSON-like constant, another name, or any other expression.
    pub fn parse(key: &str, value: &str) -> Result<Define, String> {
        let mut path: Vec<String> = Vec::new();
        for part in key.trim().split('.') {
            if !is_name(part) {
                return Err(format!("'{key}' is not a name or a dotted chain of names"));
            }
            path.push(part.to_string());
        }
        // `import.meta` is one root.
        if path.len() >= 2 && path[0] == "import" && path[1] == "meta" {
            path.splice(0..2, ["import.meta".to_string()]);
        } else if path[0] == "import" {
            return Err(format!("'{key}' is not a name or a dotted chain of names"));
        }
        let value = value.trim();
        if value.is_empty() {
            return Err(format!("'{key}' needs a value"));
        }
        let (text, wrap, constant) = match value {
            "true" => ("true".to_string(), false, Some(Const::Bool(true))),
            "false" => ("false".to_string(), false, Some(Const::Bool(false))),
            "null" => ("null".to_string(), false, Some(Const::Null)),
            "undefined" => ("void 0".to_string(), true, Some(Const::Undefined)),
            _ => {
                let bytes = value.as_bytes();
                let quoted = bytes.len() >= 2 && matches!(bytes[0], b'"' | b'\'') && bytes[bytes.len() - 1] == bytes[0];
                if quoted {
                    match crate::literal::cook_string(&value[1..value.len() - 1], false) {
                        Ok(s) => (quote(&s), false, Some(Const::Str(s))),
                        Err(e) => return Err(format!("the value of '{key}': {e}")),
                    }
                } else if let Some(n) = value.parse::<f64>().ok().filter(|n| n.is_finite()) {
                    (value.to_string(), true, Some(Const::Num(n)))
                } else {
                    (value.to_string(), !value.split('.').all(is_name), None)
                }
            }
        };
        Ok(Define { path, text, wrap, value: constant })
    }

    /// The replacement as it is written in place of an expression.
    pub fn replacement(&self) -> String {
        if self.wrap {
            format!("({})", self.text)
        } else {
            self.text.clone()
        }
    }
}

fn is_name(part: &str) -> bool {
    let mut chars = part.chars();
    matches!(chars.next(), Some(c) if c == '_' || c == '$' || c.is_ascii_alphabetic()) && chars.all(|c| c == '_' || c == '$' || c.is_ascii_alphanumeric())
}

fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{2028}' || c == '\u{2029}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The definitions of a build.
#[derive(Clone, Debug, Default)]
pub struct Defines {
    list: Vec<Define>,
    /// The properties of objects that nothing writes, in the module these definitions are for (see `frozen`).
    frozen: Option<std::sync::Arc<crate::frozen::ModuleTable>>,
    /// Reads of names inside one function that have one value (`const mode = 'fast'`), by the node that reads: see `compress::local_values`.
    idents: Option<std::sync::Arc<crate::fxhash::FastMap<NodeId, Const>>>,
    /// The functions and constructors every JavaScript engine that runs ES2015 has (`typeof Object.is` is `"function"`): set where the output is not ES5.
    /// Nothing newer than ES2015 is in the table, as the target is not known to be more than that.
    builtins: bool,
}

/// A branch that never runs, and what stands in its place.
#[derive(Clone, Copy, Debug)]
pub struct Dead {
    pub node: NodeId,
    pub replacement: &'static str,
}

impl Defines {
    pub fn add(&mut self, define: Define) {
        // A later definition of the same expression wins.
        self.list.retain(|d| d.path != define.path);
        self.list.push(define);
    }

    /// A definition that stands unless one for the same expression is already there (what the user wrote wins over a default).
    pub fn add_default(&mut self, define: Define) {
        if !self.list.iter().any(|d| d.path == define.path) {
            self.list.push(define);
        }
    }

    /// What the user defined as `import.meta.env.NAME`: the name and the expression, for the object `import.meta.env` to hold too.
    pub fn env_overrides(&self) -> Vec<(String, String)> {
        self.list.iter().filter(|d| d.path.len() == 3 && d.path[0] == "import.meta" && d.path[1] == "env").map(|d| (d.path[2].clone(), d.replacement())).collect()
    }

    /// What the definitions put in place, as source and as the texts they stand for.
    pub fn texts(&self) -> impl Iterator<Item = &str> {
        self.list.iter().flat_map(|d| [Some(d.text.as_str()), d.value.as_ref().and_then(|v| if let Const::Str(text) = v { Some(text.as_str()) } else { None })]).flatten()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty() && self.frozen.is_none()
    }

    /// These definitions, and in one module the properties of the objects that nothing writes.
    pub fn with_frozen(&self, table: &std::sync::Arc<crate::frozen::ModuleTable>) -> Defines {
        Defines { list: self.list.clone(), frozen: Some(table.clone()), idents: self.idents.clone(), builtins: self.builtins }
    }

    /// These definitions, and the value of each read of a name that has one (`compress::local_values`).
    pub fn with_idents(&self, idents: std::sync::Arc<crate::fxhash::FastMap<NodeId, Const>>) -> Defines {
        Defines { list: self.list.clone(), frozen: self.frozen.clone(), idents: (!idents.is_empty()).then_some(idents), builtins: self.builtins }
    }

    /// These definitions know the built-ins of ES2015 (see `builtin_function`).
    pub fn with_builtins(mut self, on: bool) -> Defines {
        self.builtins = on;
        self
    }

    /// What `typeof` says of a built-in of ES2015 that is not a function: `Reflect`, `Math` and `JSON` are objects, `Symbol.iterator` is a symbol.
    fn builtin_kind(&self, ast: &Ast, sem: &Semantic, node: NodeId) -> Option<&'static str> {
        if !self.builtins {
            return None;
        }
        let global = |n: NodeId| match ast[n].kind {
            NodeKind::Ident(a) if sem.symbol_of(n).is_none() && self.lookup(ast, sem, n).is_none() => Some(ast.atom(a)),
            _ => None,
        };
        match ast[node].kind {
            NodeKind::Ident(_) => global(node).and_then(|name| matches!(name, "Reflect" | "Math" | "JSON").then_some("object")),
            NodeKind::Member { object, prop } if !ast[node].has(flags::COMPUTED) && !ast[node].has(flags::OPTIONAL) => {
                let (Some("Symbol"), NodeKind::PropName(p)) = (global(object), ast[prop].kind) else { return None };
                matches!(ast.atom(p), "iterator" | "hasInstance" | "toPrimitive" | "toStringTag" | "species" | "isConcatSpreadable" | "unscopables" | "match" | "replace" | "search" | "split").then_some("symbol")
            }
            _ => None,
        }
    }

    /// Whether `node` is a name or a static member that is a function in every engine of ES2015 and later, with nothing declared by that name:
    /// `Object.is`, `Math.clz32`, `Symbol`, `Promise.resolve`. Only the plain functions that a library tests for before it uses a polyfill.
    pub(crate) fn builtin_function(&self, ast: &Ast, sem: &Semantic, node: NodeId) -> bool {
        if !self.builtins {
            return false;
        }
        let global = |n: NodeId| match ast[n].kind {
            NodeKind::Ident(a) if sem.symbol_of(n).is_none() && self.lookup(ast, sem, n).is_none() => Some(ast.atom(a)),
            _ => None,
        };
        match ast[node].kind {
            NodeKind::Ident(_) => global(node).is_some_and(|name| matches!(name, "Symbol" | "Promise" | "Map" | "Set" | "WeakMap" | "WeakSet" | "Proxy" | "ArrayBuffer" | "DataView" | "Int8Array" | "Uint8Array" | "Uint8ClampedArray" | "Int16Array" | "Uint16Array" | "Int32Array" | "Uint32Array" | "Float32Array" | "Float64Array")),
            NodeKind::Member { object, prop } if !ast[node].has(flags::COMPUTED) && !ast[node].has(flags::OPTIONAL) => {
                let (Some(object), NodeKind::PropName(p)) = (global(object), ast[prop].kind) else { return false };
                let prop = ast.atom(p);
                match object {
                    "Object" => matches!(prop, "is" | "assign" | "keys" | "create" | "freeze" | "getPrototypeOf" | "setPrototypeOf" | "defineProperty" | "defineProperties" | "getOwnPropertyNames" | "getOwnPropertyDescriptor" | "getOwnPropertySymbols" | "isFrozen"),
                    "Array" => matches!(prop, "isArray" | "from" | "of"),
                    "Math" => matches!(prop, "clz32" | "trunc" | "sign" | "imul" | "fround" | "hypot" | "log2" | "log10" | "log1p" | "expm1" | "cbrt" | "sinh" | "cosh" | "tanh" | "asinh" | "acosh" | "atanh"),
                    "Number" => matches!(prop, "isNaN" | "isFinite" | "isInteger" | "isSafeInteger" | "parseFloat" | "parseInt"),
                    "String" => matches!(prop, "fromCodePoint" | "raw"),
                    "Symbol" => matches!(prop, "for" | "keyFor"),
                    "Reflect" => matches!(prop, "ownKeys" | "apply" | "construct" | "defineProperty" | "deleteProperty" | "get" | "getOwnPropertyDescriptor" | "getPrototypeOf" | "has" | "isExtensible" | "preventExtensions" | "set" | "setPrototypeOf"),
                    "Promise" => matches!(prop, "resolve" | "reject" | "all" | "race"),
                    "JSON" => matches!(prop, "parse" | "stringify"),
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// The value of `object.prop` when `object` is a name for an object that nothing writes and the property has a known value.
    pub fn frozen_value(&self, ast: &Ast, sem: &Semantic, node: NodeId) -> Option<&Const> {
        let table = self.frozen.as_ref()?;
        let NodeKind::Member { object, .. } = ast[node].kind else { return None };
        if !matches!(ast[object].kind, NodeKind::Ident(_)) {
            return None;
        }
        table.get(&sem.symbol_of(object)?)?.get(crate::frozen::member_name(ast, node)?)
    }

    /// The value of the name `node` when it is an import of a constant (see `frozen`).
    fn imported_constant(&self, sem: &Semantic, node: NodeId) -> Option<&Const> {
        self.frozen.as_ref()?.get(&sem.symbol_of(node)?)?.get(crate::frozen::ITSELF)
    }

    /// The definition that `node` is an instance of: a name nothing declares, or a chain of
    /// property reads on one, written as a definition's key.
    pub fn lookup(&self, ast: &Ast, sem: &Semantic, node: NodeId) -> Option<&Define> {
        if self.list.is_empty() {
            return None;
        }
        // Down to what the path starts with. Most start with a name of the program, which is no define: nothing more is looked at.
        let mut at = node;
        let mut length = 1;
        let first = loop {
            match ast[at].kind {
                NodeKind::Member { object, .. } => {
                    member_name(ast, at)?;
                    length += 1;
                    at = object;
                }
                NodeKind::Ident(_) if sem.symbol_of(at).is_some() => return None,
                NodeKind::Ident(a) => break ast.atom(a),
                NodeKind::ImportMeta => break "import.meta",
                _ => return None,
            }
        };
        self.list.iter().find(|d| {
            if d.path.len() != length || d.path[0] != first {
                return false;
            }
            let mut at = node;
            d.path[1..].iter().rev().all(|name| {
                let NodeKind::Member { object, .. } = ast[at].kind else { return false };
                let same = member_name(ast, at).is_some_and(|a| ast.atom(a) == name.as_str());
                at = object;
                same
            })
        })
    }

    /// `const { A, B } = process.env` where `process.env` is defined as `{}` and `process.env.A` has a value of its own: the object that has those the
    /// pattern reads.
    pub fn object_read_by(&self, ast: &Ast, sem: &Semantic, pattern: NodeId, init: NodeId) -> Option<String> {
        let NodeKind::ObjectPattern(list) = ast[pattern].kind else { return None };
        let whole = self.lookup(ast, sem, init).filter(|d| d.text == "{}")?;
        let mut read: Vec<String> = Vec::new();
        for &prop in ast.list(list) {
            let NodeKind::PatternProp { key, .. } = ast[prop].kind else { continue };
            let NodeKind::PropName(name) = ast[key].kind else { continue };
            if ast[prop].has(crate::ast::flags::COMPUTED) {
                continue;
            }
            let name = ast.atom(name);
            let own = self.list.iter().find(|d| d.path.len() == whole.path.len() + 1 && d.path.starts_with(&whole.path) && d.path.last().is_some_and(|last| last == name));
            if let Some(own) = own {
                read.push(format!("{name}: {}", own.replacement()));
            }
        }
        (!read.is_empty()).then(|| format!("({{ {} }})", read.join(", ")))
    }

    /// The value of `node` when it is a constant: a literal, a defined expression whose value is
    /// one, or an operator on those.
    pub fn eval(&self, ast: &Ast, sem: &Semantic, node: NodeId) -> Option<Const> {
        self.value(ast, sem, node, false, 0)
    }

    /// As `eval`, and arithmetic, comparisons, `~`, `+` on strings and template literals of constants are worked out too: what the minifier writes
    /// in place of an expression that has one value.
    pub fn fold(&self, ast: &Ast, sem: &Semantic, node: NodeId) -> Option<Const> {
        self.value(ast, sem, node, true, 0)
    }

    fn value(&self, ast: &Ast, sem: &Semantic, node: NodeId, full: bool, depth: u16) -> Option<Const> {
        // A sum of 50,000 terms is a tree that deep, and this runs on a worker's small stack: past a few levels the answer is no constant.
        if depth > 40 {
            return None;
        }
        match ast[node].kind {
            NodeKind::Null => Some(Const::Null),
            NodeKind::Bool(b) => Some(Const::Bool(b)),
            NodeKind::Num(n) => Some(Const::Num(n.get())),
            NodeKind::Str(a) => (!ast.lossy(a)).then(|| Const::Str(ast.atom(a).to_string())),
            NodeKind::Ident(a) if ast.atom(a) == "undefined" && sem.symbol_of(node).is_none() && self.lookup(ast, sem, node).is_none() => Some(Const::Undefined),
            NodeKind::Ident(_) if self.idents.as_ref().is_some_and(|i| i.contains_key(&node)) => self.idents.as_ref().and_then(|i| i.get(&node)).cloned(),
            NodeKind::Member { .. } => match self.frozen_value(ast, sem, node) {
                Some(value) => Some(value.clone()),
                None => self.lookup(ast, sem, node)?.value.clone(),
            },
            NodeKind::Ident(_) => match self.imported_constant(sem, node) {
                Some(value) => Some(value.clone()),
                None => self.lookup(ast, sem, node)?.value.clone(),
            },
            NodeKind::ImportMeta => self.lookup(ast, sem, node)?.value.clone(),
            NodeKind::Unary { op, arg } => match op {
                UnaryOp::Not => Some(Const::Bool(!self.value(ast, sem, arg, full, depth + 1)?.truthy())),
                UnaryOp::Typeof if self.builtin_function(ast, sem, arg) => Some(Const::Str("function".to_string())),
                UnaryOp::Typeof if self.builtin_kind(ast, sem, arg).is_some() => self.builtin_kind(ast, sem, arg).map(|k| Const::Str(k.to_string())),
                UnaryOp::Typeof => Some(Const::Str(self.value(ast, sem, arg, full, depth + 1)?.type_name().to_string())),
                UnaryOp::Void => self.value(ast, sem, arg, full, depth + 1).map(|_| Const::Undefined),
                UnaryOp::Neg => match self.value(ast, sem, arg, full, depth + 1)? {
                    Const::Num(n) => Some(Const::Num(-n)),
                    _ => None,
                },
                UnaryOp::BitNot if full => match self.value(ast, sem, arg, full, depth + 1)? {
                    Const::Num(n) => Some(Const::Num(!to_int32(n) as f64)),
                    _ => None,
                },
                UnaryOp::Pos if full => match self.value(ast, sem, arg, full, depth + 1)? {
                    Const::Num(n) => Some(Const::Num(n)),
                    _ => None,
                },
                _ => None,
            },
            NodeKind::Binary { op, left, right } => match op {
                BinOp::LogAnd | BinOp::LogOr | BinOp::Nullish => {
                    let l = self.value(ast, sem, left, full, depth + 1)?;
                    let keeps_left = match op {
                        BinOp::LogAnd => !l.truthy(),
                        BinOp::LogOr => l.truthy(),
                        _ => !l.nullish(),
                    };
                    if keeps_left {
                        Some(l)
                    } else {
                        self.value(ast, sem, right, full, depth + 1)
                    }
                }
                BinOp::StrictEq | BinOp::StrictNe | BinOp::Eq | BinOp::Ne => {
                    let (l, r) = (self.value(ast, sem, left, full, depth + 1)?, self.value(ast, sem, right, full, depth + 1)?);
                    let equal = if matches!(op, BinOp::StrictEq | BinOp::StrictNe) { l.strictly_equals(&r) } else { l.loosely_equals(&r)? };
                    Some(Const::Bool(equal == matches!(op, BinOp::StrictEq | BinOp::Eq)))
                }
                _ if full => {
                    let (l, r) = (self.value(ast, sem, left, full, depth + 1)?, self.value(ast, sem, right, full, depth + 1)?);
                    arithmetic(op, &l, &r)
                }
                _ => None,
            },
            // `a?.b.c` is `undefined` when what stands before the first `?.` that can be told is `null` or `undefined`.
            NodeKind::Chain(inner) => {
                let mut at = inner;
                loop {
                    let next = match ast[at].kind {
                        NodeKind::Member { object, .. } => object,
                        NodeKind::Call { callee, .. } => callee,
                        _ => return None,
                    };
                    if ast[at].has(crate::ast::flags::OPTIONAL) && self.value(ast, sem, next, full, depth + 1).is_some_and(|c| c.nullish()) {
                        return Some(Const::Undefined);
                    }
                    at = next;
                }
            }
            NodeKind::Template { quasis, exprs } if full => {
                let (quasis, exprs) = (ast.list(quasis), ast.list(exprs));
                let mut out = String::new();
                for (i, &q) in quasis.iter().enumerate() {
                    let NodeKind::TemplateElement { cooked: Some(c), .. } = ast[q].kind else { return None };
                    if ast.lossy(c) {
                        return None;
                    }
                    out.push_str(ast.atom(c));
                    if let Some(&e) = exprs.get(i) {
                        out.push_str(&self.value(ast, sem, e, full, depth + 1)?.to_text()?);
                    }
                }
                Some(Const::Str(out))
            }
            NodeKind::Conditional { test, cons, alt } => {
                let test = self.value(ast, sem, test, full, depth + 1)?;
                self.value(ast, sem, if test.truthy() { cons } else { alt }, full, depth + 1)
            }
            _ => None,
        }
    }

    /// Whether `node` is truthy every time or falsy every time. This is known for more than what has a known value: `x && false` is falsy
    /// whatever `x` is. Evaluating `node` may still do something, so a caller that removes `node` itself has to check that.
    pub fn truthiness(&self, ast: &Ast, sem: &Semantic, node: NodeId) -> Option<bool> {
        self.truth(ast, sem, node, 0)
    }

    fn truth(&self, ast: &Ast, sem: &Semantic, node: NodeId, depth: u16) -> Option<bool> {
        if depth > 40 {
            return None;
        }
        if let Some(value) = self.eval(ast, sem, node) {
            return Some(value.truthy());
        }
        if self.builtin_function(ast, sem, node) {
            return Some(true);
        }
        match ast[node].kind {
            NodeKind::Unary { op: UnaryOp::Not, arg } => self.truth(ast, sem, arg, depth + 1).map(|t| !t),
            NodeKind::Binary { op: op @ (BinOp::LogAnd | BinOp::LogOr), left, right } => {
                // The truthiness that one side alone settles: `false` for `&&`, `true` for `||`.
                let settles = op == BinOp::LogOr;
                let l = self.truth(ast, sem, left, depth + 1);
                if l == Some(settles) {
                    return l;
                }
                match self.truth(ast, sem, right, depth + 1) {
                    Some(r) if r == settles => Some(r),
                    r => l.and(r),
                }
            }
            _ => None,
        }
    }

    /// The part of `node` that can never run, when `node` is an `if`, a `?:` or a `&&`, `||`,
    /// `??` whose condition is a constant.
    #[inline]
    pub fn dead_branch(&self, ast: &Ast, sem: &Semantic, node: NodeId) -> Option<Dead> {
        // (Asked about every node of a program, and nearly all are none of these.)
        match ast[node].kind {
            NodeKind::If { .. } | NodeKind::Conditional { .. } | NodeKind::Binary { op: BinOp::LogAnd | BinOp::LogOr | BinOp::Nullish, .. } => self.branch_of(ast, sem, node),
            _ => None,
        }
    }

    fn branch_of(&self, ast: &Ast, sem: &Semantic, node: NodeId) -> Option<Dead> {
        match ast[node].kind {
            NodeKind::If { test, cons, alt } => {
                let taken = self.truthiness(ast, sem, test)?;
                let dead = if taken { alt? } else { cons };
                // A `var` in it would still be declared.
                if crate::compress::var_escapes(ast, sem, dead) {
                    return None;
                }
                Some(Dead { node: dead, replacement: "{}" })
            }
            NodeKind::Conditional { test, cons, alt } => {
                let taken = self.truthiness(ast, sem, test)?;
                Some(Dead { node: if taken { alt } else { cons }, replacement: "0" })
            }
            NodeKind::Binary { op: op @ (BinOp::LogAnd | BinOp::LogOr | BinOp::Nullish), left, right } => {
                let skips_right = match op {
                    BinOp::LogAnd => !self.truthiness(ast, sem, left)?,
                    BinOp::LogOr => self.truthiness(ast, sem, left)?,
                    _ => !self.eval(ast, sem, left)?.nullish(),
                };
                skips_right.then_some(Dead { node: right, replacement: "0" })
            }
            _ => None,
        }
    }

    /// The statements of a block, or of a `case`, that can never run because one before them always leaves: a `return`, or an `if` with a constant
    /// condition that does. None when something else refers to what they declare: functions and `var`s are there before the block runs.
    #[inline]
    pub fn dead_rest<'a>(&self, ast: &'a Ast, sem: &Semantic, node: NodeId) -> Option<&'a [NodeId]> {
        match ast[node].kind {
            NodeKind::Block(list) | NodeKind::Case { body: list, .. } => self.rest_of(ast, sem, ast.list(list)),
            _ => None,
        }
    }

    fn rest_of<'a>(&self, ast: &'a Ast, sem: &Semantic, list: &'a [NodeId]) -> Option<&'a [NodeId]> {
        let (_, before) = list.split_last()?;
        let at = before.iter().position(|&s| self.leaves(ast, sem, s, 0))?;
        let rest = &list[at + 1..];
        // Nothing but functions: they are written after the `return` to be used before it (all of TypeScript's checker is).
        if rest.iter().all(|&s| matches!(ast[s].kind, NodeKind::Function { .. } | NodeKind::Empty)) {
            return None;
        }
        (!crate::compress::names_escape(ast, sem, rest)).then_some(rest)
    }

    /// Whether nothing after the statement `s` in its list ever runs.
    fn leaves(&self, ast: &Ast, sem: &Semantic, s: NodeId, depth: u8) -> bool {
        if depth > 8 {
            return false;
        }
        match ast[s].kind {
            NodeKind::Return(_) | NodeKind::Throw(_) | NodeKind::Break(_) | NodeKind::Continue(_) => true,
            // (Its last statement tells: what follows one that leaves is rarely written, and goes when this block is looked at.)
            NodeKind::Block(list) => ast.list(list).last().is_some_and(|&s| self.leaves(ast, sem, s, depth + 1)),
            NodeKind::If { test, cons, alt } => {
                let (first, second) = (self.leaves(ast, sem, cons, depth + 1), alt.is_some_and(|a| self.leaves(ast, sem, a, depth + 1)));
                (first && second) || ((first || second) && self.truthiness(ast, sem, test) == Some(first))
            }
            _ => false,
        }
    }
}

/// The property a member expression names, when that is written out and the access is not optional.
fn member_name(ast: &Ast, node: NodeId) -> Option<crate::ast::Atom> {
    let NodeKind::Member { prop, .. } = ast[node].kind else { return None };
    if ast[node].has(flags::OPTIONAL) {
        return None;
    }
    match ast[prop].kind {
        NodeKind::PropName(a) if !ast[node].has(flags::COMPUTED) => Some(a),
        NodeKind::Str(a) if ast[node].has(flags::COMPUTED) => Some(a),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::{parse, ParseOptions};
    use crate::ast::NodeKind;

    fn defines(pairs: &[(&str, &str)]) -> Defines {
        let mut d = Defines::default();
        for (k, v) in pairs {
            d.add(Define::parse(k, v).expect("define"));
        }
        d
    }

    /// The constant value of the program `source`, an expression statement.
    fn value(d: &Defines, source: &str) -> Option<Const> {
        let parsed = parse(source, ParseOptions::new(true)).expect("parse");
        let NodeKind::Program(list) = parsed.ast[parsed.ast.root].kind else { panic!() };
        let stmt = parsed.ast.list(list)[0];
        let NodeKind::ExprStmt(e) = parsed.ast[stmt].kind else { panic!("{:?}", parsed.ast[stmt].kind) };
        d.eval(&parsed.ast, &parsed.semantic, e)
    }

    #[test]
    fn values_are_read_as_constants() {
        let prod = defines(&[("process.env.NODE_ENV", "\"production\""), ("DEBUG", "false"), ("import.meta.env.MODE", "'x'"), ("N", "3")]);
        assert_eq!(value(&prod, "process.env.NODE_ENV"), Some(Const::Str("production".into())));
        assert_eq!(value(&prod, "process.env.NODE_ENV === 'production'"), Some(Const::Bool(true)));
        assert_eq!(value(&prod, "process.env['NODE_ENV'] !== 'production'"), Some(Const::Bool(false)));
        assert_eq!(value(&prod, "!DEBUG"), Some(Const::Bool(true)));
        assert_eq!(value(&prod, "DEBUG || N"), Some(Const::Num(3.0)));
        assert_eq!(value(&prod, "import.meta.env.MODE == 'x'"), Some(Const::Bool(true)));
        assert_eq!(value(&prod, "typeof DEBUG"), Some(Const::Str("boolean".into())));
        assert_eq!(value(&prod, "process.env.OTHER"), None);
        assert_eq!(value(&prod, "process.env.NODE_ENV === other"), None);
        assert_eq!(value(&prod, "N == null"), Some(Const::Bool(false)));
        assert_eq!(value(&prod, "undefined == null"), Some(Const::Bool(true)));
    }

    #[test]
    fn a_declared_name_is_not_the_global() {
        let d = defines(&[("DEBUG", "true")]);
        let parsed = parse("function f(DEBUG) { return DEBUG; } DEBUG;", ParseOptions::new(true)).expect("parse");
        let mut seen = Vec::new();
        for i in 1..=parsed.ast.node_count() {
            let id = parsed.ast.node_id(i);
            if matches!(parsed.ast[id].kind, NodeKind::Ident(_)) {
                seen.push(d.lookup(&parsed.ast, &parsed.semantic, id).is_some());
            }
        }
        assert_eq!(seen, vec![false, true]);
    }

    #[test]
    fn branches_that_never_run_are_found() {
        let d = defines(&[("PROD", "true")]);
        let parsed = parse("if (PROD) a(); else b(); PROD ? c() : d(); PROD && e(); !PROD && f();", ParseOptions::new(true)).expect("parse");
        let mut dead = Vec::new();
        for i in 1..=parsed.ast.node_count() {
            let id = parsed.ast.node_id(i);
            if let Some(x) = d.dead_branch(&parsed.ast, &parsed.semantic, id) {
                let span = parsed.ast[x.node].span;
                dead.push((&"if (PROD) a(); else b(); PROD ? c() : d(); PROD && e(); !PROD && f();"[span.start as usize..span.end as usize], x.replacement));
            }
        }
        dead.sort();
        assert_eq!(dead, vec![("b();", "{}"), ("d()", "0"), ("f()", "0")]);
    }

    #[test]
    fn parsing_values() {
        assert_eq!(Define::parse("a.b", "\"x\\ny\"").unwrap().text, "\"x\\ny\"");
        assert_eq!(Define::parse("a", "undefined").unwrap().replacement(), "(void 0)");
        assert_eq!(Define::parse("a", "other.name").unwrap().replacement(), "other.name");
        assert_eq!(Define::parse("a", "{\"k\":1}").unwrap().replacement(), "({\"k\":1})");
        assert!(Define::parse("a-b", "1").is_err());
        assert!(Define::parse("a", "").is_err());
        assert!(Define::parse("import.x", "1").is_err());
    }
}
