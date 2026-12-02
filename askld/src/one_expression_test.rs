//! One expression per kind per statement (roadmap unit L1, `DECISIONS.md`
//! §1): two expressions of one kind side by side are refused with both ways
//! to join them; different kinds side by side mean `and`, in any order; a
//! conjunction that can never match is refused with the `or` to write; `or`
//! across kinds, and between a name and a type word, is accepted.

use crate::parser::parse;
use crate::test_util::{run_query, run_query_err, TEST_INPUT_A, VERB_TEST};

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

fn ids(input: &str, query: &str) -> Vec<i64> {
    let res = run_query(input, query);
    let mut ids: Vec<i64> = res.nodes.as_vec().iter().map(|id| (*id).into()).collect();
    ids.sort();
    ids
}

/// The message names the kind, the user's own terms, and both joins.
fn refused_with_both_joins(query: &str, kind: &str, and: &str, or: &str) -> String {
    let err = refusal(query);
    for part in [
        format!("two {kind} expressions side by side"),
        format!("`{and}`"),
        format!("`{or}`"),
    ] {
        assert!(
            err.contains(&part),
            "`{query}`: expected {part:?} in: {err}"
        );
    }
    err
}

#[test]
fn two_names_side_by_side_are_refused_with_both_ways_to_join_them() {
    let err = refusal(r#""read" "write""#);
    assert!(
        err.contains(
            "two name expressions side by side, `\"read\"` and `\"write\"`: a statement holds \
             one expression of each kind. Join them with `and` (all hold) or with `or` (any \
             holds): `\"read\" and \"write\"`, or `\"read\" or \"write\"` (`\"read\" and \
             \"write\"` can never match: a symbol has one name)"
        ),
        "{err}"
    );
    // Two globs can both match: no note.
    let err = refused_with_both_joins(
        r#"g"vfs_*" g"*_read""#,
        "name",
        r#"g"vfs_*" and g"*_read""#,
        r#"g"vfs_*" or g"*_read""#,
    );
    assert!(!err.contains("never"), "{err}");
    // The decision's own example.
    refused_with_both_joins(
        r#""main" not "len""#,
        "name",
        r#""main" and not "len""#,
        r#""main" or not "len""#,
    );
    refused_with_both_joins(
        r#"not "a" not "b""#,
        "name",
        r#"not "a" and not "b""#,
        r#"not "a" or not "b""#,
    );
    // Three of a kind: all of them, both ways.
    refused_with_both_joins(
        r#""a" "b" "c""#,
        "name",
        r#""a" and "b" and "c""#,
        r#""a" or "b" or "c""#,
    );
    // A typed name is a name (and a type).
    refused_with_both_joins(
        r#"func("foo") "tar""#,
        "name",
        r#"func("foo") and "tar""#,
        r#"func("foo") or "tar""#,
    );
    refused_with_both_joins(
        r#""p" { func("foo") func("tar") }"#,
        "type",
        r#"func("foo") and func("tar")"#,
        r#"func("foo") or func("tar")"#,
    );
    refused_with_both_joins(
        r#"filter("compound_name", "x") "y""#,
        "name",
        r#"filter("compound_name", "x") and "y""#,
        r#"filter("compound_name", "x") or "y""#,
    );
}

#[test]
fn two_type_words_side_by_side_are_refused_with_both_ways_to_join_them() {
    let err = refused_with_both_joins(
        r#""foo" { macro func }"#,
        "type",
        "macro and func",
        "macro or func",
    );
    assert!(
        err.contains("(`macro and func` can never match: a symbol has one type)"),
        "{err}"
    );
    refused_with_both_joins(
        r#"data func("foo")"#,
        "type",
        r#"data and func("foo")"#,
        r#"data or func("foo")"#,
    );
    // An `or` joined with `and` keeps its meaning: parentheses.
    refused_with_both_joins(
        r#"("foo" or func) data"#,
        "type",
        r#"("foo" or func) and data"#,
        r#"("foo" or func) or data"#,
    );
    refused_with_both_joins(
        r#""foo" or func data"#,
        "type",
        r#"("foo" or func) and data"#,
        r#""foo" or func or data"#,
    );
    // The explicit filter is a type expression too.
    refused_with_both_joins(
        r#"filter("type", "func") filter("type", "mod") "foo""#,
        "type",
        r#"filter("type", "func") and filter("type", "mod")"#,
        r#"filter("type", "func") or filter("type", "mod")"#,
    );
    // A group that names a type and a later type word.
    refusal(r#"func("a") or method("a") data"#);
}

#[test]
fn two_projects_or_two_packages_side_by_side_are_refused() {
    // The later used to replace the earlier, silently.
    let err = refused_with_both_joins(
        r#"project("a") project("b") "foo""#,
        "project",
        r#"project("a") and project("b")"#,
        r#"project("a") or project("b")"#,
    );
    assert!(err.contains("a symbol is in one project"), "{err}");
    refused_with_both_joins(
        r#"package("fmt") package("os") "foo""#,
        "package",
        r#"package("fmt") and package("os")"#,
        r#"package("fmt") or package("os")"#,
    );
    // On a `context` line too; and two `context` lines of one kind are
    // refused (`context_line_test`).
    refusal(r#"context project("a") project("b"); "foo""#);
    refusal(r#"context project("a"); context project("b"); "foo""#);
}

#[test]
fn two_relationship_words_side_by_side_are_refused_with_both_ways_to_join_them() {
    refused_with_both_joins(
        r#""foo" { has refs }"#,
        "relationship",
        "has and refs",
        "has or refs",
    );
    refused_with_both_joins(
        r#""foo" { calls or writes holds }"#,
        "relationship",
        "(calls or writes) and holds",
        "calls or writes or holds",
    );
}

#[test]
fn different_kinds_side_by_side_mean_and_in_any_order() {
    for (a, b) in [
        (r#"func "tar""#, r#""tar" func"#),
        (
            r#"project("test_project") func("tar")"#,
            r#"func("tar") project("test_project")"#,
        ),
        (
            r#""foo" { data "config.Debug" }"#,
            r#""foo" { "config.Debug" data }"#,
        ),
    ] {
        assert_eq!(ids(VERB_TEST, a), ids(VERB_TEST, b), "`{a}` and `{b}`");
    }
    assert_eq!(
        ids(VERB_TEST, r#""foo" { data "config.Debug" }"#),
        vec![91, 97]
    );
    // ... and side by side is `and`: one expression with `and` is the same.
    assert_eq!(
        ids(VERB_TEST, r#""foo" { data and "config.Debug" }"#),
        vec![91, 97]
    );
    assert_eq!(
        ids(VERB_TEST, r#"project("test_project") and func("tar")"#),
        ids(VERB_TEST, r#"project("test_project") func("tar")"#)
    );
}

#[test]
fn or_across_kinds_and_between_a_name_and_a_type_word_is_accepted() {
    // foo relates to foo.bar (a function) and config.Debug (data).
    assert_eq!(
        ids(VERB_TEST, r#""foo" { "foo.bar" or data }"#),
        vec![91, 92, 97]
    );
    assert_eq!(
        ids(VERB_TEST, r#""foo" { project("no_such_project") or data }"#),
        vec![91, 97]
    );
    assert_eq!(
        ids(VERB_TEST, r#""foo" { data or func }"#),
        vec![91, 92, 97]
    );
    // A name that is one part of an `or` is a test like the type beside it,
    // in every read that lists: main calls a and b, and only a is named.
    assert_eq!(
        ids(TEST_INPUT_A, r#""main" { "a" or data }"#),
        vec![91, 942]
    );
    // And going up: the callers of a that are main or data.
    assert_eq!(
        ids(TEST_INPUT_A, r#""main" or data { "a" }"#),
        vec![91, 942]
    );
    accepted(r#"project("a") or func { "x" }"#);
    accepted(r#"(func or data) g"vfs_*""#);
    // A disjunction is a start only when each part is: `"foo" or func` is
    // every function and foo, which no name bounds, so alone it selects
    // nothing (as `func` alone does).
    let err = match run_query_err(VERB_TEST, r#""foo" or func"#) {
        Err(e) => format!("{e:#}"),
        Ok(_) => panic!("`\"foo\" or func` alone must not run"),
    };
    assert!(err.contains("selects nothing"), "{err}");
}

#[test]
fn a_conjunction_that_can_never_match_is_refused_with_the_or_to_write() {
    let err = refusal(r#""foo" and "tar""#);
    assert!(
        err.contains(
            "`\"foo\" and \"tar\"` can never match: a symbol has one name. To accept either, \
             write `\"foo\" or \"tar\"`"
        ),
        "{err}"
    );
    let err = refusal(r#""p" { func and data }"#);
    assert!(
        err.contains(
            "`func and data` can never match: a symbol has one type. To accept either, write \
             `func or data`"
        ),
        "{err}"
    );
    let err = refusal(r#"project("a") and project("b") "x""#);
    assert!(
        err.contains("To accept either, write `project(\"a\") or project(\"b\")`"),
        "{err}"
    );
    let err = refusal(r#"func("foo") and data "x""#);
    assert!(err.contains("a symbol has one type"), "{err}");
    // Also as one disjunct of a larger expression, and under `not`.
    let err = refusal(r#"("foo" and "tar") or "foo.bar""#);
    assert!(err.contains("write `\"foo\" or \"tar\"`"), "{err}");
    let err = refusal(r#""foo" or "tar" and "foobar""#);
    assert!(err.contains("write `\"tar\" or \"foobar\"`"), "{err}");
    let err = refusal(r#""x" { not ("foo" and "tar") }"#);
    assert!(err.contains("can never match"), "{err}");
    // A part that may match keeps the conjunction.
    accepted(r#"package("k8s.io") and package("k8s.io/klog/v2") "x""#);
    accepted(r#"g"vfs_*" and g"*_read""#);
    // A compound name matches its components anywhere in the full name, so
    // it can match beside a leaf name.
    accepted(r#""cmd/kueue.main" and "main""#);
    accepted(r#"("foo" or "tar") and "tar""#);
    accepted(r#"func and not data "x""#);
}

#[test]
fn what_has_no_kind_stays_beside_anything() {
    // `ignore` is a hiding (unit L2b makes it `context hide(…)`), and
    // hidings add up.
    accepted(r#""foo" ignore("tar")"#);
    accepted(r#"ignore("a") ignore("b") "foo""#);
    // Statement words.
    accepted(r#""foo" @l limits(symbols=5) unnest { }"#);
    accepted(r#"func inherit(type) "foo" { data }"#);
}

#[test]
fn a_carried_value_is_still_replaced_by_an_own_one_of_its_kind() {
    // Until unit L2b: `inherit(type)` carries `func`, and the child's own
    // `data` replaces it.
    assert_eq!(
        ids(VERB_TEST, r#"func inherit(type) "foo" { data }"#),
        vec![91, 97]
    );
    // A project carries, and a child's own project replaces it.
    assert_eq!(
        ids(
            VERB_TEST,
            r#"project("test_project") "foo" { project("no_such_project") }"#
        ),
        vec![91]
    );
}
