//! The reference evaluator's own tests: answers computed by hand from the
//! fixtures' headers, on cases where the reduction is not obvious.
//!
//! Instance ids are the fixtures' (`sql/test_input_adversarial_cases.sql`:
//! a code symbol's instance is its symbol id times ten; files are 10000 +
//! object; `/mm` holds slab.c through 910007 and chain.c through 910008).

use super::{reference_answer, NotSupported, Part, ReferenceAnswer};
use crate::test_util::{TEST_INPUT_ADVERSARIAL_CASES, TEST_INPUT_HIDDEN_CHILDREN};
use std::collections::BTreeSet;

fn answer(fixture: &str, query: &str) -> ReferenceAnswer {
    reference_answer(fixture, query).unwrap_or_else(|e| panic!("{query}: {e}"))
}

fn adversarial(query: &str) -> ReferenceAnswer {
    answer(TEST_INPUT_ADVERSARIAL_CASES, query)
}

fn set(ids: &[i64]) -> BTreeSet<i64> {
    ids.iter().copied().collect()
}

/// Each statement's instances, by its text, in the order written.
fn rows(a: &ReferenceAnswer) -> Vec<(String, BTreeSet<i64>)> {
    a.statements
        .iter()
        .map(|s| (s.text.trim().to_string(), s.instances.clone()))
        .collect()
}

fn expect(a: &ReferenceAnswer, want: &[(&str, &[i64])]) {
    let want: Vec<(String, BTreeSet<i64>)> = want
        .iter()
        .map(|(t, ids)| (t.to_string(), set(ids)))
        .collect();
    assert_eq!(rows(a), want);
}

