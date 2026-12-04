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
use crate::explain::{refused, refused_in, Execution, Explanation, IrPart, Sections, Style};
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
            ir: IrPart::of_executed(query, &root, &ctx),
            execution: Execution {
                ctx: &ctx,
                outcome: outcome.as_ref().map_err(String::as_str),
                records: &records,
                elapsed: timing.map(|(wall, _)| wall),
            },
        };
        // `render` is every section.
        assert_eq!(
            explanation.render(Style::Snapshot),
            explanation.render_in(Style::Snapshot, Sections::All)
        );
        // THE LAW: the IR part of the executed query is the IR of a fresh
        // parse of it, built with no database; a query refused before its
        // IR has none either way.
        let fresh = fresh_ir(query);
        assert_eq!(
            explanation.ir.as_ref().map(IrPart::render),
            fresh,
            "the IR part of `{query}` is not the IR of its parse"
        );
        sections
            .iter()
            .map(|s| explanation.render_in(Style::Snapshot, *s))
            .collect()
    })
}

/// The IR block of `query` from a fresh parse, with no database
/// ([`IrPart::of_query`]); `None` for a query refused before its IR.
fn fresh_ir(query: &str) -> Option<String> {
    let root = parse(query).expect("the query parses");
    IrPart::of_query(query, &root).ok().map(|ir| ir.render())
}

/// The IR block of an explanation: from `== IR ==` to the line before the
/// blank line that opens the execution (or to the end).
fn ir_block(text: &str) -> Option<&str> {
    let start = text.find("== IR ==\n")?;
    let end = text
        .find("\n\n== execution ==\n")
        .map_or(text.len(), |end| end + 1);
    Some(&text[start..end])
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
    assert!(first.starts_with(untimed.split("\npreparation:\n").next().unwrap()));
    snapshot("a_timed_explanation_ends_with_the_slowest_reads", &first);
}

/// THE IR PART (`sections=ir`), from the parse alone: no database, no run.
/// The snapshot `name` is the IR block of `query`.  That the executed
/// explanation's IR part is the same text is the law, held for every query
/// explained here by [`explain_in`] and for every snapshot by
/// [`the_ir_part_is_the_ir_of_the_parse`].
fn ir_of(name: &str, query: &str) {
    let root = parse(query).expect("the query parses");
    let text = IrPart::of_query(query, &root)
        .expect("the query is not refused")
        .render();
    assert!(text.starts_with("== IR ==\n"), "{text}");
    for heading in [
        "askl explain",
        "query:",
        "== execution ==",
        "limits:",
        "budgets:",
        "preparation:",
        "results:",
        "answer:",
        "warnings:",
        "error:",
        "time:",
    ] {
        assert!(
            !text
                .lines()
                .any(|l| l == heading || l.starts_with(&format!("{heading} "))),
            "the IR part holds no `{heading}`:\n{text}"
        );
    }
    snapshot(name, &text);
}

