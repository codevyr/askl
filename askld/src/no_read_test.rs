//! `no`, the read (roadmap unit NO2; `DECISIONS.md` §4j): the antijoin is a
//! test in the read of its parent, driven from the parent's rows.  What the
//! answers are is held to the reference evaluator by the agreement run
//! (`reference_answer::agreement`, the queries of `corpus::NO`); here, what
//! the read does besides: a test it could not finish is undecided, never a
//! yes; what only an unstated role removed is counted; what `no` tested is
//! never read by itself nor shown.

use crate::diagnostic::DiagnosticKind;
use crate::statement::compiled::Undecided;
use crate::test_util::{
    run_query_with_context, run_query_with_walk_budgets, TEST_INPUT_ADVERSARIAL_CASES,
};

fn symbols(res: &crate::statement::ExecutionResult) -> Vec<i64> {
    let mut out: Vec<i64> = res.nodes.0.iter().map(|n| n.symbol.id.into()).collect();
    out.sort();
    out.dedup();
    out
}

fn says_incomplete(res: &crate::statement::ExecutionResult) -> bool {
    res.warnings
        .iter()
        .any(|w| w.kind == DiagnosticKind::Truncation)
}

/// What the reads counted, summed over the statements (each query here has
/// one parent of `no`).
fn undecided(ctx: &crate::execution_context::ExecutionContext) -> Undecided {
    ctx.compiled
        .undecided
        .values()
        .fold(Undecided::default(), |a, u| Undecided {
            by_budget: a.by_budget + u.by_budget,
            by_unstated_role: a.by_unstated_role + u.by_unstated_role,
        })
}

/// No function of chain.c refers to mutex_lock, and each has a body:
/// whole, the file is kept.  With every walk's budget at one row, the walk from the file to
/// its functions stops: whether a function of it relates to mutex_lock is
/// not known, so the file is UNDECIDED: dropped, counted, and the answer
/// says it is incomplete.  Never kept on what was not read.
#[test]
fn a_test_past_its_budget_is_undecided_never_a_yes() {
    let query = r#"file("/mm/chain.c") { no has func { "mutex_lock" } }"#;
    let (res, _) = run_query_with_context(TEST_INPUT_ADVERSARIAL_CASES, query, None);
    assert_eq!(symbols(&res), vec![10008], "{:?}", res.warnings);
    assert!(!says_incomplete(&res));

    let (res, ctx) = run_query_with_walk_budgets(TEST_INPUT_ADVERSARIAL_CASES, query, (1, 1));
    assert_eq!(symbols(&res), Vec::<i64>::new());
    assert!(says_incomplete(&res), "{:?}", res.warnings);
    assert_eq!(undecided(&ctx).by_budget, 1);
}

/// Choice 4: x's line to t2 states no role, so under `no calls "t2"` x is
/// not kept, and the read counts it; its line to t1 is a call, so under `no
/// calls "t1"` x is not kept and nothing is counted.
#[test]
fn a_parent_removed_only_by_an_unstated_role_is_counted() {
    let query = r#""x" { no calls "t2" }"#;
    let (res, ctx) = run_query_with_context(TEST_INPUT_ADVERSARIAL_CASES, query, None);
    assert_eq!(symbols(&res), Vec::<i64>::new());
    assert_eq!(undecided(&ctx).by_unstated_role, 1);

    let query = r#""x" { no calls "t1" }"#;
    let (res, ctx) = run_query_with_context(TEST_INPUT_ADVERSARIAL_CASES, query, None);
    assert_eq!(symbols(&res), Vec::<i64>::new());
    assert_eq!(undecided(&ctx), Undecided::default());
}

/// The same count where the `no` child is walked to from the parent: under
/// a probe cap of one, `data` is not read whole by itself.  x takes nothing;
/// its references to t2 and t4 state no role, so whether one is a take is
/// unknown: x is not kept, and counted.
#[test]
fn the_count_is_made_on_a_walked_line_too() {
    let query = r#""x" { no takes data }"#;
    let (res, ctx) = run_query_with_context(TEST_INPUT_ADVERSARIAL_CASES, query, Some(1));
    assert_eq!(symbols(&res), Vec::<i64>::new());
    let antijoins = &ctx.compiled.cores[0].antijoins;
    assert_eq!(antijoins.len(), 1);
    assert!(!antijoins[0].2, "walked to, not read whole: {antijoins:?}");
    assert_eq!(undecided(&ctx).by_unstated_role, 1);
}

