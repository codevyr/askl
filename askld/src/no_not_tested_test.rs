//! WHAT `no` DID NOT TEST, SAID (roadmap unit NO3; `DECISIONS.md` §4j, "The
//! texts of what `no` did not test", the owner's texts of 2026-12-24).  One
//! test per sentence with its exact text, one per "said only when" pinning
//! the silence in the other case, and one per offer: the offered query
//! parses, runs, and does what the sentence says.  The answers themselves
//! are the reference evaluator's (`corpus::NO`).

use crate::diagnostic::DiagnosticKind;
use crate::statement::ExecutionResult;
use crate::test_util::{
    run_query, run_query_with_context, run_query_with_walk_budgets, TEST_INPUT_ADVERSARIAL_CASES,
};

const FIXTURE: &str = TEST_INPUT_ADVERSARIAL_CASES;

fn said(res: &ExecutionResult) -> Vec<String> {
    res.warnings.iter().map(|w| w.message.clone()).collect()
}

fn symbols(res: &ExecutionResult) -> Vec<i64> {
    let mut ids: Vec<i64> = res.nodes.0.iter().map(|n| n.symbol.id.into()).collect();
    ids.sort();
    ids.dedup();
    ids
}

fn says_incomplete(res: &ExecutionResult) -> bool {
    res.warnings
        .iter()
        .any(|w| w.kind == DiagnosticKind::Truncation)
}

/// The query's answer and what it says, unrecorded.
fn run(query: &str) -> ExecutionResult {
    run_query_with_context(FIXTURE, query, None).0
}

/// What the query says, exactly, and where: each sentence at the words of
/// the statement it names.
fn says_exactly(query: &str, expected: &[&str]) -> ExecutionResult {
    let res = run_query(FIXTURE, query);
    assert_eq!(said(&res), expected, "`{query}`");
    res
}

fn says_none_with(query: &str, words: &str) -> ExecutionResult {
    let res = run(query);
    assert!(
        said(&res).iter().all(|m| !m.contains(words)),
        "`{query}` says {words:?}: {:?}",
        said(&res)
    );
    res
}

/// Where the warning that says `words` stands in the query.
fn stands_at(res: &ExecutionResult, query: &str, words: &str) -> String {
    let w = res
        .warnings
        .iter()
        .find(|w| w.message.contains(words))
        .unwrap_or_else(|| panic!("no warning with {words:?}: {:?}", said(res)));
    query[w.start()..w.end()].to_string()
}

// ---------------------------------------------------------------- 1

