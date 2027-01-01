//! Style sheets for the browsers of `--target`: what one of them does not read is written in a way that it does.
//!
//! Nested rules are written out, `:is()` and `:not()` with a list as more selectors, ranges in media queries as `min-` and `max-`, `inset` and
//! the logical shorthands as their longhands, and newer colors as `#rrggbb`. A property or value that a browser has only with a prefix gets
//! one. What cannot be said for an older browser (a custom property in a shorthand, `@layer`, `@container`) stays as it is.
//!
//! Only rules that need a change are written anew; all others keep their text. The places for a source map move along.

use crate::css::{is_ident_char, skip_to, split_at_top, url_end};
use crate::css_color::{number, Color};

type Version = (u16, u16);
/// Versions of chrome, edge, firefox, safari, ios and opera.
type Versions = [Version; 6];

const NAMES: [&str; 6] = ["chrome", "edge", "firefox", "safari", "ios", "opera"];
const NEVER: Version = (u16::MAX, 0);
const NONE: Version = (0, 0);

// The first versions that have a feature, from the compatibility tables of MDN (@mdn/browser-compat-data) and caniuse.
const NESTING: Versions = [(120, 0), (120, 0), (117, 0), (17, 2), (17, 2), (106, 0)];
const IS: Versions = [(88, 0), (88, 0), (78, 0), (14, 0), (14, 0), (75, 0)];
const NOT_LIST: Versions = [(88, 0), (88, 0), (84, 0), (9, 0), (9, 0), (75, 0)];
const RANGE: Versions = [(104, 0), (104, 0), (63, 0), (16, 4), (16, 4), (91, 0)];
const INSET: Versions = [(87, 0), (87, 0), (66, 0), (14, 1), (14, 5), (73, 0)];
const OVERFLOW: Versions = [(68, 0), (79, 0), (61, 0), (13, 1), (13, 4), (55, 0)];
const DISPLAY: Versions = [(115, 0), (115, 0), (70, 0), (15, 0), (15, 0), (101, 0)];
const HEX_ALPHA: Versions = [(62, 0), (79, 0), (49, 0), (10, 0), (10, 0), (49, 0)];
const COLOR_SPACES: Versions = [(65, 0), (79, 0), (52, 0), (12, 1), (12, 2), (52, 0)];
const HWB: Versions = [(101, 0), (101, 0), (96, 0), (15, 0), (15, 0), (87, 0)];
const LAB: Versions = [(111, 0), (111, 0), (113, 0), (15, 0), (15, 0), (97, 0)];
const OKLAB: Versions = [(111, 0), (111, 0), (113, 0), (15, 4), (15, 4), (97, 0)];
const COLOR_MIX: Versions = [(111, 0), (111, 0), (113, 0), (16, 2), (16, 2), (97, 0)];

const MASK: Versions = [(120, 0), (120, 0), NONE, (15, 4), (15, 4), (106, 0)];
const EMPHASIS: Versions = [(99, 0), (99, 0), NONE, NONE, NONE, (85, 0)];

/// A property, the prefix some browsers want, and the first versions that read it without (nothing for a browser that never had the prefix).
const PREFIXED: &[(&str, &str, Versions)] = &[
    ("appearance", "-webkit-", [(84, 0), (84, 0), NONE, (15, 4), (15, 4), (70, 0)]),
    ("appearance", "-moz-", [NONE, NONE, (80, 0), NONE, NONE, NONE]),
    ("backdrop-filter", "-webkit-", [NONE, (79, 0), NONE, (18, 0), (18, 0), NONE]),
    ("box-decoration-break", "-webkit-", [(130, 0), (130, 0), NONE, NEVER, NEVER, (115, 0)]),
    ("clip-path", "-webkit-", [(55, 0), (79, 0), NONE, (9, 1), (9, 3), (42, 0)]),
    ("hyphens", "-webkit-", [NONE, NONE, NONE, (17, 0), (17, 0), NONE]),
    ("initial-letter", "-webkit-", [NONE, NONE, NONE, NEVER, NEVER, NONE]),
    ("mask", "-webkit-", MASK),
    ("mask-clip", "-webkit-", MASK),
    ("mask-composite", "-webkit-", MASK),
    ("mask-image", "-webkit-", MASK),
    ("mask-origin", "-webkit-", MASK),
    ("mask-position", "-webkit-", MASK),
    ("mask-repeat", "-webkit-", MASK),
    ("mask-size", "-webkit-", MASK),
    ("print-color-adjust", "-webkit-", [(136, 0), (136, 0), NONE, (15, 4), (15, 4), (121, 0)]),
    ("tab-size", "-moz-", [NONE, NONE, (91, 0), NONE, NONE, NONE]),
    ("text-decoration", "-webkit-", [NONE, NONE, NONE, NEVER, NEVER, NONE]),
    ("text-emphasis", "-webkit-", EMPHASIS),
    ("text-emphasis-color", "-webkit-", EMPHASIS),
    ("text-emphasis-position", "-webkit-", EMPHASIS),
    ("text-emphasis-style", "-webkit-", EMPHASIS),
    ("text-orientation", "-webkit-", [NONE, NONE, NONE, (14, 0), (14, 0), NONE]),
    ("text-size-adjust", "-webkit-", [(54, 0), (79, 0), NONE, NONE, NEVER, (41, 0)]),
    ("text-size-adjust", "-moz-", [NONE, NONE, NEVER, NONE, NONE, NONE]),
    ("user-select", "-webkit-", [(54, 0), (79, 0), NONE, NEVER, NEVER, (41, 0)]),
    ("user-select", "-moz-", [NONE, NONE, (69, 0), NONE, NONE, NONE]),
];

/// Values that some browsers have under another name.
const VALUES: &[(&str, &str, Versions)] = &[
    ("sticky", "-webkit-sticky", [NONE, NONE, NONE, (13, 0), (13, 0), NONE]),
    ("fit-content", "-moz-fit-content", [NONE, NONE, (94, 0), NONE, NONE, NONE]),
    ("min-content", "-moz-min-content", [NONE, NONE, (66, 0), NONE, NONE, NONE]),
    ("max-content", "-moz-max-content", [NONE, NONE, (66, 0), NONE, NONE, NONE]),
    ("stretch", "-webkit-fill-available", [(138, 0), (138, 0), NONE, NEVER, NEVER, (122, 0)]),
    ("stretch", "-moz-available", [NONE, NONE, NEVER, NONE, NONE, NONE]),
];

const SIZES: &[&str] = &["width", "height", "min-width", "min-height", "max-width", "max-height", "inline-size", "block-size", "min-inline-size", "min-block-size", "max-inline-size", "max-block-size"];

/// Selectors that some browsers have under another name. A list with a name that a browser does not know is dropped whole, so these get a
/// rule of their own.
const SELECTORS: &[(&str, &str, Versions)] = &[
    ("::file-selector-button", "::-webkit-file-upload-button", [(89, 0), (89, 0), NONE, (14, 1), (14, 5), (75, 0)]),
    (":fullscreen", ":-webkit-full-screen", [(71, 0), (79, 0), NONE, (16, 4), NONE, (58, 0)]),
    ("::placeholder", "::-webkit-input-placeholder", [(57, 0), (79, 0), NONE, (10, 1), (10, 3), (44, 0)]),
    ("::placeholder", "::-moz-placeholder", [NONE, NONE, (51, 0), NONE, NONE, NONE]),
];

/// A background image in several sizes: `-webkit-image-set()` takes only `url()`.
const IMAGE_SET: Versions = [(113, 0), (113, 0), NONE, (17, 0), (17, 0), (99, 0)];

/// The shorthands of two values and their longhands, with what they need.
const PAIRS: &[(&str, [&str; 2], Versions)] = &[
    ("margin-inline", ["margin-inline-start", "margin-inline-end"], INSET),
    ("margin-block", ["margin-block-start", "margin-block-end"], INSET),
    ("padding-inline", ["padding-inline-start", "padding-inline-end"], INSET),
    ("padding-block", ["padding-block-start", "padding-block-end"], INSET),
    ("inset-inline", ["inset-inline-start", "inset-inline-end"], INSET),
    ("inset-block", ["inset-block-start", "inset-block-end"], INSET),
    ("overflow", ["overflow-x", "overflow-y"], OVERFLOW),
];

