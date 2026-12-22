//! A KEPT SYMBOL KEEPS ITS COMMENTS (unit BC; `DECISIONS.md` §4j, working
//! choice 2): a comment (`documentation`) is never asked by itself, and it
//! is in the answer with its symbol whenever one of the symbol's instances
//! is.  It is added where the answer is assembled, not to a statement's
//! rows: it names no statement.
//!
//! On `test_input_one_name_two_programs.sql`: `usage` (definition 50, and
//! its comment 52 above it, in /x.c; its declaration 51 in /x.h) and
//! `version_string` (definition 60 in /x.c, its comment 61 in /x.h) both
//! call `helper`.

use crate::statement::ExecutionResult;
use crate::test_util::{
    run_query_with_context, run_query_with_records, TEST_INPUT_ONE_NAME_TWO_PROGRAMS,
};
use index::db_diesel::sql_trace::Step;
use std::collections::BTreeMap;

const FIXTURE: &str = TEST_INPUT_ONE_NAME_TWO_PROGRAMS;
const USAGE: i64 = 4;
const VERSION_STRING: i64 = 5;
const DOCUMENTATION: i32 = index::symbols::InstanceType::Documentation as i32;

fn run(query: &str, read_cap: Option<usize>) -> ExecutionResult {
    run_query_with_context(FIXTURE, query, read_cap).0
}

/// The instances the answer holds of `symbol`, each with how many times it
/// is listed.
fn instances_of(res: &ExecutionResult, symbol: i64) -> BTreeMap<i64, usize> {
    let mut out = BTreeMap::new();
    for node in res.nodes.0.iter().filter(|n| n.symbol.id == symbol) {
        *out.entry(node.symbol_instance.id).or_default() += 1;
    }
    out
}

fn once(ids: &[i64]) -> BTreeMap<i64, usize> {
    ids.iter().map(|id| (*id, 1)).collect()
}