/// 1. A name under `no` that matches nothing: the query is answered, and
/// says so with the `no` statement and the parent.  At the name's words.
#[test]
fn a_name_under_no_that_matches_nothing_kept_every_parent() {
    let query = r#"func(g"vfs_*") { no "kfreee" }"#;
    let res = says_exactly(
        query,
        &[r#"`"kfreee"` matched no symbols, so `no "kfreee"` kept every `func(g"vfs_*")`"#],
    );
    assert_eq!(symbols(&res), vec![1, 4, 5, 7]);
    assert_eq!(stands_at(&res, query, "kept every"), r#""kfreee""#);
    assert_eq!(res.warnings[0].kind, DiagnosticKind::NoMatch);
}

/// A required statement inside `no` that matches nothing: its words first,
/// the `no` statement after "so".
#[test]
fn a_deeper_name_that_matches_nothing_is_said_with_its_no_statement() {
    let query = r#"func(g"vfs_*") { no func { "kfreee" } }"#;
    let res = says_exactly(
        query,
        &[
            r#"`"kfreee"` matched no symbols, so `no func { "kfreee" }` kept every `func(g"vfs_*")`"#,
        ],
    );
    assert_eq!(symbols(&res), vec![1, 4, 5, 7]);
}

/// Said only when the line left no parent out: bd_user's callee bd_ext is
/// only declared, so bd_user is left out (unknown inside `no` is never a
/// yes), and "kept every" would be false.  The bare sentence stands, and
/// sentence 2 says why bd_user is left out.
#[test]
fn kept_every_is_not_said_when_a_parent_was_left_out() {
    says_exactly(
        r#"func("bd_user") { no func { "kfreee" } }"#,
        &[
            r#"`"kfreee"` matched no symbols"#,
            r#"1 symbol in `func("bd_user")` is left out: it relates to a `func` that is only declared in this index, so `{ "kfreee" }` could not be asked of it."#,
        ],
    );
}

/// Nor when no parent was asked: the prototypes in fs.h have no body, so
/// `has func` kept none whatever `no` found; "kept every" would be false.
/// The bare sentence, and BN's sentence A for what was not asked.
#[test]
fn kept_every_is_not_said_when_no_parent_was_asked() {
    says_exactly(
        r#"file("/include/fs.h") { has func { no "zzz" } }"#,
        &[
            r#"`"zzz"` matched no symbols"#,
            r#"2 symbols in `has func` are only declared here, so `{ no "zzz" }` was not asked of them: write `has func symbol` to ask their definitions."#,
        ],
    );
}

/// The spelling that finds something is offered for the name, as for any
/// other: `"kfree"` in place of `"kfreee"`, which keeps the `no`.
#[test]
fn a_name_under_no_that_matches_nothing_is_offered_its_spelling() {
    let res = run(r#"func(g"vfs_*") { no "kfreee" }"#);
    let w = &res.warnings[0];
    assert!(
        w.suggestions.iter().any(|s| s.contains("kfree")),
        "{:?}",
        w.suggestions
    );
}

// ---------------------------------------------------------------- 2

/// 2. A parent left out because what its line under `no` reaches has no
/// body anywhere: bd_user's only callee, bd_ext, is only declared.
#[test]
fn a_parent_left_out_for_a_callee_with_no_body_is_counted() {
    let query = r#"func("bd_user") { no func { "bd_type" } }"#;
    let res = says_exactly(
        query,
        &[
            r#"1 symbol in `func("bd_user")` is left out: it relates to a `func` that is only declared in this index, so `{ "bd_type" }` could not be asked of it."#,
        ],
    );
    assert_eq!(symbols(&res), Vec::<i64>::new());
    assert_eq!(stands_at(&res, query, "left out"), r#"no func"#);
}

/// Said only when a parent was left out so: bd_main's callee bd_fn has a
/// body, and is asked.
#[test]
fn a_callee_with_a_body_is_not_said_to_be_only_declared() {
    let res = says_none_with(r#""bd_main" { no func { "kfree" } }"#, "only declared");
    assert_eq!(symbols(&res), vec![4007]);
}

// ---------------------------------------------------------------- 3

/// 3. Case 10's sentence: the linux index states no roles; vfs_read refers
/// to rw_verify_area without stating one.
#[test]
fn an_unstated_role_under_no_calls_is_said_once_for_every_case() {
    let query = r#""vfs_read" { no calls "rw_verify_area" }"#;
    let res = says_exactly(
        query,
        &[
            r#"1 symbol in `"vfs_read"` is left out: it refers to `"rw_verify_area"` without stating a role, so `no calls` could not be decided for it. `no refs "rw_verify_area"` asks for no reference at all."#,
        ],
    );
    assert_eq!(
        stands_at(&res, query, "stating a role"),
        r#"no calls "rw_verify_area""#
    );
    // In an index that states roles, the same sentence.
    says_exactly(
        r#""x" { no calls "t2" }"#,
        &[
            r#"1 symbol in `"x"` is left out: it refers to `"t2"` without stating a role, so `no calls` could not be decided for it. `no refs "t2"` asks for no reference at all."#,
        ],
    );
}

/// Said only when a parent was left out for it: x calls t1, which is
/// stated, so the answer is empty for a known line.
#[test]
fn a_stated_call_is_not_said_to_be_undecided() {
    let res = says_none_with(r#""x" { no calls "t1" }"#, "stating a role");
    assert_eq!(symbols(&res), Vec::<i64>::new());
}

/// The offer runs and asks for no reference at all: a parent that refers
/// to the target is left out, one that does not is kept.
#[test]
fn the_offer_of_no_refs_asks_for_no_reference_at_all() {
    let res = run(r#""vfs_read" { no refs "rw_verify_area" }"#);
    assert_eq!(symbols(&res), Vec::<i64>::new());
    let res = run(r#""x" { no refs "t2" }"#);
    assert_eq!(symbols(&res), Vec::<i64>::new());
    let res = run(r#""vfs_read" { no refs "kfree" }"#);
    assert_eq!(symbols(&res), vec![1]);
}

// ---------------------------------------------------------------- 4

/// 4. What the query hides: m3's only callee is kfree, hidden, so `no
/// func` kept m3 on what it did not test.
#[test]
fn a_parent_kept_although_it_relates_to_what_is_hidden_is_counted() {
    let query = r#""m3" { context hide("kfree"); no func }"#;
    let res = says_exactly(
        query,
        &[
            r#"1 symbol in `"m3"` is kept although it relates to what `hide("kfree")` (line 1) hides: `no func` did not test it. Write `unhide` on it (`no func unhide`) to test everything."#,
        ],
    );
    assert_eq!(symbols(&res), vec![503]);
    assert_eq!(stands_at(&res, query, "kept although"), "no func");
}

/// Said only when hiding changed which parents are kept: m2 calls m3,
/// which is not hidden, and is left out whatever is hidden.
#[test]
fn hiding_that_changed_nothing_is_not_said() {
    let res = says_none_with(
        r#""m2" { context hide("kfree"); no func }"#,
        "kept although",
    );
    assert_eq!(symbols(&res), Vec::<i64>::new());
}

/// The offer runs and tests everything: m3 is left out.
#[test]
fn unhide_on_the_no_statement_tests_everything() {
    let res = run(r#""m3" { context hide("kfree"); no func unhide }"#);
    assert_eq!(symbols(&res), Vec::<i64>::new());
    let res = says_none_with(
        r#""m3" { context hide("kfree"); no func unhide }"#,
        "kept although",
    );
    assert_eq!(symbols(&res), Vec::<i64>::new());
}

/// What the statement's own word hides is hidden on purpose: the sentence
/// is said, and `unhide` is not offered (as notice 7 does).
#[test]
fn a_hide_on_the_no_statement_is_said_without_the_offer() {
    says_exactly(
        r#""m3" { no func hide("kfree") }"#,
        &[
            r#"1 symbol in `"m3"` is kept although it relates to what `hide("kfree")` (line 1) hides: `no func hide("kfree")` did not test it."#,
        ],
    );
}

// ---------------------------------------------------------------- 5

/// 5. Folded symbols under a `no` child that names nothing: the only
/// callee of __x64_sys_rd is folded.
#[test]
fn a_parent_kept_although_it_relates_to_folded_symbols_is_counted() {
    let query = r#""__x64_sys_rd" { no calls func }"#;
    let res = says_exactly(
        query,
        &[
            r#"1 symbol in `"__x64_sys_rd"` is kept although it relates to folded (macro-generated) symbols: `no calls func` did not test them. Add `unnest` to test them (`unnest no calls func`), or name one."#,
        ],
    );
    assert_eq!(symbols(&res), vec![2301]);
}

/// The offer runs and tests them: empty.
#[test]
fn unnest_no_tests_the_folded_symbols() {
    let res = says_none_with(r#""__x64_sys_rd" { unnest no calls func }"#, "folded");
    assert_eq!(symbols(&res), Vec::<i64>::new());
}

/// A `no` child that names something is untouched by a mode and says
/// nothing of folding; one with no folded symbol about says nothing.
#[test]
fn a_named_no_child_or_no_folded_symbol_says_nothing_of_folding() {
    let res = says_none_with(r#""__x64_sys_rd" { no calls "__se_sys_rd" }"#, "folded");
    assert_eq!(symbols(&res), Vec::<i64>::new());
    let res = says_none_with(r#""mac_user" { no calls func }"#, "folded");
    assert_eq!(symbols(&res), vec![2303]);
}

// ---------------------------------------------------------------- 6

/// 6. An empty answer: every asked parent had the line.
#[test]
fn an_empty_answer_says_every_parent_relates() {
    let query = r#"func("vfs_write") { no "kfree" }"#;
    let res = says_exactly(
        query,
        &[r#"every `func("vfs_write")` relates to `"kfree"`, so `no "kfree"` keeps none"#],
    );
    assert_eq!(stands_at(&res, query, "keeps none"), r#"no "kfree""#);
    // Beside another line, which every parent passes: the second form.
    says_exactly(
        r#""vfs_write" { "rw_verify_area"; no "kfree" }"#,
        &[
            r#"every `"vfs_write"` that passes its other tests relates to `"kfree"`, so `no "kfree"` keeps none"#,
        ],
    );
}

/// AN EMPTY ANSWER BESIDE `no` SAYS WHAT IS TRUE, found from its child: of
/// read_write.c's functions only vfs_write refers to wdata_1, and it refers
/// to kfree.  Rows passed the line to `"wdata_1"`, so "none of them relate"
/// would be false; and not every function of the file refers to kfree, so
/// sentence 6 says its second form.
#[test]
fn a_statement_found_from_its_child_emptied_by_no_says_the_second_form() {
    let query = r#"file("/fs/read_write.c") { has func { "wdata_1"; no "kfree" } }"#;
    let res = says_exactly(
        query,
        &[
            r#"every `has func` that passes its other tests relates to `"kfree"`, so `no "kfree"` keeps none"#,
        ],
    );
    assert_eq!(symbols(&res), Vec::<i64>::new());
    assert_eq!(stands_at(&res, query, "keeps none"), r#"no "kfree""#);
}

/// Where no row passed the other line, nothing reached the `no` test: the
/// note of that line stands, and sentence 6 is not said.
#[test]
fn a_statement_found_from_its_child_that_nothing_reached_keeps_its_note() {
    says_exactly(
        r#"file("/fs/read_write.c") { has func { "mutex_lock"; no "kfree" } }"#,
        &[r#"`"mutex_lock"` matched symbols, but none of them relate to `has func`"#],
    );
}

/// The same law in a core: vfs_write refers to rw_verify_area and to kfree;
/// rw_verify_area, kept by `no`, refers to nothing.  The read of the core
/// counts the `no` line over the parent's own rows, so whether a row passed
/// the other line is read again without the `no` line.
#[test]
fn a_core_emptied_by_no_says_the_second_form() {
    let query = r#"func("vfs_write" or "rw_verify_area") { "rw_verify_area"; no "kfree" }"#;
    let res = says_exactly(
        query,
        &[
            r#"every `func("vfs_write" or "rw_verify_area")` that passes its other tests relates to `"kfree"`, so `no "kfree"` keeps none"#,
        ],
    );
    assert_eq!(symbols(&res), Vec::<i64>::new());
}

/// And where no row of the core passed the other line, its note stands.
#[test]
fn a_core_that_nothing_reached_the_no_test_of_keeps_its_note() {
    says_exactly(
        r#"func("vfs_readv") { "rw_verify_area"; no "kfree" }"#,
        &[r#"`"rw_verify_area"` matched symbols, but none of them relate to `func("vfs_readv")`"#],
    );
}

/// Left out as unknown or for an unstated role: sentence 2 or 3 speaks, as
/// before, and sentence 6 is not said; the note of the other line is not
/// said either, since a row passed it.
#[test]
fn an_empty_answer_beside_no_left_out_unknown_or_unstated_says_why_only() {
    says_exactly(
        r#"file("/body/bd.c") { has func { "bd_ext"; no func { "bd_type" } } }"#,
        &[
            r#"1 symbol in `has func` is left out: it relates to a `func` that is only declared in this index, so `{ "bd_type" }` could not be asked of it."#,
        ],
    );
    says_exactly(
        r#"func("bd_user" or "bd_main") { "bd_ext"; no func { "bd_type" } }"#,
        &[
            r#"1 symbol in `func("bd_user" or "bd_main")` is left out: it relates to a `func` that is only declared in this index, so `{ "bd_type" }` could not be asked of it."#,
        ],
    );
    says_exactly(
        r#"file("/ucx/r.c") { has macro { "t1"; no calls "t2" } }"#,
        &[
            r#"1 symbol in `has macro` is left out: it refers to `"t2"` without stating a role, so `no calls` could not be decided for it. `no refs "t2"` asks for no reference at all."#,
        ],
    );
    says_exactly(
        r#""x" { "t1"; no calls "t2" }"#,
        &[
            r#"1 symbol in `"x"` is left out: it refers to `"t2"` without stating a role, so `no calls` could not be decided for it. `no refs "t2"` asks for no reference at all."#,
        ],
    );
}

/// Undecided by a budget: the answer says it is incomplete, and neither
/// sentence 6 nor the note of the other line.
#[test]
fn an_empty_answer_beside_no_left_out_undecided_says_it_is_incomplete() {
    let query = r#"file("/mm/chain.c") { has func { "m3"; no func { "kfree" } } }"#;
    let (res, _) = run_query_with_walk_budgets(FIXTURE, query, (1, 1));
    assert_eq!(symbols(&res), Vec::<i64>::new());
    assert!(says_incomplete(&res), "{:?}", said(&res));
    assert!(
        said(&res)
            .iter()
            .all(|m| !m.contains("keeps none") && !m.contains("none of them relate")),
        "{:?}",
        said(&res)
    );
}

/// Said only when every asked parent was left out for a KNOWN line: not
/// for an unstated role (3 speaks), not for a callee with no body (2
/// speaks), not where the subtree is deeper than the `no` statement's own
/// braces (a survivor may stand on what could not be asked below it).
#[test]
fn an_empty_answer_without_a_known_line_says_nothing_of_every_parent() {
    says_none_with(r#""vfs_read" { no calls "rw_verify_area" }"#, "keeps none");
    says_none_with(r#"func("bd_user") { no func { "bd_type" } }"#, "keeps none");
    let res = says_none_with(
        r#""m1" { no func { some func { "kfree" } } }"#,
        "keeps none",
    );
    assert_eq!(symbols(&res), Vec::<i64>::new());
}

/// Undecided by a budget: left out, never kept, the answer incomplete, and
/// no sentence of every parent.
#[test]
fn an_answer_that_left_out_undecided_parents_says_it_is_incomplete() {
    let query = r#"file("/mm/chain.c") { no has func { "mutex_lock" } }"#;
    let (res, _) = run_query_with_walk_budgets(FIXTURE, query, (1, 1));
    assert_eq!(symbols(&res), Vec::<i64>::new());
    assert!(says_incomplete(&res), "{:?}", said(&res));
    assert!(
        said(&res).iter().all(|m| !m.contains("keeps none")),
        "{:?}",
        said(&res)
    );
}

/// The same under a listed statement: its `no` is read after the listing,
/// and an undecided row cuts it there too.
#[test]
fn a_listed_statement_that_left_out_undecided_rows_says_it_is_incomplete() {
    let query = r#"dir("/mm") { has func { no has func { "mutex_lock" } } }"#;
    let (res, ctx) = run_query_with_walk_budgets(FIXTURE, query, (1, 1));
    let undecided: u64 = ctx.compiled.undecided.values().map(|u| u.by_budget).sum();
    if undecided > 0 {
        assert!(says_incomplete(&res), "{:?}", said(&res));
    }
}

/// The notes of the statements above a `no` statement are said where they
/// are true: vfs_read is emptied by `no`, and sentence 6 says why.
#[test]
fn what_no_emptied_below_a_statement_is_said_of_the_no_line() {
    let res = run(r#""ksys_read" { "vfs_read" { no "rw_verify_area" } }"#);
    assert_eq!(symbols(&res), Vec::<i64>::new());
    assert!(
        said(&res).contains(
            &r#"every `"vfs_read"` relates to `"rw_verify_area"`, so `no "rw_verify_area"` keeps none"#
                .to_string()
        ),
        "{:?}",
        said(&res)
    );
    assert!(
        said(&res)
            .iter()
            .all(|m| !m.contains("none of them relate")),
        "{:?}",
        said(&res)
    );
}

// ---------------------------------------------------------------- 7

/// A parent that is only declared: BN's sentence C, quoting the braces.
#[test]
fn a_parent_only_declared_says_so_quoting_the_braces() {
    says_exactly(
        r#"func("bd_ext") { no "kfree" }"#,
        &[
            r#"`func("bd_ext")` is only declared in this index: it has no body to ask about `{ no "kfree" }`."#,
        ],
    );
}

/// A partly asked statement under `no`: BN's sentence A, also on its empty
/// answer (relating to nothing is what keeps a parent under `no`, so the
/// 12-11 sentence has nothing to say there).  The two prototypes of fs.h
/// have their definitions elsewhere.
#[test]
fn a_partly_asked_statement_under_no_names_the_form_with_symbol() {
    let res = says_exactly(
        r#"file("/include/fs.h") { has func { no "kfree" } }"#,
        &[
            r#"2 symbols in `has func` are only declared here, so `{ no "kfree" }` was not asked of them: write `has func symbol` to ask their definitions."#,
        ],
    );
    assert_eq!(symbols(&res), vec![10002]);
}

/// The offer runs and asks their definitions: vfs_read's is kept (it does
/// not refer to kfree), vfs_write's is not.
#[test]
fn the_offer_of_symbol_asks_their_definitions() {
    let res = run(r#"file("/include/fs.h") { has func symbol { no "kfree" } }"#);
    assert_eq!(symbols(&res), vec![1, 10002]);
}

/// A call through a macro under `no`: kept, and NO notice (choice 1: "just
/// not called directly").
#[test]
fn a_call_through_a_macro_under_no_is_kept_and_says_nothing() {
    let res = says_exactly(r#""mac_user" { no calls "mac_t" }"#, &[]);
    assert_eq!(symbols(&res), vec![2303]);
}

/// A container kept although it holds a file the index did not read
/// (choice 13): /body holds unbuilt.c, which no compilation opened.
#[test]
fn a_container_kept_although_it_holds_an_unread_file_is_counted() {
    let query = r#"dir("/body") { no "kfree" }"#;
    let res = says_exactly(
        query,
        &[
            r#"1 symbol in `dir("/body")` is kept although it holds files the index did not read: `no "kfree"` did not test those files."#,
        ],
    );
    assert_eq!(symbols(&res), vec![4100]);
}

/// Said only when such kept containers exist: none kept, or every file of
/// the kept ones read.
#[test]
fn containers_whose_files_were_read_say_nothing_of_unread_files() {
    let res = says_none_with(r#"dir("/body") { no "bd_type" }"#, "did not read");
    assert_eq!(symbols(&res), Vec::<i64>::new());
    let res = says_none_with(r#"dir("/law/core") { no "kfree" }"#, "did not read");
    assert_eq!(symbols(&res), vec![3102]);
}

/// The parser takes the mode in front of `no`, as the decision writes it,
/// and in front of `some`.
#[test]
fn a_mode_word_may_stand_before_no_and_some() {
    let a = run(r#""__x64_sys_rd" { unnest no calls func }"#);
    let b = run(r#""__x64_sys_rd" { no unnest calls func }"#);
    assert_eq!(symbols(&a), symbols(&b));
    let res = run(r#""__x64_sys_rd" { unnest some calls func }"#);
    assert_eq!(symbols(&res), vec![2301, 2302]);
}

// ------------------------------------------------- a cut source under `no`

/// What the query says and keeps at the read cap `cap`, unrecorded.
fn run_at(query: &str, cap: Option<usize>) -> ExecutionResult {
    run_query_with_context(FIXTURE, query, cap).0
}

/// A CUT LABEL UNDER `no` (`DECISIONS.md` §4j, "unknown inside `no` is never
/// a yes"): at a read cap of 8, `#k` holds 8 of kfree's 24 referrers, so a
/// function that relates to none of the rows it holds may relate to one it
/// does not hold.  Unit NO5 left such parents undecided; unit ST2 asks each
/// row the parent's line reaches of `#k`'s statement, inside the parent's
/// read, so the answer is the uncapped one: m2 calls m3, which refers to
/// kfree, and is left out; m1 and mutex_only_1 are kept.  Nothing of the
/// parent's statement says it is incomplete (the label's own "at least"
/// stays in the answer).
#[test]
fn a_cut_label_under_no_is_decided_by_its_statement() {
    let query = r#"quiet @k func { "kfree" }; func("m2" or "m1" or "mutex_only_1") { no #k }"#;
    let res = run_at(query, Some(8));
    assert_eq!(symbols(&res), vec![314, 501]);
    assert!(
        !res.warnings
            .iter()
            .any(|w| w.kind == DiagnosticKind::Truncation && w.span.as_str().starts_with("func(")),
        "{:?}",
        said(&res)
    );
    let res = run_at(query, None);
    assert_eq!(symbols(&res), vec![314, 501]);
    assert!(!says_incomplete(&res), "{:?}", said(&res));
}

/// A parent that relates to a row the cut label holds is left out on what
/// is known: every row of `#k` at a read cap of 8 is a probe of probes.c.
#[test]
fn a_parent_that_relates_to_a_row_a_cut_label_holds_is_left_out() {
    let query = r#"quiet @k func { "NULL" }; file("/drivers/probes.c") { no has #k }"#;
    let (res, ctx) = run_query_with_context(FIXTURE, query, Some(8));
    assert_eq!(symbols(&res), Vec::<i64>::new());
    let counts: Vec<_> = ctx.compiled.tested.values().copied().collect();
    assert_eq!(counts.len(), 1, "{counts:?}");
    assert_eq!(
        (counts[0].asked, counts[0].kept, counts[0].by_budget),
        (1, 0, 0)
    );
}

/// A WHOLE label under `no` is untouched: `#k` holds m3 alone.
#[test]
fn a_whole_label_under_no_is_untouched() {
    let query =
        r#"quiet @k func(g"m*") { "kfree" }; func("m2" or "m1" or "mutex_only_1") { no #k }"#;
    for cap in [Some(8), None] {
        let res = run_at(query, cap);
        assert_eq!(symbols(&res), vec![314, 501], "cap {cap:?}");
        assert!(!says_incomplete(&res), "{:?}", said(&res));
    }
}

/// Under two `no` the cut label is a bound in the other direction: m2
/// keeps what `no #k` cannot rule out (under one `no` a statement holds
/// what is possible), so m1, which calls m2, is left out on what is not
/// known: undecided, never "every `"m1"` relates to …".  Uncapped, m2 calls
/// m3, which is in `#k`, so m2 is no survivor and m1 is kept.
#[test]
fn a_cut_label_under_two_no_leaves_out_what_it_could_not_decide() {
    let query = r#"quiet @k func { "kfree" }; "m1" { no "m2" { no #k } }"#;
    let res = run_at(query, Some(8));
    assert_eq!(symbols(&res), Vec::<i64>::new());
    assert!(says_incomplete(&res), "{:?}", said(&res));
    assert!(
        said(&res).iter().all(|m| !m.contains("keeps none")),
        "{:?}",
        said(&res)
    );
    let res = run_at(query, None);
    assert_eq!(symbols(&res), vec![501]);
}
