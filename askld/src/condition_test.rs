//! Conditions and listings, stated (roadmap unit L4, decision 7,
//! `DECISIONS.md` §1 "Children").
//!
//! One test per sentence of the rule, as `crate::statement::condition`
//! states it:
//!
//! 1. A statement that names a start -- a name, a glob, a source -- is a
//!    condition on its parent: the parent is kept only if it relates to a
//!    row of it.
//! 2. A statement written with `some` is a condition, whatever it names;
//!    `some` tests the line its own statement names.
//! 3. A statement that lies between two that start is a condition.
//! 4. Any other statement is a listing: it shows what its parent relates to
//!    and never removes it.  An `or` names a start only when every part does;
//!    `{ not "b" }` keeps its literal meaning.
//! 5. A top-level statement that starts from nothing definite is refused,
//!    offering `some` and `all where`; `some` at top level, with no parent to
//!    be a condition on, is refused.
//! 6. `select` is no word.

use crate::parser::parse;
use crate::test_util::{
    run_query, run_query_err, TEST_INPUT_A, TEST_INPUT_REFERENCE_ROLES, TEST_INPUT_SEARCH,
};
use std::collections::BTreeSet;

/// The symbols of the answer, by name.
fn answer(fixture: &str, query: &str) -> BTreeSet<String> {
    match run_query_err(fixture, query) {
        Ok(res) => res
            .nodes
            .0
            .iter()
            .map(|node| node.symbol.name.clone())
            .collect(),
        Err(e) => panic!("`{query}` must run: {e}"),
    }
}

fn names(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}

/// The refusal of `query` on fixture A: when it is parsed, or when it runs.
fn refusal(query: &str) -> String {
    if let Err(e) = parse(query) {
        return format!("{e}");
    }
    match run_query_err(TEST_INPUT_A, query) {
        Ok(_) => panic!("`{query}` must be refused"),
        Err(e) => format!("{e}"),
    }
}

/// Fixture A: `a -> b`, `d -> e, f`, `f -> g`, `main -> a, b`, every
/// function in `/main.c`, which is in `/`.
const A: &str = TEST_INPUT_A;

