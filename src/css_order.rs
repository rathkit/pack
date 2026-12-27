//! The order of the declarations in the rules of a minified style sheet, chosen so that gzip makes it smallest.
//!
//! `a{color:red;display:flex}` and `a{display:flex;color:red}` are the same rule. Which is better depends on the rest of the text: a run of
//! declarations that stood in another rule in the same order is written once. No one order is best for every sheet, so a few are tried and their
//! sizes compared (`gzip_size`): as written, the properties the sheet uses most first, and by name. In a small sheet single declarations are then
//! moved as long as that makes it smaller. How much is tried is counted in bytes, not in time: the output is the same on every machine.
//!
//! Two declarations change places only when they set different things for certain (`group`): `margin-top` stays behind `margin`, and nothing
//! passes a property that is not known here, a custom property, or a rule with other rules in it.

use crate::gzip_size::Sizer;

/// Text beyond this is left in the order it has: counting its size takes longer than all else that is done to it.
const LONGEST: usize = 64 << 10;
/// In text up to this single declarations are moved too.
const SMALL: usize = 8 << 10;
/// How many bytes are counted for that, at most.
const WORK: usize = 128 << 10;

/// What a property sets, by a name that all properties share which set a part of the same: these keep their order. `None` when that is not
/// known: nothing passes it.
fn group(property: &str) -> Option<&str> {
    let plain = match property.strip_prefix('-') {
        Some(rest) if rest.starts_with('-') => return None,
        Some(rest) => ["webkit-", "moz-", "ms-", "o-"].iter().find_map(|p| rest.strip_prefix(p))?,
        None => property,
    };
    Some(match plain {
        "top" | "right" | "bottom" | "left" | "inset" | "inset-inline" | "inset-block" | "inset-inline-start" | "inset-inline-end" | "inset-block-start" | "inset-block-end" => "inset",
        "width" | "height" | "inline-size" | "block-size" => "width",
        "min-width" | "min-height" | "min-inline-size" | "min-block-size" => "min-width",
        "max-width" | "max-height" | "max-inline-size" | "max-block-size" => "max-width",
        "gap" | "row-gap" | "column-gap" | "grid-gap" => "gap",
        "line-height" => "font",
        // Each alone.
        "position" | "display" | "color" | "opacity" | "z-index" | "cursor" | "pointer-events" | "visibility" | "box-sizing" | "float" | "clear" | "content" | "text-transform" | "letter-spacing"
        | "word-spacing" | "text-indent" | "text-overflow" | "box-shadow" | "text-shadow" | "transform" | "transform-origin" | "will-change" | "fill" | "stroke" | "stroke-width" | "resize"
        | "table-layout" | "border-collapse" | "border-spacing" | "caption-side" | "direction" | "appearance" | "filter" | "isolation" | "order" | "user-select" => plain,
        // A shorthand and what it sets.
        _ => {
            let family = |name: &str| plain.strip_prefix(name).is_some_and(|rest| rest.is_empty() || rest.starts_with('-'));
            // (The old `flex-align` sets what `align-items` does.)
            if ["align", "justify", "place"].into_iter().any(|f| family(f) && plain != f) {
                return Some("flex");
            }
            return ["margin", "padding", "border", "background", "overflow", "outline", "transition", "animation", "list-style", "object", "font", "flex", "text-decoration"].into_iter().find(|f| family(f));
        }
    })
}

struct Declaration<'a> {
    text: &'a str,
    property: &'a str,
    group: Option<&'a str>,
}

/// A piece of the sheet: text that stays, then the declarations of one rule.
struct Rule<'a> {
    before: &'a str,
    list: Vec<Declaration<'a>>,
}

/// The rules of `css` that hold two declarations or more and nothing else, with the text before each, and the text after the last.
fn rules(css: &str) -> (Vec<Rule<'_>>, &str) {
    let bytes = css.as_bytes();
    let (mut out, mut kept) = (Vec::new(), 0);
    // Where the innermost block that is open starts, and where its declarations end.
    let mut open: Option<usize> = None;
    let mut ends: Vec<usize> = Vec::new();
    let (mut depth, mut i) = (0usize, 0);
    while i < bytes.len() {
        match bytes[i] {
            q @ (b'"' | b'\'') => {
                i += 1;
                while i < bytes.len() && bytes[i] != q {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'\\' => i += 1,
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                // A comment that is kept says something of what is around it.
                open = None;
                i = css[i + 2..].find("*/").map_or(bytes.len(), |p| i + 2 + p + 1);
            }
            b'(' if css[..i].len() >= 3 && bytes[i - 3..i].eq_ignore_ascii_case(b"url") => i = crate::css::url_end(css, i).max(i + 1) - 1,
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth = depth.saturating_sub(1),
            b'{' => {
                open = Some(i + 1);
                ends.clear();
            }
            b';' if depth == 0 => ends.push(i),
            b'}' => {
                if let Some(start) = open.take() {
                    ends.push(i);
                    let mut from = start;
                    let list: Option<Vec<Declaration>> = ends
                        .iter()
                        .map(|&end| {
                            let text = css.get(from..end)?;
                            from = end + 1;
                            let (property, _) = text.split_once(':')?;
                            Some(Declaration { text, property, group: group(property) })
                        })
                        .collect();
                    if let Some(list) = list.filter(|list| list.len() > 1) {
                        out.push(Rule { before: &css[kept..start], list });
                        kept = i;
                    }
                }
                depth = 0;
            }
            _ => {}
        }
        i += 1;
    }
    (out, &css[kept..])
}

/// For each rule its declarations by number, in the order they are written.
type Order = Vec<Vec<usize>>;

fn write(rules: &[Rule], after: &str, order: &Order, out: &mut String) {
    out.clear();
    for (rule, order) in rules.iter().zip(order) {
        out.push_str(rule.before);
        for (k, &d) in order.iter().enumerate() {
            if k > 0 {
                out.push(';');
            }
            out.push_str(rule.list[d].text);
        }
    }
    out.push_str(after);
}

/// The declarations by `key`, the least first, as far as they may change places.
fn sorted<'a, K: Ord>(rules: &[Rule<'a>], key: impl Fn(&Declaration<'a>) -> K) -> Order {
    let of = |rule: &Rule<'a>| {
        let mut out: Vec<usize> = Vec::with_capacity(rule.list.len());
        let mut left: Vec<usize> = Vec::new();
        let flush = |left: &mut Vec<usize>, out: &mut Vec<usize>| {
            while !left.is_empty() {
                // Of each group only the first that is left can be next.
                let next = (0..left.len()).filter(|&k| left[..k].iter().all(|&e| rule.list[e].group != rule.list[left[k]].group)).min_by_key(|&k| key(&rule.list[left[k]])).expect("one is first");
                out.push(left.remove(next));
            }
        };
        for (k, d) in rule.list.iter().enumerate() {
            if d.group.is_none() {
                flush(&mut left, &mut out);
                out.push(k);
            } else {
                left.push(k);
            }
        }
        flush(&mut left, &mut out);
        out
    };
    rules.iter().map(of).collect()
}

