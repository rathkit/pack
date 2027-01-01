//! Where the parts of a shortened style sheet come from, for its source map.
//!
//! Shortening joins rules, joins longhands into their shorthand and puts declarations in another order. Rather than taking the places through
//! all of that, they are found again afterwards: a rule by its selectors and the blocks it is in, a declaration by its name among the rules
//! with those selectors. So a sheet is the same with a map and without.

use crate::css::{skip_to, split_at_top};
use crate::fxhash::FastMap;

/// A declaration: where it starts, its name and its value.
type Declaration<'a> = (usize, &'a str, &'a str);

struct Rule<'a> {
    at: usize,
    /// The headers of the blocks it is in, as one number, and its own header.
    path: u64,
    header: &'a str,
    list: Vec<Declaration<'a>>,
}

fn hash(path: u64, text: &str) -> u64 {
    // (A selector that shortening spells in another way, `::before` as `:before`, is the same one.)
    let short = if text.contains([':', '*', '"', '\'']) && !text.starts_with('@') { crate::css::tighten_combinators(text) } else { String::new() };
    let text = if short.is_empty() { text } else { &short };
    // (Spaces and the case of letters are what it changes besides.)
    text.bytes().filter(|b| !b.is_ascii_whitespace()).fold(path ^ 0xcbf29ce484222325, |h, b| (h ^ u64::from(b.to_ascii_lowercase())).wrapping_mul(0x100000001b3))
}

/// The rules of minified text, in the order they stand in, blocks before what they hold.
fn rules(css: &str) -> Vec<Rule<'_>> {
    let b = css.as_bytes();
    let mut out: Vec<Rule> = Vec::new();
    // The blocks that are open, as places in `out`.
    let mut open: Vec<usize> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_whitespace() || b[i] == b';' {
            i += 1;
            continue;
        }
        if css[i..].starts_with("/*") {
            i = css[i + 2..].find("*/").map_or(b.len(), |p| i + p + 4);
            continue;
        }
        if b[i] == b'}' {
            open.pop();
            i += 1;
            continue;
        }
        let stop = skip_to(css, i, b"{};");
        let text = &css[i..stop];
        let path = open.last().map_or(0, |&k| hash(out[k].path, out[k].header));
        if b.get(stop) == Some(&b'{') && !text.starts_with("--") || open.is_empty() {
            out.push(Rule { at: i, path, header: text, list: Vec::new() });
            if b.get(stop) == Some(&b'{') {
                open.push(out.len() - 1);
                i = stop + 1;
                continue;
            }
        } else if let Some(&k) = open.last() {
            let colon = text.find(':').unwrap_or(text.len());
            out[k].list.push((i, text[..colon].trim(), text.get(colon + 1..).unwrap_or("").trim()));
            if b.get(stop) == Some(&b'{') {
                // The value of a custom property with a block in it.
                let mut depth = 1;
                i = stop + 1;
                while depth > 0 && i < b.len() {
                    i = skip_to(css, i, b"{}");
                    depth = if b.get(i) == Some(&b'{') { depth + 1 } else { depth - 1 };
                    i += 1;
                }
                continue;
            }
        }
        i = stop;
    }
    out
}

