//! The explanation's format, held by snapshots: one fixture query per
//! feature, rendered in [`Style::Snapshot`] and compared with
//! `askld/explain/<test>.explain`.
//!
//! `ASKL_EXPLAIN=record` writes the files of the tests that run instead of
//! comparing (refused when `CI` is set).  These queries run outside the
//! golden funnels (`crate::test_util::execute_in_funnel`): they have no
//! golden file, and what they check is the explanation itself.

use crate::cfg::ControlFlowGraph;
use crate::execution_context::ExecutionContext;
use crate::explain::{Explanation, Style};
use crate::parser::parse;
use crate::test_util::{get_shared_index, TEST_INPUT_A, TEST_INPUT_ESCALATION, TEST_INPUT_MODULES};
use index::db_diesel::sql_trace::collect_here;
use std::path::PathBuf;

/// Run `query` on `fixture` as the server runs it (root layers, then the
/// query, all under the SQL trace), with `read_cap` as both the read and the
/// probe cap when given, and explain it.
fn explain(fixture: &str, query: &str, read_cap: Option<usize>) -> String {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&rt, async {
        let index = get_shared_index(fixture).await;
        let ((root, ctx, outcome), records) = collect_here(async {
            let roots = index.load_root_layers().await.expect("root layers");
            let cfg = ControlFlowGraph::from_symbols(index);
            let root = parse(query).expect("the query parses");
            let mut ctx = ExecutionContext::new(roots);
            if let Some(cap) = read_cap {
                ctx.probe_cap = cap;
                ctx.eph.set_read_cap(cap);
            }
            let outcome = root
                .execute(&mut ctx, &cfg)
                .await
                .map_err(|e| e.to_string());
            (root, ctx, outcome)
        })
        .await;
        Explanation {
            query,
            root: &root,
            ctx: &ctx,
            outcome: outcome.as_ref().map_err(String::as_str),
            records: &records,
        }
        .render(Style::Snapshot)
    })
}

fn snapshot_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("explain")
        .join(format!("{name}.explain"))
}

/// Compare `text` with the snapshot `name`, or record it.
fn snapshot(name: &str, text: &str) {
    let path = snapshot_path(name);
    if std::env::var("ASKL_EXPLAIN").as_deref() == Ok("record") {
        assert!(
            std::env::var_os("CI").is_none(),
            "ASKL_EXPLAIN=record is refused when CI is set"
        );
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        want == text,
        "explain: {} differs from what the query explains now:\n{text}\n\
         re-record with:\n  ASKL_EXPLAIN=record cargo test -p askld --lib explain_test::{name}\n",
        path.display()
    );
}

/// The same query explained twice says the same thing: nothing of a run
/// (ids, timings, the cache's history) is in a snapshot.
fn explained(name: &str, fixture: &str, query: &str, read_cap: Option<usize>) {
    let first = explain(fixture, query, read_cap);
    let second = explain(fixture, query, read_cap);
    assert_eq!(first, second, "two runs of `{query}` explain differently");
    snapshot(name, &first);
}

#[test]
fn a_bare_name() {
    explained("a_bare_name", TEST_INPUT_A, r#""a""#, None);
}

#[test]
fn a_relationship_carried_into_nested_braces() {
    explained(
        "a_relationship_carried_into_nested_braces",
        TEST_INPUT_A,
        r#""main" refs inherit(relationship) { "a" { } }"#,
        None,
    );
}

#[test]
fn a_preamble_sets_the_project() {
    explained(
        "a_preamble_sets_the_project",
        TEST_INPUT_MODULES,
        "preamble project(\"test_project\");\n\"a\" { }",
        None,
    );
}

#[test]
fn a_hidden_term_is_in_the_context_below() {
    explained(
        "a_hidden_term_is_in_the_context_below",
        TEST_INPUT_A,
        "\"main\" not \"b\" {\n  { }\n}",
        None,
    );
}

#[test]
fn a_label_and_its_use() {
    explained(
        "a_label_and_its_use",
        TEST_INPUT_A,
        r#"@foo "a"; #foo {}"#,
        None,
    );
}

#[test]
fn a_statement_cut_at_a_small_read_cap() {
    explained(
        "a_statement_cut_at_a_small_read_cap",
        TEST_INPUT_ESCALATION,
        r#"{ "lock" }"#,
        Some(3),
    );
}

#[test]
fn a_probe_that_walks_one_neighbour_and_tests_the_other() {
    explained(
        "a_probe_that_walks_one_neighbour_and_tests_the_other",
        TEST_INPUT_ESCALATION,
        r#"mod("modx") { select { "lock" } }"#,
        Some(5),
    );
}
