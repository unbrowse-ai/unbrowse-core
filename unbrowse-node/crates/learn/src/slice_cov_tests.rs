//! The slice's source scanner (UNB-208): where a statement, a function or a brace pair ends in script text, whatever
//! strings and comments sit in it.
use super::*;

/// A statement runs to its `;` at the same depth, or to the brace that closes it: a `}` or `;` inside a string, a
/// line comment or a block comment is not its end.
#[test]
fn a_statement_ends_where_the_code_ends_it_not_where_a_string_or_a_comment_says() {
    let src = "function f(){ return '};' }";
    assert_eq!(statement_span(src, 0), Some((0, src.len())), "a quoted brace and semicolon");
    let src = "x = { a: 1 /* } */, b: 2 // }\n };";
    assert_eq!(statement_span(src, 0), Some((0, src.len())), "braces in comments");
    let src = "x = \"a\\\"};\" + 1;";
    assert_eq!(statement_span(src, 0), Some((0, src.len())), "an escaped quote does not end the string");
    let src = "x = `a};${b}` + 1; y = 2;";
    assert_eq!(&src[..statement_span(src, 0).unwrap().1], "x = `a};${b}` + 1;", "a template string");
    let src = "a: 1 }, b: 2";
    assert_eq!(statement_span(src, 0), Some((0, 6)), "a value ends at the brace of the object it is in");
    assert_eq!(statement_span("var a = 1", 0), None, "nothing closes it");
    let src = "// } ;";
    assert_eq!(statement_span(src, 0), None, "a comment to the end of the text closes nothing");
    assert_eq!(statement_span("/* ; } */", 0), None, "a block comment never closed by the text's end closes nothing");
}

/// The function around a spot is the nearest `function` whose braces enclose it: not a word that ends in the name, not
/// one that has closed, not one that opens after the spot.
#[test]
fn the_function_around_a_spot_is_the_nearest_whose_braces_hold_it() {
    let src = "var a = function outer(){ var b = function(){ X; }; Y; }";
    let x = src.find("X;").unwrap();
    let y = src.find("Y;").unwrap();
    let inner = enclosing_function(src, x).unwrap();
    assert_eq!(&src[inner.0..inner.1], "function(){ X; }");
    let outer = enclosing_function(src, y).unwrap();
    assert_eq!(&src[outer.0..outer.1], "function outer(){ var b = function(){ X; }; Y; }");
    assert_eq!(enclosing_function("var myfunction(){ Z }", 18), None, "a word that ends in `function` is not the keyword");
    let src = "function f(){ } trailing";
    assert_eq!(enclosing_function(src, src.find("trailing").unwrap()), None, "a function that closed before the spot");
    let src = "var here = 1; function later(){ }";
    assert_eq!(enclosing_function(src, 5), None, "a function that opens after the spot");
    let src = "function broken( { X";
    assert_eq!(enclosing_function(src, src.find('X').unwrap()), None, "braces that never close hold nothing");
}

/// The brace pair around a spot is the nearest whose match closes after it, with quoted and commented braces ignored.
#[test]
fn the_braces_around_a_spot_are_the_nearest_pair_that_closes_after_it() {
    let src = "a { b { X } c }";
    let x = src.find('X').unwrap();
    assert_eq!(enclosing_brace(src, x), Some((6, 11)));
    assert_eq!(enclosing_brace(src, src.find('c').unwrap()), Some((2, src.len())), "the outer pair when the inner one closed");
    let src = "{ s = '}' + \"}\" + `}`; /* } */ // }\n X }";
    assert_eq!(enclosing_brace(src, src.find('X').unwrap()), Some((0, src.len())), "braces in strings and comments are not braces");
    assert_eq!(enclosing_brace("no braces at all", 5), None);
    assert_eq!(matching_brace("{ never closed", 0), None);
    assert_eq!(matching_brace("{ 'a\\'}' }", 0), Some(9), "an escaped quote keeps the string open");
}

/// A fragment of a bundle is carried only if it reads as a statement: not an object property, not a bare expression.
#[test]
fn a_fragment_is_a_statement_when_it_opens_like_one_or_assigns() {
    for yes in ["function f(){}", "async function f(){}", "var a = 1", "  let a = 1", "const a = 1", "class A {}", "!function(){}()", "(function(){})()", "if (a) b()", "return a", "window.x = 1", "a.b.c = 5", "$x_ = 1"] {
        assert!(plausible(yes), "{yes}");
    }
    for no in ["cSign:l", "a", "k: v = 1", "= 1", "a b = 1", "x[0] = 1"] {
        assert!(!plausible(no), "{no}");
    }
}

/// Where no function holds a spot, the unit around it is its statement between `;` and line ends, and a spot past the
/// end of the text is the end.
#[test]
fn a_spot_in_no_function_is_carried_as_its_statement_or_its_line() {
    let src = "var a = 1;\nvar sig = sign(x);\nvar b = 2;";
    let at = src.find("sign").unwrap();
    let (from, to, text) = around(src, at, false).unwrap();
    assert_eq!(text, src[from..to]);
    assert_eq!(text, "var sig = sign(x);", "the statement from the line start through its `;`");
    let (_, to, text) = around("abc", 99, false).unwrap();
    assert_eq!((to, text.as_str()), (3, "abc"), "past the end is the end");
    // A definition is carried whole, to its closing brace, where the name is bound by a declaration.
    let src = "var pad = 1; function enc(a){ return a + '}'; } var z = 2;";
    let at = src.find("function enc").unwrap();
    let (from, to, text) = around(src, at, true).unwrap();
    assert_eq!(&src[from..to], text);
    assert!(text.starts_with("function enc(a){") && text.contains("'}'"), "{text}");
}
