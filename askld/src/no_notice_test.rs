//! WHAT IS SAID ABOUT A STATEMENT UNDER `no` IS UNIT NO3'S (its texts are
//! the owner's).  Until then, no notice whose subject is a statement under
//! `no` (the `no` statement or one in its subtree), or whose offer would
//! rewrite one, is said: one condition, `Statement::is_under_no`, asked by
//! every producer (`statement::notices`, `gather_warnings`, the empty-core
//! note).  What is said about the statements beside or above a `no`
//! statement stays, and so do the cut and budget sentences of what is
//! shown.  No answer changes.

use crate::statement::ExecutionResult;
use crate::test_util::{
    run_query, TEST_INPUT_ADVERSARIAL_CASES, TEST_INPUT_ROLE_WORDS, TEST_INPUT_SLOT_CHAIN,
};

fn said(res: &ExecutionResult) -> Vec<String> {
    res.warnings.iter().map(|w| w.message.clone()).collect()
}

fn nothing_said(fixture: &str, query: &str) {
    let res = run_query(fixture, query);
    assert!(res.warnings.is_empty(), "`{query}`: {:?}", said(&res));
}

/// The slots the parent calls through (`slots_passed_over`): offered as a
/// rewrite of the `no` statement, which would mean "a slot that holds no
/// function".
#[test]
fn the_slots_passed_over_are_not_said_of_a_no_child() {
    nothing_said(TEST_INPUT_ROLE_WORDS, r#""multi" { no func }"#);
    nothing_said(TEST_INPUT_ROLE_WORDS, r#""multi" { no calls func }"#);
    nothing_said(TEST_INPUT_SLOT_CHAIN, r#""top" { no func }"#);
    // Beside it, the listing is still told.
    let res = run_query(TEST_INPUT_ROLE_WORDS, r#""multi" { func }"#);
    assert!(
        said(&res).iter().any(|m| m.contains("slots that")),
        "{:?}",
        said(&res)
    );
}

/// A relation word the parent cannot be the source of (`not_a_source`):
/// under `no`, relating to nothing is what keeps the parent.
#[test]
fn a_relation_word_under_no_is_not_told_it_related_nothing() {
    nothing_said(TEST_INPUT_ROLE_WORDS, r#""multi" { no holds func }"#);
    nothing_said(TEST_INPUT_ROLE_WORDS, r#""multi" { no declares func }"#);
}

/// What a role word under `no` could not decide (`unstated_roles`): choice
/// 4's count is carried for NO3, and its sentences offer `refs` in place of
/// the word, a rewrite of the `no` statement.
#[test]
fn an_unstated_role_under_no_is_not_told_here() {
    nothing_said(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#""vfs_read" { no calls "rw_verify_area" }"#,
    );
    nothing_said(TEST_INPUT_ADVERSARIAL_CASES, r#""x" { no calls data }"#);
}

/// The no-match notice of a statement's own words, and a hiding notice, of
/// a statement under `no`.
#[test]
fn a_statement_under_no_says_nothing_of_its_own_words_or_hiding() {
    nothing_said(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#""vfs_read" { no "kfreee" }"#,
    );
    nothing_said(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#""vfs_read" { no unhide("q") func }"#,
    );
}

/// Above the `no` statement the listing that found nothing is still told.
#[test]
fn what_is_said_above_no_stays() {
    let res = run_query(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#"file("/include/fs.h") { has func { no "kfree" } }"#,
    );
    assert_eq!(
        said(&res),
        vec!["`has func` found nothing that relates to `file(\"/include/fs.h\")`".to_string()]
    );
}