/// `css`, which is minified, with the declarations of its rules in the order that is smallest with gzip.
pub fn order(css: String) -> String {
    if css.len() > LONGEST {
        return css;
    }
    let (rules, after) = rules(&css);
    if !rules.iter().any(|r| r.list.windows(2).any(|w| w[0].group.is_some() && w[1].group.is_some() && w[0].group != w[1].group)) {
        return css;
    }
    let mut used: crate::fxhash::FastMap<&str, usize> = Default::default();
    for d in rules.iter().flat_map(|r| &r.list) {
        *used.entry(d.property).or_default() += 1;
    }
    let mut sizer = Sizer::default();
    let mut text = String::with_capacity(css.len());
    let mut best: Order = rules.iter().map(|r| (0..r.list.len()).collect()).collect();
    let mut least = sizer.size(css.as_bytes());
    for tried in [sorted(&rules, |d| (std::cmp::Reverse(used[d.property]), d.property)), sorted(&rules, |d| d.property)] {
        write(&rules, after, &tried, &mut text);
        let size = sizer.size(text.as_bytes());
        if size < least {
            (least, best) = (size, tried);
        }
    }
    let mut left = if css.len() > SMALL { 0 } else { WORK / css.len().max(1) };
    'all: for r in 0..rules.len() {
        let list = &rules[r].list;
        for from in 0..list.len() {
            for to in 0..list.len() {
                let (low, high) = (from.min(to), from.max(to));
                let own = list[best[r][from]].group;
                if from == to || own.is_none() || (low..=high).any(|k| k != from && (list[best[r][k]].group.is_none() || list[best[r][k]].group == own)) {
                    continue;
                }
                if left == 0 {
                    break 'all;
                }
                left -= 1;
                let moved = best[r].remove(from);
                best[r].insert(to, moved);
                write(&rules, after, &best, &mut text);
                let size = sizer.size(text.as_bytes());
                if size < least {
                    least = size;
                } else {
                    let moved = best[r].remove(to);
                    best[r].insert(from, moved);
                }
            }
        }
    }
    write(&rules, after, &best, &mut text);
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_sets_a_part_of_the_same_keeps_its_order() {
        for (a, b) in [("margin", "margin-top"), ("font", "line-height"), ("left", "inset"), ("border-color", "border-top"), ("-webkit-transition", "transition"), ("flex-flow", "align-items"), ("width", "inline-size")] {
            assert_eq!(group(a), group(b), "{a} {b}");
            assert!(group(a).is_some());
        }
        for unknown in ["--x", "all", "grid-area", "mask", "columns", "*zoom", "src", "-webkit-box-flex", "Color"] {
            assert_eq!(group(unknown), None, "{unknown}");
        }
        assert_ne!(group("color"), group("display"));
    }

    #[test]
    fn every_order_that_is_tried_keeps_what_may_not_move() {
        let css = "a{z-index:1;margin-top:0;color:red;margin:0;--x:1;display:block;color:#000}@media x{b{top:0;src:url(a;b}c);opacity:0;left:0}}c{&:hover{width:0;color:red}}";
        let (rules, after) = rules(css);
        let mut text = String::new();
        write(&rules, after, &sorted(&rules, |_| 0), &mut text);
        assert_eq!(text, css);
        write(&rules, after, &sorted(&rules, |d| d.property), &mut text);
        assert_eq!(text, "a{color:red;margin-top:0;margin:0;z-index:1;--x:1;color:#000;display:block}@media x{b{top:0;src:url(a;b}c);left:0;opacity:0}}c{&:hover{color:red;width:0}}");
    }

    #[test]
    fn declarations_that_stood_in_another_rule_follow_its_order() {
        let css = "a{display:flex;color:red;position:absolute}b{color:red;position:absolute;display:flex}".to_string();
        let out = order(css.clone());
        assert_eq!(out.len(), css.len());
        assert!(out.ends_with(&format!("b{}", &out[1..out.find('}').unwrap() + 1])), "{out}");
    }
}
