//! Saying why (roadmap unit L2e, `DECISIONS.md` §2 "Carrying").
//!
//! NOTICES, NEVER REFUSALS.  One test per sentence, and one for the side
//! where each does not fire:
//!
//! - a statement that came out empty because of hiding names the hiding
//!   line and offers `unhide` on the statement, or the `context` form for
//!   its block;
//! - an `unhide` that reaches nothing says so;
//! - a `hide` on a statement that cannot matter there offers the `context`
//!   form in its braces;
//! - a general child that lists a symbol which a named sibling hides
//!   differently says so.
//!
//! And three repairs of message text: a refusal raised while a word is
//! consumed reads as its sentence; the slots notice keeps the user's
//! `context` lines in the query it offers; `any(relationship)` is as quiet
//! as bare braces.

use crate::diagnostic::DiagnosticKind;
use crate::parser::parse;
use crate::test_util::{run_query, TEST_INPUT_MODULES, TEST_INPUT_ROLE_WORDS};

// On the modules fixture: `test.main` (942) calls `test.a` (91) and `test.b`
// (92); `test.a` calls `test.b`; `test.c` (93) calls `test.b`; `test.b` calls
// `test.d` (94); `other.main` (242) calls `other.a` (201), which calls
// `other.b` (202).

/// Every warning of the answer, as (where, what).
fn warnings(fixture: &str, query: &str) -> Vec<(String, String)> {
    run_query(fixture, query)
        .warnings
        .iter()
        .map(|w| (w.span.as_str().trim().to_string(), w.message.clone()))
        .collect()
}

/// The messages that say something about hiding.
fn hiding_said(fixture: &str, query: &str) -> Vec<String> {
    warnings(fixture, query)
        .into_iter()
        .map(|(_, message)| message)
        .filter(|m| m.contains("hide") || m.contains("unhide"))
        .collect()
}

fn says(query: &str, expected: &[&str]) {
    assert_eq!(
        hiding_said(TEST_INPUT_MODULES, query),
        expected.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        "`{query}`"
    );
}

/// Like [`says`], of the messages that contain `about` only.
fn says_of(query: &str, about: &str, expected: &[&str]) {
    let said: Vec<String> = hiding_said(TEST_INPUT_MODULES, query)
        .into_iter()
        .filter(|m| m.contains(about))
        .collect();
    assert_eq!(
        said,
        expected.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        "`{query}`"
    );
}

fn ids(fixture: &str, query: &str) -> Vec<i64> {
    let mut ids: Vec<i64> = run_query(fixture, query)
        .nodes
        .as_vec()
        .iter()
        .map(|id| (*id).into())
        .collect();
    ids.sort();
    ids
}

// ---------------------------------------------------------------------
// 1. Empty because of hiding.
// ---------------------------------------------------------------------

/// A top-level statement that hiding emptied names the hiding and offers
/// `unhide` on it; the no-match warning no longer suggests a spelling that
/// would find nothing either.
#[test]
fn an_answer_hiding_emptied_names_the_hiding_and_offers_unhide() {
    let q = r#"context hide(package("test")); "d""#;
    assert_eq!(ids(TEST_INPUT_MODULES, q), Vec::<i64>::new());
    says(
        q,
        &[
            "`\"d\"` is empty because `hide(package(\"test\"))` (line 1) hides what it \
           would find: `test.d`. Write `unhide` on it (`\"d\" unhide`) to find it here",
        ],
    );
    // Where it is said: at the statement.
    let at: Vec<String> = warnings(TEST_INPUT_MODULES, q)
        .into_iter()
        .filter(|(_, m)| m.contains("is empty because"))
        .map(|(at, _)| at)
        .collect();
    assert_eq!(at, vec!["\"d\"".to_string()]);
    // What it offers finds it.
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#"context hide(package("test")); "d" unhide"#
        ),
        vec![94]
    );
    // The no-match warning stays, with nothing to type that is still hidden.
    let res = run_query(TEST_INPUT_MODULES, q);
    let no_match: Vec<_> = res
        .warnings
        .iter()
        .filter(|w| w.kind == DiagnosticKind::NoMatch)
        .collect();
    assert_eq!(no_match.len(), 1);
    assert!(no_match[0].suggestions.is_empty(), "{:?}", no_match[0]);
}

