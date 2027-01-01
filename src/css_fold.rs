//! Declaration-list rewrites for minified style sheets: longhand properties written as their shorthand, and a
//! longhand that follows its shorthand folded into it.
//!
//! The text is a rule body as the minifier writes it (`a:1;b:2`, no braces). A rewrite is made only where the
//! result computes the same values in every browser that reads the shorthand:
//! - the longhands sit next to each other (nothing between them can read or reset one of them),
//! - every value is one plain token (no `var()`, `env()`, `attr()`, no `!important` unless all share it, no
//!   CSS-wide keyword, which a shorthand cannot mix with other values),
//! - each longhand is there once.
//!
//! `margin-top`..`margin-left`, `padding-*`, `border-*-width`/`-style`/`-color` and the four corner radii are
//! handled in every build. Shorthands that older browsers do not have (`inset`, `margin-inline` and the other logical ones, `gap`, the
//! two-value `overflow`) are made only when the build has a target with engines that all have them (`Support`).

use crate::css::skip_to;
use crate::target::{Feature, Target};

/// The shorthands that the browsers of the build all have, and so may be written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Support {
    pub inset: bool,
    pub logical: bool,
    pub gap: bool,
    pub overflow: bool,
    /// Some browser of the build does not know `#ff000080`, so such a color is `rgba(255,0,0,.5)`.
    pub no_hex_alpha: bool,
}

impl Support {
    pub fn of(target: Target) -> Support {
        Support { inset: target.css_supports(Feature::CssInset), logical: target.css_supports(Feature::CssLogical), gap: target.css_supports(Feature::CssGap), overflow: target.css_supports(Feature::CssOverflow), no_hex_alpha: crate::css_lower::Engines::of(target).is_some_and(|e| !e.hex_alpha()) }
    }

    /// What the browsers have that read the rules in an `@layer` or `@container` block: both came after all of these shorthands.
    pub fn all() -> Support {
        Support { inset: true, logical: true, gap: true, overflow: true, no_hex_alpha: false }
    }

    fn any(self) -> bool {
        self.inset || self.logical || self.gap || self.overflow
    }
}

/// A shorthand of two values and its two longhands, in the order the shorthand takes them.
struct Pair {
    short: &'static str,
    longs: [&'static str; 2],
    kind: u8,
}

const LOGICAL: u8 = 0;
const GAP: u8 = 1;
const OVERFLOW: u8 = 2;

const PAIRS: &[Pair] = &[
    Pair { short: "margin-inline", longs: ["margin-inline-start", "margin-inline-end"], kind: LOGICAL },
    Pair { short: "margin-block", longs: ["margin-block-start", "margin-block-end"], kind: LOGICAL },
    Pair { short: "padding-inline", longs: ["padding-inline-start", "padding-inline-end"], kind: LOGICAL },
    Pair { short: "padding-block", longs: ["padding-block-start", "padding-block-end"], kind: LOGICAL },
    Pair { short: "inset-inline", longs: ["inset-inline-start", "inset-inline-end"], kind: LOGICAL },
    Pair { short: "inset-block", longs: ["inset-block-start", "inset-block-end"], kind: LOGICAL },
    Pair { short: "gap", longs: ["row-gap", "column-gap"], kind: GAP },
    Pair { short: "overflow", longs: ["overflow-x", "overflow-y"], kind: OVERFLOW },
];

/// A shorthand and its longhands in the order its four values take.
struct Family {
    short: &'static str,
    longs: [&'static str; 4],
}

const FAMILIES: &[Family] = &[
    Family { short: "inset", longs: ["top", "right", "bottom", "left"] },
    Family { short: "margin", longs: ["margin-top", "margin-right", "margin-bottom", "margin-left"] },
    Family { short: "padding", longs: ["padding-top", "padding-right", "padding-bottom", "padding-left"] },
    Family { short: "border-width", longs: ["border-top-width", "border-right-width", "border-bottom-width", "border-left-width"] },
    Family { short: "border-style", longs: ["border-top-style", "border-right-style", "border-bottom-style", "border-left-style"] },
    Family { short: "border-color", longs: ["border-top-color", "border-right-color", "border-bottom-color", "border-left-color"] },
    Family { short: "border-radius", longs: ["border-top-left-radius", "border-top-right-radius", "border-bottom-right-radius", "border-bottom-left-radius"] },
];

#[derive(Clone)]
struct Decl {
    name: String,
    value: String,
    important: bool,
}

impl Decl {
    fn write(&self, out: &mut String) {
        out.push_str(&self.name);
        out.push(':');
        out.push_str(&self.value);
        if self.important {
            out.push_str("!important");
        }
    }
}

/// The declarations of a body, or `None` when it holds anything but plain `name:value` parts (an at-rule, a nested rule).
fn split(body: &str) -> Option<Vec<Decl>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < body.len() {
        let end = skip_to(body, i, &[b';', b'{', b'}']);
        if end < body.len() && body.as_bytes()[end] != b';' {
            return None;
        }
        let part = &body[i..end];
        i = (end + 1).min(body.len() + 1);
        if part.is_empty() {
            continue;
        }
        let colon = part.find(':')?;
        let name = part[..colon].trim();
        if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') {
            return None;
        }
        let (value, important) = match part[colon + 1..].strip_suffix("!important") {
            Some(v) => (v, true),
            None => (&part[colon + 1..], false),
        };
        out.push(Decl { name: name.to_string(), value: value.to_string(), important });
    }
    Some(out)
}

