//! A CORE TOO BIG FOR ONE READ IS READ IN STAGES FROM ITS WHOLE STATEMENTS
//! (unit G1a, `14-to-d1-plan.md` §3.1).  With the switch of unit A4 on, a
//! core whose one read would hold more than K tests or nest more than D
//! levels is read statement by statement from what is already known: each
//! round reads every statement next to a whole one by itself, bound by its
//! whole neighbours; a whole stage is handed on as ids, a cut one as a
//! test (every statement of the core then a lower bound); once every
//! statement is whole or handed on, the core is read once as any other.
//!
//! Each query here is held to the oracle: a whole staged answer equals it
//! (and the worklist's and the one-read answer of the default budgets,
//! where those are whole), a cut one lies within it and says "at least N"
//! on every statement of the core.

use super::corpus::Case;
use super::differential::{oracle_rows, run_with, within, Answer, Rows};
use super::reference_answer;
use crate::diagnostic::DiagnosticKind;
use crate::execution_context::TieOrder;
use crate::plan::Budgets;
use crate::test_util::{TEST_INPUT_A, TEST_INPUT_ESCALATION};

fn case(fixture: &'static str, query: &'static str, read_cap: Option<usize>) -> Case {
    Case {
        test: "staged_cores",
        fixture,
        query,
        read_cap,
        probe_cap: None,
    }
}

/// Budgets under which every core of two or more statements but the
/// smallest stops: one test and one level per read.
fn tight() -> Budgets {
    Budgets {
        tests: 1,
        depth: 1,
        ..Budgets::default()
    }
}

/// The query run with the switch on under `budgets`, with it on under the
/// default budgets, with it off, and the oracle's rows.
fn runs(case: &Case, budgets: Option<Budgets>) -> (Answer, Answer, Answer, Rows) {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&rt, async {
        let oracle = oracle_rows(&reference_answer(case.fixture, case.query).unwrap());
        let index = || crate::test_util::get_shared_index(case.fixture);
        let staged = run_with(index().await, case, TieOrder::AsWritten, true, budgets)
            .await
            .unwrap();
        let one_read = run_with(index().await, case, TieOrder::AsWritten, true, None)
            .await
            .unwrap();
        let off = run_with(index().await, case, TieOrder::AsWritten, false, budgets)
            .await
            .unwrap();
        (staged, one_read, off, oracle)
    })
}

/// The query's core was read in stages, not left to the worklist.
fn was_staged(case: &Case, on: &Answer) {
    assert!(
        on.staged >= 1,
        "`{}`: no core was read in stages: {on:?}",
        case.query
    );
    assert_eq!(
        on.compiled, on.cores,
        "`{}`: a core was not compiled: {on:?}",
        case.query
    );
}

/// A whole staged answer: the oracle's, the worklist's, whole.
fn whole_and_exact(case: &Case, budgets: Option<Budgets>) -> Answer {
    let (staged, _one_read, off, oracle) = runs(case, budgets);
    was_staged(case, &staged);
    assert!(!staged.cut, "`{}`: {staged:?}", case.query);
    assert_eq!(
        within(&staged.rows, &oracle, true),
        None,
        "`{}`: staged {staged:?} oracle {oracle:?}",
        case.query
    );
    assert!(!off.cut, "`{}`: {off:?}", case.query);
    assert_eq!(
        staged.rows, off.rows,
        "`{}`: staged {staged:?} off {off:?}",
        case.query
    );
    staged
}

/// (a) THE CORPUS'S ONE STOP (`all_tests::a_query_at_the_nesting_limit_runs`:
/// 32 unnamed levels between `"a"` and `"b"`, 63 tests in one read) is read
/// in stages, not by the worklist: nothing lies 32 calls below `a`, a stage
/// is whole and empty, and the core ends empty and whole, as the oracle
/// says.
#[test]
fn the_corpus_stop_is_read_in_stages_and_answers_as_the_oracle() {
    let query: &'static str = Box::leak(
        format!(
            "\"a\" {}{}\"b\"{}{}",
            "{".repeat(32),
            "(".repeat(32),
            ")".repeat(32),
            "}".repeat(32)
        )
        .into_boxed_str(),
    );
    whole_and_exact(&case(TEST_INPUT_A, query, None), None);
}

