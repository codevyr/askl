//! A CORE TOO BIG FOR ONE READ IS READ IN STAGES FROM ITS WHOLE STATEMENTS
//! (unit G1a, `14-to-d1-plan.md` §3.1).  A core whose one read would hold more than K tests or nest more than D
//! levels is read statement by statement from what is already known: each
//! round reads every statement next to a whole one by itself, bound by its
//! whole neighbours; a whole stage is handed on as ids, a cut one as a
//! test (every statement of the core then a lower bound); once every
//! statement is whole or handed on, the core is read once as any other.
//!
//! Each query here is held to the oracle: a whole staged answer equals it
//! (and the one-read answer of the default budgets, where that is whole), a cut one lies within it and says "at least N"
//! on every statement of the core.

use super::corpus::Case;
use super::differential::{oracle_rows, run_with, within, Answer, Rows};
use super::reference_answer;
use crate::diagnostic::DiagnosticKind;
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

/// The query run under `budgets`, under the default budgets, and the
/// oracle's rows.
fn runs(case: &Case, budgets: Option<Budgets>) -> (Answer, Answer, Rows) {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&rt, async {
        let oracle = oracle_rows(&reference_answer(case.fixture, case.query).unwrap());
        let index = || crate::test_util::get_shared_index(case.fixture);
        let staged = run_with(index().await, case, budgets).await.unwrap();
        let one_read = run_with(index().await, case, None).await.unwrap();
        (staged, one_read, oracle)
    })
}

/// The query's core was read in stages, and every core was compiled.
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

/// A whole staged answer: the oracle's, whole.
fn whole_and_exact(case: &Case, budgets: Option<Budgets>) -> Answer {
    let (staged, _one_read, oracle) = runs(case, budgets);
    was_staged(case, &staged);
    assert!(!staged.cut, "`{}`: {staged:?}", case.query);
    assert_eq!(
        within(&staged.rows, &oracle, true),
        None,
        "`{}`: staged {staged:?} oracle {oracle:?}",
        case.query
    );
    staged
}

/// (a) THE CORPUS'S ONE STOP (`all_tests::a_query_at_the_nesting_limit_runs`:
/// 32 unnamed levels between `"a"` and `"b"`, 63 tests in one read) is read
/// in stages: nothing lies 32 calls below `a`, a stage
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
/// names, past D = 8 (unit D8; it was past D = 16 when written).  Every
/// stage is whole, so the answer is whole and exact: the oracle's.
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

/// `"caller" { func { … { "rec" } } }` with `levels` unnamed levels.
fn caller_chain(levels: usize) -> &'static str {
    Box::leak(
        format!(
            "\"caller\" {{{} \"rec\" {}",
            " func {".repeat(levels),
            "}".repeat(levels + 1)
        )
        .into_boxed_str(),
    )
}

/// ONE READ NESTS AT MOST EIGHT LEVELS OF TESTS (unit D8): a run of 9
/// unnamed levels between two names is read in stages under the default
/// budgets, and its answer is whole and equals the oracle's and the one
/// read's (placed as before, with D = 16).  The
/// line to the far name is a test too: a run of 7 unnamed levels nests 8
/// and is one read, a run of 8 nests 9 and is staged.
#[test]
fn a_run_of_nine_unnamed_levels_is_read_in_stages_as_one_read_answers() {
    let fixture = crate::test_util::TEST_INPUT_RECURSIVE_MULTI_INSTANCE;
    let sixteen = Budgets {
        depth: 16,
        ..Budgets::default()
    };
    for (levels, staged_by_default) in [(7, false), (8, true), (9, true)] {
        let query = caller_chain(levels);
        let case = case(fixture, query, None);
        let (default, one_read, oracle) = runs(&case, None);
        assert_eq!(
            default.staged >= 1,
            staged_by_default,
            "{levels} levels: {default:?}"
        );
        assert_eq!(default.compiled, default.cores, "{default:?}");
        let rt = tokio::runtime::Runtime::new().unwrap();
        let local = tokio::task::LocalSet::new();
        let at_sixteen = local.block_on(&rt, async {
            let index = crate::test_util::get_shared_index(fixture).await;
            run_with(index, &case, Some(sixteen)).await.unwrap()
        });
        assert_eq!(at_sixteen.staged, 0, "one read at D = 16: {at_sixteen:?}");
        for (what, a) in [
            ("default", &default),
            ("default again", &one_read),
            ("D = 16", &at_sixteen),
        ] {
            assert!(!a.cut, "{levels} levels, {what}: {a:?}");
            assert_eq!(
                within(&a.rows, &oracle, true),
                None,
                "{levels} levels, {what}: {a:?} oracle {oracle:?}"
            );
        }
        assert!(!default.rows.is_empty(), "{default:?}");
        assert_eq!(default.rows, at_sixteen.rows, "{levels} levels");
        assert_eq!(default.notices, at_sixteen.notices, "{levels} levels");
    }
}