/// The value as parts split at spaces outside parentheses, when it is made only of plain words, numbers, colors and calls.
fn parts(value: &str) -> Option<Vec<&str>> {
    let lower = value.to_ascii_lowercase();
    if value.is_empty() || value.contains(['"', '\'', '\\', '/', '!', '{', '}', ';']) || lower.contains("var(") || lower.contains("env(") || lower.contains("attr(") || lower.contains("--") {
        return None;
    }
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (i, c) in value.bytes().enumerate() {
        match c {
            b'(' => depth += 1,
            b')' => depth -= 1,
            b' ' if depth == 0 => {
                if i > start {
                    out.push(&value[start..i]);
                }
                start = i + 1;
            }
            _ => {}
        }
        if depth < 0 {
            return None;
        }
    }
    if depth != 0 {
        return None;
    }
    if start < value.len() {
        out.push(&value[start..]);
    }
    let keyword = |p: &str| matches!(p.to_ascii_lowercase().as_str(), "inherit" | "initial" | "unset" | "revert" | "revert-layer");
    if out.is_empty() || out.iter().any(|p| keyword(p)) {
        return None;
    }
    Some(out)
}

/// Four values, written with as few as mean the same (`top right bottom left`).
fn reduce(v: [&str; 4]) -> String {
    // A zero length needs no unit (every longhand of these families is a length, a color or a style keyword).
    fn z(x: &str) -> &str {
        if crate::css::is_zero_length(x) { "0" } else { x }
    }
    let [t, r, b, l] = [z(v[0]), z(v[1]), z(v[2]), z(v[3])];
    if l == r {
        if b == t {
            if r == t {
                return t.to_string();
            }
            return format!("{t} {r}");
        }
        return format!("{t} {r} {b}");
    }
    format!("{t} {r} {b} {l}")
}

/// The four sides of a shorthand value of one to four parts.
fn expand<'a>(p: &[&'a str]) -> Option<[&'a str; 4]> {
    match p.len() {
        1 => Some([p[0]; 4]),
        2 => Some([p[0], p[1], p[0], p[1]]),
        3 => Some([p[0], p[1], p[2], p[1]]),
        4 => Some([p[0], p[1], p[2], p[3]]),
        _ => None,
    }
}

/// Whether a declaration of `name` may set a property of the family (or its logical counterpart), so that none of them may move past it.
fn touches(fam: &Family, name: &str) -> bool {
    let stem = if fam.short.starts_with("border") { "border" } else { fam.short };
    name == "all" || name.contains(stem) || fam.longs.contains(&name)
}

