//! Sources (roadmap unit L1b, `DECISIONS.md` §1, `6-selections.md`).
//!
//! A source is a set fixed before any candidate is looked at: a label use
//! (`#x`, `use("x")`), `search(…)`, `loc(…)`, `layer { }`, and `all`.  A
//! written source is followed by `where` and its one filter; two sources
//! side by side are refused and `union` joins them; logical words never take
//! a source; parentheses stand where `union` meets `where`.  A top-level
//! statement written with `quiet` is computed and not drawn.

use crate::parser::parse;
use crate::test_util::{run_query, run_query_err, TEST_INPUT_B, TEST_INPUT_SEARCH};
use std::collections::BTreeSet;

fn refusal(query: &str) -> String {
    match parse(query) {
        Ok(_) => panic!("`{query}` must be refused"),
        Err(e) => format!("{e}"),
    }
}

fn accepted(query: &str) {
    if let Err(e) = parse(query) {
        panic!("`{query}` must be accepted: {e}");
    }
}

fn refused_saying(query: &str, said: &str) {
    let err = refusal(query);
    assert!(err.contains(said), "`{query}`: expected {said:?} in: {err}");
}

/// The symbols the statement written as `statement` selected, by name.
fn selected_by(input: &str, query: &str, statement: &str) -> BTreeSet<String> {
    let res = run_query(input, query);
    res.nodes
        .0
        .iter()
        .filter(|node| {
            node.query_statements
                .iter()
                .any(|s| s.text.trim() == statement)
        })
        .map(|node| node.symbol.name.clone())
        .collect()
}

/// The symbols of the answer, by name.
fn answer(input: &str, query: &str) -> BTreeSet<String> {
    run_query(input, query)
        .nodes
        .0
        .iter()
        .map(|node| node.symbol.name.clone())
        .collect()
}

fn names(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}

