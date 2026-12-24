//! The thirty adversarial cases of the query algebra, as tests.
//!
//! The cases are Part 2 of `docs/consortium-query-algebra/2-proposal-adversary.md`
//! (the workspace's `docs/`, not this repository's): a query, what the
//! semantics says it means, how a naive plan fails, and what a correct
//! engine must answer.  Each test below is one case, on the fixture
//! `sql/test_input_adversarial_cases.sql`, whose header says which part of
//! it serves which case.  The kernel counts of the cases are scaled down to
//! that fixture: a read cap of [`CAP`] stands for the default of 1000.
//!
//! Every query is written in the language as `DECISIONS.md` decided it (the
//! relationship word on the child, `no` / `some`, `and` / `not` between
//! relationship words, `context` lines, `quiet`, `minus` / `intersect`),
//! because that is the language the case will run in once the unit it needs
//! has landed; the case's own text is kept in the doc comment.  Where the
//! decided language changed what a case asks, the doc comment says so.
//!
//! A case whose unit has not landed is ignored with the unit it needs.  The
//! three cases that need nothing new (17, 26 and 30) run, and so do cases
//! 21 and 22 (unit L4) and case 2 (unit A6).
//!
//! Case 17 was written in the November spelling (its claim is about today's
//! engine); unit L1c, which put the relationship word on the child, rewrote
//! it (`S W { C }` to `S { W C }`), so every case is now in the decided
//! spelling.

use crate::diagnostic::DiagnosticKind;
use crate::statement::ExecutionResult;
use crate::test_util::{run_query, run_query_err, run_query_with_read_cap};

const FIXTURE: &str = crate::test_util::TEST_INPUT_ADVERSARIAL_CASES;

/// The read cap the cut cases run at: the fixture's names with many
/// referrers, containers with many children and the symbol with many
/// declarations each exceed it, by the same margin the kernel's exceed the
/// default of 1000.
const CAP: usize = 8;

fn run(q: &str) -> ExecutionResult {
    run_query(FIXTURE, q)
}

fn run_capped(q: &str) -> ExecutionResult {
    run_query_with_read_cap(FIXTURE, q, CAP)
}

/// The refusal of a query: it must not run.
fn refusal(q: &str) -> String {
    match run_query_err(FIXTURE, q) {
        Ok(res) => panic!(
            "{q}: expected a refusal, it ran and answered {:?}",
            symbols(&res)
        ),
        Err(e) => e.to_string(),
    }
}

/// The symbols an answer draws, sorted, each once.
fn symbols(res: &ExecutionResult) -> Vec<i64> {
    let mut ids: Vec<i64> = res.nodes.0.iter().map(|n| n.symbol.id.into()).collect();
    ids.sort();
    ids.dedup();
    ids
}

/// The instances an answer draws, sorted.
fn instances(res: &ExecutionResult) -> Vec<i64> {
    res.nodes.as_vec().into_iter().map(Into::into).collect()
}

/// Whether the answer says it is incomplete ("at least N", "incomplete").
fn says_incomplete(res: &ExecutionResult) -> bool {
    res.warnings
        .iter()
        .any(|w| w.kind == DiagnosticKind::Truncation)
}

/// Whether the answer says a lower bound ("at least N", "none found") of
/// the statement or term written `text`: the typed fact, not the words.
fn says_a_lower_bound_of(res: &ExecutionResult, text: &str) -> bool {
    res.warnings.iter().any(|w| {
        matches!(w.cut, Some(crate::diagnostic::Cut::AtLeast(_))) && w.span.as_str().trim() == text
    })
}

/// The lower bound a statement alone says when its read keeps the
/// answer's symbols ([`crate::diagnostic::Diagnostic::at_least`]).
fn at_least_of_the_answer(res: &ExecutionResult, statement: &str) -> String {
    let symbols = res
        .nodes
        .0
        .iter()
        .map(|n| n.symbol.id)
        .collect::<std::collections::HashSet<_>>()
        .len();
    crate::diagnostic::Diagnostic::at_least(
        crate::span::Span::synthetic(statement),
        statement,
        symbols,
    )
    .message
}

/// Whether some warning of the answer says `text`.
fn says(res: &ExecutionResult, text: &str) -> bool {
    res.warnings.iter().any(|w| w.message.contains(text))
}

fn messages(res: &ExecutionResult) -> Vec<&str> {
    res.warnings.iter().map(|w| w.message.as_str()).collect()
}

// Symbol ids of the fixture (its header has the whole map).
const VFS_READ: i64 = 1;
const RET: i64 = 2;
const RW_VERIFY_AREA: i64 = 3;
const VFS_WRITE: i64 = 4;
const VFS_READV: i64 = 5;
const KSYS_READ: i64 = 6;
const VFS_FSYNC: i64 = 7;
const F_POS: i64 = 8;
const IOV: i64 = 9;
const FSYNC_DATA: i64 = 12;
const KFREE: i64 = 13;
const MUTEX_LOCK: i64 = 14;
const NULL: i64 = 15;
const READ_WRITE_C: i64 = 10001;
/// both_1..both_10: the functions that refer to kfree and to mutex_lock.
const BOTH: std::ops::RangeInclusive<i64> = 301..=310;
/// drv1_probe..drv20_probe; drv1..9 refer to kfree, drv10..20 do not.
const PROBES: std::ops::RangeInclusive<i64> = 401..=420;
const PROBES_WITHOUT_KFREE: std::ops::RangeInclusive<i64> = 410..=420;
const DRIVERS: i64 = 9001;
/// bd_1..bd_3: the data /drivers both contains and refers to.
const BD: [i64; 3] = [1201, 1202, 1203];
const MM: i64 = 9002;
const M1: i64 = 501;
const M2: i64 = 502;
const M3: i64 = 503;
const P_FN: i64 = 601;
const A_FN: i64 = 602;
const LINUX_MAIN: i64 = 700;
const INIT_MODULE: i64 = 800;
// ucx
const T1: i64 = 2011;
const T3: i64 = 2013;
const T4: i64 = 2014;
const X: i64 = 2001;
const X27: i64 = 2101;
const INNER27: i64 = 2102;
const DEEPER27: i64 = 2103;
const OUTER27: i64 = 2104;
const X28: i64 = 2201;
const W28: i64 = 2202;
const W28B: i64 = 2205;

/// The functions an answer draws among `among`, sorted.
fn drawn_among(res: &ExecutionResult, among: std::ops::RangeInclusive<i64>) -> Vec<i64> {
    symbols(res)
        .into_iter()
        .filter(|s| among.contains(s))
        .collect()
}