/// D COUNTS TESTS, NOT STATEMENTS (unit D8): a chain of 12 named
/// statements (`rec` calls itself), each read whole by itself, is not
/// staged under the default budgets; its answer is whole and the oracle's.
#[test]
fn a_chain_of_twelve_named_statements_is_not_staged() {
    let query: &'static str = Box::leak(
        format!("{}{}", "\"rec\" { ".repeat(11) + "\"rec\" ", "}".repeat(11)).into_boxed_str(),
    );
    let case = case(
        crate::test_util::TEST_INPUT_RECURSIVE_MULTI_INSTANCE,
        query,
        None,
    );
    let (default, _one_read, oracle) = runs(&case, None);
    assert_eq!(default.staged, 0, "`{query}`: {default:?}");
    assert_eq!(default.compiled, default.cores, "`{query}`: {default:?}");
    assert!(default.cores >= 1, "`{query}`: {default:?}");
    assert!(!default.cut, "`{query}`: {default:?}");
    assert!(!default.rows.is_empty(), "`{query}`: {default:?}");
    assert_eq!(
        within(&default.rows, &oracle, true),
        None,
        "`{query}`: {default:?} oracle {oracle:?}"
    );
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
/// read in stages answer as the oracle and the one read of the default
/// budgets.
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
        let (staged, one_read, oracle) = runs(&case, Some(tight()));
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
    }
}

/// A CONTAINER'S KEPT PLACES STAND FOR ITS WHOLE THING WHEN A LATER READ IS
/// DRIVEN FROM THEM (unit W1, point 4).  Each core is read in stages under
/// the tightest budgets: the container is read with one child, and keeps
/// the place that holds it (lwmod: lw_read.c for lw_check); the next read
/// is bound by that kept place and reaches the other child (lw_b, held in
/// lw_two_b.c) only through the module's other place, read through its
/// symbol at read time.  Whole, and the oracle's: the module keeps both
/// places, each the witness of one line.
#[test]
fn a_container_read_in_stages_is_followed_from_its_whole_thing() {
    for query in [
        r#"mod { has func("lw_check") ; has func { "lw_b" } }"#,
        r#"mod("lwmod") { has func("lw_check") ; has func { "lw_b" } }"#,
        r#"dir { has func("lw_check") ; has func { "lw_a" } }"#,
        r#"dir("/law/core") { has func("lw_deep") ; has func { "lw_a" } }"#,
    ] {
        let case = case(crate::test_util::TEST_INPUT_ADVERSARIAL_CASES, query, None);
        let staged = whole_and_exact(&case, Some(tight()));
        assert!(
            !staged.rows.values().any(|r| r.is_empty()),
            "`{query}`: {staged:?}"
        );
    }
}

