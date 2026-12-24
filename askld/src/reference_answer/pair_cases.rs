//! The oracle's pair test (point 3; unit PA1; `DECISIONS.md` "The pair
//! test"): the answers of the roadmap's table for adversarial cases 11, 12,
//! 13 and 28 (`26-roadmap.md`, "The 24 ignored cases against §4j"), and the
//! laws the chair's readings state: the equality with the sibling lines
//! when the child names one symbol, where the two differ (a name that is
//! several symbols), a listing, an unstated role, `no`, `symbol`, a
//! `context` line.  The engine runs the pair test from units PA2 and TT1;
//! these hold the oracle it will be held to.  Ids are the fixtures'
//! (`sql/test_input_adversarial_cases.sql`, `sql/test_input_role_words.sql`).

use super::{reference_answer, ReferenceAnswer};
use crate::test_util::{TEST_INPUT_ADVERSARIAL_CASES, TEST_INPUT_ROLE_WORDS};
use std::collections::BTreeSet;

fn adversarial(query: &str) -> ReferenceAnswer {
    reference_answer(TEST_INPUT_ADVERSARIAL_CASES, query).unwrap_or_else(|e| panic!("{query}: {e}"))
}

fn roles(query: &str) -> ReferenceAnswer {
    reference_answer(TEST_INPUT_ROLE_WORDS, query).unwrap_or_else(|e| panic!("{query}: {e}"))
}

fn ids(ids: &[i64]) -> BTreeSet<i64> {
    ids.iter().copied().collect()
}

/// Every symbol the answer draws.
fn drawn(a: &ReferenceAnswer) -> BTreeSet<i64> {
    a.statements
        .iter()
        .filter(|s| s.drawn)
        .flat_map(|s| s.symbols.iter().copied())
        .collect()
}

// Fixture R of the adversarial cases: `x` refers to t1 {CALL}, t2 {}, t3
// {WRITE}, t4 {CALL} and {}; DECLARES t6.
const X: i64 = 2001;
const T1: i64 = 2011;
const T3: i64 = 2013;
const T4: i64 = 2014;
// Case 28.
const X28: i64 = 2201;
const W28: i64 = 2202;
const W28B: i64 = 2205;
// The role-words fixture.
const CALLER: i64 = 1;
const VIA: i64 = 3;
const COUNTER: i64 = 11;
const M: i64 = 13;
const TWIN_CALLED: i64 = 16;