/// The oldest browsers a style sheet must work in, from `--target`.
#[derive(Clone, Copy, Debug)]
pub struct Engines {
    oldest: [Option<Version>; 6],
    /// Internet Explorer: it has none of this.
    old: bool,
    nesting: bool,
    is: bool,
    not_list: bool,
    range: bool,
    colors: bool,
}

impl Engines {
    /// The browsers of a target such as `chrome80,safari13.1`; nothing when it names none.
    pub fn of(target: crate::target::Target) -> Option<Engines> {
        let mut engines = Engines { oldest: [None; 6], old: false, nesting: false, is: false, not_list: false, range: false, colors: false };
        for item in target.name().split(',') {
            let item: String = item.split_whitespace().collect();
            let at = item.find(|c: char| c.is_ascii_digit()).unwrap_or(item.len());
            let (name, version) = item.split_at(at);
            let name = if matches!(name, "ios_saf" | "ios-saf") { "ios" } else { name };
            engines.old |= name == "ie";
            let Some(k) = NAMES.iter().position(|n| *n == name) else { continue };
            let mut numbers = version.split('.').map(|n| n.parse::<u16>().unwrap_or(0));
            let version = (numbers.next().unwrap_or(0), numbers.next().unwrap_or(0));
            engines.oldest[k] = Some(engines.oldest[k].map_or(version, |v| v.min(version)));
        }
        if !engines.old && engines.oldest.iter().all(Option::is_none) {
            return None;
        }
        engines.nesting = engines.lacks(&NESTING);
        engines.is = engines.lacks(&IS);
        engines.not_list = engines.lacks(&NOT_LIST);
        engines.range = engines.lacks(&RANGE);
        engines.colors = [&HEX_ALPHA, &COLOR_SPACES, &HWB, &LAB, &OKLAB, &COLOR_MIX].iter().any(|v| engines.lacks(v));
        Some(engines)
    }

    /// Whether all of them know `#ff000080`.
    pub fn hex_alpha(&self) -> bool {
        !self.lacks(&HEX_ALPHA)
    }

    /// Whether one of the browsers is older than the versions say.
    fn lacks(&self, first: &Versions) -> bool {
        self.old && first.iter().any(|v| *v != NONE) || self.before(first)
    }

    fn before(&self, first: &Versions) -> bool {
        self.oldest.iter().zip(first).any(|(own, first)| own.is_some_and(|own| own < *first))
    }
}

#[derive(Debug)]
struct Node {
    start: usize,
    end: usize,
    kind: Kind,
    /// Something in it has to be written in another way.
    changes: bool,
}

#[derive(Debug)]
enum Kind {
    Comment,
    /// `@import ...;`, and what is no CSS.
    Statement,
    /// `name: value`, with the place of the `:` and the end of the value.
    Declaration(usize, usize),
    /// `prelude { ... }`, with the place of the `{`.
    Block(usize, Vec<Node>),
}

/// The place of the first of `stops` that is not in a string, a comment, parentheses or brackets, and not escaped; or the end.
fn stop_at(text: &str, from: usize, stops: &[u8]) -> usize {
    let b = text.as_bytes();
    let (mut i, mut depth) = (from, 0usize);
    while i < b.len() {
        match b[i] {
            c if depth == 0 && stops.contains(&c) => return i,
            b'\\' => i += 2,
            b'"' | b'\'' => i = skip_to(text, i + 1, &[b[i]]).max(i + 1) + 1,
            b'/' if b.get(i + 1) == Some(&b'*') => i = text[i + 2..].find("*/").map_or(b.len(), |p| i + p + 4),
            b'(' if i >= 3 && b[i - 3..i].eq_ignore_ascii_case(b"url") => i = url_end(text, i),
            b'(' | b'[' => {
                depth += 1;
                i += 1;
            }
            b')' | b']' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            // (A parenthesis that is never closed must not take the rest of the sheet.)
            b'}' if depth > 0 && stops.contains(&b'}') => return i,
            _ => i += 1,
        }
    }
    b.len()
}

/// The things in a block, from `i` to its `}` (or the end of the text), and where that is.
fn nodes(text: &str, mut i: usize, top: bool) -> (Vec<Node>, usize) {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let node = |start, end, kind| Node { start, end, kind, changes: false };
    while i < b.len() {
        if b[i].is_ascii_whitespace() || b[i] == b';' {
            i += 1;
            continue;
        }
        if b[i] == b'}' {
            if !top {
                break;
            }
            out.push(node(i, i + 1, Kind::Statement));
            i += 1;
            continue;
        }
        if text[i..].starts_with("/*") {
            let end = text[i + 2..].find("*/").map_or(b.len(), |p| i + p + 4);
            out.push(node(i, end, Kind::Comment));
            i = end;
            continue;
        }
        let mut stop = stop_at(text, i, b";{}");
        let custom = text[i..].starts_with("--") && text[i..stop].contains(':');
        if custom {
            // The value of a custom property may hold blocks.
            while b.get(stop) == Some(&b'{') {
                let mut depth = 1;
                while depth > 0 && stop < b.len() {
                    stop = stop_at(text, stop + 1, b"{}");
                    match b.get(stop) {
                        Some(b'{') => depth += 1,
                        _ => depth -= 1,
                    }
                }
                stop = stop_at(text, (stop + 1).min(b.len()), b";{}");
            }
        }
        if b.get(stop) == Some(&b'{') {
            let (body, close) = nodes(text, stop + 1, false);
            let end = (close + 1).min(b.len());
            out.push(node(i, end, Kind::Block(stop, body)));
            i = end;
            continue;
        }
        let end = if b.get(stop) == Some(&b';') { stop + 1 } else { stop };
        let colon = if b[i] == b'@' || top { None } else { Some(stop_at(text, i, b":;}")).filter(|&c| c < stop) };
        out.push(node(i, end, colon.map_or(Kind::Statement, |c| Kind::Declaration(c, stop))));
        i = end.max(i + 1);
    }
    (out, i.min(b.len()))
}

/// What a block is, by the name of its at-rule.
#[derive(Clone, Copy, PartialEq)]
enum Role {
    Style,
    Media,
    /// Another block with a condition or a layer: it holds rules, and may stand in a rule.
    Group,
    /// `@font-face`, `@keyframes`, `@page`: what is in it are no selectors.
    Other,
}

fn role(prelude: &str) -> Role {
    let Some(rest) = prelude.strip_prefix('@') else { return Role::Style };
    match rest[..rest.find(|c: char| !is_ident_char(c)).unwrap_or(rest.len())].to_ascii_lowercase().as_str() {
        "media" => Role::Media,
        "supports" | "container" | "layer" | "scope" | "starting-style" | "document" | "-moz-document" => Role::Group,
        _ => Role::Other,
    }
}

/// A declaration to write: where it was, its name, its value and whether it is `!important`.
#[derive(Clone)]
struct Decl {
    at: usize,
    name: String,
    value: String,
    important: bool,
}

/// A line of a rule: a declaration, or a comment that stays.
#[derive(Clone)]
enum Line {
    Decl(Decl),
    Comment(usize, usize),
}

/// What a declaration becomes: the declarations in its place, and for a custom property what goes into `@supports` of its own.
struct Lowered {
    lines: Vec<Decl>,
    late: Option<(&'static str, Decl)>,
}

struct Writer<'a> {
    text: &'a str,
    engines: &'a Engines,
    out: String,
    /// Places of the text that came in, and of what is written.
    from: &'a [(usize, u32)],
    to: Vec<(usize, u32)>,
}

/// The style sheet for the browsers, with the places moved along, or nothing when it is fine as it is.
pub fn lower(text: &str, places: &[(usize, u32)], engines: &Engines) -> Option<(String, Vec<(usize, u32)>)> {
    let (mut tree, _) = nodes(text, 0, true);
    let mut any = false;
    for node in &mut tree {
        any |= mark(text, node, engines, false, &[]);
    }
    if !any {
        return None;
    }
    let mut w = Writer { text, engines, out: String::with_capacity(text.len() + text.len() / 8), from: places, to: Vec::with_capacity(places.len()) };
    let done = w.verbatim(&tree, 0);
    w.copy(done, text.len());
    Some((w.out, w.to))
}

