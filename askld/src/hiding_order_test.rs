//! Hiding words are applied in order, and the last word that covers a symbol
//! decides (`DECISIONS.md` §4b, decided by the user on 2026-12-02; roadmap
//! unit L4b).
//!
//! The order: farther-out blocks first; within a block, the hiding words of
//! its `context` lines as written (lines in source order, words left to
//! right); then a statement's own words as written.  Folded from "everything
//! visible": `hide(X)` hides what X selects, `unhide(B)` shows what B
//! selects, a bare `unhide` shows everything.  One test per row of the
//! decision's examples, then the key, the record and the notice.

use crate::parser::parse;
use crate::statement::Statement;
use crate::test_util::{run_query, run_query_err, TEST_INPUT_MODULES};
use sha2::{Digest, Sha256};
use std::rc::Rc;

// On the modules fixture: `test.main` (942) calls `test.a` (91) and `test.b`
// (92); `test.a` calls `test.b`; `test.c` (93) calls `test.b`; `test.b` calls
// `test.d` (94); `other.main` (242) calls `other.a` (201), which calls
// `other.b` (202).

/// The instances of the answer, sorted; a panic when refused.
fn ids(query: &str) -> Vec<i64> {
    let res = match run_query_err(TEST_INPUT_MODULES, query) {
        Ok(res) => res,
        Err(e) => panic!("`{query}` must run: {e}"),
    };
    let mut ids: Vec<i64> = res.nodes.as_vec().iter().map(|id| (*id).into()).collect();
    ids.sort();
    ids
}

/// The messages of the answer about an `unhide` that shows nothing.
fn shows_nothing(query: &str) -> Vec<String> {
    run_query(TEST_INPUT_MODULES, query)
        .warnings
        .iter()
        .map(|w| w.message.clone())
        .filter(|m| m.contains("shows nothing again"))
        .collect()
}

/// The deepest first statement of `query`.
fn deepest(query: &str) -> Rc<Statement> {
    let root = parse(query).unwrap_or_else(|e| panic!("`{query}` parses: {e}"));
    let mut deepest = root;
    while let Some(next) = deepest.scope().statements().find(|s| !s.is_context_line()) {
        deepest = next;
    }
    deepest
}

fn conjunction_key(statement: &Statement) -> [u8; 32] {
    let mut h = Sha256::new();
    statement.predicate().conjunction().hash_into(&mut h);
    h.finalize().into()
}

