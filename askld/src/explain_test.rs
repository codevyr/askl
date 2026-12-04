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
use crate::explain::{refused, refused_in, Explanation, Sections, Style};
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
    // The server's default since unit A6: the compiled core.
    explain_switched(fixture, query, read_cap, timing, true, None)
}

/// [`explain_with`], with the compiled core (unit A4's switch) on or off.
fn explain_switched(
    fixture: &str,
    query: &str,
    read_cap: Option<usize>,
    timing: Option<(Duration, &dyn Fn(&SqlRecord) -> u64)>,
    compile_core: bool,
    budgets: Option<crate::plan::Budgets>,
) -> String {
    let mut texts = explain_in(
        fixture,
        query,
        read_cap,
        timing,
        compile_core,
        budgets,
        &[Sections::All],
    );
    texts.remove(0)
}

/// [`explain_switched`], one run rendered once per `sections` given, in
/// their order.
fn explain_in(
    fixture: &str,
    query: &str,
    read_cap: Option<usize>,
    timing: Option<(Duration, &dyn Fn(&SqlRecord) -> u64)>,
    compile_core: bool,
    budgets: Option<crate::plan::Budgets>,
    sections: &[Sections],
) -> Vec<String> {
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
            ctx.compile_core = compile_core;
            if let Some(budgets) = budgets {
                ctx.budgets = budgets;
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
        let explanation = Explanation {
            query,
            root: &root,
            ctx: &ctx,
            outcome: outcome.as_ref().map_err(String::as_str),
            records: &records,
            elapsed: timing.map(|(wall, _)| wall),
        };
        // `render` is every section.
        assert_eq!(
            explanation.render(Style::Snapshot),
            explanation.render_in(Style::Snapshot, Sections::All)
        );
        sections
            .iter()
            .map(|s| explanation.render_in(Style::Snapshot, *s))
            .collect()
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

/// The role line of each statement: required, with the part of the rule
/// that made it so, or optional.  `"main"` names a start, `some func` is
/// written with `some`, `func` lies between `"main"` and `"b"`, and `data`
/// is none of these.  A line drawn by `forced` requires nothing.
#[test]
fn each_statement_says_whether_it_is_required_and_why() {
    let text = explain(
        TEST_INPUT_A,
        r#""main" { func { "b" }; some func; data }"#,
        None,
    );
    for line in [
        "     role     required: names a start\n",
        "     role     required: between two that start\n",
        "     some     required, whatever it names\n",
        "     role     required: some\n",
        "     role     optional\n",
    ] {
        assert!(text.contains(line), "{line:?} not in:\n{text}");
    }
    let text = explain(TEST_INPUT_A, r#""a" { forced(calls) "g" }"#, None);
    assert!(
        text.contains("     drawn    a line from its parent, drawn by `forced(calls)`, that requires nothing\n"),
        "{text}"
    );
    assert!(!text.contains("no condition"), "{text}");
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

/// The worklist's refinement probe, pinned to the worklist (goes with it,
/// unit A7): the compiled core skips refinement (A4c).
#[test]
fn a_probe_that_walks_one_neighbour_and_tests_the_other() {
    explained_on_worklist(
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
/// statement that combines them; an optional statement's read after the core.
#[test]
fn a_plan_reads_each_operand_before_its_union() {
    explained(
        "a_plan_reads_each_operand_before_its_union",
        TEST_INPUT_A,
        "@x \"a\";\n@y \"b\";\n#x union #y { }",
        None,
    );
}

/// [`explained`] with the compiled core off: the worklist answers every core
/// (goes with the worklist, unit A7).
fn explained_on_worklist(name: &str, fixture: &str, query: &str, read_cap: Option<usize>) {
    let first = explain_switched(fixture, query, read_cap, None, false, None);
    let second = explain_switched(fixture, query, read_cap, None, false, None);
    assert_eq!(first, second, "two runs of `{query}` explain differently");
    snapshot(name, &first);
}

/// [`explained`] with the compiled core on (unit A4's switch).
fn explained_compiled(name: &str, fixture: &str, query: &str, read_cap: Option<usize>) {
    explained_compiled_within(name, fixture, query, read_cap, None);
}

/// [`explained_compiled`] under the budgets given.
fn explained_compiled_within(
    name: &str,
    fixture: &str,
    query: &str,
    read_cap: Option<usize>,
    budgets: Option<crate::plan::Budgets>,
) {
    let first = explain_switched(fixture, query, read_cap, None, true, budgets);
    let second = explain_switched(fixture, query, read_cap, None, true, budgets);
    assert_eq!(first, second, "two runs of `{query}` explain differently");
    snapshot(name, &first);
}

/// THE ROOT CHOSEN WITH THE COUNT READS (unit A4d): under an extent budget
/// of 5, what `mod("modx")` holds is counted past it (10), so a read from it
/// would be cut; the walks from `"lock"` are counted within their budgets,
/// so the core is read from `"lock"` and is whole.
#[test]
fn a_compiled_core_is_read_from_a_statement_whose_walks_fit() {
    explained_compiled_within(
        "a_compiled_core_is_read_from_a_statement_whose_walks_fit",
        TEST_INPUT_ESCALATION,
        r#"mod("modx") { some { "lock" } }"#,
        Some(5),
        Some(crate::plan::Budgets {
            extent_walk: 5,
            ..crate::plan::Budgets::default()
        }),
    );
}

/// THE ROOT MOVED TO THE SMALLER WALK (unit A4e): under an extent budget of
/// 12, what `mod("modx")` holds (10) fits, but takes most of that budget;
/// the walks from `"lock"` take a far smaller share of theirs, so the core
/// is read from `"lock"`, though `mod("modx")` is written first.  The
/// answer is the one read from the module
/// (`reference_answer::differential`,
/// `a_root_moved_to_its_smaller_walk_answers_the_same`).
#[test]
fn a_compiled_core_is_read_from_the_statement_whose_walks_are_smaller() {
    explained_compiled_within(
        "a_compiled_core_is_read_from_the_statement_whose_walks_are_smaller",
        TEST_INPUT_ESCALATION,
        r#"mod("modx") { some { "lock" } }"#,
        None,
        Some(crate::plan::Budgets {
            extent_walk: 12,
            ..crate::plan::Budgets::default()
        }),
    );
}

/// THE COMPILED CORE (unit A4, switch on): a chain of three whole
/// statements.  The root's read binds the ids of the two others and tests
/// them, nested; each statement outward is read from what the read before
/// it kept of its neighbour.
#[test]
fn a_compiled_core_whose_statements_are_all_whole() {
    explained_compiled(
        "a_compiled_core_whose_statements_are_all_whole",
        TEST_INPUT_A,
        r#""main" { "a" { "b" } }"#,
        None,
    );
}

/// The compiled core with a statement probed cut between two whole ones:
/// it is walked to from the root and tested; its own rows are read
/// top-down from what the root's read kept.
#[test]
fn a_compiled_core_walks_to_a_cut_statement_between_two_names() {
    explained_compiled(
        "a_compiled_core_walks_to_a_cut_statement_between_two_names",
        TEST_INPUT_ESCALATION,
        r#"mod("modx") { g"in_*" { "lock" } }"#,
        Some(3),
    );
}

/// The compiled core of a `some` statement between a whole parent and a
/// whole child.
#[test]
fn a_compiled_core_with_some_between_two_names() {
    explained_compiled(
        "a_compiled_core_with_some_between_two_names",
        TEST_INPUT_ESCALATION,
        r#"mod("modx") { some { "lock" } }"#,
        Some(5),
    );
}

/// The compiled core whose reads are cut at a small read cap: what they
/// kept is a lower bound, and the answer says "at least N".
#[test]
fn a_compiled_core_cut_at_a_small_read_cap() {
    explained_compiled(
        "a_compiled_core_cut_at_a_small_read_cap",
        TEST_INPUT_ESCALATION,
        r#"mod("modx") { g"in_*" }"#,
        Some(2),
    );
}

/// A `some` leaf of a compiled core, whose neighbour toward the root was
/// read whole, is tested per row of it, not walked (unit A4f): the
/// explanation says so and with what budget; the leaf, read out to the
/// read cap, says "at least N", and the module stays whole.
#[test]
fn a_compiled_core_tests_a_some_leaf_per_row() {
    explained_compiled(
        "a_compiled_core_tests_a_some_leaf_per_row",
        TEST_INPUT_ESCALATION,
        r#"mod("modx") { some func }"#,
        Some(4),
    );
}

/// An empty compiled core of three statements (unit A5c): its read returned
/// the facts of an empty core, and the explanation names the line its note
/// names, on which statement it is said and which it names.
#[test]
fn an_empty_compiled_core_names_the_line_that_emptied_it() {
    explained_compiled(
        "an_empty_compiled_core_names_the_line_that_emptied_it",
        TEST_INPUT_A,
        r#""main" { "a" { "e" } }"#,
        None,
    );
}

/// A core with a source is answered by the worklist with the switch on, and the
/// explanation says why; the optional statement after it is the worklist's.
#[test]
fn a_core_with_a_label_use_falls_back_to_the_worklist() {
    explained_compiled(
        "a_core_with_a_label_use_falls_back_to_the_worklist",
        TEST_INPUT_A,
        "quiet @x \"a\";\n\"main\" { #x { } }",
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

/// THE PLAN SECTIONS (unit U1, `sections=plan`): one run rendered whole and
/// in part.  The whole explanation is the snapshot `whole` (unchanged by the
/// part); the part is the snapshot `name`.  Every paragraph of the part is a
/// paragraph of the whole, printed the same, and the part holds the plan
/// sections only: no header, limits, budgets, query, probes, reads, answer,
/// warnings or time.
fn planned(name: &str, whole: &str, fixture: &str, query: &str, compile_core: bool) {
    let texts = explain_in(
        fixture,
        query,
        None,
        None,
        compile_core,
        None,
        &[Sections::All, Sections::Plan],
    );
    let (all, plan) = (&texts[0], &texts[1]);
    snapshot(whole, all);
    snapshot(name, plan);
    for paragraph in plan.split("\n\n") {
        let paragraph = paragraph.trim_end_matches('\n');
        assert!(
            all.contains(&format!("\n{paragraph}\n")),
            "the part prints `{paragraph}` other than the whole does:\n{all}"
        );
    }
    for heading in [
        "askl explain",
        "limits:",
        "budgets:",
        "query:",
        "probes:",
        "reads:",
        "not for one statement:",
        "answer:",
        "warnings:",
        "time:",
    ] {
        assert!(
            !plan
                .lines()
                .any(|l| l == heading || l.starts_with(&format!("{heading} "))),
            "the plan sections hold no `{heading}`:\n{plan}"
        );
    }
    assert!(plan.starts_with("statements:\n"), "{plan}");
}

/// (a) A compiled core: its statements, its conditions, where SQL ends and
/// what the compiled read kept.
#[test]
fn the_plan_of_a_compiled_core() {
    planned(
        "the_plan_of_a_compiled_core",
        "a_compiled_core_whose_statements_are_all_whole",
        TEST_INPUT_A,
        r#""main" { "a" { "b" } }"#,
        true,
    );
}

/// (b) One statement: no conditions, so no `plan:`, and nothing compiled.
#[test]
fn the_plan_of_one_statement() {
    planned(
        "the_plan_of_one_statement",
        "a_bare_name",
        TEST_INPUT_A,
        r#""a""#,
        true,
    );
}

/// A core the worklist answered: `compiled:` says so.
#[test]
fn the_plan_of_a_core_the_worklist_answered() {
    planned(
        "the_plan_of_a_core_the_worklist_answered",
        "a_core_with_a_label_use_falls_back_to_the_worklist",
        TEST_INPUT_A,
        "quiet @x \"a\";\n\"main\" { #x { } }",
        true,
    );
}

/// (c) A query that fails while executing: the plan as far as it got, then
/// the error, in both the part and the whole.
#[test]
fn the_plan_of_a_query_that_fails_while_executing() {
    let query = r#"loc("nonexistent_file.c", 1)"#;
    planned(
        "the_plan_of_a_query_that_fails_while_executing",
        "a_query_that_fails_while_executing",
        crate::test_util::VERB_TEST,
        query,
        true,
    );
    let plan = explain_in(
        crate::test_util::VERB_TEST,
        query,
        None,
        None,
        true,
        None,
        &[Sections::Plan],
    )
    .remove(0);
    let error = plan
        .find("\nerror:\n")
        .expect("the part ends with the error");
    assert!(plan[error..].contains("no file matching"), "{plan}");
}

/// A query that fails before the engine places it (phase M: `loc` finds no
/// file) prints no placement: `where SQL ends:` holds no core and no read.
#[test]
fn a_query_that_fails_before_its_placement_prints_none() {
    let text = explain(
        crate::test_util::VERB_TEST,
        r#"loc("nonexistent_file.c", 1)"#,
        None,
    );
    assert!(text.contains("no file matching"), "{text}");
    assert!(!text.lines().any(|l| l.starts_with("R1 =")), "{text}");
    if let Some(at) = text.find("\nwhere SQL ends:\n") {
        let under = &text[at + "\nwhere SQL ends:\n".len()..];
        assert!(
            under.starts_with('\n'),
            "nothing is printed under `where SQL ends:`:\n{text}"
        );
    }
}

/// The compiled facts hold the placement the engine made of each tree it
/// placed, one per tree, in order; with the compiled core off the engine
/// places nothing, and they hold none.
#[test]
fn the_compiled_facts_hold_one_placement_per_tree_placed() {
    let query = "@x \"a\";\n@y \"b\";\n#x union #y { }";
    let (_, on) = crate::test_util::run_query_with_executor(TEST_INPUT_A, query, true, None);
    let trees: Vec<usize> = on.compiled.placements.iter().map(|(t, _)| *t).collect();
    assert_eq!(trees, vec![0, 1, 2]);
    for (tree, placed) in &on.compiled.placements {
        assert!(
            placed.cores.iter().any(|c| c.tree == *tree),
            "tree {tree} has a core in its placement: {placed:?}"
        );
    }
    let (_, off) = crate::test_util::run_query_with_executor(TEST_INPUT_A, query, false, None);
    assert!(
        off.compiled.placements.is_empty(),
        "{:?}",
        off.compiled.placements
    );
}

/// (d) A query that could not be run (it does not parse): the part is the
/// error alone, without the header; the whole is what it always was.
#[test]
fn the_plan_of_a_query_that_is_refused() {
    let message = crate::parser::parse("\"a\" {").unwrap_err().to_string();
    let plan = refused_in(&message, Sections::Plan);
    assert!(plan.starts_with("error:\n     "), "{plan}");
    assert_eq!(format!("askl explain\n\n{plan}"), refused(&message));
    assert_eq!(refused_in(&message, Sections::All), refused(&message));
}

/// The parameter's values: `plan`, `all`, and absent is `all`; any other
/// is refused with both named.
#[test]
fn sections_is_plan_or_all() {
    assert_eq!(Sections::from_name(None), Ok(Sections::All));
    assert_eq!(Sections::from_name(Some("all")), Ok(Sections::All));
    assert_eq!(Sections::from_name(Some("plan")), Ok(Sections::Plan));
    assert_eq!(
        Sections::from_name(Some("probes")),
        Err("unknown sections 'probes'; expected 'plan' or 'all'".to_string())
    );
}