/// The four sides of a family, each declared once with other declarations between them, moved together: to where the last one is.
fn gather(fam: &Family, decls: &mut Vec<Decl>) -> bool {
    let at: Vec<usize> = (0..decls.len()).filter(|&i| fam.longs.contains(&decls[i].name.to_ascii_lowercase().as_str())).collect();
    let [first, .., last] = at[..] else { return false };
    if at.len() != 4 || last - first == 3 {
        return false;
    }
    let plain = |i: usize| decls[i].important == decls[first].important && parts(&decls[i].value).is_some_and(|p| p.len() == 1);
    let mut names: Vec<String> = at.iter().map(|&i| decls[i].name.to_ascii_lowercase()).collect();
    names.sort_unstable();
    names.dedup();
    if names.len() != 4 || !at.iter().all(|&i| plain(i)) || (first..last).any(|i| !at.contains(&i) && touches(fam, &decls[i].name.to_ascii_lowercase())) {
        return false;
    }
    let sides: Vec<Decl> = at.iter().rev().map(|&i| decls.remove(i)).collect();
    let to = last - 3;
    decls.splice(to..to, sides.into_iter().rev());
    true
}

/// The rewritten body; the text itself when nothing applies or the body is not a plain list of declarations.
pub fn fold(body: &str, support: Support) -> String {
    // One declaration alone has nothing to go with.
    if !body.contains(';') {
        return body.to_string();
    }
    let sides = body.contains("-top") || body.contains("-right") || body.contains("-bottom") || body.contains("-left") || (support.inset && (body.contains("top:") || body.contains("left:") || body.contains("right:") || body.contains("bottom:")));
    let pairs = support.any() && (body.contains("-start") || body.contains("-end") || body.contains("gap") || body.contains("overflow"));
    let flow = body.contains("flex-direction") && body.contains("flex-wrap");
    let grid = body.contains("grid-row:") && body.contains("grid-column:") || body.contains("grid-template-areas:");
    let prefixed = body.contains("-webkit-") || body.contains("-moz-") || body.contains("-o-");
    if !body.contains(':') || (!sides && !pairs && !flow && !grid && !prefixed) {
        return body.to_string();
    }
    let Some(mut decls) = split(body) else { return body.to_string() };
    let mut changed = false;
    if flow {
        changed |= fold_flow(&mut decls);
    }
    if prefixed {
        changed |= drop_prefixed(&mut decls);
    }
    if grid {
        changed |= fold_grid(&mut decls);
    }
    for fam in FAMILIES {
        if fam.short == "inset" && !support.inset {
            continue;
        }
        if !decls.iter().any(|d| fam.short.eq_ignore_ascii_case(&d.name) || fam.longs.iter().any(|l| l.eq_ignore_ascii_case(&d.name))) {
            continue;
        }
        changed |= gather(fam, &mut decls);
        let mut i = 0;
        while i < decls.len() {
            let name = decls[i].name.to_ascii_lowercase();
            // A shorthand followed by longhands of its own sides: the longhands are written into it.
            if name == fam.short {
                let imp = decls[i].important;
                let Some(mut sides) = parts(&decls[i].value).and_then(|p| expand(&p).map(|a| a.map(str::to_string))) else {
                    i += 1;
                    continue;
                };
                let mut j = i + 1;
                let mut seen = [false; 4];
                let mut folded = false;
                while j < decls.len() {
                    let n = decls[j].name.to_ascii_lowercase();
                    match fam.longs.iter().position(|l| *l == n) {
                        Some(k) if !seen[k] && decls[j].important == imp && parts(&decls[j].value).is_some_and(|p| p.len() == 1) => {
                            seen[k] = true;
                            folded = true;
                            sides[k] = decls.remove(j).value;
                        }
                        // What cannot read or set a side may stand between.
                        None if !touches(fam, &n) => j += 1,
                        _ => break,
                    }
                }
                if folded {
                    decls[i].value = reduce([&sides[0], &sides[1], &sides[2], &sides[3]]);
                    changed = true;
                }
                i += 1;
                continue;
            }
            // Four longhands in a row: the shorthand.
            if fam.longs.contains(&name.as_str()) {
                let mut j = i;
                while j < decls.len() && fam.longs.contains(&decls[j].name.to_ascii_lowercase().as_str()) {
                    j += 1;
                }
                if j - i == 4 {
                    let imp = decls[i].important;
                    let mut vals: [Option<&str>; 4] = [None; 4];
                    let mut ok = true;
                    for d in &decls[i..j] {
                        let k = fam.longs.iter().position(|l| *l == d.name.to_ascii_lowercase()).unwrap();
                        let single = parts(&d.value).is_some_and(|p| p.len() == 1);
                        if vals[k].is_some() || !single || d.important != imp {
                            ok = false;
                            break;
                        }
                        vals[k] = Some(&d.value);
                    }
                    if ok {
                        let v = [vals[0].unwrap(), vals[1].unwrap(), vals[2].unwrap(), vals[3].unwrap()];
                        let value = reduce(v);
                        decls.splice(i..j, [Decl { name: fam.short.to_string(), value, important: imp }]);
                        changed = true;
                        i += 1;
                        continue;
                    }
                }
                i = j.max(i + 1);
                continue;
            }
            i += 1;
        }
    }
    if pairs {
        changed |= fold_pairs(&mut decls, support);
    }
    if !changed {
        return body.to_string();
    }
    let mut out = String::with_capacity(body.len());
    for (k, d) in decls.iter().enumerate() {
        if k > 0 {
            out.push(';');
        }
        d.write(&mut out);
    }
    out
}

