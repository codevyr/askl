//! `all` IS A SOURCE LIKE ANY OTHER (unit E2, after unit C2).  With the
//! switch of unit A4 on, a core with the source `all` is compiled.  Where
//! `all`'s own read is whole it is handed on as ids, as any whole
//! statement; where it is cut, `all` is walked to, its statement's rows the
//! rows a walk from its neighbour reaches, tested in SQL by the statement's
//! filter conjunction.  The worklist read `all` by itself, cut at the read
//! cap, and narrowed it in Rust, so it could lose rows that relate.
//!
//! Each query here runs with the switch on and off and is held to the
//! oracle: where the answer is whole the compiled answer equals the oracle's
//! (and the worklist's, where the worklist is whole too).

use super::corpus::Case;
use super::differential::{oracle_rows, run_with, within, Answer};
use super::reference_answer;
use crate::execution_context::TieOrder;
use crate::test_util::{TEST_INPUT_A, TEST_INPUT_B, TEST_INPUT_ESCALATION, TEST_INPUT_ROLE_WORDS};

fn case(
    fixture: &'static str,
    query: &'static str,
    read_cap: Option<usize>,
    probe_cap: Option<usize>,
) -> Case {
    Case {
        test: "all_cores",
        fixture,
        query,
        read_cap,
        probe_cap,
    }
}

/// The query run with the switch on and off, and the oracle's rows.
fn runs(case: &Case) -> (Answer, Answer, super::differential::Rows) {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&rt, async {
        let oracle = oracle_rows(&reference_answer(case.fixture, case.query).unwrap());
        let index = || crate::test_util::get_shared_index(case.fixture);
        let on = run_with(index().await, case, TieOrder::AsWritten, true, None)
            .await
            .unwrap();
        let off = run_with(index().await, case, TieOrder::AsWritten, false, None)
            .await
            .unwrap();
        (on, off, oracle)
    })
}

