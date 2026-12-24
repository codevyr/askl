//! WHAT IS SAID ABOUT A STATEMENT UNDER `no` (units NO2, NO3): no notice
//! whose subject is a statement under `no` (the `no` statement or one in its
//! subtree), or whose offer would rewrite one, is said, by one condition,
//! `Statement::is_under_no`, asked by every producer (`statement::notices`,
//! `gather_warnings`, the empty-core note).  What `no` did not test is said
//! of the PARENT's answer, at the `no` statement's words, in the owner's
//! texts (unit NO3, `no_not_tested_test.rs`); everything else NO2 kept
//! from a statement under `no` stays unsaid, and so pinned here.  What is
//! said about the statements beside or above a `no` statement stays, and so
//! do the cut and budget sentences of what is shown.

use crate::statement::ExecutionResult;
use crate::test_util::{
    run_query, TEST_INPUT_ADVERSARIAL_CASES, TEST_INPUT_ROLE_WORDS, TEST_INPUT_SLOT_CHAIN,
};

fn said(res: &ExecutionResult) -> Vec<String> {
    res.warnings.iter().map(|w| w.message.clone()).collect()
}

/// Nothing `query` says holds any of `words`.
fn none_says(fixture: &str, query: &str, words: &[&str]) {
    let res = run_query(fixture, query);
    for message in said(&res) {
        for w in words {
            assert!(!message.contains(w), "`{query}` says {w:?}: {message}");
        }
    }
}

/// The slots the parent calls through (`slots_passed_over`): offered as a
/// rewrite of the `no` statement, which would mean "a slot that holds no
/// function".
#[test]
fn the_slots_passed_over_are_not_said_of_a_no_child() {
    none_says(
        TEST_INPUT_ROLE_WORDS,
        r#""multi" { no func }"#,
        &["slots that", "slot"],
    );
    none_says(
        TEST_INPUT_ROLE_WORDS,
        r#""multi" { no calls func }"#,
        &["slots that", "slot"],
    );
    none_says(
        TEST_INPUT_SLOT_CHAIN,
        r#""top" { no func }"#,
        &["slots that", "slot"],
    );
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
    none_says(
        TEST_INPUT_ROLE_WORDS,
        r#""multi" { no holds func }"#,
        &["related nothing"],
    );
    none_says(
        TEST_INPUT_ROLE_WORDS,
        r#""multi" { no declares func }"#,
        &["related nothing"],
    );
}

/// What a role word under `no` could not decide is said by unit NO3's one
/// sentence (choice 4), never by the positive sentences of `unstated_roles`
/// and their offers, which rewrite the `no` statement.
#[test]
fn an_unstated_role_under_no_is_not_told_here() {
    let words = ["states no roles", "passed over", "cannot match there"];
    none_says(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#""vfs_read" { no calls "rw_verify_area" }"#,
        &words,
    );
    none_says(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#""x" { no calls data }"#,
        &words,
    );
}

/// A hiding notice of a statement under `no` (here: an `unhide` that
/// reaches nothing) is not said; what its own words matched is said by
/// unit NO3's sentence, in place of the bare one.
#[test]
fn a_statement_under_no_says_nothing_of_its_own_words_or_hiding() {
    let res = run_query(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#""vfs_read" { no "kfreee" }"#,
    );
    assert_eq!(
        said(&res),
        vec![
            r#"`"kfreee"` matched no symbols, so `no "kfreee"` kept every `"vfs_read"`"#
                .to_string()
        ]
    );
    none_says(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#""vfs_read" { no unhide("q") func }"#,
        &["shows nothing again", "comes before it"],
    );
}

/// Above the `no` statement what was not asked of the listing is told, at
/// the listing's words (BN's sentence A), and it is not also said to have
/// found nothing.
#[test]
fn what_is_said_above_no_stays() {
    let res = run_query(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#"file("/include/fs.h") { has func { no "kfree" } }"#,
    );
    assert_eq!(
        said(&res),
        vec![
            "2 symbols in `has func` are only declared here, so `{ no \"kfree\" }` was not asked \
             of them: write `has func symbol` to ask their definitions."
                .to_string()
        ]
    );
}
