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
use index::db_diesel::sql_trace::{collect_here, SqlRecord, Step};
use std::path::PathBuf;
use std::time::Duration;

/// Run `query` on `fixture` as the server runs it (root layers, then the
/// query, all under the SQL trace), with `read_cap` as both the read and the
/// probe cap when given, and explain it.
fn explain(fixture: &str, query: &str, read_cap: Option<usize>) -> String {
    explain_with(fixture, query, read_cap, None)
}

/// [`explain`], with the request's time and each statement's time given:
/// `timing` is the wall time and the time to give each statement, which
/// stand in for the measured ones (those differ from run to run).
fn explain_with(
    fixture: &str,
    query: &str,
    read_cap: Option<usize>,
    timing: Option<(Duration, &dyn Fn(&SqlRecord) -> u64)>,
) -> String {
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
        let mut records = records;
        if let Some((_, took)) = &timing {
            for record in &mut records {
                record.took_us = Some(took(record));
            }
        }
        Explanation {
            query,
            root: &root,
            ctx: &ctx,
            outcome: outcome.as_ref().map_err(String::as_str),
            records: &records,
            elapsed: timing.map(|(wall, _)| wall),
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
fn a_relationship_a_context_line_holds_in_nested_braces() {
    explained(
        "a_relationship_a_context_line_holds_in_nested_braces",
        TEST_INPUT_A,
        r#""main" { refs "a" { context refs } }"#,
        None,
    );
}

/// Each block's record: the settings in force by kind, with the line each
/// came from, the nearer replacing the farther, and the hidden list adding
/// up along the nesting.
#[test]
fn a_context_line_in_braces_is_in_the_record_of_its_block() {
    explained(
        "a_context_line_in_braces_is_in_the_record_of_its_block",
        TEST_INPUT_MODULES,
        "context project(\"test_project\") hide(\"c\")\n\"a\" {\n  context package(\"test\") refs hide(\"d\")\n  { context project(\"other_project\") }\n}",
        None,
    );
}

#[test]
fn a_forced_child_is_drawn_from_its_parent() {
    explained(
        "a_forced_child_is_drawn_from_its_parent",
        TEST_INPUT_A,
        r#""a" { forced(calls) "g" }"#,
        None,
    );
}

#[test]
fn a_context_line_sets_the_project() {
    explained(
        "a_context_line_sets_the_project",
        TEST_INPUT_MODULES,
        "context project(\"test_project\");\n\"a\" { }",
        None,
    );
}

/// A `context` line after the statements it holds for: their records show
/// it, with the line it came from.
#[test]
fn a_context_line_after_the_statements_holds_for_them() {
    explained(
        "a_context_line_after_the_statements_holds_for_them",
        TEST_INPUT_MODULES,
        "\"a\" { }\ncontext project(\"test_project\") hide(package(\"test\"))",
        None,
    );
}

#[test]
fn a_hidden_term_is_in_the_context_below() {
    explained(
        "a_hidden_term_is_in_the_context_below",
        TEST_INPUT_A,
        "\"main\" hide(\"b\") {\n  context hide(\"b\")\n  { }\n}",
        None,
    );
}

/// The record holds the hidden list and what is shown again, each with its
/// line, outside in; a cancelled setting is the setting of its kind.
#[test]
fn the_hidden_list_and_what_is_shown_again_are_in_the_record() {
    explained(
        "the_hidden_list_and_what_is_shown_again_are_in_the_record",
        TEST_INPUT_MODULES,
        "context hide(package(\"test\"))\n\"main\" unhide {\n  context unhide(\"b\") any(type)\n  { context unhide }\n}",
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

/// Decision 23: a `quiet` statement is computed, and its label feeds a later
/// statement; the explanation says it is not drawn.
#[test]
fn a_quiet_statement_feeds_a_later_one() {
    explained(
        "a_quiet_statement_feeds_a_later_one",
        TEST_INPUT_A,
        r#"quiet @foo "a" or "b" { }; #foo where "a""#,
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
        r#"mod("modx") { some { "lock" } }"#,
        Some(5),
    );
}

/// THE PLACED PLAN (unit A3): three whole statements of a chain; the
/// smallest is the root, each line a read of its own walking from a whole
/// statement, the statement beyond read by itself and bound in, fenced.
#[test]
fn a_plan_whose_statements_are_all_whole() {
    explained(
        "a_plan_whose_statements_are_all_whole",
        TEST_INPUT_A,
        r#""main" { "a" { "b" } }"#,
        None,
    );
}

/// The placed plan with a statement probed cut between two whole ones: it
/// is fused into the read that walks from the root, and so is the line
/// beyond it (never split across a cut value).
#[test]
fn a_plan_with_a_cut_statement_between_two_names() {
    explained(
        "a_plan_with_a_cut_statement_between_two_names",
        TEST_INPUT_ESCALATION,
        r#"mod("modx") { g"in_*" { "lock" } }"#,
        Some(3),
    );
}

/// The placed plan of a union of two labels: each operand read before the
/// statement that combines them; a listing read after the core.
#[test]
fn a_plan_reads_each_operand_before_its_union() {
    explained(
        "a_plan_reads_each_operand_before_its_union",
        TEST_INPUT_A,
        "@x \"a\";\n@y \"b\";\n#x union #y { }",
        None,
    );
}

/// The timed format: each read's time and, at the end, the request's time
/// and its slowest reads.  The times are made up from what each statement
/// is (its shape and issuer), so the snapshot holds still; a server's are
/// measured.
#[test]
fn a_timed_explanation_ends_with_the_slowest_reads() {
    let took = |record: &SqlRecord| -> u64 {
        let shape = u64::from_str_radix(&record.shape()[..4], 16).unwrap();
        let step = match record.issuer.map(|i| i.step) {
            Some(Step::Probe(p)) => 1 + p as u64,
            Some(_) => 20,
            None => 0,
        };
        (shape * 7 + step * 1_000) % 300_000
    };
    let timed = |query: &str| {
        explain_with(
            TEST_INPUT_ESCALATION,
            query,
            Some(5),
            Some((Duration::from_micros(880_412), &took)),
        )
    };
    let query = r#"mod("modx") { some { "lock" } }"#;
    let first = timed(query);
    assert_eq!(
        first,
        timed(query),
        "two runs of `{query}` explain differently"
    );
    // Untimed, the same explanation without the times.
    let untimed = explain(TEST_INPUT_ESCALATION, query, Some(5));
    assert!(first.starts_with(untimed.split("\nreads:\n").next().unwrap()));
    snapshot("a_timed_explanation_ends_with_the_slowest_reads", &first);
}