/// The declarations of a rule given as a list (`style="..."`), for the browsers.
pub fn lower_list(text: &str, engines: &Engines) -> Option<String> {
    let wrapped = format!("a{{{text}}}");
    let (lowered, _) = lower(&wrapped, &[], engines)?;
    Some(lowered[lowered.find('{')? + 1..lowered.find('}')?].trim().to_string())
}

/// Says of each node whether it changes.
fn mark(text: &str, node: &mut Node, engines: &Engines, in_style: bool, names: &[&str]) -> bool {
    let changes = match &mut node.kind {
        Kind::Comment | Kind::Statement => false,
        Kind::Declaration(colon, end) => lower_declaration(&declaration(text, node.start, *colon, *end), names, engines).is_some(),
        Kind::Block(open, body) => {
            let prelude = text[node.start..*open].trim();
            let role = role(prelude);
            let mut changes = match role {
                Role::Style => {
                    in_style && engines.nesting
                        || (engines.nesting && !in_style && has_amp(prelude))
                        || engines.is && prelude.contains(":is(")
                        || engines.not_list && prelude.contains(":not(") && lower_lists(prelude, engines).is_some()
                        || SELECTORS.iter().any(|(own, _, first)| prelude.contains(own) && engines.lacks(first))
                }
                Role::Media => in_style && engines.nesting || engines.range && media(prelude).is_some(),
                Role::Group | Role::Other => in_style && engines.nesting,
            };
            let inside = in_style || role == Role::Style;
            let names: Vec<&str> = body.iter().filter_map(|n| if let Kind::Declaration(colon, _) = n.kind { Some(text[n.start..colon].trim()) } else { None }).collect();
            for child in body.iter_mut() {
                changes |= mark(text, child, engines, inside && role != Role::Other, &names);
            }
            changes
        }
    };
    node.changes = changes;
    changes
}

fn declaration(text: &str, start: usize, colon: usize, end: usize) -> Decl {
    let name = text[start..colon].trim();
    let mut value = text[colon + 1..end].trim();
    let mut important = false;
    if let Some(at) = value.rfind('!') {
        if value[at + 1..].trim().eq_ignore_ascii_case("important") {
            important = true;
            value = value[..at].trim_end();
        }
    }
    Decl { at: start, name: if name.starts_with("--") { name.to_string() } else { name.to_ascii_lowercase() }, value: value.to_string(), important }
}

impl Writer<'_> {
    /// Copies a part of the text, with the places in it.
    fn copy(&mut self, start: usize, end: usize) {
        if start >= end {
            return;
        }
        let first = self.from.partition_point(|p| p.0 < start);
        let moved = self.out.len();
        self.to.extend(self.from[first..].iter().take_while(|p| p.0 < end).map(|p| (p.0 - start + moved, p.1)));
        self.out.push_str(&self.text[start..end]);
    }

    /// Says that what is written next comes from `at`.
    fn place(&mut self, at: usize) {
        let k = self.from.partition_point(|p| p.0 <= at);
        if k > 0 {
            self.to.push((self.out.len(), self.from[k - 1].1));
        }
    }

    /// A new line, unless there is one.
    fn fresh(&mut self, indent: usize) {
        if !self.out.is_empty() && !self.out.ends_with(|c: char| c.is_ascii_whitespace()) {
            self.out.push('\n');
        }
        if self.out.is_empty() || self.out.ends_with('\n') {
            self.out.extend(std::iter::repeat_n(' ', indent));
        }
    }

    /// Rules outside of any other: those that do not change keep their text and what is between them.
    fn verbatim(&mut self, list: &[Node], mut done: usize) -> usize {
        for node in list {
            if !node.changes {
                self.copy(done, node.end);
                done = node.end;
                continue;
            }
            self.copy(done, node.start);
            let line = self.text[..node.start].rfind('\n').map_or(0, |p| p + 1);
            let indent = if self.text[line..node.start].bytes().all(|b| b == b' ') { node.start - line } else { 0 };
            self.node(node, None, indent);
            done = node.end;
        }
        done
    }

    /// A node that is written anew. `parents`: the selectors of the rule it is in, when nested rules are written out.
    fn node(&mut self, node: &Node, parents: Option<&[String]>, indent: usize) {
        match &node.kind {
            Kind::Comment | Kind::Statement | Kind::Declaration(..) => {
                self.fresh(indent);
                self.copy(node.start, node.end);
            }
            Kind::Block(open, body) => {
                let prelude = without_comments(self.text[node.start..*open].trim());
                match role(&prelude) {
                    Role::Style => {
                        let selectors = self.selectors(&prelude, parents);
                        self.rules(node.start, body, &selectors, indent);
                    }
                    Role::Other => {
                        self.fresh(indent);
                        self.copy(node.start, open + 1);
                        self.lines(body, indent + 2);
                        self.fresh(indent);
                        self.out.push('}');
                    }
                    kind => {
                        let lowered = if kind == Role::Media && self.engines.range { media(&prelude) } else { None };
                        self.fresh(indent);
                        self.place(node.start);
                        self.out.push_str(lowered.as_deref().unwrap_or(&prelude));
                        self.out.push_str(" {");
                        match parents {
                            Some(selectors) => self.rules(node.start, body, &selectors.to_vec(), indent + 2),
                            None if body.iter().any(|n| matches!(n.kind, Kind::Declaration(..))) => self.lines(body, indent + 2),
                            None => {
                                let done = self.verbatim(body, open + 1);
                                self.copy(done, node.end - 1);
                            }
                        }
                        self.fresh(indent);
                        self.out.push('}');
                    }
                }
            }
        }
    }

    /// Selectors as they are written: with those of the rule around them, and for browsers without lists in `:is()` and `:not()`.
    fn selectors(&self, prelude: &str, parents: Option<&[String]>) -> Vec<String> {
        let own = split_at_top(prelude, b',').into_iter().map(str::trim).filter(|s| !s.is_empty());
        let mut out: Vec<String> = Vec::new();
        for selector in own {
            let joined = match parents {
                Some(parents) => join(parents, selector, !self.engines.is),
                None if self.engines.nesting && has_amp(selector) => join(&[":scope".to_string()], selector, !self.engines.is),
                None => vec![selector.to_string()],
            };
            for one in joined {
                let list = if self.engines.is || self.engines.not_list { lower_lists(&one, self.engines) } else { None };
                for one in list.unwrap_or_else(|| vec![one]) {
                    if !out.contains(&one) {
                        out.push(one);
                    }
                }
            }
        }
        out
    }

    /// The declarations and rules in a style rule (or in an at-rule that stands in one).
    fn rules(&mut self, at: usize, body: &[Node], selectors: &[String], indent: usize) {
        let names: Vec<&str> = body.iter().filter_map(|n| if let Kind::Declaration(colon, _) = n.kind { Some(self.text[n.start..colon].trim()) } else { None }).collect();
        let mut lines: Vec<Line> = Vec::new();
        let mut late: Vec<(&'static str, Decl)> = Vec::new();
        let nests = self.engines.nesting;
        if !nests && body.iter().any(|n| matches!(n.kind, Kind::Block(..))) {
            // The browsers read nested rules: they stay where they are.
            self.fresh(indent);
            self.place(at);
            self.out.push_str(&selectors.join(", "));
            self.out.push_str(" {");
            self.lines(body, indent + 2);
            self.fresh(indent);
            self.out.push('}');
            return;
        }
        for node in body {
            match &node.kind {
                Kind::Declaration(colon, end) => {
                    let decl = declaration(self.text, node.start, *colon, *end);
                    match lower_declaration(&decl, &names, self.engines) {
                        Some(lowered) => {
                            lines.extend(lowered.lines.into_iter().map(Line::Decl));
                            late.extend(lowered.late);
                        }
                        None => lines.push(Line::Decl(decl)),
                    }
                }
                Kind::Comment => lines.push(Line::Comment(node.start, node.end)),
                Kind::Statement => {
                    self.fresh(indent);
                    self.copy(node.start, node.end);
                }
                Kind::Block(..) => {
                    self.flush(at, selectors, &mut lines, &mut late, indent);
                    self.node(node, Some(selectors), indent);
                }
            }
        }
        self.flush(at, selectors, &mut lines, &mut late, indent);
    }

    /// Writes the declarations so far as a rule.
    fn flush(&mut self, at: usize, selectors: &[String], lines: &mut Vec<Line>, late: &mut Vec<(&'static str, Decl)>, indent: usize) {
        let (lines, late) = (std::mem::take(lines), std::mem::take(late));
        if lines.is_empty() {
            return;
        }
        if lines.iter().all(|l| matches!(l, Line::Comment(..))) {
            for line in &lines {
                if let Line::Comment(start, end) = line {
                    self.fresh(indent);
                    self.copy(*start, *end);
                }
            }
            return;
        }
        for (own, other, first) in SELECTORS {
            if self.engines.lacks(first) && selectors.iter().any(|s| s.contains(own)) {
                let other: Vec<String> = selectors.iter().filter(|s| s.contains(own)).map(|s| s.replace(own, other)).collect();
                self.rule(at, &other, &lines, indent);
            }
        }
        self.rule(at, selectors, &lines, indent);
        for (check, decl) in late {
            self.fresh(indent);
            self.place(decl.at);
            self.out.push_str("@supports (color: ");
            self.out.push_str(check);
            self.out.push_str(") {");
            self.rule(at, selectors, &[Line::Decl(decl)], indent + 2);
            self.fresh(indent);
            self.out.push('}');
        }
    }

    fn rule(&mut self, at: usize, selectors: &[String], lines: &[Line], indent: usize) {
        self.fresh(indent);
        self.place(at);
        self.out.push_str(&selectors.join(", "));
        self.out.push_str(" {");
        for line in lines {
            match line {
                Line::Decl(decl) => self.decl(decl, indent + 2),
                Line::Comment(start, end) => {
                    self.fresh(indent + 2);
                    self.copy(*start, *end);
                }
            }
        }
        self.fresh(indent);
        self.out.push('}');
    }

    fn decl(&mut self, decl: &Decl, indent: usize) {
        self.fresh(indent);
        self.place(decl.at);
        self.out.push_str(&decl.name);
        self.out.push_str(": ");
        self.out.push_str(&decl.value);
        if decl.important {
            self.out.push_str(" !important");
        }
        self.out.push(';');
    }

    /// What is in a block whose rules stay in it.
    fn lines(&mut self, body: &[Node], indent: usize) {
        let names: Vec<&str> = body.iter().filter_map(|n| if let Kind::Declaration(colon, _) = n.kind { Some(self.text[n.start..colon].trim()) } else { None }).collect();
        for node in body {
            match &node.kind {
                Kind::Declaration(colon, end) => {
                    let decl = declaration(self.text, node.start, *colon, *end);
                    match lower_declaration(&decl, &names, self.engines) {
                        // (There is no rule to put into `@supports`, so a custom property keeps its value.)
                        Some(Lowered { lines, late: None }) => lines.iter().for_each(|d| self.decl(d, indent)),
                        _ => self.decl(&decl, indent),
                    }
                }
                Kind::Block(open, inner) if node.changes => match role(self.text[node.start..*open].trim()) {
                    Role::Other | Role::Style if !self.text[node.start..*open].trim().starts_with('@') => {
                        self.fresh(indent);
                        self.copy(node.start, open + 1);
                        self.lines(inner, indent + 2);
                        self.fresh(indent);
                        self.out.push('}');
                    }
                    _ => self.node(node, None, indent),
                },
                _ => {
                    self.fresh(indent);
                    self.copy(node.start, node.end);
                }
            }
        }
    }
}

fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while let Some(at) = text[i..].find("/*") {
        // (Not one in a string.)
        if skip_to(text, i, b"/") > i + at {
            break;
        }
        out.push_str(&text[i..i + at]);
        i = text[i + at + 2..].find("*/").map_or(text.len(), |p| i + at + p + 4);
    }
    out.push_str(&text[i..]);
    out
}

