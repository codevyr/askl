//! THE BODY RULE in the reference evaluator (unit BO; `DECISIONS.md` §4j;
//! the module doc's point 8): a line selects its parent only when the
//! instance at its parent end has a body.  The cases of the rule, each
//! answer computed by hand from `sql/test_input_adversarial_cases.sql` (its
//! /body section, and the rows its header names for §4h's decided queries).
//!
//! /body: bd.h (file 10081) holds bd_type 40020, the prototypes of bd_fn
//! (40011) and bd_ext (40041), both naming bd_type, bd_inline 40050 (calls
//! bd_callee) and BD_EMPTY 40080 (an empty body, names bd_type); bd.c
//! (10082) holds bd_fn 40010 (names bd_type, calls bd_callee), bd_callee
//! 40030, bd_user 40060 (calls bd_ext), bd_main 40070 (calls bd_fn);
//! unbuilt.c (10083, no body) names bd_type; the directory /body has a
//! place over each: 410081, 410082, 410083.

use super::{reference_answer, ReferenceAnswer};
use crate::test_util::TEST_INPUT_ADVERSARIAL_CASES;
use std::collections::BTreeSet;

fn adversarial(query: &str) -> ReferenceAnswer {
    reference_answer(TEST_INPUT_ADVERSARIAL_CASES, query).unwrap_or_else(|e| panic!("{query}: {e}"))
}

/// Each statement's instances, in the order written.
fn expect(query: &str, want: &[&[i64]]) {
    let got: Vec<BTreeSet<i64>> = adversarial(query)
        .statements
        .iter()
        .map(|s| s.instances.clone())
        .collect();
    let want: Vec<BTreeSet<i64>> = want
        .iter()
        .map(|ids| ids.iter().copied().collect())
        .collect();
    assert_eq!(got, want, "{query}");
}

