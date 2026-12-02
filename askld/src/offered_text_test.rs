//! Hints never contradict the query (roadmap unit L3).
//!
//! Every notice, warning or refusal that offers query text offers text that
//! parses and runs, and keeps what the user wrote: put in place of what the
//! hint is about, it runs, and does what the hint says.  Each test here takes
//! the offered text out of the message, splices it into the query the way the
//! message says, and runs the result.

use crate::parser::parse;
use crate::test_util::{
    run_query, run_query_err, TEST_INPUT_A, TEST_INPUT_MODULES, TEST_INPUT_RELATION_ROWS,
    TEST_INPUT_ROLE_WORDS, TEST_INPUT_SEARCH,
};

/// Every warning message of the answer.
fn messages(fixture: &str, query: &str) -> Vec<String> {
    run_query(fixture, query)
        .warnings
        .iter()
        .map(|w| w.message.clone())
        .collect()
}

/// The one message that contains `about`.
fn message(fixture: &str, query: &str, about: &str) -> String {
    let found: Vec<String> = messages(fixture, query)
        .into_iter()
        .filter(|m| m.contains(about))
        .collect();
    assert_eq!(
        found.len(),
        1,
        "`{query}`: one message about {about:?}: {found:?}"
    );
    found.into_iter().next().unwrap()
}

/// The sorted instances of the answer; a panic when refused.
fn ids(fixture: &str, query: &str) -> Vec<i64> {
    let res = match run_query_err(fixture, query) {
        Ok(res) => res,
        Err(e) => panic!("the offered query `{query}` must run: {e}"),
    };
    let mut ids: Vec<i64> = res.nodes.as_vec().iter().map(|id| (*id).into()).collect();
    ids.sort_unstable();
    ids
}

/// `query` with `old` (once) replaced by `new`.
fn spliced(query: &str, old: &str, new: &str) -> String {
    assert!(query.contains(old), "`{query}` holds `{old}`");
    query.replacen(old, new, 1)
}