/// Kept through a required child, `usage` is its definition (which holds
/// the call) and its comment; not its declaration, which no line kept.
#[test]
fn a_function_kept_through_a_required_child_lists_its_definition_and_its_comment() {
    let res = run(r#"func("usage") { "helper" }"#, None);
    assert_eq!(instances_of(&res, USAGE), once(&[50, 52]));
}

/// The comment is no statement's row: it names no statement, so labels,
/// set steps, caps and budgets never see it.
#[test]
fn a_kept_comment_names_no_statement() {
    let res = run(r#"func("usage") { "helper" }"#, None);
    let comment = res
        .nodes
        .0
        .iter()
        .find(|n| n.symbol_instance.id == 52)
        .expect("the comment is in the answer");
    assert!(
        comment.query_statements.is_empty(),
        "{:?}",
        comment.query_statements
    );
    assert_eq!(comment.symbol_instance.instance_type, DOCUMENTATION);
}

/// Selected alone, `usage` is every instance, each listed once: the
/// comment its statement selected is not added a second time.
#[test]
fn a_function_selected_alone_lists_every_instance_once() {
    let res = run(r#"func("usage")"#, None);
    assert_eq!(instances_of(&res, USAGE), once(&[50, 51, 52]));
}

/// A comment in another file than the definition is the symbol's comment
/// all the same: `version_string`'s, in /x.h.
#[test]
fn a_comment_in_another_file_is_its_symbols_comment() {
    let res = run(r#"func("version_string") { "helper" }"#, None);
    assert_eq!(instances_of(&res, VERSION_STRING), once(&[60, 61]));
    let comment = res
        .nodes
        .0
        .iter()
        .find(|n| n.symbol_instance.id == 61)
        .unwrap();
    assert_eq!(comment.object.filesystem_path, "/x.h");
}

/// A symbol with no comment gets none, and a child kept by the line keeps
/// its comments the same way a parent does.
#[test]
fn every_kept_symbol_of_the_answer_keeps_its_comments() {
    let res = run(r#""helper" { "usage" }"#, None);
    // `usage` is no callee of `helper`: nothing is kept, no comment added.
    assert!(res.nodes.0.is_empty(), "{:?}", res.nodes.0.len());
    let res = run(r#"{ "helper" }"#, None);
    assert_eq!(instances_of(&res, USAGE), once(&[50, 52]));
    assert_eq!(instances_of(&res, VERSION_STRING), once(&[60, 61]));
    // `main` has no comment.
    assert!(res
        .nodes
        .0
        .iter()
        .filter(|n| n.symbol.id == 1)
        .all(|n| n.symbol_instance.instance_type != DOCUMENTATION));
}

/// The comments of all the answer's symbols are one read, issued for the
/// answer, bounded; an answer with no symbol issues none.
#[test]
fn the_comments_of_the_whole_answer_are_one_bounded_read() {
    let comment_reads = |query: &str| {
        let (_res, _ctx, records) = run_query_with_records(FIXTURE, query);
        // The answer's edges are read `WITH candidates`; its comments are
        // the one plain read of instances with their symbols, by type.
        records
            .into_iter()
            .filter(|r| r.issuer.is_some_and(|i| i.step == Step::Answer))
            .filter(|r| r.sql.starts_with(r#"SELECT "index"."symbols"."id""#))
            .filter(|r| {
                r.sql
                    .contains(r#""index"."symbol_instances"."instance_type" = $"#)
            })
            .filter(|r| r.limit.is_some())
            .count()
    };
    assert_eq!(
        comment_reads(r#"func("usage") { "helper" }; func("version_string") { "helper" }"#),
        1
    );
    assert_eq!(comment_reads(r#"func("nothing_is_called_so")"#), 0);
}

/// Past the read's bound the answer says so: the comments read was cut, so
/// the answer's nodes may lack a comment (the API says every node's list is
/// truncated, and the instances endpoint pages the rest).  Within it, it
/// does not.
#[test]
fn past_the_bound_the_answer_says_its_comments_were_cut() {
    let query = r#"func("usage") { "helper" }; func("version_string") { "helper" }"#;
    // The read cap of 1 is a read of at most 2 rows: the two comments fill it.
    let res = run(query, Some(1));
    assert!(res.comments_cut);
    let res = run(query, None);
    assert!(!res.comments_cut);
    assert_eq!(instances_of(&res, USAGE), once(&[50, 52]));
    assert_eq!(instances_of(&res, VERSION_STRING), once(&[60, 61]));
}

/// What a client pages a node's instances from (`/v1/symbol/{id}/instances`)
/// agrees: unscoped, every instance of the symbol (the comment among them,
/// and the declaration, which the answer did not keep); under a parent (a
/// node the skeleton placed in a container's context), the instances the
/// parent holds AND the symbol's comments wherever they are, as the
/// skeleton counts them.
#[test]
fn a_nodes_instances_page_lists_its_symbols_comments() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let index = crate::test_util::get_shared_index(FIXTURE).await;
        let eph = index::db_diesel::EphContext::rooted(index.load_root_layers().await.unwrap());
        let ids = |rows: Vec<index::db_diesel::SymbolInstancePageRow>| -> Vec<i64> {
            let mut ids: Vec<i64> = rows.iter().map(|r| r.instance_id).collect();
            ids.sort();
            ids
        };
        let (all, _) = index
            .list_symbol_instances(USAGE, None, 100, &eph)
            .await
            .unwrap();
        assert_eq!(ids(all), vec![50, 51, 52]);
        // Under /x.c (file symbol 103): the definition and the comment the
        // file holds; not the declaration in /x.h.
        let (under, _) = index
            .list_symbol_instances_under(USAGE, 103, None, 100, &eph)
            .await
            .unwrap();
        assert_eq!(ids(under), vec![50, 52]);
        // `version_string`'s comment is in /x.h, and listed under /x.c.
        let (under, _) = index
            .list_symbol_instances_under(VERSION_STRING, 103, None, 100, &eph)
            .await
            .unwrap();
        assert_eq!(ids(under), vec![60, 61]);
    });
}