/// (b) A CHAIN 20 STATEMENTS DEEP, one or a few rows per level (`rec`
/// calls itself; `caller` calls `rec`): 18 unnamed levels between two
/// names, past D = 16.  Every stage is whole, so the answer is whole and
/// exact: the oracle's and the worklist's.
#[test]
fn a_chain_twenty_deep_is_answered_whole_and_exact() {
    let query: &'static str = Box::leak(
        format!(
            "\"caller\" {{{} \"rec\" {}",
            " func {".repeat(18),
            "}".repeat(19)
        )
        .into_boxed_str(),
    );
    let fixture = crate::test_util::TEST_INPUT_RECURSIVE_MULTI_INSTANCE;
    let staged = whole_and_exact(&case(fixture, query, None), None);
    assert!(!staged.rows.is_empty(), "{staged:?}");
}

/// (c) A STATEMENT WITH MORE THAN 48 CHILDREN THAT TEST IT: `func` read
/// from the first `"b"`, the other 48 bound into the same read, is past K
/// = 48; it is read by itself, bound by all its whole children.
#[test]
fn a_statement_with_more_than_48_children_is_read_in_stages() {
    let query: &'static str =
        Box::leak(format!("func {{ {} }}", vec!["\"b\""; 49].join("; ")).into_boxed_str());
    let staged = whole_and_exact(&case(TEST_INPUT_A, query, None), None);
    assert!(!staged.rows.is_empty(), "{staged:?}");
}