/// `verb/labels.rs`: a label use never read its statement's tests, so a
/// test beside a label was silently ignored (`6-selections.md` §2:
/// `@x "vfs_read" or "READ_ONCE"; #x func` returned the macro too).  The
/// tests after `where` filter the label's rows, a name among them as much as
/// a type.
#[test]
fn the_tests_after_where_filter_a_label() {
    let q = r#"@x "e" or "M"; #x where func"#;
    assert_eq!(selected_by(TEST_INPUT_B, q, "#x where func"), names(&["e"]));
    let q = r#"@x "e" or "M"; #x where not func"#;
    assert_eq!(
        selected_by(TEST_INPUT_B, q, "#x where not func"),
        names(&["M"])
    );
    // A name after `where` filters; it adds nothing of its own.
    let q = r#"@x "e" or "M"; #x where "e""#;
    assert_eq!(
        selected_by(TEST_INPUT_B, q, r#"#x where "e""#),
        names(&["e"])
    );
    let q = r#"@x "e" or "M"; #x where "a""#;
    assert_eq!(selected_by(TEST_INPUT_B, q, r#"#x where "a""#), names(&[]));
    // The same through `use(…)`.
    let q = r#"@x "e" or "M"; use("x") where macro"#;
    assert_eq!(
        selected_by(TEST_INPUT_B, q, r#"use("x") where macro"#),
        names(&["M"])
    );
}

#[test]
fn a_test_beside_a_source_is_refused_with_where() {
    refused_saying(
        r#"@x "e"; #x func"#,
        "a test beside a source takes `where`: write `#x where func`",
    );
    refused_saying(
        r#"@x "e"; func #x"#,
        "a test beside a source takes `where`: write `#x where func`",
    );
    refused_saying(
        r#"@x "e"; #x "e" func"#,
        r#"a test beside a source takes `where`: write `#x where "e" func`"#,
    );
    refused_saying(
        r#"search("foo") project("test_project")"#,
        r#"write `search("foo") where project("test_project")`"#,
    );
    refused_saying(
        r#""main" { @x "e"; #x func }"#,
        "a test beside a source takes `where`: write `#x where func`",
    );
    // Statement words stand beside a source: they are no tests.
    accepted(r#"@x "e"; @y #x where func { }"#);
    accepted(r#"@x "e"; "main" { forced #x }"#);
    accepted(r#"@x "e"; #x where func { calls }"#);
}

/// `search` makes symbols of its own (one per project, an instance per
/// match), so a type test on one never matches: the refusal gives the form
/// that finds what holds a match.
#[test]
fn a_match_is_never_a_function() {
    let said = r#"a match of `search("abc")` is never `func`: for the `func` holding one, write `func { has search("abc") }`"#;
    refused_saying(r#"search("abc") func"#, said);
    refused_saying(r#"search("abc") where func"#, said);
    // A test that can hold of a match is a filter.
    accepted(r#"search("abc") where project("test_project")"#);
    accepted(r#"search("abc") where not func"#);
}

#[test]
fn two_sources_side_by_side_are_refused_offering_union() {
    refused_saying(
        r#"@x "e"; @y "a"; #x #y"#,
        "two sources side by side, `#x` and `#y`: join them with `union`: `#x union #y`",
    );
    refused_saying(
        r#"search("aaa") search("bbb")"#,
        r#"join them with `union`: `search("aaa") union search("bbb")`"#,
    );
    refused_saying(
        r#"@x "e"; #x use("x")"#,
        r#"join them with `union`: `#x union use("x")`"#,
    );
}

/// `union` is what two sources side by side meant: the rows of either.
#[test]
fn union_selects_the_rows_of_either_source() {
    let q = r#"@x "e"; @y "a"; #x union #y"#;
    assert_eq!(
        selected_by(TEST_INPUT_B, q, "#x union #y"),
        names(&["a", "e"])
    );
    let q = r#"@x "e"; @y "a"; #x union #y union #x"#;
    assert_eq!(
        selected_by(TEST_INPUT_B, q, "#x union #y union #x"),
        names(&["a", "e"])
    );
    // Across lines, from a trailing `union`, as `or` does.
    accepted("@x \"e\"; @y \"a\"; #x union\n#y");
}

#[test]
fn a_union_of_searches_is_both_searches() {
    let both = run_query(TEST_INPUT_SEARCH, r#"search("foo") union search("bar")"#);
    let foo = run_query(TEST_INPUT_SEARCH, r#"search("foo")"#);
    let bar = run_query(TEST_INPUT_SEARCH, r#"search("bar")"#);
    assert!(!foo.nodes.0.is_empty() && !bar.nodes.0.is_empty());
    let count = |res: &crate::statement::ExecutionResult| -> usize { res.nodes.0.len() };
    assert!(count(&both) >= count(&foo).max(count(&bar)));
}

#[test]
fn logical_words_refuse_a_source() {
    refused_saying(
        r#"search("aaa") or search("bbb")"#,
        r#"`or` joins tests, and `search("aaa")`, `search("bbb")` are sources: write `search("aaa") union search("bbb")`"#,
    );
    refused_saying(
        r#"@x "e"; #x or "c""#,
        r#"`or` joins tests, and `#x` is a source: label the test (`@c "c"`) and write `#x union #c`"#,
    );
    refused_saying(
        r#"@x "e"; #x and func"#,
        "`and` joins tests, and `#x` is a source: write `#x where func`",
    );
    refused_saying(
        r#"@x "e"; not #x"#,
        "`not` takes a test, and `#x` is a source",
    );
    refused_saying(
        r#"@x "e"; func and not #x"#,
        "`not` takes a test, and `#x` is a source",
    );
    // A set word takes sources only.
    refused_saying(
        r#"@x "e"; #x union "c""#,
        r#"`union` joins sources, and `"c"` is a test: label the test (`@c "c"`) and write `#x union #c`"#,
    );
    refused_saying(
        r#"@x "e"; #x union func"#,
        "`union` joins sources, and `func` is a test: write `#x where func`",
    );
    refused_saying(
        r#""a" union "b""#,
        r#"`union` joins sources, and `"a"`, `"b"` are tests: join tests with `or`: `"a" or "b"`"#,
    );
    refused_saying(r#"@x "e"; @y "a"; #x union #y or "c""#, "`or` joins tests");
}

/// `DECISIONS.md` §1, decision 2c: parentheses where a set word and `where`
/// meet.
#[test]
fn parentheses_stand_where_union_meets_where() {
    refused_saying(
        r#"@x "e"; @y "M"; #x union #y where func"#,
        "`union` and `where` meet: write `(#x union #y) where func`",
    );
    let q = r#"@x "e"; @y "M"; (#x union #y) where func"#;
    assert_eq!(
        selected_by(TEST_INPUT_B, q, "(#x union #y) where func"),
        names(&["e"])
    );
    // A filtered source in parentheses is that source.
    let q = r#"@x "e" or "M"; (#x where macro)"#;
    assert_eq!(
        selected_by(TEST_INPUT_B, q, "(#x where macro)"),
        names(&["M"])
    );
    refused_saying(
        r#"@x "e"; (#x where func) where "e""#,
        "one `where` per statement",
    );
    // Inside parentheses as well.
    refused_saying(
        r#"@x "e"; @y "M"; (#x union #y where func)"#,
        "`union` and `where` meet: write `(#x union #y) where func`",
    );
}

#[test]
fn where_takes_one_filter_after_one_source() {
    refused_saying(
        r#"@x "e"; #x where func where "e""#,
        r#"one `where` per statement: write `#x where func "e"`"#,
    );
    refused_saying(
        r#"@x "e"; "e" #x where func"#,
        r#"one `where` per statement: write `#x where "e" func`"#,
    );
    refused_saying(
        r#"@x "e"; #x where func calls "e""#,
        r#"one `where` per statement: write `#x where func "e"`"#,
    );
    refused_saying(r#"where func"#, "`where` follows a source");
    refused_saying(r#""main" { where func }"#, "`where` follows a source");
    refused_saying(
        r#"@x "e"; #x where"#,
        "`where` takes the tests that filter `#x`",
    );
    refused_saying(
        r#"@x "e"; "p" { #x where calls }"#,
        "`where` takes the tests that filter `#x`",
    );
    refused_saying(
        r#"@x "e"; @y "a"; #x where #y"#,
        "`#y` is a source, and `where` takes tests",
    );
    // One expression per kind holds after `where` as everywhere.
    refused_saying(
        r#"@x "e"; #x where func macro"#,
        "two type expressions side by side",
    );
}

/// `all` is the default source written out; it replaced the top-level
/// `select`, and `some` the one in braces.
#[test]
fn all_replaces_the_top_level_select() {
    let all = answer(TEST_INPUT_B, "all where func");
    assert!(all.contains("e") && all.contains("main"), "{all:?}");
    assert!(!all.contains("M"), "{all:?}");
    assert_eq!(answer(TEST_INPUT_B, r#"all where macro"#), names(&["M"]));
    // `select` at top level is gone, with no message of its own.
    let err = refusal("func select");
    assert!(
        err.contains("`select` is not a word of the language"),
        "{err}"
    );
    let err = refusal("select");
    assert!(
        err.contains("`select` is not a word of the language"),
        "{err}"
    );
    // In braces too (unit L4): there it was `some`.
    let err = refusal(r#""e" { select }"#);
    assert!(
        err.contains("`select` is not a word of the language"),
        "{err}"
    );
    accepted(r#""e" { some }"#);
    accepted(r#"all { some ; "g" }"#);
    // In braces `all` is what the parent relates to, written only left of
    // `minus` (unit ST1a).
    refused_saying(
        r#""e" { all where func }"#,
        "`all` in braces is what the parent relates to, and is written only left of `minus`",
    );
    // A statement that selects nothing offers `all where`.
    let err = format!(
        "{}",
        run_query_err(TEST_INPUT_B, "func")
            .err()
            .expect("`func` alone is refused")
    );
    assert!(err.contains("`all where func`"), "{err}");
    assert!(!err.contains("select`"), "{err}");
}

/// Decision 23: `quiet` in front of a top-level statement computes it and
/// its labels, and draws nothing of it.
#[test]
fn a_quiet_statement_is_computed_and_not_drawn() {
    assert_eq!(
        answer(TEST_INPUT_B, r#"quiet @x "e" or "M"; #x where func"#),
        names(&["e"])
    );
    assert_eq!(
        answer(TEST_INPUT_B, r#"quiet @x "e" or "M" { }; #x where macro"#),
        names(&["M"])
    );
    assert_eq!(answer(TEST_INPUT_B, r#"quiet "e" { }"#), names(&[]));
    // What a drawn statement selects is drawn, whoever else selected it.
    assert_eq!(
        answer(TEST_INPUT_B, r#"quiet @x "e"; #x; "e""#),
        names(&["e"])
    );
    refused_saying(
        r#""e" { quiet "a" }"#,
        "`quiet` marks a top-level statement",
    );
    refused_saying(
        r#""e" quiet"#,
        "`quiet` is written in front of its statement",
    );
    refused_saying(r#"quiet quiet "e""#, "`quiet` is written twice");
    refused_saying(r#"quiet("x") "e""#, "`quiet` takes no arguments");
}

/// `symbol` (`DECISIONS.md` §4h) is a word of its statement, written among
/// its words: once, without arguments, not in a filter expression and not
/// on a `context` line.
#[test]
fn the_word_symbol_is_a_word_of_its_statement() {
    for query in [
        r#""e" symbol { "M" }"#,
        r#""e" { symbol "M" { } }"#,
        r#""e" { "M" symbol { } }"#,
        r#"symbol "e""#,
    ] {
        assert!(crate::parser::parse(query).is_ok(), "{query}");
    }
    refused_saying(r#""e" symbol symbol"#, "`symbol` is written twice");
    refused_saying(r#""e" symbol("x")"#, "`symbol` takes no arguments");
    refused_saying(
        r#""e" { context symbol ; "M" }"#,
        "a `context` line is not a statement",
    );
    refused_saying(
        r#""e" or symbol"#,
        "`symbol` is a word of its statement and cannot appear in an expression",
    );
}