/// In braces, under a hiding written farther out, the `context` form for
/// the block is offered too; a hiding of the statement's own block is met
/// only by `unhide` on the statement (depth is the only order).
#[test]
fn in_braces_the_context_form_is_offered_where_it_reaches() {
    let q = r#"context hide("b"); "c" { "b" }"#;
    says(
        q,
        &[
            "`\"b\"` is empty because `hide(\"b\")` (line 1) hides what it would find: \
           `test.b`. Write `unhide` on it (`\"b\" unhide`) to find it here, or \
           `context unhide(\"b\")` in the braces of `\"c\"` for every statement there",
        ],
    );
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#"context hide("b"); "c" { context unhide("b"); "b" }"#
        ),
        vec![92, 93]
    );
    // The hiding of its own block: the statement form only.
    says(
        r#""c" { context hide("b"); "b" }"#,
        &[
            "`\"b\"` is empty because `hide(\"b\")` (line 1) hides what it would find: \
           `test.b`. Write `unhide` on it (`\"b\" unhide`) to find it here",
        ],
    );
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#""c" { context hide("b"); "b" unhide }"#
        ),
        vec![92, 93]
    );
}

/// Of several hidings in force, the notice names those that hid what the
/// statement would find.
#[test]
fn of_several_hidings_the_ones_that_hid_it_are_named() {
    says(
        r#""c" { context hide("d") hide("b"); "b" }"#,
        &[
            "`\"b\"` is empty because `hide(\"b\")` (line 1) hides what it would find: \
           `test.b`. Write `unhide` on it (`\"b\" unhide`) to find it here",
        ],
    );
    says(
        r#""c" { context hide("b") hide(package("test")); "b" }"#,
        &["`\"b\"` is empty because `hide(\"b\")` (line 1) and \
           `hide(package(\"test\"))` (line 1) hide what it would find: `test.b`. \
           Write `unhide` on it (`\"b\" unhide`) to find it here"],
    );
}

/// An optional statement that hiding emptied says so too.
#[test]
fn an_optional_statement_hiding_emptied_says_so() {
    let q = r#""c" { context hide("b"); { } }"#;
    assert_eq!(ids(TEST_INPUT_MODULES, q), vec![93]);
    says(
        q,
        &[
            "`{ }` is empty because `hide(\"b\")` (line 1) hides what it would find: \
           `test.b`. Write `unhide` on it (`unhide { }`) to find it here",
        ],
    );
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#""c" { context hide("b"); unhide { } }"#
        ),
        vec![92, 93, 94]
    );
}

/// It is never said when it would be false: an answer that is not empty,
/// one that is empty for a reason that is not the hiding, and only once
/// for a statement.
#[test]
fn an_empty_answer_hiding_did_not_empty_says_nothing_of_hiding() {
    for q in [
        // Not empty.
        r#"context hide("d"); "c" { "b" }"#,
        // The name matches nothing anywhere.
        r#"context hide("d"); "nosuch""#,
        // `main` does not call `c`: the hiding is not why.
        r#"context hide("d"); "main" { "c" }"#,
        // Nothing hidden.
        r#""main" { "c" }"#,
    ] {
        says(q, &[]);
    }
    // Two parents, one statement: said once.
    let q = r#"context hide("b"); "c" or "a" { "b" }"#;
    let said = hiding_said(TEST_INPUT_MODULES, q);
    assert_eq!(said.len(), 1, "{said:?}");
}

// ---------------------------------------------------------------------
// 2. An `unhide` that reaches nothing.
// ---------------------------------------------------------------------

#[test]
fn an_unhide_that_reaches_nothing_says_so() {
    says(
        r#""c" unhide("b")"#,
        &["`unhide(\"b\")` (line 1) shows nothing again: no `hide` comes before it"],
    );
    says(
        r#""c" { context unhide; { } }"#,
        &["`unhide` (line 1) shows nothing again: no `hide` comes before it"],
    );
    // A hiding after it on the same line comes after it (roadmap unit L4b).
    says_of(
        r#""c" { context unhide("d") hide("d"); { } }"#,
        "shows nothing again",
        &["`unhide(\"d\")` (line 1) shows nothing again: no `hide` comes before it"],
    );
    // What it selects is never what is hidden, as far as the words say.
    says(
        r#"context hide(package("test")); "a" unhide(package("other"))"#,
        &[
            "`unhide(package(\"other\"))` (line 1) shows nothing again: what it selects is \
           never what `hide(package(\"test\"))` (line 1) hides",
        ],
    );
}