/// The same staged under one test and one level per read: whole cores
/// read in stages answer as the oracle, the worklist and the one read of
/// the default budgets.
#[test]
fn a_core_staged_under_the_tightest_budgets_answers_as_one_read() {
    for (fixture, query) in [
        (TEST_INPUT_A, r#""main" { func { "b" } }"#),
        (TEST_INPUT_A, r#""main" { func { some func } }"#),
        (TEST_INPUT_A, r#""d" { func { "g" } }"#),
        (TEST_INPUT_A, r#"func { "b"; "a" }"#),
        (TEST_INPUT_ESCALATION, r#"mod("modx") { func { "lock" } }"#),
    ] {
        let case = case(fixture, query, None);
        let (staged, one_read, off, oracle) = runs(&case, Some(tight()));
        was_staged(&case, &staged);
        assert!(!staged.cut, "`{query}`: {staged:?}");
        assert_eq!(
            within(&staged.rows, &oracle, true),
            None,
            "`{query}`: staged {staged:?} oracle {oracle:?}"
        );
        assert_eq!(
            staged.rows, one_read.rows,
            "`{query}`: {staged:?} {one_read:?}"
        );
        assert_eq!(staged.rows, off.rows, "`{query}`: {staged:?} {off:?}");
    }
}

/// (d) A STAGE CUT BY A SMALL READ CAP (`main` calls two functions, the
/// cap is one): `some func` next to `"main"` is read and cut, handed on cut
/// with the row it kept, and the statement beyond it is read from that row.
/// Every statement of the core says "at least N" (or "none found"), and
/// every row shown is the oracle's.
#[test]
fn a_cut_stage_makes_every_statement_a_lower_bound() {
    let query = r#""main" { some func { some func } }"#;
    let case = case(TEST_INPUT_A, query, Some(1));
    let (staged, _one_read, _off, oracle) = runs(&case, Some(tight()));
    was_staged(&case, &staged);
    assert!(staged.cut, "`{query}`: {staged:?}");
    assert_eq!(
        within(&staged.rows, &oracle, false),
        None,
        "`{query}`: staged {staged:?} oracle {oracle:?}"
    );
    // One notice per statement; the two `some func` say the same text.
    for text in [r#"`"main"`"#, "`some func`"] {
        assert!(
            staged.notices.iter().any(|n| (n.contains("at least ")
                || n.contains("none found in "))
                && n.contains(text)),
            "`{query}`: {text} is a lower bound: {staged:?}"
        );
    }
}

/// (e) A WHOLE STAGE WITH NO ROWS ENDS THE CORE: no function `main` calls
/// calls `g`; the stage of `func` is whole and empty, every statement is
/// empty and whole, and the note names the line a core read at once names.
#[test]
fn a_whole_empty_stage_ends_the_core_with_the_one_read_note() {
    let query = r#""main" { func { "g" } }"#;
    let case = case(TEST_INPUT_A, query, None);
    let (staged, one_read, off, oracle) = runs(&case, Some(tight()));
    was_staged(&case, &staged);
    assert!(!staged.cut, "{staged:?}");
    assert!(staged.rows.values().all(|r| r.is_empty()), "{staged:?}");
    assert_eq!(
        within(&staged.rows, &oracle, true),
        None,
        "{staged:?} {oracle:?}"
    );
    assert_eq!(staged.rows, off.rows);
    let notes = |a: &Answer| -> Vec<String> {
        a.notices
            .iter()
            .filter(|n| !n.starts_with(&format!("{:?}", DiagnosticKind::Truncation)))
            .cloned()
            .collect()
    };
    assert!(!notes(&one_read).is_empty(), "{one_read:?}");
    assert_eq!(notes(&staged), notes(&one_read), "{staged:?} {one_read:?}");
}

/// (f) WITH THE SWITCH OFF NOTHING CHANGES: the worklist answers the cores
/// beyond the limits as before, whole and the oracle's here, and reads no
/// stage.
#[test]
fn with_the_switch_off_the_worklist_answers_as_before() {
    for (fixture, query, read_cap) in [
        (TEST_INPUT_A, r#""main" { func { "g" } }"#, None),
        (TEST_INPUT_A, r#""main" { func { "b" } }"#, None),
        (
            TEST_INPUT_ESCALATION,
            r#"mod("modx") { func { "lock" } }"#,
            None,
        ),
        (
            TEST_INPUT_ESCALATION,
            r#"mod("modx") { func { "lock" } }"#,
            Some(3),
        ),
    ] {
        let case = case(fixture, query, read_cap);
        let (_staged, _one_read, off, oracle) = runs(&case, Some(tight()));
        assert_eq!(off.compiled, 0, "`{query}`: {off:?}");
        assert_eq!(off.staged, 0, "`{query}`: {off:?}");
        assert_eq!(
            within(&off.rows, &oracle, !off.cut),
            None,
            "`{query}`: off {off:?} oracle {oracle:?}"
        );
    }
}

/// NOTHING IS LEFT TO THE WORKLIST (unit G1a, as units C3, X2 and X1
/// proved it for their shapes): every query of the corpus, run with the
/// switch on under one test and one level per read, so that every core of
/// two or more statements whose one read nests or binds anything is read in
/// stages, has every core of two or more statements compiled; a whole
/// answer equals the oracle's and a cut one lies within it, wherever the
/// oracle answers; and a query refused so is refused as under the default
/// budgets.
#[test]
fn no_core_is_left_to_the_worklist_even_when_every_core_is_staged() {
    use super::corpus::{ADVERSARIAL, CORPUS};
    use super::differential::{makes_a_layer, oracle_of_runs};
    let rt = tokio::runtime::Runtime::new().unwrap();
    let local = tokio::task::LocalSet::new();
    let mut findings = Vec::new();
    let mut staged = 0;
    local.block_on(&rt, async {
        for case in CORPUS.iter().chain(ADVERSARIAL.iter()) {
            let index = crate::test_util::get_shared_index(case.fixture).await;
            let run = run_with(
                index.clone(),
                case,
                TieOrder::AsWritten,
                true,
                Some(tight()),
            )
            .await;
            let answer = match run {
                Ok(answer) => answer,
                Err(e) => {
                    let one_read = run_with(index, case, TieOrder::AsWritten, true, None).await;
                    if one_read.as_ref().err().map(|o| o.to_string()) != Some(e.to_string()) {
                        findings.push(format!("{}: refused only when staged: {e}", case.query));
                    }
                    continue;
                }
            };
            staged += answer.staged;
            if answer.compiled != answer.cores {
                findings.push(format!(
                    "{}: a core was not compiled: {answer:?}",
                    case.query
                ));
            }
            let plain = reference_answer(case.fixture, case.query);
            let makes_layers =
                crate::parser::parse(case.query).is_ok_and(|ast| makes_a_layer(&ast));
            let oracle = match plain {
                Ok(o) => Some(o),
                Err(_) if makes_layers => oracle_of_runs(case, &[&Ok(answer.clone())]).ok(),
                Err(_) => None,
            };
            if let Some(oracle) = oracle {
                if let Some(d) = within(&answer.rows, &oracle_rows(&oracle), !answer.cut) {
                    findings.push(format!(
                        "{} (read cap {:?}): {} answer not the oracle's:\n{d}",
                        case.query,
                        case.read_cap,
                        if answer.cut { "a cut" } else { "a whole" }
                    ));
                }
            }
        }
    });
    assert!(staged > 0, "no core was staged");
    assert!(findings.is_empty(), "{}", findings.join("\n"));
}