/// Row 1: `context hide(X) unhide(X)` shows X: the `unhide` comes later.
#[test]
fn an_unhide_after_a_hide_on_one_line_shows_it() {
    assert_eq!(
        ids(r#"context hide(package("test")) unhide(package("test")); "c""#),
        vec![93]
    );
    assert_eq!(
        ids(r#""c" { context hide("b") unhide("b"); { } }"#),
        vec![92, 93, 94]
    );
    // Two lines of one block: the later line is later.
    assert_eq!(
        ids(r#""c" { context hide("b"); context unhide("b"); { } }"#),
        vec![92, 93, 94]
    );
    // A statement's own words, in written order.
    assert_eq!(ids(r#""c" hide("c") unhide("c")"#), vec![93]);
}

/// Row 2: `context unhide(X) hide(X)` hides X: the `hide` comes later.
#[test]
fn a_hide_after_an_unhide_hides_it() {
    assert_eq!(
        ids(r#"context unhide(package("test")) hide(package("test")); "c""#),
        Vec::<i64>::new()
    );
    assert_eq!(
        ids(r#"context hide("b"); "c" { context unhide("b") hide("b"); { } }"#),
        vec![93]
    );
    assert_eq!(ids(r#""c" unhide("c") hide("c")"#), Vec::<i64>::new());
}

/// Row 3: `unhide(B)` after `hide(X)` takes B out of X, by set: `b` out of a
/// hidden `package("test")`, `d` of the same package stays hidden.
#[test]
fn an_unhide_after_a_hide_takes_its_set_out_of_it() {
    assert_eq!(
        ids(r#""c" unhide { context hide(package("test")) unhide("b"); { } }"#),
        vec![92, 93]
    );
    assert_eq!(
        ids(r#""c" unhide { context hide(package("test")) unhide("b"); { { } } }"#),
        vec![92, 93]
    );
    assert_eq!(
        ids(r#""c" unhide { context hide(package("test")) unhide("b" or "d"); { { } } }"#),
        vec![92, 93, 94]
    );
}

/// Row 4: `context unhide hide(X)` shows again what was hidden outside, then
/// hides X; at the top level the `unhide` has nothing before it.
#[test]
fn a_bare_unhide_then_a_hide_hides_only_the_later_one() {
    assert_eq!(
        ids(r#"context hide("b"); "c" { context unhide hide("d"); { { } } }"#),
        vec![92, 93]
    );
    assert_eq!(ids(r#"context unhide hide("b"); "c" { { } }"#), vec![93]);
}

/// Row 5: `context hide(X) unhide` shows everything.
#[test]
fn a_hide_then_a_bare_unhide_shows_everything() {
    assert_eq!(
        ids(r#""c" { context hide("b") unhide; { } }"#),
        vec![92, 93, 94]
    );
    assert_eq!(
        ids(r#"context hide("d"); "c" { context hide("b") unhide; { { } } }"#),
        ids(r#""c" { { { } } }"#)
    );
    assert_eq!(
        ids(r#"context hide(package("test")) unhide; "c""#),
        vec![93]
    );
}

/// A `context` line holds for every statement of its block wherever it
/// stands relative to the statements; written order matters only among
/// hiding words.
#[test]
fn a_line_holds_for_its_block_wherever_it_stands() {
    assert_eq!(
        ids(r#""c" { { }; context hide("b") }"#),
        ids(r#""c" { context hide("b"); { } }"#)
    );
    assert_eq!(
        ids(r#""c" { context hide("b"); { }; context unhide("b") }"#),
        vec![92, 93, 94]
    );
    assert_eq!(
        ids(r#""c" { context unhide("b"); { }; context hide("b") }"#),
        vec![93]
    );
}

/// The same words in another order give another set, and so another
/// predicate, and so another key of every read and layer.
#[test]
fn the_same_words_in_another_order_have_another_key() {
    let one = deepest(r#""c" { context hide("b") unhide("b"); { } }"#);
    let other = deepest(r#""c" { context unhide("b") hide("b"); { } }"#);
    assert_ne!(conjunction_key(&one), conjunction_key(&other));
    let lines = deepest(r#""c" { context hide("b"); context unhide("b"); { } }"#);
    let lines_other = deepest(r#""c" { context unhide("b"); context hide("b"); { } }"#);
    assert_ne!(conjunction_key(&lines), conjunction_key(&lines_other));
    // A hiding shown again by a later bare `unhide` is no term at all.
    assert_eq!(
        conjunction_key(&deepest(r#""c" { context hide("b") unhide; { } }"#)),
        conjunction_key(&deepest(r#""c" { { } }"#))
    );
}

/// The compiled set is linear in what was written: each entry once.
#[test]
fn each_word_is_compiled_once() {
    let q = r#""c" { context hide("b") unhide("b") hide("d") unhide("d") hide("b"); { } }"#;
    let text = format!("{:?}", deepest(q).predicate().conjunction());
    assert_eq!(text.matches("\"b\"").count(), 3, "{text}");
    assert_eq!(text.matches("\"d\"").count(), 2, "{text}");
}

/// The record lists the hiding words in the order they apply: farther-out
/// lines first, then the lines of the block in source order, words left to
/// right.
#[test]
fn the_record_lists_the_words_in_the_order_they_apply() {
    let q = r#"context hide("x"); "c" { context unhide("x") hide("d"); context hide("b"); { } }"#;
    let record = deepest(q).context().clone();
    let words: Vec<String> = record
        .hiding()
        .iter()
        .map(|w| w.place().as_str().trim().to_string())
        .collect();
    assert_eq!(
        words,
        vec![
            r#"hide("x")"#,
            r#"unhide("x")"#,
            r#"hide("d")"#,
            r#"hide("b")"#
        ]
    );
}

/// An `unhide` with nothing hidden before it is accepted at the top level,
/// as everywhere, and gets the notice; one with a hiding before it on the
/// same line does not.
#[test]
fn an_unhide_with_nothing_hidden_before_it_is_a_notice_at_the_top_level_too() {
    assert_eq!(
        shows_nothing(r#"context unhide; "c""#),
        vec!["`unhide` (line 1) shows nothing again: no `hide` comes before it".to_string()]
    );
    assert_eq!(
        shows_nothing(r#"context unhide(package("test")) hide(package("test")); "c""#),
        vec![
            "`unhide(package(\"test\"))` (line 1) shows nothing again: no `hide` comes before it"
                .to_string()
        ]
    );
    assert!(
        shows_nothing(r#"context hide(package("test")) unhide(package("test")); "c""#).is_empty()
    );
    assert!(shows_nothing(r#""c" { context hide("b") unhide("b"); { } }"#).is_empty());
    // A bare `unhide` before it already shows everything.
    assert_eq!(
        shows_nothing(r#""c" { context hide("b") unhide unhide("b"); { } }"#),
        vec![
            "`unhide(\"b\")` (line 1) shows nothing again: `unhide` (line 1) before it already \
             shows everything"
                .to_string()
        ]
    );
}
