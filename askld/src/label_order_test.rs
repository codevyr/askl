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
//!   language, the new executor may run it later), and the refusal does not
//!   depend on the order the engine happens to take statements in;
//! - a use of an earlier statement's label always runs, whatever that order,
//!   and is never told its label takes part in a cycle.

use crate::execution_context::TieOrder;
use crate::test_util::{
    run_query_err_with_tie_order, TEST_INPUT_A, TEST_INPUT_MODULES, TEST_INPUT_TYPE_FILTER,
};

/// Every tie order the suite knows, and a few seeds.
fn orders() -> Vec<TieOrder> {
    let mut orders = vec![TieOrder::AsWritten, TieOrder::Reversed];
    orders.extend((1..=6).map(TieOrder::Shuffled));
    orders
}

/// The refusal of `query` under `order`; a panic when it runs.
fn refusal(fixture: &str, query: &str, order: TieOrder) -> String {
    match run_query_err_with_tie_order(fixture, query, order) {
        Ok(res) => panic!(
            "`{query}` under {order:?} must be refused, it answered {:?}",
            res.nodes.as_vec()
        ),
        Err(e) => e.to_string(),
    }
}

/// The sorted instances `query` answers under `order`; a panic when refused.
fn answer(fixture: &str, query: &str, order: TieOrder) -> Vec<i64> {
    match run_query_err_with_tie_order(fixture, query, order) {
        Ok(res) => {
            let mut ids: Vec<i64> = res.nodes.as_vec().iter().map(|id| (*id).into()).collect();
            ids.sort_unstable();
            ids
        }
        Err(e) => panic!("`{query}` under {order:?} must run: {e}"),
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
        let err = refusal(TEST_INPUT_A, query, TieOrder::AsWritten);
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
/// yet, under every tie order.
#[test]
fn a_label_used_inside_the_statement_that_defines_it_is_refused_in_every_order() {
    for query in [
        r#"func { "a" { @c func } ; #c }"#,
        r#"func { "a" { @c } ; "b" { #c } }"#,
        r#""main" { "a" @c ; "b" { #c } }"#,
        r#"@c "a" { #c }"#,
    ] {
        for order in orders() {
            let err = refusal(TEST_INPUT_A, query, order);
            assert!(
                err.contains(
                    "label `c` is defined in this same statement: a label used inside the \
                     statement that defines it is not executable yet"
                ),
                "`{query}` under {order:?}: {err}"
            );
            assert!(
                err.contains("define it in an earlier statement, separated by `;`"),
                "`{query}` under {order:?} says what to write: {err}"
            );
        }
    }
}

/// A label cycle inside one statement is the same case, and the label the
/// refusal names no longer depends on which use is notified first (N4, A7).
#[test]
fn a_label_cycle_inside_one_statement_names_the_same_label_in_every_order() {
    let query = r#"
        quiet @a "a"; quiet @b "b";
        "root" {
            label("left") use("right") union #a;
            label("right") use("left") union #b
        }
    "#;
    let first = refusal(TEST_INPUT_A, query, TieOrder::AsWritten);
    assert!(first.contains("not executable yet"), "{first}");
    for order in orders() {
        assert_eq!(refusal(TEST_INPUT_A, query, order), first, "{order:?}");
    }
}

/// A use of an earlier statement's label runs in every order (N4, A4: under
/// another order it was refused as a circular dependency).
#[test]
fn a_label_an_earlier_statement_defines_runs_in_every_order() {
    for (fixture, query) in [
        (TEST_INPUT_A, r#"@c "e"; func { "a" ; #c }"#),
        (TEST_INPUT_A, r#"@c "b"; func { "a" ; #c }"#),
        (TEST_INPUT_A, r#"@c "b"; "a" { #c }"#),
        (
            TEST_INPUT_TYPE_FILTER,
            r#"@d "data_d"; func("func_a") { #d }"#,
        ),
    ] {
        let first = answer(fixture, query, TieOrder::AsWritten);
        for order in orders() {
            assert_eq!(
                answer(fixture, query, order),
                first,
                "`{query}` under {order:?}"
            );
        }
    }
}

/// The reproducer L2d found: no cycle, yet refused as one.
#[test]
fn a_label_used_under_a_parent_is_no_circular_dependency() {
    for query in [r#"quiet @x "a"; "main" { #x }"#, r#"@x "a"; "main" { #x }"#] {
        for order in orders() {
            let res = run_query_err_with_tie_order(TEST_INPUT_MODULES, query, order);
            if let Err(e) = res {
                panic!("`{query}` under {order:?} must run: {e}");
            }
        }
    }
}
