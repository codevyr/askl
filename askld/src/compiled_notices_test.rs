//! THE NOTICES OF A COMPILED CORE (unit A4c): with the switch of unit A4 on,
//! a compiled core pays neither the refinement probes nor the own reads of
//! its statements (phase R), and what those reads said is said from wave 0
//! (`statement::compiled::own_words_matched`, `Command::own_read_notices`).
//! Every notice kind a user sees is pinned here with the switch on, by
//! comparing it with the worklist (the switch off) on a query whose core the
//! compiler takes:
//!
//! - SAME: the notice is said with the switch on as with it off.
//! - REWORDED: "too many results" of a cut statement becomes "at least N".
//! - SAID FOR AN EMPTY CORE (units A5b, A5c): the notes the worklist's
//!   notifications say when a neighbour empties a statement, on the line
//!   the compiled read's facts name (`statement::compiled::emptiness_note`).

use crate::diagnostic::{Diagnostic, DiagnosticKind};
use crate::test_util::{
    run_query_with_executor, run_query_with_tests_and_depth_traced, run_query_with_walk_budgets,
    TEST_INPUT_A, TEST_INPUT_ESCALATION, TEST_INPUT_HIDDEN_CHILDREN, TEST_INPUT_MODULES,
    TEST_INPUT_REFERENCE_ROLES, TEST_INPUT_ROLE_WORDS, TEST_INPUT_SLOT_CHAIN, VERB_TEST,
};

/// What a user sees of one warning: its kind, its words, what it offers.
fn seen(w: &Diagnostic) -> (String, String, Vec<String>, bool) {
    (
        format!("{:?}", w.kind),
        w.to_string(),
        w.suggestions.clone(),
        w.name_exists,
    )
}

struct Run {
    warnings: Vec<(String, String, Vec<String>, bool)>,
    compiled: usize,
}

fn run(fixture: &str, query: &str, on: bool, read_cap: Option<usize>) -> Run {
    let (res, ctx) = run_query_with_executor(fixture, query, on, read_cap);
    Run {
        warnings: res.warnings.iter().map(seen).collect(),
        compiled: ctx.compiled.cores.len(),
    }
}

/// The query's core is compiled with the switch on, and every warning is
/// the worklist's.
fn same(fixture: &str, query: &str, read_cap: Option<usize>) -> Vec<String> {
    let on = run(fixture, query, true, read_cap);
    let off = run(fixture, query, false, read_cap);
    assert!(on.compiled > 0, "`{query}`: no core was compiled");
    assert_eq!(on.warnings, off.warnings, "`{query}`");
    on.warnings.into_iter().map(|w| w.1).collect()
}

/// The worklist's warnings that the compiled core does not say, and what
/// the compiled core says alone.
fn differs(fixture: &str, query: &str, read_cap: Option<usize>) -> (Vec<String>, Vec<String>) {
    let on = run(fixture, query, true, read_cap);
    let off = run(fixture, query, false, read_cap);
    assert!(on.compiled > 0, "`{query}`: no core was compiled");
    let only = |a: &Run, b: &Run| -> Vec<String> {
        a.warnings
            .iter()
            .filter(|w| !b.warnings.contains(w))
            .map(|w| w.1.clone())
            .collect()
    };
    (only(&off, &on), only(&on, &off))
}