#[test]
fn an_unhide_that_reaches_a_hiding_says_nothing() {
    for q in [
        r#"context hide("b"); "c" { context unhide("b"); { } }"#,
        r#"context hide(package("test")); "b" unhide"#,
        r#"context hide(package("test")); "b" unhide("b")"#,
        r#""c" { context hide("b"); { context unhide; { } } }"#,
        // Before it on its own line (roadmap unit L4b).
        r#""c" { context hide("d") unhide("d"); { } }"#,
    ] {
        let said: Vec<String> = hiding_said(TEST_INPUT_MODULES, q)
            .into_iter()
            .filter(|m| m.contains("shows nothing again"))
            .collect();
        assert!(said.is_empty(), "`{q}`: {said:?}");
    }
}

// ---------------------------------------------------------------------
// 3. A `hide` on a statement that cannot matter there.
// ---------------------------------------------------------------------

#[test]
fn a_hide_that_cannot_matter_on_its_statement_offers_the_context_form() {
    let q = r#""c" hide(package("other")) { }"#;
    says(
        q,
        &[
            "`hide(package(\"other\"))` on `\"c\"` hides nothing `\"c\"` would find: a word \
           on a statement covers that statement alone. To hide it in its braces, take it off \
           `\"c\"` and write `context hide(package(\"other\"))` on a line of them",
        ],
    );
}

#[test]
fn a_hide_that_matters_or_has_no_braces_says_nothing() {
    for q in [
        // It hides `other.main`.
        r#""main" hide(package("other")) { }"#,
        // No braces: nothing was meant below it.
        r#""c" hide(package("other"))"#,
        // Already the `context` form.
        r#""c" { context hide(package("other")); { } }"#,
    ] {
        let said: Vec<String> = hiding_said(TEST_INPUT_MODULES, q)
            .into_iter()
            .filter(|m| m.contains("covers that statement alone"))
            .collect();
        assert!(said.is_empty(), "`{q}`: {said:?}");
    }
}

// ---------------------------------------------------------------------
// 4. A general child lists what a named sibling hides differently.
// ---------------------------------------------------------------------

#[test]
fn a_general_child_that_lists_what_a_named_sibling_hides_below_says_so() {
    let q = r#""c" { "b" { context hide("d") }; { { } } }"#;
    says(
        q,
        &[
            // What `"b" { }` lists, with `test.d` hidden: true, and said.
            "the braces of `\"b\" { context hide(\"d\") }` show nothing because \
             `hide(\"d\")` (line 1) hides what they would find: `test.d`. Write `unhide` in \
             them, as a statement, to find it here",
            "`test.b` is also listed by `{ { } }` (line 1), which does not hide `\"d\"` as \
             `\"b\"` does in its braces: write `not \"b\"` there",
        ],
    );
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#""c" { "b" { context hide("d"); unhide }; not "b" { { } } }"#
        ),
        vec![92, 93, 94]
    );
    // What it offers leaves `test.b` to the named sibling.
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#""c" { "b" { context hide("d") }; not "b" { { } } }"#
        ),
        vec![92, 93]
    );
}

/// What the notice offers is a query that runs: a named sibling of several
/// words is left out by `not ( … and … )`, the words joined as one test.
/// Words side by side in parentheses are no expression.
#[test]
fn what_the_sibling_notice_offers_is_an_expression() {
    let q = r#""c" { func "b" { context hide("d") }; { { } } }"#;
    let said = hiding_said(TEST_INPUT_MODULES, q);
    assert!(
        said.iter().any(|m| m.ends_with(
            "which does not hide `\"d\"` as `func \"b\"` does in its braces: write `not \
             (func and \"b\")` there"
        )),
        "{said:?}"
    );
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#""c" { func "b" { context hide("d") }; not (func and "b") { { } } }"#
        ),
        vec![92, 93]
    );
    // An expression among the words keeps its own parentheses.
    let q = r#""c" { func or data "b" { context hide("d") }; { { } } }"#;
    let said = hiding_said(TEST_INPUT_MODULES, q);
    assert!(
        said.iter()
            .any(|m| m.ends_with("write `not ((func or data) and \"b\")` there")),
        "{said:?}"
    );
    assert_eq!(
        ids(
            TEST_INPUT_MODULES,
            r#""c" { func or data "b" { context hide("d") }; not ((func or data) and "b") { { } } }"#
        ),
        vec![92, 93]
    );
}