/// What `no` tested is part of the parent's read: no statement under `no`
/// is read by itself (its own read, phase R), and none is shown.  The
/// optional sibling lists from the survivors.
#[test]
fn what_no_tests_is_read_in_its_parents_read_only() {
    let query = r#"func(g"vfs_*") { no func { "kfree" } ; data }"#;
    let (res, ctx) = run_query_with_context(TEST_INPUT_ADVERSARIAL_CASES, query, None);
    // vfs_read (10) calls rw_verify_area, which has a body and calls no
    // kfree; vfs_readv calls itself; vfs_fsync refers to no function; and
    // vfs_write refers to kfree, a function (not one that calls kfree).
    for shown in &res.nodes.0 {
        let texts: Vec<&str> = shown
            .query_statements
            .iter()
            .map(|q| &query[q.start..q.end])
            .collect();
        assert!(
            texts
                .iter()
                .all(|t| !t.starts_with("no ") && *t != r#""kfree""#),
            "{texts:?}"
        );
    }
    assert_eq!(ctx.compiled.cores.len(), 1, "one read, the parent's");
    assert_eq!(ctx.compiled.cores[0].antijoins.len(), 1);
}

/// A `NO` CHILD IS NO WAY TOWARD A CORE, WHEREVER IT IS WRITTEN (dev,
/// 2026-12-24: `func { no "kfree" ; "vfs_read" }` panicked with "Selector
/// should have been added" and dropped the connection).  A parent that
/// names nothing is an optional statement read from the child it is found
/// from; the placement walked from every statement of the core at once,
/// the `no` child among them, so a `no` child written first was taken as the
/// neighbour the parent is read from, and it keeps no rows.  Every order of
/// the children answers what the same children in another order answer, at
/// the read cap of the tests and uncapped (the answers are held to the
/// oracle by `corpus::NO`).
#[test]
fn a_no_child_written_first_is_not_what_its_parent_is_read_from() {
    let ids = |query: &str, cap: Option<usize>| {
        let (res, _) = run_query_with_context(TEST_INPUT_ADVERSARIAL_CASES, query, cap);
        let mut ids: Vec<i64> = res.nodes.as_vec().into_iter().map(Into::into).collect();
        ids.sort();
        ids
    };
    for cap in [Some(8), None] {
        for orders in [
            &[
                r#"func { "vfs_read" ; no "kfree" }"#,
                r#"func { no "kfree" ; "vfs_read" }"#,
                r#"func { no "kfree" ; no "mutex_lock" ; "vfs_read" ; no "rw_verify_area" }"#,
                r#"func { no "mutex_lock" ; "vfs_read" ; no "rw_verify_area" ; no "kfree" }"#,
            ][..],
            &[
                r#"{ "vfs_read" ; no "kfree" }"#,
                r#"{ no "kfree" ; "vfs_read" }"#,
            ],
            &[
                r#"func { some "vfs_read" ; no "kfree" }"#,
                r#"func { no "kfree" ; some "vfs_read" }"#,
            ],
            &[
                r#"func { "vfs_read" ; no "kfree" ; "rw_verify_area" }"#,
                r#"func { "rw_verify_area" ; no "kfree" ; "vfs_read" }"#,
            ],
            &[
                r#""vfs_write" { { "rw_verify_area" ; no "kfree" } }"#,
                r#""vfs_write" { { no "kfree" ; "rw_verify_area" } }"#,
            ],
            &[
                r#"quiet @r func("vfs_read"); quiet @v func("rw_verify_area"); func { #r union #v ; no "kfree" }"#,
                r#"quiet @r func("vfs_read"); quiet @v func("rw_verify_area"); func { no "kfree" ; #r union #v }"#,
            ],
            &[
                r#"func { "vfs_read" { forced(calls) "rw_verify_area" } ; no "kfree" }"#,
                r#"func { no "kfree" ; "vfs_read" { forced(calls) "rw_verify_area" } }"#,
            ],
        ] {
            let first = ids(orders[0], cap);
            for query in &orders[1..] {
                assert_eq!(ids(query, cap), first, "`{query}` at {cap:?}");
            }
        }
    }
    // A drawn child starts nothing: refused alike in either order.
    for query in [
        r#"func { forced(calls) "vfs_read" ; no "kfree" }"#,
        r#"func { no "kfree" ; forced(calls) "vfs_read" }"#,
    ] {
        let refused = crate::test_util::run_query_err(TEST_INPUT_ADVERSARIAL_CASES, query)
            .err()
            .map(|e| e.to_string());
        assert!(
            refused.is_some_and(|e| e.contains("starts from nothing definite")),
            "`{query}`"
        );
    }
}
