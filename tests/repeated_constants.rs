//! A small number that a name holds and nothing assigns is written where the name is read, however often.

use rathkit_pack::minify::{Options, minify, verify};

fn small(source: &str) -> String {
    let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
    verify(source, &options).unwrap_or_else(|e| panic!("{source}: {e}"));
    minify(source, &options).unwrap().trim_end().to_string()
}

#[test]
fn a_small_number_read_several_times_is_written_at_each_read() {
    assert_eq!(small("export function f(e) { var t = 65; var r = 97; return t <= e && e <= 90 ? e - t : r <= e ? e - r + 26 : -1 }"), "export function f(e){return 65<=e&&e<=90?e-65:97<=e?e-97+26:-1}");
}

#[test]
fn a_number_stays_in_a_name_when_that_is_shorter_or_the_name_may_change() {
    // Six digits read twice, assigned, read before it is set, or as the object of a member.
    for source in [
        "export function f(e) { const k = 123456; return [e + k, e * k] }",
        "export function f(e) { let k = 7; k++; return [e + k, e * k] }",
        "export function f(e) { var r = [k, e + k]; var k = 7; return r }",
        "export function f(e) { const k = 7; return [k.toFixed(), (e + k).x, k.y] }",
    ] {
        assert!(small(source).contains("let ") || small(source).contains("var "), "{source}");
    }
}
