//! `no` in the reference evaluator (unit NO1; `DECISIONS.md` §4j; the
//! module doc's point 9): the `no` child's subtree is resolved by itself,
//! then the parent keeps the things from which no line its word admits runs,
//! from a place that starts one, to what the child ended with.  What `no`
//! tested is not drawn.
//!
//! The adversarial cases 5, 6, 9, 18 and 19 (`adversarial_test.rs`) with the
//! answers of the roadmap's table (`26-roadmap.md`, "The 24 ignored cases
//! against §4j"): the engine runs them from unit NO2, the oracle answers them
//! now.  Ids are the fixture's (`sql/test_input_adversarial_cases.sql`).

use super::{reference_answer, ReferenceAnswer, StatementAnswer};
use crate::test_util::TEST_INPUT_ADVERSARIAL_CASES;
use std::collections::BTreeSet;

fn adversarial(query: &str) -> ReferenceAnswer {
    reference_answer(TEST_INPUT_ADVERSARIAL_CASES, query).unwrap_or_else(|e| panic!("{query}: {e}"))
}

fn ids(ids: &[i64]) -> BTreeSet<i64> {
    ids.iter().copied().collect()
}

/// A statement under `no` ends with nothing in the answer and is not drawn.
fn tested_only(s: &StatementAnswer) {
    assert!(s.instances.is_empty(), "`no` adds no rows: {s:?}");
    assert!(!s.drawn, "what `no` tested is not drawn: {s:?}");
}

// Symbol ids of the fixture (its header has the whole map).
const VFS_READ: i64 = 1;
const RET: i64 = 2;
const RW_VERIFY_AREA: i64 = 3;
const VFS_READV: i64 = 5;
const KSYS_READ: i64 = 6;
const VFS_FSYNC: i64 = 7;
const F_POS: i64 = 8;
const IOV: i64 = 9;
const FSYNC_DATA: i64 = 12;
const READ_WRITE_C: i64 = 10001;
const P_FN: i64 = 601;
const A_FN: i64 = 602;

