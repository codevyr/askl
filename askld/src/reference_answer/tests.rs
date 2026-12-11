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
/// referrers); the reduction keeps the one chain m1 -> m2 -> m3 -> kfree.
/// /mm is one thing in two places, over slab.c (910007) and over chain.c
/// (910008): the thing holds m1, and it keeps the place that holds it
/// (`DECISIONS.md` §4g, a statement keeps the rows that witness its lines).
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

/// A declaration and a definition are two things of one symbol: the
/// declaration in fs.h refers to nothing, so it is not kept; a child is
/// reached by its symbol, so both rows of vfs_read are kept under
/// ksys_read.  Case 26: of six DRV_NAME definitions only the one that refers
/// to both macros.
#[test]
fn a_declaration_and_a_definition_are_two_things_of_one_symbol() {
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

/// A label use stands for the instances its label's statement ended with; a
/// `quiet` statement is computed and not drawn.
#[test]
fn a_label_use_stands_for_its_labels_instances() {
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

// ------------------------------------------------------------- labels (M3)
//
// `DECISIONS.md` §4h, "A label use stands for instances; `symbol` widens
// it": a label use is a statement like any other.  A label holds what its
// statement stood for and ended with (the instances of an unmarked one, a
// container whole; every instance of the symbols of a marked one); an
// unmarked use stands for those instances, a use that says `symbol` for
// their symbols, with every instance of them.

/// The owner's case: the label keeps the x86 definition (201), which calls
/// hv_set_msr and does not name `__weak`.  Unmarked, the use stands for that
/// instance: empty.  Marked, for the symbol: the weak default (200) names
/// `__weak`, kept.
#[test]
fn a_label_use_stands_for_the_instance_its_label_kept_unless_symbol() {
    let a = adversarial(r#"@a func("hyperv_cleanup") { "hv_set_msr" } ; #a { "__weak" }"#);
    expect(
        &a,
        &[
            (r#"@a func("hyperv_cleanup")"#, &[201]),
            (r#""hv_set_msr""#, &[210]),
            ("#a", &[]),
            (r#""__weak""#, &[]),
        ],
    );
    let a = adversarial(r#"@a func("hyperv_cleanup") { "hv_set_msr" } ; #a symbol { "__weak" }"#);
    expect(
        &a,
        &[
            (r#"@a func("hyperv_cleanup")"#, &[201]),
            (r#""hv_set_msr""#, &[210]),
            ("#a symbol", &[200]),
            (r#""__weak""#, &[220]),
        ],
    );
    // `quiet` on the label's statement changes what is drawn, nothing else.
    let a = adversarial(r#"quiet @a func("hyperv_cleanup") { "hv_set_msr" } ; #a { "__weak" }"#);
    assert_eq!(a.of("#a").instances, set(&[]));
    let a =
        adversarial(r#"quiet @a func("hyperv_cleanup") { "hv_set_msr" } ; #a symbol { "__weak" }"#);
    assert_eq!(a.of("#a symbol").instances, set(&[200]));
}

/// lw_two: the label keeps the definition in lw_two_a.c (30020), which does
/// not refer to lw_b; the one in lw_two_b.c (30022) does.  lw.h: the label
/// keeps the declaration of lw_read (30011), which refers to nothing; the
/// definition (30010) calls lw_check.
#[test]
fn a_label_use_reaches_another_instance_of_its_symbol_only_through_symbol() {
    let a = adversarial(r#"@t func("lw_two") { "lw_a" } ; #t { "lw_b" }"#);
    expect(
        &a,
        &[
            (r#"@t func("lw_two")"#, &[30020]),
            (r#""lw_a""#, &[30050]),
            ("#t", &[]),
            (r#""lw_b""#, &[]),
        ],
    );
    let a = adversarial(r#"@t func("lw_two") { "lw_a" } ; #t symbol { "lw_b" }"#);
    expect(
        &a,
        &[
            (r#"@t func("lw_two")"#, &[30020]),
            (r#""lw_a""#, &[30050]),
            ("#t symbol", &[30022]),
            (r#""lw_b""#, &[30060]),
        ],
    );
    let a = adversarial(r#"file("/law/inc/lw.h") { has @r func("lw_read") } ; #r { "lw_check" }"#);
    expect(
        &a,
        &[
            (r#"file("/law/inc/lw.h")"#, &[10061]),
            (r#"has @r func("lw_read")"#, &[30011]),
            ("#r", &[]),
            (r#""lw_check""#, &[]),
        ],
    );
    let a = adversarial(
        r#"file("/law/inc/lw.h") { has @r func("lw_read") } ; #r symbol { "lw_check" }"#,
    );
    expect(
        &a,
        &[
            (r#"file("/law/inc/lw.h")"#, &[10061]),
            (r#"has @r func("lw_read")"#, &[30011]),
            ("#r symbol", &[30010]),
            (r#""lw_check""#, &[30030]),
        ],
    );
}

/// A use with braces nothing narrows keeps what it stands for (point 7):
/// unmarked, its label's instances (the declaration in lw.h; the one
/// declaration of init_module in c1.c); marked, every visible row of their
/// symbols.  With a filter of its own, those that pass it.
#[test]
fn a_label_use_keeps_its_labels_instances_or_with_symbol_every_row_of_them() {
    let a = adversarial(r#"file("/law/inc/lw.h") { has @r func("lw_read") } ; #r { }"#);
    assert_eq!(a.of(r#"has @r func("lw_read")"#).instances, set(&[30011]));
    assert_eq!(a.of("#r { }").instances, set(&[30011]));
    assert_eq!(a.of("{ }").instances, set(&[]));
    let a = adversarial(r#"file("/law/inc/lw.h") { has @r func("lw_read") } ; #r symbol { }"#);
    assert_eq!(a.of("#r symbol { }").instances, set(&[30010, 30011]));
    assert_eq!(a.of("{ }").instances, set(&[30030]));
    let a = adversarial(r#"file("/drivers/char/c1.c") { has @i func("init_module") } ; #i"#);
    assert_eq!(
        a.of(r#"has @i func("init_module")"#).instances,
        set(&[80101])
    );
    assert_eq!(a.of("#i").instances, set(&[80101]));
    let a = adversarial(r#"file("/drivers/char/c1.c") { has @i func("init_module") } ; #i symbol"#);
    assert_eq!(a.of("#i symbol").instances.len(), 10);
    for q in [
        r#"@x "lw_read" or "LW_NAME" ; #x where macro"#,
        r#"@x "lw_read" or "LW_NAME" ; #x symbol where macro"#,
    ] {
        let a = adversarial(q);
        assert_eq!(
            a.statements[1].instances,
            set(&[30100, 30101, 30102]),
            "{q}"
        );
    }
}

/// A label on a statement that says `symbol` holds every instance of its
/// symbols, whatever witness rows the statement kept: the marked
/// `hyperv_cleanup` keeps the override (201), and the unmarked use stands
/// for all three instances, so the weak default meets `"__weak"`.
#[test]
fn a_label_on_a_marked_statement_holds_every_instance_of_its_symbols() {
    let a = adversarial(r#"@a func("hyperv_cleanup") symbol { "hv_set_msr" } ; #a { "__weak" }"#);
    expect(
        &a,
        &[
            (r#"@a func("hyperv_cleanup") symbol"#, &[201]),
            (r#""hv_set_msr""#, &[210]),
            ("#a", &[200]),
            (r#""__weak""#, &[220]),
        ],
    );
    let a = adversarial(
        r#"file("/law/inc/lw.h") { has @r func("lw_read") symbol { "lw_check" } } ; #r { }"#,
    );
    assert_eq!(
        a.of(r#"has @r func("lw_read") symbol"#).instances,
        set(&[30010])
    );
    assert_eq!(a.of("#r { }").instances, set(&[30010, 30011]));
}

/// A label on a container holds the container, one thing in all its places,
/// whatever places its statement kept: lwmod keeps the place over
/// lw_read.c, and the use stands for both places, with or without `symbol`.
#[test]
fn a_label_on_a_container_holds_the_whole_container() {
    for q in [
        r#"@m mod("lwmod") { has func("lw_check") } ; #m { has func("lw_b") }"#,
        r#"@m mod("lwmod") { has func("lw_check") } ; #m symbol { has func("lw_b") }"#,
    ] {
        let a = adversarial(q);
        assert_eq!(a.statements[0].instances, set(&[320162]), "{q}");
        assert_eq!(a.statements[2].instances, set(&[320164]), "{q}");
        assert_eq!(a.statements[3].instances, set(&[30060]), "{q}");
    }
    let a = adversarial(r#"@m mod("lwmod") { has func("lw_check") } ; #m"#);
    assert_eq!(a.of("#m").instances, set(&[320162, 320164]));
}

/// A use in braces: the line picks the held instance and the label tests
/// it.  lw.h holds the declaration of lw_read; the label holds the
/// definition.  Unmarked, the declaration is not the label's: empty.
/// Marked, it is an instance of the label's symbol: kept.
#[test]
fn a_label_use_in_braces_tests_the_held_instance_or_with_symbol_its_symbol() {
    let a = adversarial(r#"@r func("lw_read") { "lw_check" } ; file("/law/inc/lw.h") { has #r }"#);
    assert_eq!(a.of(r#"file("/law/inc/lw.h")"#).instances, set(&[]));
    assert_eq!(a.of("has #r").instances, set(&[]));
    let a = adversarial(
        r#"@r func("lw_read") { "lw_check" } ; file("/law/inc/lw.h") { has #r symbol }"#,
    );
    assert_eq!(a.of(r#"file("/law/inc/lw.h")"#).instances, set(&[10061]));
    assert_eq!(a.of("has #r symbol").instances, set(&[30011]));
}

/// A use joined with a name: the parser refuses `#r or "lw_two"` (`or`
/// joins tests, a label is a source), so the name is labelled and the two
/// joined by `union`.  Unmarked, the label's instance (the definition of
/// lw_read) and the name's rows; marked, every row of both symbols.
#[test]
fn a_label_use_joined_with_a_name() {
    let a = adversarial(r#"@r func("lw_read") { "lw_check" } ; quiet @n "lw_two" ; #r union #n"#);
    assert_eq!(
        a.statements[3].instances,
        set(&[30010, 30020, 30021, 30022])
    );
    let a = adversarial(
        r#"@r func("lw_read") { "lw_check" } ; quiet @n "lw_two" ; #r union #n symbol"#,
    );
    assert_eq!(
        a.statements[3].instances,
        set(&[30010, 30011, 30020, 30021, 30022])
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

// ---------------------------------------------------------------- the law
//
// `DECISIONS.md` §4h, law M: a statement stands for instances, or, when it
// says `symbol`, for symbols (the union of their instances); its braces must
// hold of one of what it stands for.  A containment row reaches the held
// instance, a reference row the named symbol.  A container row (instance
// type 5) is one place of its container, which is one thing by nature.  The
// fixture's files under /law are described where they are inserted.

/// A header declares F and F's definition elsewhere refers to g.  Unmarked,
/// the header's `has` line reaches the declaration it holds, which refers to
/// nothing: empty.  Marked, the line reaches the symbol, and some instance of
/// it (the definition) refers to g: kept, by the definition.
#[test]
fn a_header_declaration_reaches_the_definition_only_through_symbol() {
    let a = adversarial(r#"file("/law/inc/lw.h") { has func("lw_read") { "lw_check" } }"#);
    expect(
        &a,
        &[
            (r#"file("/law/inc/lw.h")"#, &[]),
            (r#"has func("lw_read")"#, &[]),
            (r#""lw_check""#, &[]),
        ],
    );
    let a = adversarial(r#"file("/law/inc/lw.h") { has func("lw_read") symbol { "lw_check" } }"#);
    expect(
        &a,
        &[
            (r#"file("/law/inc/lw.h")"#, &[10061]),
            (r#"has func("lw_read") symbol"#, &[30010]),
            (r#""lw_check""#, &[30030]),
        ],
    );
}

/// The same with two definitions, one in a file of its own directory.
#[test]
fn a_header_over_a_function_with_two_definitions_is_kept_only_through_symbol() {
    let a = adversarial(r#"file("/law/inc/lw.h") { has func("lw_two") { "lw_a" } }"#);
    expect(
        &a,
        &[
            (r#"file("/law/inc/lw.h")"#, &[]),
            (r#"has func("lw_two")"#, &[]),
            (r#""lw_a""#, &[]),
        ],
    );
    let a = adversarial(r#"file("/law/inc/lw.h") { has func("lw_two") symbol { "lw_a" } }"#);
    expect(
        &a,
        &[
            (r#"file("/law/inc/lw.h")"#, &[10061]),
            (r#"has func("lw_two") symbol"#, &[30020]),
            (r#""lw_a""#, &[30050]),
        ],
    );
}

/// Two definitions, each refers to one of the two names: no one instance
/// meets both lines, so nothing is kept; the symbol meets both (each line by
/// another instance), so marked it is kept, by both definitions.
#[test]
fn two_definitions_that_each_meet_one_line_meet_both_as_a_symbol() {
    let a = adversarial(r#"func("lw_two") { "lw_a" ; "lw_b" }"#);
    expect(
        &a,
        &[
            (r#"func("lw_two")"#, &[]),
            (r#""lw_a""#, &[]),
            (r#""lw_b""#, &[]),
        ],
    );
    let a = adversarial(r#"func("lw_two") symbol { "lw_a" ; "lw_b" }"#);
    expect(
        &a,
        &[
            (r#"func("lw_two") symbol"#, &[30020, 30022]),
            (r#""lw_a""#, &[30050]),
            (r#""lw_b""#, &[30060]),
        ],
    );
}

/// The definition of lw_two inside /law/drv does not refer to lw_a; the one
/// in /law/core does.  The directory holds an instance that does not refer
/// to lw_a: empty.  It holds an instance of the symbol, and the symbol
/// refers to lw_a: marked, kept.
#[test]
fn a_directory_over_one_definition_is_kept_through_symbol_when_another_refers() {
    let a = adversarial(r#"dir("/law/drv") { has func("lw_two") { "lw_a" } }"#);
    expect(
        &a,
        &[
            (r#"dir("/law/drv")"#, &[]),
            (r#"has func("lw_two")"#, &[]),
            (r#""lw_a""#, &[]),
        ],
    );
    let a = adversarial(r#"dir("/law/drv") { has func("lw_two") symbol { "lw_a" } }"#);
    expect(
        &a,
        &[
            (r#"dir("/law/drv")"#, &[310364]),
            (r#"has func("lw_two") symbol"#, &[30020]),
            (r#""lw_a""#, &[30050]),
        ],
    );
}

/// A parent found from an unmarked child holds that child's instance; from
/// a marked child, some instance of its symbol.  The definition of lw_read
/// (in lw_read.c) refers to lw_check; lw.h holds its declaration.
#[test]
fn a_parent_found_from_a_child_holds_its_instance_or_with_symbol_its_symbol() {
    let a = adversarial(r#"file { has func("lw_read") { "lw_check" } }"#);
    expect(
        &a,
        &[
            ("file", &[10062]),
            (r#"has func("lw_read")"#, &[30010]),
            (r#""lw_check""#, &[30030]),
        ],
    );
    let a = adversarial(r#"file { has func("lw_read") symbol { "lw_check" } }"#);
    expect(
        &a,
        &[
            ("file", &[10061, 10062]),
            (r#"has func("lw_read") symbol"#, &[30010]),
            (r#""lw_check""#, &[30030]),
        ],
    );
}

/// `symbol` on a container changes nothing: a module is one thing in its
/// places by nature.  A marked statement without children reached by `has`
/// keeps the held instance, as an unmarked one.  Under a marked parent a
/// marked child is judged as before.
#[test]
fn symbol_on_a_container_or_a_childless_leaf_changes_nothing() {
    let unmarked = adversarial(r#"mod("lwmod") { has func("lw_check") ; has func("lw_b") }"#);
    let marked = adversarial(r#"mod("lwmod") symbol { has func("lw_check") ; has func("lw_b") }"#);
    assert_eq!(rows(&marked)[0].1, rows(&unmarked)[0].1);
    assert_eq!(rows(&marked)[1..], rows(&unmarked)[1..]);
    let a = adversarial(r#"file("/law/inc/lw.h") { has func("lw_read") symbol }"#);
    expect(
        &a,
        &[
            (r#"file("/law/inc/lw.h")"#, &[10061]),
            (r#"has func("lw_read") symbol"#, &[30011]),
        ],
    );
    let a = adversarial(
        r#"file("/law/inc/lw.h") symbol { has func("lw_read") symbol { "lw_check" } }"#,
    );
    expect(
        &a,
        &[
            (r#"file("/law/inc/lw.h") symbol"#, &[10061]),
            (r#"has func("lw_read") symbol"#, &[30010]),
            (r#""lw_check""#, &[30030]),
        ],
    );
}

/// A file's functions are the instances it holds, and the symbols it
/// refers to: c1.c holds one of the ten declarations of init_module, and
/// refers to no function.  Marked, the listing stands for the symbol: all
/// ten.
#[test]
fn a_files_functions_are_its_instances_unless_symbol() {
    let a = adversarial(r#"file("/drivers/char/c1.c") { func { } }"#);
    assert_eq!(a.of("func { }").instances, set(&[80101]));
    let a = adversarial(r#"file("/drivers/char/c1.c") { func symbol { } }"#);
    assert_eq!(a.of("func symbol { }").instances.len(), 10);
}

/// A module over two files in two directories holds a function of each:
/// both places are one thing, so it is kept; each place witnesses one of
/// its lines, so it keeps both.
#[test]
fn a_module_over_two_files_holds_a_function_of_each() {
    let a = adversarial(r#"mod("lwmod") { has func("lw_check") ; has func("lw_b") }"#);
    expect(
        &a,
        &[
            (r#"mod("lwmod")"#, &[320162, 320164]),
            (r#"has func("lw_check")"#, &[30030]),
            (r#"has func("lw_b")"#, &[30060]),
        ],
    );
}

/// The same for a directory over two files.
#[test]
fn a_directory_over_two_files_holds_a_function_of_each() {
    let a = adversarial(r#"dir("/law/core") { has func("lw_check") ; has func("lw_a") }"#);
    expect(
        &a,
        &[
            (r#"dir("/law/core")"#, &[310262, 310263]),
            (r#"has func("lw_check")"#, &[30030]),
            (r#"has func("lw_a")"#, &[30050]),
        ],
    );
}

/// The same for a Go package and its directory, over two files.
#[test]
fn a_go_package_over_two_files_holds_a_function_of_each() {
    let a = adversarial(r#"mod("gopkg") { has func("go_alpha") ; has func("go_beta") }"#);
    expect(
        &a,
        &[
            (r#"mod("gopkg")"#, &[320265, 320266]),
            (r#"has func("go_alpha")"#, &[30210]),
            (r#"has func("go_beta")"#, &[30220]),
        ],
    );
    let a = adversarial(r#"dir("/law/gopkg") { has func("go_alpha") ; has func("go_beta") }"#);
    expect(
        &a,
        &[
            (r#"dir("/law/gopkg")"#, &[310465, 310466]),
            (r#"has func("go_alpha")"#, &[30210]),
            (r#"has func("go_beta")"#, &[30220]),
        ],
    );
}

/// A module refers to two names from two of its files: kept.
#[test]
fn a_module_that_refers_to_two_names_from_two_files_is_kept() {
    let a = adversarial(r#"mod("lwmod") { "lw_deep" ; "lw_b" }"#);
    expect(
        &a,
        &[
            (r#"mod("lwmod")"#, &[320162, 320164]),
            (r#""lw_deep""#, &[30040]),
            (r#""lw_b""#, &[30060]),
        ],
    );
}

/// LW_NAME is one symbol with three definitions; only the one in lw_two_a.c
/// names LW_T.  The file that holds that definition is kept; marked, every
/// file that holds an instance of the symbol (the index merges the name, and
/// the law takes the symbol as it is).
#[test]
fn a_merged_macro_name_keeps_its_file_or_with_symbol_every_file() {
    let a = adversarial(r#"file { has macro("LW_NAME") { "LW_T" } }"#);
    expect(
        &a,
        &[
            ("file", &[10063]),
            (r#"has macro("LW_NAME")"#, &[30101]),
            (r#""LW_T""#, &[30110]),
        ],
    );
    let a = adversarial(r#"file { has macro("LW_NAME") symbol { "LW_T" } }"#);
    expect(
        &a,
        &[
            ("file", &[10062, 10063, 10064]),
            (r#"has macro("LW_NAME") symbol"#, &[30101]),
            (r#""LW_T""#, &[30110]),
        ],
    );
}

// The case table of `18-lens-language.md` §2, under law M (`DECISIONS.md`
// §4h): each row unmarked, and where the mark changes it, marked.  Each row
// on the fixture's own names.

/// Row 1 (the owner's ruling 1, reversed for the unmarked form): fs.h
/// holds the declaration of vfs_read, which refers to nothing; its
/// definition refers to rw_verify_area.
#[test]
fn case_1_a_header_declaration_reaches_the_definition_only_through_symbol() {
    let a = adversarial(r#"file("/include/fs.h") { has func("vfs_read") { "rw_verify_area" } }"#);
    expect(
        &a,
        &[
            (r#"file("/include/fs.h")"#, &[]),
            (r#"has func("vfs_read")"#, &[]),
            (r#""rw_verify_area""#, &[]),
        ],
    );
    let a = adversarial(
        r#"file("/include/fs.h") { has func("vfs_read") symbol { "rw_verify_area" } }"#,
    );
    expect(
        &a,
        &[
            (r#"file("/include/fs.h")"#, &[10002]),
            (r#"has func("vfs_read") symbol"#, &[10]),
            (r#""rw_verify_area""#, &[30]),
        ],
    );
}

/// Row 2: the weak and the x86 definition each refer to one name: no one
/// instance does both; the symbol does.
#[test]
fn case_2_two_definitions_meet_two_lines_only_as_a_symbol() {
    let a = adversarial(r#"func("hyperv_cleanup") { "hv_set_msr" ; "__weak" }"#);
    expect(
        &a,
        &[
            (r#"func("hyperv_cleanup")"#, &[]),
            (r#""hv_set_msr""#, &[]),
            (r#""__weak""#, &[]),
        ],
    );
    let a = adversarial(r#"func("hyperv_cleanup") symbol { "hv_set_msr" ; "__weak" }"#);
    expect(
        &a,
        &[
            (r#"func("hyperv_cleanup") symbol"#, &[200, 201]),
            (r#""hv_set_msr""#, &[210]),
            (r#""__weak""#, &[220]),
        ],
    );
}

/// Row 3: hyperv.h declares hyperv_cleanup, defined twice; the x86
/// definition calls hv_set_msr.
#[test]
fn case_3_a_header_over_a_function_defined_twice_is_kept_through_symbol() {
    let a =
        adversarial(r#"file("/include/hyperv.h") { has func("hyperv_cleanup") { "hv_set_msr" } }"#);
    expect(
        &a,
        &[
            (r#"file("/include/hyperv.h")"#, &[]),
            (r#"has func("hyperv_cleanup")"#, &[]),
            (r#""hv_set_msr""#, &[]),
        ],
    );
    let a = adversarial(
        r#"file("/include/hyperv.h") { has func("hyperv_cleanup") symbol { "hv_set_msr" } }"#,
    );
    expect(
        &a,
        &[
            (r#"file("/include/hyperv.h")"#, &[10005]),
            (r#"has func("hyperv_cleanup") symbol"#, &[201]),
            (r#""hv_set_msr""#, &[210]),
        ],
    );
}

/// Row 4: two definitions, one refers to both names: that one is kept,
/// marked or not.
#[test]
fn case_4_the_definition_that_meets_both_lines_is_kept() {
    let a = adversarial(r#"func("lw_both") { "lw_a" ; "lw_b" }"#);
    expect(
        &a,
        &[
            (r#"func("lw_both")"#, &[30070]),
            (r#""lw_a""#, &[30050]),
            (r#""lw_b""#, &[30060]),
        ],
    );
    let a = adversarial(r#"func("lw_both") symbol { "lw_a" ; "lw_b" }"#);
    expect(
        &a,
        &[
            (r#"func("lw_both") symbol"#, &[30070]),
            (r#""lw_a""#, &[30050]),
            (r#""lw_b""#, &[30060]),
        ],
    );
}

/// Row 6: a macro with two definitions, each naming one: empty; the symbol
/// names both.
#[test]
fn case_6_two_macro_definitions_meet_two_lines_only_as_a_symbol() {
    let a = adversarial(r#"macro("NULL") { "__null_zero" ; "__null_cast" }"#);
    expect(
        &a,
        &[
            (r#"macro("NULL")"#, &[]),
            (r#""__null_zero""#, &[]),
            (r#""__null_cast""#, &[]),
        ],
    );
    let a = adversarial(r#"macro("NULL") symbol { "__null_zero" ; "__null_cast" }"#);
    expect(
        &a,
        &[
            (r#"macro("NULL") symbol"#, &[150, 151]),
            (r#""__null_zero""#, &[160]),
            (r#""__null_cast""#, &[170]),
        ],
    );
}

/// Row 7: the directory of the header that declares lw_read: kept only
/// through the symbol.
#[test]
fn case_7_the_directory_of_the_declaration_is_kept_through_symbol() {
    let a = adversarial(r#"dir("/law/inc") { has func("lw_read") { "lw_check" } }"#);
    expect(
        &a,
        &[
            (r#"dir("/law/inc")"#, &[]),
            (r#"has func("lw_read")"#, &[]),
            (r#""lw_check""#, &[]),
        ],
    );
    let a = adversarial(r#"dir("/law/inc") { has func("lw_read") symbol { "lw_check" } }"#);
    expect(
        &a,
        &[
            (r#"dir("/law/inc")"#, &[310161]),
            (r#"has func("lw_read") symbol"#, &[30010]),
            (r#""lw_check""#, &[30030]),
        ],
    );
}

/// Row 7r: the directory of the definition is kept, by the place that
/// holds it (lw_read.c, not lw_two_a.c).
#[test]
fn case_7r_the_directory_of_the_definition_is_kept() {
    let a = adversarial(r#"dir("/law/core") { has func("lw_read") { "lw_check" } }"#);
    expect(
        &a,
        &[
            (r#"dir("/law/core")"#, &[310262]),
            (r#"has func("lw_read")"#, &[30010]),
            (r#""lw_check""#, &[30030]),
        ],
    );
}

/// Row 8 (the owner's "Yes" of 2026-12-10, now written with the mark):
/// /drivers holds the weak hyperv_cleanup, which does not call hv_set_msr;
/// the x86 definition outside /drivers does.  Empty; marked, kept by the
/// place that holds an instance (hv_common.c).
#[test]
fn case_8_a_directory_over_the_other_definition_is_kept_through_symbol() {
    let a = adversarial(r#"dir("/drivers") { has func("hyperv_cleanup") { "hv_set_msr" } }"#);
    expect(
        &a,
        &[
            (r#"dir("/drivers")"#, &[]),
            (r#"has func("hyperv_cleanup")"#, &[]),
            (r#""hv_set_msr""#, &[]),
        ],
    );
    let a =
        adversarial(r#"dir("/drivers") { has func("hyperv_cleanup") symbol { "hv_set_msr" } }"#);
    expect(
        &a,
        &[
            (r#"dir("/drivers")"#, &[900003]),
            (r#"has func("hyperv_cleanup") symbol"#, &[201]),
            (r#""hv_set_msr""#, &[210]),
        ],
    );
}

/// Row 9: a chain of two references below the declaration: through the
/// symbol only.
#[test]
fn case_9_a_chain_below_a_header_declaration_is_kept_through_symbol() {
    let a = adversarial(
        r#"file("/law/inc/lw.h") { has func("lw_read") { func("lw_check") { "lw_deep" } } }"#,
    );
    assert!(
        a.statements.iter().all(|s| s.instances.is_empty()),
        "{a:#?}"
    );
    let a = adversarial(
        r#"file("/law/inc/lw.h") { has func("lw_read") symbol { func("lw_check") { "lw_deep" } } }"#,
    );
    expect(
        &a,
        &[
            (r#"file("/law/inc/lw.h")"#, &[10061]),
            (r#"has func("lw_read") symbol"#, &[30010]),
            (r#"func("lw_check")"#, &[30030]),
            (r#""lw_deep""#, &[30040]),
        ],
    );
}

/// Row 11a: /mm holds kfree in slab.c and m1 in chain.c.
#[test]
fn case_11a_a_directory_holds_two_functions_of_two_files() {
    let a = adversarial(r#"dir("/mm") { has func("kfree") ; has func("m1") }"#);
    expect(
        &a,
        &[
            (r#"dir("/mm")"#, &[910007, 910008]),
            (r#"has func("kfree")"#, &[130]),
            (r#"has func("m1")"#, &[5010]),
        ],
    );
}

/// Row 11b: /drivers refers to __weak from hv_common.c and to NULL from
/// probes.c: those two places are kept.
#[test]
fn case_11b_a_directory_refers_to_two_names_from_two_files() {
    let a = adversarial(r#"dir("/drivers") { "__weak" ; "NULL" }"#);
    expect(
        &a,
        &[
            (r#"dir("/drivers")"#, &[900003, 900011]),
            (r#""__weak""#, &[220]),
            (r#""NULL""#, &[150, 151]),
        ],
    );
}

// ------------------------------------------------- what a statement keeps
//
// `DECISIONS.md` §4g, 2026-12-11: what matches does not change; a statement
// keeps the rows that witness its lines.  (1) A statement with a narrowing
// child line (a required line, or the line an optional parent was derived
// through) keeps the rows whose own interval relates to a symbol that child
// ended with.  (2) With children but no narrowing child line, all its rows.
// (3) Without children, reached by a narrowing line: the rows whose symbol a
// reference from a place of a kept parent thing names, and the rows a place
// of a kept parent thing holds; reached by nothing that narrows, all.

/// Point 1: /law/core is one thing over lw_read.c and lw_two_a.c; only
/// lw_read.c holds lw_check, so the directory keeps that place.  Two
/// narrowing lines keep the union of their places.
#[test]
fn a_kept_container_keeps_the_places_that_witness_its_lines() {
    let a = adversarial(r#"dir("/law/core") { has func("lw_check") }"#);
    expect(
        &a,
        &[
            (r#"dir("/law/core")"#, &[310262]),
            (r#"has func("lw_check")"#, &[30030]),
        ],
    );
    let a = adversarial(r#"dir("/law/core") { has func("lw_check") ; has func("lw_a") }"#);
    assert_eq!(
        a.of(r#"dir("/law/core")"#).instances,
        set(&[310262, 310263])
    );
}

/// Point 2: optional lines do not narrow; a container with only an
/// optional child keeps all its places, a symbol all its rows.
#[test]
fn optional_lines_do_not_narrow_what_a_statement_keeps() {
    let a = adversarial(r#"mod("lwmod") { }"#);
    assert_eq!(
        a.of(r#"mod("lwmod") { }"#).instances,
        set(&[320162, 320164])
    );
    let a = adversarial(r#""vfs_read" { }"#);
    assert_eq!(a.of(r#""vfs_read" { }"#).instances, set(&[10, 11]));
}

/// Point 3: a leaf reached by `has` keeps the instances the parent holds:
/// lw.h holds the declaration of lw_read, not its definition; c1.c holds
/// one of the ten declarations of init_module.
#[test]
fn a_leaf_reached_by_has_keeps_the_held_instances() {
    let a = adversarial(r#"file("/law/inc/lw.h") { has func("lw_read") }"#);
    expect(
        &a,
        &[
            (r#"file("/law/inc/lw.h")"#, &[10061]),
            (r#"has func("lw_read")"#, &[30011]),
        ],
    );
    let a = adversarial(r#"file("/drivers/char/c1.c") { has func("init_module") }"#);
    assert_eq!(a.of(r#"has func("init_module")"#).instances, set(&[80101]));
}

/// Point 3 with a word that admits both: a reference names a symbol, so
/// every row of it; a held row alone otherwise.  read_write.c holds the
/// definition of vfs_read and ksys_read there refers to it: both rows.
/// fs.h only holds the declaration: that row.
#[test]
fn a_leaf_by_a_bare_word_keeps_every_row_when_referred_to_else_the_held() {
    let a = adversarial(r#"file("/fs/read_write.c") { "vfs_read" }"#);
    assert_eq!(a.of(r#""vfs_read""#).instances, set(&[10, 11]));
    let a = adversarial(r#"file("/include/fs.h") { "vfs_read" }"#);
    assert_eq!(a.of(r#""vfs_read""#).instances, set(&[11]));
}

/// Point 3 for an optional child derived from its parent: the functions
/// lw.h holds, by their held rows.
#[test]
fn an_optional_leaf_derived_from_its_parent_keeps_the_held_instances() {
    let a = adversarial(r#"file("/law/inc/lw.h") { has func }"#);
    expect(
        &a,
        &[
            (r#"file("/law/inc/lw.h")"#, &[10061]),
            ("has func", &[30011, 30021]),
        ],
    );
}

/// The start an optional parent is derived from keeps all its rows (nothing
/// narrows it); the optional parent keeps what witnesses the line it was
/// derived through: the files, and of each directory the places that hold
/// lw_two.
#[test]
fn the_start_of_an_optional_parent_keeps_all_its_rows() {
    let a = adversarial(r#"file { has func("lw_read") }"#);
    expect(
        &a,
        &[
            ("file", &[10061, 10062]),
            (r#"has func("lw_read")"#, &[30010, 30011]),
        ],
    );
    let a = adversarial(r#"dir { has func("lw_two") }"#);
    expect(
        &a,
        &[
            ("dir", &[310161, 310263, 310364]),
            (r#"has func("lw_two")"#, &[30020, 30021, 30022]),
        ],
    );
}

/// A marked statement with braces reached by `has` keeps the instances its
/// braces hold of, not the held instance: the definition of vfs_read, which
/// refers to rw_verify_area, not the declaration fs.h holds.  (Unmarked,
/// the held declaration is all it stands for, and it refers to nothing.)
#[test]
fn a_marked_statement_with_braces_reached_by_has_keeps_what_its_braces_hold_of() {
    let a = adversarial(
        r#"file("/include/fs.h") { has func("vfs_read") symbol { "rw_verify_area" } }"#,
    );
    assert_eq!(a.of(r#"has func("vfs_read") symbol"#).instances, set(&[10]));
}
