//! WHAT WAS NOT ASKED IS SAID (unit BN; `DECISIONS.md` §4j, the texts of
//! the notices of 2026-12-23): a statement whose lines met symbols they did
//! not ask, because none of the instances met has a body, says so.
//!
//! On the adversarial fixture's /body rows (`body_rule_test.rs` names them):
//! bd.h holds the prototypes of bd_fn (defined in bd.c, where it names
//! bd_type and calls bd_callee) and of bd_ext (defined nowhere), both
//! naming bd_type, and the inline bd_inline, which calls bd_callee.  And
//! `EXPORT_SYMBOL(vfs_fsync)` (71), a declaration that names vfs_fsync,
//! whose definition (70) names fsync_data only.  On the role-words
//! fixture's `silent` project, an index that states nothing: `old_type`, a
//! struct's definition without a content range, holding `old_type.old_f`,
//! and `old_proto`, a declaration naming `old_type`.

use crate::diagnostic::DiagnosticKind;
use crate::statement::ExecutionResult;
use crate::test_util::{
    run_query, run_query_looking_at_references, run_query_looking_for_bodies,
    TEST_INPUT_ADVERSARIAL_CASES, TEST_INPUT_ROLE_WORDS,
};

fn messages(res: &ExecutionResult) -> Vec<String> {
    res.warnings.iter().map(|w| w.message.clone()).collect()
}

/// The answer's statements' instances, every one.
fn instances(res: &ExecutionResult) -> Vec<i64> {
    let mut ids: Vec<i64> = res.nodes.0.iter().map(|n| n.symbol_instance.id).collect();
    ids.sort_unstable();
    ids
}

/// The warnings that say a statement is only declared, in either sentence.
fn only_declared(res: &ExecutionResult) -> Vec<String> {
    messages(res)
        .into_iter()
        .filter(|m| m.contains("only declared"))
        .collect()
}

/// A, A PARTLY ASKED ANSWER: the header's `has func` asked bd_inline (its
/// definition is in the header) and met the prototypes of bd_fn and bd_ext.
/// bd_fn has a body elsewhere: counted.  bd_ext has none anywhere: not
/// counted.  The sentence stands at the words of `has func`.
#[test]
fn a_partly_asked_answer_counts_the_symbols_symbol_would_ask() {
    let query = r#"file("/body/inc/bd.h") { has func { "bd_type" or "bd_callee" } }"#;
    let res = run_query(TEST_INPUT_ADVERSARIAL_CASES, query);
    assert_eq!(
        instances(&res),
        vec![10081, 40030, 40050],
        "{:?}",
        messages(&res)
    );
    let said: Vec<_> = res
        .warnings
        .iter()
        .filter(|w| w.message.contains("only declared"))
        .collect();
    assert_eq!(said.len(), 1, "{:?}", messages(&res));
    assert_eq!(
        said[0].message,
        r#"1 symbol in `has func` is only declared here, so `{ "bd_type" or "bd_callee" }` was not asked of it: write `has func symbol` to ask its definition."#
    );
    assert_eq!(said[0].span.as_str(), "has func");
    assert_eq!(said[0].kind, DiagnosticKind::PassedOver);
}