// ---- selectors ----

/// The places of `&` in a selector, outside of strings and attribute values.
fn amps(selector: &str) -> Vec<usize> {
    let b = selector.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'"' | b'\'' => i = skip_to(selector, i + 1, &[b[i]]),
            b'&' => out.push(i),
            _ => {}
        }
        i += 1;
    }
    out
}

fn has_amp(selector: &str) -> bool {
    selector.contains('&') && !amps(selector).is_empty()
}

fn is_combinator(c: u8) -> bool {
    matches!(c, b'>' | b'+' | b'~') || c.is_ascii_whitespace()
}

/// Where the compound selector that holds `at` starts, and whether that is the start of the whole selector.
fn compound_start(selector: &str, at: usize) -> (usize, bool) {
    let b = selector.as_bytes();
    let (mut start, mut i, mut depth) = (0, 0, 0usize);
    let mut starts = vec![0];
    while i < at {
        match b[i] {
            b'\\' => i += 1,
            b'"' | b'\'' => i = skip_to(selector, i + 1, &[b[i]]),
            b'[' => i = stop_at(selector, i + 1, b"]"),
            b'(' => {
                depth += 1;
                starts.push(start);
                start = i + 1;
            }
            b')' => {
                depth = depth.saturating_sub(1);
                start = starts.pop().unwrap_or(0);
            }
            b',' => start = i + 1,
            c if is_combinator(c) => start = i + 1,
            _ => {}
        }
        i += 1;
    }
    (start, start == 0 && depth == 0)
}

/// Whether a selector has a combinator.
fn is_complex(selector: &str) -> bool {
    stop_at(selector.trim(), 0, b" \t\n\r\x0c>+~") < selector.trim().len()
}

/// Whether a selector begins with the name of an element.
fn has_type(selector: &str) -> bool {
    !selector.starts_with(['.', '#', '[', ':', '&'])
}

/// The selector with `parent` for the `&` at `at`. `is`: the browsers have `:is()`, for what cannot be said without.
fn put(selector: &str, at: usize, parent: &str, is: bool) -> String {
    let (start, first) = compound_start(selector, at);
    let (before, own, after) = (&selector[..start], &selector[start..at], &selector[at + 1..]);
    let complex = is_complex(parent);
    let wrapped = || format!("{before}{own}:is({parent}){after}");
    if own.is_empty() {
        // `.d & ` with `.a .b`: `.d` may stand between the two.
        return if !complex || first || !is { format!("{before}{parent}{after}") } else { wrapped() };
    }
    if !complex && !has_type(parent) {
        return format!("{before}{own}{parent}{after}");
    }
    if own.contains('&') || has_type(own) {
        // `&&` and `div&`: one element has one name.
        if !is && own == "&" {
            return format!("{before}{own}{after}");
        }
        let name = |s: &str| s[..s.find(|c: char| !is_ident_char(c)).unwrap_or(s.len())].to_ascii_lowercase();
        if !is && !complex && !own.contains('&') && name(own) == name(parent) {
            return format!("{before}{own}{}{after}", &parent[name(parent).len()..]);
        }
        return wrapped();
    }
    if !complex || first || !is { format!("{before}{parent}{own}{after}") } else { wrapped() }
}

/// How much a selector weighs, when that can be told: ids, then classes, attributes and states, then elements.
fn weight(selector: &str) -> Option<(u16, u16, u16)> {
    let b = selector.as_bytes();
    let (mut w, mut i, mut fresh) = ((0, 0, 0), 0, true);
    while i < b.len() {
        match b[i] {
            b'#' => w.0 += 1,
            b'.' => w.1 += 1,
            b'[' => {
                w.1 += 1;
                i = stop_at(selector, i + 1, b"]");
            }
            b'(' | b'\\' | b'&' | b'|' => return None,
            b':' if b.get(i + 1) == Some(&b':') => {
                w.2 += 1;
                i += 1;
            }
            b':' if ["before", "after", "first-line", "first-letter"].iter().any(|n| selector[i + 1..].starts_with(n)) => w.2 += 1,
            b':' => w.1 += 1,
            b'*' => {}
            c if is_combinator(c) => {
                fresh = true;
                i += 1;
                continue;
            }
            _ if fresh => w.2 += 1,
            _ => {}
        }
        fresh = false;
        i += 1;
    }
    Some(w)
}