/// (d) A STAGE CUT BY A SMALL READ CAP, AND STILL CUT READ WITH ITS
/// NEIGHBOURS (the cap is one SYMBOL, unit U2: the read cap counts symbols,
/// so the case needs a stage of more than one symbol at each level; the
/// fixture with `rec`, one symbol defined three times, is whole there):
/// `some func` next to the file /lib/users.c is read and cut (its sixteen
/// functions); read with the statement beyond it (unit G1b) what they call
/// is two symbols, `kfree` and `mutex_lock`, cut again, and no larger ring
/// exists.  Both are handed on cut with what the ring kept.  Every statement
/// of the core says "at least N" (or "none found"), and every row shown is
/// the oracle's.
#[test]
fn a_cut_stage_makes_every_statement_a_lower_bound() {
    let query = r#"file("/lib/users.c") { some func { some func } }"#;
    let case = case(
        crate::test_util::TEST_INPUT_ADVERSARIAL_CASES,
        query,
        Some(1),
    );
    let (staged, _one_read, oracle) = runs(&case, Some(tight()));
    was_staged(&case, &staged);
    assert!(staged.cut, "`{query}`: {staged:?}");
    assert_eq!(
        within(&staged.rows, &oracle, false),
        None,
        "`{query}`: staged {staged:?} oracle {oracle:?}"
    );
    // One notice per statement; the two `some func` say their own counts.
    for text in [r#"`file("/lib/users.c")`"#, "`some func`"] {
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
    let (staged, one_read, oracle) = runs(&case, Some(tight()));
    was_staged(&case, &staged);
    assert!(!staged.cut, "{staged:?}");
    assert!(staged.rows.values().all(|r| r.is_empty()), "{staged:?}");
    assert_eq!(
        within(&staged.rows, &oracle, true),
        None,
        "{staged:?} {oracle:?}"
    );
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

/// EVERY CORE IS COMPILED EVEN WHEN EVERY CORE IS STAGED (unit G1a, as
/// units C3, X2 and X1 proved it for their shapes): every query of the
/// corpus, run under one test and one level per read, so that every core of
/// two or more statements whose one read nests or binds anything is read in
/// stages, has every core of two or more statements compiled; a whole
/// answer equals the oracle's and a cut one lies within it, wherever the
/// oracle answers; and a query refused so is refused as under the default
/// budgets.
#[test]
fn every_core_is_compiled_even_when_every_core_is_staged() {
    use super::corpus::{ADVERSARIAL, CORPUS};
    use super::differential::{makes_a_layer, oracle_of_run};
    let rt = tokio::runtime::Runtime::new().unwrap();
    let local = tokio::task::LocalSet::new();
    let mut findings = Vec::new();
    let mut staged = 0;
    local.block_on(&rt, async {
        for case in CORPUS.iter().chain(ADVERSARIAL.iter()) {
            let index = crate::test_util::get_shared_index(case.fixture).await;
            let run = run_with(index.clone(), case, Some(tight())).await;
            let answer = match run {
                Ok(answer) => answer,
                Err(e) => {
                    let one_read = run_with(index, case, None).await;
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
                Err(_) if makes_layers => oracle_of_run(case, &Ok(answer.clone())).ok(),
                Err(_) => None,
            };
            if let Some(oracle) = oracle {
                let found = within(&answer.rows, &oracle_rows(&oracle), !answer.cut);
                if let Some(d) = super::agreement::unless_known(case.query, found) {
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

// ---- a cut stage is read with its neighbours (unit G1b) ----------------

/// How many rings and stage reads the stagings of a run read, under one test and one level a read at `read_cap`, with its answer.
fn rings_of(
    fixture: &str,
    query: &str,
    read_cap: Option<usize>,
) -> (usize, usize, crate::execution_context::ExecutionContext) {
    use crate::statement::staged::StageRound;
    let (_res, ctx, _trace) = crate::test_util::run_query_with_tests_and_depth_traced(
        fixture,
        query,
        Some((1, 1)),
        read_cap,
    );
    let rounds = ctx.compiled.stagings.iter().flat_map(|s| s.rounds.iter());
    let rings = rounds
        .clone()
        .filter(|r| matches!(r, StageRound::Ring(_)))
        .count();
    let reads = rounds
        .map(|r| match r {
            StageRound::Read(reads) => reads.len(),
            StageRound::Ring(_) => 1,
            StageRound::Hand(_) => 0,
        })
        .sum();
    (rings, reads, ctx)
}

/// (a) A CUT STAGE IS READ WITH ITS NEIGHBOURS: `main` calls two functions,
/// the read cap is one, so `some func` next to `"main"`, read by itself, is
/// cut; read with the statement beyond it (only `a` calls anything, `b`),
/// one row each: the ring is whole, every statement of it is whole, and the
/// answer is the oracle's, whole, as one read of the core answers it.
#[test]
fn a_cut_stage_is_read_with_the_statement_beyond_it() {
    let query = r#""main" { some func { some func } }"#;
    let case = case(TEST_INPUT_A, query, Some(1));
    let (staged, one_read, oracle) = runs(&case, Some(tight()));
    was_staged(&case, &staged);
    assert!(!one_read.cut, "`{query}`: {one_read:?}");
    assert!(!staged.cut, "`{query}`: {staged:?}");
    assert_eq!(
        within(&staged.rows, &oracle, true),
        None,
        "`{query}`: staged {staged:?} oracle {oracle:?}"
    );
    assert_eq!(staged.rows, one_read.rows, "{staged:?} {one_read:?}");
    assert_eq!(staged.notices, one_read.notices, "{staged:?} {one_read:?}");
    let (rings, _, _) = rings_of(TEST_INPUT_A, query, Some(1));
    assert_eq!(rings, 1, "one ring made it whole");
}

/// (b) THE CORPUS QUERIES THAT G1a LEFT "AT LEAST N" STAGED although one
/// read answers them whole: under one test and one level a read, at read
/// caps 2 and 8 (what unit A5 runs every query at: no probe cap of its
/// own), each is answered whole and equal to the oracle and to the one
/// read.
#[test]
fn the_corpus_queries_cut_by_their_stages_are_whole_with_rings() {
    use crate::test_util::{TEST_INPUT_ADVERSARIAL_CASES, TEST_INPUT_MODULES};
    for (fixture, query, read_cap) in [
        (
            TEST_INPUT_MODULES,
            r#"g"test.*" { g"test.*" { "test.b" } }"#,
            2,
        ),
        (
            TEST_INPUT_MODULES,
            r#"all where g"test.*" { g"test.*" { "test.b" } }"#,
            2,
        ),
        (
            TEST_INPUT_ADVERSARIAL_CASES,
            r#"dir("/mm") { has func { func { func { "kfree" } } } }"#,
            2,
        ),
        (
            TEST_INPUT_ADVERSARIAL_CASES,
            r#"dir("/mm") { has func { func { func { "kfree" } } } }"#,
            8,
        ),
    ] {
        let case = case(fixture, query, Some(read_cap));
        let (staged, one_read, oracle) = runs(&case, Some(tight()));
        was_staged(&case, &staged);
        assert!(!one_read.cut, "`{query}` cap {read_cap}: {one_read:?}");
        assert!(!staged.cut, "`{query}` cap {read_cap}: {staged:?}");
        assert_eq!(
            super::agreement::unless_known(query, within(&staged.rows, &oracle, true)),
            None,
            "`{query}` cap {read_cap}: staged {staged:?} oracle {oracle:?}"
        );
        assert_eq!(staged.rows, one_read.rows, "`{query}` cap {read_cap}");
    }
}

/// (c) A RING PAST THE LIMITS OF ONE READ IS NOT READ: `some func` next to
/// `"main"` is cut at read cap one, and the ring around it would hold its
/// 30 unread children, 61 tests in one read, past K = 48.  It is handed on
/// cut, as unit G1a hands it, and every statement of the core says "at
/// least N" (or "none found"); every row shown is the oracle's.
#[test]
fn a_ring_past_the_limits_of_one_read_is_not_read() {
    let query: &'static str = Box::leak(
        format!(
            "\"main\" {{ some func {{ {} }} }}",
            vec!["some func"; 30].join("; ")
        )
        .into_boxed_str(),
    );
    let case = case(TEST_INPUT_A, query, Some(1));
    let (staged, _one_read, oracle) = runs(&case, None);
    was_staged(&case, &staged);
    assert!(staged.cut, "{staged:?}");
    assert_eq!(
        within(&staged.rows, &oracle, false),
        None,
        "staged {staged:?} oracle {oracle:?}"
    );
    let lower_bounds = staged
        .notices
        .iter()
        .filter(|n| n.contains("at least ") || n.contains("none found in "))
        .count();
    assert!(lower_bounds >= 2, "{staged:?}");
    for text in [r#"`"main"`"#, "`some func`"] {
        assert!(
            staged.notices.iter().any(|n| (n.contains("at least ")
                || n.contains("none found in "))
                && n.contains(text)),
            "{text} is a lower bound: {staged:?}"
        );
    }
    let (_res, ctx, _trace) =
        crate::test_util::run_query_with_tests_and_depth_traced(TEST_INPUT_A, query, None, Some(1));
    assert_eq!(ctx.compiled.stagings.len(), 1);
    assert!(
        !ctx.compiled.stagings[0]
            .rounds
            .iter()
            .any(|r| matches!(r, crate::statement::staged::StageRound::Ring(_))),
        "no ring is read: {:?}",
        ctx.compiled.stagings
    );
}

/// (d) A CORE THAT STAGES ANSWER WHOLE READS NO RING: the reads it issues
/// are the stage reads unit G1a issued (counted before this unit), none
/// more.
#[test]
fn a_core_its_stages_answer_whole_reads_no_ring() {
    for (fixture, query, stage_reads) in [
        (TEST_INPUT_A, r#""main" { func { "b" } }"#, 1),
        (TEST_INPUT_A, r#""main" { func { some func } }"#, 2),
        (TEST_INPUT_A, r#"func { "b"; "a" }"#, 1),
        (
            TEST_INPUT_ESCALATION,
            r#"mod("modx") { func { "lock" } }"#,
            1,
        ),
    ] {
        let (rings, reads, ctx) = rings_of(fixture, query, None);
        assert_eq!(ctx.compiled.stagings.len(), 1, "`{query}`");
        assert_eq!(rings, 0, "`{query}`");
        assert_eq!(reads, stage_reads, "`{query}`");
        assert_eq!(ctx.compiled.stage_reads, stage_reads, "`{query}`");
    }
}

// ---- a read that covers its core is not read again (unit U3) ------------

/// How many compiled reads (the core's one read, the pass back) and stage
/// reads a run under one test and one level a read at `read_cap` sent, with
/// its context.
fn reads_sent(
    fixture: &str,
    query: &str,
    read_cap: Option<usize>,
) -> (usize, usize, crate::execution_context::ExecutionContext) {
    use index::db_diesel::sql_trace::Step;
    let (_res, ctx, trace) = crate::test_util::run_query_with_tests_and_depth_traced(
        fixture,
        query,
        Some((1, 1)),
        read_cap,
    );
    let sent = |is: fn(&Step) -> bool| {
        trace
            .records()
            .iter()
            .filter(|r| r.issuer.is_some_and(|i| is(&i.step)))
            .count()
    };
    (
        sent(|s| matches!(s, Step::Compiled(_))),
        sent(|s| matches!(s, Step::Stage(_))),
        ctx,
    )
}

/// (a) A WHOLE, EMPTY STAGE THAT COVERS ITS CORE IS NOT READ AGAIN: in
/// `"main" { func { "g" } }` the stage of `func` is bound by both names, every
/// other statement of the core, by every line of it; it is whole and empty.
/// The core's rows are that stage's (none), and no pass back is read: one
/// stage read, no compiled read; the answer and its notices are the one
/// read's.
#[test]
fn a_whole_empty_stage_that_covers_its_core_is_not_read_again() {
    let query = r#""main" { func { "g" } }"#;
    let (compiled, stages, ctx) = reads_sent(TEST_INPUT_A, query, None);
    assert_eq!(stages, 1, "one stage read");
    assert_eq!(compiled, 0, "no pass back after the covering stage");
    assert_eq!(ctx.compiled.cores.len(), 1, "the core is still compiled");
    let case = case(TEST_INPUT_A, query, None);
    let (staged, one_read, oracle) = runs(&case, Some(tight()));
    was_staged(&case, &staged);
    assert!(!staged.cut, "{staged:?}");
    assert_eq!(staged.rows, one_read.rows, "{staged:?} {one_read:?}");
    assert_eq!(staged.notices, one_read.notices, "{staged:?} {one_read:?}");
    assert_eq!(within(&staged.rows, &oracle, true), None, "{staged:?}");
}

/// (b) A CUT READ THAT COVERS ITS CORE IS READ AGAIN: in
/// `file("/lib/users.c") { some func { some func } }` at a read cap of one
/// symbol (unit U2; `"caller" { some func { some func } }` over `rec`, one
/// symbol defined three times, is whole there) the ring around the first
/// `some func` binds the file and both `some func`, the whole core, and is
/// cut (the leaf past the cap).  Its statements are handed on, and the pass back
/// is still read: it binds every statement as ids and walks nothing, a
/// different read, which may keep fewer rows (those toward the root of a
/// statement cut at the read cap) or more of a whole statement (when its
/// walk out was cut short).  One ring, one compiled read.
#[test]
fn a_cut_read_that_covers_its_core_is_read_again() {
    use crate::statement::staged::StageRound;
    let query = r#"file("/lib/users.c") { some func { some func } }"#;
    let fixture = crate::test_util::TEST_INPUT_ADVERSARIAL_CASES;
    let (compiled, _stages, ctx) = reads_sent(fixture, query, Some(1));
    let rounds: Vec<&StageRound> = ctx
        .compiled
        .stagings
        .iter()
        .flat_map(|s| s.rounds.iter())
        .collect();
    let ring = rounds
        .iter()
        .find_map(|r| match r {
            StageRound::Ring(ring) => Some(ring),
            _ => None,
        })
        .expect("a ring is read");
    assert!(
        ring.kept.iter().any(|k| k.lower_bound),
        "the ring is cut: {ring:?}"
    );
    assert_eq!(
        ring.kept.len() + 1,
        ctx.compiled.stagings[0].statements.len(),
        "the ring's pending statements and the file are the whole core"
    );
    assert!(
        matches!(rounds.last(), Some(StageRound::Hand(_))),
        "the ring's statements are handed on: {rounds:?}"
    );
    assert_eq!(compiled, 1, "the pass back is read");
}