/// Case 1.  `@a func { "kfree" }; @b func { "mutex_lock" }; #a and #b`:
/// functions that refer to both.
///
/// Decided spelling: `#a and #b` is refused (a logical word never takes a
/// source), the set word is `intersect`, and the two labelled statements
/// are `quiet` so that only the intersection is drawn.  THE DECIDED
/// LANGUAGE CHANGES THE ANSWER: the case asked for a refusal ("`#a` was cut
/// at 1000; narrow it"); `DECISIONS.md` §1 and §3 (`7-ir.md` §10) fuse a cut
/// operand of `intersect` into the other side's read as a test and refuse
/// only where nothing anchors that read.  `#b`'s read is anchored by
/// `mutex_lock`, so the answer is case 2's: both labels are cut (24 and 13
/// referrers at a cap of 8), the read fused with the other's test is a
/// lower bound: only functions that refer to both (both_1..10), at least
/// one, and the answer says it is incomplete.
///
/// Needs A11 (set steps over values; a cut operand fused as a test).
#[test]
fn a_cut_label_in_an_intersection_is_fused_into_the_other_read() {
    let res =
        run_capped(r#"quiet @a func { "kfree" }; quiet @b func { "mutex_lock" }; #a intersect #b"#);
    let drawn = symbols(&res);
    assert!(!drawn.is_empty(), "{:?}", messages(&res));
    assert!(
        drawn.iter().all(|s| BOTH.contains(s)),
        "only functions that refer to both: {drawn:?}"
    );
    assert!(says_incomplete(&res), "{:?}", messages(&res));
}

/// Case 2.  `func { "kfree" ; "mutex_lock" }`: functions that refer to both.
///
/// The decided spelling is the same.  Both children's referrers are cut
/// (kfree 24, mutex_lock 13, at a cap of 8); intersecting two cut reads is
/// an arbitrary set presented as an answer.  A correct engine walks the
/// smaller side and tests the other per row: a lower bound, only true rows
/// (both_1..10, ten of them, more than the cap), at least one, and the
/// answer says it is incomplete.  kfree and mutex_lock are drawn.
///
/// Landed with A6.
#[test]
fn two_cut_children_give_a_lower_bound_of_true_rows() {
    let res = run_capped(r#"func { "kfree" ; "mutex_lock" }"#);
    let drawn = symbols(&res);
    assert!(
        drawn.contains(&KFREE) && drawn.contains(&MUTEX_LOCK),
        "{drawn:?}"
    );
    let parents: Vec<i64> = drawn
        .into_iter()
        .filter(|s| ![KFREE, MUTEX_LOCK].contains(s))
        .collect();
    assert!(
        !parents.is_empty(),
        "a lower bound of true rows, not an empty one: {:?}",
        messages(&res)
    );
    assert!(
        parents.iter().all(|s| BOTH.contains(s)),
        "only functions that refer to both: {parents:?}"
    );
    assert!(says_incomplete(&res), "{:?}", messages(&res));
}

/// Case 3.  `dir("/linux/drivers") has and refs { data }`: the data the
/// drivers tree both contains and refers to.
///
/// Decided spelling: `dir("/drivers") { has and refs data }`. /drivers contains
/// thirteen data and refers to thirteen; the pairs that hold both are bd_1..3.
/// Intersecting the two cut optional statements gives a near-empty set,
/// possibly called whole.  A correct engine decides the conjunction per pair
/// inside one bounded read and applies the cap to the conjoined rows.  As on the
/// kernel, the directory itself is cut here (twelve instances, one per file,
/// over a cap of 8), so the answer is a lower bound: the directory, only data
/// among bd_1..3, at least one, and it says it is incomplete.
///
/// Needs A9 (`has and refs`, the two-table test).
#[test]
#[ignore = "needs A9: `has and refs` decided per pair in one bounded read"]
fn has_and_refs_is_decided_per_pair_under_a_cut() {
    let res = run_capped(r#"dir("/drivers") { has and refs data }"#);
    let drawn = symbols(&res);
    assert!(drawn.contains(&DRIVERS), "{drawn:?}");
    let data: Vec<i64> = drawn.iter().copied().filter(|s| *s != DRIVERS).collect();
    assert!(!data.is_empty(), "{:?}", messages(&res));
    assert!(
        data.iter().all(|s| BD.contains(s)),
        "only data the directory both contains and refers to: {data:?}"
    );
    assert!(says_incomplete(&res), "{:?}", messages(&res));
}

/// Case 4.  `@all func(g"vfs_*"); @k func { "kfree" }; #all and not #k`:
/// vfs_ functions that do not refer to kfree.
///
/// Decided spelling: `#all and not #k` is refused (`not` never takes a
/// source); "not in k" is `minus`, and the labelled statements are `quiet`.
/// THE DECIDED LANGUAGE CHANGES THE ANSWER: the case asked for a refusal
/// ("`#k` was cut at 1000", law 12); `DECISIONS.md` §3 (`7-ir.md` §10,
/// amended by the user on 2026-11-30) runs a cut label on the right of
/// `minus` as a test inside the left side's read, exact wherever the left
/// side is anchored.  `#all` (seven instances) is whole at a cap of 8, `#k`
/// (24 referrers) is cut: the answer is exact: vfs_read, vfs_readv and
/// vfs_fsync (vfs_write refers to kfree), and nothing says incomplete.
///
/// Needs A11 (set steps; a cut right side of `minus` fused as a test).
#[test]
fn a_cut_label_subtracted_from_a_whole_one_is_exact() {
    let res = run_capped(r#"quiet @all func(g"vfs_*"); quiet @k func { "kfree" }; #all minus #k"#);
    assert_eq!(symbols(&res), vec![VFS_READ, VFS_READV, VFS_FSYNC]);
    // By symbol: the prototype of vfs_read stays, vfs_write's does not (its
    // symbol is in `#k`).
    assert!(instances(&res).contains(&11), "{:?}", instances(&res));
    assert!(!instances(&res).contains(&41), "{:?}", instances(&res));
    // The step's answer is exact.  `#k`'s own "at least" stays in the
    // answer: a `quiet` statement's notices are said.
    assert!(
        !res.warnings
            .iter()
            .any(|w| w.kind == DiagnosticKind::Truncation
                && w.span.as_str().trim() == "#all minus #k"),
        "{:?}",
        messages(&res)
    );
}

/// Case 5.  `func(g"vfs_*") { no "kfree" }`: vfs_ functions that do not
/// refer to kfree.
///
/// The decided spelling is the same.  Enumerating kfree's referrers (24, cut
/// at 8) and subtracting keeps functions that do refer to kfree.  A correct
/// engine drives from the parent (seven instances, whole) and tests NOT
/// EXISTS a reference to kfree per body: exact: vfs_read, vfs_readv,
/// vfs_fsync; `no` draws nothing, so kfree is not drawn; nothing says
/// incomplete.
///
/// §4j: the prototype of vfs_read (instance 11) has no body, so it is not
/// asked and not drawn; no notice.
///
/// Landed with NO2.
#[test]
fn no_driven_from_a_whole_parent_is_exact() {
    let res = run_capped(r#"func(g"vfs_*") { no "kfree" }"#);
    assert_eq!(symbols(&res), vec![VFS_READ, VFS_READV, VFS_FSYNC]);
    assert!(!instances(&res).contains(&11), "{:?}", instances(&res));
    assert!(messages(&res).is_empty(), "{:?}", messages(&res));
}

/// Case 6.  `file("/linux/fs/read_write.c") has { func { no "kfree" } }`:
/// the functions of read_write.c that do not refer to kfree.
///
/// Decided spelling: `file("/fs/read_write.c") { has func { no "kfree" } }`.
/// The `no` child has a huge fan-in (24 referrers, cut at 8): materialising
/// or cutting it gives false keeps.  A correct engine tests the antijoin
/// from the file's few bodies: exact: the file, vfs_read, rw_verify_area,
/// vfs_readv, ksys_read and vfs_fsync (not vfs_write, which refers to
/// kfree; kfree is not drawn); nothing says incomplete.
///
/// §4j: 71, the `EXPORT` declaration, is not asked; 70 is.
///
/// Landed with NO2.
#[test]
fn no_under_a_containment_child_is_tested_from_the_file() {
    let res = run_capped(r#"file("/fs/read_write.c") { has func { no "kfree" } }"#);
    assert_eq!(
        symbols(&res),
        vec![
            VFS_READ,
            RW_VERIFY_AREA,
            VFS_READV,
            KSYS_READ,
            VFS_FSYNC,
            READ_WRITE_C
        ]
    );
    assert!(!says_incomplete(&res), "{:?}", messages(&res));
}

/// Case 7.  `func { no "kfree" }`: every function that does not refer to
/// kfree.
///
/// The decided spelling is the same.  Taken as the anchor, `no "kfree"`
/// reads every function.  A correct engine refuses: "`no "kfree"` excludes;
/// it does not name what to start from" (the `no` statement is not an
/// anchor of the core).  The test asks for a refusal that says what to
/// start from.
///
/// §4j choice 5 (unit NO1): a `no` child names no start, so the refusal is
/// today's general one, with no rule of `no`'s own; it offers `all where
/// func { no "kfree" }`.
///
/// Landed with NO1.
#[test]
fn no_alone_is_refused_as_a_start() {
    let said = refusal(r#"func { no "kfree" }"#);
    assert!(said.contains("start from"), "{said}");
    assert!(
        said.contains(r#"write `all where func { no "kfree" }`"#),
        "{said}"
    );
}

/// Case 7, its offer: `all where func { no "kfree" }` runs within its
/// budget and says "at least" (the roadmap's table for case 7).  Landed
/// with NO2.
#[test]
fn no_alone_offered_from_all_runs_and_says_at_least() {
    let res = run_capped(r#"all where func { no "kfree" }"#);
    assert!(says_incomplete(&res), "{:?}", messages(&res));
}

/// Case 8.  `func(g"*_probe") { no "kfree" }`: the probe functions that do
/// not refer to kfree.
///
/// The decided spelling is the same.  Twenty probe functions, more than the
/// cap; the first nine (in the order they were written) refer to kfree, the
/// other eleven do not.  Cutting the parents at the cap and then
/// subtracting keeps almost nothing and calls it incomplete.  A correct
/// engine pushes NOT EXISTS into the parent read and cuts the survivors: a
/// lower bound of at least `CAP` probe functions, every one of them among
/// drv10..drv20, and the answer says it is incomplete.
///
/// A cut driver gives a lower bound (decision 12).  Landed with NO2.
#[test]
fn no_under_a_cut_parent_gives_a_lower_bound_of_survivors() {
    let res = run_capped(r#"func(g"*_probe") { no "kfree" }"#);
    let probes = drawn_among(&res, PROBES);
    assert!(
        probes.iter().all(|s| PROBES_WITHOUT_KFREE.contains(s)),
        "only probes that do not refer to kfree: {probes:?}"
    );
    assert!(
        probes.len() >= CAP,
        "a lower bound at the cap, not the survivors of a cut read: {probes:?}"
    );
    assert!(says_incomplete(&res), "{:?}", messages(&res));
}

/// Case 9.  `func("vfs_read") { no "rw_verify_area" }`, and
/// `func("hyperv_cleanup") { no "hv_set_msr" }`.
///
/// The decided spelling is the same.  vfs_read is declared in fs.h and
/// defined in read_write.c, and its definition refers to rw_verify_area:
/// the answer is EMPTY.  With instances as nodes the declaration, which
/// refers to nothing, would keep vfs_read.  `no` ranges over bodies (a
/// symbol's definitions, or its declarations if it has none).  For
/// hyperv_cleanup, only the x86 override (201) refers to hv_set_msr: the
/// answer is the __weak default's body (200) alone.
///
/// §4j gives the answer a new reason: the definition (10) is asked and has
/// the line, the prototype (11) is not asked; `hyperv_cleanup`: instance
/// 200 alone.  Landed with NO2.
#[test]
fn no_ranges_over_bodies_not_declarations() {
    let res = run(r#"func("vfs_read") { no "rw_verify_area" }"#);
    assert_eq!(symbols(&res), Vec::<i64>::new(), "{:?}", messages(&res));

    let res = run(r#"func("hyperv_cleanup") { no "hv_set_msr" }"#);
    assert_eq!(instances(&res), vec![200], "the __weak default only");
}

/// Case 10.  `"vfs_read" calls { no "rw_verify_area" }` on linux, whose
/// index states no roles.
///
/// Decided spelling: `"vfs_read" { no calls "rw_verify_area" }` (the word
/// moves to the child; `no` tests its own statement's line).  The pair
/// vfs_read -> rw_verify_area exists and states no role: whether it is a
/// call is unknown.  Treating unknown as false returns vfs_read "does not
/// call rw_verify_area".  The case's answer: EMPTY, with the notice that
/// the linux index states no roles (one pair undecided).
///
/// OPEN, not settled by `DECISIONS.md`: the case reads law 9 as "a parent
/// with an unknown pair is not returned" (its own Part 3, item 1; the
/// critique's §4.1 proposes the sentence).  Decision 9 ("where no visible
/// index states roles, a role word issues no read and gives today's
/// notice"), read literally, would find no call and keep vfs_read.  The
/// test asserts the case's answer.
///
/// `DECISIONS.md` §4j choice 4 settles it: a parent with a line to the
/// target that states no role, and none that states it, is not kept under
/// `no calls`, and is counted (the typed count of the read, one symbol
/// undecided).  The text is the owner's of 2026-12-24 (unit NO3), one
/// sentence for every case, also where the index states no roles at all.
#[test]
fn no_calls_over_an_unknown_pair_keeps_nothing() {
    let query = r#""vfs_read" { no calls "rw_verify_area" }"#;
    let res = run(query);
    assert_eq!(symbols(&res), Vec::<i64>::new(), "{:?}", messages(&res));
    let (_, ctx) = crate::test_util::run_query_with_context(FIXTURE, query, None);
    let undecided: u64 = ctx
        .compiled
        .undecided
        .values()
        .map(|u| u.by_unstated_role)
        .sum();
    assert_eq!(undecided, 1);
    assert_eq!(
        messages(&res),
        vec![
            "1 symbol in `\"vfs_read\"` is left out: it refers to `\"rw_verify_area\"` without \
             stating a role, so `no calls` could not be decided for it. `no refs \
             \"rw_verify_area\"` asks for no reference at all."
        ]
    );
}

/// Case 11.  Fixture R: `"x" refs and (calls or not calls) { }`.
///
/// Decided spelling: `"x" { refs and (calls or not calls) }`.  In Kleene
/// logic calls is T, U, F, T for t1..t4, so `calls or not calls` is T, U, T,
/// T.  Rewriting `p or not p` to true returns t1..t4.  The answer: x, t1,
/// t3, t4; t2 is undecided and counted (a notice names it).  t6, which x
/// only DECLARES, is no reference.
///
/// Needs A8 (`and` / `not` on relationship words, three-valued).
#[test]
#[ignore = "needs A8: relationship expressions in three-valued logic; `p or not p` is not rewritten to true"]
fn calls_or_not_calls_is_not_true_of_an_unknown_pair() {
    let res = run(r#""x" { refs and (calls or not calls) }"#);
    assert_eq!(symbols(&res), vec![X, T1, T3, T4]);
    assert!(says(&res, "t2"), "t2 undecided: {:?}", messages(&res));
}

/// Case 12.  Fixture R: `"x" refs and not (calls and writes) { }` against
/// `"x" refs and (not calls or not writes) { }`.
///
/// Decided spellings: `"x" { refs and not (calls and writes) }` and `"x" {
/// refs and (not calls or not writes) }`.  De Morgan holds in Kleene logic:
/// both give x, t1, t3; t2 and t4 are undecided (writes is U for both).
/// Two-valued complements return t2 and t4 as "not both".  The two
/// spellings must give the same answer and name the same undecided pairs.
///
/// Needs A8.
#[test]
#[ignore = "needs A8: `and` / `not` on relationship words, with Kleene complements"]
fn de_morgan_holds_for_relationship_words_with_unknown_roles() {
    for q in [
        r#""x" { refs and not (calls and writes) }"#,
        r#""x" { refs and (not calls or not writes) }"#,
    ] {
        let res = run(q);
        assert_eq!(symbols(&res), vec![X, T1, T3], "{q}");
        assert!(
            says(&res, "t2") && says(&res, "t4"),
            "{q}: t2 and t4 undecided: {:?}",
            messages(&res)
        );
    }
}

/// Case 13.  Fixture R: `"x" refs and not calls { }`, and `"x" refs and not
/// not calls { }`.
///
/// Decided spellings: `"x" { refs and not calls }` and `"x" { refs and not
/// (not calls) }`.  The first: t3 (t1 and t4 call; t2 is unknown, counted).
/// The second equals `refs and calls`: t1, t4.  `not` as a set difference
/// from the true set returns t2 for the first, and the double negation
/// hides it.  Each atom carries a true set and a false set; `not` swaps
/// them.
///
/// The case wrote `not not calls`.  Today's parser refuses `not not` as a
/// double negation that cancels itself, and `not (not calls)` by the same
/// rule (the chair's reading of stage 29, `DECISIONS.md` "The pair test"):
/// it is `calls`, a second spelling.
///
/// Needs A8.
#[test]
#[ignore = "needs A8: `not` on a relationship word swaps its true and false sets"]
fn not_calls_does_not_take_an_unknown_role_for_no_call() {
    let res = run(r#""x" { refs and not calls }"#);
    assert_eq!(symbols(&res), vec![X, T3]);
    assert!(says(&res, "t2"), "t2 undecided: {:?}", messages(&res));

    assert!(refusal(r#""x" { refs and not (not calls) }"#)
        .contains("double negation: `not not` cancels itself — remove both"));
}

/// Case 14.  `func calls and writes { field("platform_driver.probe") }` on
/// linux.
///
/// Decided spelling: `func { calls and writes field("platform_driver.probe")
/// }`.  drv_register refers to the field, and the linux index states no
/// roles: every pair is unknown, so no function is kept, and a notice per
/// project says the index states no roles (decision 9).  The undecided
/// count, if one is given, is itself a bounded read.  The case also
/// recommends refusing when no visible index states roles (open in the
/// case, not decided; here `ucx` states roles, so it would not apply).
/// Whether the named child's own matches are drawn when its parent keeps
/// nothing is not asserted.
///
/// Needs A8.
#[test]
#[ignore = "needs A8: `calls and writes` grouped per pair; nothing kept where no role is stated"]
fn calls_and_writes_on_an_index_without_roles_keeps_nothing_and_says_why() {
    let res = run(r#"func { calls and writes field("platform_driver.probe") }"#);
    assert!(
        !symbols(&res).contains(&432),
        "drv_register is not kept: {:?}",
        symbols(&res)
    );
    assert!(
        says(&res, "the `linux` index states no roles"),
        "{:?}",
        messages(&res)
    );
}

/// Case 15.  `"vfs_read" calls and has { }` and `"vfs_read" calls or has {
/// }` on linux.
///
/// Decided spellings: `"vfs_read" { calls and has }` and `"vfs_read" {
/// calls or has }`.  vfs_read contains `ret` and refers to it, to
/// rw_verify_area and to f_pos, stating no role.  `and`: U and T is U for
/// ret, F for the others: nothing listed, and the notice.  `or`: U or T is
/// T for ret: exact, vfs_read and ret.
///
/// Needs A9 (`calls and has`, two tables).
#[test]
#[ignore = "needs A9: `calls and has` / `calls or has` over a pair with an unknown role"]
fn calls_and_has_with_an_unknown_role_lists_nothing_and_or_lists_the_contained() {
    let res = run(r#""vfs_read" { calls and has }"#);
    assert_eq!(symbols(&res), vec![VFS_READ], "{:?}", messages(&res));
    assert!(
        says(&res, "the `linux` index states no roles"),
        "{:?}",
        messages(&res)
    );

    let res = run(r#""vfs_read" { calls or has }"#);
    assert_eq!(symbols(&res), vec![VFS_READ, RET]);
    assert!(!says_incomplete(&res), "{:?}", messages(&res));
}

/// Case 16.  `file("/linux/fs/read_write.c") has and not refs { func }`:
/// the functions the file contains that nothing in the file refers to.
///
/// Decided spelling: `file("/fs/read_write.c") { has and not refs func }`.
/// Exact, and it leaves out every exported function (EXPORT_SYMBOL is a
/// reference in the file: vfs_fsync), every recursive one (the file
/// encloses the body: vfs_readv) and every one called in the file
/// (vfs_read, rw_verify_area).  The answer: the file, vfs_write and
/// ksys_read; vfs_read is absent.
///
/// Needs A9 (`has and not refs`).
#[test]
#[ignore = "needs A9: `has and not refs`, the two-table test"]
fn has_and_not_refs_leaves_out_exported_and_recursive_functions() {
    let res = run(r#"file("/fs/read_write.c") { has and not refs func }"#);
    assert_eq!(symbols(&res), vec![VFS_WRITE, KSYS_READ, READ_WRITE_C]);
}

/// Case 17.  `dir("/linux/mm") has { func { func { func { "kfree" } } } }`:
/// chains of three functions in mm ending at kfree.
///
/// Decided spelling: `dir("/mm") { has func { func { func { "kfree" } } } }`.
/// Since unit L1c that is also today's spelling (see the module doc).
///
/// /mm holds twelve functions and kfree has 24 referrers, both over a cap
/// of 8; the only chain is m1 -> m2 -> m3 -> kfree, and each middle level
/// fits once it is scoped from both sides.  Each cut statement scoped by
/// its resolved neighbours gives the EXACT answer: /mm, m1, m2, m3, kfree, and nothing says incomplete.
///
/// Needs no unit: it holds today.
#[test]
fn a_chain_of_three_cut_levels_is_resolved_by_scoping_from_both_sides() {
    let res = run_capped(r#"dir("/mm") { has func { func { func { "kfree" } } } }"#);
    assert_eq!(symbols(&res), vec![KFREE, M1, M2, M3, MM]);
    assert!(!says_incomplete(&res), "{:?}", messages(&res));
}

/// Case 18.  `"p" { "a" ; no "b" { "c" } }`: p if it relates to a, and to
/// no b that relates to c.
///
/// The decided spelling is the same (the fixture's names: p_fn, a_fn, b_fn,
/// c_fn).  There are two b_fn: the one in p.c refers to c_fn, the one in q.c
/// does not, and p_fn refers to a_fn and to the b_fn of q.c.  Applying the
/// antijoin while `b` still holds both b_fn drops p_fn for the b_fn that
/// does relate to c_fn, and a retain never brings it back.  Stratified: the
/// `no` subtree is resolved first; p_fn is kept.  The answer: p_fn and
/// a_fn, the line between them; `no` draws nothing.
///
/// Landed with NO2.
#[test]
fn a_no_subtree_is_resolved_before_its_antijoin() {
    let res = run(r#""p_fn" { "a_fn" ; no "b_fn" { "c_fn" } }"#);
    assert_eq!(symbols(&res), vec![P_FN, A_FN]);
    assert_eq!(
        crate::test_util::format_edges(res.edges),
        vec!["6010-6020".to_string()]
    );
}

/// Case 19.  `func("vfs_read") { no "kfree" ; data }` and `func(g"vfs_*")
/// { no "kfree" ; data }`: the data of the functions that survive.
///
/// The decided spellings are the same. vfs_write, which refers to kfree, also
/// refers to ten data; read before the antijoin, the optional statement spends
/// the cap of 8 on them and calls the survivors' optional statements truncated.
/// The optional statement runs over the core's result only: exact. vfs_read:
/// ret and f_pos. vfs_*: vfs_read, vfs_readv, vfs_fsync and their data ret,
/// f_pos, iov, fsync_data.  Nothing says incomplete.
///
/// Landed with NO2.
#[test]
fn an_optional_statement_beside_no_lists_only_the_survivors() {
    let res = run_capped(r#"func("vfs_read") { no "kfree" ; data }"#);
    assert_eq!(symbols(&res), vec![VFS_READ, RET, F_POS]);
    assert!(!says_incomplete(&res), "{:?}", messages(&res));

    let res = run_capped(r#"func(g"vfs_*") { no "kfree" ; data }"#);
    assert_eq!(
        symbols(&res),
        vec![VFS_READ, RET, VFS_READV, VFS_FSYNC, F_POS, IOV, FSYNC_DATA]
    );
    assert!(!says_incomplete(&res), "{:?}", messages(&res));
}

/// Case 20.  `"vfs_read" { no func { data } }`.
///
/// The decided spelling is the same.  `{ data }` inside `no` is an optional
/// statement, and `no` draws nothing: the term is inert.  A correct engine
/// refuses: "an optional statement inside `no` is never shown; write `some
/// data` to make it required".  The test asks for a refusal that offers `some
/// data`.
///
/// Landed with NO1 (the text is the owner's, `DECISIONS.md` §4j).
#[test]
fn an_optional_statement_inside_no_is_refused() {
    let said = refusal(r#""vfs_read" { no func { data } }"#);
    assert!(said.contains("some data"), "{said}");
}

/// Case 21.  `func { some data }`: no name anywhere.
///
/// The decided spelling is the same.  Taken as an anchor, `some` reads every
/// function.  A correct engine refuses: "`some` makes `data` required; it
/// does not name what to start from" (a top-level statement that starts
/// from nothing definite is refused, offering `some` and `all where`).  The
/// test asks for a refusal that says what to start from.
///
/// Landed with L4.
#[test]
fn some_alone_is_refused_as_a_start() {
    let said = refusal(r#"func { some data }"#);
    assert!(said.contains("start from"), "{said}");
}

/// Case 22.  `"vfs_read" { some func }` against `"vfs_read" { func }`.
///
/// The decided spellings are the same.  The first keeps vfs_read only if it
/// relates to a function; the second lists the functions it relates to and
/// keeps it anyway.  The case left open whether `some` children are drawn;
/// `reference-draft-4.md` §4 (and the critique, §4.2) draw them as a named
/// child is.  vfs_read relates to rw_verify_area: both give vfs_read and
/// rw_verify_area.  rw_verify_area relates to no function: `some` gives
/// nothing, the optional statement gives rw_verify_area alone.
///
/// Landed with L4 (`some`).
#[test]
fn some_makes_an_optional_statement_required() {
    assert_eq!(
        symbols(&run(r#""vfs_read" { some func }"#)),
        vec![VFS_READ, RW_VERIFY_AREA]
    );
    assert_eq!(
        symbols(&run(r#""vfs_read" { func }"#)),
        vec![VFS_READ, RW_VERIFY_AREA]
    );
    assert_eq!(
        symbols(&run(r#""rw_verify_area" { some func }"#)),
        Vec::<i64>::new()
    );
    assert_eq!(
        symbols(&run(r#""rw_verify_area" { func }"#)),
        vec![RW_VERIFY_AREA]
    );
}

/// Case 23.  `@x func("hyperv_cleanup") { "hv_set_msr" }; @y
/// func("hyperv_cleanup") { "__weak" }; #x and not #y`.
///
/// Decided spelling: `quiet @x …; quiet @y …; #x minus #y`.  x is the
/// hv_init.c body (201) and y the hv_common.c body (200), one symbol.  THE
/// SET STEPS COMPARE BY SYMBOL (`DECISIONS.md` §4j, 2026-12-22): `#x minus
/// #y` is EMPTY; `#x minus instances(#y)` compares exact instances and is
/// the x86 hyperv_cleanup, instance 201 alone (roadmap, case 23).  The
/// oracle's answers: `reference_answer/set_cases.rs`.
#[test]
fn a_label_subtraction_subtracts_bodies() {
    let labels = r#"quiet @x func("hyperv_cleanup") { "hv_set_msr" }; quiet @y func("hyperv_cleanup") { "__weak" }; "#;
    let res = run(&format!("{labels}#x minus #y"));
    assert_eq!(instances(&res), Vec::<i64>::new(), "{:?}", messages(&res));
    let res = run(&format!("{labels}#x minus instances(#y)"));
    assert_eq!(instances(&res), vec![201], "{:?}", messages(&res));
}

/// Case 24.  `@x project("linux") func("main"); @y project("ucx")
/// func("main"); #x and not #y`.
///
/// Decided spelling: `quiet @x …; quiet @y …; #x minus #y`, and the case's
/// second question `#x intersect #y`.  Symbols are per project, so the two
/// `main` share no id: `minus` leaves x whole (linux's main), and
/// `intersect` is empty with a note that the two labels come from
/// different projects and share no symbol.
///
/// On from unit ST1b (the read; the sentence on `intersect` is decided,
/// 2026-12-24).
#[test]
fn labels_of_two_projects_share_no_symbol() {
    let res = run(
        r#"quiet @x project("linux") func("main"); quiet @y project("ucx") func("main"); #x minus #y"#,
    );
    assert_eq!(symbols(&res), vec![LINUX_MAIN]);

    let res = run(
        r#"quiet @x project("linux") func("main"); quiet @y project("ucx") func("main"); #x intersect #y"#,
    );
    assert_eq!(symbols(&res), Vec::<i64>::new());
    assert!(says(&res, "different projects"), "{:?}", messages(&res));
}

/// Case 25.  `@m func("init_module"); #m and not #n`, with `@n
/// file(g"/linux/drivers/char/*") has { func("init_module") }`.
///
/// Decided spelling: `quiet @m func("init_module"); quiet
/// file(g"/drivers/char/*") { has @n func("init_module") }; #m minus #n`.
/// The case puts `@n` on the file statement, which would subtract files
/// from functions; the question it asks is about init_module, so the label
/// stands on the inner statement here.
///
/// init_module is one symbol with ten declarations and no definition.  THE
/// SET STEPS COMPARE BY SYMBOL (`DECISIONS.md` §4j, 2026-12-22): `#m minus
/// #n` is EMPTY, and whole (the cap counts symbols since askl #240).  `#m
/// minus instances(#n)` is the declarations outside /drivers/char
/// (80104..80110), cut or whole as the row budget has it (roadmap, case 25:
/// its cut half is ST2's).  The oracle's whole answers:
/// `reference_answer/set_cases.rs`.
///
/// Its whole half is on from unit ST1b; its cut half (the exact form, whose
/// labels the row budget cuts) is ST2's:
/// [`a_cut_label_of_bodies_on_the_left_of_minus_instances_is_a_lower_bound`].
#[test]
fn a_cut_label_of_bodies_on_the_left_of_minus_is_a_lower_bound() {
    let labels = r#"quiet @m func("init_module"); quiet file(g"/drivers/char/*") { has @n func("init_module") }; "#;
    let res = run_capped(&format!("{labels}#m minus #n"));
    assert_eq!(instances(&res), Vec::<i64>::new(), "{:?}", messages(&res));
    assert!(!says_incomplete(&res), "{:?}", messages(&res));
}

/// Case 25, its cut half: `#m minus instances(#n)` (ST2: a cut right side
/// of `minus` tested per row).  Derived with the oracle at the cap of 8:
/// the row budget (80 rows) holds `#m`'s ten declarations and `#n`'s three,
/// so neither label is cut and the answer is whole: exactly the
/// declarations outside /drivers/char.  Were `#n` cut, each of `#m`'s rows
/// would be asked of its statement, with the same answer.
#[test]
fn a_cut_label_of_bodies_on_the_left_of_minus_instances_is_a_lower_bound() {
    let labels = r#"quiet @m func("init_module"); quiet file(g"/drivers/char/*") { has @n func("init_module") }; "#;
    let res = run_capped(&format!("{labels}#m minus instances(#n)"));
    let drawn = instances(&res);
    assert_eq!(
        drawn,
        (80104..=80110).collect::<Vec<i64>>(),
        "{:?}",
        messages(&res)
    );
    assert_eq!(symbols(&res), vec![INIT_MODULE]);
    assert!(!says_incomplete(&res), "{:?}", messages(&res));
}

/// Case 26.  `macro("DRV_NAME") { "KBUILD_MODNAME" ; "PCI_VENDOR_ID_INTEL" }`:
/// the definition of DRV_NAME that refers to both.
///
/// The decided spelling is the same.  DRV_NAME has six definitions, under
/// the cap of 8, so its read is whole; the one in c1.c refers to both, the
/// one in c2.c to KBUILD_MODNAME only and the one in n1.c to
/// PCI_VENDOR_ID_INTEL only.  As symbol nodes, two definitions would answer
/// together.  Per body: exact, the c1.c definition (81101) and the two
/// macros it refers to.
///
/// Needs no unit: it holds today.
#[test]
fn one_definition_of_a_macro_must_meet_every_condition() {
    let res = run_capped(r#"macro("DRV_NAME") { "KBUILD_MODNAME" ; "PCI_VENDOR_ID_INTEL" }"#);
    assert_eq!(instances(&res), vec![8110, 8120, 81101]);
    assert!(!says_incomplete(&res), "{:?}", messages(&res));
}

/// Case 27, as the case was posed in the November spelling (a carried
/// `calls and has` above `{ func { } }`): the inner braces also require
/// `calls and has` per pair.
///
/// Decided spelling: what holds for a block is a `context` line in it: `"x27" { context calls and has; func {
/// } }` (the fixture's x27).  The carried expression applies whole at each
/// level; carrying only `calls`, or ANDing the carried expression with an
/// inner word, are the failures.  x27 contains and calls inner27 (and, by
/// the reference inner27 makes, deeper27); inner27 contains and calls
/// deeper27, and calls outer27, which it does not contain.  The answer:
/// x27, inner27, deeper27; outer27 is not listed at either level.  (The
/// case's own answer is on linux, where no role is stated: empty at every
/// level, one notice per level.)
///
/// Needs A9 (`calls and has`).
#[test]
#[ignore = "needs A9: `calls and has` on a `context` line holds whole at every level"]
fn a_context_relationship_expression_holds_whole_at_each_level() {
    let res = run(r#""x27" { context calls and has; func { } }"#);
    assert_eq!(symbols(&res), vec![X27, INNER27, DEEPER27]);
    assert!(!symbols(&res).contains(&OUTER27));
}

/// Case 28, as posed in the November spelling (a carried `refs and not
/// calls` above `{ func { } }`): is `not` carried?
///
/// Decided spelling: `"x28" { context refs and not calls; func { } }`.  The
/// case asked for a refusal until decided (law 10's "not stops carrying" vs
/// a `not` inside an edge expression).  THE DECIDED LANGUAGE MAKES THE
/// QUESTION MOOT: nothing carries by itself, and a `context` line holds the
/// whole relationship expression for every statement of its block, the
/// case's own recommendation.  (`DECISIONS.md` §4 refuses a node `not E` on
/// a `context` line, offering `hide`; a relationship expression is a
/// setting.)  x28 TAKEs w28, CALLs c28 and names u28 without a role; w28
/// TAKEs w28b and CALLs w28c.  The answer: x28, w28, w28b; u28 is
/// undecided and counted.
///
/// Needs A8 (`and` / `not` on relationship words).
#[test]
#[ignore = "needs A8: `refs and not calls` on a `context` line, three-valued, at every level"]
fn a_context_line_carries_a_negated_relationship_expression_whole() {
    let res = run(r#""x28" { context refs and not calls; func { } }"#);
    assert_eq!(symbols(&res), vec![X28, W28, W28B]);
    assert!(says(&res, "u28"), "u28 undecided: {:?}", messages(&res));
}

/// Case 29.  `file("/linux/fs/read_write.c") has and refs { nested }` and
/// `… refs and not has { nested }`.
///
/// Decided spellings: `file("/fs/read_write.c") { has and refs nested }` and
/// `file("/fs/read_write.c") { refs and not has nested }`.  `nested` chooses
/// what an optional statement shows (one level) and never what `has` means
/// (L3): `has` is at any depth everywhere.  The first lists what sits one level
/// inside the file and is referred to in it: vfs_read, rw_verify_area,
/// vfs_readv, vfs_fsync (not ret, two levels down).  The second must not list
/// anything the file contains at any depth (ret above all: with `has` read as
/// one level it would come back as "not contained").  What `nested` then shows
/// of what lies outside the file is not settled by the case; the test pins only
/// what must not be there.
///
/// Needs A9 (`has and refs`, `refs and not has`): the roadmap marks L3,
/// which settles `nested`, but `and` / `not` between relationship words
/// come in A8 and A9, after L3.
#[test]
#[ignore = "needs A9 (and L3): `and` / `not` between `has` and `refs`; `nested` only chooses what is shown"]
fn nested_does_not_change_what_has_means_under_not() {
    let res = run(r#"file("/fs/read_write.c") { has and refs nested }"#);
    assert_eq!(
        symbols(&res),
        vec![VFS_READ, RW_VERIFY_AREA, VFS_READV, VFS_FSYNC, READ_WRITE_C]
    );

    let res = run(r#"file("/fs/read_write.c") { refs and not has nested }"#);
    let drawn = symbols(&res);
    assert!(drawn.contains(&READ_WRITE_C), "{drawn:?}");
    for contained in [
        VFS_READ,
        RET,
        RW_VERIFY_AREA,
        VFS_WRITE,
        VFS_READV,
        KSYS_READ,
        VFS_FSYNC,
    ] {
        assert!(
            !drawn.contains(&contained),
            "{contained} is contained in the file: {drawn:?}"
        );
    }
}

/// Case 30.  `"NULL" { }` and `func { "NULL" }`.
///
/// The decided spellings are the same.  NULL has two definitions, one
/// referring to __null_zero and one to __null_cast, and twenty referrers,
/// over the cap of 8.  The first: exact, the two definitions and what they
/// refer to (a listing cap is an assembly cap and never says incomplete).
/// The second: a lower bound at the cap: only functions that refer to NULL
/// (drv*_probe), at least one, NULL drawn, and it says incomplete.
///
/// Needs no unit: it holds today.
#[test]
fn a_name_with_many_referrers_lists_exactly_and_is_listed_as_a_lower_bound() {
    let res = run_capped(r#""NULL" { }"#);
    assert_eq!(instances(&res), vec![150, 151, 160, 170]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));

    let res = run_capped(r#"func { "NULL" }"#);
    let referrers: Vec<i64> = symbols(&res).into_iter().filter(|s| *s != NULL).collect();
    assert!(!referrers.is_empty());
    assert!(
        referrers.iter().all(|s| PROBES.contains(s)),
        "only functions that refer to NULL: {referrers:?}"
    );
    assert!(symbols(&res).contains(&NULL));
    assert!(says_incomplete(&res), "{:?}", messages(&res));
}

// A CONTAINER IS ONE THING IN MANY PLACES (`DECISIONS.md` §4g, unit U1).
// The conditions in a statement's braces hold of one thing; a row of a
// directory or a module (instance type `Containment`) is one place of it.
// So two conditions met in two files of one container keep the container,
// with every place of it.  The fixture's `/law` section, and /drivers.

/// The instances an answer draws, sorted, each once.
fn rows(res: &ExecutionResult) -> Vec<i64> {
    let mut ids = instances(res);
    ids.sort();
    ids.dedup();
    ids
}

/// `lwmod` is a C module over lw_read.c and lw_two_b.c: lw_check is in one
/// file, lw_b in the other.  The module holds both: kept, both its places.
#[test]
fn a_module_over_two_files_holds_what_each_file_holds() {
    let res = run(r#"mod("lwmod") { has func("lw_check") ; has func("lw_b") }"#);
    assert_eq!(rows(&res), vec![30030, 30060, 320162, 320164]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));
}

/// `/law/core` holds lw_read.c (lw_check) and lw_two_a.c (lw_a).
#[test]
fn a_directory_over_two_files_holds_what_each_file_holds() {
    let res = run(r#"dir("/law/core") { has func("lw_check") ; has func("lw_a") }"#);
    assert_eq!(rows(&res), vec![30030, 30050, 310262, 310263]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));
}

/// A Go package is a module over the files of its directory: go_alpha in
/// a.go, go_beta in b.go.  The package holds both, and so does its
/// directory.
#[test]
fn a_go_package_over_two_files_holds_what_each_file_holds() {
    let res = run(r#"mod("gopkg") { has func("go_alpha") ; has func("go_beta") }"#);
    assert_eq!(rows(&res), vec![30210, 30220, 320265, 320266]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));

    let res = run(r#"dir("/law/gopkg") { has func("go_alpha") ; has func("go_beta") }"#);
    assert_eq!(rows(&res), vec![30210, 30220, 310465, 310466]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));
}

/// Case 11b (`18-lens-language.md` §2): `dir("/drivers") { "__weak" ;
/// "NULL" }`.  __weak is referred to from hv_common.c, NULL from probes.c:
/// /drivers refers to both, so it is kept, with the two places that refer
/// (unit W1; from U1 to W1 all twelve).  A module refers from two files the
/// same way.
#[test]
fn a_directory_refers_from_two_of_its_files() {
    let res = run(r#"dir("/drivers") { "__weak" ; "NULL" }"#);
    let want = vec![150, 151, 220, 900003, 900011];
    assert_eq!(rows(&res), want);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));

    let res = run(r#"mod("lwmod") { "lw_deep" ; "lw_b" }"#);
    assert_eq!(rows(&res), vec![30040, 30060, 320162, 320164]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));
}

/// A directory walked to from its child (case 17's chain at the cap, where
/// /mm is not read whole by itself): the thing kept is /mm, and it keeps
/// the place that holds m1, the one over chain.c (unit W1; from U1 to W1
/// both its places).
#[test]
fn a_container_walked_to_from_its_child_keeps_the_place_that_holds_it() {
    let res = run_capped(r#"dir("/mm") { has func { func { func { "kfree" } } } }"#);
    let places: Vec<i64> = rows(&res).into_iter().filter(|i| *i >= 910000).collect();
    assert_eq!(places, vec![910008]);
    assert!(!says_incomplete(&res), "{:?}", messages(&res));
}

// THE READ CAP COUNTS SYMBOLS (`DECISIONS.md` §4g, unit U2).  A read keeps
// the rows of at most cap symbols, every row of each, within the row
// budget; a statement is cut when it has more than cap symbols.  One symbol
// with more rows than the cap is whole.

/// /drivers is one symbol in twelve places, init_module one symbol with ten
/// declarations (one in each driver file): both over the cap of 8 in rows,
/// one symbol each.  The directory holds every declaration: whole, the ten
/// places that hold one (unit W1; from U1 to W1 all twelve) and every
/// declaration, nothing said.
#[test]
fn one_symbol_with_more_rows_than_the_cap_is_whole() {
    let res = run_capped(r#"dir("/drivers") { has func("init_module") }"#);
    assert_eq!(symbols(&res), vec![INIT_MODULE, DRIVERS]);
    let places: Vec<i64> = rows(&res).into_iter().filter(|i| *i >= 900000).collect();
    assert_eq!(
        places,
        (900101..=900110).collect::<Vec<_>>(),
        "the places of /drivers that hold a declaration"
    );
    let declarations: Vec<i64> = rows(&res)
        .into_iter()
        .filter(|i| (80101..=80110).contains(i))
        .collect();
    assert_eq!(declarations, (80101..=80110).collect::<Vec<_>>());
    assert!(!says_incomplete(&res), "{:?}", messages(&res));
}

/// Case 11b at the cap: /drivers, twelve places, is walked to from its two
/// children and kept with the two places that refer to them, one symbol:
/// whole (unit W1; from U1 to W1 all twelve).
#[test]
fn a_container_with_more_places_than_the_cap_is_whole() {
    let res = run_capped(r#"dir("/drivers") { "__weak" ; "NULL" }"#);
    let want = vec![150, 151, 220, 900003, 900011];
    assert_eq!(rows(&res), want);
    assert!(!says_incomplete(&res), "{:?}", messages(&res));
}

/// An optional statement lists by symbol: ksys_read refers to vfs_read,
/// one symbol with two instances (its definition and the declaration in
/// fs.h).  At a cap of one symbol the listing is whole, both instances.
#[test]
fn an_optional_statement_keeps_every_row_of_its_symbols() {
    let res = run_query_with_read_cap(FIXTURE, r#"func("ksys_read") { }"#, 1);
    assert_eq!(rows(&res), vec![10, 11, 60]);
    assert!(!says_incomplete(&res), "{:?}", messages(&res));
}

/// A `some` leaf tested per row of its whole parent streams the rows of its
/// symbols: ksys_read's one function, vfs_read, with both its instances.
#[test]
fn a_tested_leaf_keeps_every_row_of_its_symbols() {
    let res = run_query_with_read_cap(FIXTURE, r#"func("ksys_read") { some func }"#, 1);
    assert_eq!(rows(&res), vec![10, 11, 60]);
    assert!(!says_incomplete(&res), "{:?}", messages(&res));
}

/// Past the cap in symbols the statement is cut, and says how many SYMBOLS
/// it found at least: kfree's 24 referrers at a cap of 8 keep 9.
#[test]
fn a_statement_past_the_cap_in_symbols_says_how_many_symbols() {
    let res = run_capped(r#"func { "kfree" }"#);
    let referrers: Vec<i64> = symbols(&res).into_iter().filter(|s| *s != KFREE).collect();
    assert_eq!(referrers.len(), 9, "{referrers:?}");
    assert!(
        says(&res, "at least 9 symbols in `func`"),
        "{:?}",
        messages(&res)
    );
}

/// The rows a statement keeps are bounded too: 10 × the read cap
/// (`KEPT_ROWS_PER_CAP`), ten rows at a cap of one.  /drivers is ONE symbol
/// in twelve places, eleven of which witness its lines (probes.c refers to
/// NULL, each driver file holds init_module): within the cap in symbols,
/// past the budget in rows.  The read keeps eleven of its places (one past
/// the budget, saying there were more) and is cut, and says so: every
/// symbol is there, not every instance read (unit U2b; before it, "at least 1
/// symbol").  (Before unit W1 the query was case 11b, whose twelve places
/// it kept; it keeps two now.)
#[test]
fn one_symbol_past_the_kept_rows_budget_is_cut_by_rows() {
    let res = run_query_with_read_cap(
        FIXTURE,
        r#"dir("/drivers") { "NULL" ; has func("init_module") }"#,
        1,
    );
    let places: Vec<i64> = rows(&res).into_iter().filter(|i| *i >= 900000).collect();
    assert_eq!(
        places.len(),
        11,
        "places of /drivers, past the budget: {places:?}"
    );
    assert!(
        says(
            &res,
            r#"the 1 symbol in `dir("/drivers")` is here, but not every instance of it was read"#
        ),
        "{:?}",
        messages(&res)
    );
    // Every symbol of /drivers is there (unit U2b): not every instance of it is read,
    // not "at least".  What is read out from part of its rows is a lower
    // bound: `"NULL"` says there may be more.
    assert!(
        !says(&res, r#"at least 1 symbol in `dir("/drivers")`"#),
        "{:?}",
        messages(&res)
    );
    assert!(
        says(&res, r#"in `"NULL"`"#) && says(&res, "there may be more"),
        "{:?}",
        messages(&res)
    );
}

// EVERY READ THAT KEEPS A STATEMENT'S ROWS COUNTS SYMBOLS (unit U2b): a
// statement read on its own and the probes keep the rows of at most cap + 1
// symbols, every row of each, within the row budget (10 × the cap), as the
// compiled core and the derives do (unit U2).  A cut says what is missing:
// past the cap in symbols, symbols; past the row budget with every symbol
// found, rows of some of them ("not every instance read").

/// init_module is ONE symbol with ten declarations: past the cap of 8 in
/// rows, within it in symbols, within the row budget of 80.  Alone it is
/// whole: every declaration, nothing said.
#[test]
fn a_statement_alone_on_one_symbol_with_more_rows_than_the_cap_is_whole() {
    let res = run_capped(r#"func("init_module")"#);
    assert_eq!(symbols(&res), vec![INIT_MODULE]);
    assert_eq!(rows(&res), (80101..=80110).collect::<Vec<_>>());
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));
}

/// Alone on more symbols than the cap the statement is cut: drv1_probe ..
/// drv20_probe are twenty symbols; it keeps nine, and says so as a
/// statement alone does.
#[test]
fn a_statement_alone_on_more_symbols_than_the_cap_is_cut() {
    let res = run_capped(r#"func(g"drv*")"#);
    assert_eq!(symbols(&res).len(), CAP + 1, "{:?}", symbols(&res));
    assert_eq!(
        messages(&res),
        vec![at_least_of_the_answer(&res, r#"func(g"drv*")"#)],
    );
    assert!(!says(&res, "not every instance"), "{:?}", messages(&res));
}

/// /drivers is one symbol in twelve places; at a cap of one its rows pass
/// the row budget (ten).  Alone not every instance of it is read: its one symbol is
/// there, eleven of its places.  What is read from those places is a lower
/// bound, so the optional statement below it says there may be more.
#[test]
fn a_statement_alone_past_the_row_budget_is_shown_in_part() {
    let res = run_query_with_read_cap(FIXTURE, r#"dir("/drivers") { }"#, 1);
    assert!(symbols(&res).contains(&DRIVERS), "{:?}", symbols(&res));
    let places: Vec<i64> = rows(&res).into_iter().filter(|i| *i >= 900000).collect();
    assert_eq!(places.len(), 11, "{places:?}");
    assert!(
        says(
            &res,
            r#"the 1 symbol in `dir("/drivers")` is here, but not every instance of it was read"#
        ),
        "{:?}",
        messages(&res)
    );
    assert!(
        !says_a_lower_bound_of(&res, r#"dir("/drivers")"#),
        "{:?}",
        messages(&res)
    );
    assert!(
        says(&res, "in `{ }`") && says(&res, "there may be"),
        "{:?}",
        messages(&res)
    );
}

/// A probe counts symbols too: init_module's probe is whole at a cap of 8
/// (one symbol, ten rows), so the directory is read with its ten rows
/// bound by id and the core is whole.
#[test]
fn a_probe_on_one_symbol_with_many_rows_is_whole() {
    let (res, ctx) = crate::test_util::run_query_with_context(
        FIXTURE,
        r#"dir("/drivers") { has func("init_module") }"#,
        Some(CAP),
    );
    let resolved: Vec<(String, Option<usize>)> = ctx
        .probes
        .activations()
        .iter()
        .map(|p| (p.query_statement.trim().to_string(), p.resolved))
        .collect();
    assert!(
        resolved.contains(&(r#"has func("init_module")"#.to_string(), Some(10))),
        "{resolved:?}"
    );
    assert!(rows(&res).contains(&80101), "{:?}", rows(&res));
    assert!(!says_incomplete(&res), "{:?}", messages(&res));
}

/// The lone label use of unit U4b on the merged name, under law M
/// (`DECISIONS.md` §4h): `#i symbol` stands for init_module, one symbol of
/// ten rows.  Its rows fit the row budget, so it is whole, and the optional
/// statement below it is read from all of them.  Unmarked, `#i` stands for
/// the one declaration c1.c holds, and is whole too.
#[test]
fn a_lone_label_use_on_one_symbol_with_many_rows_is_whole() {
    let declarations = |res: &ExecutionResult| -> Vec<i64> {
        rows(res)
            .into_iter()
            .filter(|i| (80101..=80110).contains(i))
            .collect()
    };
    let res =
        run_capped(r#"file("/drivers/char/c1.c") { has @i func("init_module") } ; #i symbol { }"#);
    assert_eq!(declarations(&res), (80101..=80110).collect::<Vec<_>>());
    assert!(!says_incomplete(&res), "{:?}", messages(&res));
    let res = run_capped(r#"file("/drivers/char/c1.c") { has @i func("init_module") } ; #i { }"#);
    assert_eq!(declarations(&res).len(), 1, "{:?}", rows(&res));
    assert!(!says_incomplete(&res), "{:?}", messages(&res));
}

// A STATEMENT STANDS FOR INSTANCES; `symbol` MARKS IT AS STANDING FOR
// SYMBOLS (`DECISIONS.md` §4h, unit M1).  A containment row reaches the held
// instance: a header holds a declaration, which refers to nothing, so the
// unmarked statement is empty.  Marked, the child stands for its symbol:
// the parent holds some instance of it, and its braces are met by any
// instance of it (the definition elsewhere).  These tests asked the symbol
// reading from unit U3 to M1 unmarked; they ask it with the mark now.

/// Case 1 of the law: fs.h declares vfs_read, whose definition calls
/// rw_verify_area.  Unmarked: empty.  Marked: the header, the definition
/// (the instance that met the braces) and what it calls.
#[test]
fn a_header_holds_the_symbol_its_declaration_is_of() {
    let res = run(r#"file("/include/fs.h") { has func("vfs_read") { "rw_verify_area" } }"#);
    assert!(rows(&res).is_empty(), "{:?}", rows(&res));
    let res = run(r#"file("/include/fs.h") { has func("vfs_read") symbol { "rw_verify_area" } }"#);
    assert_eq!(rows(&res), vec![10, 30, 10002]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));

    let res = run(r#"file("/law/inc/lw.h") { has func("lw_read") { "lw_check" } }"#);
    assert!(rows(&res).is_empty(), "{:?}", rows(&res));
    let res = run(r#"file("/law/inc/lw.h") { has func("lw_read") symbol { "lw_check" } }"#);
    assert_eq!(rows(&res), vec![10061, 30010, 30030]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));
}

/// A function with two definitions: lw.h declares lw_two; the definition in
/// lw_two_a.c refers to lw_a, the one in lw_two_b.c to lw_b.  Marked, kept
/// with the definition that met the braces; and a directory that holds only
/// the other definition (/law/drv) holds the symbol all the same.
/// Unmarked, neither: the held instance does not refer to lw_a.
#[test]
fn a_parent_holds_a_symbol_whose_other_thing_meets_the_braces() {
    let res = run(r#"file("/law/inc/lw.h") { has func("lw_two") symbol { "lw_a" } }"#);
    assert_eq!(rows(&res), vec![10061, 30020, 30050]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));

    let res = run(r#"dir("/law/drv") { has func("lw_two") symbol { "lw_a" } }"#);
    assert_eq!(rows(&res), vec![30020, 30050, 310364]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));

    let res = run(r#"dir("/law/drv") { has func("lw_two") { "lw_a" } }"#);
    assert!(rows(&res).is_empty(), "{:?}", rows(&res));
}

// A HAS-EDGE REACHES THE CHILD'S SYMBOL (unit U5).  An edge is drawn from a
// shown row to a shown symbol when the row holds, in its interval, a visible
// instance of the symbol, kept by the child's statement or not: the held
// instance is the edge's witness.  Each held instance gets one edge, to the
// tightest shown row that holds it.

/// The containment edges an answer draws, as (parent row, child symbol,
/// witness), sorted.
fn has_edges(res: &ExecutionResult) -> Vec<(i64, i64, i64)> {
    let mut edges: Vec<(i64, i64, i64)> = res
        .has_edges
        .0
        .iter()
        .map(|e| (e.parent_instance.into(), e.child.0, e.child_instance.into()))
        .collect();
    edges.sort();
    edges
}

/// The header declares the function whose definition met the braces: the
/// statement keeps the definition, and the header's edge to the function is
/// witnessed by the declaration, which is not one of the answer's rows.
#[test]
fn a_header_has_an_edge_to_the_function_it_declares() {
    let res = run(r#"file("/law/inc/lw.h") { has func("lw_read") symbol { "lw_check" } }"#);
    assert_eq!(
        rows(&res),
        vec![10061, 30010, 30030],
        "the rows are as before"
    );
    assert_eq!(has_edges(&res), vec![(10061, 3001, 30011)]);

    let res = run(r#"file("/include/fs.h") { has func("vfs_read") symbol { "rw_verify_area" } }"#);
    assert_eq!(rows(&res), vec![10, 30, 10002], "the rows are as before");
    assert_eq!(has_edges(&res), vec![(10002, 1, 11)]);
}

/// A function declared in a shown header and defined in a shown source
/// file: each holds an instance of it, and each instance gets its edge.
#[test]
fn a_function_declared_and_defined_in_two_shown_files_has_two_edges() {
    let res = run(
        r#"file("/law/inc/lw.h") { has func("lw_read") symbol { "lw_check" } } ; file("/law/core/lw_read.c")"#,
    );
    assert_eq!(
        has_edges(&res),
        vec![
            (10061, 3001, 30011),
            (10062, 3001, 30010),
            (10062, 3003, 30030),
        ]
    );
}

/// A symbol with an instance in each of ten driver files, one of them
/// shown: the shown file's edge is witnessed by its own declaration, and a
/// shown file that holds none of them has no edge.
#[test]
fn a_container_that_holds_no_instance_of_a_shown_symbol_has_no_edge() {
    let res = run(
        r#"file("/drivers/char/c1.c") { has func("init_module") } ; file("/drivers/probes.c")"#,
    );
    assert_eq!(has_edges(&res), vec![(10101, 800, 80101)]);
}

/// The braces still hold of ONE thing: hyperv_cleanup's __weak default
/// refers to __weak and its override to hv_set_msr; no one definition does
/// both.  Empty, whether its rows are walked to or tested.
#[test]
fn two_things_of_one_symbol_do_not_meet_one_statements_braces() {
    for res in [
        run(r#"func("hyperv_cleanup") { "hv_set_msr" ; "__weak" }"#),
        run_capped(r#"func("hyperv_cleanup") { "hv_set_msr" ; "__weak" }"#),
    ] {
        assert!(rows(&res).is_empty(), "{:?}", rows(&res));
    }
}

/// A macro name defined in three files is one symbol: /law/drv holds the
/// definition in lw_two_b.c, and the one in lw_two_a.c names LW_T.  Kept
/// through the symbol (marked); the held definition names nothing.
#[test]
fn a_macro_defined_in_three_files_is_one_symbol() {
    let res = run(r#"dir("/law/drv") { has macro("LW_NAME") symbol { "LW_T" } }"#);
    assert_eq!(rows(&res), vec![30101, 30110, 310364]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));
    let res = run(r#"dir("/law/drv") { has macro("LW_NAME") { "LW_T" } }"#);
    assert!(rows(&res).is_empty(), "{:?}", rows(&res));
}

/// A child with no braces reached by `has` keeps the instances the parent
/// holds (unit W1; from U3 to W1 every row of each symbol held): lw.h
/// holds the declaration of lw_read, whether the line is a test between two
/// statements read whole or a walk down from the directory to a child cut
/// at its probe.
#[test]
fn a_leaf_reached_by_has_keeps_the_held_instances() {
    let res = run(r#"file("/law/inc/lw.h") { has func("lw_read") }"#);
    assert_eq!(rows(&res), vec![10061, 30011]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));

    // `lw_*` has more rows than the cap: walked to from /law/core, which
    // holds six of the seven functions (not lw_b), by the rows in its two
    // files; both its places hold one.
    let res = run_capped(r#"dir("/law/core") { has func(g"lw_*") }"#);
    assert_eq!(
        rows(&res),
        vec![30010, 30020, 30030, 30040, 30050, 30070, 310262, 310263]
    );
    assert!(!says_incomplete(&res), "{:?}", messages(&res));
}

/// A parent walked to from marked children is reached from every instance
/// of their symbols: of the files, only lw.h holds both lw_two (whose
/// definition in lw_two_b.c refers to lw_b) and lw_read (whose definition
/// refers to lw_check), through its two declarations.  At the cap `file`
/// is cut at its probe and walked to; uncapped it is read whole and tested.
/// Unmarked, a file must hold the instances that meet the braces, and no
/// file holds both definitions.
#[test]
fn a_parent_is_reached_from_every_thing_of_its_childrens_symbols() {
    let q = r#"file { has func("lw_two") symbol { "lw_b" } ; has func("lw_read") symbol { "lw_check" } }"#;
    for res in [run(q), run_capped(q)] {
        assert_eq!(rows(&res), vec![10061, 30010, 30022, 30030, 30060]);
        assert!(!says_incomplete(&res), "{:?}", messages(&res));
    }
    let q = r#"file { has func("lw_two") { "lw_b" } ; has func("lw_read") { "lw_check" } }"#;
    for res in [run(q), run_capped(q)] {
        assert!(rows(&res).is_empty(), "{:?}", rows(&res));
    }
}

/// A `some` leaf tested per row of its parent streams the instances the
/// parent holds (unit W1; from U3 to W1 every row of the symbols held, the
/// definitions of lw_two and lw_read too): lw.h declares lw_read and
/// lw_two.
#[test]
fn a_tested_leaf_streams_the_held_instances() {
    let res = run(r#"file("/law/inc/lw.h") { some func }"#);
    assert_eq!(rows(&res), vec![10061, 30011, 30021]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));
}

// AN OPTIONAL STATEMENT FOLLOWS THE LAW AND KEEPS WITNESS ROWS (`DECISIONS.md`
// §4h, units W2 and M2).  An optional statement is read from its
// neighbour's rows by a derive, and the derive follows the law a line of
// the compiled core does: a statement stands for instances, or, when it says
// `symbol`, for symbols; a containment row reaches the held instance, a
// reference row the named symbol.  An optional child is read from every
// place of its parent's things (every instance of a marked parent's
// symbol), an optional parent from the children's things (every instance
// of a marked child's symbol).  What it keeps is the oracle's point 7: an
// optional parent the rows whose own interval holds a child's thing or
// refers to a child's symbol; an optional child the instances held and
// every row of a symbol referred to; a marked one with braces every row of
// the symbols it matched.  Each case is asked unmarked and marked (unit
// M2; from W2 to M2 the unmarked form gave the marked answer).

/// An optional child of a file that declares functions defined elsewhere:
/// lw.h holds the declarations of lw_read and lw_two and the macro LW_T.
/// Unmarked, with braces or without, the child is the declarations, which
/// refer to nothing.  Marked without braces it keeps the held declarations
/// too; marked with braces, every row of the two functions (their
/// definitions included), so that the lines below start from every
/// instance of them: lw_read's definition calls lw_check, lw_two's two
/// definitions lw_a and lw_b.
#[test]
fn an_optional_child_keeps_what_its_line_reaches() {
    let res = run(r#"file("/law/inc/lw.h") { has }"#);
    assert_eq!(rows(&res), vec![10061, 30011, 30021, 30110]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));

    // The declarations refer to nothing: `{ }` below them says so (unit N5).
    for (q, said) in [
        (r#"file("/law/inc/lw.h") { has func }"#, vec![]),
        (
            r#"file("/law/inc/lw.h") { has func { } }"#,
            vec!["`{ }` found nothing that relates to `has func`"],
        ),
        (r#"file("/law/inc/lw.h") { has func symbol }"#, vec![]),
    ] {
        let res = run(q);
        assert_eq!(rows(&res), vec![10061, 30011, 30021], "{q}");
        assert_eq!(messages(&res), said, "{q}");
    }

    let res = run(r#"file("/law/inc/lw.h") { has func symbol { } }"#);
    assert_eq!(
        rows(&res),
        vec![10061, 30010, 30011, 30020, 30021, 30022, 30030, 30050, 30060]
    );
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));
}

/// An optional child of a file that holds a merged name: c1.c declares
/// init_module, one symbol with an instance in each of ten driver files.
/// Unmarked, the child is the row c1.c holds; marked, every row of the
/// symbol (one symbol: whole at a read cap of eight as uncapped).
#[test]
fn an_optional_child_of_a_merged_name_is_the_held_row() {
    for q in [
        r#"file("/drivers/char/c1.c") { has func { } }"#,
        r#"file("/drivers/char/c1.c") { func { } }"#,
    ] {
        for res in [run(q), run_capped(q)] {
            assert_eq!(rows(&res), vec![10101, 80101], "{q}");
            assert!(!says_incomplete(&res), "{q}: {:?}", messages(&res));
        }
    }
    let mut every = vec![10101];
    every.extend(80101..=80110);
    for q in [
        r#"file("/drivers/char/c1.c") { has func symbol { } }"#,
        r#"file("/drivers/char/c1.c") { func symbol { } }"#,
    ] {
        for res in [run(q), run_capped(q)] {
            assert_eq!(rows(&res), every, "{q}");
            assert!(!says_incomplete(&res), "{q}: {:?}", messages(&res));
        }
    }
}

/// An optional parent of a merged name: LW_NAME is one symbol defined in
/// three files, and only its definition in lw_two_a.c names LW_T (the one
/// row the macro keeps).  Unmarked, the file that holds that definition;
/// marked, every file that holds a definition of the symbol, each with its
/// own row.
#[test]
fn an_optional_parent_holds_some_instance_of_the_childs_symbol() {
    let res = run(r#"file { has macro("LW_NAME") { "LW_T" } }"#);
    assert_eq!(rows(&res), vec![10063, 30101, 30110]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));

    let res = run(r#"file { has macro("LW_NAME") symbol { "LW_T" } }"#);
    assert_eq!(rows(&res), vec![10062, 10063, 10064, 30101, 30110]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));
}

/// An optional parent of a function defined in one file and declared in a
/// header: lw_read's definition calls lw_check.  Unmarked, the file that
/// holds the definition; marked, the header that declares it too.
#[test]
fn an_optional_parent_holds_the_childs_instance() {
    let res = run(r#"file { has func("lw_read") { "lw_check" } }"#);
    assert_eq!(rows(&res), vec![10062, 30010, 30030]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));

    let res = run(r#"file { has func("lw_read") symbol { "lw_check" } }"#);
    assert_eq!(rows(&res), vec![10061, 10062, 30010, 30030]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));
}

/// A marked parent kept by the core is followed from every instance of its
/// symbol: fs.h declares vfs_read, whose definition holds `ret`.  Unmarked,
/// the declaration holds nothing; marked, the optional child is read from
/// the definition too, marked or not.
#[test]
fn an_optional_child_of_a_marked_parent_is_read_from_every_instance() {
    let res = run(r#"file("/include/fs.h") { has func("vfs_read") { has } }"#);
    assert_eq!(rows(&res), vec![11, 10002]);
    // `ret` holds and refers to nothing: `{ }` below it says so (unit N5).
    for (q, said) in [
        (
            r#"file("/include/fs.h") { has func("vfs_read") symbol { has } }"#,
            vec![],
        ),
        (
            r#"file("/include/fs.h") { has func("vfs_read") symbol { has data symbol } }"#,
            vec![],
        ),
        (
            r#"file("/include/fs.h") { has func("vfs_read") symbol { has data symbol { } } }"#,
            vec!["`{ }` found nothing that relates to `has data symbol`"],
        ),
    ] {
        let res = run(q);
        assert_eq!(rows(&res), vec![10, 11, 20, 10002], "{q}");
        assert_eq!(messages(&res), said, "{q}");
    }
}

/// An optional parent of a child that met its braces in one definition:
/// only lw_two's definition in lw_two_b.c refers to lw_b.  Unmarked, what
/// holds that definition: its file, its directory's place and its module's.
/// Marked, lw.h holds the declaration of lw_two and lw_two_a.c its other
/// definition, so both hold the symbol.  Each directory and the module
/// keeps the place that holds an instance, not its other places (310262
/// over lw_read.c, 320162 over lw_read.c).
#[test]
fn an_optional_parent_is_reached_from_every_thing_of_the_symbol() {
    let res = run(r#"{ has func("lw_two") { "lw_b" } }"#);
    assert_eq!(rows(&res), vec![10064, 30022, 30060, 310364, 320164]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));

    let res = run(r#"{ has func("lw_two") symbol { "lw_b" } }"#);
    assert_eq!(
        rows(&res),
        vec![10061, 10063, 10064, 30022, 30060, 310161, 310263, 310364, 320164]
    );
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));
}

/// A module or a directory as an optional parent is one thing in many
/// places, and it keeps the place that witnesses the line: /law/core holds
/// lw_check in one of its two files, lwmod lw_b in one of its two.
#[test]
fn an_optional_container_parent_keeps_the_witnessing_place() {
    let res = run(r#"dir { has func("lw_check") }"#);
    assert_eq!(rows(&res), vec![30030, 310262]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));

    let res = run(r#"mod { has func("lw_b") }"#);
    assert_eq!(rows(&res), vec![30060, 320164]);
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));

    let res = run(r#"{ has func("lw_read") }"#);
    assert_eq!(
        rows(&res),
        vec![10061, 10062, 30010, 30011, 310161, 310262, 320162]
    );
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));
}

/// An optional child of a container kept by one place is read from the
/// whole container, no mark needed (a container is one thing by nature):
/// lwmod keeps the place over lw_read.c (it holds lw_check), and `has func`
/// lists the functions of both its files, with braces or without; what
/// they refer to is read from those rows.  Marked, every row of their
/// symbols (lw_read's declaration, lw_two's other definition and its
/// declaration, lw_both's other definition), and what those refer to
/// (lw_a).
#[test]
fn an_optional_child_of_a_container_is_read_from_every_place() {
    let res = run(r#"mod("lwmod") { has func("lw_check") ; has func }"#);
    assert_eq!(
        rows(&res),
        vec![30010, 30022, 30030, 30040, 30060, 30071, 320162]
    );
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));

    let res = run(r#"mod("lwmod") { has func("lw_check") ; has func { } }"#);
    assert_eq!(
        rows(&res),
        vec![30010, 30022, 30030, 30040, 30060, 30071, 320162]
    );
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));

    let res = run(r#"mod("lwmod") { has func("lw_check") ; has func symbol { } }"#);
    assert_eq!(
        rows(&res),
        vec![30010, 30011, 30020, 30021, 30022, 30030, 30040, 30050, 30060, 30070, 30071, 320162]
    );
    assert!(res.warnings.is_empty(), "{:?}", messages(&res));
}

/// The cap counts symbols on a marked derive too (unit U2): c1.c holds one
/// declaration of init_module, a symbol with ten rows, more than the read
/// cap of eight.  Marked, with braces, the optional child keeps all ten; it
/// is one symbol, so it is whole.  Past the cap in symbols it is cut and
/// says so: /drivers holds more functions than eight, each with its rows.
#[test]
fn an_optional_child_of_a_symbol_with_many_rows_is_whole_in_symbols() {
    let res = run_capped(r#"file("/drivers/char/c1.c") { has func symbol { } }"#);
    let mut want = vec![10101];
    want.extend(80101..=80110);
    assert_eq!(rows(&res), want);
    assert!(!says_incomplete(&res), "{:?}", messages(&res));

    let res = run_capped(r#"dir("/drivers") { has func symbol { } }"#);
    assert!(
        says(&res, "symbols in `has func symbol`"),
        "{:?}",
        messages(&res)
    );
}

/// Past the cap in symbols an optional parent is cut and says so; every
/// row it lists is a true row: ten files each declare init_module.
#[test]
fn an_optional_parent_past_the_cap_is_a_lower_bound() {
    let res = run_capped(r#"file { has func("init_module") }"#);
    let files: Vec<i64> = rows(&res).into_iter().filter(|i| *i < 80000).collect();
    assert!(files.len() >= 9, "{files:?}");
    assert!(
        files.iter().all(|f| (10101..=10110).contains(f)),
        "{files:?}"
    );
    assert!(
        says(&res, "at least 9 symbols in `file`"),
        "{:?}",
        messages(&res)
    );
}