/// Case 11: `calls or not calls` is unknown on t2, which states no role:
/// x, t1, t3, t4.
#[test]
fn case_11_calls_or_not_calls_is_not_true_of_an_unknown_pair() {
    let a = adversarial(r#""x" { refs and (calls or not calls) }"#);
    assert_eq!(drawn(&a), ids(&[X, T1, T3, T4]));
}

/// Case 12: De Morgan holds in three values: both spellings give x, t1,
/// t3 (writes is unknown on t2 and t4).
#[test]
fn case_12_de_morgan_holds_with_unknown_roles() {
    for q in [
        r#""x" { refs and not (calls and writes) }"#,
        r#""x" { refs and (not calls or not writes) }"#,
    ] {
        assert_eq!(drawn(&adversarial(q)), ids(&[X, T3, T1]), "{q}");
    }
}

/// Case 13: `not calls` tests the pair: t3 (t1 and t4 call, t2 is
/// unknown).  Its second query, `refs and not (not calls)`, is refused by
/// the rule in use for `not not` (the chair's reading), so it never reaches
/// the oracle (`compound_test.rs`).
#[test]
fn case_13_not_calls_does_not_take_an_unknown_role_for_no_call() {
    let a = adversarial(r#""x" { refs and not calls }"#);
    assert_eq!(drawn(&a), ids(&[X, T3]));
}

/// Case 28: a `context` line holds the whole expression for every
/// statement of its block, at every level: x28, w28, w28b; u28 (no role
/// stated) is not shown.
#[test]
fn case_28_a_context_line_holds_the_pair_expression_at_every_level() {
    let a = adversarial(r#""x28" { context refs and not calls; func { } }"#);
    assert_eq!(drawn(&a), ids(&[X28, W28, W28B]));
}

/// The pair test is exactly the sibling lines when the child names ONE
/// symbol (`DECISIONS.md` "The pair test"): `refs and not calls "x"` keeps
/// the parents of `{ refs "x" ; no calls "x" }`, a stated role, a role
/// stated beside an unstated one, an unstated role and a relation alike.
#[test]
fn for_one_symbol_the_pair_test_is_the_sibling_lines() {
    for name in [
        "counter", "hook", "shared", "plain", "maybe", "direct", "my_read", "stored", "slot",
        "leaf", "helper",
    ] {
        let pair = roles(&format!(r#"func {{ refs and not calls "{name}" }}"#));
        let lines = roles(&format!(r#"func {{ refs "{name}" ; no calls "{name}" }}"#));
        assert_eq!(
            pair.of("func").instances,
            lines.of("func").instances,
            "`{name}`"
        );
    }
    // Not empty everywhere: `caller` writes and takes `counter`.
    let a = roles(r#"func { refs and not calls "counter" }"#);
    assert_eq!(a.of("func").symbols, ids(&[CALLER]));
}

/// Where the child is SEVERAL symbols the two differ: `M` calls one `twin`
/// and names another without a role.  The pair keeps M by the twin it
/// calls (a pair that calls and does not take); the sibling lines ask "some
/// twin is called, and no twin is taken", and the unknown twin may be
/// taken, so under `no` it keeps nothing.
#[test]
fn for_a_name_of_several_symbols_the_pair_test_is_not_the_sibling_lines() {
    let a = roles(r#""M" { calls and not takes "twin" }"#);
    assert_eq!(drawn(&a), ids(&[M, TWIN_CALLED]));
    let a = roles(r#""M" { calls "twin" ; no takes "twin" }"#);
    assert_eq!(a.of(r#""M""#).instances, ids(&[]));
}

/// A listing: what `caller` refers to and does not call is `counter`
/// (written and taken).  `hook` and `shared` are called; `plain`, `maybe`,
/// `T` and `M` state no role: undecided, not shown.
#[test]
fn a_listing_shows_the_true_pairs_and_not_the_undecided() {
    let a = roles(r#""caller" { refs and not calls }"#);
    assert_eq!(a.of("refs and not calls").symbols, ids(&[COUNTER]));
    // Fixture R: t3 alone; t2 (nothing stated) is undecided.
    let a = adversarial(r#""x" { refs and not calls }"#);
    assert_eq!(a.of("refs and not calls").symbols, ids(&[T3]));
}

/// An expression no visible project can make true (an index that states no
/// roles) is answered empty, not refused.
#[test]
fn where_no_role_is_stated_the_answer_is_empty() {
    let a = roles(r#""old_caller" { calls and writes }"#);
    assert_eq!(a.of("calls and writes").instances, ids(&[]));
    let a = roles(r#""old_caller" { refs and not calls }"#);
    assert_eq!(a.of("refs and not calls").instances, ids(&[]));
}

/// UNDER `no`, UNKNOWN IS NEVER A YES: a pair that may be true counts as
/// present, so its parent is not kept.  `via` calls the one function it
/// names: kept.  `caller` names `plain` without a role: not kept.  `caller`
/// takes and does not call `counter`: not kept, known.
#[test]
fn under_no_an_undecided_pair_counts_as_present() {
    let a = roles(r#""via" { no refs and not calls func }"#);
    assert_eq!(a.of(r#""via""#).symbols, ids(&[VIA]));
    let a = roles(r#""caller" { no refs and not calls func }"#);
    assert_eq!(a.of(r#""caller""#).instances, ids(&[]));
    let a = roles(r#""caller" { no takes and not calls }"#);
    assert_eq!(a.of(r#""caller""#).instances, ids(&[]));
    // Fixture R: t1 is called (false: kept), t2 states no role (unknown:
    // not kept).
    let a = adversarial(r#""x" { no refs and not calls "t1" }"#);
    assert_eq!(a.of(r#""x""#).symbols, ids(&[X]));
    let a = adversarial(r#""x" { no refs and not calls "t2" }"#);
    assert_eq!(a.of(r#""x""#).instances, ids(&[]));
}

/// Under `symbol` the parent of a pair is the symbol, over every instance
/// of it with a body (`DECISIONS.md` §4j, point 8): `hyperv_cleanup`'s
/// override names `hv_set_msr` and its `__weak` default `__weak`.  Unmarked
/// each instance is judged alone; marked, the symbol is kept with the
/// instance that witnesses the line.
#[test]
fn under_symbol_the_pair_is_the_symbol_and_its_target() {
    let unmarked = adversarial(r#"func("hyperv_cleanup") { refs and not holds "hv_set_msr" }"#);
    assert_eq!(
        unmarked.of(r#"func("hyperv_cleanup")"#).instances,
        ids(&[201])
    );
    let marked =
        adversarial(r#"func("hyperv_cleanup") symbol { refs and not holds "hv_set_msr" }"#);
    assert_eq!(
        marked.of(r#"func("hyperv_cleanup") symbol"#).instances,
        ids(&[201])
    );
    // A listing from the symbol: both targets, one from each definition.
    let listed = adversarial(r#"func("hyperv_cleanup") symbol { refs and not declares }"#);
    assert_eq!(listed.of("refs and not declares").symbols, ids(&[21, 22]));
}

/// A container is one thing: `has and not refs` over the file asks for
/// what it holds and nothing in it refers to (case 16, the two-table
/// test's: the file, vfs_write, ksys_read).
#[test]
fn a_container_is_the_parent_of_its_pairs() {
    let a = adversarial(r#"file("/fs/read_write.c") { has and not refs func }"#);
    assert_eq!(drawn(&a), ids(&[4, 6, 10001]));
}
