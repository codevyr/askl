//! AN EMPTY ANSWER NAMES THE MARK (unit M4; `DECISIONS.md` §4h, "the
//! notice names the mark only when the answer is empty").
//!
//! When a compiled core comes out empty and says "`own` matched symbols, but
//! none of them [also] relate to `neighbour`", and the same core with
//! `symbol` written on ONE of its unmarked statements finds a match, the
//! note gains one sentence naming that statement: "Another instance of the
//! same symbol does: write `<statement> symbol`."  It is said only when the
//! engine has read that the marked core matches; an answer that is not
//! empty issues nothing more.  On the fixture's `/law` section and
//! `/include/fs.h`.

use crate::statement::ExecutionResult;
use crate::test_util::{run_query_with_records, TEST_INPUT_ADVERSARIAL_CASES};
use index::db_diesel::sql_trace::{SqlRecord, Step};

const FIXTURE: &str = TEST_INPUT_ADVERSARIAL_CASES;

/// The "none of them relate" notes of an answer.
fn notes(res: &ExecutionResult) -> Vec<String> {
    res.warnings
        .iter()
        .map(|w| w.message.clone())
        .filter(|m| m.contains("matched symbols, but none of them"))
        .collect()
}

/// The query's answer and the statements it issued, less those the notices
/// of what a statement's lines did not ask issued for it (unit BN, issued
/// for one statement in `Step::Notices`): what these tests count is the
/// mark's cost.
fn run(query: &str) -> (ExecutionResult, Vec<SqlRecord>) {
    let (res, _ctx, records) = run_query_with_records(FIXTURE, query);
    let records = records
        .into_iter()
        .filter(|r| {
            !r.issuer
                .is_some_and(|i| i.step == Step::Notices && i.statement.is_some())
        })
        .collect();
    (res, records)
}

/// The checks of a mark the query's cores made, in order: the statement's
/// text, and whether the core matched with `symbol` written on it; and the
/// statements the query issued for them (`Step::Marked`).
fn checks(query: &str) -> (Vec<(String, bool)>, usize) {
    let (_res, ctx, records) = run_query_with_records(FIXTURE, query);
    let texts = statements_of(query);
    let checks = ctx
        .compiled
        .cores
        .iter()
        .flat_map(|core| core.marks.iter())
        .map(|&(v, found)| (texts[v - 1].clone(), found))
        .collect();
    let issued = records
        .iter()
        .filter(|r| matches!(r.issuer.map(|i| i.step), Some(Step::Marked(_))))
        .count();
    (checks, issued)
}

/// The statements' texts as the answer names them, in pre-order (the plan's
/// values, from 1).
fn statements_of(query: &str) -> Vec<String> {
    let ast = crate::parser::parse(query).unwrap();
    let mut out = Vec::new();
    let _ = crate::scope::visit::<_, ()>(ast.scope(), &mut |s| {
        out.push(s.command().place().as_str().trim().to_string());
        Ok(true)
    });
    out
}

/// The sentence the note gains, naming `statement`.
fn names(statement: &str) -> String {
    format!(". Another instance of the same symbol does: write `{statement} symbol`.")
}