/// The selectors that a nested one stands for. `is`: the browsers have `:is()`.
fn join(parents: &[String], selector: &str, is: bool) -> Vec<String> {
    let whole = if !has_amp(selector) || selector.starts_with(['>', '+', '~']) { format!("& {selector}") } else { selector.to_string() };
    let places = amps(&whole);
    let one = |parent: &str| places.iter().rev().fold(whole.clone(), |all, &at| put(&all, at, parent, is));
    if let [parent] = parents {
        return vec![one(parent)];
    }
    // `:not(&)`: the list as it is.
    let b = whole.as_bytes();
    let alone = |at: usize| {
        let before = whole[..at].trim_end();
        before.ends_with(':').then_some(());
        before.ends_with("(") && whole[at + 1..].trim_start().starts_with(')') && [":not(", ":is(", ":where(", ":has("].iter().any(|n| before.ends_with(n))
    };
    if places.iter().all(|&at| alone(at)) {
        let list = parents.join(", ");
        return vec![places.iter().rev().fold(whole.clone(), |all, &at| format!("{}{list}{}", &all[..at], &all[at + 1..]))];
    }
    let weights: Vec<_> = parents.iter().map(|p| weight(p)).collect();
    let same = weights.iter().all(|w| w.is_some() && *w == weights[0]);
    let list = parents.join(", ");
    // Written out, a list does not grow when little comes after it; and then its parts must weigh the same.
    let shorter = parents.iter().map(|p| p.len() + b.len()).sum::<usize>() <= list.len() + b.len() + 5;
    if places.len() == 1 && (!is || same && shorter) {
        return parents.iter().map(|p| one(p)).collect();
    }
    if is {
        return vec![places.iter().rev().fold(whole.clone(), |all, &at| {
            let (start, _) = compound_start(&all, at);
            format!("{}{}:is({list}){}", &all[..start], &all[start..at], &all[at + 1..])
        })];
    }
    // Every one with every other.
    let mut out = vec![whole.clone()];
    for &at in places.iter().rev() {
        if out.len() * parents.len() > 256 {
            return parents.iter().map(|p| one(p)).collect();
        }
        out = out.iter().flat_map(|all| parents.iter().map(move |p| put(all, at, p, false))).collect();
    }
    out
}

/// A selector without `:is()` and without lists in `:not()`, for the browsers that lack them, or nothing when it has none.
fn lower_lists(selector: &str, engines: &Engines) -> Option<Vec<String>> {
    let parts = split_at_top(selector, b',');
    if parts.len() > 1 {
        let lowered: Vec<Option<Vec<String>>> = parts.iter().map(|p| lower_lists(p.trim(), engines)).collect();
        return lowered.iter().any(Option::is_some).then(|| lowered.into_iter().zip(&parts).flat_map(|(l, p)| l.unwrap_or_else(|| vec![p.trim().to_string()])).collect());
    }
    let mut list = vec![selector.to_string()];
    let mut changed = false;
    if engines.is {
        let mut k = 0;
        while k < list.len() && list.len() <= 256 {
            let one = &list[k];
            let Some(at) = find_outside(one, ":is(").filter(|_| !one.contains('&') && !one.contains(":has(")) else {
                k += 1;
                continue;
            };
            let close = stop_at(one, at + 4, b")").min(one.len() - 1);
            let args: Vec<String> = split_at_top(&one[at + 4..close], b',').into_iter().map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect();
            if args.is_empty() || args.iter().any(|a| a.starts_with(['>', '+', '~'])) {
                k += 1;
                continue;
            }
            let marked = format!("{}&{}", &one[..at], &one[close + 1..]);
            // The whole argument of `:not()`.
            let inside = one[..at].trim_end().ends_with(":not(") && marked[at + 1..].trim_start().starts_with(')');
            let new = if inside { vec![format!("{}{}{}", &one[..at], args.join(", "), &one[close + 1..])] } else { args.iter().map(|a| put(&marked, at, a, false)).collect() };
            // (`li:is(ul)`, which is no element, has no other spelling.)
            if new.iter().any(|n| n == &list[k]) {
                k += 1;
                continue;
            }
            list.splice(k..k + 1, new);
            changed = true;
        }
    }
    if engines.not_list {
        for one in &mut list {
            let mut from = 0;
            while let Some(at) = find_outside(&one[from..], ":not(").map(|p| p + from) {
                let close = stop_at(one, at + 5, b")").min(one.len() - 1);
                let args: Vec<&str> = split_at_top(&one[at + 5..close], b',').into_iter().map(str::trim).collect();
                from = at + 5;
                if args.len() > 1 && !args.iter().any(|a| is_complex(a)) {
                    let all: String = args.iter().map(|a| format!(":not({a})")).collect();
                    *one = format!("{}{all}{}", &one[..at], &one[close + 1..]);
                    from = at + all.len();
                    changed = true;
                }
            }
        }
    }
    changed.then_some(list)
}

/// `find`, but not in a string or an attribute.
fn find_outside(text: &str, what: &str) -> Option<usize> {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'"' | b'\'' => i = skip_to(text, i + 1, &[b[i]]),
            b'[' => i = stop_at(text, i + 1, b"]"),
            _ if b[i..].starts_with(what.as_bytes()) => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

// ---- media queries ----

/// `@media` with `min-` and `max-` for its ranges, or nothing when it has none.
fn media(prelude: &str) -> Option<String> {
    if !prelude.contains(['<', '>', '=']) {
        return None;
    }
    let (word, queries) = prelude.split_at("@media".len());
    let mut changed = false;
    let parts: Vec<String> = split_at_top(queries, b',')
        .into_iter()
        .map(|query| {
            let query = query.trim();
            let lowered = media_query(query);
            changed |= lowered.is_some();
            lowered.unwrap_or_else(|| query.to_string())
        })
        .collect();
    changed.then(|| format!("{word} {}", parts.join(", ")))
}

struct Range {
    /// (feature, whether it is the lower end, whether the end is in, value)
    ends: Vec<(String, bool, bool, String)>,
    equal: Option<(String, String)>,
}

/// `(a < width <= b)`, taken apart.
fn range(inner: &str) -> Option<Range> {
    let mut pieces: Vec<String> = Vec::new();
    let mut signs: Vec<String> = Vec::new();
    let b = inner.as_bytes();
    let (mut start, mut i) = (0, 0);
    loop {
        i = stop_at(inner, i, b"<>=");
        pieces.push(inner[start..i].trim().to_string());
        if i >= b.len() {
            break;
        }
        let end = if b.get(i + 1) == Some(&b'=') { i + 2 } else { i + 1 };
        signs.push(inner[i..end].to_string());
        start = end;
        i = end;
    }
    let is_name = |t: &str| t.starts_with(|c: char| c.is_ascii_alphabetic()) && t.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-');
    let flip = |s: &str| s.chars().map(|c| match c { '<' => '>', '>' => '<', c => c }).collect::<String>();
    let end = |name: &str, sign: &str, value: &str| (name.to_ascii_lowercase(), sign.starts_with('>'), sign.ends_with('='), value.to_string());
    match (pieces.as_slice(), signs.as_slice()) {
        ([a, b], [s]) => {
            let (name, sign, value) = if is_name(a) { (a, s.clone(), b) } else if is_name(b) { (b, flip(s), a) } else { return None };
            if sign == "=" {
                return Some(Range { ends: Vec::new(), equal: Some((name.to_ascii_lowercase(), value.clone())) });
            }
            Some(Range { ends: vec![end(name, &sign, value)], equal: None })
        }
        ([a, name, b], [s, t]) if is_name(name) && s != "=" && t != "=" => Some(Range { ends: vec![end(name, &flip(s), a), end(name, t, b)], equal: None }),
        _ => None,
    }
}

/// A value a little more or less than `value`: what comes right after it, or before, for a screen.
fn beside(value: &str, more: bool) -> Option<String> {
    let value = value.trim();
    let step = 0.001;
    if value.starts_with("calc(") && value.ends_with(')') {
        return Some(format!("calc({} {} {step}px)", &value[5..value.len() - 1], if more { '+' } else { '-' }));
    }
    let at = value.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))).unwrap_or(value.len());
    let (n, unit) = value.split_at(at);
    if !unit.bytes().all(|b| b.is_ascii_alphabetic()) || unit.is_empty() && n != "0" {
        return None;
    }
    let n: f64 = n.parse().ok()?;
    Some(format!("{}{}", number(if more { n + step } else { n - step }, 4), if unit.is_empty() { "px" } else { unit }))
}

