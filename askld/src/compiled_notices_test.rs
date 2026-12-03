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
//! - GONE (since unit A4, not by A4c): the notes the worklist's
//!   notifications say when a neighbour empties a statement.  OPEN (A4c),
//!   see the report.

use crate::diagnostic::{Diagnostic, DiagnosticKind};
use crate::test_util::{
    run_query_with_executor, TEST_INPUT_A, TEST_INPUT_ESCALATION, TEST_INPUT_HIDDEN_CHILDREN,
    TEST_INPUT_MODULES, TEST_INPUT_ROLE_WORDS, VERB_TEST,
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
        // 7 at a listing, and 10: a general child lists what a named
        // sibling hides below.
        r#""c" { "b" { context hide("d") }; { { } } }"#,
    ] {
        let said = same(TEST_INPUT_MODULES, q, None);
        assert!(!said.is_empty(), "`{q}`: the notice is said");
    }
}

/// A listing below a compiled core is derived from what the core kept, by
/// the worklist, and says what it left out (the folded notice).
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

/// GONE SINCE UNIT A4 (not by A4c): the notes the worklist's notifications
/// say when a neighbour empties a statement.  A compiled core is not
/// notified; nothing replaces them yet.  OPEN (A4c): who the origin of an
/// empty compiled core is.  Pinned so that bringing them back is seen.
#[test]
fn the_notes_of_the_worklists_notifications_are_not_said() {
    for (fixture, q, note) in [
        (
            TEST_INPUT_A,
            r#""a" { {"a"} }"#,
            r#"`{"a"}` matched symbols, but none of them also relate to `"a"`"#,
        ),
        (
            TEST_INPUT_A,
            r#""a" { "e" }"#,
            r#"`"e"` matched symbols, but none of them relate to `"a"`"#,
        ),
        (
            TEST_INPUT_A,
            r#""g" { some func }"#,
            r#"`some func` found nothing that relates to `"g"`, so `"g"` is left out"#,
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#""noisy" { calls "maybe" }"#,
            r#"`calls "maybe"` matched symbols, but none of them relate to `"noisy"`"#,
        ),
    ] {
        let (gone, new) = differs(fixture, q, None);
        assert_eq!(gone, vec![note.to_string()], "`{q}`");
        assert!(new.is_empty(), "`{q}`: {new:?}");
    }
}
