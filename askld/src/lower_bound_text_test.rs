//! ONE TEXT FOR EVERY LOWER BOUND (unit K2): every read that stopped at its
//! limit says "at least N … in `X`: the read that found them stopped at its
//! limit, so each is a true match and there may be more", N what that read
//! kept, whatever read it was: a statement read by itself, a lone label use,
//! a compiled core's statement, the `search` limit.  Each sentence is asserted
//! once here; the other tests build it with [`Diagnostic::at_least`].

use crate::diagnostic::{counted, Cut, Diagnostic, DiagnosticKind};
use crate::statement::ExecutionResult;
use crate::test_util::{
    run_query, run_query_with_read_cap, TEST_INPUT_DERIVE_OUTCOMES, TEST_INPUT_SEARCH,
};

/// The warnings of `res` that say a cut read, with their outcome.
fn cuts(res: &ExecutionResult) -> Vec<(String, Cut)> {
    res.warnings
        .iter()
        .filter_map(|w| w.cut.map(|cut| (w.message.clone(), cut)))
        .collect()
}

/// How many symbols the answer shows.
fn symbols(res: &ExecutionResult) -> usize {
    res.nodes
        .0
        .iter()
        .map(|n| n.symbol.id)
        .collect::<std::collections::HashSet<_>>()
        .len()
}

#[test]
fn the_sentence_of_a_lower_bound() {
    let span = crate::span::Span::synthetic(r#"g"*alloc*""#);
    let said = Diagnostic::at_least(span.clone(), span.as_str(), 3);
    assert_eq!(
        said.message,
        "at least 3 symbols in `g\"*alloc*\"`: the read that found them stopped at its limit, \
         so each is a true match and there may be more. Narrow it with a name or glob, a type \
         filter, `hide(...)`, `project(...)`, or fewer hops"
    );
    assert_eq!(said.kind, DiagnosticKind::Truncation);
    assert_eq!(said.cut, Some(Cut::AtLeast(3)));
    assert!(Diagnostic::at_least(span.clone(), span.as_str(), 1)
        .message
        .starts_with("at least 1 symbol in `g\"*alloc*\"`: "));
    let none = Diagnostic::at_least(span.clone(), span.as_str(), 0);
    assert!(
        none.message
            .starts_with("none found in `g\"*alloc*\"` within the read's limit; there may be some"),
        "{}",
        none.message
    );
    assert_eq!(none.cut, Some(Cut::AtLeast(0)));
}

#[test]
fn a_count_agrees_with_its_number() {
    assert_eq!(counted(1, true, "slot", "slots"), "at least 1 slot");
    assert_eq!(counted(2, true, "slot", "slots"), "at least 2 slots");
    assert_eq!(counted(1, false, "instance", "instances"), "1 instance");
    assert_eq!(counted(0, false, "symbol", "symbols"), "0 symbols");
    assert_eq!(counted(1, false, "match", "matches"), "1 match");
}

/// A statement read by itself, cut at its read cap, says "at least N", N
/// the symbols its read kept (before unit K2: "too many results in …").
#[test]
fn a_lone_statement_cut_by_its_read_says_at_least_what_it_kept() {
    let q = r#"macro(g"*i*")"#;
    let res = run_query_with_read_cap(TEST_INPUT_DERIVE_OUTCOMES, q, 4);
    let span = crate::span::Span::synthetic(q);
    assert_eq!(
        cuts(&res),
        vec![(
            Diagnostic::at_least(span.clone(), q, symbols(&res)).message,
            Cut::AtLeast(symbols(&res))
        )],
    );
}

/// A lone label use whose label was cut says it the same way.
#[test]
fn a_lone_label_use_of_a_cut_label_says_at_least() {
    let q = r#"@k macro(g"*i*"); #k"#;
    let res = run_query_with_read_cap(TEST_INPUT_DERIVE_OUTCOMES, q, 4);
    let said = cuts(&res);
    assert!(!said.is_empty(), "{said:?}");
    for (message, cut) in &said {
        assert!(
            matches!(cut, Cut::AtLeast(_)) && message.starts_with("at least "),
            "{said:?}"
        );
    }
    assert!(said.iter().any(|(m, _)| m.contains("in `#k`")), "{said:?}");
}

/// The `search` limit: the read of a project kept `limit` matches.
#[test]
fn a_search_at_its_limit_says_at_least_its_limit() {
    let res = run_query(
        TEST_INPUT_SEARCH,
        r#"search("foo", whole_word=true, limit=1)"#,
    );
    assert_eq!(
        cuts(&res),
        vec![(
            "at least 1 match in `search(\"foo\", whole_word=true, limit=1)`: the read that \
             found them stopped at its limit, so each is a true match and there may be more. \
             Narrow it with more specific text, `whole_word=true`, or `where project(\"name\")`"
                .to_string(),
            Cut::AtLeast(1)
        )],
    );
}

/// A word written wrongly is said in the cause's own words: nothing about
/// how the engine builds verbs (before unit K2: "Failed to create a generic
/// verb: …").
#[test]
fn a_wrong_argument_is_said_in_its_own_words() {
    let err = match crate::parser::parse(r#""a" { func(foo=1) }"#) {
        Ok(_) => panic!("`func(foo=1)` must be refused"),
        Err(e) => e,
    };
    match err.variant {
        pest::error::ErrorVariant::CustomError { message } => {
            assert_eq!(message, "func: unknown argument 'foo' (allowed: match)")
        }
        other => panic!("{other:?}"),
    }
}

/// The legend's `role optional` is true above a core as below it (O1b),
/// and the second cut outcome has one name: not every instance read.
#[test]
fn the_legend_says_optional_of_both_positions_and_names_the_second_outcome_once() {
    let legend = include_str!("../explain/legend.txt");
    let optional = legend
        .lines()
        .find(|l| l.trim_start().starts_with("role  optional"))
        .expect("a role optional line");
    assert!(
        optional.ends_with(
            "shown with what the statement next to it toward its core kept: its parent, or, \
             when it stands above its core, its child; it removes nothing from it"
        ),
        "{optional}"
    );
    assert!(!legend.contains("shown in part"), "{legend}");
    assert!(
        legend.contains("not every instance of them is read"),
        "{legend}"
    );
}