fn media_query(query: &str) -> Option<String> {
    // One condition and nothing else, or `not` and one condition: its opposite can be said as a whole.
    let lower = query.to_ascii_lowercase();
    let (negated, rest) = match lower.strip_prefix("not") {
        Some(r) if r.trim_start().starts_with('(') => (true, query[3..].trim_start()),
        _ => (false, query),
    };
    if rest.starts_with('(') && stop_at(rest, 1, b")") == rest.len() - 1 {
        if let Some(r) = range(&rest[1..rest.len() - 1]) {
            if let ([(name, low, closed, value)], None) = (r.ends.as_slice(), &r.equal) {
                let (low, closed) = if negated { (!low, !closed) } else { (*low, *closed) };
                return Some(if closed { format!("({}-{name}: {value})", if low { "min" } else { "max" }) } else { format!("not all and ({}-{name}: {value})", if low { "max" } else { "min" }) });
            }
        }
    }
    let plain = !negated && !lower.split_ascii_whitespace().any(|w| w == "or" || w == "not");
    let mut out = String::with_capacity(query.len() + 8);
    let (mut changed, mut i, b) = (false, 0, query.as_bytes());
    while i < b.len() {
        let c = b[i];
        if c != b'(' {
            let ch = query[i..].chars().next().expect("a character");
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        let close = stop_at(query, i + 1, b")").min(b.len() - 1);
        let inner = &query[i + 1..close];
        i += 1;
        if inner.trim_start().starts_with('(') || inner.trim_start().to_ascii_lowercase().starts_with("not") {
            out.push('(');
            continue;
        }
        let parts: Option<Vec<String>> = range(inner).and_then(|r| {
            if let Some((name, value)) = r.equal {
                return Some(vec![format!("({name}: {value})")]);
            }
            r.ends.iter().map(|(name, low, closed, value)| Some(format!("({}-{name}: {})", if *low { "min" } else { "max" }, if *closed { value.clone() } else { beside(value, *low)? }))).collect()
        });
        match parts {
            Some(parts) => {
                changed = true;
                out.push_str(&if parts.len() > 1 && !plain { format!("({})", parts.join(" and ")) } else { parts.join(" and ") });
            }
            None => {
                out.push('(');
                out.push_str(inner);
                out.push(')');
            }
        }
        i = close + 1;
    }
    changed.then_some(out)
}

// ---- declarations ----

/// The words of a value, or nothing when one of them stands for what is not known here (`var()`).
fn words(value: &str) -> Option<Vec<&str>> {
    let lower = value.to_ascii_lowercase();
    if ["var(", "env(", "attr("].iter().any(|f| lower.contains(f)) {
        return None;
    }
    Some(value.split_ascii_whitespace().next().map_or(Vec::new(), |_| split_at_top(value, b' ').into_iter().map(str::trim).filter(|w| !w.is_empty()).collect()))
}

fn lower_declaration(decl: &Decl, names: &[&str], engines: &Engines) -> Option<Lowered> {
    let custom = decl.name.starts_with("--");
    let value = decl.value.as_str();
    if value.is_empty() {
        return None;
    }
    let with = |name: &str, value: String| Decl { at: decl.at, name: name.to_string(), value, important: decl.important };
    // Colors first: the value as browsers read it that have only the older ones.
    let mut values: Vec<String> = vec![value.to_string()];
    let mut changed = false;
    if engines.colors && decl.name != "content" {
        if let Some((plain, wide)) = lower_colors(value, engines) {
            if custom {
                // An invalid value of a custom property is found only where it is used, and then no earlier one counts.
                let late = wide.map(|check| (check, decl.clone()));
                return Some(Lowered { lines: vec![with(&decl.name, plain)], late });
            }
            changed = true;
            values = if wide.is_some() { vec![plain, value.to_string()] } else { vec![plain] };
        }
    }
    if custom {
        return None;
    }
    let mut lines: Vec<Decl> = Vec::new();
    for value in values {
        match lower_property(&decl.name, &value, names, engines) {
            Some(list) => {
                changed = true;
                lines.extend(list.into_iter().map(|(name, value)| with(&name, value)));
            }
            None => lines.push(with(&decl.name, value)),
        }
    }
    changed.then_some(Lowered { lines, late: None })
}

/// The declarations that say what `name: value` does.
fn lower_property(name: &str, value: &str, names: &[&str], engines: &Engines) -> Option<Vec<(String, String)>> {
    let pair = |n: &str, v: &str| (n.to_string(), v.to_string());
    if name == "inset" && engines.lacks(&INSET) {
        let w = words(value)?;
        let at = |k: usize| match (k, w.len()) { (0, _) => 0, (1, 1) => 0, (1, _) => 1, (2, 1 | 2) => 0, (2, _) => 2, (_, 4) => 3, (_, 1) => 0, _ => 1 };
        return (1..=4).contains(&w.len()).then(|| ["top", "right", "bottom", "left"].iter().enumerate().map(|(k, n)| pair(n, w[at(k)])).collect());
    }
    if let Some((_, longs, first)) = PAIRS.iter().find(|(short, _, _)| *short == name) {
        if engines.lacks(first) {
            let w = words(value)?;
            let single = name == "overflow";
            return match w.as_slice() {
                [a] if !single => Some(vec![pair(longs[0], a), pair(longs[1], a)]),
                [a, b] => Some(vec![pair(longs[0], a), pair(longs[1], b)]),
                _ => None,
            };
        }
        return None;
    }
    for axis in ["inline", "block"] {
        if let Some(rest) = name.strip_prefix("border-").and_then(|n| n.strip_prefix(axis)) {
            if !engines.lacks(&INSET) || !matches!(rest, "" | "-width" | "-style" | "-color") {
                break;
            }
            let w = words(value)?;
            let (a, b) = match (rest, w.as_slice()) {
                ("", _) => (value, value),
                (_, [a]) => (*a, *a),
                (_, [a, b]) => (*a, *b),
                _ => return None,
            };
            return Some(vec![pair(&format!("border-{axis}-start{rest}"), a), pair(&format!("border-{axis}-end{rest}"), b)]);
        }
    }
    let lower = value.to_ascii_lowercase();
    if name == "display" && engines.lacks(&DISPLAY) {
        let one = match lower.split_ascii_whitespace().collect::<Vec<_>>().as_slice() {
            ["block", "flow"] | ["flow", "block"] => "block",
            ["block", "flow-root"] | ["flow-root", "block"] => "flow-root",
            ["inline", "flow"] | ["flow", "inline"] => "inline",
            ["inline", "flow-root"] | ["flow-root", "inline"] => "inline-block",
            ["block", "flex"] | ["flex", "block"] => "flex",
            ["inline", "flex"] | ["flex", "inline"] => "inline-flex",
            ["block", "grid"] | ["grid", "block"] => "grid",
            ["inline", "grid"] | ["grid", "inline"] => "inline-grid",
            ["block", "table"] | ["table", "block"] => "table",
            ["inline", "table"] | ["table", "inline"] => "inline-table",
            _ => return None,
        };
        return Some(vec![pair(name, one)]);
    }
    let mut out: Vec<(String, String)> = Vec::new();
    let own = |other: &str| names.iter().any(|n| n.eq_ignore_ascii_case(other));
    if name == "position" || SIZES.contains(&name) {
        for (word, other, first) in VALUES {
            if lower == *word && engines.before(first) {
                out.push(pair(name, other));
            }
        }
    } else if name == "background-clip" && split_at_top(&lower, b',').iter().any(|v| v.trim() == "text") && engines.before(&[(120, 0), (120, 0), NONE, (14, 0), (14, 0), (106, 0)]) && !own("-webkit-background-clip") {
        out.push(pair("-webkit-background-clip", value));
    } else if matches!(name, "background" | "background-image" | "cursor") && lower.contains("image-set(") && !lower.contains("-webkit-image-set(") && engines.before(&IMAGE_SET) {
        out.extend(webkit_image_set(value).map(|v| pair(name, &v)));
    } else if matches!(name, "transition" | "transition-property" | "will-change") {
        let mut longer = false;
        let parts: Vec<String> = split_at_top(value, b',')
            .into_iter()
            .flat_map(|part| {
                let part = part.trim();
                let property = part.split_ascii_whitespace().next().unwrap_or("").to_ascii_lowercase();
                let mut list: Vec<String> = PREFIXED.iter().filter(|(n, prefix, first)| *n == property && engines.before(first) && !lower.contains(&format!("{prefix}{n}"))).map(|(_, prefix, _)| format!("{prefix}{part}")).collect();
                longer |= !list.is_empty();
                list.push(part.to_string());
                list
            })
            .collect();
        return longer.then(|| vec![pair(name, &parts.join(", "))]);
    } else {
        // (Safari reads a `text-decoration` of one word.)
        if name == "text-decoration" && !value.trim().contains(' ') {
            return None;
        }
        for (_, prefix, first) in PREFIXED.iter().filter(|(n, _, _)| *n == name) {
            let other = format!("{prefix}{name}");
            if !engines.before(first) || own(&other) {
                continue;
            }
            if name == "mask-composite" {
                out.push((other, composites(&lower)));
            } else if name == "mask" && split_at_top(&lower, b' ').iter().any(|w| COMPOSITES.iter().any(|(n, _)| n == w)) {
                // The older shorthand has no place for how layers are put together.
                let rest: Vec<&str> = split_at_top(value, b' ').into_iter().filter(|w| !COMPOSITES.iter().any(|(n, _)| w.eq_ignore_ascii_case(n))).collect();
                let how: Vec<&str> = split_at_top(&lower, b',').iter().map(|layer| split_at_top(layer, b' ').into_iter().find(|w| COMPOSITES.iter().any(|(n, _)| n == w)).unwrap_or("add")).collect();
                out.push((other, rest.join(" ")));
                out.push(("-webkit-mask-composite".to_string(), composites(&how.join(", "))));
            } else {
                out.push((other, value.to_string()));
            }
        }
    }
    if out.is_empty() {
        return None;
    }
    out.push(pair(name, value));
    Some(out)
}

const COMPOSITES: &[(&str, &str)] = &[("add", "source-over"), ("subtract", "source-out"), ("intersect", "source-in"), ("exclude", "xor")];

fn composites(value: &str) -> String {
    let one = |w: &str| COMPOSITES.iter().find(|(n, _)| *n == w).map_or(w, |(_, o)| o).to_string();
    value.split(',').map(|w| one(w.trim())).collect::<Vec<_>>().join(", ")
}

/// A value with `-webkit-image-set()`, in which every image is a `url()`.
fn webkit_image_set(value: &str) -> Option<String> {
    let at = value.to_ascii_lowercase().find("image-set(")?;
    let close = stop_at(value, at + 10, b")");
    if close >= value.len() || value[at + 10..close].contains("type(") {
        return None;
    }
    let list: Vec<String> = split_at_top(&value[at + 10..close], b',').iter().map(|p| p.trim()).map(|p| if p.starts_with(['"', '\'']) { let end = skip_to(p, 1, &[p.as_bytes()[0]]) + 1; format!("url({}){}", &p[..end.min(p.len())], &p[end.min(p.len())..]) } else { p.to_string() }).collect();
    Some(format!("{}-webkit-image-set({}){}", &value[..at], list.join(", "), &value[close + 1..]))
}

/// The value with its newer colors in the older spelling, and when one of them is a color that not every screen has, what to ask a browser for
/// that reads the original. Nothing when it holds none, or one that cannot be told here.
fn lower_colors(value: &str, engines: &Engines) -> Option<(String, Option<&'static str>)> {
    let b = value.as_bytes();
    if !value.contains(['#', '(']) {
        return None;
    }
    let hex_alpha = engines.hex_alpha();
    let mut out = String::with_capacity(value.len());
    let (mut i, mut changed, mut wide) = (0, false, None);
    while i < b.len() {
        let c = b[i];
        if c == b'"' || c == b'\'' {
            let end = (skip_to(value, i + 1, &[c]) + 1).min(b.len());
            out.push_str(&value[i..end]);
            i = end;
            continue;
        }
        if c == b'#' {
            let digits = value[i + 1..].bytes().take_while(u8::is_ascii_hexdigit).count();
            let whole = value[i + 1 + digits..].chars().next().is_none_or(|c| !is_ident_char(c));
            if !hex_alpha && whole && matches!(digits, 4 | 8) {
                out.push_str(&Color::parse(&value[i..i + 1 + digits])?.write(false));
                changed = true;
            } else {
                out.push_str(&value[i..i + 1 + digits]);
            }
            i += 1 + digits;
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'-' || c == b'_' || c == b'\\' || !c.is_ascii() {
            let end = i + value[i..].find(|c: char| !is_ident_char(c) && c != '\\').unwrap_or(value.len() - i);
            let end = end.max(i + value[i..].chars().next().map_or(1, char::len_utf8));
            let name = value[i..end].to_ascii_lowercase();
            if b.get(end) != Some(&b'(') {
                out.push_str(&value[i..end]);
                i = end;
                continue;
            }
            if name == "url" {
                let close = url_end(value, end);
                out.push_str(&value[i..close]);
                i = close;
                continue;
            }
            let (first, check) = match name.as_str() {
                "rgb" | "rgba" | "hsl" | "hsla" => (&COLOR_SPACES, ""),
                "hwb" => (&HWB, ""),
                "lab" | "lch" => (&LAB, "lab(0% 0 0)"),
                "oklab" | "oklch" => (&OKLAB, "oklab(0% 0 0)"),
                "color" => (&LAB, "color(display-p3 0 0 0)"),
                "color-mix" => (&COLOR_MIX, "color-mix(in oklab, red, red)"),
                _ => {
                    out.push_str(&value[i..=end]);
                    i = end + 1;
                    continue;
                }
            };
            let close = (stop_at(value, end + 1, b")") + 1).min(b.len());
            let text = &value[i..close];
            i = close;
            if !engines.lacks(first) || check.is_empty() && name != "hwb" && text.contains(',') {
                out.push_str(text);
                continue;
            }
            let color = Color::parse(text)?;
            if !color.in_srgb() {
                wide = Some(check);
            }
            out.push_str(&color.write(hex_alpha));
            changed = true;
            continue;
        }
        out.push(c as char);
        i += 1;
    }
    changed.then_some((out, wide))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(css: &str, target: &str) -> String {
        let engines = Engines::of(crate::target::Target::parse(target).unwrap()).unwrap();
        let lowered = lower(css, &[], &engines).map_or_else(|| css.to_string(), |l| l.0);
        crate::css::minify_mapped(&lowered, &[]).0.replace(" !important", "!important").replace(" + ", "+")
    }

    #[test]
    fn nested_rules() {
        for (css, old, newer) in [
            (".a { top: 0; .b { top: 1px } }", ".a{top:0}.a .b{top:1px}", ".a{top:0}.a .b{top:1px}"),
            (".a, .b > p { color: red; & .c { top: 0 } color: blue }", ".a,.b>p{color:red}.a .c,.b>p .c{top:0}.a,.b>p{color:blue}", ".a,.b>p{color:red}:is(.a,.b>p) .c{top:0}.a,.b>p{color:blue}"),
            (".a { .d & { top: 0 } &.e, > f { top: 1px } &::before { top: 2px } }", ".d .a{top:0}.a.e,.a>f{top:1px}.a::before{top:2px}", ".d .a{top:0}.a.e,.a>f{top:1px}.a::before{top:2px}"),
            ("div { .y& { top: 1px } && { top: 2px } :not(&) { top: 3px } }", "div.y{top:1px}div{top:2px}:not(div){top:3px}", "div.y{top:1px}div:is(div){top:2px}:not(div){top:3px}"),
            (".a { @media (min-width: 1px) { top: 0; .b { top: 1px } } }", "@media (min-width:1px){.a{top:0}.a .b{top:1px}}", "@media (min-width:1px){.a{top:0}.a .b{top:1px}}"),
            (".a .b { .d & { top: 0 } }", ".d .a .b{top:0}", ".d :is(.a .b){top:0}"),
            (".a, .b { :not(&) { top: 0 } & + & { top: 1px } }", ":not(.a):not(.b){top:0}.a+.a,.b+.a,.a+.b,.b+.b{top:1px}", ":not(.a,.b){top:0}:is(.a,.b)+:is(.a,.b){top:1px}"),
            ("& .c { top: 0 }", ":scope .c{top:0}", ":scope .c{top:0}"),
            (".a { .b { top: 0 } @font-face { font-family: x } }", ".a .b{top:0}@font-face{font-family:x}", ".a .b{top:0}@font-face{font-family:x}"),
            (".a[x=\"&{;}\"] { --b: { c: d }; .e\\& { top: 0 } }", ".a[x=\"&{;}\"]{--b:{ c: d }}.a[x=\"&{;}\"] .e\\&{top:0}", ".a[x=\"&{;}\"]{--b:{ c: d }}.a[x=\"&{;}\"] .e\\&{top:0}"),
        ] {
            assert_eq!(run(css, "chrome80").replace("{c:d", "{ c: d ").replace("d }", "d }"), old.replace("{ c: d }", if old.contains("--b") { "{ c: d }" } else { "" }), "{css}");
            assert_eq!(run(css, "chrome111").replace("{c:d", "{ c: d "), newer, "{css}");
            assert_eq!(lower(css, &[], &Engines::of(crate::target::Target::parse("chrome125").unwrap()).unwrap()).map(|l| l.0), None, "{css}");
        }
    }

    #[test]
    fn lists() {
        for (css, want) in [
            (":is(.a, .b) .c{top:0}", ".a .c,.b .c{top:0}"),
            (".x:is(.a, #b):hover{top:0}", ".x.a:hover,.x#b:hover{top:0}"),
            (".x:is(h1, h2){top:0}", "h1.x,h2.x{top:0}"),
            ("li:is(ul, li.a){top:0}", "li:is(ul),li.a{top:0}"),
            (".d:not(.a, .b){top:0}", ".d:not(.a):not(.b){top:0}"),
            (".f:not(:is(.a,.b)){top:0}", ".f:not(.a):not(.b){top:0}"),
            (".e:has(:is(.a, .b)){top:0}", ".e:has(:is(.a,.b)){top:0}"),
            ("a[b=\":is(.a, .b)\"]{top:0}", "a[b=\":is(.a, .b)\"]{top:0}"),
            (".a::file-selector-button,.b{top:0}", ".a::-webkit-file-upload-button{top:0}.a::file-selector-button,.b{top:0}"),
        ] {
            assert_eq!(run(css, "chrome80"), want, "{css}");
        }
    }

    #[test]
    fn ranges() {
        for (query, want) in [
            ("(width >= 10px)", "(min-width:10px)"), ("(width < 10px)", "not all and (min-width:10px)"), ("(10px < width <= 20px)", "(min-width:10.001px) and (max-width:20px)"), ("not (width < 5px)", "(min-width:5px)"),
            ("screen and (width > 10em) and (3px >= height)", "screen and (min-width:10.001em) and (max-height:3px)"), ("(aspect-ratio > 1/2), print", "not all and (max-aspect-ratio:1/2),print"), ("(width = 5px)", "(width:5px)"), ("(min-width: 1px)", "(min-width:1px)"),
            ("screen and (width < calc(1px + 1em))", "screen and (max-width:calc(1px+1em - 0.001px))"),
        ] {
            assert_eq!(run(&format!("@media {query} {{ a {{ top: 0 }} }}"), "chrome80"), format!("@media {want}{{a{{top:0}}}}"), "{query}");
        }
    }

    #[test]
    fn properties() {
        for (css, target, want) in [
            ("inset: 0", "chrome80", "top:0;right:0;bottom:0;left:0"),
            ("inset: 1px 2px 3px !important", "chrome80", "top:1px!important;right:2px!important;bottom:3px!important;left:2px!important"),
            ("inset: var(--x)", "chrome80", "inset:var(--x)"),
            ("margin-inline: 1px; padding-block: 1px 2px", "safari13", "margin-inline-start:1px;margin-inline-end:1px;padding-block-start:1px;padding-block-end:2px"),
            ("border-inline: 1px solid red; border-block-width: 1px 2px", "chrome80", "border-inline-start:1px solid red;border-inline-end:1px solid red;border-block-start-width:1px;border-block-end-width:2px"),
            ("overflow: hidden auto", "safari13", "overflow-x:hidden;overflow-y:auto"),
            ("overflow: hidden", "safari13", "overflow:hidden"),
            ("display: inline flex", "chrome111", "display:inline-flex"),
            ("user-select: none", "safari17", "-webkit-user-select:none;user-select:none"),
            ("user-select: none; -webkit-user-select: text", "safari17", "user-select:none;-webkit-user-select:text"),
            ("position: sticky; height: stretch", "safari12,firefox120", "position:-webkit-sticky;position:sticky;height:-webkit-fill-available;height:-moz-available;height:stretch"),
            ("mask: url(a.png) no-repeat exclude", "chrome111", "-webkit-mask:url(a.png) no-repeat;-webkit-mask-composite:xor;mask:url(a.png) no-repeat exclude"),
            ("transition: backdrop-filter 1s, top 2s", "safari17", "transition:-webkit-backdrop-filter 1s,backdrop-filter 1s,top 2s"),
            ("text-decoration: underline", "safari17", "text-decoration:underline"),
            ("background: image-set(\"a.png\" 1x, url(b.png) 2x)", "chrome111", "background:-webkit-image-set(url(\"a.png\") 1x,url(b.png) 2x);background:image-set(\"a.png\" 1x,url(b.png) 2x)"),
        ] {
            assert_eq!(run(&format!("a {{ {css} }}"), target), format!("a{{{want}}}"), "{css}");
        }
    }

    #[test]
    fn colors() {
        for (css, target, want) in [
            ("color: #11223344", "chrome60", "a{color:rgba(17,34,51,.267)}"),
            ("color: #11223344", "chrome80", "a{color:#11223344}"),
            ("color: rgb(1 2 3 / 50%)", "chrome60", "a{color:rgba(1,2,3,.5)}"),
            ("color: hwb(120 10% 20%)", "chrome80", "a{color:#1acc1a}"),
            ("color: oklch(0.7 0.2 50)", "chrome80", "a{color:#f67300;color:oklch(0.7 0.2 50)}"),
            ("color: oklch(0.5 0.01 50)", "chrome80", "a{color:#68625e}"),
            ("background: url(#abcd) linear-gradient(red, lab(50% 20 30))", "chrome80", "a{background:url(#abcd) linear-gradient(red,#a16945)}"),
            ("color: color-mix(in oklab, var(--a) 50%, transparent)", "chrome80", "a{color:color-mix(in oklab,var(--a) 50%,transparent)}"),
            ("--x: oklch(0.7 0.2 50)", "chrome80", "a{--x:#f67300}@supports (color:oklab(0% 0 0)){a{--x:oklch(0.7 0.2 50)}}"),
            ("--x: oklch(0.5 0.01 50)", "chrome80", "a{--x:#68625e}"),
            ("color: oklch(0.7 0.2 50)", "chrome111", "a{color:oklch(0.7 0.2 50)}"),
        ] {
            assert_eq!(run(&format!("a {{ {css} }}"), target).replace("0.267", ".267").replace("0.5)", ".5)"), want, "{css}");
        }
        assert_eq!(run("@keyframes x { from { color: hwb(120 10% 20%) } to { inset: 0 } }", "chrome80"), "@keyframes x{from{color:#1acc1a}to{top:0;right:0;bottom:0;left:0}}");
    }

    #[test]
    fn what_does_not_change_keeps_its_text_and_places() {
        let css = "/* one */\n.a  { top:0 }\n\n@media print {\n  .b { inset: 0 }\n  .c{left:1px}\n}\n";
        let engines = Engines::of(crate::target::Target::parse("chrome80").unwrap()).unwrap();
        let places: Vec<(usize, u32)> = [css.find(".a").unwrap(), css.find("@media").unwrap(), css.find(".b").unwrap(), css.find("inset").unwrap(), css.find(".c").unwrap(), css.find("left").unwrap()].iter().map(|&p| (p, p as u32)).collect();
        let (out, moved) = lower(css, &places, &engines).unwrap();
        assert_eq!(out, "/* one */\n.a  { top:0 }\n\n@media print {\n  .b {\n    top: 0;\n    right: 0;\n    bottom: 0;\n    left: 0;\n  }\n  .c{left:1px}\n}\n");
        for (at, from) in moved {
            let (new, old) = (&out[at..at + 2], &css[from as usize..from as usize + 2]);
            assert!(new == old || old == "in" && ["to", "ri", "bo", "le"].contains(&new), "{new} {old}");
        }
        for broken in ["a{", "a{b", "a{b:", "a{b:(", "}", "a{&", "@media (", "a{{{", "a{b:\"", "a{&:is(", "@media (width>", "/*", "a{b:#", "a{b:oklch(", "é{é:é(é;&é{é:#é"] {
            let _ = lower(broken, &[], &engines);
        }
    }
}