/// `flex-direction` and `flex-wrap` next to each other are `flex-flow` (the value that is the initial one is left out). Both browsers that have
/// either longhand have the shorthand.
fn fold_flow(decls: &mut Vec<Decl>) -> bool {
    let mut changed = false;
    let mut i = 0;
    while i + 1 < decls.len() {
        let (a, b) = (decls[i].name.to_ascii_lowercase(), decls[i + 1].name.to_ascii_lowercase());
        let direction_first = a == "flex-direction" && b == "flex-wrap";
        if (direction_first || (a == "flex-wrap" && b == "flex-direction")) && decls[i].important == decls[i + 1].important {
            let (d, w) = if direction_first { (&decls[i], &decls[i + 1]) } else { (&decls[i + 1], &decls[i]) };
            let (dv, wv) = (d.value.to_ascii_lowercase(), w.value.to_ascii_lowercase());
            if matches!(dv.as_str(), "row" | "row-reverse" | "column" | "column-reverse") && matches!(wv.as_str(), "nowrap" | "wrap" | "wrap-reverse") {
                let value = match (dv.as_str(), wv.as_str()) {
                    ("row", "nowrap") => "row".to_string(),
                    ("row", _) => wv,
                    (_, "nowrap") => dv,
                    _ => format!("{dv} {wv}"),
                };
                let important = decls[i].important;
                decls.splice(i..i + 2, [Decl { name: "flex-flow".to_string(), value, important }]);
                changed = true;
            }
        }
        i += 1;
    }
    changed
}

/// The properties that browsers have had without a prefix since long before those that read `#0000`, which every build writes.
const UNPREFIXED: &[&str] = &["border-radius", "box-shadow", "box-sizing", "transform", "transition", "animation"];

/// `-webkit-border-radius:0;border-radius:0` is `border-radius:0`: prefixed spellings right before the property itself, all with its value.
fn drop_prefixed(decls: &mut Vec<Decl>) -> bool {
    let before = decls.len();
    let mut i = decls.len();
    while i > 0 {
        i -= 1;
        if !UNPREFIXED.contains(&decls[i].name.as_str()) {
            continue;
        }
        while i > 0 {
            let (d, own) = (&decls[i - 1], &decls[i]);
            let bare = ["-webkit-", "-moz-", "-o-"].iter().find_map(|prefix| d.name.strip_prefix(prefix));
            if bare != Some(own.name.as_str()) || d.value != own.value || d.important != own.important {
                break;
            }
            decls.remove(i - 1);
            i -= 1;
        }
    }
    decls.len() != before
}

