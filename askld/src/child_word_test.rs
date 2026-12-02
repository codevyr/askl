//! The relationship word moves to the child (roadmap unit L1c, `DECISIONS.md`
//! §1 "Relationship words", `9-edge-words.md`).
//!
//! **A relationship word says how its statement is reached from its
//! parent.**  It no longer describes the braces of the statement it is
//! written on: `"vfs_read" { calls func }` is what `vfs_read` calls, and
//! `{ calls "kfree" }` who calls `kfree`.  Each child has its own word; with
//! none, the line is any of the four.  A word on a top-level statement has no
//! parent and is refused, with both directions offered.

use crate::parser::parse;
use crate::test_util::{run_query, TEST_INPUT_REFERENCE_ROLES};
use std::collections::BTreeSet;

fn refusal(query: &str) -> String {
    match parse(query) {
        Ok(_) => panic!("`{query}` must be refused"),
        Err(e) => format!("{e}"),
    }
}

fn refused_saying(query: &str, said: &str) {
    let err = refusal(query);
    assert!(err.contains(said), "`{query}`: expected {said:?} in: {err}");
}

fn accepted(query: &str) {
    if let Err(e) = parse(query) {
        panic!("`{query}` must be accepted: {e}");
    }
}

/// The symbols of the answer, by name.
fn answer(query: &str) -> BTreeSet<String> {
    run_query(TEST_INPUT_REFERENCE_ROLES, query)
        .nodes
        .0
        .iter()
        .map(|node| node.symbol.name.clone())
        .collect()
}

fn names(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}

/// A top-level statement is reached from nothing, so a word on it says
/// nothing true; the refusal offers both directions in the query's own
/// terms.
#[test]
fn a_word_on_a_top_level_statement_is_refused_with_both_directions() {
    let both = r#"`{ calls "kfree" }` or `"kfree" { calls }`"#;
    refused_saying(r#"calls "kfree""#, both);
    refused_saying(r#""kfree" calls"#, both);
    // The November form: the word on the parent of the braces.
    refused_saying(r#"calls { "kfree" }"#, both);
    refused_saying(
        r#""vfs_read" calls { func }"#,
        r#"`"vfs_read" { calls func }` or `func { calls "vfs_read" }`"#,
    );
    // An expression of words is one relationship, refused as one.
    refused_saying(
        r#""kfree" calls or holds"#,
        r#"`{ calls or holds "kfree" }` or `"kfree" { calls or holds }`"#,
    );
    // Second statement of a query, after `;`.
    refused_saying(
        r#""a" { }; refs "b""#,
        r#"`{ refs "b" }` or `"b" { refs }`"#,
    );
    // The word is refused wherever it stands among the statement's terms.
    refused_saying(
        r#"func has "x""#,
        r#"`{ has func "x" }` or `func "x" { has }`"#,
    );
    // The whole message.
    refused_saying(
        r#"calls "kfree""#,
        r#"`calls` says how a statement is reached from its parent, and a top-level statement has none: write `{ calls "kfree" }` or `"kfree" { calls }`"#,
    );
    // `inherit(relationship)` moves with the word it carries.
    refused_saying(
        r#""a" has inherit(relationship) { "b" { "c" } }"#,
        r#"`has` says how a statement is reached from its parent, and a top-level statement has none: write `"a" { has inherit(relationship) "b" { "c" } }`"#,
    );
}

/// Inside braces a word is the child's own, and a statement that is only a
/// word is an unnamed child reached that way.
#[test]
fn a_word_inside_braces_is_accepted() {
    accepted(r#""vfs_read" { calls func }"#);
    accepted(r#"{ calls "kfree" }"#);
    accepted(r#""main" { has { calls } }"#);
    accepted(r#""main" { calls { } }"#);
    accepted(r#""main" { calls }"#);
    accepted(r#""a" { calls "b"; has "c"; "d" }"#);
}

/// The new capability: siblings with different words are each tested on
/// their own line.  `caller` calls `hook` and refers to `plain` with nothing
/// stated, so it is kept when the first is a call and the second a
/// reference, and dropped when `plain` must be called.
#[test]
fn siblings_with_different_words_are_each_tested_on_their_own_line() {
    assert_eq!(
        answer(r#""caller" { calls "hook"; refs "plain" }"#),
        names(&["caller", "hook", "plain"])
    );
    assert_eq!(
        answer(r#""caller" { refs "plain"; calls "hook" }"#),
        names(&["caller", "hook", "plain"])
    );
    assert_eq!(
        answer(r#""caller" { calls "hook"; calls "plain" }"#),
        names(&[])
    );
    assert_eq!(
        answer(r#""caller" { calls "plain"; refs "hook" }"#),
        names(&[])
    );
    // A word and none: the bare sibling is any of the four.
    assert_eq!(
        answer(r#""caller" { calls "hook"; "plain" }"#),
        names(&["caller", "hook", "plain"])
    );
    // Different words at two depths: `ops` has `slot`, which holds
    // `my_read`.
    assert_eq!(
        answer(r#""ops" { has "slot" { holds "my_read" } }"#),
        names(&["ops", "slot", "my_read"])
    );
    assert_eq!(
        answer(r#""ops" { has "slot" { calls "my_read" } }"#),
        names(&[])
    );
}

/// `"caller" { calls }` lists what `caller` calls: the word is the whole
/// statement, an unnamed child reached by a call.
#[test]
fn a_statement_that_is_only_a_word_is_an_unnamed_child() {
    assert_eq!(answer(r#""caller" { calls }"#), names(&["caller", "hook"]));
    assert_eq!(
        answer(r#""caller" { refs }"#),
        names(&["caller", "hook", "plain"])
    );
    // Listed: it never removes its parent.
    assert_eq!(answer(r#""plain" { calls }"#), names(&["plain"]));
}

/// The November nested form still parses, with the new meaning:
/// `"ops" { "slot" holds { "my_read" } }` used to say that `slot` holds
/// `my_read`; now `holds` says how `slot` is reached from `ops`, and `ops`
/// holds nothing.
#[test]
fn the_november_nested_form_has_the_new_meaning() {
    assert_eq!(
        answer(r#""ops" { "slot" holds { "my_read" } }"#),
        names(&[])
    );
    assert_eq!(
        answer(r#""ops" { "slot" { holds "my_read" } }"#),
        names(&["ops", "slot", "my_read"])
    );
}

/// `inherit(relationship)` (transitional, removed in L2b) carries the word
/// of the statement it is written on to every statement below it, until one
/// writes its own; `preamble` (removed in L2a) reaches every statement in
/// braces.
#[test]
fn the_transitional_carriers_carry_the_childs_own_word() {
    assert_eq!(
        answer(r#""ops" { has inherit(relationship) "slot" { "my_read" } }"#),
        names(&[])
    );
    assert_eq!(
        answer(r#""ops" { has inherit(relationship) "slot" { holds "my_read" } }"#),
        names(&["ops", "slot", "my_read"])
    );
    // Without `inherit`, the grandchild is bare again.
    assert_eq!(
        answer(r#""ops" { has "slot" { "my_read" } }"#),
        names(&["ops", "slot", "my_read"])
    );
    // A preamble's word holds for every statement in braces, never for a
    // top-level one, which relates to nothing.
    assert_eq!(
        answer(r#"preamble calls; "caller" { }"#),
        names(&["caller", "hook"])
    );
}
