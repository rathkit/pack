//! The top level of a module leaves the shortest names to the locals of the functions in it.

use rathkit_pack::minify::{Options, minify, verify};

fn small(source: &str) -> String {
    let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
    verify(source, &options).unwrap_or_else(|e| panic!("{source}: {e}"));
    minify(source, &options).unwrap().trim_end().to_string()
}

#[test]
fn a_top_level_name_does_not_take_one_of_the_first_names() {
    let out = small("export {}; function work(a, b) { return a + b } console.log(work(1, 2), work(3, 4));");
    // The function is read from outside, the parameters are not: the parameters have the first names.
    assert_eq!(out, "export{};function r(e,t){return e+t}console.log(r(1,2),r(3,4))");
}

#[test]
fn a_function_that_reads_a_top_level_name_can_still_use_the_first_names_itself() {
    let out = small("export {}; const limit = 5; function check(a, b) { return a + b > limit } console.log(check(1, 2), check(3, limit));");
    for first in ["e", "t", "n"] {
        assert!(!out.contains(&format!("var {first}=")) && !out.contains(&format!("let {first}=")), "{out}");
    }
    assert!(out.contains("(e,t)"), "{out}");
}
