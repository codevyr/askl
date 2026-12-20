//! POSITIONS: every message stands at the words it is about, and a
//! statement has one range -- its words, first character to last, no
//! surrounding space, never its braces; a statement that wrote no words, its
//! text as written.  A node of the answer names its statement by that range,
//! and a message about the statement stands at it.

use crate::diagnostic::DiagnosticKind;
use crate::parser::Rule;
use crate::test_util::{
    run_query, run_query_err, run_query_with_caps_unrecorded, TEST_INPUT_A, TEST_INPUT_ESCALATION,
    TEST_INPUT_SEARCH, VERB_TEST,
};

/// The refusal of `query` on `fixture`, run: its message and the text it
/// stands at.
fn run_refusal(fixture: &str, query: &str) -> (String, String) {
    let err = match run_query_err(fixture, query) {
        Ok(_) => panic!("`{query}` must be refused"),
        Err(e) => e,
    };
    let pest = err
        .downcast_ref::<pest::error::Error<Rule>>()
        .unwrap_or_else(|| panic!("`{query}`: not a refusal of the query: {err}"));
    let at = match pest.location {
        pest::error::InputLocation::Span((start, end)) => query[start..end].to_string(),
        pest::error::InputLocation::Pos(at) => query[at..].to_string(),
    };
    (pest.variant.message().to_string(), at)
}

// ---- Part 1: a refusal about a literal of a `layer { }` block stands at it. ----

/// A label no statement defines, used in a literal, is refused at that
/// literal, not at `layer`.
#[test]
fn a_label_a_literal_uses_and_no_statement_defines_stands_at_the_literal() {
    let fine = r#"ephemeral_symbol(name="fine", project_id=1, symbol_type=1)"#;
    let literal = r#"ephemeral_ref(to_symbol="@nolabel", from_object=1, start=1, end=2)"#;
    let query = format!("layer {{ {fine}; {literal} }}");
    let (message, at) = run_refusal(TEST_INPUT_SEARCH, &query);
    assert!(
        message.starts_with("label `nolabel` is not defined"),
        "{message}"
    );
    assert_eq!(at, literal);
}

/// A label a literal uses that a later statement defines is refused at the
/// literal too: the one label order, at the words that use the label.
#[test]
fn a_label_a_literal_uses_out_of_order_stands_at_the_literal() {
    let literal = r#"ephemeral_ref(to_symbol="@l", from_object=1, start=1, end=2)"#;
    let query = format!(r#"layer {{ {literal} }}; "foo" @l"#);
    let (message, at) = run_refusal(TEST_INPUT_SEARCH, &query);
    assert!(
        message.contains("defined by a later statement"),
        "{message}"
    );
    assert_eq!(at, literal);
}

/// A symbol id that does not exist, written in a literal, is refused at that
/// literal: an instance's `symbol_id` and a reference's `to_symbol` alike.
#[test]
fn a_symbol_id_that_does_not_exist_stands_at_the_literal() {
    let fine = r#"ephemeral_symbol(name="fine", project_id=1, symbol_type=1)"#;
    let instance =
        r#"ephemeral_instance(symbol_id=987654, object_id=1, start=0, end=10, instance_type=1)"#;
    let reference = r#"ephemeral_ref(to_symbol=987655, from_object=1, start=0, end=10)"#;
    for (literal, id) in [(instance, 987654), (reference, 987655)] {
        let query = format!("layer {{ {fine}; {literal} }}");
        let (message, at) = run_refusal(VERB_TEST, &query);
        assert_eq!(
            message,
            format!("layer block references unknown symbol {id}"),
            "`{query}`"
        );
        assert_eq!(at, literal, "`{query}`");
    }
}

// ---- Part 2: a statement has one range. ----

/// The text by which the nodes of `query`'s answer name their statements,
/// each checked to be the query's own text at the range.
fn statement_ranges(query: &str) -> Vec<String> {
    let res = run_query(TEST_INPUT_A, query);
    let mut texts: Vec<String> = Vec::new();
    for node in res.nodes.0.iter() {
        for stmt in &node.query_statements {
            assert_eq!(stmt.text, query[stmt.start..stmt.end], "`{query}`");
            if !texts.contains(&stmt.text) {
                texts.push(stmt.text.clone());
            }
        }
    }
    texts.sort();
    texts
}

/// A statement's range is its words, whether its braces are empty or hold
/// statements, with no space after them.  The braces' own statement (the
/// children `{ }` asks for) wrote no words: it is named by its text.
#[test]
fn a_statement_is_named_by_its_words_with_or_without_braces() {
    assert_eq!(statement_ranges(r#""main" { }"#), vec![r#""main""#, "{ }"]);
    assert_eq!(
        statement_ranges(r#""main" { "a" }"#),
        vec![r#""a""#, r#""main""#]
    );
    assert_eq!(
        statement_ranges(r#"func "main"   "#),
        vec![r#"func "main""#]
    );
    assert_eq!(
        statement_ranges(r#"func "main" { }"#),
        vec![r#"func "main""#, "{ }"]
    );
    assert_eq!(
        statement_ranges(r#"func "main" { "a"  ; "b"  }"#),
        vec![r#""a""#, r#""b""#, r#"func "main""#]
    );
}

/// A message about a statement stands at the range its nodes name it by.
#[test]
fn a_message_about_a_statement_stands_at_its_range() {
    let query = r#"type g"t_*" { }"#;
    let res = run_query_with_caps_unrecorded(TEST_INPUT_ESCALATION, query, 1, 0);
    let budget: Vec<(usize, usize)> = res
        .warnings
        .iter()
        .filter(|w| w.kind == DiagnosticKind::Budget)
        .map(|w| (w.span.start(), w.span.end()))
        .collect();
    assert_eq!(budget.len(), 1, "{:#?}", res.warnings);
    let ranges: Vec<(usize, usize)> = res
        .nodes
        .0
        .iter()
        .flat_map(|n| n.query_statements.iter().map(|q| (q.start, q.end)))
        .collect();
    assert!(!ranges.is_empty());
    assert!(
        ranges.iter().all(|r| *r == budget[0]),
        "{ranges:?} {budget:?}"
    );
    assert_eq!(&query[budget[0].0..budget[0].1], r#"type g"t_*""#);
}
