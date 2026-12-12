//! AN OPTIONAL STATEMENT THAT FINDS NOTHING SAYS SO (unit N5; the owner,
//! 2026-12-13, "generic note, everywhere").
//!
//! "`X` found nothing that relates to `P`", at `X`, `P` the statement it was
//! read from: its parent below it, its child above its core.  The same
//! sentence under every parent; a `Note` about a complete answer, said only
//! where it is true and decided from what the statement's own read
//! returned (`statement::optional`).
//!
//! Said: under a name, a container, a `search`; a bare `{ }` under a leaf;
//! above the core; once for three nested empty levels (only the first has a
//! neighbour with rows); once per empty sibling.  Not said: a cut read (it
//! says "none found … there may be some"), a statement hiding emptied (the
//! hiding notice says why), one whose matches are all folded (it says what
//! it left out), one a relationship word emptied (that notice says why), a
//! statement that is not empty, a required statement (it keeps its own
//! sentence).

use crate::diagnostic::{Diagnostic, DiagnosticKind};
use crate::test_util::{
    run_query_with_context, TEST_INPUT_A, TEST_INPUT_ESCALATION, TEST_INPUT_MODULES,
    TEST_INPUT_RELATION_ROWS, TEST_INPUT_SEARCH, TEST_INPUT_TYPE_FILTER,
};

const SENTENCE: &str = "found nothing that relates to";

/// The warnings of `query` on `fixture` at read cap `cap` (`None`: the
/// default).
fn warnings(fixture: &str, query: &str, cap: Option<usize>) -> Vec<Diagnostic> {
    run_query_with_context(fixture, query, cap).0.warnings
}

/// The "found nothing that relates" notes of `query`, by message, each
/// checked to be a plain note about a complete answer: a `Note`, no cut.
fn found_nothing(fixture: &str, query: &str, cap: Option<usize>) -> Vec<String> {
    warnings(fixture, query, cap)
        .into_iter()
        .filter(|w| w.message.contains(SENTENCE))
        .inspect(|w| {
            assert_eq!(w.kind, DiagnosticKind::Note, "`{query}`: {w:?}");
            assert_eq!(w.cut, None, "`{query}`: {w:?}");
        })
        .map(|w| w.message)
        .collect()
}

fn says(fixture: &str, query: &str, expected: &[&str]) {
    assert_eq!(
        found_nothing(fixture, query, None),
        expected.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        "`{query}`"
    );
}

fn silent(fixture: &str, query: &str, cap: Option<usize>) {
    assert_eq!(
        found_nothing(fixture, query, cap),
        Vec::<String>::new(),
        "`{query}` at {cap:?}"
    );
}

// Fixture A: `a -> b`, `d -> e, f`, `f -> g`, `main -> a, b`, every
// function in `/main.c`, which is in `/`; no data, no macro.

