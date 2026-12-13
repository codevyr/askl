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
        assert!(
            err.contains("`filter` is not a word of the language"),
            "`{query}`: {err}"
        );
        assert!(
            !err.contains("compound_name") || query.contains("compound_name"),
            "`{query}` says nothing of the old word: {err}"
        );
    }
}

/// A word the language does not have is said in backquotes, as every
/// refusal quotes the query, and the refusal stands at the word (unit N7).
#[test]
fn an_unknown_word_is_named_at_the_word() {
    let query = r#""ucp_init" { frobnicate }"#;
    let err = match parse(query) {
        Ok(_) => panic!("`{query}` must be refused"),
        Err(e) => e,
    };
    assert_eq!(
        err.variant.message(),
        "`frobnicate` is not a word of the language",
        "{err}"
    );
    assert_eq!(
        err.line_col,
        pest::error::LineColLocation::Span((1, 14), (1, 24)),
        "{err}"
    );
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

/// `_` IS NOT A WORD (unit X1): written anywhere a word can stand, it is
/// told what an invented word is told there, word for word, and nothing
/// about what it once was.  `Ж` is the invented word: one character, like
/// `_`, so that both refusals point at the same columns.
#[test]
fn the_unit_is_not_a_word() {
    let mut wrong: Vec<String> = Vec::new();
    for template in [
        r#"WORD"#,
        r#"WORD { "a" }"#,
        r#"WORD { }"#,
        r#"{ WORD }"#,
        r#""a" { WORD }"#,
        r#""a" { WORD { } }"#,
        r#""a" WORD"#,
        r#"WORD "a""#,
        r#"func("a") WORD { "b" }"#,
        r#""a" { WORD ; "b" }"#,
        r#"context WORD; "a""#,
        r#""a" { context WORD; "b" }"#,
        r#"func WORD"#,
        r#""a" func or WORD"#,
        r#""a" (func or WORD) { }"#,
        r#""a" not WORD"#,
        r#"all where WORD"#,
        r#"all where func or WORD"#,
        r#"search("a") where WORD"#,
        r#"search("a") union WORD"#,
        r#""a" hide(WORD)"#,
        r#""a" { context unhide(WORD); "b" }"#,
        r#"context any(WORD); "a""#,
        r#""a" { forced(WORD) "b" }"#,
        r#"func("a", WORD=1)"#,
        r#"@x WORD; #x"#,
        r#"layer { WORD } { }"#,
    ] {
        let query = template.replace("WORD", "_");
        let invented = refusal(&template.replace("WORD", "Ж")).replace('Ж', "_");
        match parse(&query) {
            Ok(_) => wrong.push(format!("`{query}` is accepted")),
            Err(e) if e.to_string() != invented => wrong.push(format!(
                "`{query}` is told\n{e}\nwhere an invented word is told\n{invented}"
            )),
            Err(_) => {}
        }
        for old in ["unit", "constrains nothing", "no setting"] {
            assert!(
                !invented.contains(old),
                "`{template}` says nothing of what `_` was: {invented}"
            );
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// Written without `_`, each of those statements is what it always was;
/// names and globs that start with `_` are names as before.
#[test]
fn without_the_unit_the_same_statements_are_accepted() {
    for query in [
        r#""a" { }"#,
        r#"{ "a" }"#,
        r#""a" { { } }"#,
        r#""a" { "b" }"#,
        r#"func("a") { "b" }"#,
        r#""_""#,
        r#""_start" { }"#,
        r#"func("_start")"#,
        r#"g"_*" { }"#,
        r#"@_x "a"; #_x"#,
    ] {
        accepted(query);
    }
}