/// Case 5: driven from the seven `vfs_*` instances, exact: vfs_read,
/// vfs_readv, vfs_fsync.  The prototype of vfs_read (instance 11) has no
/// body: it is not asked, so not kept.
#[test]
fn case_5_no_keeps_the_parents_without_the_line() {
    let a = adversarial(r#"func(g"vfs_*") { no "kfree" }"#);
    let parent = a.of(r#"func(g"vfs_*")"#);
    assert_eq!(parent.symbols, ids(&[VFS_READ, VFS_READV, VFS_FSYNC]));
    assert!(!parent.instances.contains(&11), "{parent:?}");
    tested_only(a.of(r#"no "kfree""#));
}

/// Case 6: under a containment child, the functions of read_write.c that do
/// not refer to kfree, and the file.
#[test]
fn case_6_no_under_a_containment_child() {
    let a = adversarial(r#"file("/fs/read_write.c") { has func { no "kfree" } }"#);
    assert_eq!(
        a.of(r#"file("/fs/read_write.c")"#).symbols,
        ids(&[READ_WRITE_C])
    );
    assert_eq!(
        a.of("has func").symbols,
        ids(&[VFS_READ, RW_VERIFY_AREA, VFS_READV, KSYS_READ, VFS_FSYNC])
    );
    tested_only(a.of(r#"no "kfree""#));
}

/// Case 9: the definition of vfs_read (10) is asked and has the line; the
/// prototype (11) is not asked: empty.  hyperv_cleanup: the __weak default's
/// body (200) alone.
#[test]
fn case_9_no_ranges_over_bodies() {
    let a = adversarial(r#"func("vfs_read") { no "rw_verify_area" }"#);
    assert_eq!(a.of(r#"func("vfs_read")"#).instances, ids(&[]));

    let a = adversarial(r#"func("hyperv_cleanup") { no "hv_set_msr" }"#);
    assert_eq!(a.of(r#"func("hyperv_cleanup")"#).instances, ids(&[200]));
}

/// Case 18: the `no` subtree is resolved first: `b` keeps only the b_fn of
/// p.c (which refers to c_fn); p_fn refers to the other b_fn, so it is kept.
#[test]
fn case_18_a_no_subtree_is_resolved_before_its_antijoin() {
    let a = adversarial(r#""p_fn" { "a_fn" ; no "b_fn" { "c_fn" } }"#);
    assert_eq!(a.of(r#""p_fn""#).symbols, ids(&[P_FN]));
    assert_eq!(a.of(r#""a_fn""#).symbols, ids(&[A_FN]));
    tested_only(a.of(r#"no "b_fn""#));
    tested_only(a.of(r#""c_fn""#));
}

/// Case 19: an optional sibling lists from the survivors of `no` only.
#[test]
fn case_19_an_optional_statement_lists_only_the_survivors() {
    let a = adversarial(r#"func("vfs_read") { no "kfree" ; data }"#);
    assert_eq!(a.of(r#"func("vfs_read")"#).symbols, ids(&[VFS_READ]));
    assert_eq!(a.of("data").symbols, ids(&[RET, F_POS]));

    let a = adversarial(r#"func(g"vfs_*") { no "kfree" ; data }"#);
    assert_eq!(
        a.of(r#"func(g"vfs_*")"#).symbols,
        ids(&[VFS_READ, VFS_READV, VFS_FSYNC])
    );
    assert_eq!(a.of("data").symbols, ids(&[RET, F_POS, IOV, FSYNC_DATA]));
}

/// Choice 4's side, taken now (its notice is NO3's): vfs_read's line to
/// rw_verify_area states no role, so whether it is a call is unknown, and
/// vfs_read is not kept under `no calls` (case 10's answer).
#[test]
fn a_line_that_states_no_role_counts_under_no_calls() {
    let a = adversarial(r#""vfs_read" { no calls "rw_verify_area" }"#);
    assert_eq!(a.of(r#""vfs_read""#).instances, ids(&[]));
}

/// /body (`body_rule.rs`): bd_fn has a definition 40010 (calls bd_callee,
/// names bd_type) and a prototype 40011 (names bd_type); bd_ext is only
/// declared (40041).  Unmarked, a place without a body is never kept
/// through `no`; under `symbol` the symbol is asked as a whole, and a
/// symbol without a body is not kept.
#[test]
fn no_keeps_only_what_was_asked() {
    let instances =
        |query: &str, statement: &str| adversarial(query).of(statement).instances.clone();
    // The prototype 40011 has no line to kfree, and is not asked.
    assert_eq!(
        instances(r#"func("bd_fn") { no "kfree" }"#, r#"func("bd_fn")"#),
        ids(&[40010])
    );
    // The definition has the line; the prototype is not asked: empty.
    assert_eq!(
        instances(r#"func("bd_fn") { no "bd_callee" }"#, r#"func("bd_fn")"#),
        ids(&[])
    );
    // Only declared: not asked, marked or not.
    assert_eq!(
        instances(r#"func("bd_ext") { no "kfree" }"#, r#"func("bd_ext")"#),
        ids(&[])
    );
    assert_eq!(
        instances(
            r#"func("bd_ext") symbol { no "kfree" }"#,
            r#"func("bd_ext") symbol"#
        ),
        ids(&[])
    );
    // Under `symbol` bd_fn is asked as a whole and keeps its instances.
    assert_eq!(
        instances(
            r#"func("bd_fn") symbol { no "kfree" }"#,
            r#"func("bd_fn") symbol"#
        ),
        ids(&[40010, 40011])
    );
    // The prototype's line to bd_type counts under `symbol`: not kept.
    assert_eq!(
        instances(
            r#"func("bd_fn") symbol { no "bd_type" }"#,
            r#"func("bd_fn") symbol"#
        ),
        ids(&[])
    );
}

/// UNKNOWN INSIDE `no` IS NEVER A YES (`DECISIONS.md` §4j, 2026-12-24; the
/// module doc's point 9): what a `no` subtree's line reaches is unknown
/// when its symbol has no body anywhere the request sees (no instance of it
/// could be asked), and an unknown thing counts as present.  /body: bd_user (40060) calls bd_ext, only
/// declared (40041); bd_inline (40050) calls bd_callee (40030), which has a
/// body and calls nothing; bd_main (40070) calls bd_fn, which has a
/// definition (40010, names bd_type, calls bd_callee) and a prototype
/// (40011, names bd_type).
#[test]
fn unknown_inside_no_is_never_a_yes() {
    let instances =
        |query: &str, statement: &str| adversarial(query).of(statement).instances.clone();
    // A callee only declared: not asked by `{ "kfree" }`, so present.
    assert_eq!(
        instances(r#""bd_user" { no func { "kfree" } }"#, r#""bd_user""#),
        ids(&[])
    );
    // Every callee has a body and none relates to kfree: kept.
    assert_eq!(
        instances(r#""bd_inline" { no func { "kfree" } }"#, r#""bd_inline""#),
        ids(&[40050])
    );
    // bd_fn's prototype is not asked, but its symbol has a body (the
    // definition, which names no kfree): known, so absent, and bd_main is
    // kept, marked or not.
    assert_eq!(
        instances(r#""bd_main" { no func { "kfree" } }"#, r#""bd_main""#),
        ids(&[40070])
    );
    assert_eq!(
        instances(
            r#""bd_main" { no func symbol { "kfree" } }"#,
            r#""bd_main""#
        ),
        ids(&[40070])
    );
    // bd_ext, declared and defined nowhere, is unknown marked or not.
    assert_eq!(
        instances(
            r#""bd_user" { no func symbol { "kfree" } }"#,
            r#""bd_user""#
        ),
        ids(&[])
    );
}

/// Under two `no` what is unknown counts as absent, under one as present:
/// `"a" { no "b" { no "c" } }` is "every b of a relates to c".
#[test]
fn unknown_under_two_no_counts_as_absent_and_under_one_as_present() {
    let instances =
        |query: &str, statement: &str| adversarial(query).of(statement).instances.clone();
    // bd_ext is only declared: the inner `no` does not keep it (it is not
    // asked), and under the outer `no` it counts as present.
    assert_eq!(
        instances(
            r#""bd_user" { no "bd_ext" { no "kfree" } }"#,
            r#""bd_user""#
        ),
        ids(&[])
    );
    // bd_callee is asked and relates to no bd_type: kept by the inner
    // `no`, so bd_inline is not kept.
    assert_eq!(
        instances(
            r#""bd_inline" { no "bd_callee" { no "bd_type" } }"#,
            r#""bd_inline""#
        ),
        ids(&[])
    );
    // bd_fn's definition relates to bd_type: the inner `no` drops it.  Its
    // prototype is not asked, and its symbol has a body: absent, not
    // unknown.  bd_main is kept, marked or not.
    assert_eq!(
        instances(
            r#""bd_main" { no "bd_fn" symbol { no "bd_type" } }"#,
            r#""bd_main""#
        ),
        ids(&[40070])
    );
    assert_eq!(
        instances(
            r#""bd_main" { no "bd_fn" { no "bd_type" } }"#,
            r#""bd_main""#
        ),
        ids(&[40070])
    );
}

/// Depth two under one `no`: bd_ext, only declared, is not asked by `{
/// "bd_type" }` and counts as present, so bd_user relates to a present
/// bd_ext and the file is not kept.  Required, the same bd_ext is absent.
#[test]
fn unknown_two_levels_down_under_one_no_counts_as_present() {
    let a =
        adversarial(r#"file("/body/bd.c") { no has func("bd_user") { "bd_ext" { "bd_type" } } }"#);
    assert_eq!(a.of(r#"file("/body/bd.c")"#).instances, ids(&[]));
    let a = adversarial(r#"file("/body/bd.c") { has func("bd_user") { "bd_ext" { "bd_type" } } }"#);
    assert_eq!(a.of(r#"file("/body/bd.c")"#).instances, ids(&[]));
}

/// A `no` statement without braces asks nothing of its rows: a row only
/// declared is a row like any other.
#[test]
fn a_no_statement_without_braces_is_untouched() {
    let instances =
        |query: &str, statement: &str| adversarial(query).of(statement).instances.clone();
    assert_eq!(
        instances(r#""bd_inline" { no "bd_ext" }"#, r#""bd_inline""#),
        ids(&[40050])
    );
    assert_eq!(
        instances(r#""bd_user" { no "bd_ext" }"#, r#""bd_user""#),
        ids(&[])
    );
}

/// The law of braces (`27-chair.md`): `forced` beside the `no` statement
/// draws from the parent that is kept; in braces beside it, from what the
/// kept parent relates to.  bd_inline calls bd_callee and not bd_ext.
#[test]
fn forced_beside_no_draws_from_the_parent_that_is_kept() {
    let a = adversarial(r#""bd_inline" { no "bd_ext" ; forced "bd_type" }"#);
    assert_eq!(a.of(r#""bd_inline""#).instances, ids(&[40050]));
    assert_eq!(a.of(r#"forced "bd_type""#).instances, ids(&[40020]));
    let a = adversarial(r#""bd_inline" { no "bd_ext" ; { forced "bd_type" } }"#);
    assert_eq!(a.of(r#""bd_inline""#).instances, ids(&[40050]));
    assert_eq!(a.of(r#"forced "bd_type""#).instances, ids(&[40020]));
    let a = adversarial(r#""bd_user" { no "bd_ext" ; forced "bd_type" }"#);
    assert_eq!(a.of(r#""bd_user""#).instances, ids(&[]));
}

/// A line that states no role is a line whose role is unknown: the same
/// law.  ucx: `x` (20010) refers to t2 stating nothing and calls t1.  Under
/// one `no`, `x { calls "t2" }` possibly holds, so the file is not kept;
/// under two, `x { no calls "t2" }` possibly fails (x is not known not to
/// call t2), so x is not among the rows that surely pass, and the file is
/// not kept either.  Known lines decide as before.
#[test]
fn an_unstated_role_counts_by_the_same_law() {
    let file = |query: &str| {
        adversarial(query)
            .of(r#"file("/ucx/r.c")"#)
            .instances
            .is_empty()
    };
    assert!(file(r#"file("/ucx/r.c") { no has "x" { calls "t2" } }"#));
    assert!(file(r#"file("/ucx/r.c") { no has "x" { no calls "t2" } }"#));
    // x calls t1: present under one `no`; under two, x surely calls it.
    assert!(file(r#"file("/ucx/r.c") { no has "x" { calls "t1" } }"#));
    assert!(!file(
        r#"file("/ucx/r.c") { no has "x" { no calls "t1" } }"#
    ));
    // x writes t3 and calls it not: absent under one `no`.
    assert!(!file(r#"file("/ucx/r.c") { no has "x" { calls "t3" } }"#));
}