/// An empty optional child under a name, with its own words: `g` calls
/// nothing.  Said at the child, of the child.
#[test]
fn an_empty_optional_child_under_a_name_says_so() {
    says(
        TEST_INPUT_A,
        r#""g" { func }"#,
        &["`func` found nothing that relates to `\"g\"`"],
    );
    let at: Vec<String> = warnings(TEST_INPUT_A, r#""g" { func }"#, None)
        .into_iter()
        .filter(|w| w.message.contains(SENTENCE))
        .map(|w| w.span.as_str().trim().to_string())
        .collect();
    assert_eq!(at, vec!["func".to_string()]);
    // A relationship word alone, and an `or` that names no start, alike.
    says(
        TEST_INPUT_A,
        r#""a" { has }"#,
        &["`has` found nothing that relates to `\"a\"`"],
    );
    says(
        TEST_INPUT_A,
        r#""a" { "x" or macro }"#,
        &["`\"x\" or macro` found nothing that relates to `\"a\"`"],
    );
}

/// Under a container: the file and the directory hold functions only.
#[test]
fn an_empty_optional_child_under_a_container_says_so() {
    says(
        TEST_INPUT_A,
        r#"file("/main.c") { data }"#,
        &["`data` found nothing that relates to `file(\"/main.c\")`"],
    );
    says(
        TEST_INPUT_A,
        r#"dir("/") { data }"#,
        &["`data` found nothing that relates to `dir(\"/\")`"],
    );
}

/// Under a `search` (the owner's example, on the fixture): the match is
/// in no function's text that it relates to.
#[test]
fn an_empty_optional_child_under_a_search_says_so() {
    says(
        TEST_INPUT_SEARCH,
        r#"search("hello") where project("search_proj_1") { func }"#,
        &["`func` found nothing that relates to \
           `search(\"hello\") where project(\"search_proj_1\")`"],
    );
}

/// A bare `{ }` under a leaf function says it as its own words would.
#[test]
fn a_bare_scope_under_a_leaf_says_so() {
    says(
        TEST_INPUT_A,
        r#""g" { }"#,
        &["`{ }` found nothing that relates to `\"g\" { }`"],
    );
}

/// Above its core: nothing is a function that refers to `main`.
#[test]
fn an_optional_statement_above_its_core_says_so() {
    says(
        TEST_INPUT_A,
        r#"func { "main" }"#,
        &["`func` found nothing that relates to `\"main\"`"],
    );
}

/// Nested empty levels: only the first has a neighbour with rows; the
/// deeper ones have nothing to relate to and say nothing.
#[test]
fn nested_empty_levels_say_it_once() {
    says(
        TEST_INPUT_A,
        r#""g" { { { { } } } }"#,
        &["`{ { { } } }` found nothing that relates to `\"g\"`"],
    );
    // And the first empty level is said where it is, below levels that
    // found rows: `main` → `a`, `b` → `b` → nothing.
    says(
        TEST_INPUT_A,
        r#""main" { { { { } } } }"#,
        &["`{ }` found nothing that relates to `{ { } }`"],
    );
}

/// Two empty optional siblings: one note each.
#[test]
fn two_empty_siblings_say_it_twice() {
    says(
        TEST_INPUT_A,
        r#""g" { data ; macro }"#,
        &[
            "`data` found nothing that relates to `\"g\"`",
            "`macro` found nothing that relates to `\"g\"`",
        ],
    );
}

/// One note per statement: a statement reached through a label as well
/// says it once, and each statement of the query its own.
#[test]
fn each_statement_says_it_once() {
    let said: Vec<usize> = warnings(TEST_INPUT_A, r#"@x "g" { }; #x { }"#, None)
        .into_iter()
        .filter(|w| w.message.contains(SENTENCE))
        .map(|w| w.span.start())
        .collect();
    let mut once = said.clone();
    once.dedup();
    assert_eq!(said.len(), 2, "{said:?}");
    assert_eq!(said, once);
}

// ---------------------------------------------------------------------
// Silent.
// ---------------------------------------------------------------------

/// A cut read says "none found … there may be some", not this.
#[test]
fn a_cut_read_does_not_say_it() {
    let query = r#"g"in_*" { data }"#;
    silent(TEST_INPUT_ESCALATION, query, Some(2));
    assert!(warnings(TEST_INPUT_ESCALATION, query, Some(2))
        .iter()
        .any(|w| w.message.starts_with("none found in `data`")));
}

/// A statement hiding emptied: the hiding notice says why.
#[test]
fn a_statement_hiding_emptied_does_not_say_it() {
    let query = r#""test.b" { context hide(package("test")); func }"#;
    silent(TEST_INPUT_MODULES, query, None);
    assert!(warnings(TEST_INPUT_MODULES, query, None)
        .iter()
        .any(|w| w.message.contains("is empty because")));
}

/// One whose matches are all folded: it says what it left out.
#[test]
fn a_statement_whose_matches_are_folded_does_not_say_it() {
    let query = r#"func("func_b") { func }"#;
    silent(TEST_INPUT_TYPE_FILTER, query, None);
    assert!(warnings(TEST_INPUT_TYPE_FILTER, query, None)
        .iter()
        .any(|w| w.kind == DiagnosticKind::LeftOut));
}

/// One a relationship word emptied: the notice of what it passed over says
/// why.
#[test]
fn a_statement_a_word_emptied_does_not_say_it() {
    let query = r#"field("bare_slot") { refs }"#;
    silent(TEST_INPUT_RELATION_ROWS, query, None);
    assert!(warnings(TEST_INPUT_RELATION_ROWS, query, None)
        .iter()
        .any(|w| w.kind == DiagnosticKind::PassedOver));
}

/// A statement that found rows.
#[test]
fn a_statement_that_is_not_empty_does_not_say_it() {
    silent(TEST_INPUT_A, r#""main" { }"#, None);
    silent(TEST_INPUT_A, r#"{ "a" }"#, None);
}

/// A required statement keeps its own sentence, and is not said twice.
#[test]
fn a_required_statement_keeps_its_own_sentence() {
    says(
        TEST_INPUT_A,
        r#""g" { some func }"#,
        &["`some func` found nothing that relates to `\"g\"`, so `\"g\"` is left out"],
    );
    says(TEST_INPUT_A, r#""g" { "b" }"#, &[]);
}
