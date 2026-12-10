//! `nested` and `unnest` choose what an optional statement shows, and never
//! what a relationship means (roadmap unit L3; `adversarial_test.rs` case 29).
//!
//! An optional statement (a statement outside the core, `statement/core.rs`)
//! shows what its neighbour relates to; `nested` shows the one level next to
//! it, `unnest` the folded symbols too.  A statement in the core (one that names
//! what to start from, or lies between two that do) is matched, and its lines
//! mean what their words mean, at any depth: `nested` written on it changes
//! nothing, and neither does any marker on a statement that names a start.
//! `unnest` on an unnamed statement in the core lets folded symbols take part,
//! as on an optional statement (roadmap unit L4b, `DECISIONS.md` §4b).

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

/// `unnest` acts on any unnamed statement, an optional statement or one that
/// lies between two names (`DECISIONS.md` §4b, decided by the user on
/// 2026-12-02; roadmap unit L4b): folded symbols stay out by default, and
/// `unnest` brings them in.  The folded `gen_g` (108) lies between `func_b` and
/// `data_g`.
#[test]
fn unnest_on_an_unnamed_statement_in_the_core_brings_folded_symbols_in() {
    assert_eq!(
        ids(r#"func("func_b") { has func { has "data_g" } }"#),
        Vec::<i64>::new()
    );
    for marked in [
        r#"func("func_b") { has unnest func { has "data_g" } }"#,
        r#"func("func_b") { context unnest; has func { has "data_g" } }"#,
    ] {
        assert_eq!(ids(marked), vec![104, 108, 109], "`{marked}`");
    }
}

/// The folded notice is true wherever it is said.  On an optional statement,
/// "Add `unnest` to list them" holds: the optional statement with `unnest`
/// lists them and does not say it again.  On an unnamed statement in the core it
/// is not said (roadmap unit L4b, OPEN): what `unnest` lets in there is kept
/// only if it relates to the statements around it, which the notice cannot tell
/// without a read of its own.
#[test]
fn what_the_folded_notice_offers_lists_them() {
    use crate::test_util::run_query;
    let folded_said = |q: &str| -> Vec<String> {
        run_query(TEST_INPUT_TYPE_FILTER, q)
            .warnings
            .iter()
            .map(|w| w.message.clone())
            .filter(|m| m.contains("folded (macro-generated)"))
            .collect()
    };
    for (q, statement) in [
        (r#"func("func_b") { func }"#, "func }"),
        (r#"file("file_x") { func }"#, "func }"),
    ] {
        let said = folded_said(q);
        assert_eq!(said.len(), 1, "`{q}`: {said:?}");
        let said = &said[0];
        assert!(said.contains("Add `unnest` to list"), "{said}");
        let offered = q.replacen(statement, &format!("unnest {statement}"), 1);
        let again = run_query(TEST_INPUT_TYPE_FILTER, &offered);
        let names: Vec<String> = again
            .nodes
            .0
            .iter()
            .map(|node| node.symbol.name.clone())
            .collect();
        let listed = said
            .split_once(": ")
            .and_then(|(_, rest)| rest.split_once(". Add"))
            .map(|(names, _)| names)
            .expect("the notice names what it left out");
        for left_out in listed.split('`').skip(1).step_by(2) {
            assert!(
                names.iter().any(|n| n == left_out),
                "`{offered}` lists `{left_out}` ({said}): {names:?}"
            );
        }
        assert!(folded_said(&offered).is_empty(), "`{offered}`");
    }
    for q in [
        r#"func("func_b") { has func { has "data_g" } }"#,
        r#"file("file_x") { func { has "data_g" } }"#,
    ] {
        assert!(folded_said(q).is_empty(), "`{q}`: {:?}", folded_said(q));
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

/// And on an optional statement the markers keep choosing what is shown: one
/// level with `nested`, the folded ones too with `unnest`.
#[test]
fn on_an_optional_statement_the_markers_choose_what_is_shown() {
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