/// `forced` beside a word offers `forced(W)`: in place of the two, it runs
/// and the word passes nothing over.
#[test]
fn the_forced_offer_runs() {
    let q = r#""other" { calls forced "my_read" }"#;
    let said = message(TEST_INPUT_ROLE_WORDS, q, "passed over it");
    assert!(
        said.contains(r#"write `forced(calls) "my_read"`"#),
        "{said}"
    );
    let offered = spliced(q, r#"calls forced "my_read""#, r#"forced(calls) "my_read""#);
    assert!(!ids(TEST_INPUT_ROLE_WORDS, &offered).is_empty());
    assert!(
        !messages(TEST_INPUT_ROLE_WORDS, &offered)
            .iter()
            .any(|m| m.contains("passed over it")),
        "`{offered}`"
    );
}

/// A statement hiding emptied offers `unhide` on it, and the `context` form
/// in the enclosing braces: both run and find what was hidden (test.b, 92).
#[test]
fn the_unhide_offers_run() {
    let q = r#""c" { context hide("b"); "b" }"#;
    let said = message(TEST_INPUT_MODULES, q, "is empty because");
    assert!(said.contains(r#"(`"b" unhide`)"#), "{said}");
    let offered = spliced(q, r#"; "b" }"#, r#"; "b" unhide }"#);
    assert!(
        ids(TEST_INPUT_MODULES, &offered).contains(&92),
        "`{offered}`"
    );

    let q = r#"context hide("b"); "c" { "b" }"#;
    let said = message(TEST_INPUT_MODULES, q, "is empty because");
    assert!(
        said.contains(r#"`context unhide("b")` in the braces of `"c"`"#),
        "{said}"
    );
    let offered = spliced(q, r#""c" { "b" }"#, r#""c" { context unhide("b"); "b" }"#);
    assert!(
        ids(TEST_INPUT_MODULES, &offered).contains(&92),
        "`{offered}`"
    );
}

/// A `hide` on a statement that hides nothing it finds offers the hiding
/// as a `context` line of its braces: taken off the statement and put in
/// its braces beside what they hold, it runs.  (It offered
/// `"a" { context hide("b"); … }`, which does not parse.)
#[test]
fn the_context_hide_offer_runs_and_keeps_the_braces() {
    for (q, offered) in [
        (
            r#""a" hide("b") { context hide("b") }"#,
            r#""a" { context hide("b"); context hide("b") }"#,
        ),
        (
            r#""a" hide("b") { "c" }"#,
            r#""a" { context hide("b"); "c" }"#,
        ),
    ] {
        let said = message(TEST_INPUT_A, q, "hides nothing");
        assert!(!said.contains('…'), "{said}");
        assert!(
            said.contains(r#"take it off `"a"` and write `context hide("b")` on a line of them"#),
            "{said}"
        );
        ids(TEST_INPUT_A, offered);
    }
}

/// A general child that lists what a named sibling hides below offers `not`
/// of the sibling's tests, written on it: it runs.
#[test]
fn the_not_offer_runs() {
    let q = r#""c" { "b" { context hide("d") }; { { } } }"#;
    let said = message(TEST_INPUT_MODULES, q, "is also listed by");
    assert!(said.contains(r#"write `not "b"` there"#), "{said}");
    ids(
        TEST_INPUT_MODULES,
        &spliced(q, "; { { } }", r#"; not "b" { { } }"#),
    );
}

/// A role word that passed over references stating no role offers the same
/// statement with `refs` in place of the word: it runs and lists them.
#[test]
fn the_refs_offer_runs_in_place_of_the_role_word() {
    for (q, old, offer) in [
        (
            r#"{ calls "plain" }"#,
            r#"calls "plain""#,
            r#"refs "plain""#,
        ),
        (r#""caller" { calls }"#, "calls", "refs"),
        (
            r#""via" { calls or holds field { context calls or holds; func } }"#,
            "; func }",
            "; refs func }",
        ),
    ] {
        let said = message(TEST_INPUT_ROLE_WORDS, q, "without stating a role");
        let written = offer.trim_start_matches("; ").trim_end_matches(" }");
        assert!(
            said.contains(&format!("`{written}` in its place lists")),
            "`{q}`: {said}"
        );
        assert!(
            !said.contains('…'),
            "`{q}`: the offer is query text: {said}"
        );
        let offered = spliced(q, old, offer);
        assert!(
            !ids(TEST_INPUT_ROLE_WORDS, &offered).is_empty(),
            "`{offered}`"
        );
    }
}

/// A relationship word that lists only some relations offers the statement
/// with the word for the relation it passed over, and with no word: both run
/// and list it.
#[test]
fn the_relation_offers_run_in_place_of_the_word() {
    for (fixture, q, old, offers) in [
        (
            TEST_INPUT_ROLE_WORDS,
            r#"{ refs "my_read" }"#,
            r#"refs "my_read""#,
            [r#"holds "my_read""#, r#""my_read""#],
        ),
        (
            TEST_INPUT_RELATION_ROWS,
            r#"field("bare_slot") { refs unnest }"#,
            "refs unnest",
            ["holds unnest", "unnest"],
        ),
    ] {
        let said = message(fixture, q, "lists only");
        assert!(!said.contains('…'), "`{q}`: {said}");
        for offer in offers {
            assert!(said.contains(&format!("`{offer}`")), "`{q}`: {said}");
            let offered = spliced(q, old, offer);
            assert!(!ids(fixture, &offered).is_empty(), "`{offered}`");
        }
    }
}

/// The way through a slot is offered whole, and runs.
#[test]
fn the_slot_offer_runs() {
    let q = r#"{ calls "my_read" }"#;
    let said = message(TEST_INPUT_ROLE_WORDS, q, "goes through the slot");
    let offer = r#"{ calls field { holds "my_read" } }"#;
    assert!(said.contains(&format!("`{offer}`")), "{said}");
    assert!(!ids(TEST_INPUT_ROLE_WORDS, offer).is_empty());
}

/// The refusal of a type test on a match offers the form that finds what
/// holds one: it parses and runs.
#[test]
fn the_search_offer_runs() {
    let err = parse(r#"search("abc") func"#)
        .err()
        .expect("refused")
        .to_string();
    assert!(
        err.contains(r#"write `func { has search("abc") }`"#),
        "{err}"
    );
    ids(TEST_INPUT_SEARCH, r#"func { has search("abc") }"#);
}

/// A name that matched nothing is told the typed spellings that find it --
/// never one that, put in place of the name, the statement then refuses
/// (`not func "a"` was told `func("a")`: `not func func("a")` holds two type
/// expressions).
#[test]
fn a_spelling_offered_for_a_name_runs_in_its_place() {
    for q in [r#"not func "a""#, r#"data "a""#, r#""a" or "zzz""#] {
        let res = run_query(TEST_INPUT_A, q);
        for w in &res.warnings {
            for suggestion in &w.suggestions {
                let offered = spliced(q, r#""a""#, suggestion);
                if let Err(e) = run_query_err(TEST_INPUT_A, &offered) {
                    panic!("`{q}` offered `{suggestion}`: `{offered}` is refused: {e}");
                }
            }
        }
    }
}

/// The offered text between the backquotes after `write`, in order.
fn written_offers(said: &str) -> Vec<String> {
    let mut offers = Vec::new();
    let mut rest = said;
    while let Some(at) = rest.find("write `") {
        rest = &rest[at + "write `".len()..];
        let end = rest.find('`').expect("closed");
        offers.push(rest[..end].to_string());
        rest = &rest[end + 1..];
        // `… or `<second>` (…)`: the second form of the same offer.
        if let Some(second) =
            rest.strip_prefix(" (each kept only if its braces find something) or `")
        {
            let end = second.find('`').expect("closed");
            offers.push(second[..end].to_string());
            rest = &second[end + 1..];
        }
    }
    offers
}

/// A top-level statement that starts from nothing definite is refused,
/// offering the statement started from every match, with `some` in front
/// of the statements of its braces and without: each offer runs, and what
/// `some` keeps is among what the listing keeps (unit L4).
#[test]
fn the_start_from_all_offers_run() {
    for (q, expected) in [
        (
            r#"func { func }"#,
            vec!["all where func { some func }", "all where func { func }"],
        ),
        (r#"func"#, vec!["all where func"]),
        (r#"{ func }"#, vec!["all { some func }", "all { func }"]),
        (r#"_ { }"#, vec!["all { some }", "all { }"]),
        (
            r#"func { context func; { } }"#,
            vec![
                "all where func { context func; some { } }",
                "all where func { context func; { } }",
            ],
        ),
        (
            r#"func { some func }"#,
            vec!["all where func { some func }"],
        ),
        (r#"some func"#, vec!["all where func"]),
    ] {
        let said = match run_query_err(TEST_INPUT_A, q) {
            Ok(_) => panic!("`{q}` must be refused"),
            Err(e) => e.to_string(),
        };
        let offers = written_offers(&said);
        assert_eq!(offers, expected, "`{q}`: {said}");
        let found: Vec<Vec<i64>> = offers.iter().map(|o| ids(TEST_INPUT_A, o)).collect();
        assert!(!found[0].is_empty(), "`{}`", offers[0]);
        if let [some, listed] = found.as_slice() {
            assert!(some.iter().all(|id| listed.contains(id)), "`{q}`");
        }
    }
}