/// The places for `new`, which is `old` after it was shortened: `places` are those of `old`, each with what it stands for.
pub fn find<T: Copy>(old: &str, places: &[(usize, T)], new: &str) -> Vec<(usize, T)> {
    if places.is_empty() {
        return Vec::new();
    }
    let was = rules(old);
    // The rules with a selector, by the blocks they are in.
    let mut with: FastMap<u64, Vec<usize>> = FastMap::default();
    for (k, rule) in was.iter().enumerate() {
        for selector in split_at_top(rule.header, b',') {
            with.entry(hash(rule.path, selector)).or_default().push(k);
        }
    }
    let origin = |at: usize| places[places.partition_point(|p| p.0 <= at).max(1) - 1].1;
    let mut out: Vec<(usize, T)> = Vec::new();
    // How far the old rules are used up: of two with the same selectors, the one that comes next.
    let mut last = 0;
    for rule in rules(new) {
        let mut from: Vec<usize> = Vec::new();
        let mut at = rule.at;
        for selector in split_at_top(rule.header, b',') {
            let mine = with.get(&hash(rule.path, selector)).map_or(&[][..], Vec::as_slice);
            // The one that holds the first declaration, if there is one.
            let holds = |k: &&usize| rule.list.first().is_none_or(|(_, name, value)| was[**k].list.iter().any(|(_, n, v)| n == name && v == value));
            let found = mine.iter().filter(|&&k| k >= last).find(holds).or_else(|| mine.iter().find(holds)).or_else(|| mine.iter().find(|&&k| k >= last)).or_else(|| mine.last());
            if let Some(&k) = found {
                out.push((at, origin(was[k].at)));
                if from.is_empty() {
                    last = k;
                }
            }
            from.extend(mine);
            at += selector.len() + 1;
        }
        from.sort_unstable();
        from.dedup();
        for &(at, name, value) in &rule.list {
            let all = || from.iter().flat_map(|&k| was[k].list.iter().map(move |d| (k, d)));
            let near = |list: Vec<(usize, &Declaration)>| list.iter().find(|(k, _)| *k >= last).or(list.last()).map(|(_, d)| d.0);
            let same = near(all().filter(|(_, d)| d.1.eq_ignore_ascii_case(name) && d.2 == value).collect());
            // (Of several with the name the last one counts.)
            let named = || all().filter(|(_, d)| d.1.eq_ignore_ascii_case(name)).last().map(|(_, d)| d.0);
            let part = || all().find(|(_, d)| is_part(d.1, name) || is_part(name, d.1)).map(|(_, d)| d.0);
            if let Some(found) = same.or_else(named).or_else(part) {
                out.push((at, origin(found)));
            }
        }
    }
    // (A declaration may stand behind a rule inside its rule.)
    out.sort_by_key(|p| p.0);
    out
}

/// Whether `long` is a longhand of `short`, as far as the names say.
fn is_part(long: &str, short: &str) -> bool {
    match short {
        "inset" => matches!(long, "top" | "right" | "bottom" | "left"),
        "gap" => matches!(long, "row-gap" | "column-gap"),
        "border-width" | "border-style" | "border-color" => long.starts_with("border-") && long.ends_with(&short[6..]),
        "border-radius" => long.starts_with("border-") && long.ends_with("-radius"),
        _ => long.strip_prefix(short).is_some_and(|rest| rest.starts_with('-')),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text that each place of the shortened sheet points to, up to its end.
    fn run(old: &str) -> String {
        let places: Vec<(usize, usize)> = old.char_indices().filter(|(i, c)| (*i == 0 || matches!(old.as_bytes()[i - 1], b'{' | b'}' | b';' | b',')) && *c != '}').map(|(i, _)| (i, i)).collect();
        let new = crate::css::minify_text(old);
        let word = |text: &str| text[..text.find([':', '{', '}', ';', ',']).unwrap_or(text.len())].to_string();
        find(old, &places, &new).iter().map(|&(to, from)| format!("{}<{}@{from}", word(&new[to..]), word(&old[from..]))).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn places_are_found_again() {
        assert_eq!(run(".a{color:#ff0000;top:0px}"), ".a<.a@0 color<color@3 top<top@17");
        assert_eq!(run(".a{margin-top:1px;margin-right:1px;margin-bottom:1px;margin-left:1px}"), ".a<.a@0 margin<margin-top@3");
        // One rule of two, by selector and by body.
        assert_eq!(run(".a{top:0}.a{left:1px}"), ".a<.a@0 top<top@3 left<left@12");
        assert_eq!(run(".a{top:0}.b{top:0}"), ".a<.a@0 .b<.b@9 top<top@3");
        // The same selector twice, with something between.
        assert_eq!(run(".a{top:0}.b{left:0}.a{top:1px}"), ".a<.a@0 top<top@3 .b<.b@9 left<left@12 .a<.a@19 top<top@22");
        // Selectors that are spelled in another way.
        for (long, short) in [(".a::before", ".a:before"), ("*.b", ".b"), ("li:nth-child(1)", "li:first-child"), ("[a=\"b\"]", "[a=b]")] {
            let old = format!(".z{{left:0}}{long}{{top:0}}");
            let new = crate::css::minify_text(&old);
            assert_eq!(new, format!(".z{{left:0}}{short}{{top:0}}"));
            assert!(find(&old, &[(0, 0), (3, 3), (10, 10), (11 + long.len(), 50)], &new).contains(&(10, 10)), "{long}");
        }
        // A block that two were joined into.
        assert_eq!(run("@media print{.a{top:0}}@media print{.b{top:1px}}"), "@media print<@media print@0 .a<.a@13 top<top@16 .b<.b@36 top<top@39");
        assert_eq!(run("@import \"x.css\";@font-face{font-family:x}"), "@import \"x.css\"<@import \"x.css\"@0 @font-face<@font-face@16 font-family<font-family@27");
    }
}
