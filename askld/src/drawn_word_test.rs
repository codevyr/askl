//! A relationship word beside `forced` is refused, offering `forced( … )`:
//! one way to say what a drawn line states; and a `context` relationship of
//! the block does not apply to a forced statement (`DECISIONS.md` §4b,
//! decided by the user on 2026-12-02; roadmap unit L4b).

use crate::parser::parse;
use crate::test_util::{run_query, run_query_err, TEST_INPUT_ROLE_WORDS};

fn refusal(query: &str) -> String {
    match parse(query) {
        Ok(_) => panic!("`{query}` must be refused"),
        Err(e) => format!("{e}"),
    }
}

/// The offered text between the backquotes after `write`.
fn offered(said: &str) -> Vec<String> {
    let mut offers = Vec::new();
    let mut rest = said;
    while let Some(at) = rest.find("write `") {
        rest = &rest[at + "write `".len()..];
        let end = rest.find('`').expect("closed");
        offers.push(rest[..end].to_string());
        rest = &rest[end + 1..];
    }
    offers
}

/// Each form is refused, in front of `forced` and after it, offering the
/// one `forced( … )` that says the line; the offer, in place of the two
/// words and the statement's own, runs and draws a line with no warning.
#[test]
fn a_relationship_word_beside_forced_is_refused_offering_forced_w() {
    for (q, statement, offer) in [
        (
            r#""other" { calls forced "my_read" }"#,
            r#"calls forced "my_read""#,
            r#"forced(calls) "my_read""#,
        ),
        (
            r#""other" { forced calls "my_read" }"#,
            r#"forced calls "my_read""#,
            r#"forced(calls) "my_read""#,
        ),
        (
            r#""other" { refs forced "my_read" }"#,
            r#"refs forced "my_read""#,
            r#"forced(refs) "my_read""#,
        ),
        (
            r#""other" { calls forced(writes) "my_read" }"#,
            r#"calls forced(writes) "my_read""#,
            r#"forced(writes and calls) "my_read""#,
        ),
        (
            r#""other" { forced(writes) calls "my_read" }"#,
            r#"forced(writes) calls "my_read""#,
            r#"forced(writes and calls) "my_read""#,
        ),
        (
            r#""other" { has forced "my_read" }"#,
            r#"has forced "my_read""#,
            r#"forced "my_read""#,
        ),
        (
            r#""other" { forced has "my_read" }"#,
            r#"forced has "my_read""#,
            r#"forced "my_read""#,
        ),
    ] {
        let said = refusal(q);
        assert!(said.contains("beside `forced`"), "`{q}`: {said}");
        assert_eq!(offered(&said), vec![offer.to_string()], "`{q}`: {said}");
        if q.contains("has") {
            assert!(
                said.contains("containment cannot be drawn"),
                "`{q}`: {said}"
            );
        }
        let spliced = q.replacen(statement, offer, 1);
        let res = match run_query_err(TEST_INPUT_ROLE_WORDS, &spliced) {
            Ok(res) => res,
            Err(e) => panic!("the offer `{spliced}` must run: {e}"),
        };
        assert!(!res.edges.0.is_empty(), "`{spliced}` draws its line");
        assert!(res.warnings.is_empty(), "`{spliced}`: {:?}", res.warnings);
    }
}

/// A `context` relationship of the block does not apply to a forced
/// statement: it runs with no warning, and draws what it draws without the
/// line.
#[test]
fn a_context_relationship_does_not_apply_to_a_forced_statement() {
    for line in ["calls", "holds", "has", "declares or holds"] {
        let q = format!(r#""other" {{ context {line}; forced "my_read" }}"#);
        let res = run_query(TEST_INPUT_ROLE_WORDS, &q);
        assert!(res.warnings.is_empty(), "`{q}`: {:?}", res.warnings);
        let plain = run_query(TEST_INPUT_ROLE_WORDS, r#""other" { forced "my_read" }"#);
        assert_eq!(
            crate::test_util::format_edges(res.edges),
            crate::test_util::format_edges(plain.edges),
            "`{q}`"
        );
    }
    // The siblings of the forced statement keep the line.
    let q = r#""other" { context calls; forced(calls) "my_read"; { } }"#;
    let res = run_query(TEST_INPUT_ROLE_WORDS, q);
    assert!(
        res.warnings.iter().all(|w| !w.message.contains("forced")),
        "{:?}",
        res.warnings
    );
}
