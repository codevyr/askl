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

/// A word beside `forced` is refused, offering `forced(W)` (roadmap unit
/// L4b; it was a notice of a line the word passed over): in place of the
/// two, it runs and draws its line with no warning.  Every form is in
/// `drawn_word_test.rs`.
#[test]
fn the_forced_offer_runs() {
    let q = r#""other" { calls forced "my_read" }"#;
    let said = parse(q).err().expect("refused").to_string();
    assert!(
        said.contains(r#"write `forced(calls) "my_read"`"#),
        "{said}"
    );
    let offered = spliced(q, r#"calls forced "my_read""#, r#"forced(calls) "my_read""#);
    assert!(!ids(TEST_INPUT_ROLE_WORDS, &offered).is_empty());
    assert!(
        messages(TEST_INPUT_ROLE_WORDS, &offered).is_empty(),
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
/// `some` keeps is among what the optional statement keeps (unit L4).
#[test]
fn the_start_from_all_offers_run() {
    for (q, expected) in [
        (
            r#"func { func }"#,
            vec!["all where func { some func }", "all where func { func }"],
        ),
        (r#"func"#, vec!["all where func"]),
        (r#"{ func }"#, vec!["all { some func }", "all { func }"]),
        (r#"{ }"#, vec!["all { some }", "all { }"]),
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

/// Under the order law (unit L4b) the `context unhide( … )` that notice 7
/// offers for the enclosing braces finds what was hidden wherever it is
/// written among the lines of those braces: what it shows again is hidden
/// farther out, so it comes after it whatever the lines of the braces say.
#[test]
fn the_context_unhide_offer_runs_anywhere_in_its_braces() {
    let q = r#"context hide("b"); "c" { context hide("d"); "b" }"#;
    let said = message(TEST_INPUT_MODULES, q, "is empty because");
    assert!(
        said.contains(r#"`context unhide("b")` in the braces of `"c"`"#),
        "{said}"
    );
    for offered in [
        r#"context hide("b"); "c" { context unhide("b"); context hide("d"); "b" }"#,
        r#"context hide("b"); "c" { context hide("d"); context unhide("b"); "b" }"#,
        r#"context hide("b"); "c" { context hide("d"); "b"; context unhide("b") }"#,
    ] {
        assert!(
            ids(TEST_INPUT_MODULES, offered).contains(&92),
            "`{offered}`"
        );
    }
    // And `unhide` on the statement, which comes last.
    assert!(ids(
        TEST_INPUT_MODULES,
        r#"context hide("b"); "c" { context hide("d"); "b" unhide }"#
    )
    .contains(&92));
}

/// `func or calls` is refused, offering `W T` for a child that is both and
/// two sibling statements for either (`DECISIONS.md` §4b): each, spliced
/// into the query in place of the statement, runs, for any type word with
/// any relationship word, in either order.
#[test]
fn the_func_or_calls_offers_run() {
    for ty in ["func", "data", "field", "type"] {
        for word in [
            "calls", "has", "refs", "holds", "declares", "writes", "takes", "reads",
        ] {
            for expr in [format!("{ty} or {word}"), format!("{word} or {ty}")] {
                let statement = format!(r#"{expr} "a""#);
                let q = format!(r#""main" {{ {statement} }}"#);
                let said = match run_query_err(TEST_INPUT_A, &q) {
                    Ok(_) => panic!("`{q}` must be refused"),
                    Err(e) => e.to_string(),
                };
                let both = format!(r#"{word} {ty} "a""#);
                let either = format!(r#"{ty} "a"; {word} "a""#);
                assert!(
                    said.contains(&format!("write `{both}`"))
                        && said.contains(&format!("write two statements: `{either}`")),
                    "`{q}`: {said}"
                );
                for offer in [both, either] {
                    ids(TEST_INPUT_A, &spliced(&q, &statement, &offer));
                }
            }
        }
    }
}

/// A typed spelling offered for a name that matched nothing is offered only
/// where, put in the name's place, it keeps what the statement wrote and
/// finds something: `g"nomatch.*" and "IsSorted"` was offered
/// `func("IsSorted")` in place of the whole expression (dropping the glob),
/// and `project("other_project") "other.a"` was offered `func("other.a")`,
/// which the project still empties.  (Roadmap unit L3 recorded both.)
#[test]
fn a_spelling_is_offered_only_where_it_helps_in_place() {
    for (fixture, q, name) in [
        (
            crate::test_util::VERB_TEST,
            r#"g"nomatch.*" and "IsSorted""#,
            r#""IsSorted""#,
        ),
        (
            TEST_INPUT_MODULES,
            r#"project("other_project") "other.a""#,
            r#""other.a""#,
        ),
        (
            TEST_INPUT_MODULES,
            r#"context project("other_project"); "other.a""#,
            r#""other.a""#,
        ),
    ] {
        let res = run_query(fixture, q);
        for w in &res.warnings {
            for suggestion in &w.suggestions {
                assert_eq!(
                    w.span.as_str().trim(),
                    name,
                    "`{q}`: `{suggestion}` would stand in place of more than the name"
                );
                let offered = spliced(q, name, suggestion);
                assert!(
                    !ids(fixture, &offered).is_empty(),
                    "`{q}` offered `{suggestion}`: `{offered}` finds nothing"
                );
            }
        }
    }
    // Where a spelling does help, it is still offered, and runs.
    for q in [r#""/main.c""#, r#"project("test_project") "/main.c""#] {
        let res = run_query(TEST_INPUT_A, q);
        let offers: Vec<&String> = res.warnings.iter().flat_map(|w| &w.suggestions).collect();
        assert!(!offers.is_empty(), "`{q}`: {:?}", res.warnings);
        for offer in offers {
            let offered = spliced(q, r#""/main.c""#, offer);
            assert!(!ids(TEST_INPUT_A, &offered).is_empty(), "`{offered}`");
        }
    }
}

/// The query a slot notice offers: the last text between backquotes.
fn last_quoted(said: &str) -> String {
    let end = said.rfind('`').expect("a closing backquote");
    let start = said[..end].rfind('`').expect("an opening backquote");
    said[start + 1..end].to_string()
}

/// EVERY WAY THROUGH A SLOT A NOTICE OFFERS RUNS, whatever the optional
/// statement wrote in front of its words: offered as written, it is
/// accepted and lists something.  (`"multi" { some func { "leaf" } }` was
/// offered `… { calls field { holds some func { "leaf" } } }`, which the
/// engine refuses: `some` is written in front of its statement.)  The hop
/// stands in place of the statement, so a `some` in front of it stands in
/// front of each statement of the hop: the parent is still kept only if
/// what it asked for is found, now through the slot.
#[test]
fn every_slot_offer_runs() {
    for (fixture, q, offer) in [
        (
            TEST_INPUT_ROLE_WORDS,
            r#""multi" { func }"#,
            r#""multi" { calls field { holds func } }"#,
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#""multi" { func { "leaf" } }"#,
            r#""multi" { calls field { holds func { "leaf" } } }"#,
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#""multi" { some func { "leaf" } }"#,
            r#""multi" { some calls field { some holds func { "leaf" } } }"#,
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#""via" { some calls func }"#,
            r#""via" { some calls field { some holds func } }"#,
        ),
        (
            TEST_INPUT_ROLE_WORDS,
            r#"func "via" { context func }"#,
            r#"func "via" { context func; calls field { holds } }"#,
        ),
    ] {
        let said = message(fixture, q, "calls through");
        assert_eq!(last_quoted(&said), offer, "`{q}`: {said}");
        assert!(!ids(fixture, offer).is_empty(), "`{offer}`");
    }
}
