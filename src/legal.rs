//! Legal comments: the ones that say who wrote a piece of code and under what terms it may be used (`/*! ... */`, `//! ...`, and any comment
//! with `@license` or `@preserve` in it). They are left out unless `--legal-comments` asks for them; then they are collected from the modules
//! of a file and written where it says.
//!
//! The lexer notes where they are as it reads a module (it passes every comment anyway), so finding them costs nothing extra and a marker in a
//! string is not taken for a comment.

/// A choice of `--legal-comments`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LegalComments {
    /// At the end of each file that holds the code they belong to.
    Eof,
    /// Left out. The default: many licenses ask for their notice to go with copies of the code, so a build that is given to others has to
    /// choose one of the other three, or carry the notices some other way.
    #[default]
    None,
    /// In a file of their own (`NAME.LEGAL.txt`), named in a comment at the end of the file.
    Linked,
    /// In a file of their own, which the file does not name.
    External,
}

/// Where every comment of a source is.
pub(crate) fn every(source: &str) -> Vec<(u32, u32)> {
    use crate::parser::{ParseOptions, parse};
    let plain = [ParseOptions::new(true), ParseOptions::new(false)];
    let typed = plain.map(|o| ParseOptions { ts: true, ..o });
    let jsx = plain.map(|o| ParseOptions { jsx: true, ..o });
    let all = plain.into_iter().chain(jsx).chain(typed).chain(typed.map(|o| ParseOptions { jsx: true, ..o }));
    let Some(parsed) = all.into_iter().find_map(|o| parse(source, ParseOptions { record_tokens: true, comments: true, ..o }).ok()) else { return Vec::new() };
    // What stands between two tokens is white space and comments.
    let (mut found, mut from) = (Vec::new(), if source.starts_with("#!") { source.find('\n').unwrap_or(source.len()) } else { 0 });
    let ends = parsed.tokens.iter().filter(|t| t.end > t.start).map(|t| (t.start as usize, t.end as usize)).chain([(source.len(), source.len())]);
    for (start, end) in ends {
        while let Some(at) = source.get(from..start).and_then(|gap| gap.find('/')) {
            let start = from + at;
            let rest = &source[start..];
            from = start + if rest.starts_with("//") { rest.find(['\n', '\r', '\u{2028}', '\u{2029}']).unwrap_or(rest.len()) } else if rest.starts_with("/*") { rest.find("*/").map_or(rest.len(), |n| n + 2) } else { break };
            found.push((start as u32, from as u32));
        }
        from = from.max(end);
    }
    found
}

#[cfg(test)]
mod tests {
    use crate::parser::{ParseOptions, parse};

    /// The legal comments the parser notes, as written.
    fn legal(source: &str) -> Vec<String> {
        parse(source, ParseOptions::new(true)).unwrap().legal.iter().map(|&(s, e)| source[s as usize..e as usize].trim_end().to_string()).collect()
    }

    #[test]
    fn the_comments_that_say_who_wrote_it() {
        let src = "/*! (c) Someone 2020\n * MIT */\nfunction a() {}\n/** @license ISC\n * terms */\nconst b = 1; // @preserve keep me\n//! one\n//! two\n/* not legal */\n// not legal either\n";
        assert_eq!(legal(src), ["/*! (c) Someone 2020\n * MIT */", "/** @license ISC\n * terms */", "// @preserve keep me", "//! one", "//! two"]);
    }

    #[test]
    fn every_comment() {
        let src = "/* a */ let x = '/* no */' / 2; // b /* still b */\nf(/* c */ /\\/*d/, `// ${/* e */ 1} //`);\n// f";
        let texts: Vec<&str> = super::every(src).iter().map(|&(s, e)| &src[s as usize..e as usize]).collect();
        assert_eq!(texts, ["/* a */", "// b /* still b */", "/* c */", "/* e */", "// f"]);
    }

    #[test]
    fn a_file_without_any_has_none_and_one_met_twice_is_noted_once() {
        assert!(legal("const a = 1; /* plain */ // plain\n").is_empty());
        // A regular expression, an arrow function and a type cast make the parser go back over what it has read.
        assert_eq!(legal("const r = /*! x */ (a) => /b/g.test(a);\nconst t = /*! y */ x < 1 > (z);\n").len(), 2);
        // A marker in a string is not a comment.
        assert!(legal("const s = '/*! no */'; const t = `//! no`;").is_empty());
    }
}