/// A side of a grid area, `3` or `3/span 2`: its start, and its end when it is given. `None` for what may not stand in `grid-area`.
fn grid_line(value: &str) -> Option<(&str, Option<&str>)> {
    let plain = |t: &str| !t.is_empty() && t.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b' ' | b'_')) && !t.starts_with("--") && parts(t).is_some();
    let (start, end) = match value.split_once('/') {
        Some((start, end)) => (start.trim(), Some(end.trim())),
        None => (value, None),
    };
    (plain(start) && end.is_none_or(plain)).then_some((start, end))
}

/// The sizes of the tracks of a grid when each stands for one track, with nothing else (`repeat()`, a name for a line, `none`, `subgrid`).
fn tracks(value: &str) -> Option<Vec<&str>> {
    let p = parts(value)?;
    let size = |t: &&str| {
        let t = t.to_ascii_lowercase();
        let number = t.starts_with(|c: char| c.is_ascii_digit() || c == '.');
        number || matches!(t.as_str(), "auto" | "min-content" | "max-content") || t.starts_with("minmax(") || t.starts_with("fit-content(")
    };
    p.iter().all(size).then_some(p)
}

/// The strings of `grid-template-areas`, with their quotes.
fn area_rows(value: &str) -> Option<Vec<&str>> {
    let mut rows = Vec::new();
    let mut rest = value.trim();
    while !rest.is_empty() {
        let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let end = 1 + rest[1..].find(quote)?;
        if rest[..end].contains('\\') {
            return None;
        }
        rows.push(&rest[..=end]);
        rest = rest[end + 1..].trim_start();
    }
    (!rows.is_empty()).then_some(rows)
}

/// `grid-row` and `grid-column` next to each other are `grid-area`, and `grid-template-areas`, `-rows` and `-columns` next to each other are
/// `grid-template`. Each shorthand sets those longhands and nothing else, and came to browsers with them.
fn fold_grid(decls: &mut Vec<Decl>) -> bool {
    let mut changed = false;
    let mut i = 0;
    while i + 1 < decls.len() {
        let important = decls[i].important;
        let find = |name: &str, n: usize| decls[i..(i + n).min(decls.len())].iter().find(|d| d.name == name && d.important == important).map(|d| d.value.as_str());
        let area = || {
            let ((row, row_end), (column, column_end)) = (grid_line(find("grid-row", 2)?)?, grid_line(find("grid-column", 2)?)?);
            // An end that is left out is `auto`, or the name the start is: the same in all three properties.
            match (row_end, column_end) {
                (None, None) => Some(format!("{row}/{column}")),
                (Some(re), None) => Some(format!("{row}/{column}/{re}")),
                (Some(re), Some(ce)) => Some(format!("{row}/{column}/{re}/{ce}")),
                (None, Some(ce)) => row.bytes().all(|c| c.is_ascii_digit() || c == b'-').then(|| format!("{row}/{column}/auto/{ce}")),
            }
        };
        let template = || {
            let areas = area_rows(find("grid-template-areas", 3)?)?;
            let (rows, columns) = (tracks(find("grid-template-rows", 3)?)?, tracks(find("grid-template-columns", 3)?)?);
            if areas.len() != rows.len() {
                return None;
            }
            let mut out = String::new();
            for (area, size) in areas.iter().zip(rows) {
                out.push_str(area);
                // A row without a size is `auto`.
                if !size.eq_ignore_ascii_case("auto") {
                    out.push_str(size);
                }
            }
            Some(format!("{out}/{}", columns.join(" ")))
        };
        let (name, value, n) = match (area(), template()) {
            (Some(value), _) => ("grid-area", value, 2),
            (_, Some(value)) => ("grid-template", value, 3),
            _ => {
                i += 1;
                continue;
            }
        };
        decls.splice(i..i + n, [Decl { name: name.to_string(), value, important }]);
        changed = true;
        i += 1;
    }
    changed
}