/// A core with `all` and a start elsewhere is compiled, and the switch-on
/// answer is the oracle's, whole.  The worklist answers these whole too, so
/// the two agree.
#[test]
fn a_core_with_all_is_compiled_and_answers_as_the_oracle() {
    for (fixture, query) in [
        (TEST_INPUT_A, r#"all where func { "e" }"#),
        (TEST_INPUT_A, r#"all { "b" }"#),
        (TEST_INPUT_A, r#"all where func { "a"; "e" }"#),
        (TEST_INPUT_A, r#"all where func { "a" { "e" } }"#),
        (TEST_INPUT_A, r#"all where not "main" { "b" }"#),
        (TEST_INPUT_A, r#"all { "b" ; "nonexistent" }"#),
        (
            TEST_INPUT_A,
            r#"all where func { "b" } ; all where func { "e" }"#,
        ),
        (TEST_INPUT_A, r#"all where func { "b" { } }"#),
        (TEST_INPUT_B, r#"all where func { "e" }"#),
        (TEST_INPUT_B, r#"all where macro { "e" }"#),
        (TEST_INPUT_ESCALATION, r#"all where func { "lock" }"#),
        (TEST_INPUT_ESCALATION, r#"all { has "in_3" }"#),
        (
            TEST_INPUT_ROLE_WORDS,
            r#"all where func { calls "my_read" }"#,
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#"all where func { refs "my_read" }"#,
        ),
    ] {
        let case = case(fixture, query, None, None);
        let (on, off, oracle) = runs(&case);
        assert_eq!(
            on.compiled, on.cores,
            "`{query}`: a core with `all` was not compiled: {on:?}"
        );
        assert!(on.compiled >= 1, "`{query}`: nothing compiled: {on:?}");
        assert!(!on.cut, "`{query}`: {on:?}");
        assert_eq!(
            within(&on.rows, &oracle, true),
            None,
            "`{query}`: on {on:?} oracle {oracle:?}"
        );
        if !off.cut {
            assert_eq!(on.rows, off.rows, "`{query}`: on {on:?} off {off:?}");
        }
    }
}

/// THE WORKLIST'S CUT READ OF `all` LOSES ROWS THAT RELATE.  `all where
/// func` matches 21 functions here, ten of which call `"lock"`.  With the
/// read cap at 12 and the probe cap at 3, the worklist reads `all where
/// func` by itself, cut at 12 of the 21, and keeps the callers among those;
/// the compiled core walks from `"lock"` to its ten callers, within the cap,
/// and returns them all, whole.  With the read cap at 3 the walk itself is
/// cut: the answer is a lower bound, "at least N", every row the oracle's.
#[test]
fn a_walk_to_all_keeps_the_rows_a_cut_read_of_all_loses() {
    let query = r#"all where func { "lock" }"#;
    let (on, off, oracle) = runs(&case(TEST_INPUT_ESCALATION, query, Some(12), Some(3)));
    assert_eq!(on.compiled, on.cores, "`{query}`: not compiled: {on:?}");
    assert!(!on.cut, "`{query}`: the walk from `lock` is whole: {on:?}");
    assert_eq!(
        within(&on.rows, &oracle, true),
        None,
        "`{query}`: on {on:?} oracle {oracle:?}"
    );
    // The premise: the worklist's cut read of `all` lost callers.
    assert!(off.cut, "{off:?}");
    assert_eq!(within(&off.rows, &oracle, false), None, "{off:?}");
    assert_ne!(off.rows, oracle, "{off:?}");

    let (on, _off, oracle) = runs(&case(TEST_INPUT_ESCALATION, query, Some(3), Some(3)));
    assert_eq!(on.compiled, on.cores, "`{query}`: not compiled: {on:?}");
    assert!(on.cut, "`{query}`: the walk past the cap is cut: {on:?}");
    assert!(on.notices.iter().any(|n| n.contains("at least")), "{on:?}");
    assert_eq!(
        within(&on.rows, &oracle, false),
        None,
        "`{query}`: on {on:?} oracle {oracle:?}"
    );
}

/// The query run with the switch on under `budgets`, and the oracle's rows.
fn on_within(case: &Case, budgets: crate::plan::Budgets) -> (Answer, super::differential::Rows) {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&rt, async {
        let oracle = oracle_rows(&reference_answer(case.fixture, case.query).unwrap());
        let index = crate::test_util::get_shared_index(case.fixture).await;
        let on = run_with(index, case, TieOrder::AsWritten, true, Some(budgets))
            .await
            .unwrap();
        (on, oracle)
    })
}

/// A CORE NOTHING STARTS IS READ FROM `all` WITHIN ITS BUDGET (unit C4).
/// A core that only `all` could start is compiled, read from `all` to the
/// extent budget with the rest of the core as tests; where everything fits
/// the answer is whole and is the oracle's.
#[test]
fn a_core_only_all_could_start_is_read_from_all() {
    for (fixture, query) in [
        (TEST_INPUT_A, r#"all { some func }"#),
        (TEST_INPUT_A, r#"all where "a" { some func }"#),
        (TEST_INPUT_A, r#"all { some }"#),
        (TEST_INPUT_A, r#"all where func { some func }"#),
        (TEST_INPUT_A, r#"all where file { some func }"#),
        (TEST_INPUT_A, r#"all where func { some func { some } }"#),
        (TEST_INPUT_ESCALATION, r#"all where func { some func }"#),
        (TEST_INPUT_B, r#"all where func { some macro }"#),
    ] {
        let case = case(fixture, query, None, None);
        let (on, off, oracle) = runs(&case);
        assert_eq!(on.compiled, on.cores, "`{query}`: not compiled: {on:?}");
        assert_eq!(on.compiled, 1, "`{query}`: {on:?}");
        assert!(!on.cut, "`{query}`: {on:?}");
        assert!(on.rows.values().any(|r| !r.is_empty()), "`{query}`: {on:?}");
        assert_eq!(
            within(&on.rows, &oracle, true),
            None,
            "`{query}`: on {on:?} oracle {oracle:?}"
        );
        assert_eq!(off.compiled, 0, "`{query}`: {off:?}");
    }
}

/// The probe cap under which `all`'s own read (its wave-0 probe) is cut
/// on these fixtures, as on a large index: nothing of the core is whole,
/// so it is a core nothing starts, read within its budget (unit C4).  With
/// `all` whole it would be the root as any whole statement (unit E2).
const ALL_CUT: Option<usize> = Some(3);

/// THE READ OF `all` CUT AT ITS BUDGET IS A LOWER BOUND.  Under a budget
/// of 4 rows of `all` (`Budgets::all_rows`), the read of `all where func`
/// stops after 4 of the 21
/// functions: every statement of the core says "at least N", and every row
/// shown is the oracle's.  The oracle's rows of `all where func` are the
/// functions that relate to some function, so a row of `all` shown that did
/// not relate (an unconfirmed row) would fail the subset check.
#[test]
fn a_core_read_from_all_cut_at_its_budget_is_a_lower_bound() {
    for query in [r#"all where func { some func }"#, r#"all { some func }"#] {
        let case = case(TEST_INPUT_ESCALATION, query, None, ALL_CUT);
        let (on, oracle) = on_within(
            &case,
            crate::plan::Budgets {
                all_rows: 4,
                ..crate::plan::Budgets::default()
            },
        );
        assert_eq!(on.compiled, on.cores, "`{query}`: not compiled: {on:?}");
        assert_eq!(on.compiled, 1, "`{query}`: {on:?}");
        assert!(on.cut, "`{query}`: the read of `all` is cut: {on:?}");
        let at_least = on.notices.iter().filter(|n| n.contains("at least")).count();
        assert_eq!(at_least, 2, "`{query}`: each statement: {on:?}");
        assert!(on.rows.values().any(|r| !r.is_empty()), "`{query}`: {on:?}");
        assert_eq!(
            within(&on.rows, &oracle, false),
            None,
            "`{query}`: on {on:?} oracle {oracle:?}"
        );
    }
}

/// The budget at N−1, N and N+1: `all where func` holds 29 instances of
/// functions here, so its read is cut under a budget of 28 rows and whole
/// under 29 and 30, where the answer is the oracle's.
#[test]
fn a_core_read_from_all_is_whole_to_its_budget() {
    let query = r#"all where func { some func }"#;
    let case = case(TEST_INPUT_ESCALATION, query, None, ALL_CUT);
    for (rows, cut) in [(28, true), (29, false), (30, false)] {
        let (on, oracle) = on_within(
            &case,
            crate::plan::Budgets {
                all_rows: rows,
                ..crate::plan::Budgets::default()
            },
        );
        assert_eq!(on.compiled, 1, "{rows}: {on:?}");
        assert_eq!(on.cut, cut, "{rows}: {on:?}");
        assert_eq!(within(&on.rows, &oracle, !cut), None, "{rows}: {on:?}");
    }
}

/// THE WALKS OF A CORE NOTHING STARTS ARE BOUND BY THE SAME BUDGET (unit
/// C4), at N−1, N and N+1.  `all { some func }` is driven by `some func`
/// (8 rows of functions here, within every budget below); the walk from them
/// to `all` reads 16 rows, so the read is cut under a budget of 15 and whole
/// under 16 and 17, where the answer is the oracle's; cut, every row is.
#[test]
fn the_walks_of_a_core_read_within_its_budget_are_bound_by_it() {
    let query = r#"all { some func }"#;
    let case = case(TEST_INPUT_A, query, None, ALL_CUT);
    for (rows, cut) in [(15, true), (16, false), (17, false)] {
        let (on, oracle) = on_within(
            &case,
            crate::plan::Budgets {
                all_rows: rows,
                ..crate::plan::Budgets::default()
            },
        );
        assert_eq!(on.compiled, 1, "{rows}: {on:?}");
        assert_eq!(on.cut, cut, "{rows}: {on:?}");
        assert_eq!(within(&on.rows, &oracle, !cut), None, "{rows}: {on:?}");
    }
}