/// A is silent where every symbol met had an instance that was asked
/// (bd_fn: its prototype and its definition both name bd_type, and the
/// definition was asked) and where what was not asked has no body anywhere
/// (bd_ext): `symbol` would help neither.
#[test]
fn a_partly_asked_answer_is_silent_where_symbol_would_not_help() {
    let res = run_query(TEST_INPUT_ADVERSARIAL_CASES, r#"func { "bd_type" }"#);
    assert!(instances(&res).contains(&40010), "{:?}", messages(&res));
    assert_eq!(only_declared(&res), Vec::<String>::new());
}

/// An optional statement found through its child: `func` above a name.
/// What it met without a body is read from the child's rows:
/// `EXPORT_SYMBOL(vfs_fsync)` names vfs_fsync, and vfs_fsync's definition
/// names neither child, so vfs_fsync was not asked; it has a body elsewhere.
#[test]
fn an_optional_statement_found_through_its_child_says_what_it_did_not_ask() {
    let query = r#"func { "vfs_fsync" or "kfree" }"#;
    let res = run_query(TEST_INPUT_ADVERSARIAL_CASES, query);
    assert_eq!(
        only_declared(&res),
        vec![
            r#"1 symbol in `func` is only declared here, so `{ "vfs_fsync" or "kfree" }` was not asked of it: write `func symbol` to ask its definition."#
        ]
    );
}

/// On an empty answer where the form with `symbol` finds results, the
/// sentence of 12-11 stands as it is, and nothing is added.
#[test]
fn the_sentence_of_twelve_eleven_stands_on_an_empty_answer() {
    let res = run_query(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#"file("/body/inc/bd.h") { has func { "bd_type" } }"#,
    );
    assert_eq!(instances(&res), Vec::<i64>::new());
    assert_eq!(
        messages(&res),
        vec![
            r#"`"bd_type"` matched symbols, but none of them relate to `has func`. Another instance of the same symbol does: write `has func symbol`."#
        ]
    );
}

/// C, A STATEMENT ONLY DECLARED EVERYWHERE: bd_ext has no body anywhere, so
/// its braces had nothing to ask; the sentence replaces "matched symbols,
/// but none of them relate", at the statement's words.
#[test]
fn a_statement_only_declared_everywhere_says_so_in_place_of_the_note() {
    let res = run_query(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#"func("bd_ext") { "bd_type" }"#,
    );
    assert_eq!(instances(&res), Vec::<i64>::new());
    assert_eq!(
        messages(&res),
        vec![
            r#"`func("bd_ext")` is only declared in this index: it has no body to ask about `{ "bd_type" }`."#
        ]
    );
    let said = &res.warnings[0];
    assert_eq!(said.span.as_str(), r#"func("bd_ext")"#);
}

/// Where the statement has a body and it does not relate, today's sentence
/// is right and stays.
#[test]
fn a_statement_with_a_body_that_does_not_relate_keeps_the_note() {
    let res = run_query(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#"func("bd_callee") { "bd_type" }"#,
    );
    assert_eq!(
        messages(&res),
        vec![r#"`"bd_type"` matched symbols, but none of them relate to `func("bd_callee")`"#]
    );
}

/// B, AN INDEX THAT NEVER SAID: `silent` states no bodies, and the struct's
/// definition has no content range, so it was not asked.  The query is
/// answered; the sentence is said once, at the statement's words.
#[test]
fn an_index_that_never_said_says_so_once() {
    let res = run_query(
        TEST_INPUT_ROLE_WORDS,
        r#"type("old_type") { has field("old_f") }"#,
    );
    assert_eq!(instances(&res), Vec::<i64>::new());
    let said: Vec<_> = res
        .warnings
        .iter()
        .filter(|w| w.message.contains("states no bodies"))
        .collect();
    assert_eq!(said.len(), 1, "{:?}", messages(&res));
    assert_eq!(
        said[0].message,
        r#"the `silent` index states no bodies, so `type("old_type")` could not be asked about `{ has field("old_f") }`: index the project again with a current indexer."#
    );
    assert_eq!(said[0].span.as_str(), r#"type("old_type")"#);
}

/// Of an index that never said, nothing is "only declared": `old_proto` is
/// a declaration with no body anywhere, which in an index that states its
/// bodies would be sentence C; here it is B.  One sentence per statement.
#[test]
fn an_index_that_never_said_is_never_only_declared() {
    let res = run_query(
        TEST_INPUT_ROLE_WORDS,
        r#"func("old_proto") { "old_type" { has field("old_f") } }"#,
    );
    assert_eq!(only_declared(&res), Vec::<String>::new());
    let mut never: Vec<String> = messages(&res)
        .into_iter()
        .filter(|m| m.contains("states no bodies"))
        .collect();
    never.sort();
    assert_eq!(
        never,
        vec![
            r#"the `silent` index states no bodies, so `"old_type"` could not be asked about `{ has field("old_f") }`: index the project again with a current indexer."#,
            r#"the `silent` index states no bodies, so `func("old_proto")` could not be asked about `{ "old_type" { has field("old_f") } }`: index the project again with a current indexer."#,
        ]
    );
}

/// Out of budget, never a wrong sentence: with no instance read for a body
/// elsewhere, no symbol is known to have one, so A says nothing, and C
/// gives way to today's note.
#[test]
fn out_of_budget_says_nothing_it_does_not_know() {
    let res = run_query_looking_for_bodies(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#"file("/body/inc/bd.h") { has func { "bd_type" or "bd_callee" } }"#,
        0,
    );
    assert_eq!(instances(&res), vec![10081, 40030, 40050]);
    assert_eq!(only_declared(&res), Vec::<String>::new());
    let res = run_query_looking_for_bodies(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#"func("bd_ext") { "bd_type" }"#,
        0,
    );
    assert_eq!(
        messages(&res),
        vec![r#"`"bd_type"` matched symbols, but none of them relate to `func("bd_ext")`"#]
    );
}

/// THE ROW BOUND: the read of what a line did not ask looks at a bounded
/// number of references (here one, of the twenty-five to `vfs_fsync` and
/// `kfree`), and what it found past it is a lower bound: a sentence, if
/// any, says "at least", never an exact count.  The reads it issues for the
/// statement are bounded too: the request's budget of reads, each of at
/// most two statements, and what the projects state.
#[test]
fn a_read_past_its_row_bound_says_at_least_and_reads_no_more() {
    use crate::statement::notices::NOT_ASKED_READS;
    use index::db_diesel::sql_trace::Step;
    let (res, records) = run_query_looking_at_references(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#"func { "vfs_fsync" or "kfree" }"#,
        1,
    );
    let said = only_declared(&res);
    assert!(
        said.iter()
            .all(|m| m.starts_with("at least 1 symbol in `func` are only declared here")),
        "{said:?}"
    );
    let notices: Vec<_> = records
        .iter()
        .filter(|r| {
            r.issuer
                .is_some_and(|i| i.step == Step::Notices && i.statement.is_some())
        })
        .collect();
    let looked: Vec<_> = notices
        .iter()
        .filter(|r| r.sql.contains("unasked_refs AS MATERIALIZED ("))
        .collect();
    assert_eq!(looked.len(), 1, "one look at the references");
    assert!(looked[0].sql.contains(" LIMIT 2)"), "{}", looked[0].sql);
    assert!(
        notices.len() <= 2 * NOT_ASKED_READS + 1,
        "{} statements",
        notices.len()
    );
}

// UNDER `symbol` THE SYMBOL IS ASKED AS A WHOLE (unit BS; `DECISIONS.md`
// §4j, 2026-12-23), on the fixture's /body/inc/bs.h and /body/bs.c rows
// (`reference_answer/body_rule.rs` names them): bs_lock is defined by
// `BS_DEFINE_MUTEX(bs_lock)` (40130, no line to bs_mutex) and declared
// `extern struct bs_mutex bs_lock;` (40131); bs_plain (40160) is defined
// naming bs_mutex (40110).

/// A, and the query it offers: `data { "bs_mutex" }` asks bs_plain and
/// meets bs_lock only through its `extern`, which is not asked; bs_lock has
/// a body elsewhere, so the sentence counts it and offers `data symbol`.
/// That query, run, finds the symbol counted: under `symbol` the `extern`'s
/// line counts, since the symbol has a body.
#[test]
fn the_query_a_partly_asked_answer_offers_finds_what_it_counted() {
    let res = run_query(TEST_INPUT_ADVERSARIAL_CASES, r#"data { "bs_mutex" }"#);
    assert_eq!(instances(&res), vec![40110, 40160], "{:?}", messages(&res));
    assert_eq!(
        only_declared(&res),
        vec![
            r#"1 symbol in `data` is only declared here, so `{ "bs_mutex" }` was not asked of it: write `data symbol` to ask its definition."#
        ]
    );
    let res = run_query(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#"data symbol { "bs_mutex" }"#,
    );
    assert_eq!(
        instances(&res),
        vec![40110, 40131, 40160],
        "{:?}",
        messages(&res)
    );
    assert_eq!(only_declared(&res), Vec::<String>::new());
}

/// C OF A MARKED STATEMENT: bd_ext is only declared everywhere, so under
/// `symbol` too its braces have nothing to ask, and the sentence names the
/// statement with its mark, as every message names a statement: by its
/// words.
#[test]
fn a_marked_statement_only_declared_everywhere_says_so() {
    let res = run_query(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#"func("bd_ext") symbol { "bd_type" }"#,
    );
    assert_eq!(instances(&res), Vec::<i64>::new());
    assert_eq!(
        messages(&res),
        vec![
            r#"`func("bd_ext") symbol` is only declared in this index: it has no body to ask about `{ "bd_type" }`."#
        ]
    );
    assert_eq!(res.warnings[0].span.as_str(), r#"func("bd_ext") symbol"#);
}

/// THE 12-11 SENTENCE ON THE `cgroup_mutex` SHAPE: unmarked, bs_lock's
/// braces are asked of its definition only, which names the macro, not
/// bs_mutex: empty.  The marked query finds the `extern`'s line, so the
/// note offers it; run, it keeps bs_lock through that line.
#[test]
fn a_variable_made_by_a_macro_is_offered_the_mark() {
    let res = run_query(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#"data("bs_lock") { "bs_mutex" }"#,
    );
    assert_eq!(instances(&res), Vec::<i64>::new());
    assert_eq!(
        messages(&res),
        vec![
            r#"`data("bs_lock")` matched symbols, but none of them also relate to `"bs_mutex"`. Another instance of the same symbol does: write `data("bs_lock") symbol`."#
        ]
    );
    let res = run_query(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#"data("bs_lock") symbol { "bs_mutex" }"#,
    );
    assert_eq!(instances(&res), vec![40110, 40131], "{:?}", messages(&res));
}