/// A pair of values of one or two parts: `(first, second)`, the second being the first when there is one.
fn two<'a>(p: &[&'a str]) -> Option<[&'a str; 2]> {
    match p.len() {
        1 => Some([p[0], p[0]]),
        2 => Some([p[0], p[1]]),
        _ => None,
    }
}

fn reduce2(a: &str, b: &str) -> String {
    fn z(x: &str) -> &str {
        if crate::css::is_zero_length(x) { "0" } else { x }
    }
    let (a, b) = (z(a), z(b));
    if a == b { a.to_string() } else { format!("{a} {b}") }
}

/// The two-value shorthands (`margin-inline`, `gap`, `overflow`): two longhands in a row become the shorthand, and a longhand after its
/// shorthand is written into it. The same conditions as for the four sides.
fn fold_pairs(decls: &mut Vec<Decl>, support: Support) -> bool {
    let mut changed = false;
    for pair in PAIRS {
        let allowed = match pair.kind {
            LOGICAL => support.logical,
            GAP => support.gap,
            _ => support.overflow,
        };
        if !allowed {
            continue;
        }
        let mut i = 0;
        while i < decls.len() {
            let name = decls[i].name.to_ascii_lowercase();
            if name == pair.short {
                let mut j = i + 1;
                let mut seen = [false; 2];
                while j < decls.len() {
                    let n = decls[j].name.to_ascii_lowercase();
                    match pair.longs.iter().position(|l| *l == n) {
                        Some(k) if !seen[k] => {
                            seen[k] = true;
                            j += 1;
                        }
                        _ => break,
                    }
                }
                if j > i + 1 {
                    let imp = decls[i].important;
                    let values = parts(&decls[i].value).and_then(|p| two(&p).map(|a| a.map(str::to_string)));
                    let ok = values.is_some() && decls[i + 1..j].iter().all(|d| d.important == imp && parts(&d.value).is_some_and(|p| p.len() == 1));
                    if ok {
                        let mut values = values.unwrap();
                        for d in &decls[i + 1..j] {
                            let k = pair.longs.iter().position(|l| *l == d.name.to_ascii_lowercase()).unwrap();
                            values[k] = d.value.clone();
                        }
                        decls[i].value = reduce2(&values[0], &values[1]);
                        decls.drain(i + 1..j);
                        changed = true;
                    }
                }
                i += 1;
                continue;
            }
            if pair.longs.contains(&name.as_str()) && i + 1 < decls.len() {
                let next = decls[i + 1].name.to_ascii_lowercase();
                let different = pair.longs.contains(&next.as_str()) && next != name;
                let single = |d: &Decl| parts(&d.value).is_some_and(|p| p.len() == 1);
                if different && decls[i].important == decls[i + 1].important && single(&decls[i]) && single(&decls[i + 1]) {
                    let (first, second) = if name == pair.longs[0] { (&decls[i], &decls[i + 1]) } else { (&decls[i + 1], &decls[i]) };
                    let value = reduce2(&first.value, &second.value);
                    let imp = first.important;
                    decls.splice(i..i + 2, [Decl { name: pair.short.to_string(), value, important: imp }]);
                    changed = true;
                    i += 1;
                    continue;
                }
            }
            i += 1;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::{fold as fold_with, Support};

    fn fold(body: &str) -> String {
        fold_with(body, Support::default())
    }

    fn all(body: &str) -> String {
        fold_with(body, Support::all())
    }

    #[test]
    fn four_sides_in_a_row_become_the_shorthand() {
        assert_eq!(fold("margin-top:1px;margin-right:2px;margin-bottom:3px;margin-left:4px"), "margin:1px 2px 3px 4px");
        assert_eq!(fold("color:red;padding-left:2px;padding-top:1px;padding-right:2px;padding-bottom:1px;x:y"), "color:red;padding:1px 2px;x:y");
        assert_eq!(fold("margin-top:0;margin-right:0;margin-bottom:0;margin-left:0"), "margin:0");
        assert_eq!(fold("border-top-color:red;border-right-color:red;border-bottom-color:blue;border-left-color:red"), "border-color:red red blue");
        assert_eq!(fold("border-top-left-radius:1px;border-top-right-radius:2px;border-bottom-right-radius:1px;border-bottom-left-radius:2px"), "border-radius:1px 2px");
    }

    #[test]
    fn a_longhand_after_its_shorthand_is_folded_in() {
        assert_eq!(fold("margin:0 auto;margin-top:5px"), "margin:5px auto 0");
        assert_eq!(fold("padding:1px;padding-left:2px;padding-right:2px;color:red"), "padding:1px 2px;color:red");
        assert_eq!(fold("margin:0;margin-top:1px;margin-top:2px"), "margin:1px 0 0;margin-top:2px");
    }

    #[test]
    fn anything_that_could_differ_is_left_alone() {
        // not all four, a var(), a keyword, a different importance, two parts, a gap in between
        for body in [
            "margin-top:1px;margin-right:2px;margin-bottom:3px",
            "margin-top:var(--a);margin-right:2px;margin-bottom:3px;margin-left:4px",
            "margin-top:inherit;margin-right:2px;margin-bottom:3px;margin-left:4px",
            "margin-top:1px!important;margin-right:2px;margin-bottom:3px;margin-left:4px",
            "border-top-left-radius:1px 2px;border-top-right-radius:2px;border-bottom-right-radius:1px;border-bottom-left-radius:2px",
            "margin-top:1px;margin-right:2px;margin-top:3px;margin-left:4px",
            "margin:var(--a);margin-top:5px",
            "margin:0!important;margin-top:5px",
            "margin:0 0 0 0 0;margin-top:5px",
            "margin:0;margin-top:5px 6px",
        ] {
            assert_eq!(fold(body), body);
        }
    }

    #[test]
    fn sides_with_other_declarations_between_them_are_gathered() {
        assert_eq!(fold("margin-top:1px;color:red;margin-left:2px;margin-right:2px;a:b;margin-bottom:1px;c:d"), "color:red;a:b;margin:1px 2px;c:d");
        assert_eq!(fold("margin:0 1px;color:red;margin-bottom:-1px"), "margin:0 1px -1px;color:red");
        assert_eq!(all("left:0;pointer-events:none;position:fixed;top:0;bottom:0;right:0"), "pointer-events:none;position:fixed;inset:0");
        // Something between them that sets a side too, a side twice, one that is important.
        for body in ["margin-top:1px;margin-inline:3px;margin-left:2px;margin-right:2px;margin-bottom:1px", "margin-top:1px;all:unset;margin-left:2px;margin-right:2px;margin-bottom:1px", "margin-top:1px;a:b;margin-top:2px;margin-left:2px;c:d;margin-right:2px;margin-bottom:1px", "margin-top:1px!important;a:b;margin-left:2px;margin-right:2px;margin-bottom:1px", "margin:0;margin-inline-start:2px;margin-left:1px", "margin:0;color:red;margin-left:var(--x)"] {
            assert_eq!(fold(body), body);
        }
    }

    #[test]
    fn a_prefixed_spelling_before_the_property_itself_goes() {
        assert_eq!(fold("-moz-border-radius:0;-webkit-border-radius:0;border-radius:0;color:red"), "border-radius:0;color:red");
        // Another value, another place, a property that is still needed with its prefix, or nothing without it.
        for body in ["-webkit-border-radius:1px;border-radius:0", "border-radius:0;-webkit-border-radius:0", "-webkit-box-shadow:none;color:red;box-shadow:none", "-webkit-user-select:none;user-select:none", "-moz-box-sizing:border-box", "-webkit-transform:none!important;transform:none"] {
            assert_eq!(fold(body), body);
        }
    }

    #[test]
    fn grid_longhands_become_their_shorthand() {
        assert_eq!(fold("grid-row:3;grid-column:1"), "grid-area:3/1");
        assert_eq!(fold("a:b;grid-column:1/3;grid-row:2/span 2;c:d"), "a:b;grid-area:2/1/span 2/3;c:d");
        assert_eq!(fold("grid-row:1/-1;grid-column:main"), "grid-area:1/main/-1");
        assert_eq!(fold("grid-row:2;grid-column:1/3"), "grid-area:2/1/auto/3");
        assert_eq!(fold("grid-template-areas:\"a b\"\"c d\";grid-template-rows:1fr auto;grid-template-columns:auto minmax(0,1fr)"), "grid-template:\"a b\"1fr\"c d\"/auto minmax(0,1fr)");
        // A named row with an end for the column only; a variable; a keyword; one of them important; something between them.
        for body in ["grid-row:x;grid-column:1/3", "grid-row:var(--r);grid-column:1", "grid-row:inherit;grid-column:1", "grid-row:1!important;grid-column:1", "grid-row:1;color:red;grid-column:1"] {
            assert_eq!(fold(body), body);
        }
        // Other numbers of rows, tracks the shorthand cannot say, and one longhand missing.
        for (rows, columns) in [("1fr", "auto"), ("repeat(2,1fr)", "auto"), ("1fr 1fr", "repeat(2,1fr)"), ("1fr 1fr", "none"), ("[x] 1fr 1fr", "auto"), ("1fr 1fr", "var(--c)")] {
            let body = format!("grid-template-areas:\"a\"\"b\";grid-template-rows:{rows};grid-template-columns:{columns}");
            assert_eq!(fold(&body), body);
        }
        assert_eq!(fold("grid-template-areas:\"a\";grid-template-rows:1fr"), "grid-template-areas:\"a\";grid-template-rows:1fr");
    }

    #[test]
    fn calls_with_spaces_count_as_one_value() {
        assert_eq!(fold("margin-top:calc(1px + 2px);margin-right:0;margin-bottom:calc(1px + 2px);margin-left:0"), "margin:calc(1px + 2px) 0");
    }

    #[test]
    fn the_shorthands_with_support_gaps_are_made_only_with_support() {
        let cases = [
            ("top:0;right:0;bottom:0;left:0", "inset:0"),
            ("left:1px;top:2px;right:1px;bottom:2px", "inset:2px 1px"),
            ("margin-inline-start:1px;margin-inline-end:2px", "margin-inline:1px 2px"),
            ("padding-block-end:3px;padding-block-start:3px;color:red", "padding-block:3px;color:red"),
            ("row-gap:4px;column-gap:8px", "gap:4px 8px"),
            ("column-gap:0px;row-gap:0", "gap:0"),
            ("overflow-x:hidden;overflow-y:auto", "overflow:hidden auto"),
            ("overflow:hidden;overflow-y:auto", "overflow:hidden auto"),
            ("gap:1px;column-gap:2px", "gap:1px 2px"),
            ("inset:0;top:5px", "inset:5px 0 0"),
        ];
        for (before, after) in cases {
            assert_eq!(all(before), after, "{before}");
            assert_eq!(fold(before), before.replace("padding-block-end:3px;padding-block-start:3px", "padding-block-end:3px;padding-block-start:3px"), "{before} without support");
        }
        // Only what the browsers have: gap and overflow without the logical ones.
        let some = Support { gap: true, ..Support::default() };
        assert_eq!(fold_with("row-gap:1px;column-gap:1px;margin-inline-start:1px;margin-inline-end:1px", some), "gap:1px;margin-inline-start:1px;margin-inline-end:1px");
    }

    #[test]
    fn a_pair_that_could_differ_is_left_alone() {
        for body in [
            "row-gap:1px;color:red;column-gap:2px",
            "row-gap:var(--a);column-gap:2px",
            "row-gap:1px!important;column-gap:2px",
            "row-gap:1px;row-gap:2px",
            "overflow-x:inherit;overflow-y:auto",
            "gap:1px 2px 3px;column-gap:2px",
            "top:0;right:0;bottom:0",
            "top:0;right:0;bottom:0;left:var(--l)",
        ] {
            assert_eq!(all(body), body);
        }
    }
}