#[test]
fn siblings_that_hide_alike_or_share_nothing_say_nothing() {
    for q in [
        // The same hiding in both braces.
        r#""c" { "b" { context hide("d") }; { context hide("d"); { } } }"#,
        // The general child has no braces: it lists nothing below `b`.
        r#""c" { "b" { context hide("d") }; func }"#,
        // They share no symbol.
        r#""main" { "c" { context hide("b") }; { { } } }"#,
        // The named sibling hides nothing.
        r#""c" { "b" { }; { { } } }"#,
    ] {
        let said: Vec<String> = hiding_said(TEST_INPUT_MODULES, q)
            .into_iter()
            .filter(|m| m.contains("is also listed by") || m.contains("are also listed by"))
            .collect();
        assert!(said.is_empty(), "`{q}`: {said:?}");
    }
}

// ---------------------------------------------------------------------
// Repairs.
// ---------------------------------------------------------------------

/// A refusal raised while a word is consumed is its sentence, with no
/// internal prefix.
#[test]
fn a_refusal_while_a_word_is_consumed_is_its_sentence() {
    for (q, sentence) in [
        (
            r#""a" { context calls; context has; "b" }"#,
            "= two `context` lines set the relationship",
        ),
        (
            r#"context context func; "a""#,
            "= `context` is written twice on one line",
        ),
    ] {
        let err = match parse(q) {
            Ok(_) => panic!("`{q}` must be refused"),
            Err(e) => format!("{e}"),
        };
        assert!(!err.contains("Failed to consume verb"), "`{q}`: {err}");
        assert!(err.contains(sentence), "`{q}`: {err}");
    }
}

/// The slots notice offers a query that keeps the `context` lines the user
/// wrote in the braces.
#[test]
fn the_slots_notice_keeps_the_context_lines_of_the_braces() {
    let said: Vec<String> = warnings(TEST_INPUT_ROLE_WORDS, r#"func "via" { context func }"#)
        .into_iter()
        .map(|(_, m)| m)
        .filter(|m| m.contains("calls through"))
        .collect();
    let offered = r#"func "via" { context func; calls field { holds } }"#;
    assert_eq!(
        said,
        vec![format!(
            "the filter a `context` line holds here passed over 1 slot that \
             `func \"via\"` calls through: `slot`; follow it: `{offered}`"
        )]
    );
    // The offered query lists the functions behind the slot, and only them.
    assert_eq!(
        ids(TEST_INPUT_ROLE_WORDS, offered),
        ids(
            TEST_INPUT_ROLE_WORDS,
            r#"func "via" { calls field { holds func } }"#
        )
    );
    let said: Vec<String> = warnings(
        TEST_INPUT_ROLE_WORDS,
        r#""via" { context project("stated"); func }"#,
    )
    .into_iter()
    .map(|(_, m)| m)
    .filter(|m| m.contains("calls through"))
    .collect();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].ends_with("`\"via\" { context project(\"stated\"); calls field { holds func } }`"),
        "{said:?}"
    );
}

/// `any(relationship)` is as quiet as bare braces about relations the
/// index does not record.
#[test]
fn any_relationship_is_as_quiet_as_bare_braces() {
    let bare = warnings(TEST_INPUT_MODULES, r#""c" { "a" }"#);
    let any = warnings(
        TEST_INPUT_MODULES,
        r#""c" { context any(relationship); "a" }"#,
    );
    assert!(
        !any.iter().any(|(_, m)| m.contains("rows")),
        "any(relationship): {any:?}"
    );
    assert_eq!(
        any.iter().map(|(_, m)| m).collect::<Vec<_>>(),
        bare.iter().map(|(_, m)| m).collect::<Vec<_>>()
    );
}
