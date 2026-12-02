//! `nested` and `unnest` choose what a listing shows, and never what a
//! relationship means (roadmap unit L3; `adversarial_test.rs` case 29).
//!
//! A listing (a statement outside the core, `statement/core.rs`) shows what
//! its neighbour relates to; `nested` shows the one level next to it,
//! `unnest` the folded symbols too.  A statement in the core (one that names
//! what to start from, or lies between two that do) is matched, and its
//! lines mean what their words mean, at any depth: a marker written on it
//! changes nothing.

use crate::test_util::{run_query, TEST_INPUT_TYPE_FILTER};

/// The instances of the answer, sorted.
fn ids(query: &str) -> Vec<i64> {
    let mut ids: Vec<i64> = run_query(TEST_INPUT_TYPE_FILTER, query)
        .nodes
        .as_vec()
        .iter()
        .map(|id| (*id).into())
        .collect();
    ids.sort_unstable();
    ids
}

/// A statement between two named ones is in the core: `nested` on it does
/// not make `has` one level deep.  dir_root holds data_d three levels down,
/// through file_x and func_a; the file between them is found either way.
#[test]
fn nested_on_a_statement_in_the_core_changes_nothing() {
    let plain = ids(r#"dir("dir_root") { has file { has "data_d" } }"#);
    assert!(plain.contains(&102), "file_x is between them: {plain:?}");
    for marked in [
        r#"dir("dir_root") { has nested file { has "data_d" } }"#,
        r#"dir("dir_root") { context nested; has file { has "data_d" } }"#,
    ] {
        assert_eq!(ids(marked), plain, "`{marked}`");
    }
}

/// The same for `unnest`: a folded function between two named ones is no
/// more found with the marker than without it.
#[test]
fn unnest_on_a_statement_in_the_core_changes_nothing() {
    let plain = ids(r#"func("func_b") { has func { has "data_g" } }"#);
    for marked in [
        r#"func("func_b") { has unnest func { has "data_g" } }"#,
        r#"func("func_b") { context unnest; has func { has "data_g" } }"#,
    ] {
        assert_eq!(ids(marked), plain, "`{marked}`");
    }
}

/// A named statement finds what its name finds, marked or not.
#[test]
fn a_marker_on_a_named_statement_changes_nothing() {
    for (plain, marked) in [
        (
            r#"file("file_x") { has "data_d" }"#,
            r#"file("file_x") { has nested "data_d" }"#,
        ),
        (
            r#"file("file_x") { has "gen_g" }"#,
            r#"file("file_x") { has unnest "gen_g" }"#,
        ),
        (r#"func("func_a") { }"#, r#"nested func("func_a") { }"#),
    ] {
        assert_eq!(ids(marked), ids(plain), "`{marked}`");
    }
}

/// And on a listing the markers keep choosing what is shown: one level
/// with `nested`, the folded ones too with `unnest`.
#[test]
fn on_a_listing_the_markers_choose_what_is_shown() {
    let nested = ids(r#"nested { "data_d" }"#);
    assert!(nested.contains(&103), "func_a: {nested:?}");
    assert!(
        !nested.contains(&102),
        "file_x is two levels up: {nested:?}"
    );
    let plain = ids(r#"{ "data_d" }"#);
    assert!(
        plain.contains(&102),
        "the default lists the chain: {plain:?}"
    );
    let unnest = ids(r#"func("func_b") { unnest }"#);
    assert!(unnest.contains(&108), "gen_g is folded: {unnest:?}");
}
