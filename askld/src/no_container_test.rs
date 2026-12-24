//! `no` ASKS A CONTAINER AS ONE THING, AND A MIDDLE HOP IS PART OF THE TEST.
//!
//! 1. A container is one thing in all its places (`DECISIONS.md` §4g): its
//!    rows are its places over the files it holds and, as the C indexer
//!    writes a directory, its own SENTINEL row on the directory's object
//!    (`/sn` of the adversarial fixture, the shape of dev's
//!    `/linux/mm/kasan`).  `no` keeps the container only when no place of
//!    it reaches the child: its sentinel, which reaches nothing, does not
//!    keep it by itself.
//! 2. Inside `no` a statement is a listing only when it holds no start
//!    (`27-lens-d.md` §1): a middle hop with a start below it is part of
//!    the test, and means what it means with `some` written.

use crate::statement::ExecutionResult;
use crate::test_util::{run_query, run_query_err, TEST_INPUT_ADVERSARIAL_CASES};

const FIXTURE: &str = TEST_INPUT_ADVERSARIAL_CASES;

fn symbols(res: &ExecutionResult) -> Vec<i64> {
    let mut ids: Vec<i64> = res.nodes.0.iter().map(|n| n.symbol.id.into()).collect();
    ids.sort();
    ids.dedup();
    ids
}

fn said(res: &ExecutionResult) -> Vec<String> {
    res.warnings.iter().map(|w| w.message.clone()).collect()
}

/// /sn holds a.c, whose sn_a refers to sn_t, and b.c, which defines it:
/// by every word, a place of /sn reaches sn_t, so `no` keeps none.
#[test]
fn no_on_a_directory_tests_every_place_of_it() {
    let res = run_query(FIXTURE, r#"dir("/sn") { "sn_t" }"#);
    assert_eq!(symbols(&res), vec![4200, 4211]);
    for query in [
        r#"dir("/sn") { no "sn_t" }"#,
        r#"dir("/sn") { no has "sn_t" }"#,
        r#"dir("/sn") { no refs "sn_t" }"#,
        r#"dir("/sn") symbol { no "sn_t" }"#,
    ] {
        let res = run_query(FIXTURE, query);
        assert_eq!(
            symbols(&res),
            Vec::<i64>::new(),
            "`{query}`: {:?}",
            said(&res)
        );
    }
    let res = run_query(FIXTURE, r#"dir("/sn") { no "sn_t" }"#);
    assert_eq!(
        said(&res),
        vec![r#"every `dir("/sn")` relates to `"sn_t"`, so `no "sn_t"` keeps none"#.to_string()]
    );
}

/// Under a glob of directories: /sn2 relates to no sn_t and is kept, with
/// its sentinel and its place; /sn is not.
#[test]
fn no_under_a_glob_of_directories_keeps_only_those_without_the_line() {
    let res = run_query(FIXTURE, r#"dir(g"/sn*") { no "sn_t" }"#);
    assert_eq!(symbols(&res), vec![4201]);
    let res = run_query(FIXTURE, r#"dir(g"/sn*") { no refs "sn_t" }"#);
    assert_eq!(symbols(&res), vec![4201]);
}

/// A middle hop holds a start below it: it is part of the test, not a
/// listing.  mac_user2 reaches mac_t over MAC_U and MAC_T.
#[test]
fn a_middle_hop_under_no_is_part_of_the_test() {
    for query in [
        r#""mac_user2" { no refs macro { refs macro { calls "mac_t" } } }"#,
        r#""mac_user2" { no refs macro { some refs macro { calls "mac_t" } } }"#,
        r#""mac_user2" { no "MAC_U" { macro { "mac_t" } } }"#,
        r#""mac_user2" { no "MAC_U" { some macro { "mac_t" } } }"#,
    ] {
        let res = run_query(FIXTURE, query);
        assert_eq!(
            symbols(&res),
            Vec::<i64>::new(),
            "`{query}`: {:?}",
            said(&res)
        );
    }
    // One hop short, the same shapes keep it.
    let res = run_query(
        FIXTURE,
        r#""mac_user2" { no refs macro { calls "mac_t" } }"#,
    );
    assert_eq!(symbols(&res), vec![2306]);
}

/// What holds no start below it under `no` still only lists, and is
/// refused as before.
#[test]
fn a_statement_under_no_that_holds_no_start_is_still_a_listing() {
    let err = run_query_err(
        FIXTURE,
        r#""vfs_read" { no "kfree" { func { calls data } } }"#,
    )
    .map(|_| ())
    .unwrap_err()
    .to_string();
    assert!(
        err.contains(
            "`func` under `no` only lists, and nothing under `no` is shown: write `some func` \
             to make it part of the test"
        ),
        "{err}"
    );
}
