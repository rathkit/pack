//! Finished code written so that it can stand where it is put: without characters outside ASCII (`--charset=ascii`), for a file that is served with no
//! word about its encoding, and without `</script` (`--inline-script`), for code that is written into a page, where that ends the script.
//!
//! Only names, strings, templates and regular expressions can hold either. What a program sees of them stays the same, so the text of a template
//! with a tag, which the tag can read as it is written, is left alone.

use crate::ast::NodeKind;
use crate::lexer::Kind;
use crate::minify::{Anchor, Anchors};
use crate::parser::{ParseOptions, parse};

/// What is not to be in the output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Escape {
    pub non_ascii: bool,
    pub end_of_script: bool,
}

const END: &[u8] = b"</script";

fn ends_script(text: &[u8]) -> bool {
    text.len() >= END.len() && text[..END.len()].eq_ignore_ascii_case(END)
}

impl Escape {
    /// Whether `code` has anything to change, which most code has not.
    fn finds(self, code: &str) -> bool {
        self.non_ascii && !code.is_ascii() || self.end_of_script && code.as_bytes().windows(END.len()).any(ends_script)
    }

    /// Changes `code`, and moves the places in `anchors` with it.
    pub fn apply(self, code: String, anchors: Option<&mut Anchors>) -> String {
        if !self.finds(&code) {
            return code;
        }
        let options = |module| ParseOptions::new(module).with_recorded_tokens();
        // (JSX that was asked to stay has no tokens of this kind.)
        let Ok(parsed) = parse(&code, options(true)).or_else(|_| parse(&code, options(true).as_sloppy(true))).or_else(|_| parse(&code, options(false))) else { return code };
        let tagged: Vec<(u32, u32)> = parsed
            .ast
            .all()
            .iter()
            .filter_map(|node| match node.kind {
                NodeKind::TaggedTemplate { quasi, .. } => Some((parsed.ast[quasi].span.start, parsed.ast[quasi].span.end)),
                _ => None,
            })
            .collect();
        let mut out = String::with_capacity(code.len() + code.len() / 16);
        // Where text was put in, and how much longer all before it has become with it.
        let mut moved: Vec<(u32, u32)> = Vec::new();
        let mut done = 0;
        let mut units = [0u16; 2];
        for token in &parsed.tokens {
            let name = matches!(token.kind, Kind::Ident | Kind::PrivateName);
            let template = matches!(token.kind, Kind::NoSubTemplate | Kind::TemplateHead | Kind::TemplateMiddle | Kind::TemplateTail);
            if !(name || template || matches!(token.kind, Kind::String | Kind::Regex)) || (token.start as usize) < done {
                continue;
            }
            let (start, end) = (token.start as usize, token.end as usize);
            let text = &code[start..end];
            let after_less = token.kind == Kind::Regex && start > 0 && code.as_bytes()[start - 1] == b'<';
            if !(self.finds(text) || after_less) || template && tagged.iter().any(|&(from, to)| from <= token.start && token.end <= to) {
                continue;
            }
            let mut put = |from: usize, to: usize, what: &str| {
                out.push_str(&code[done..from]);
                out.push_str(what);
                done = to;
                moved.push((to as u32, (out.len() as u32).wrapping_sub(to as u32)));
            };
            // `a</script/.test(b)`: less than a regular expression.
            if self.end_of_script && token.kind == Kind::Regex && start > 0 && ends_script(&code.as_bytes()[start - 1..]) {
                put(start, start, " ");
            }
            for (at, c) in text.char_indices() {
                let (here, next) = (start + at, start + at + c.len_utf8());
                if self.non_ascii && !c.is_ascii() {
                    // After a backslash the character stands for itself, as its code does without that backslash. (A line separator there is no part of a string.)
                    let escaped = !name && code[start..here].bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1;
                    let what = match c {
                        '\u{2028}' | '\u{2029}' if escaped && token.kind != Kind::Regex => String::new(),
                        _ if name && c as u32 > 0xffff => format!("\\u{{{:x}}}", c as u32),
                        // (A name has no such form.)
                        _ if !name && c as u32 <= 0xff => format!("\\x{:02x}", c as u32),
                        _ => c.encode_utf16(&mut units).iter().map(|unit| format!("\\u{unit:04x}")).collect(),
                    };
                    put(here - escaped as usize, next, &what);
                } else if self.end_of_script && !name && c == '<' && ends_script(&code.as_bytes()[here..end]) {
                    put(next, next, "\\");
                }
            }
        }
        out.push_str(&code[done..]);
        if let Some(anchors) = anchors {
            let by = |place: u32| match moved.partition_point(|&(at, _)| at <= place) {
                0 => place,
                n => place.wrapping_add(moved[n - 1].1),
            };
            let new: Vec<Anchor> = anchors.iter().map(|a| Anchor { out: by(a.out), out_len: by(a.out + a.out_len) - by(a.out), ..a }).collect();
            *anchors = new.into();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(code: &str) -> String {
        Escape { non_ascii: true, end_of_script: true }.apply(code.to_string(), None)
    }

    #[test]
    fn names_strings_templates_and_expressions() {
        assert_eq!(all("let é='ü😀',b=`ö${é}ä`,c=/[ß]/u;"), r"let \u00e9='\xfc\ud83d\ude00',b=`\xf6${\u00e9}\xe4`,c=/[\xdf]/u;");
        assert_eq!(all("let 𠮷=1;"), r"let \u{20bb7}=1;");
        assert_eq!(all("a='\\é\\\\é'"), r"a='\xe9\\\xe9'");
        assert_eq!(all("a=/\\é/"), r"a=/\xe9/");
        // What a tag can read as it is written.
        assert_eq!(all("a=String.raw`é`+`é`"), "a=String.raw`é`+`\\xe9`");
    }

    #[test]
    fn the_end_of_a_script() {
        assert_eq!(all("a=\"</script>\"+`</SCRIPT>`;b=a</script/.exec(c)"), "a=\"<\\/script>\"+`<\\/SCRIPT>`;b=a< /script/.exec(c)");
    }

    #[test]
    fn places_move_with_the_text() {
        let code = "let é='ü';f(é)";
        let at = |text: &str, from: usize| code[from..].find(text).unwrap() as u32 + from as u32;
        let spots = [(at("é", 0), 2), (at("'ü'", 0), 4), (at("f", 0), 1), (at("é", 8), 2)];
        let mut anchors: Anchors = spots.iter().map(|&(out, out_len)| Anchor { out, out_len, inp: out, in_len: out_len }).collect::<Vec<_>>().into();
        let new = Escape { non_ascii: true, end_of_script: false }.apply(code.to_string(), Some(&mut anchors));
        let texts: Vec<&str> = anchors.iter().map(|a| &new[a.out as usize..(a.out + a.out_len) as usize]).collect();
        assert_eq!(texts, [r"\u00e9", r"'\xfc'", "f", r"\u00e9"]);
    }
}