/// Sentence 1, a name: `"g"` relates to no `"a"`, so it is not kept.
#[test]
fn a_child_that_names_a_start_is_a_condition() {
    assert_eq!(answer(A, r#""main" { "a" }"#), names(&["main", "a"]));
    assert_eq!(answer(A, r#""g" { "a" }"#), names(&[]));
}

/// Sentence 1, a glob.
#[test]
fn a_child_that_writes_a_glob_is_a_condition() {
    assert_eq!(answer(A, r#""d" { g"f*" }"#), names(&["d", "f"]));
    assert_eq!(answer(A, r#""g" { g"f*" }"#), names(&[]));
}

/// Sentence 1, a source: a label use under a parent narrows it as a name
/// does (roadmap unit L4: "a source used under a parent narrows it as a name
/// does").
#[test]
fn a_child_that_uses_a_label_is_a_condition() {
    assert_eq!(
        answer(A, r#"quiet @k "b"; "main" { #k }"#),
        names(&["main", "b"])
    );
    assert_eq!(answer(A, r#"quiet @k "g"; "main" { #k }"#), names(&[]));
    // The same as the name.
    assert_eq!(answer(A, r#""main" { "g" }"#), names(&[]));
}

/// Sentence 1, a source: a match of `search` under a parent narrows it as a
/// name does.  `fn_many`'s file holds `zqx` and no `foo`.
#[test]
fn a_child_that_searches_is_a_condition() {
    let found = answer(TEST_INPUT_SEARCH, r#"func("fn_many") { search("zqx") }"#);
    assert!(found.contains("fn_many"), "{found:?}");
    assert_eq!(
        answer(
            TEST_INPUT_SEARCH,
            r#"func("fn_many") { search("nosuchtext") }"#
        ),
        names(&[])
    );
}

/// Sentence 2: `some` makes an unnamed child a condition, and its rows are
/// drawn as a named child's are.
#[test]
fn some_makes_an_unnamed_child_a_condition() {
    assert_eq!(answer(A, r#""d" { some func }"#), names(&["d", "e", "f"]));
    assert_eq!(answer(A, r#""g" { some func }"#), names(&[]));
    // The listing keeps g.
    assert_eq!(answer(A, r#""g" { func }"#), names(&["g"]));
    // `some` with nothing else: the parent relates to something.
    assert_eq!(answer(A, r#""g" { some }"#), names(&[]));
    assert_eq!(answer(A, r#""f" { some }"#), names(&["f", "g"]));
}

/// Sentence 2: `some` in front of a statement that names a start already
/// says what the statement says (`1-semantics.md` law 9: "the parent relates
/// to at least one symbol of S, whatever S names").
#[test]
fn some_in_front_of_a_name_changes_nothing() {
    assert_eq!(
        answer(A, r#""main" { some "a" }"#),
        answer(A, r#""main" { "a" }"#)
    );
    assert_eq!(answer(A, r#""g" { some "a" }"#), names(&[]));
}

/// Sentence 2: `some` tests the line its own statement names.  In the roles
/// fixture `caller` calls `hook` (data) and refers to `plain` (a function)
/// with no role stated, and contains nothing.
#[test]
fn some_tests_the_line_its_own_statement_names() {
    let r = TEST_INPUT_REFERENCE_ROLES;
    assert_eq!(
        answer(r, r#""caller" { some func }"#),
        names(&["caller", "plain"])
    );
    assert_eq!(
        answer(r, r#""caller" { some calls data }"#),
        names(&["caller", "hook"])
    );
    // No function is a known call of `caller`.
    assert_eq!(answer(r, r#""caller" { some calls func }"#), names(&[]));
    // `caller` contains nothing.
    assert_eq!(answer(r, r#""caller" { some has func }"#), names(&[]));
}

/// Sentence 3: between two statements that start.  `func` lies between
/// `main` and `b`: it is kept only if it relates to `b` (`a` does), and main
/// only if it relates to such a function.
#[test]
fn a_statement_between_two_that_start_is_a_condition() {
    assert_eq!(
        answer(A, r#""main" { func { "b" } }"#),
        names(&["main", "a", "b"])
    );
    assert_eq!(answer(A, r#""d" { func { "b" } }"#), names(&[]));
}

/// Sentence 4: an unnamed child lists and never removes its parent.
#[test]
fn an_unnamed_child_is_a_listing() {
    assert_eq!(answer(A, r#""g" { func }"#), names(&["g"]));
    assert_eq!(answer(A, r#""d" { func }"#), names(&["d", "e", "f"]));
    assert_eq!(answer(A, r#""g" { { } }"#), names(&["g"]));
}

/// Sentence 4: an `or` names a start only when every part does (the user,
/// 2026-12-01, "Listing").
#[test]
fn an_or_with_an_unnamed_part_is_a_listing() {
    assert_eq!(answer(A, r#""g" { "a" or func }"#), names(&["g"]));
    assert_eq!(answer(A, r#""g" { "a" or "b" }"#), names(&[]));
}

/// Sentence 4: `{ not "b" }` keeps its literal meaning: what the parent
/// relates to that is not named b, listed.
#[test]
fn not_of_a_name_is_a_listing() {
    assert_eq!(answer(A, r#""main" { not "b" }"#), names(&["main", "a"]));
    assert_eq!(answer(A, r#""g" { not "b" }"#), names(&["g"]));
}

/// Sentence 5: a top-level statement that starts from nothing definite is
/// refused, offering `some` and `all where`.
#[test]
fn a_top_level_statement_that_starts_from_nothing_definite_is_refused() {
    let said = refusal(r#"func { data }"#);
    assert!(said.contains("start from"), "{said}");
    assert!(said.contains("`all where func { some data }`"), "{said}");
    assert!(said.contains("`all where func { data }`"), "{said}");
    let said = refusal(r#"func"#);
    assert!(said.contains("`all where func`"), "{said}");
    // A `some` child does not start anything.
    let said = refusal(r#"func { some data }"#);
    assert!(said.contains("start from"), "{said}");
    // Structure alone is refused too: it starts from nothing.
    assert!(refusal(r#"{ }"#).contains("start from"));
    assert!(refusal(r#"{ { } }"#).contains("start from"));
}

/// Sentence 5: `some` makes a statement a condition on its parent, and a
/// top-level statement has none.
#[test]
fn some_at_top_level_is_refused() {
    let said = refusal(r#"some func"#);
    assert!(said.contains("`all where func`"), "{said}");
    let said = refusal(r#"some "a""#);
    assert!(said.contains("a top-level statement has none"), "{said}");
}

/// Sentence 6: `select` is no word, at top level or in braces.
#[test]
fn select_is_no_word() {
    assert!(refusal(r#""e" { select }"#).contains("unknown verb : select"));
    assert!(refusal(r#""foo" { dir select }"#).contains("unknown verb : select"));
}

/// `some` is a word of its statement: written once, in front, never beside
/// `forced` (a drawn line is no condition), never on a `context` line, with
/// no arguments, never inside an expression.
#[test]
fn some_is_written_once_in_front_of_its_statement() {
    let refused = |q: &str, said: &str| {
        let err = refusal(q);
        assert!(err.contains(said), "`{q}`: expected {said:?} in: {err}");
    };
    refused(
        r#""p" { some forced "x" }"#,
        "`some` makes a statement a condition on its parent, and `forced` draws its line with no condition: keep one",
    );
    refused(
        r#""p" { func some }"#,
        "`some` is written in front of its statement: `some …`",
    );
    refused(
        r#""p" { some some func }"#,
        "`some` is written twice in one statement: keep one, in front",
    );
    refused(
        r#""p" { context some; func }"#,
        "`some` makes a statement a condition on its parent, and a `context` line is not a statement",
    );
    refused(r#""p" { some("x") }"#, "`some` takes no arguments");
    refused(
        r#""p" { some or "a" }"#,
        "`some` is a word of its statement and cannot appear in a filter expression",
    );
}

/// A `some` condition that fails says why (roadmap unit L4b), in the manner
/// of the no-match notices: true or not said, once per statement, with no
/// read of its own.
#[test]
fn a_failed_some_says_why() {
    let said = |fixture: &str, q: &str| -> Vec<String> {
        run_query(fixture, q)
            .warnings
            .iter()
            .map(|w| w.message.clone())
            .collect()
    };
    for (fixture, q, own, parent) in [
        (A, r#""g" { some func }"#, "some func", r#""g""#),
        (A, r#""g" { some }"#, "some", r#""g""#),
        (
            TEST_INPUT_REFERENCE_ROLES,
            r#""caller" { some has func }"#,
            "some has func",
            r#""caller""#,
        ),
    ] {
        assert_eq!(answer(fixture, q), names(&[]), "`{q}`");
        assert_eq!(
            said(fixture, q),
            vec![format!(
                "`{own}` found nothing that relates to `{parent}`, so `{parent}` is left out"
            )],
            "`{q}`"
        );
    }
    // Not said where it holds, nor of a parent that matched nothing itself.
    assert!(said(A, r#""d" { some func }"#).is_empty());
    assert!(said(A, r#""nosuch" { some func }"#)
        .iter()
        .all(|m| !m.contains("found nothing that relates")));
    // Two parents, one statement: said once.
    let both = said(A, r#""g" or "e" { some func }"#);
    assert_eq!(
        both.iter()
            .filter(|m| m.contains("found nothing that relates"))
            .count(),
        1,
        "{both:?}"
    );
}
