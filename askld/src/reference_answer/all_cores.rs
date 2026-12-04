//! `all` IS WALKED TO, NEVER READ (unit C2).  With the switch of unit A4
//! on, a core with the source `all` and a start elsewhere is compiled: `all`
//! is walked to, not the root and not read by itself; its statement's rows are the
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
use crate::statement::compiled::FallbackWhy;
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
        assert!(
            !on.fallbacks
                .iter()
                .any(|f| matches!(f, FallbackWhy::Source { .. })),
            "`{query}`: a core with `all` fell back: {:?}",
            on.fallbacks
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
    assert!(
        on.fallbacks.is_empty(),
        "`{query}`: fell back: {:?}",
        on.fallbacks
    );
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
    assert!(
        on.fallbacks.is_empty(),
        "`{query}`: fell back: {:?}",
        on.fallbacks
    );
    assert!(on.cut, "`{query}`: the walk past the cap is cut: {on:?}");
    assert!(on.notices.iter().any(|n| n.contains("at least")), "{on:?}");
    assert_eq!(
        within(&on.rows, &oracle, false),
        None,
        "`{query}`: on {on:?} oracle {oracle:?}"
    );
}

/// A core whose only possible root is `all` (nothing else starts) is not
/// compiled here: it has no root (`why=nostart`) and keeps falling back to
/// the worklist, which answers it as before.  Unit C4 reads it.
#[test]
fn a_core_only_all_could_start_still_falls_back() {
    for query in [r#"all { some func }"#, r#"all where "a" { some func }"#] {
        let case = case(TEST_INPUT_A, query, None, None);
        let (on, off, _oracle) = runs(&case);
        assert_eq!(on.compiled, 0, "`{query}`: {on:?}");
        assert_eq!(on.fallbacks.len(), 1, "`{query}`: {on:?}");
        assert_eq!(on.rows, off.rows, "`{query}`: on {on:?} off {off:?}");
    }
}