/// "Matched no symbols", said of a statement of a compiled core from its
/// wave-0 probe (its own read is not made), at the root and below it.
#[test]
fn a_no_match_of_a_compiled_statement_is_said_from_its_probe() {
    assert_eq!(
        same(TEST_INPUT_A, r#""main" { "asdfasdf" }"#, None),
        vec![r#"`"asdfasdf"` matched no symbols"#]
    );
    assert_eq!(
        same(TEST_INPUT_A, r#""asdfasdf" { "main" }"#, None),
        vec![r#"`"asdfasdf"` matched no symbols"#]
    );
}

/// What a no-match offers (did you mean, the name exists as another type)
/// is worked out from the no-match after the statements ran, as without the
/// switch.
#[test]
fn what_a_no_match_offers_is_the_same() {
    for q in [
        r#""tar" { func("config.Debug") }"#,
        r#"func("config.Debug") { "tar" }"#,
    ] {
        let on = run(VERB_TEST, q, true, None);
        assert!(on.compiled > 0, "`{q}`");
        let offered: Vec<&Vec<String>> = on
            .warnings
            .iter()
            .filter(|w| w.0 == format!("{:?}", DiagnosticKind::NoMatch))
            .map(|w| &w.2)
            .collect();
        assert_eq!(
            offered,
            vec![&vec![r#"data("config.Debug")"#.to_string()]],
            "`{q}`"
        );
        same(VERB_TEST, q, None);
    }
}

/// The hiding notices (7 to 10) read final selections and the statements'
/// words, not their own reads: the same with the switch on.
#[test]
fn the_hiding_notices_are_the_same() {
    for q in [
        // 7: an answer hiding emptied names the hiding.
        r#"context hide("b"); "c" { "b" }"#,
        r#""c" { context hide("b"); "b" }"#,
        // 8: an `unhide` that reaches nothing.
        r#""c" unhide("b") { "b" }"#,
        // 9: a `hide` that cannot matter on its statement.
        r#""c" hide(package("other")) { "b" }"#,
        // 7 at an optional statement, and 10: a general child lists what a
        // named sibling hides below.
        r#""c" { "b" { context hide("d") }; { { } } }"#,
    ] {
        let said = same(TEST_INPUT_MODULES, q, None);
        assert!(!said.is_empty(), "`{q}`: the notice is said");
    }
}

/// An optional statement below a compiled core is derived from what the core
/// kept, by the worklist, and says what it left out (the folded notice).
#[test]
fn a_listing_below_a_compiled_core_says_what_it_left_out() {
    let said = same(
        TEST_INPUT_HIDDEN_CHILDREN,
        r#"mod("genmod") { "GEN" { } }"#,
        None,
    );
    assert_eq!(
        said,
        vec![
            "`{ }` leaves out 12 folded (macro-generated) symbols: `hid_1`, `hid_10`, \
             `hid_11` and 9 more. Add `unnest` to list them, or name one"
        ]
    );
}

/// What a role word passed over (notice 3) is read from what a probe
/// resolved an end of the edge to without the word: a core with such an
/// edge keeps its refinement probes (`TreePlan::not_refined`).
#[test]
fn what_a_role_word_passed_over_is_the_same() {
    assert_eq!(
        same(
            TEST_INPUT_ROLE_WORDS,
            r#""user_of_m" { refs { calls "twin" } }"#,
            Some(2)
        ),
        vec![
            "`calls` passed over at least 1 symbols matching `\"twin\"` that it names without \
             stating a role: `twin`. Whether it calls them is not known; `refs \"twin\"` in its \
             place lists them"
        ]
    );
}

/// A cut statement of a compiled core says "at least N" where the worklist
/// said "too many results".
#[test]
fn a_cut_compiled_statement_says_at_least() {
    let (gone, new) = differs(TEST_INPUT_ESCALATION, r#"mod("modx") { g"in_*" }"#, Some(2));
    assert!(
        gone.iter().all(|w| w.contains("too many results")),
        "{gone:?}"
    );
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(new[0].contains(r#"at least 3 in `g"in_*"`"#), "{new:?}");
}

/// What a statement's notes of a neighbour that empties it say, for a core
/// of two statements (unit A5b): the worklist's words, on the same
/// statement, from what is known without a read: wave 0 says both
/// statements matched symbols, the compiled read kept no row of either and
/// was not cut, and the core has one line.
#[test]
fn a_neighbour_that_empties_a_two_statement_core_is_named() {
    for (fixture, q, note) in [
        (
            TEST_INPUT_A,
            r#""a" { "e" }"#,
            r#"`"e"` matched symbols, but none of them relate to `"a"`"#,
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#""noisy" { calls "maybe" }"#,
            r#"`calls "maybe"` matched symbols, but none of them relate to `"noisy"`"#,
        ),
        (
            TEST_INPUT_ESCALATION,
            r#"mod("modx") { "out_1" }"#,
            r#"`"out_1"` matched symbols, but none of them relate to `mod("modx")`"#,
        ),
        (
            TEST_INPUT_ESCALATION,
            r#"mod("modx") { some "out_1" }"#,
            r#"`some "out_1"` matched symbols, but none of them relate to `mod("modx")`"#,
        ),
    ] {
        let said = same(fixture, q, None);
        let notes: Vec<&String> = said.iter().filter(|w| w.contains("none of them")).collect();
        assert_eq!(notes, vec![note], "`{q}`");
    }
}

/// A failed `some` of a compiled core of two statements says why, as the
/// worklist does (unit L4b): the `some` statement's rows are the parent's
/// relatives, none was kept, and the parent matched symbols.
#[test]
fn a_failed_some_of_a_compiled_core_says_why() {
    for (fixture, q, own, parent) in [
        (TEST_INPUT_A, r#""g" { some func }"#, "some func", r#""g""#),
        (
            TEST_INPUT_REFERENCE_ROLES,
            r#""caller" { some has func }"#,
            "some has func",
            r#""caller""#,
        ),
    ] {
        assert_eq!(
            same(fixture, q, None),
            vec![format!(
                "`{own}` found nothing that relates to `{parent}`, so `{parent}` is left out"
            )],
            "`{q}`"
        );
    }
}

/// The note is said once, naming both statements, whatever the read cap.
#[test]
fn the_note_of_a_compiled_core_is_said_once_by_name() {
    for cap in [None, Some(5), Some(1000)] {
        let on = run(TEST_INPUT_A, r#""a" { "e" }"#, true, cap);
        assert!(on.compiled > 0, "cap {cap:?}");
        let notes: Vec<&String> = on
            .warnings
            .iter()
            .map(|w| &w.1)
            .filter(|w| w.contains("matched symbols, but none of them"))
            .collect();
        assert_eq!(notes.len(), 1, "cap {cap:?}: {notes:?}");
        assert!(
            notes[0].contains(r#"`"a"`"#) && notes[0].contains(r#"`"e"`"#),
            "{notes:?}"
        );
    }
}

/// A core the compiled read emptied only because a walk was cut says "at
/// least 0" of each statement and no note: what was not read may relate.
#[test]
fn a_core_emptied_by_a_cut_walk_says_at_least_and_no_note() {
    let q = r#"mod("modx") { g"out_*" }"#;
    // Whole, the note is due (the worklist says it, and so does the
    // compiled core).
    assert_eq!(
        same(TEST_INPUT_ESCALATION, q, None),
        vec![r#"`g"out_*"` matched symbols, but none of them relate to `mod("modx")`"#]
    );
    let (res, ctx) = run_query_with_walk_budgets(TEST_INPUT_ESCALATION, q, true, (3, 6));
    assert_eq!(ctx.compiled.cores.len(), 1);
    assert!(
        ctx.compiled.cores[0]
            .kept
            .iter()
            .all(|k| k.rows == 0 && k.lower_bound),
        "{:?}",
        ctx.compiled.cores[0].kept
    );
    let said: Vec<String> = res.warnings.iter().map(|w| w.to_string()).collect();
    assert!(said.iter().all(|w| !w.contains("none of them")), "{said:?}");
    assert_eq!(
        said.iter()
            .filter(|w| w.starts_with("none found in "))
            .count(),
        2,
        "{said:?}"
    );
}

/// SAID for a core of three or more statements (unit A5c): the read
/// returns, when the root kept no row, what tells which line emptied the
/// core, and the note names it, on the far end of that line
/// (`statement::compiled::emptiness_note`).  Where the worklist names the
/// same line from its other end, both notes are true (class (ii) of A5c).
/// `func { "nonexistent" ; "b" }`: the compiled core says only the
/// no-match, not the worklist's "`"b"` matched no symbols".
#[test]
fn the_notes_of_a_larger_core_are_said() {
    for (q, worklist, compiled) in [
        (
            r#""a" { {"a"} }"#,
            r#"`{"a"}` matched symbols, but none of them also relate to `"a"`"#,
            r#"`"a"` matched symbols, but none of them relate to `{"a"}`"#,
        ),
        (
            r#"func { "b" ; "e" }"#,
            r#"`func` matched symbols, but none of them also relate to `"e"`"#,
            r#"`"e"` matched symbols, but none of them relate to `func`"#,
        ),
    ] {
        let (only_off, only_on) = differs(TEST_INPUT_A, q, None);
        assert_eq!(only_off, vec![worklist.to_string()], "`{q}`");
        assert_eq!(only_on, vec![compiled.to_string()], "`{q}`");
    }
    // The worklist says "`"b"` matched no symbols" here at probe cap 0
    // (`b` does match; its sibling emptied it); the compiled core, at every
    // cap, says only the no-match of `"nonexistent"`.
    let on = run(
        TEST_INPUT_A,
        r#"func { "nonexistent" ; "b" }"#,
        true,
        Some(0),
    );
    assert!(on.compiled > 0);
    assert_eq!(
        on.warnings.iter().map(|w| w.1.clone()).collect::<Vec<_>>(),
        vec![r#"`"nonexistent"` matched no symbols"#]
    );
}

/// The chain of `some func` levels below a slot (`TEST_INPUT_SLOT_CHAIN`):
/// the answer lists `top`, the `a` chain and `bottom`, and passes `slot`
/// over, whose `h1` leads to `bottom` by a chain as long.
const SLOT_CHAIN: &str =
    r#""top" { some func { some func { some func { some func { "bottom" } } } } }"#;

/// What [`SLOT_CHAIN`] says, staged, in one read, and by the worklist.
const SLOT_CHAIN_SAYS: &str = "`func` passed over 1 slot that `\"top\"` calls through: `slot`; \
     follow it: write `calls field` in place of this statement, and this statement, with \
     `holds`, in its braces";

fn issued_in(
    trace: &index::db_diesel::sql_trace::SqlTrace,
    step: impl Fn(index::db_diesel::sql_trace::Step) -> bool,
) -> usize {
    trace
        .records()
        .iter()
        .filter(|r| r.issuer.is_some_and(|i| step(i.step)))
        .count()
}

/// The statements the notices issued, by the SQL trace.
fn notice_reads(trace: &index::db_diesel::sql_trace::SqlTrace) -> usize {
    use index::db_diesel::sql_trace::Step;
    issued_in(trace, |s| s == Step::Notices)
}

/// One query at one test and one level a read (every core of two or more
/// statements read in stages, unit G1a), or at the default K and D: its
/// warnings, its node ids, how many cores were staged, and the trace.
fn staged(
    fixture: &str,
    query: &str,
    tests_and_depth: Option<(usize, usize)>,
    read_cap: Option<usize>,
) -> (
    Vec<String>,
    Vec<i64>,
    usize,
    index::db_diesel::sql_trace::SqlTrace,
) {
    let (res, ctx, trace) =
        run_query_with_tests_and_depth_traced(fixture, query, true, tests_and_depth, read_cap);
    let mut nodes: Vec<i64> = res.nodes.0.iter().map(|n| n.symbol_instance.id).collect();
    nodes.sort();
    (
        res.warnings.iter().map(|w| w.to_string()).collect(),
        nodes,
        ctx.compiled.stagings.len(),
        trace,
    )
}

/// LOOKING FOR A NOTICE COSTS LESS THAN THE ANSWER: what a listing passed
/// over below a slot (notice 6) asks whether what the slot holds would be
/// kept by the statements below the listing.  A statement there that a
/// whole stage read without the edge being asked about has every row it
/// can have through it already (`notices::rows_not_read_through`), as a
/// statement a refinement probe resolved has: the question is one read
/// against them, not a read of every level below from what the slot holds.
/// The staged chain says what the worklist and the one read say, in the
/// worklist's number of statements (33 before).
#[test]
fn a_staged_chain_looks_for_its_notices_in_what_its_stages_read() {
    let (said, nodes, stagings, trace) =
        staged(TEST_INPUT_SLOT_CHAIN, SLOT_CHAIN, Some((1, 1)), None);
    assert_eq!(stagings, 1, "the core is read in stages");
    assert_eq!(said, vec![SLOT_CHAIN_SAYS.to_string()]);
    let (one_read, one_read_nodes, _, _) = staged(TEST_INPUT_SLOT_CHAIN, SLOT_CHAIN, None, None);
    assert_eq!(one_read, said);
    assert_eq!(one_read_nodes, nodes);
    let worklist = run(TEST_INPUT_SLOT_CHAIN, SLOT_CHAIN, false, None);
    assert_eq!(
        worklist
            .warnings
            .iter()
            .map(|w| w.1.clone())
            .collect::<Vec<_>>(),
        said
    );
    assert_eq!(notice_reads(&trace), 23);
}

/// A STAGE THAT WAS THE CORE'S READ IS NOT READ AGAIN: the last pending
/// statement of a core read in stages, bound by all its neighbours, and they
/// every other statement of the core by every line of it -- what that stage
/// read kept of each statement lies on a full match of the whole core, and
/// is the core's rows.  The answer and the notices are the one read's.
#[test]
fn a_stage_that_was_the_cores_read_is_not_read_again() {
    use index::db_diesel::sql_trace::Step;
    for (fixture, query) in [
        (TEST_INPUT_SLOT_CHAIN, r#""a3" { some func { "bottom" } }"#),
        (TEST_INPUT_ROLE_WORDS, r#""multi" { func { "leaf" } }"#),
    ] {
        let (said, nodes, stagings, trace) = staged(fixture, query, Some((1, 1)), None);
        assert_eq!(stagings, 1, "`{query}` is read in stages");
        assert_eq!(
            issued_in(&trace, |s| matches!(s, Step::Stage(_))),
            1,
            "`{query}`"
        );
        assert_eq!(
            issued_in(&trace, |s| matches!(s, Step::Compiled(_))),
            0,
            "`{query}`: the stage was the core's read"
        );
        let (one_read, one_read_nodes, _, one) = staged(fixture, query, None, None);
        assert_eq!(issued_in(&one, |s| matches!(s, Step::Compiled(_))), 1);
        assert_eq!(said, one_read, "`{query}`");
        assert_eq!(nodes, one_read_nodes, "`{query}`");
    }
}

/// EVERY NOTICE A STAGED CORE SAYS IS THE ONE ITS ONE READ SAYS, word for
/// word, for the queries of the golden corpus that say what a word or a
/// listing passed over (the one read's are pinned by their golden files):
/// a cut listing, a listing below a slot with a named or an optional
/// statement below it, a `context` filter, a role word, a relation word, a
/// label.  At one test and one level a read every core of two or more
/// statements is staged.
///
/// AND EACH IS THE TEXT SAID BEFORE UNIT N2 (recorded from `38146514`, both
/// ways): a notice that takes what a compiled read found below a statement
/// in place of walking down the statements below says what the walk said.
/// The last case is a chain read from its bottom, the one N2 shortens.
#[test]
fn a_staged_core_says_every_notice_its_one_read_says() {
    let cases: &[(&str, &str, Option<usize>, &[&str])] = &[
        (TEST_INPUT_SLOT_CHAIN, SLOT_CHAIN, None, &[SLOT_CHAIN_SAYS]),
        (
            TEST_INPUT_SLOT_CHAIN,
            r#""top" { func }"#,
            None,
            &[
                r#"`func` passed over 1 slot that `"top"` calls through: `slot`; follow it: `"top" { calls field { holds func } }`"#,
            ],
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#""multi" { func }"#,
            None,
            &[
                r#"`func` passed over 4 slots that `"multi"` calls through: `slot_b`, `slot_c`, `slot_e` and 1 more; follow them: `"multi" { calls field { holds func } }`"#,
            ],
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#""multi" { func }"#,
            Some(1),
            &[
                r#"`func` passed over at least 1 slots that `"multi"` calls through: `slot_b`; follow them: `"multi" { calls field { holds func } }`"#,
            ],
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#""multi" { func }"#,
            Some(2),
            &[
                r#"`func` passed over at least 1 slots that `"multi"` calls through: `slot_b`; follow them: `"multi" { calls field { holds func } }`"#,
            ],
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#""multi" { func { "leaf" } }"#,
            None,
            &[
                r#"`func` passed over 1 slot that `"multi"` calls through: `slot_b`; follow it: `"multi" { calls field { holds func { "leaf" } } }`"#,
            ],
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#""multi" { some func { "leaf" } }"#,
            None,
            &[
                r#"`func` passed over 1 slot that `"multi"` calls through: `slot_b`; follow it: `"multi" { calls field { holds some func { "leaf" } } }`"#,
            ],
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#""multi" { func { func } }"#,
            None,
            &[
                r#"`func` passed over 4 slots that `"multi"` calls through: `slot_b`, `slot_c`, `slot_e` and 1 more; follow them: `"multi" { calls field { holds func { func } } }`"#,
            ],
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#"func { func { "leaf" } }"#,
            None,
            &[
                r#"`func` passed over 1 slot that `func` calls through: `slot_b`; follow it: `func { calls field { holds func { "leaf" } } }`"#,
            ],
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#"func "via" { context func }"#,
            None,
            &[
                r#"the filter a `context` line holds here passed over 1 slot that `func "via"` calls through: `slot`; follow it: `func "via" { context func; calls field { holds } }`"#,
            ],
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#""via" { calls func }"#,
            None,
            &[
                r#"`func` passed over 1 slot that `"via"` calls through: `slot`; follow it: `"via" { calls field { holds func } }`"#,
            ],
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#"context calls; "via" { field { func } }"#,
            None,
            &[
                r#"`calls` passed over 1 symbol matching `func` that `field` names without stating a role: `plain`. Whether it calls it is not known; `refs func` in its place lists it"#,
            ],
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#""caller" { calls }"#,
            None,
            &[
                r#"`calls` passed over 2 symbols that `"caller"` names without stating a role: `maybe`, `plain`. Whether it calls them is not known; `refs` in its place lists them"#,
            ],
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#""user_of_m" { refs { calls "twin" } }"#,
            Some(2),
            &[
                r#"`calls` passed over at least 1 symbols matching `"twin"` that it names without stating a role: `twin`. Whether it calls them is not known; `refs "twin"` in its place lists them"#,
            ],
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#""old_caller" { holds }"#,
            None,
            &[
                r#"`holds` related nothing: only a slot holds (a field, or an interface method), and `"old_caller"` selects none"#,
            ],
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#"@l "my_read"; "other" { holds #l }"#,
            None,
            &[
                r#"`holds #l` matched symbols, but none of them relate to `"other"`"#,
                r#"`holds` related nothing: only a slot holds (a field, or an interface method), and `"other"` selects none"#,
            ],
        ),
        (
            TEST_INPUT_SLOT_CHAIN,
            CHAIN_FROM_BOTTOM,
            None,
            &[CHAIN_FROM_BOTTOM_SAYS],
        ),
    ];
    for (fixture, query, cap, before) in cases {
        let (said, nodes, _, _) = staged(fixture, query, Some((1, 1)), *cap);
        let (one_read, one_read_nodes, _, _) = staged(fixture, query, None, *cap);
        assert!(!one_read.is_empty(), "`{query}` says something");
        assert_eq!(said, one_read, "`{query}` at read cap {cap:?}");
        assert_eq!(nodes, one_read_nodes, "`{query}` at read cap {cap:?}");
        assert_eq!(
            one_read,
            before.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            "`{query}` at read cap {cap:?}: the text said before unit N2"
        );
    }
}

/// The chain of [`SLOT_CHAIN`] under a statement that names nothing: the
/// core is read from `bottom`, its one start, up.
const CHAIN_FROM_BOTTOM: &str =
    r#"func { some func { some func { some func { some func { "bottom" } } } } }"#;

/// What [`CHAIN_FROM_BOTTOM`] says, staged, in one read, and by the
/// worklist.
const CHAIN_FROM_BOTTOM_SAYS: &str =
    "`func` passed over 1 slot that `func` calls through: `slot`; \
     follow it: write `calls field` in place of this statement, and this statement, with \
     `holds`, in its braces";

/// A CORE SAYS WHAT SURVIVES BELOW EACH STATEMENT (unit N2): a core read
/// from a root in the braces of a statement walked to it from its child,
/// and what the read found of it there is every row of it the statements
/// below keep, which no statement outside its braces narrowed.  The notice
/// of a slot passed over asks exactly that of what the slot holds: it takes
/// what the read found one level down and walks no further.  Read from
/// `bottom` up, [`CHAIN_FROM_BOTTOM`] asks its question with one read where
/// it walked down three levels: 18 statements where it issued 33, as many
/// as its stages issue (they found the same rows, unit N1), and it says
/// what it said.
///
/// [`SLOT_CHAIN`] is read from `top` down: the read walked to each level
/// from its parent, so what it found there is narrowed by `top`, and the
/// walk is made as before (33 in one read, 23 staged, as before).
#[test]
fn a_core_read_from_below_says_what_survives_below_each_statement() {
    let (said, nodes, stagings, trace) =
        staged(TEST_INPUT_SLOT_CHAIN, CHAIN_FROM_BOTTOM, None, None);
    assert_eq!(stagings, 0, "the core is one read");
    assert_eq!(said, vec![CHAIN_FROM_BOTTOM_SAYS.to_string()]);
    let worklist = run(TEST_INPUT_SLOT_CHAIN, CHAIN_FROM_BOTTOM, false, None);
    assert_eq!(
        worklist
            .warnings
            .iter()
            .map(|w| w.1.clone())
            .collect::<Vec<_>>(),
        said
    );
    assert_eq!(notice_reads(&trace), 18, "one read in place of four levels");
    let (staged_said, staged_nodes, staged_cores, staged_trace) =
        staged(TEST_INPUT_SLOT_CHAIN, CHAIN_FROM_BOTTOM, Some((1, 1)), None);
    assert_eq!(staged_cores, 1, "the core is read in stages");
    assert_eq!(staged_said, said);
    assert_eq!(staged_nodes, nodes);
    assert_eq!(notice_reads(&staged_trace), 18, "its stages found the same");

    let (_, _, _, from_top) = staged(TEST_INPUT_SLOT_CHAIN, SLOT_CHAIN, None, None);
    assert_eq!(
        notice_reads(&from_top),
        33,
        "read from `top`: walked as before"
    );
}

/// What [`SLOT_CHAIN`] says where what `slot` holds is cut (a read cap of
/// one: `slot` holds `h1` and `h2`): the slot, at least, and that what it
/// holds was not checked against the statements below (unit N3).
const SLOT_CHAIN_CUT_SAYS: &str =
    "`func` passed over at least 1 slot that `\"top\"` calls through: `slot`; what it holds was \
     not checked against the statements below, there is too much to check. To follow it, write \
     `calls field` in place of this statement, and this statement, with `holds`, in its braces";

/// The notice reads up to the sample of what a slot holds -- the one read of
/// `holds` the notices make, and the read after it that applies to those
/// rows the terms of the statement's predicate the derive does not carry --
/// and the notice reads after it.
fn around_the_sample(trace: &index::db_diesel::sql_trace::SqlTrace) -> (Vec<String>, Vec<String>) {
    use index::db_diesel::sql_trace::Step;
    let notices: Vec<String> = trace
        .records()
        .iter()
        .filter(|r| r.issuer.is_some_and(|i| i.step == Step::Notices))
        .map(|r| r.sql.clone())
        .collect();
    let at = notices
        .iter()
        .position(|sql| sql.contains("symbol_refs.relation = 2"))
        .expect("what the slot holds is read");
    (notices[..=at + 1].to_vec(), notices[at + 2..].to_vec())
}

/// A CUT SAMPLE IS NOT CHECKED FURTHER; THE NOTICE SAYS SO (unit N3, the
/// owner's decision of 2026-12-05).  Where the read of what a slot holds
/// comes back cut, the notice is said of that slot at once, in its cut
/// wording, and nothing is read to check those rows against the statements
/// below: the notice reads after that read are only those of the other
/// statements, each a read the notices made before it as well (the
/// statement's own rows, the fields it calls).  In one read and in stages.
#[test]
fn a_cut_sample_is_not_checked_further() {
    for tests_and_depth in [None, Some((1, 1))] {
        let (said, _, _, trace) =
            staged(TEST_INPUT_SLOT_CHAIN, SLOT_CHAIN, tests_and_depth, Some(1));
        let (before, after) = around_the_sample(&trace);
        // 33 before unit N3, the same as a whole sample: 27 of them after
        // the sample, checking it against the three levels below.
        assert_eq!(
            (notice_reads(&trace), before.len(), after.len()),
            (12, 6, 6),
            "{tests_and_depth:?}"
        );
        for sql in &after {
            assert!(
                before.contains(sql),
                "{tests_and_depth:?}: a read after the sample checks it further \
                 ({} before it, {} after): {sql}",
                before.len(),
                after.len()
            );
        }
        assert_eq!(
            said,
            vec![SLOT_CHAIN_CUT_SAYS.to_string()],
            "{tests_and_depth:?}"
        );
    }
}

/// A WHOLE SAMPLE IS CHECKED AS BEFORE (unit N3): where what the slot holds
/// is not cut, the walk down the statements below is made, the text is the
/// one said before, and so is the number of notice reads.
#[test]
fn a_whole_sample_is_checked_as_before() {
    let (said, _, _, one_read) = staged(TEST_INPUT_SLOT_CHAIN, SLOT_CHAIN, None, None);
    assert_eq!(said, vec![SLOT_CHAIN_SAYS.to_string()]);
    assert_eq!(notice_reads(&one_read), 33);
    let (said, _, _, staged_trace) = staged(TEST_INPUT_SLOT_CHAIN, SLOT_CHAIN, Some((1, 1)), None);
    assert_eq!(said, vec![SLOT_CHAIN_SAYS.to_string()]);
    assert_eq!(notice_reads(&staged_trace), 23);
}

/// THE PRICE OF THE RULE, PINNED ON PURPOSE (unit N3; the owner, 2026-12-05:
/// "where the sample is cut, stop there: do not verify further down; say the
/// notice on that slot as cut"): `slot` holds `h1` and `h2`, and neither
/// leads to `"a2"`, so following the slot adds nothing here.  Checked, the
/// cut sample was rejected and nothing was said; now it is not checked, and
/// the notice is said, with the words that it was not checked.  Whole, the
/// sample is checked and rejected as before.
#[test]
fn a_cut_sample_the_check_would_reject_is_said_unchecked() {
    let query = r#""top" { some func { "a2" } }"#;
    for tests_and_depth in [None, Some((1, 1))] {
        let (said, _, _, _) = staged(TEST_INPUT_SLOT_CHAIN, query, tests_and_depth, Some(1));
        assert_eq!(
            said,
            vec![
                "`func` passed over at least 1 slot that `\"top\"` calls through: `slot`; what it \
                 holds was not checked against the statements below, there is too much to check. \
                 To follow it: `\"top\" { calls field { holds some func { \"a2\" } } }`"
                    .to_string()
            ],
            "{tests_and_depth:?}"
        );
    }
    let (whole, _, _, _) = staged(TEST_INPUT_SLOT_CHAIN, query, None, None);
    assert!(whole.is_empty(), "{whole:?}");
}

/// With the switch off the worklist says what it said before unit N3: the
/// cut sample is walked down and checked.
#[test]
fn the_worklist_checks_a_cut_sample_as_before() {
    let off = |query: &str| -> Vec<String> {
        run(TEST_INPUT_SLOT_CHAIN, query, false, Some(1))
            .warnings
            .into_iter()
            .map(|w| w.1)
            .collect()
    };
    assert_eq!(
        off(SLOT_CHAIN),
        vec![
            "`func` passed over at least 1 slots that `\"top\"` calls through: `slot`; follow \
             them: write `calls field` in place of this statement, and this statement, with \
             `holds`, in its braces"
                .to_string()
        ]
    );
    assert!(off(r#""top" { some func { "a2" } }"#).is_empty());
}

/// Several slots, cut (unit N3): `multi` calls through five slots that hold
/// six functions, and a read cap of two returns three of them, from two
/// slots at least.  The slots named are those holding a row the read
/// returned (which rows a cut read returns is not fixed, so neither is the
/// count), said in the plural, unchecked.  (`"multi" { func { func } }`
/// is checked whole as before: its inner `func` is optional, and narrows
/// nothing to check against.)
#[test]
fn several_cut_slots_are_said_in_the_plural() {
    for tests_and_depth in [None, Some((1, 1))] {
        let (said, _, _, _) = staged(
            TEST_INPUT_ROLE_WORDS,
            r#""multi" { func { "leaf" } }"#,
            tests_and_depth,
            Some(2),
        );
        assert_eq!(said.len(), 1, "{said:?}");
        let said = &said[0];
        let (head, tail) = said
            .split_once(" slots that `\"multi\"` calls through: ")
            .expect("in the plural");
        let count: usize = head
            .strip_prefix("`func` passed over at least ")
            .and_then(|n| n.parse().ok())
            .expect("at least N");
        assert!(count >= 2, "{said}");
        assert!(
            tail.ends_with(
                "; what they hold was not checked against the statements below, there is too \
                 much to check. To follow them: `\"multi\" { calls field { holds func { \"leaf\" } } }`"
            ),
            "{said}"
        );
    }
}