/// (a) A compiled core: its statements, its conditions and its core.
#[test]
fn the_ir_of_a_compiled_core() {
    ir_of("the_ir_of_a_compiled_core", r#""main" { "a" { "b" } }"#);
}

/// (b) One statement: no conditions, a core of one.
#[test]
fn the_ir_of_one_statement() {
    ir_of("the_ir_of_one_statement", r#""a""#);
}

/// A core the worklist answers: its IR says nothing of who answered it.
#[test]
fn the_ir_of_a_core_the_worklist_answered() {
    ir_of(
        "the_ir_of_a_core_the_worklist_answered",
        "quiet @x \"a\";\n\"main\" { #x { } }",
    );
}

/// (c) A query that fails while executing: the IR is not run, so it is
/// printed whole and there is no error to print.
#[test]
fn the_ir_of_a_query_that_fails_while_executing() {
    ir_of(
        "the_ir_of_a_query_that_fails_while_executing",
        r#"loc("nonexistent_file.c", 1)"#,
    );
}

/// A `context` line is an instruction of the IR in name only: it keeps its
/// number and is printed as a context line, with no role and no value.
#[test]
fn a_context_line_is_printed_as_a_context_line() {
    let query = "context project(\"test_project\");\n\"a\" { }";
    let text = fresh_ir(query).expect("the query is not refused");
    assert!(
        text.starts_with(
            "== IR ==\n%1 = context line `context project(\"test_project\")` line 1\n\
             %2 = statement `\"a\" { }` line 2 : Set<Instance>\n"
        ),
        "{text}"
    );
}

/// A query that fails while executing: under `all` its IR whole, then the
/// execution as far as it got, then the error, and no results (no
/// statement has a value); under `ir`, its IR alone.
#[test]
fn a_query_that_fails_while_executing() {
    let query = r#"loc("nonexistent_file.c", 1)"#;
    explained(
        "a_query_that_fails_while_executing",
        crate::test_util::VERB_TEST,
        query,
        None,
    );
    let texts = explain_in(
        crate::test_util::VERB_TEST,
        query,
        None,
        None,
        true,
        None,
        &[Sections::All, Sections::Ir],
    );
    let (all, ir) = (&texts[0], &texts[1]);
    let at_ir = all.find("\n== IR ==\n").expect("the IR is printed");
    let at_execution = all
        .find("\n== execution ==\n")
        .expect("the execution is printed");
    let at_error = all.find("\nerror:\n").expect("the error is printed");
    assert!(at_ir < at_execution && at_execution < at_error, "{all}");
    assert!(all[at_error..].contains("no file matching"), "{all}");
    assert!(!all.contains("\nresults:\n"), "{all}");
    assert_eq!(Some(ir.as_str()), ir_block(all), "{all}");
    assert_eq!(Some(ir.clone()), fresh_ir(query));
}

/// A query that fails before the engine places it (phase M: `loc` finds no
/// file) prints no placement: no `placement:` and no read of it.
#[test]
fn a_query_that_fails_before_its_placement_prints_none() {
    let text = explain(
        crate::test_util::VERB_TEST,
        r#"loc("nonexistent_file.c", 1)"#,
        None,
    );
    assert!(text.contains("no file matching"), "{text}");
    assert!(!text.lines().any(|l| l.starts_with("R1 =")), "{text}");
    assert!(!text.lines().any(|l| l == "placement:"), "{text}");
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

/// (d) A query that could not be run (it does not parse): the IR part is
/// the error alone, without the header; the whole is the header and the
/// error.
#[test]
fn the_ir_of_a_query_that_is_refused() {
    let message = crate::parser::parse("\"a\" {").unwrap_err().to_string();
    let ir = refused_in(&message, Sections::Ir);
    assert!(ir.starts_with("error:\n     "), "{ir}");
    assert_eq!(format!("askl explain\n\n{ir}"), refused(&message));
    assert_eq!(refused_in(&message, Sections::All), refused(&message));
}

/// A query refused before its IR (a top-level statement that names
/// nothing) has no IR: under `all` the header and the error, under `ir`
/// the error alone, as a query that does not parse.
#[test]
fn a_query_refused_before_its_ir_is_its_error_alone() {
    let texts = explain_in(
        TEST_INPUT_A,
        "\"a\";\nfunc",
        None,
        None,
        true,
        None,
        &[Sections::All, Sections::Ir],
    );
    let (all, ir) = (&texts[0], &texts[1]);
    assert!(all.starts_with("askl explain\n\nerror:\n     "), "{all}");
    assert!(all.contains("starts from nothing definite"), "{all}");
    assert_eq!(&format!("askl explain\n\n{ir}"), all);
}

/// The parameter's values: `ir`, `all`, and absent is `all`; any other,
/// `plan` among them, is refused with both named.
#[test]
fn sections_is_ir_or_all() {
    assert_eq!(Sections::from_name(None), Ok(Sections::All));
    assert_eq!(Sections::from_name(Some("all")), Ok(Sections::All));
    assert_eq!(Sections::from_name(Some("ir")), Ok(Sections::Ir));
    for other in ["plan", "probes", "execution"] {
        assert_eq!(
            Sections::from_name(Some(other)),
            Err(format!(
                "unknown sections '{other}'; expected 'ir' or 'all'"
            ))
        );
    }
}

/// The query of a snapshot, from its `query:` lines; `None` for one that
/// prints no query (the IR parts).
fn snapshot_query(text: &str) -> Option<String> {
    let after = text.split_once("\nquery:\n")?.1;
    let lines: Vec<&str> = after
        .lines()
        .take_while(|l| !l.is_empty())
        .map(|l| l.get(7..).unwrap_or(""))
        .collect();
    Some(lines.join("\n"))
}

/// THE LAW, for every snapshot: the IR part of the executed explanation is,
/// byte for byte, the IR of a fresh parse of its query, built with no
/// database.  (Every query explained here is held to it as it runs, in
/// [`explain_in`]; this holds the recorded files to it too.)
#[test]
fn the_ir_part_is_the_ir_of_the_parse() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("explain");
    let mut held = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("explain") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let Some(query) = snapshot_query(&text) else {
            continue;
        };
        assert_eq!(
            ir_block(&text).map(str::to_string),
            fresh_ir(&query),
            "{}: the IR part is not the IR of `{query}`",
            path.display()
        );
        held += 1;
    }
    assert!(held >= 26, "only {held} snapshots print a query");
}

/// The IR part says nothing the run found: no mode, no count, no root, no
/// placed read, no probe, no read, no time.
#[test]
fn the_ir_part_knows_nothing_of_the_run() {
    let texts = [
        explain(TEST_INPUT_ESCALATION, r#"mod("modx") { g"in_*" }"#, Some(2)),
        explain(TEST_INPUT_A, "quiet @x \"a\";\n\"main\" { #x { } }", None),
        explain(
            TEST_INPUT_MODULES,
            "context project(\"test_project\");\n\"a\" { }",
            None,
        ),
        explain(
            crate::test_util::VERB_TEST,
            r#"loc("nonexistent_file.c", 1)"#,
            None,
        ),
    ];
    let run_words = [
        "whole",
        "cut",
        "unread",
        "root",
        "probe",
        "read",
        "reads",
        "ms",
        "hit",
        "miss",
        "rows",
        "counted",
        "cap",
        "placement",
        "compiled",
    ];
    for text in &texts {
        let ir = ir_block(text).expect("the IR is printed");
        for word in ir.split(|c: char| !c.is_alphanumeric()) {
            assert!(
                !run_words.contains(&word),
                "the IR part says `{word}`:\n{ir}"
            );
        }
        for line in ir.lines() {
            let placed_read = line.strip_prefix('R').is_some_and(|rest| {
                rest.starts_with(|c: char| c.is_ascii_digit())
                    && rest
                        .trim_start_matches(|c: char| c.is_ascii_digit())
                        .starts_with(" =")
            });
            assert!(!placed_read, "the IR part places a read: {line}\n{ir}");
        }
        // Every IR value is a set of rows, with no mode and no size.
        for line in ir.lines().filter(|l| l.starts_with('%')) {
            if line.contains(" = context line ") {
                assert!(!line.contains(" : "), "{line}");
                continue;
            }
            let ty = line.split(" : ").nth(1).expect("a value has a type");
            assert!(
                ty.starts_with("Set<Instance>") || ty.starts_with("Set<Symbol>"),
                "{line}"
            );
        }
    }
}

/// The top-level statement each statement of an explanation's IR is
/// written in, by number, read off the IR's `in` lines.
fn trees_of(ir: &str) -> std::collections::HashMap<usize, usize> {
    let number = |s: &str| s.trim_start_matches('%').parse::<usize>().ok();
    let mut trees = std::collections::HashMap::new();
    let mut current: Option<usize> = None;
    for line in ir.lines() {
        if let Some(rest) = line.strip_prefix('%') {
            current = rest.split(' ').next().and_then(number);
            if line.contains(" = context line ") {
                let n = current.unwrap();
                trees.insert(n, n);
            }
        } else if let (Some(n), Some(parent)) = (current, line.strip_prefix("     in       ")) {
            let tree = match parent {
                "top level" => n,
                p => trees[&number(p).expect("a statement number")],
            };
            trees.insert(n, tree);
        }
    }
    trees
}

/// The execution is printed in the order the engine ran it: the reads
/// before the query (the root layers), then each tree's start in the order
/// written (its materialisation, wave 0, the count reads, the placement,
/// the refinement, the own reads), then each tree's worklist in the same
/// order (the compiled reads, the notifications), then the final values,
/// the reads after every statement, and the answer.  Each probe and each
/// read stands under the tree of the statement it is for.
#[test]
fn the_execution_is_printed_in_the_order_it_ran() {
    let text = explain(TEST_INPUT_A, "@x \"a\";\n@y \"b\";\n#x union #y { }", None);
    let trees = trees_of(ir_block(&text).expect("the IR is printed"));
    let execution = text
        .split_once("\n== execution ==\n")
        .expect("the execution is printed")
        .1;
    let sub_rank = |heading: &str| match heading {
        "materialise:" => Some((0, 0)),
        "probes:" => Some((0, 1)),
        "counts:" => Some((0, 2)),
        "placement:" => Some((0, 3)),
        "refinement:" => Some((0, 4)),
        "own reads:" => Some((0, 5)),
        "compiled:" => Some((1, 0)),
        "notifications:" => Some((1, 1)),
        _ => None,
    };
    let number = |s: &str| s.trim_start_matches('%').parse::<usize>().unwrap();
    // (rank of the top heading, tree), and under it the last sub-heading.
    let mut tops: Vec<(usize, usize)> = Vec::new();
    let mut sub: Option<(usize, usize)> = None;
    for line in execution.lines() {
        let top = match line {
            "preparation:" => Some((0, 0)),
            "results:" => Some((3, 0)),
            "after the statements:" => Some((4, 0)),
            "answer:" => Some((5, 0)),
            "time:" => Some((6, 0)),
            _ => {
                if let Some(t) = line
                    .strip_prefix("start of ")
                    .and_then(|r| r.strip_suffix(':'))
                {
                    Some((1, number(t)))
                } else {
                    line.strip_prefix("worklist of ")
                        .and_then(|r| r.strip_suffix(':'))
                        .map(|t| (2, number(t)))
                }
            }
        };
        if let Some(top) = top {
            tops.push(top);
            sub = None;
            continue;
        }
        if let Some(rank) = sub_rank(line) {
            let (kind, tree) = *tops.last().expect("a sub-heading under a heading");
            assert_eq!(
                rank.0 + 1,
                kind,
                "`{line}` under the wrong heading:\n{text}"
            );
            assert!(tree > 0, "{text}");
            assert!(sub < Some(rank), "`{line}` out of order:\n{text}");
            sub = Some(rank);
            continue;
        }
        // A probe or a read for a statement stands under its tree.
        let for_statement = line
            .split_once(" = probe of %")
            .or_else(|| line.split_once(" = read for %"))
            .map(|(_, rest)| number(rest.split([',', ':']).next().unwrap()));
        if let Some(statement) = for_statement {
            let (kind, tree) = *tops.last().unwrap();
            assert!(kind == 1 || kind == 2, "{line} is under no tree:\n{text}");
            assert_eq!(
                trees[&statement], tree,
                "{line} under the wrong tree:\n{text}"
            );
        }
    }
    let starts: Vec<usize> = tops.iter().filter(|t| t.0 == 1).map(|t| t.1).collect();
    assert_eq!(starts, vec![1, 2, 3], "{text}");
    assert!(
        tops.iter().any(|t| t.0 == 2),
        "a tree has a worklist:\n{text}"
    );
    let mut sorted = tops.clone();
    sorted.sort();
    assert_eq!(
        tops, sorted,
        "the headings out of the engine's order:\n{text}"
    );
    assert_eq!(tops.first(), Some(&(0, 0)), "{text}");
    assert_eq!(tops.last(), Some(&(5, 0)), "{text}");
}