/// 1. The header declares vfs_read; its definition calls rw_verify_area.
/// Empty unmarked; the note names the function's statement.
#[test]
fn an_empty_header_query_names_the_mark_on_the_function() {
    let (res, _) = run(r#"file("/include/fs.h") { has func("vfs_read") { "rw_verify_area" } }"#);
    assert!(res.nodes.0.is_empty());
    assert_eq!(
        notes(&res),
        vec![format!(
            "`file(\"/include/fs.h\")` matched symbols, but none of them also relate to `has func(\"vfs_read\")`{}",
            names(r#"has func("vfs_read")"#)
        )]
    );
    // One check, of the neighbour, which matched.
    let (checks, issued) =
        checks(r#"file("/include/fs.h") { has func("vfs_read") { "rw_verify_area" } }"#);
    assert_eq!(checks, vec![(r#"has func("vfs_read")"#.to_string(), true)]);
    assert_eq!(issued, 1);
}

/// 7. The marked form of 1 finds the definition: not empty, no note.
#[test]
fn the_marked_header_query_is_not_empty_and_says_nothing() {
    let (res, _) =
        run(r#"file("/include/fs.h") { has func("vfs_read") symbol { "rw_verify_area" } }"#);
    assert!(!res.nodes.0.is_empty());
    assert!(
        res.warnings.is_empty(),
        "{:?}",
        res.warnings.iter().map(|w| &w.message).collect::<Vec<_>>()
    );
}

/// 2. lw_two has two definitions: one refers to lw_a, the other to lw_b; no
/// one definition does both.  The note names the function's statement.
#[test]
fn two_definitions_with_two_conditions_name_the_function() {
    let (res, _) = run(r#"func("lw_two") { "lw_a" ; "lw_b" }"#);
    assert!(res.nodes.0.is_empty());
    let notes = notes(&res);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].ends_with(&names(r#"func("lw_two")"#)), "{notes:?}");
    assert!(
        notes[0].starts_with("`\"lw_"),
        "today's note first: {notes:?}"
    );

    // The same in the kernel's spelling, on the fixture's twin.
    let (res, _) = run(r#"func("hyperv_cleanup") { "hv_set_msr" ; "__weak" }"#);
    let notes = self::notes(&res);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].ends_with(&names(r#"func("hyperv_cleanup")"#)),
        "{notes:?}"
    );
    // The neighbour, checked first, matched: one check.
    let (checks, issued) = checks(r#"func("lw_two") { "lw_a" ; "lw_b" }"#);
    assert_eq!(checks, vec![(r#"func("lw_two")"#.to_string(), true)]);
    assert_eq!(issued, 1);
}

/// 3. A label use stands for the instances its label's statement found:
/// the override of hyperv_cleanup refers to hv_set_msr, the `__weak`
/// default to `__weak`.  The note names `#a symbol`.
#[test]
fn a_label_use_names_its_mark() {
    let (res, _) = run(r#"@a func("hyperv_cleanup") { "hv_set_msr" } ; #a { "__weak" }"#);
    assert_eq!(
        notes(&res),
        vec![format!(
            "`\"__weak\"` matched symbols, but none of them relate to `#a`{}",
            names("#a")
        )]
    );
    let (res, _) = run(r#"@a func("lw_two") { "lw_a" } ; #a { "lw_b" }"#);
    assert_eq!(
        notes(&res),
        vec![format!(
            "`\"lw_b\"` matched symbols, but none of them relate to `#a`{}",
            names("#a")
        )]
    );
    let (checks, _) = checks(r#"@a func("lw_two") { "lw_a" } ; #a { "lw_b" }"#);
    assert_eq!(checks, vec![("#a".to_string(), true)]);
    // Marked, the use is kept and says nothing.
    let (res, _) = run(r#"@a func("hyperv_cleanup") { "hv_set_msr" } ; #a symbol { "__weak" }"#);
    assert!(!res.nodes.0.is_empty());
    assert!(notes(&res).is_empty(), "{:?}", notes(&res));
}

/// The statements a query issued beyond what it issued before this unit.
fn extra(records: &[SqlRecord], before: usize) -> usize {
    records.len().saturating_sub(before)
}

/// 4. No single mark helps: lw_a refers to nothing, so no instance of it
/// relates to lw_check, marked or not.  Today's note, unchanged; the
/// checks are bounded (one per candidate: the two statements).
#[test]
fn where_no_mark_helps_the_note_is_unchanged() {
    let (res, records) = run(r#"func("lw_a") { "lw_check" }"#);
    assert!(res.nodes.0.is_empty());
    let notes = notes(&res);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(!notes[0].contains("Another instance"), "{notes:?}");
    assert_eq!(
        extra(&records, BEFORE_NO_MARK_HELPS),
        2,
        "{} statements, {BEFORE_NO_MARK_HELPS} before",
        records.len()
    );
    // Both statements checked, the bound of two candidates; neither matched.
    let (mut checks, issued) = checks(r#"func("lw_a") { "lw_check" }"#);
    checks.sort();
    assert_eq!(
        checks,
        vec![
            (r#""lw_check""#.to_string(), false),
            (r#"func("lw_a")"#.to_string(), false),
        ]
    );
    assert_eq!(issued, 2);

    // A name that matches nothing: "matched no symbols", no check at all.
    let (res, records) = run(r#"func("lw_read") { "no_such_function_xyz" }"#);
    let said = self::notes(&res);
    assert!(said.is_empty(), "{said:?}");
    assert_eq!(records.len(), BEFORE_NO_SUCH_NAME);
}

/// 5. A container as the neighbour: `symbol` changes nothing on it, so no
/// mark is offered on it and it is not checked.  lwmod lies over
/// lw_read.c and lw_two_b.c; lw_a is defined in lw_two_a.c.
#[test]
fn a_container_is_not_offered_the_mark() {
    let (res, records) = run(r#"mod("lwmod") { has func("lw_a") }"#);
    assert!(res.nodes.0.is_empty());
    let notes = notes(&res);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(!notes[0].contains("Another instance"), "{notes:?}");
    // One check: the function's statement, never the module's.
    assert_eq!(
        extra(&records, BEFORE_CONTAINER),
        1,
        "{} statements, {BEFORE_CONTAINER} before",
        records.len()
    );
    let (checks, issued) = checks(r#"mod("lwmod") { has func("lw_a") }"#);
    assert_eq!(checks, vec![(r#"has func("lw_a")"#.to_string(), false)]);
    assert_eq!(issued, 1);
}

/// 6. An answer that is not empty issues exactly the statements it issued
/// before this unit.
#[test]
fn a_non_empty_answer_issues_nothing_more() {
    for (query, before) in [
        (
            r#"file("/include/fs.h") { has func("vfs_read") symbol { "rw_verify_area" } }"#,
            BEFORE_MARKED_HEADER,
        ),
        (r#"func("lw_read") { "lw_check" }"#, BEFORE_LW_READ),
    ] {
        let (res, records) = run(query);
        assert!(!res.nodes.0.is_empty(), "{query}");
        assert_eq!(records.len(), before, "{query}");
        assert_eq!(checks(query), (vec![], 0), "{query}");
    }
}

// The statements each query issued at the commit before this unit
// (751ca38d), counted by these tests' own helper; an answer that is not
// empty issues one more since unit BC, the read of its symbols' comments.
const BEFORE_NO_MARK_HELPS: usize = 10;
const BEFORE_NO_SUCH_NAME: usize = 20;
const BEFORE_CONTAINER: usize = 8;
const BEFORE_MARKED_HEADER: usize = 17 + 1;
const BEFORE_LW_READ: usize = 13 + 1;

/// THE MARK SENTENCE QUOTES A QUERY THAT RUNS (unit K2): the statement it
/// names, with `symbol` after it, put in that statement's place, parses and
/// finds what the note says another instance finds.  `project("…")` is one
/// of the statement's words, before it or after it, and is quoted with it.
#[test]
fn the_rewrite_the_mark_sentence_quotes_parses_and_finds_the_match() {
    for query in [
        r#"project("linux") func("lw_two") { "lw_a" ; "lw_b" }"#,
        r#"func("lw_two") project("linux") { "lw_a" ; "lw_b" }"#,
        r#"file("/include/fs.h") { has func("vfs_read") project("linux") { "rw_verify_area" } }"#,
        r#"file("/include/fs.h") { project("linux") has func("vfs_read") { "rw_verify_area" } }"#,
        r#"context project("linux"); func("lw_two") { "lw_a" ; "lw_b" }"#,
        r#"@a project("linux") func("lw_two") { "lw_a" } ; #a { "lw_b" }"#,
        "func(\"lw_two\") or\n func(\"zzz_none\") { \"lw_a\" ; \"lw_b\" }",
    ] {
        let (res, _) = run(query);
        let notes = notes(&res);
        assert_eq!(notes.len(), 1, "`{query}`: {notes:?}");
        let quoted = notes[0]
            .rsplit_once(". Another instance of the same symbol does: write `")
            .and_then(|(_, rest)| rest.strip_suffix("`."))
            .unwrap_or_else(|| panic!("`{query}`: {notes:?}"));
        let statement = quoted
            .strip_suffix(" symbol")
            .unwrap_or_else(|| panic!("`{query}`: {quoted}"));
        assert!(
            statements_of(query).iter().any(|s| s == statement),
            "`{query}`: `{statement}` is not one of its statements"
        );
        let rewritten = query.replacen(statement, quoted, 1);
        assert!(
            crate::parser::parse(&rewritten).is_ok(),
            "`{rewritten}` does not parse"
        );
        let (marked, _) = run(&rewritten);
        assert!(!marked.nodes.0.is_empty(), "`{rewritten}` finds nothing");
    }
}

/// THE OFFER OF A STATEMENT THAT WROTE NO WORDS IS QUERY TEXT THAT RUNS
/// (unit BS): `symbol` before its braces, as the partly-asked sentence
/// writes it, not after them (`{ "x" } symbol`, which the parser refuses).
/// bs.h holds the prototype of bs_proto (40151), which names bs_ptype; the
/// definition of bs_proto has a body, so the middle statement with `symbol`
/// finds it.
#[test]
fn the_offer_of_a_statement_without_words_writes_symbol_before_its_braces() {
    let query = r#"file("/body/inc/bs.h") { { "bs_ptype" } }"#;
    let (res, _) = run(query);
    assert!(res.nodes.0.is_empty());
    let notes = notes(&res);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].ends_with(
            r#". Another instance of the same symbol does: write `symbol { "bs_ptype" }`."#
        ),
        "{notes:?}"
    );
    let offered = r#"file("/body/inc/bs.h") { symbol { "bs_ptype" } }"#;
    crate::parser::parse(offered).expect("the offer parses");
    let (res, _) = run(offered);
    assert!(!res.nodes.0.is_empty(), "{:?}", res.warnings);
}