/// The middle statements lie between two names and are in the core.  Each
/// is unanchored alone (/mm holds twelve functions, kfree has 24
/// referrers); the reduction keeps the one chain m1 -> m2 -> m3 -> kfree,
/// and of /mm only the instance over chain.c (910008): the one over slab.c
/// (910007) contains kfree, but no `has func` row that starts a chain.
#[test]
fn the_middle_of_a_chain_between_two_names_is_reduced_from_both_ends() {
    let a = adversarial(r#"dir("/mm") { has func { func { func { "kfree" } } } }"#);
    // Statement texts are the spans the answer names statements by: a
    // statement with a non-empty scope by its words alone, others whole.
    expect(
        &a,
        &[
            (r#"dir("/mm")"#, &[910008]),
            ("has func", &[5010]),
            ("func", &[5020]),
            ("func", &[5030]),
            (r#""kfree""#, &[130]),
        ],
    );
    assert!(a.statements.iter().all(|s| s.part == Part::Required));
}

/// A required sibling removes a parent row the other sibling keeps:
/// vfs_read refers to rw_verify_area and not to kfree.
#[test]
fn a_sibling_condition_removes_a_parent_row_the_other_keeps() {
    let a = adversarial(r#"func(g"vfs_*") { "rw_verify_area" ; "kfree" }"#);
    expect(
        &a,
        &[
            (r#"func(g"vfs_*")"#, &[40]),
            (r#""rw_verify_area""#, &[30]),
            (r#""kfree""#, &[130]),
        ],
    );
    // Alone, each sibling keeps its own parents.
    let a = adversarial(r#"func(g"vfs_*") { "rw_verify_area" }"#);
    assert_eq!(a.of(r#"func(g"vfs_*")"#).instances, set(&[10, 40]));
}

/// `some func` is required: vfs_read's definition relates to a function
/// (rw_verify_area), its declaration in fs.h relates to nothing.  For
/// rw_verify_area, which relates to no function, nothing is left.
#[test]
fn a_some_child_is_a_condition_and_is_drawn() {
    let a = adversarial(r#""vfs_read" { some func }"#);
    expect(&a, &[(r#""vfs_read""#, &[10]), ("some func", &[30])]);
    assert_eq!(a.of("some func").part, Part::Required);
    let a = adversarial(r#""rw_verify_area" { some func }"#);
    expect(&a, &[(r#""rw_verify_area""#, &[]), ("some func", &[])]);
    // Without `some`, optional: rw_verify_area keeps its row.
    let a = adversarial(r#""rw_verify_area" { func }"#);
    expect(&a, &[(r#""rw_verify_area""#, &[30]), ("func", &[])]);
    assert_eq!(a.of("func").part, Part::Optional);
}

/// ksys_read refers to the symbol vfs_read, so both its instances relate
/// upward (the definition 10 and the declaration 11 in fs.h); only the
/// definition refers to rw_verify_area, so the declaration does not survive
/// downward.
#[test]
fn a_row_that_survives_upward_but_not_downward_is_removed() {
    let a = adversarial(r#""ksys_read" { func { "rw_verify_area" } }"#);
    expect(
        &a,
        &[
            (r#""ksys_read""#, &[60]),
            ("func", &[10]),
            (r#""rw_verify_area""#, &[30]),
        ],
    );
    // As an optional statement, both instances are there.
    let a = adversarial(r#""ksys_read" { func }"#);
    assert_eq!(a.of("func").instances, set(&[10, 11]));
}

/// A hidden set filters a statement's rows before it selects: the optional
/// statement parent loses vfs_write; hiding a name empties it and, through the
/// core, its parent.
#[test]
fn a_hidden_set_is_applied_before_selection() {
    let a = adversarial(r#"func { "rw_verify_area" }"#);
    assert_eq!(a.of("func").instances, set(&[10, 40]));
    let a = adversarial(r#"context hide("vfs_write"); func { "rw_verify_area" }"#);
    expect(&a, &[("func", &[10]), (r#""rw_verify_area""#, &[30])]);
    let a = adversarial(r#"context hide("rw_verify_area"); "vfs_read" { "rw_verify_area" }"#);
    expect(&a, &[(r#""vfs_read""#, &[]), (r#""rw_verify_area""#, &[])]);
}

/// `calls or has`, on the project that states roles: containment alone relates
/// x27 to deeper27, a call alone inner27 to outer27; neither relates x to t4 by
/// `writes or has` (t4 is called and named without a role).  As an optional
/// statement, `calls or writes` lists t1 (call), t3 (write), t4 (call), and not
/// t2 (no role stated) nor t6 (DECLARED, a relation row).
#[test]
fn a_relationship_word_with_or_admits_either_line() {
    let a = adversarial(r#""x27" { calls or has "deeper27" }"#);
    expect(
        &a,
        &[
            (r#""x27""#, &[21010]),
            (r#"calls or has "deeper27""#, &[21030]),
        ],
    );
    let a = adversarial(r#""inner27" { calls or has "outer27" }"#);
    expect(
        &a,
        &[
            (r#""inner27""#, &[21020]),
            (r#"calls or has "outer27""#, &[21040]),
        ],
    );
    let a = adversarial(r#""x" { writes or has "t4" }"#);
    expect(&a, &[(r#""x""#, &[]), (r#"writes or has "t4""#, &[])]);
    let a = adversarial(r#""x" { calls or writes }"#);
    expect(
        &a,
        &[
            (r#""x""#, &[20010]),
            ("calls or writes", &[20110, 20130, 20140]),
        ],
    );
}

/// A symbol with a declaration and a definition: a parent row is an
/// instance, so the declaration in fs.h, which refers to nothing, is not
/// kept; a child is reached by its symbol, so both instances of vfs_read
/// are kept under ksys_read.  Case 26: of six DRV_NAME definitions only the
/// one that refers to both macros.
#[test]
fn a_declaration_and_definitions_of_one_symbol_are_rows_of_their_own() {
    let a = adversarial(r#""vfs_read" { "rw_verify_area" }"#);
    expect(
        &a,
        &[(r#""vfs_read""#, &[10]), (r#""rw_verify_area""#, &[30])],
    );
    let a = adversarial(r#""ksys_read" { "vfs_read" }"#);
    expect(
        &a,
        &[(r#""ksys_read""#, &[60]), (r#""vfs_read""#, &[10, 11])],
    );
    let a = adversarial(r#"macro("DRV_NAME") { "KBUILD_MODNAME" ; "PCI_VENDOR_ID_INTEL" }"#);
    expect(
        &a,
        &[
            (r#"macro("DRV_NAME")"#, &[81101]),
            (r#""KBUILD_MODNAME""#, &[8110]),
            (r#""PCI_VENDOR_ID_INTEL""#, &[8120]),
        ],
    );
    let a = adversarial(r#""NULL" { "__null_zero" }"#);
    expect(&a, &[(r#""NULL""#, &[150]), (r#""__null_zero""#, &[160])]);
}

/// An optional statement never removes its neighbour, and lists what the
/// neighbour's rows relate to by every line: vfs_read's definition contains ret
/// and refers to ret, rw_verify_area and f_pos.  An optional statement below an
/// optional statement lists from the rows the one above it ended with (OPEN
/// (A2)).
#[test]
fn optional_statements_list_from_their_neighbours_rows() {
    let a = adversarial(r#""vfs_read" { }"#);
    expect(
        &a,
        &[(r#""vfs_read" { }"#, &[10, 11]), ("{ }", &[20, 30, 80])],
    );
    let a = adversarial(r#""ksys_read" { func { } }"#);
    expect(
        &a,
        &[
            (r#""ksys_read""#, &[60]),
            ("func { }", &[10, 11]),
            ("{ }", &[20, 30, 80]),
        ],
    );
    // An optional parent: the functions that refer to mutex_lock.
    let a = adversarial(r#"func { "mutex_lock" }"#);
    let referrers: BTreeSet<i64> = (301..=316)
        .filter(|i| !(311..=313).contains(i))
        .map(|i| i * 10)
        .collect();
    assert_eq!(a.of("func").instances, referrers);
}

/// A label use stands for the rows its statement ended with; a `quiet`
/// statement is computed and not drawn.
#[test]
fn a_label_use_stands_for_its_statements_rows() {
    let a = adversarial(r#"quiet @k "kfree"; "vfs_write" { #k }"#);
    expect(
        &a,
        &[
            (r#"quiet @k "kfree""#, &[130]),
            (r#""vfs_write""#, &[40]),
            ("#k", &[130]),
        ],
    );
    assert!(!a.statements[0].drawn);
    assert!(a.statements[1].drawn && a.statements[2].drawn);
    let a = adversarial(r#"quiet @k "kfree"; "vfs_read" { #k }"#);
    expect(
        &a,
        &[
            (r#"quiet @k "kfree""#, &[130]),
            (r#""vfs_read""#, &[]),
            ("#k", &[]),
        ],
    );
}

/// A statement that names nothing leaves folded symbols out, unless it says
/// `unnest`; one that names a folded symbol finds it.
#[test]
fn an_optional_statement_leaves_folded_symbols_out_unless_it_says_unnest() {
    let a = answer(TEST_INPUT_HIDDEN_CHILDREN, r#""host" { }"#);
    expect(&a, &[(r#""host" { }"#, &[50]), ("{ }", &[60])]);
    let a = answer(TEST_INPUT_HIDDEN_CHILDREN, r#""host" { unnest }"#);
    let mut all = vec![60];
    all.extend(3001..=3012);
    expect(&a, &[(r#""host""#, &[50]), ("unnest", &all)]);
    let a = answer(TEST_INPUT_HIDDEN_CHILDREN, r#""host" { "g_1" }"#);
    expect(&a, &[(r#""host""#, &[50]), (r#""g_1""#, &[3001])]);
    let a = answer(TEST_INPUT_HIDDEN_CHILDREN, r#""GEN" { }"#);
    expect(&a, &[(r#""GEN" { }"#, &[20]), ("{ }", &[30])]);
}

/// What the evaluator does not answer, it says.
#[test]
fn a_form_outside_its_scope_is_not_supported() {
    let not_supported = |q: &str| match reference_answer(TEST_INPUT_ADVERSARIAL_CASES, q) {
        Err(NotSupported(why)) => why,
        Ok(a) => panic!("{q}: answered {a:#?}"),
    };
    for (q, says) in [
        (r#"search("kfree")"#, "a layer"),
        (r#""vfs_read" { search("kfree") }"#, "a layer"),
        (r#"func { data }"#, "refuses"),
        (r#""vfs_read" { no "kfree" }"#, "parse"),
    ] {
        let why = not_supported(q);
        assert!(why.contains(says), "{q}: {why}");
    }
}
