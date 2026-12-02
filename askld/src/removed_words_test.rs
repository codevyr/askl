//! The word `filter` and a bare `any` are gone (roadmap unit L3, decision 6).
//!
//! Removed syntax is treated as never having existed: `filter( … )` is an
//! unknown word, with no message of its own; `any` takes a name, as every
//! word that needs an argument does (`any(type)` cancels a type setting,
//! `any("x")` is a name at every type).

use crate::parser::parse;

fn refusal(query: &str) -> String {
    match parse(query) {
        Ok(_) => panic!("`{query}` must be refused"),
        Err(e) => format!("{e}"),
    }
}

fn accepted(query: &str) {
    if let Err(e) = parse(query) {
        panic!("`{query}` must be accepted: {e}");
    }
}

/// Every kind of `filter` is an unknown word, wherever it stands.
#[test]
fn filter_is_an_unknown_word() {
    for query in [
        r#"filter("type", "func") "a""#,
        r#"all where filter("type", "func")"#,
        r#"filter("exact_name", "a")"#,
        r#"filter("compound_name", "a") { }"#,
        r#""a" { filter("type", "dir") }"#,
        r#"context filter("type", "func"); "a""#,
        r#""a" hide(filter("compound_name", "x"))"#,
        r#"filter"#,
    ] {
        let err = refusal(query);
        assert!(err.contains("unknown verb : filter"), "`{query}`: {err}");
        assert!(
            !err.contains("compound_name") || query.contains("compound_name"),
            "`{query}` says nothing of the old word: {err}"
        );
    }
}

/// `filter=` on a type word was removed long ago; it is an argument the
/// word does not take, told as any other.
#[test]
fn filter_as_an_argument_is_an_argument_the_word_does_not_take() {
    let err = refusal(r#"func("x", filter="true")"#);
    assert!(!err.contains("removed"), "no message of its own: {err}");
    assert!(!err.contains("compound_name"), "{err}");
}

/// A bare `any` is refused as a word without its argument; `any("x")` and
/// `any(type)` stay.
#[test]
fn a_bare_any_is_refused() {
    for query in [
        r#"any"#,
        r#"any { "a" }"#,
        r#""a" { any }"#,
        r#"any "a""#,
        r#"all where any"#,
        r#"context any; "a""#,
        r#"any(match="contains")"#,
    ] {
        let err = refusal(query);
        assert!(
            err.contains("Expected a positional argument"),
            "`{query}`: {err}"
        );
    }
    accepted(r#"any("a")"#);
    accepted(r#"any(g"a*") { }"#);
    accepted(r#"context func; "a" { context any(type); "b" }"#);
}
