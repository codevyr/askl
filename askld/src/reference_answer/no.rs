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
