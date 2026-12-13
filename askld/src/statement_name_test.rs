//! A STATEMENT IS NAMED IN A MESSAGE BY ITS WORDS (unit N6).
//!
//! Every message that names a statement names it by one function
//! (`Command::name`): its words, on one line; a statement that wrote no
//! words is named by its text as written (`{ }`, `{ { } }`).  A message
//! about a statement with words stands at its words (`Command::place`); one
//! about a statement without words, at its whole text.

use crate::diagnostic::{Cut, Diagnostic, DiagnosticKind};
use crate::test_util::{
    run_query_with_context, TEST_INPUT_A, TEST_INPUT_ADVERSARIAL_CASES, TEST_INPUT_ESCALATION,
    TEST_INPUT_MODULES,
};

fn warnings(fixture: &str, query: &str, cap: Option<usize>) -> Vec<Diagnostic> {
    run_query_with_context(fixture, query, cap).0.warnings
}

/// Every warning of `query`, as (where, what).
fn said(fixture: &str, query: &str, cap: Option<usize>) -> Vec<(String, String)> {
    warnings(fixture, query, cap)
        .into_iter()
        .map(|w| (w.span.as_str().trim().to_string(), w.message))
        .collect()
}

fn one(fixture: &str, query: &str, cap: Option<usize>, at: &str, message: &str) {
    assert_eq!(
        said(fixture, query, cap),
        vec![(at.to_string(), message.to_string())],
        "`{query}`"
    );
}

/// A statement with words and empty braces is named by its words, and the
/// note stands at them (as it does for `data { "x" }`).
#[test]
fn a_statement_with_empty_braces_is_named_by_its_words() {
    one(
        TEST_INPUT_A,
        r#""g" { data { } }"#,
        None,
        "data",
        "`data` found nothing that relates to `\"g\"`",
    );
}

/// A statement without words is named by its text as written, whichever
/// side of the note it is on.
#[test]
fn a_statement_without_words_is_named_by_its_text() {
    one(
        TEST_INPUT_A,
        r#""a" { { { } } }"#,
        None,
        "{ }",
        "`{ }` found nothing that relates to `{ { } }`",
    );
    one(
        TEST_INPUT_A,
        r#""g" { { { } } }"#,
        None,
        "{ { } }",
        "`{ { } }` found nothing that relates to `\"g\"`",
    );
}

/// The statement its empty braces list through is named `{ }`, and the
/// statement they are the braces of by its words.
#[test]
fn a_neighbour_with_empty_braces_is_named_by_its_words() {
    one(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#"file("/law/inc/lw.h") { has func { } }"#,
        None,
        "{ }",
        "`{ }` found nothing that relates to `has func`",
    );
}

/// A name that matched nothing, in a statement with empty braces: the term.
#[test]
fn matched_no_symbols_in_a_statement_with_empty_braces() {
    let w = warnings(TEST_INPUT_A, r#""g" { "nosuch" { } }"#, None);
    let no_match: Vec<(String, String)> = w
        .into_iter()
        .filter(|w| w.kind == DiagnosticKind::NoMatch)
        .map(|w| (w.span.as_str().trim().to_string(), w.message))
        .collect();
    assert_eq!(
        no_match,
        vec![(
            "\"nosuch\"".to_string(),
            "`\"nosuch\"` matched no symbols".to_string()
        )]
    );
}

/// The lower bound of a statement with empty braces names its words, at
/// its words.
#[test]
fn a_lower_bound_names_the_words() {
    let at_least: Vec<(String, String)> =
        warnings(TEST_INPUT_ESCALATION, r#"g"in_*" { data { } }"#, Some(2))
            .into_iter()
            .filter(|w| matches!(w.cut, Some(Cut::AtLeast(_))))
            .map(|w| (w.span.as_str().trim().to_string(), w.message))
            .filter(|(at, _)| at == "data")
            .collect();
    assert_eq!(at_least.len(), 1, "{at_least:?}");
    assert!(
        at_least[0]
            .1
            .starts_with("none found in `data` within the read's limit"),
        "{at_least:?}"
    );
}

/// A hiding notice names a statement by the words it selects with; one that
/// selects with none -- no words, or only hiding words -- by its text as
/// written, so a statement whose only word is a `hide` is not named as the
/// `hide` is (unit N7).
#[test]
fn a_hiding_notice_names_the_statement() {
    one(
        TEST_INPUT_MODULES,
        r#""c" { hide("b") { } }"#,
        None,
        "hide(\"b\")",
        "`hide(\"b\") { }` is empty because `hide(\"b\")` (line 1) hides what it would find: \
         `test.b`",
    );
    one(
        TEST_INPUT_MODULES,
        r#""c" { context hide("b"); { { } } }"#,
        None,
        "{ { } }",
        "`{ { } }` is empty because `hide(\"b\")` (line 1) hides what it would find: `test.b`. \
         Write `unhide` on it (`unhide { { } }`) to find it here",
    );
}

/// Words written over several lines are named on one line; the note stands
/// at the words as written.
#[test]
fn a_statement_on_several_lines_is_named_on_one() {
    one(
        TEST_INPUT_A,
        "\"g\" { data or\n    macro { } }",
        None,
        "data or\n    macro",
        "`data or macro` found nothing that relates to `\"g\"`",
    );
}

/// The refusal of a top-level statement that starts from nothing is about
/// the statement with what is in its braces ("no statement in it names a
/// start"), so it quotes the statement as written, not by its name.
#[test]
fn a_refusal_quotes_the_statement_as_written() {
    let refusal = |q: &str| match crate::test_util::run_query_err(TEST_INPUT_A, q) {
        Ok(_) => panic!("`{q}` must be refused"),
        Err(e) => format!("{e}"),
    };
    assert!(
        refusal(r#"{ { } }"#).contains("`{ { } }` starts from nothing definite"),
        "{}",
        refusal(r#"{ { } }"#)
    );
    assert!(
        refusal(r#"func { data }"#).contains("`func { data }` starts from nothing definite"),
        "{}",
        refusal(r#"func { data }"#)
    );
}

/// The statement lines of the IR of `query` from a fresh parse.
fn ir_statements(query: &str) -> Vec<String> {
    let root = crate::parser::parse(query).expect("the query parses");
    crate::explain::IrPart::of_query(query, &root)
        .expect("an IR")
        .render()
        .lines()
        .filter(|line| line.contains(" = statement "))
        .map(|line| line.to_string())
        .collect()
}

/// `askl explain` prints a statement as before: its words with `{ … }` for
/// braces that hold statements, else its text as written.
#[test]
fn explain_prints_a_statement_as_written() {
    let one = ir_statements(r#""g" { }"#);
    // The empty braces list through a statement that wrote nothing.
    assert_eq!(one.len(), 2, "{one:?}");
    assert!(one[0].contains(r#"statement `"g" { }`"#), "{one:?}");
    assert!(one[1].contains("statement `{ }`"), "{one:?}");
    let two = ir_statements(r#""g" { "x" }"#);
    assert_eq!(two.len(), 2, "{two:?}");
    assert!(two[0].contains(r#"statement `"g" { … }`"#), "{two:?}");
    assert!(two[1].contains(r#"statement `"x"`"#), "{two:?}");
}