/// A function with a definition and a prototype, its required child found
/// in the definition: kept with the definition only.  The prototype 40011
/// names bd_type too, but has no body, so its line does not count.
#[test]
fn a_function_with_a_prototype_is_kept_with_its_definition_only() {
    expect(r#"func("bd_fn") { "bd_callee" }"#, &[&[40010], &[40030]]);
    expect(r#"func("bd_fn") { "bd_type" }"#, &[&[40010], &[40020]]);
}

/// A function only declared, whose prototype is the only owner of its line
/// to a type of its signature: not kept under a required child.  Listed
/// from, the prototype still lists that type.
#[test]
fn a_prototype_selects_nothing_and_still_lists() {
    // 40041 is bd_ext's only instance and has no body.
    expect(r#"func("bd_ext") { "bd_type" }"#, &[&[], &[]]);
    expect(r#""bd_ext" { "bd_type" }"#, &[&[], &[]]);
    // The child is listed from 40041: the line finds it, it selects nothing.
    expect(r#""bd_ext" { }"#, &[&[40041], &[40020]]);
}

/// A header that holds prototypes lists them all; under a required child
/// only the functions whose instance IN THE HEADER has a body and the line
/// are kept; with `symbol` the definition elsewhere answers.
#[test]
fn a_header_of_prototypes_lists_them_and_answers_only_through_bodies() {
    // Listed: the two prototypes and the inline definition the file holds.
    expect(
        r#"file("/body/inc/bd.h") { has func }"#,
        &[&[10081], &[40011, 40041, 40050]],
    );
    // Only bd_inline (40050) has a body in bd.h and calls bd_callee.
    expect(
        r#"file("/body/inc/bd.h") { has func { "bd_callee" } }"#,
        &[&[10081], &[40050], &[40030]],
    );
    // Both prototypes name bd_type and neither has a body: empty.
    expect(
        r#"file("/body/inc/bd.h") { has func { "bd_type" } }"#,
        &[&[], &[], &[]],
    );
    // `symbol`: bd_fn is held in bd.h (40011) and its definition 40010 in
    // bd.c calls bd_callee; bd_inline answers from 40050 itself.
    expect(
        r#"file("/body/inc/bd.h") { has func symbol { "bd_callee" } }"#,
        &[&[10081], &[40010, 40050], &[40030]],
    );
    // `symbol` per line: bd_fn's line to bd_type counts from 40010, not
    // from its prototype; bd_ext has no instance with a body anywhere.
    expect(
        r#"file("/body/inc/bd.h") { has func symbol { "bd_type" } }"#,
        &[&[10081], &[40010], &[40020]],
    );
}

/// `{ { "bd_type" } }`: both statements above the name are optional and
/// found through their child; each is found only through instances with a
/// body.  The middle: what names bd_type from a body: bd_fn's definition
/// 40010, BD_EMPTY 40080 (an empty body), the files bd.h and bd.c, and the
/// three places of /body (each place has a body, the one over unbuilt.c
/// too, and each holds a line to bd_type); not the prototypes 40011, 40041
/// nor the unread file 10083.  The outer (`{ }` admits references and
/// containment): what, from a body, names a symbol the middle found or
/// holds a row of it: bd_main 40070 (calls bd_fn), bd.c 10082 and its place
/// 410082 (hold that call and 40010), bd.h 10081 and its place 410081 (hold
/// 40080).  Not bd_user 40060, whose call goes to bd_ext, found only
/// through its prototype; not the place 410083, which holds only 10083.
#[test]
fn both_statements_above_a_name_are_found_only_through_bodies() {
    expect(
        r#"{ { "bd_type" } }"#,
        &[
            &[40070, 10081, 10082, 410081, 410082],
            &[40010, 40080, 10081, 10082, 410081, 410082, 410083],
            &[40020],
        ],
    );
}

/// A directory with a file only git lists: the directory's place over it
/// has a body, so `has file(…)` still answers; the file's own row has none,
/// so it selects no parent, though the fixture gives it a line.
#[test]
fn a_file_nothing_read_is_held_and_selects_nothing() {
    expect(
        r#"dir("/body") { has file("/body/unbuilt.c") }"#,
        &[&[410083], &[10083]],
    );
    expect(r#"file("/body/unbuilt.c") { "bd_type" }"#, &[&[], &[]]);
    // The files found through bd_type: the two read ones.
    expect(r#"file { "bd_type" }"#, &[&[10081, 10082], &[40020]]);
}

/// An empty range is a body: BD_EMPTY (40080, content [730,730)) is asked
/// like any other instance.
#[test]
fn an_empty_body_is_a_body() {
    expect(r#""BD_EMPTY" { "bd_type" }"#, &[&[40080], &[40020]]);
}

/// The three decided queries of §4h keep their answers (`DECISIONS.md`
/// §4h, §4j: "the three queries of §4h keep their answers").
#[test]
fn the_decided_queries_of_law_m_keep_their_answers() {
    // fs.h holds the declaration 11 of vfs_read, which calls nothing.
    expect(
        r#"file("/include/fs.h") { has func("vfs_read") { "rw_verify_area" } }"#,
        &[&[], &[], &[]],
    );
    // Marked: the definition 10 calls rw_verify_area 30; fs.h (10002) holds
    // an instance of the symbol.
    expect(
        r#"file("/include/fs.h") { has func("vfs_read") symbol { "rw_verify_area" } }"#,
        &[&[10002], &[10], &[30]],
    );
    // This file's functions (the `bt-bmc.c` query): c1.c holds one
    // declaration of init_module, 80101, not the other nine; listed.
    expect(
        r#"file("/drivers/char/c1.c") { func { } }"#,
        &[&[10101], &[80101], &[]],
    );
    // No instance of hyperv_cleanup does both: the default 200 names
    // __weak, the override 201 calls hv_set_msr.
    expect(
        r#"func("hyperv_cleanup") { "hv_set_msr" ; "__weak" }"#,
        &[&[], &[], &[]],
    );
    // Marked: the symbol does both, each line from an instance with a
    // body; the declaration 202 witnesses nothing.
    expect(
        r#"func("hyperv_cleanup") symbol { "hv_set_msr" ; "__weak" }"#,
        &[&[200, 201], &[210], &[220]],
    );
}
