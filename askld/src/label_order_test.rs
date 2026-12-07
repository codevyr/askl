//! Label order, for every label (roadmap unit L3; `1-semantics.md` law 12,
//! `DECISIONS.md` §4a).
//!
//! **A label is used only by the top-level statements after the one that
//! defines it.**  `;` is the only order: a statement in braces belongs to its
//! top-level statement, and "later" means a later top-level statement.  So:
//!
//! - a use whose label a later statement defines is refused;
//! - a use inside the top-level statement that defines its label is refused
//!   as "not executable yet" (the user, 2026-12-02: it is no rule of the
//!   language, the compiled core may run it later);
//! - a use of an earlier statement's label always runs, and is never told
//!   its label takes part in a cycle.

use crate::test_util::{run_query_err, TEST_INPUT_A, TEST_INPUT_MODULES, TEST_INPUT_TYPE_FILTER};

/// The refusal of `query`; a panic when it runs.
fn refusal(fixture: &str, query: &str) -> String {
    match run_query_err(fixture, query) {
        Ok(res) => panic!(
            "`{query}` must be refused, it answered {:?}",
            res.nodes.as_vec()
        ),
        Err(e) => e.to_string(),
    }
}

/// Runs `query`; a panic when refused.
fn answer(fixture: &str, query: &str) {
    if let Err(e) = run_query_err(fixture, query) {
        panic!("`{query}` must run: {e}");
    }
}

/// A use whose label a later statement defines is refused, at top level and
/// in braces, by the `#` and the `use( … )` spelling alike.
#[test]
fn a_label_a_later_statement_defines_is_refused() {
    for query in [
        r#"#x { }; @x "a""#,
        r#""main" { #x }; @x "a""#,
        r#"use("x") { }; label("x") "a""#,
        r#""main" { { #x } }; "b" { @x "a" }"#,
    ] {
        let err = refusal(TEST_INPUT_A, query);
        assert!(
            err.contains("label `x` is defined by a later statement"),
            "`{query}`: {err}"
        );
        assert!(
            err.contains("move that statement before this one, separated by `;`"),
            "`{query}` says what to write: {err}"
        );
    }
}

/// The user's case (`DECISIONS.md` §4a) and the other uses inside the
/// top-level statement that defines the label: refused as not executable
/// yet.
#[test]
fn a_label_used_inside_the_statement_that_defines_it_is_refused() {
    for query in [
        r#"func { "a" { @c func } ; #c }"#,
        r#"func { "a" { @c } ; "b" { #c } }"#,
        r#""main" { "a" @c ; "b" { #c } }"#,
        r#"@c "a" { #c }"#,
    ] {
        let err = refusal(TEST_INPUT_A, query);
        assert!(
            err.contains(
                "label `c` is defined in this same statement: a label used inside the \
                 statement that defines it is not executable yet"
            ),
            "`{query}`: {err}"
        );
        assert!(
            err.contains("define it in an earlier statement, separated by `;`"),
            "`{query}` says what to write: {err}"
        );
    }
}

/// A label cycle inside one statement is the same case.
#[test]
fn a_label_cycle_inside_one_statement_is_not_executable_yet() {
    let query = r#"
        quiet @a "a"; quiet @b "b";
        "root" {
            label("left") use("right") union #a;
            label("right") use("left") union #b
        }
    "#;
    let err = refusal(TEST_INPUT_A, query);
    assert!(err.contains("not executable yet"), "{err}");
}

/// A use of an earlier statement's label runs (N4, A4: it was once refused
/// as a circular dependency).
#[test]
fn a_label_an_earlier_statement_defines_runs() {
    for (fixture, query) in [
        (TEST_INPUT_A, r#"@c "e"; func { "a" ; #c }"#),
        (TEST_INPUT_A, r#"@c "b"; func { "a" ; #c }"#),
        (TEST_INPUT_A, r#"@c "b"; "a" { #c }"#),
        (
            TEST_INPUT_TYPE_FILTER,
            r#"@d "data_d"; func("func_a") { #d }"#,
        ),
    ] {
        answer(fixture, query);
    }
}

/// The reproducer L2d found: no cycle, yet refused as one.
#[test]
fn a_label_used_under_a_parent_is_no_circular_dependency() {
    for query in [r#"quiet @x "a"; "main" { #x }"#, r#"@x "a"; "main" { #x }"#] {
        answer(TEST_INPUT_MODULES, query);
    }
}
