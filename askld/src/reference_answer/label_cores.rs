//! A LABEL USE IS GIVEN ITS LABEL'S ROWS (unit C1).  With the switch of
//! unit A4 on, a statement whose sources are label uses (`#x`, `use("x")`)
//! takes its label's rows, filtered by its own words, from one read made
//! before its tree is placed (the plan's `stage=before` operand read), and a
//! core holding it is compiled with those rows bound as its ids.  A lone
//! label use is read the same way and needs no notification.
//!
//! Each query here runs with the switch on and off and is held to the
//! oracle: where the label is whole the compiled answer equals the
//! worklist's and the oracle's; where it is cut, every row is the oracle's
//! and the answer says it is cut.

use super::corpus::Case;
use super::differential::{oracle_rows, run_with, within, Answer};
use super::reference_answer;
use crate::execution_context::TieOrder;
use crate::statement::compiled::FallbackWhy;
use crate::test_util::{TEST_INPUT_A, TEST_INPUT_B, TEST_INPUT_ESCALATION, TEST_INPUT_ROLE_WORDS};

fn case(fixture: &'static str, query: &'static str, read_cap: Option<usize>) -> Case {
    Case {
        test: "label_cores",
        fixture,
        query,
        read_cap,
        probe_cap: None,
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

fn no_label_falls_back(case: &Case, on: &Answer) {
    assert!(
        !on.fallbacks
            .iter()
            .any(|f| matches!(f, FallbackWhy::Source { .. })),
        "`{}`: a core with a label use fell back: {:?}",
        case.query,
        on.fallbacks
    );
}

/// A whole label: the compiled answer is the worklist's and the oracle's.
/// `compiled`: how many cores the query has that the compiler takes, when
/// the test says.
fn whole(case: &Case, compiled: Option<usize>) {
    let (on, off, oracle) = runs(case);
    no_label_falls_back(case, &on);
    if let Some(compiled) = compiled {
        assert_eq!(on.compiled, compiled, "`{}`: {on:?}", case.query);
    }
    assert!(!on.cut && !off.cut, "`{}`: {on:?} {off:?}", case.query);
    assert_eq!(
        within(&on.rows, &oracle, true),
        None,
        "`{}`: on {on:?} oracle {oracle:?}",
        case.query
    );
    assert_eq!(on.rows, off.rows, "`{}`: on {on:?} off {off:?}", case.query);
}

/// A core with a label use is compiled, from whichever statement it is
/// read, and answers as the worklist and the oracle do.
#[test]
fn a_core_with_a_whole_label_is_compiled_and_answers_as_the_oracle() {
    for (fixture, query) in [
        (TEST_INPUT_A, "quiet @x \"a\";\n\"main\" { #x { } }"),
        (TEST_INPUT_A, r#"@c "e"; func { "a" ; #c }"#),
        (TEST_INPUT_A, r#"@c "b"; func { "a" ; #c }"#),
        (TEST_INPUT_A, r#"label("foo") "a"; "main" { use("foo") }"#),
        (TEST_INPUT_A, r#"@x "a" or "b"; "main" { #x where func }"#),
        (
            TEST_INPUT_A,
            r#"@x "a" or "b"; "main" { #x where not "b" }"#,
        ),
        (
            TEST_INPUT_A,
            r#"label("foo") "a"; quiet @d "d"; "main" { use("foo") union #d }"#,
        ),
        (TEST_INPUT_ROLE_WORDS, r#"@l "my_read"; "other" {  #l }"#),
        (
            TEST_INPUT_ROLE_WORDS,
            r#"@l "my_read"; "other" { refs #l }"#,
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#"@l "my_read"; "other" { calls #l }"#,
        ),
        (TEST_INPUT_ROLE_WORDS, r#"@l "my_read"; "other" { has #l }"#),
    ] {
        whole(&case(fixture, query, None), Some(1));
    }
}

/// A lone label use (a core of one) is given its rows, with or without
/// words of its own, and answers as the worklist and the oracle do.
#[test]
fn a_lone_label_use_answers_as_the_oracle() {
    for (fixture, query) in [
        (TEST_INPUT_B, r#""d" { @callee "e" }; #callee"#),
        (TEST_INPUT_B, r#"@x "e" or "M"; #x where func"#),
        (TEST_INPUT_B, r#"@x "e" or "M"; #x where not func"#),
        (TEST_INPUT_A, r#"label("foo") "a"; use("foo") {}"#),
        (
            TEST_INPUT_A,
            r#"label("foo") "a"; quiet @d "d"; use("foo") union #d {}"#,
        ),
        (TEST_INPUT_ESCALATION, r#"@res { "lock" }; #res"#),
    ] {
        whole(&case(fixture, query, None), None);
    }
}

/// A CUT LABEL (its statement's answer was cut by the read cap: `"lock"`
/// has ten callers, the cap is three) makes what uses it a lower bound:
/// every row is the oracle's, and the answer says it is cut, never whole.
#[test]
fn a_cut_label_gives_a_lower_bound() {
    for (query, compiled) in [
        (r#"@res { "lock" }; #res"#, 0),
        (r#"@res { "lock" }; mod("modx") { #res }"#, 1),
        (r#"@res { "lock" }; mod("modx") { #res where func }"#, 1),
    ] {
        let case = case(TEST_INPUT_ESCALATION, query, Some(3));
        let (on, _off, oracle) = runs(&case);
        no_label_falls_back(&case, &on);
        assert_eq!(on.compiled, compiled, "`{query}`: {on:?}");
        assert!(on.cut, "`{query}`: a cut label gave a whole answer: {on:?}");
        assert_eq!(
            within(&on.rows, &oracle, false),
            None,
            "`{query}`: on {on:?} oracle {oracle:?}"
        );
    }
}
