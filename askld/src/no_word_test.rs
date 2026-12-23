//! `no`, the word (roadmap unit NO1; `DECISIONS.md` §4j, working choices 5
//! and 6, and "The texts of `no`'s refusals").
//!
//! `no` is written in front of a statement in braces, as `some` is: the
//! parent keeps a row only when it has no such child.  A `no` child and its
//! subtree start nothing; what stands inside `no` is refused where it would
//! do nothing (an optional statement, a label); every refusal stands at the
//! words it is about.  The engine does not run `no` until unit NO2: a query
//! that passes every refusal is refused when it runs.

use crate::parser::parse;
use crate::test_util::{run_query_err, TEST_INPUT_ADVERSARIAL_CASES};

/// The refusal of `query`, when it is parsed or when it runs, and the text
/// it stands at.
fn refusal(query: &str) -> (String, String) {
    let error = match parse(query) {
        Err(e) => e,
        Ok(_) => match run_query_err(TEST_INPUT_ADVERSARIAL_CASES, query) {
            Ok(_) => panic!("`{query}` must be refused"),
            Err(e) => match e.downcast::<pest::error::Error<crate::parser::Rule>>() {
                Ok(e) => e,
                Err(e) => panic!("`{query}`: a refusal without a place: {e}"),
            },
        },
    };
    let message = match &error.variant {
        pest::error::ErrorVariant::CustomError { message } => message.clone(),
        other => panic!("`{query}`: not a refusal of the language: {other:?}"),
    };
    let at = match error.location {
        pest::error::InputLocation::Pos(p) => query[p..].to_string(),
        pest::error::InputLocation::Span((from, to)) => query[from..to].to_string(),
    };
    (message, at)
}

/// `query` is refused with exactly `text`, standing at `at`.
fn refused(query: &str, text: &str, at: &str) {
    let (message, place) = refusal(query);
    assert_eq!(message, text, "`{query}`");
    assert_eq!(place, at, "`{query}`: where the refusal stands");
}

const TOP_LEVEL: &str = "`no` keeps a parent only when it has no such child, and a top-level \
                         statement has no parent: to test a parent, write the statement in its \
                         braces";

#[test]
fn no_at_top_level_is_refused() {
    refused(r#"no "kfree""#, TOP_LEVEL, "no");
    refused(r#"no func { "kfree" }"#, TOP_LEVEL, "no");
}

#[test]
fn no_on_a_context_line_is_refused() {
    refused(
        r#""vfs_read" { context no; func }"#,
        "`no` keeps a parent only when it has no such child, and a `context` line is not a \
         statement",
        "no",
    );
}

#[test]
fn no_beside_some_is_refused_in_either_order() {
    let text = "`no` beside `some`: one keeps the parent when the statement finds something, \
                the other when it finds nothing: keep one";
    refused(r#""vfs_read" { some no "kfree" }"#, text, "no");
    refused(r#""vfs_read" { no some "kfree" }"#, text, "some");
}

#[test]
fn no_beside_forced_is_refused() {
    refused(
        r#""vfs_read" { no forced "kfree" }"#,
        "`no` keeps a parent only when it has no such child, and a line drawn by `forced` \
         requires nothing: keep one",
        "no",
    );
}

/// Written twice, not in front, with arguments, inside an expression:
/// `some`'s texts with the word changed.
#[test]
fn no_is_written_once_in_front_of_its_statement() {
    refused(
        r#""vfs_read" { no no "kfree" }"#,
        "`no` is written twice in one statement: keep one, in front",
        "no",
    );
    refused(
        r#""vfs_read" { "kfree" no }"#,
        "`no` is written in front of its statement: `no …`",
        "no",
    );
    refused(
        r#""vfs_read" { no("kfree") }"#,
        "`no` takes no arguments: write `no` in front of the statement (`\"p\" { no func }`)",
        "no",
    );
    refused(
        r#""vfs_read" { no or "kfree" }"#,
        "`no` is a word of its statement and cannot appear in an expression: write it in front \
         of the statement (`no \"a\" or \"b\"`)",
        "no",
    );
}

/// Case 20: an optional statement inside `no` would only list, and nothing
/// under `no` is shown.  Anywhere in the subtree, the statement's own words
/// in both places.
#[test]
fn an_optional_statement_inside_no_is_refused() {
    refused(
        r#""vfs_read" { no func { data } }"#,
        "`data` under `no` only lists, and nothing under `no` is shown: write `some data` to \
         make it part of the test",
        "data",
    );
    refused(
        r#""vfs_read" { no "kfree" { func { calls data } } }"#,
        "`func` under `no` only lists, and nothing under `no` is shown: write `some func` to \
         make it part of the test",
        "func",
    );
    // Required inside `no`: accepted by the parser.
    for query in [
        r#""vfs_read" { no func { some data } }"#,
        r#""vfs_read" { no "kfree" { "ret" } }"#,
        r#""vfs_read" { no func { "kfree" ; "ret" } }"#,
        r#""vfs_read" { no }"#,
    ] {
        if let Err(e) = parse(query) {
            panic!("`{query}` must parse: {e}");
        }
    }
}

/// A label defined inside `no` would label rows the answer never shows; a
/// label USE is a source and stays allowed.
#[test]
fn a_label_inside_no_is_refused_and_a_use_is_not() {
    let text = "`@k` under `no` would label rows the answer never shows: label a statement \
                outside `no`";
    refused(r#""vfs_read" { no @k "kfree" }"#, text, "@k");
    refused(r#""vfs_read" { no "kfree" { @k "x" } }"#, text, "@k");
    let query = r#"quiet @k func("kfree"); "vfs_read" { no #k }"#;
    if let Err(e) = parse(query) {
        panic!("`{query}` must parse: {e}");
    }
}

/// `quiet` in braces is refused by the general text, under `no` too.
#[test]
fn quiet_under_no_is_refused_by_the_general_text() {
    let text = "`quiet` marks a top-level statement as computed but not drawn; a statement in \
                braces is part of its parent's answer";
    refused(r#""vfs_read" { no quiet "kfree" }"#, text, "quiet");
    refused(r#""vfs_read" { no "kfree" { quiet "x" } }"#, text, "quiet");
}

/// Choice 5: a `no` child starts nothing.  A statement whose only children
/// are `no` children starts from what its own words give, so `func { no
/// "kfree" }` is refused by the general text, unchanged, with one offer.
#[test]
fn a_statement_whose_only_name_is_under_no_starts_from_nothing() {
    let query = r#"func { no "kfree" }"#;
    refused(
        query,
        "`func { no \"kfree\" }` starts from nothing definite, so it selects nothing: no \
         statement in it names a start (a name such as `\"main\"`, a glob such as \
         `g\"vfs_*\"`, or a source such as `search(\"…\")` or `#label`).  To start from every \
         match, write `all where func { no \"kfree\" }`",
        query,
    );
}

/// The engine does not run `no` until NO2: a query that passes every
/// refusal above is refused when it runs, at the word.
#[test]
fn the_engine_refuses_no_until_it_can_run_it() {
    for query in [
        r#""vfs_read" { no "kfree" }"#,
        r#"all where func { no "kfree" }"#,
        r#"func(g"vfs_*") { no "kfree" ; data }"#,
    ] {
        refused(
            query,
            "`no` is not supported yet: the engine cannot run it",
            "no",
        );
    }
}
