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
use crate::explain::{
    full_legend, refused, refused_in, Execution, Explanation, IrPart, Legend, Sections, Style,
};
use crate::parser::parse;
use crate::test_util::{
    get_shared_index, TEST_INPUT_A, TEST_INPUT_ADVERSARIAL_CASES, TEST_INPUT_ESCALATION,
    TEST_INPUT_MODULES,
};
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
    explain_under(fixture, query, read_cap, timing, None)
}

/// [`explain_with`], under the budgets given in place of the defaults.
fn explain_under(
    fixture: &str,
    query: &str,
    read_cap: Option<usize>,
    timing: Option<(Duration, &dyn Fn(&SqlRecord) -> u64)>,
    budgets: Option<crate::plan::Budgets>,
) -> String {
    let mut texts = explain_in(
        fixture,
        query,
        read_cap,
        timing,
        budgets,
        &[(Sections::All, Legend::Off)],
    );
    texts.remove(0)
}

/// [`explain_under`], one run rendered once per `sections` given, in
/// their order, each with its legend or without.  Every rendering is held to
/// the legend's law ([`the_legend_holds`]): with its legend, it is the same
/// text and then the legend of exactly the tokens it printed.
fn explain_in(
    fixture: &str,
    query: &str,
    read_cap: Option<usize>,
    timing: Option<(Duration, &dyn Fn(&SqlRecord) -> u64)>,
    budgets: Option<crate::plan::Budgets>,
    sections: &[(Sections, Legend)],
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
        for s in [Sections::All, Sections::Ir] {
            let plain = explanation.render_in(Style::Snapshot, s);
            assert_eq!(
                plain,
                explanation.render_with(Style::Snapshot, s, Legend::Off)
            );
            let with = explanation.render_with(Style::Snapshot, s, Legend::On);
            assert!(
                with.starts_with(&plain),
                "the legend changes the explanation of `{query}`:\n{with}"
            );
            the_legend_holds(&with);
        }
        sections
            .iter()
            .map(|(s, legend)| explanation.render_with(Style::Snapshot, *s, *legend))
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
    golden(&snapshot_path(name), text, name);
}

/// Compare `text` with the file at `path`, or record it
/// (`ASKL_EXPLAIN=record`); `test` is the test that writes it.
fn golden(path: &std::path::Path, text: &str, test: &str) {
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
         re-record with:\n  ASKL_EXPLAIN=record cargo test -p askld --lib explain_test::{test}\n",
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
        "     role     required why=start\n",
        "     role     required why=between\n",
        "     some\n",
        "     role     required why=some\n",
        "     role     optional\n",
    ] {
        assert!(text.contains(line), "{line:?} not in:\n{text}");
    }
    let text = explain(TEST_INPUT_A, r#""a" { forced(calls) "g" }"#, None);
    assert!(text.contains("     drawn    `forced(calls)`\n"), "{text}");
    assert!(!text.contains("no condition"), "{text}");
}

/// A condition with a role word: its edge is the word.
#[test]
fn a_condition_with_calls() {
    explained(
        "a_condition_with_calls",
        TEST_INPUT_A,
        r#""main" { calls "a" }"#,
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

/// A PROBE COUNTS SYMBOLS (unit U2b): init_module is one symbol with ten
/// declarations, past the cap of 8 in rows and within it in symbols, so its
/// probe is whole (ten rows) and the plan binds it by id: alone, whole ->
/// ids.  Before, its probe was cut at nine rows and it was fused.
#[test]
fn a_probe_on_one_symbol_with_many_rows_is_whole() {
    let query = r#"dir("/drivers") { has func("init_module") }"#;
    let fixture = crate::test_util::TEST_INPUT_ADVERSARIAL_CASES;
    let text = explain(fixture, query, Some(8));
    assert!(
        text.contains(": Set<Instance, whole> 10\n"),
        "the probe of init_module is whole, ten rows:\n{text}"
    );
    assert!(
        text.contains("R1 = read %2 driver=own work=10/500000 kept=10 known=measured,measured")
            && !text.contains("Set<Instance, cut>"),
        "the core is rooted at init_module, read whole, and nothing is cut:\n{text}"
    );
    explained(
        "a_probe_on_one_symbol_with_many_rows_is_whole",
        fixture,
        query,
        Some(8),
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

/// A set step as it ran (unit ST1b): what each of its values held and its
/// result, whole; and a cut right side of `minus`, whose step asks each row
/// of its left side in hand of the right side's statement (unit ST2): what
/// it tested, found and did not find.
#[test]
fn a_set_step_says_what_it_combined() {
    explained(
        "a_set_step_says_what_it_combined",
        TEST_INPUT_ADVERSARIAL_CASES,
        "quiet @x func(\"hyperv_cleanup\") { \"hv_set_msr\" };\nquiet @y func(\"hyperv_cleanup\") { \"__weak\" };\n#x minus instances(#y)",
        None,
    );
    explained(
        "a_cut_right_side_of_minus_is_tested_per_row",
        TEST_INPUT_ADVERSARIAL_CASES,
        "quiet @k func { \"kfree\" };\nquiet @m func(\"m2\" or \"m1\" or \"mutex_only_1\");\n#m minus #k",
        Some(8),
    );
}

/// [`explained`], two runs compared, then the snapshot.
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
    let first = explain_under(fixture, query, read_cap, None, budgets);
    let second = explain_under(fixture, query, read_cap, None, budgets);
    assert_eq!(first, second, "two runs of `{query}` explain differently");
    snapshot(name, &first);
}

/// A CORE TOO BIG FOR ONE READ IS READ IN STAGES (unit G1a): under one
/// test and one level per read, `"main" { func { "b" } }` stops: `func` is
/// read by itself, bound by both its whole
/// neighbours (round 1), and the core is then read once.  The corpus's one
/// stop (63 tests, 32 levels) is staged under the default budgets.
#[test]
fn a_core_beyond_the_limits_is_read_in_stages() {
    let tight = crate::plan::Budgets {
        tests: 1,
        depth: 1,
        ..crate::plan::Budgets::default()
    };
    let deep = format!(
        "\"a\" {}{}\"b\"{}{}",
        "{".repeat(32),
        "(".repeat(32),
        ")".repeat(32),
        "}".repeat(32)
    );
    for (query, budgets) in [
        (r#""main" { func { "b" } }"#.to_string(), Some(tight)),
        (deep, None),
    ] {
        let text = explain_under(TEST_INPUT_A, &query, None, None, budgets);
        assert!(text.contains("stage=staged"), "{text}");
        assert!(text.contains("step=stage:S1"), "{text}");
    }
    explained_compiled_within(
        "a_core_beyond_the_limits_is_read_in_stages",
        TEST_INPUT_A,
        r#""main" { func { "b" } }"#,
        None,
        Some(tight),
    );
    explained_compiled_within(
        "a_cut_stage_is_handed_on_cut",
        crate::test_util::TEST_INPUT_RECURSIVE_MULTI_INSTANCE,
        r#""caller" { some func { some func } }"#,
        Some(2),
        Some(tight),
    );
}

/// A CUT STAGE IS READ WITH ITS NEIGHBOURS (unit G1b): at read cap one,
/// `some func` next to `"main"` is cut by itself (`main` calls two
/// functions); the ring around it, read from `"main"` with the statement
/// beyond it as one read (`stage=ring`, round 2), keeps one row of each,
/// whole, and the core is read once from what it found.  (Still cut at its
/// largest, the ring hands on what it kept: `a_cut_stage_is_handed_on_cut`.)
#[test]
fn a_cut_stage_is_read_with_its_neighbours() {
    let tight = crate::plan::Budgets {
        tests: 1,
        depth: 1,
        ..crate::plan::Budgets::default()
    };
    explained_compiled_within(
        "a_cut_stage_is_read_with_its_neighbours",
        TEST_INPUT_A,
        r#""main" { some func { some func } }"#,
        Some(1),
        Some(tight),
    );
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

/// THE COMPILED CORE (unit A4): a chain of three whole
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

/// The lines under a placed core's line, up to the next line that is not a
/// detail.
fn under_core<'t>(text: &'t str, core: &str) -> Vec<&'t str> {
    text.lines()
        .skip_while(|l| !l.starts_with(core))
        .skip(1)
        .take_while(|l| l.starts_with("     "))
        .collect()
}

/// WHAT THE OTHER END WOULD COST: a root chosen among statements whose walks
/// were counted prints each of them, the chosen one too, with what the
/// estimator said each read works, ask by ask: `%1`'s own rows and its two
/// walks, all measured; `%3`'s own rows, its walk from a target counted only
/// as far as it could still win and found past that (`1..`), and its walk
/// along containment guessed.
#[test]
fn a_core_prints_each_counted_alternative_of_its_root() {
    let text = explain_under(
        TEST_INPUT_ESCALATION,
        r#"mod("modx") { g"in_*" { "lock" } }"#,
        Some(3),
        None,
        None,
    );
    let core = "core %1 %2 %3 root=%1 why=cheapest";
    assert!(text.contains(&format!("{core} rows=1\n")), "{text}");
    let under = under_core(&text, core);
    assert_eq!(
        under.first().copied(),
        Some("     alternative %1 work=1/500000,1/500000,10/500000"),
        "{text}"
    );
    assert_eq!(
        under.last().copied(),
        Some("     alternative %3 work=1/500000,1..~1/30000,~1/500000"),
        "{text}"
    );
}

/// An alternative known to be cut (here `%2`, whose own read, its probe,
/// came back cut) ranks last and is typed `cut`; no other is.
#[test]
fn an_alternative_known_to_be_cut_is_typed_cut() {
    let text = explain_under(
        TEST_INPUT_ESCALATION,
        r#"mod("modx") { g"in_*" { "lock" } }"#,
        Some(3),
        None,
        None,
    );
    let under = under_core(&text, "core %1 %2 %3 root=%1");
    assert_eq!(under.len(), 3, "{text}");
    assert_eq!(
        under[1], "     alternative %2 work=4../500000 : cut",
        "{text}"
    );
    for line in [under[0], under[2]] {
        assert!(!line.ends_with(" : cut"), "{line}\n{text}");
    }
}

/// A root chosen with nothing known of any alternative (`why=first`: every
/// statement it can be read from was cut by its probe) prints no
/// alternative, nor does a root with no alternative but itself.
#[test]
fn a_root_chosen_first_prints_no_alternative() {
    let text = explain_under(
        TEST_INPUT_ESCALATION,
        r#"g"in_*" { g"in_*" }"#,
        Some(3),
        None,
        None,
    );
    let core = "core %1 %2 root=%1 why=first";
    assert!(text.contains(&format!("{core}\n")), "{text}");
    assert!(under_core(&text, core).is_empty(), "{text}");
    assert!(!text.contains("alternative"), "{text}");
    let alone = explain_under(TEST_INPUT_A, r#""a""#, None, None, None);
    assert!(alone.contains("root=%1 why=cheapest"), "{alone}");
    assert!(!alone.contains("alternative"), "{alone}");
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

/// AN OPTIONAL STATEMENT OF A CUT NEIGHBOUR IS A LOWER BOUND (unit O1d):
/// `{ }` lists the one symbol what `g"in_*"` kept refers to, its own reads
/// whole, but `g"in_*"` is cut at a read cap of 2, so its value is marked
/// cut as the value of a cut core's statement is, and the answer says "at
/// least 1".  Read from the whole `g"in_*"` it is whole and says nothing.
#[test]
fn an_optional_statement_of_a_cut_neighbour_is_marked_cut() {
    let query = r#"g"in_*" { }"#;
    let cut = explain(TEST_INPUT_ESCALATION, query, Some(2));
    assert!(
        cut.contains("value %1 symbols=3 : Set<Instance, cut> 3\n"),
        "{cut}"
    );
    assert!(
        cut.contains("value %2 symbols=1 : Set<Instance, cut> 1\n"),
        "{cut}"
    );
    assert!(cut.contains("`{ }`: at least 1 symbol in `{ }`: "), "{cut}");
    let whole = explain(TEST_INPUT_ESCALATION, query, None);
    assert!(
        whole.contains("value %2 symbols=1 : Set<Instance, whole> 1\n"),
        "{whole}"
    );
    assert!(whole.contains("warnings:\n     none\n"), "{whole}");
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

/// `no` IS A TEST IN ITS PARENT'S READ (unit NO2): the core of the parent
/// is compiled, its read tests the antijoin (`antijoin %n in=%p how=…`)
/// and keeps nothing of the `no` statement; the optional sibling is read
/// from the survivors.
#[test]
fn a_compiled_read_tests_no_as_an_antijoin() {
    explained_compiled(
        "a_compiled_read_tests_no_as_an_antijoin",
        TEST_INPUT_ADVERSARIAL_CASES,
        r#"func(g"vfs_*") { no func { "kfree" } ; data }"#,
        Some(8),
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

/// A LABEL USE IS GIVEN ITS LABEL'S ROWS (unit C1): a core with a label use
/// is compiled.  The use's rows are read before its tree is placed, by id
/// from its label's statement (`step=given`), and the core's read binds
/// them.  The optional statement after the core is read from it.
#[test]
fn a_core_with_a_label_use_is_compiled_from_the_labels_rows() {
    let query = "quiet @x \"a\";\n\"main\" { #x where func { } }";
    let text = explain_under(TEST_INPUT_A, query, None, None, None);
    assert!(text.contains("= read %3 step=given"), "{text}");
    assert!(text.contains("= compiled %"), "{text}");
    explained_compiled(
        "a_core_with_a_label_use_is_compiled_from_the_labels_rows",
        TEST_INPUT_A,
        query,
        None,
    );
}

/// `all` IS A SOURCE LIKE ANY OTHER (unit E2): `all where func` is 8 rows
/// here, so its own read (its probe) is whole, and it is handed on as ids
/// like any whole statement: read by itself and bound into the walk from
/// `"e"`, the smaller.  Under a cap of 3 its probe is cut: it is known over
/// and fused, walked to from `"e"` with its filter conjunction as the test
/// (unit C2's read), and `"e"` still roots the core.  The answer is the
/// same either way.
#[test]
fn a_core_with_all_is_read_as_any_core() {
    let query = r#"all where func { "e" }"#;
    let answer = |text: &str| -> String {
        let at = text.find("\nanswer:\n").expect("an answer");
        text[at..].to_string()
    };
    let text = explain_under(TEST_INPUT_A, query, None, None, None);
    assert!(text.contains("root=%2 why=cheapest rows=1"), "{text}");
    assert!(
        text.contains(
            "= read %1 driver=own work=8/500000 kept=8 known=measured,measured actual=1 : whole\n"
        ),
        "{text}"
    );
    assert!(text.contains("     ids %1 fenced\n"), "{text}");
    assert!(text.contains("kept %1 how=ids "), "{text}");
    assert!(!text.contains("kept %1 how=walk"), "{text}");

    let cut = explain_under(TEST_INPUT_A, query, Some(3), None, None);
    assert!(cut.contains("probe %1 : Set<Instance, cut>"), "{cut}");
    assert!(cut.contains("root=%2 why=cheapest rows=1"), "{cut}");
    assert!(!cut.contains("= read %1 driver="), "{cut}");
    assert!(cut.contains("     test %1 depth=1\n"), "{cut}");
    assert!(cut.contains("kept %1 how=walk along=%4 from=%2"), "{cut}");
    assert_eq!(answer(&cut), answer(&text), "{cut}");
    explained_compiled(
        "a_core_with_all_is_read_as_any_core",
        TEST_INPUT_A,
        query,
        None,
    );
}

/// A CORE NOTHING STARTS IS READ WITHIN ITS BUDGET (unit C4): a core no
/// statement of which names a start, none of it whole (here under a cap of
/// 3, which cuts `all`'s probe, as a large index does), is compiled, driven
/// by a statement with a test of its own (else the one that reads `all`),
/// `why=budgeted`, its own rows the read's driver, every other statement of
/// the core fused into that read as a test.  Where `all`'s probe is whole it
/// is whole as any statement (unit E2) and roots the core by its count.
/// Nothing falls back.
#[test]
fn a_core_nothing_starts_is_read_from_all() {
    for (query, root, other) in [
        (r#"all { some func }"#, 2, 1),
        (r#"all { some }"#, 1, 2),
        (r#"all where func { some func }"#, 1, 2),
    ] {
        let text = explain_under(TEST_INPUT_A, query, Some(3), None, None);
        assert!(!text.contains("why=nostart"), "{text}");
        assert!(
            text.contains(&format!("root=%{root} why=budgeted")),
            "{text}"
        );
        assert!(
            text.contains(&format!("R1 = read %{root} driver=own")),
            "{text}"
        );
        assert!(
            text.contains(&format!("     test %{other} depth=1")),
            "{text}"
        );
        assert!(text.contains(&format!("= compiled %{root}")), "{text}");
        assert!(text.contains(&format!("kept %{root} how=own")), "{text}");
        let whole = explain_under(TEST_INPUT_A, query, None, None, None);
        assert!(whole.contains("root=%1 why=cheapest"), "{whole}");
        assert!(!whole.contains("why=budgeted"), "{whole}");
    }
    explained_compiled(
        "a_core_nothing_starts_is_read_from_all",
        TEST_INPUT_A,
        r#"all where func { some func }"#,
        None,
    );
}

/// A lone label use, with words of its own or with none, is given its rows
/// after its tree's cores, read by id from its label (`step=given`).
#[test]
fn a_lone_label_use_is_given_its_rows_by_id_from_its_label() {
    for query in [
        r#"@x "e" or "M"; #x where func"#,
        r#"@x "e" or "M"; #x where not func"#,
        r#"label("x") "e" or "M"; use("x") where func"#,
    ] {
        let on = explain_under(crate::test_util::TEST_INPUT_B, query, None, None, None);
        assert!(on.contains("= read %2 step=given"), "{on}");
    }
    explained_compiled(
        "a_lone_label_use_is_given_its_rows_by_id_from_its_label",
        crate::test_util::TEST_INPUT_B,
        r#"@x "e" or "M"; #x where func"#,
        None,
    );
}

/// AN OPTIONAL STATEMENT IS READ FROM ITS NEIGHBOUR'S FINAL ROWS (unit O1b):
/// after its tree's cores, outward, each read issued `step=after:%n` for the
/// neighbour it is read from, under `optional statements:`.
#[test]
fn an_optional_statement_is_read_from_its_neighbours_final_rows() {
    for (query, reads) in [
        // An echo of a core of one, and one below it.
        (r#""a" { { } }"#, ["%2 step=after:%1", "%3 step=after:%2"]),
        // Above the core: the inner braces from `"a"`, the outer from them.
        (r#"{ { "a" } }"#, ["%2 step=after:%3", "%1 step=after:%2"]),
    ] {
        let on = explain_under(TEST_INPUT_A, query, None, None, None);
        assert!(on.contains("optional statements:\n"), "{on}");
        for read in reads {
            assert!(on.contains(&format!("= read {read} ")), "{read}\n{on}");
        }
    }
    explained_compiled(
        "an_optional_statement_is_read_from_its_neighbours_final_rows",
        TEST_INPUT_A,
        r#"{ { "a" } }"#,
        None,
    );
}

/// A CUT LABEL (`"lock"` has ten callers, the read cap is three) gives the
/// rows it has (units U4b, M3): more of them pass `func` than the probe cap
/// of three (the read stops at four), so the core's read reads them by the
/// label's rows, walked to as the statement's predicate (within the cap they would be bound by id, as a
/// test: `how=cutlabel`).  Either way every statement of the core is then a
/// lower bound, "at least N".
#[test]
fn a_core_with_a_cut_label_is_compiled_and_cut() {
    let query = r#"@res { "lock" }; mod("modx") { #res where func }"#;
    let text = explain_under(TEST_INPUT_ESCALATION, query, Some(3), None, None);
    assert!(text.contains("= read %4 step=given"), "{text}");
    assert!(text.contains("rows=4 unordered : cut"), "{text}");
    assert!(text.contains("= compiled %"), "{text}");
    assert!(text.contains("kept %4 how=walk"), "{text}");
    assert!(
        text.contains("kept %3 how=") && text.contains(": Set<Instance, cut>"),
        "{text}"
    );
    assert!(text.contains("at least"), "{text}");
}

/// A MATERIALISED SOURCE GIVES ITS LAYER'S ROWS (unit C3): a core with a
/// `search`, a `loc` or a `layer { }` and a named neighbour is compiled.  The
/// layer is made first (`materialise`); its rows are read under the
/// statement's own words before the tree is placed (`step=given`), then the
/// core's one read.
#[test]
fn a_core_with_a_materialised_source_is_compiled_from_its_layers_rows() {
    for (fixture, query) in [
        (
            crate::test_util::TEST_INPUT_SEARCH,
            r#"func("fn_basic") { search("foo") }"#,
        ),
        (
            crate::test_util::TEST_INPUT_SEARCH,
            r#"search("foo") { "fn_basic" }"#,
        ),
        (
            crate::test_util::VERB_TEST,
            r#""wrap_loc_target" { loc("main.c", 1) }"#,
        ),
        (
            crate::test_util::VERB_TEST,
            r#""foo" { has layer { ephemeral_instance(symbol_id=4, object_id=1, start=911, end=912, instance_type=1) } }"#,
        ),
    ] {
        let text = explain_under(fixture, query, None, None, None);
        assert!(text.contains("step=given"), "{text}");
        assert!(text.contains("= compiled %"), "{text}");
    }
    explained_compiled(
        "a_core_with_a_search_is_compiled_from_its_layers_rows",
        crate::test_util::TEST_INPUT_SEARCH,
        r#"func("fn_basic") { search("foo") }"#,
        None,
    );
}

/// A LAYER LARGER THAN A PROBE READS (`search("zqx")` matches 31 times in
/// `fn_many`; the read and probe caps are 2) is not bound as ids: its rows'
/// read before placement is cut, and the core's one read reads the layer's
/// rows by its layer.
#[test]
fn a_core_with_a_large_layer_reads_it_by_its_layer() {
    let query = r#"func("fn_many") { search("zqx") }"#;
    let text = explain_under(
        crate::test_util::TEST_INPUT_SEARCH,
        query,
        Some(2),
        None,
        None,
    );
    assert!(text.contains("= read %2 step=given"), "{text}");
    assert!(text.contains("= compiled %"), "{text}");
    assert!(!text.contains("kept %2 how=ids"), "{text}");
    explained_compiled(
        "a_core_with_a_large_layer_reads_it_by_its_layer",
        crate::test_util::TEST_INPUT_SEARCH,
        query,
        Some(2),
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
    let ir = IrPart::of_query(query, &root).expect("the query is not refused");
    let text = ir.render();
    assert_eq!(text, ir.render_with(Legend::Off));
    let with = ir.render_with(Legend::On);
    assert!(with.starts_with(&text), "{with}");
    the_legend_holds(&with);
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

/// A core with a label use: its IR says nothing of how it is read.
#[test]
fn the_ir_of_a_core_with_a_label_use() {
    ir_of(
        "the_ir_of_a_core_with_a_label_use",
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
            "== IR ==\n%1 = context `context project(\"test_project\")` line=1\n\
             %2 = statement `\"a\" { }` line=2 : Set<Instance>\n"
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
        None,
        &[
            (Sections::All, Legend::Off),
            (Sections::Ir, Legend::Off),
            (Sections::All, Legend::On),
        ],
    );
    let (all, ir) = (&texts[0], &texts[1]);
    // Its legend comes after the error, and names the tokens printed
    // before it.
    let legend = &texts[2];
    let at_legend = legend.find("\nlegend:\n").expect("the legend is printed");
    assert!(
        legend.find("\nerror:\n").is_some_and(|at| at < at_legend),
        "{legend}"
    );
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
/// placed, one per tree, in order.
#[test]
fn the_compiled_facts_hold_one_placement_per_tree_placed() {
    let query = "@x \"a\";\n@y \"b\";\n#x union #y { }";
    let (_, on) = crate::test_util::run_query_with_context(TEST_INPUT_A, query, None);
    let trees: Vec<usize> = on.compiled.placements.iter().map(|(t, _)| *t).collect();
    assert_eq!(trees, vec![0, 1, 2]);
    for (tree, placed) in &on.compiled.placements {
        assert!(
            placed.cores.iter().any(|c| c.tree == *tree),
            "tree {tree} has a core in its placement: {placed:?}"
        );
    }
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
        None,
        &[
            (Sections::All, Legend::Off),
            (Sections::Ir, Legend::Off),
            (Sections::All, Legend::On),
            (Sections::Ir, Legend::On),
        ],
    );
    let (all, ir) = (&texts[0], &texts[1]);
    assert!(all.starts_with("askl explain\n\nerror:\n     "), "{all}");
    assert!(all.contains("starts from nothing definite"), "{all}");
    assert_eq!(&format!("askl explain\n\n{ir}"), all);
    // It printed no token: asked for, its legend is nothing.
    assert_eq!(&texts[2], all);
    assert_eq!(&texts[3], ir);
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
    // The tokens of a run (the modes, the placement's, the compiled
    // core's, the probes', the reads', the answer's), and the keys that
    // carry only a run's facts.
    use crate::explain::vocab::{
        Branch, Cache, Driver, Flag, KeptHow, Key, Mode, Op, Path, RootWhy, Stage, Step, StopWhy,
        WalkKind,
    };
    let mut run_words: Vec<&str> = vec!["unread", "ms", "counted", "cap", "placement"];
    run_words.extend(Mode::ALL.iter().map(|t| t.word()));
    run_words.extend(RootWhy::ALL.iter().map(|t| t.word()));
    run_words.extend(
        Driver::ALL
            .iter()
            .map(|t| t.word())
            // `own` is the record's field, `materialised` an operand's
            // source: words of the IR too.
            .filter(|w| !["own", "materialised"].contains(w)),
    );
    run_words.extend(Stage::ALL.iter().map(|t| t.word()));
    run_words.extend(WalkKind::ALL.iter().map(|t| t.word()));
    run_words.extend(StopWhy::ALL.iter().map(|t| t.word()));
    run_words.extend(
        KeptHow::ALL
            .iter()
            .map(|t| t.word())
            .filter(|w| *w != "own"),
    );
    run_words.extend(Step::ALL.iter().map(|t| t.word()).filter(|w| *w != "own"));
    run_words.extend(Path::ALL.iter().map(|t| t.word()));
    run_words.extend(Branch::ALL.iter().map(|t| t.word()));
    run_words.extend(Cache::ALL.iter().map(|t| t.word()));
    run_words.extend(
        [
            Op::Read,
            Op::Populate,
            Op::Probe,
            Op::Compiled,
            Op::Kept,
            Op::Emptied,
            Op::Arm,
            Op::Test,
            Op::Ids,
            Op::Unplaced,
            Op::Stop,
            Op::Value,
            Op::Totals,
            Op::Edgecapped,
            Op::Request,
            Op::Slow,
        ]
        .iter()
        .map(|t| t.word()),
    );
    run_words.extend(
        [Flag::Fenced, Flag::Nolimit, Flag::Ordered, Flag::Unordered]
            .iter()
            .map(|t| t.word()),
    );
    run_words.extend(
        [
            Key::Root,
            Key::Rows,
            Key::Stage,
            Key::Driver,
            Key::Kind,
            Key::Budget,
            Key::Count,
            Key::Depth,
            Key::Tests,
            Key::How,
            Key::Along,
            Key::Per,
            Key::Total,
            Key::Receiver,
            Key::Neighbour,
            Key::Read,
            Key::Probe,
            Key::Target,
            Key::Extent,
            Key::Step,
            Key::Limit,
            Key::Took,
            Key::Instances,
            Key::Symbols,
            Key::References,
            Key::Edges,
            Key::Containment,
            Key::Statements,
            Key::Summed,
            Key::Unfinished,
            Key::For,
        ]
        .iter()
        .map(|t| t.word()),
    );
    for text in &texts {
        let ir = ir_block(text).expect("the IR is printed");
        // The query's own words (in backticks) are not the explanation's.
        let tokens: String = ir.split('`').step_by(2).collect::<Vec<_>>().join(" ");
        for word in tokens.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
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
            if line.contains(" = context `") {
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

/// THE LINE GRAMMAR, as a parser: `Err` names what does not fit.
///
/// ```text
/// line     := "askl explain" | "== IR ==" | "== execution ==" | heading
///           | value | plain | detail | entry | blank
/// heading  := label ":" (" " attr)*        -- label: lowercase words, a %n
/// value    := name " = " body               -- name: %n or Rn
/// plain    := body                          -- at the margin (a core, …)
/// detail   := 5 spaces body                 -- under the line above
/// entry    := 7 spaces body                 -- a context entry
/// body     := op subject* attr* [" : " type]   -- parts split by spaces
/// subject  := ref | quoted | word (one, right after the op)
/// attr     := word | "#" hex | word "=" atom ("," atom)*
/// atom     := ref | n | n "+" | n "/" n | ref "(" n ")" | word | Row
///           | word ":" ref | quoted | n "." ddd "ms" | "?" | size | size "/" n
/// size     := (n | [n] ".." n | n "..") ["~" n] | "~" n | "?"
/// type     := "Set<" Row [", " mode] ">" [" " n] | mode
/// word     := [a-z][a-z0-9_]* ("|" word)*
/// ```
///
/// The prose sections (`query:`, `warnings:`, `error:`) are not parsed: the
/// caller skips them.
fn parse_line(line: &str) -> Result<(), String> {
    if line.is_empty() || ["askl explain", "== IR ==", "== execution =="].contains(&line) {
        return Ok(());
    }
    let (indent, rest) = match line.find(|c: char| c != ' ') {
        Some(at) => line.split_at(at),
        None => return Err("a line of spaces".to_string()),
    };
    match indent.len() {
        0 => {}
        5 | 7 => return body(rest),
        n => return Err(format!("an indent of {n}")),
    }
    if let Some((name, rest)) = rest.split_once(" = ") {
        let digits = name
            .strip_prefix('%')
            .or_else(|| name.strip_prefix('R'))
            .or_else(|| name.strip_prefix('S'))
            .ok_or_else(|| format!("`{name}` is no value name"))?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("`{name}` is no value name"));
        }
        return body(rest);
    }
    if let Some((label, attrs)) = heading(rest) {
        for part in split_parts(attrs)? {
            attr(&part)?;
        }
        return label_ok(label);
    }
    body(rest)
}

/// A heading's label and what follows its colon, if `line` is a heading: a
/// colon ends its label, and the label holds no `=` and no backtick.
fn heading(line: &str) -> Option<(&str, &str)> {
    let (label, rest) = line.split_once(':')?;
    if label.contains(['=', '`']) || !(rest.is_empty() || rest.starts_with(' ')) {
        return None;
    }
    Some((label, rest.trim_start()))
}

fn label_ok(label: &str) -> Result<(), String> {
    for part in label.split(' ') {
        // A number counts what the heading heads (`round 2:`, unit G1a).
        if !(is_word(part) || is_ref(part) || is_number(part)) {
            return Err(format!("heading `{label}`: `{part}`"));
        }
    }
    Ok(())
}

/// A line's parts, split at spaces outside backticks (a run of spaces is one
/// split: the record's fields are padded).
fn split_parts(text: &str) -> Result<Vec<String>, String> {
    let mut parts = Vec::new();
    let mut part = String::new();
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '`' => {
                quoted = !quoted;
                part.push(c);
            }
            ' ' if !quoted => {
                if !part.is_empty() {
                    parts.push(std::mem::take(&mut part));
                }
            }
            _ => part.push(c),
        }
    }
    if quoted {
        return Err(format!("an open backtick in `{text}`"));
    }
    if !part.is_empty() {
        parts.push(part);
    }
    Ok(parts)
}

/// The text before the type, and the type: split at the last ` : ` outside
/// backticks.
fn split_type(text: &str) -> (&str, Option<&str>) {
    let mut quoted = false;
    let mut at = None;
    for (i, c) in text.char_indices() {
        if c == '`' {
            quoted = !quoted;
        } else if !quoted && text[i..].starts_with(" : ") {
            at = Some(i);
        }
    }
    match at {
        Some(i) => (&text[..i], Some(&text[i + 3..])),
        None => (text, None),
    }
}

fn body(text: &str) -> Result<(), String> {
    let (head, ty) = split_type(text);
    if let Some(ty) = ty {
        type_ok(ty)?;
    }
    let parts = split_parts(head)?;
    let mut parts = parts.iter();
    let op = parts.next().ok_or("no operation")?;
    if !is_word(op) || op.contains('|') {
        return Err(format!("operation `{op}`"));
    }
    let mut parts = parts.peekable();
    // The subject: refs, quoted text, or one word.
    let mut subject = false;
    while let Some(part) = parts.peek() {
        if is_ref(part) || is_quoted(part) {
            parts.next();
            subject = true;
        } else {
            break;
        }
    }
    if !subject {
        if let Some(part) = parts.peek() {
            if is_word(part) {
                parts.next();
            }
        }
    }
    for part in parts {
        attr(part).map_err(|e| format!("{e} in `{text}`"))?;
    }
    Ok(())
}

fn attr(part: &str) -> Result<(), String> {
    if is_word(part) {
        return Ok(());
    }
    if let Some(hex) = part.strip_prefix('#') {
        if !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(());
        }
    }
    let Some((key, value)) = part.split_once('=') else {
        return Err(format!("attribute `{part}`"));
    };
    if !is_word(key) || key.contains('|') {
        return Err(format!("key `{key}`"));
    }
    if is_quoted(value) {
        return Ok(());
    }
    for atom in value.split(',') {
        if !is_atom(atom) {
            return Err(format!("value `{atom}` of `{key}`"));
        }
    }
    Ok(())
}

fn is_number(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn is_ref(s: &str) -> bool {
    s.strip_prefix('%').is_some_and(is_number)
}

fn is_quoted(s: &str) -> bool {
    s.len() >= 2 && s.starts_with('`') && s.ends_with('`')
}

fn is_word(s: &str) -> bool {
    !s.is_empty()
        && s.split('|').all(|w| {
            let mut chars = w.chars();
            chars.next().is_some_and(|c| c.is_ascii_lowercase())
                && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
}

fn is_atom(s: &str) -> bool {
    const ROWS: [&str; 4] = ["Symbol", "Instance", "Object", "Reference"];
    if s == "?" || is_ref(s) || is_number(s) || is_word(s) || is_quoted(s) || ROWS.contains(&s) {
        return true;
    }
    if let Some(n) = s.strip_suffix('+') {
        return is_number(n);
    }
    if let Some((a, b)) = s.split_once('/') {
        return (is_number(a) || a.strip_suffix('+').is_some_and(is_number) || is_size(a))
            && is_number(b);
    }
    if is_size(s) {
        return true;
    }
    if let Some(time) = s.strip_suffix("ms") {
        return time
            .split_once('.')
            .is_some_and(|(ms, us)| is_number(ms) && us.len() == 3 && is_number(us));
    }
    if let Some((r, n)) = s.split_once('(') {
        return is_ref(r) && n.strip_suffix(')').is_some_and(is_number);
    }
    if let Some((w, r)) = s.split_once(':') {
        // A step names a value (`probe:%8`) or a stage read (`stage:S1`).
        return is_word(w) && (is_ref(r) || r.strip_prefix('S').is_some_and(is_number));
    }
    false
}

/// An estimate's size (unit E6): `n`, `l..h`, `..h`, `l..`, each with a
/// guess `~g` after it, `~g` alone, or `?`.
fn is_size(s: &str) -> bool {
    let (known, guess) = match s.split_once('~') {
        Some((known, g)) => (known, Some(g)),
        None => (s, None),
    };
    if guess.is_some_and(|g| !is_number(g)) {
        return false;
    }
    let known_ok = match known.split_once("..") {
        Some((lo, hi)) => {
            (lo.is_empty() || is_number(lo))
                && (hi.is_empty() || is_number(hi))
                && !(lo.is_empty() && hi.is_empty())
        }
        None => is_number(known) || (known.is_empty() && guess.is_some()) || known == "?",
    };
    known_ok && !(known == "?" && guess.is_some())
}

fn type_ok(ty: &str) -> Result<(), String> {
    let mode = |m: &str| ["whole", "cut", "runtime"].contains(&m);
    if mode(ty) {
        return Ok(());
    }
    let bad = || format!("type `{ty}`");
    let rest = ty.strip_prefix("Set<").ok_or_else(bad)?;
    let (inside, after) = rest.split_once('>').ok_or_else(bad)?;
    let (row, m) = match inside.split_once(", ") {
        Some((row, m)) => (row, Some(m)),
        None => (inside, None),
    };
    if !["Symbol", "Instance", "Object", "Reference"].contains(&row) || m.is_some_and(|m| !mode(m))
    {
        return Err(bad());
    }
    match after.strip_prefix(' ') {
        None if after.is_empty() => Ok(()),
        Some(n) if is_number(n) && m.is_some() => Ok(()),
        _ => Err(bad()),
    }
}

/// Every line of `text` but those of its prose sections (`query:`,
/// `warnings:`, `error:`), each with its number, up to its legend (whose
/// lines are [`legend_lines`]).
fn token_lines(text: &str) -> Vec<(usize, &str)> {
    let mut lines = Vec::new();
    let mut prose = false;
    for (at, line) in text.lines().enumerate() {
        if line == "legend:" {
            break;
        }
        if ["query:", "warnings:", "error:"].contains(&line) {
            prose = true;
            continue;
        }
        if prose && (line.is_empty() || line.starts_with(' ')) {
            continue;
        }
        prose = false;
        lines.push((at + 1, line));
    }
    lines
}

/// THE ONE LINE SHAPE: every line of every snapshot, both blocks, parses,
/// but the prose sections (the query, the warnings, the error).
#[test]
fn every_line_parses() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("explain");
    let mut bad = Vec::new();
    let mut files = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("explain") {
            continue;
        }
        files += 1;
        let text = std::fs::read_to_string(&path).unwrap();
        for (at, line) in token_lines(&text) {
            if let Err(e) = parse_line(line) {
                bad.push(format!(
                    "{}:{at}: {e}\n    {line}",
                    path.file_name().unwrap().to_string_lossy()
                ));
            }
        }
        for (at, line) in legend_lines(&text) {
            if let Err(e) = legend_line(line) {
                bad.push(format!(
                    "{}:{at}: {e}\n    {line}",
                    path.file_name().unwrap().to_string_lossy()
                ));
            }
        }
    }
    assert!(files >= 30, "only {files} snapshots");
    assert!(
        bad.is_empty(),
        "{} lines do not parse:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// The parser refuses what the grammar does not hold: prose, commas
/// between phrases, a value in parentheses, an arrow.
#[test]
fn the_line_parser_refuses_prose() {
    for line in [
        "%4 = condition %3 in %2: has or refs : Set<Instance>, visits Reference",
        "core %1 %2, lines %3",
        "R1 = read of %1: its own words : whole",
        "%7 = probe of %1, attempt 1, round 0: own words -> resolved : Set<Instance, whole> 1",
        "     relates  nothing (top level)",
        "     test %2, depth 1",
        "R1 = read %1 driver=own work=../500000 : whole",
        "R1 = read %1 driver=own kept=?~3 : whole",
        "R1 = read %1 driver=own kept=1..2..3 : whole",
    ] {
        assert!(parse_line(line).is_err(), "parsed: {line}");
    }
    for line in [
        "%4 = condition %3 in=%2 edge=has|refs visits=Reference,Instance : Set<Instance>",
        "core %1 %2 lines=%3",
        "R1 = read %1 driver=own : whole",
        "     relates  calls line=1 carried",
        "       project `project(\"x\")` line=1",
        "start of %1:",
        "limits: read=1000 probe=1000 edge=0",
        "%9 = read %1 step=probe:%8 cached_read plain #ae555f65db1549f2 limit=1001 rows=1 took=0.412ms : whole",
        "core %1 %2 root=%1 why=cheapest rows=150",
        "R3 = read %5 driver=walk from=%3 work=10/30000,0/12 kept=? known=measured,guess actual=1 : whole",
        "R2 = read %4 driver=walk from=%1 work=~8/500000,30001../30000 kept=..9 known=guess,bound actual=5 : runtime",
    ] {
        assert_eq!(parse_line(line), Ok(()), "{line}");
    }
}

/// A condition whose edge has a role word, or the word `refs` written, says
/// the relationship words its test admits, not a dump of the test.
#[test]
fn a_condition_with_a_role_word_prints_its_words() {
    for (query, edge) in [
        (r#""main" { calls "a" }"#, "edge=calls "),
        (r#""main" { refs "a" }"#, "edge=refs "),
        (r#""main" { calls or holds "a" }"#, "edge=calls|holds "),
        (r#""main" { "a" }"#, "edge=has|refs|declares|holds "),
    ] {
        let ir = fresh_ir(query).expect("not refused");
        let condition = ir
            .lines()
            .find(|l| l.contains(" = condition "))
            .unwrap_or_else(|| panic!("no condition:\n{ir}"));
        assert!(condition.contains(edge), "`{query}`: {condition}");
        assert!(!ir.contains("RefTest"), "`{query}`:\n{ir}");
        assert!(!ir.contains('{') || !condition.contains('{'), "{condition}");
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
            if line.contains(" = context `") {
                let n = current.unwrap();
                trees.insert(n, n);
            }
        } else if let (Some(n), Some(parent)) = (current, line.strip_prefix("     in       ")) {
            let tree = match parent {
                "top" => n,
                p => trees[&number(p).expect("a statement number")],
            };
            trees.insert(n, tree);
        }
    }
    trees
}

/// The execution is printed in the order the engine ran it: the reads
/// before the query (the root layers), then each tree in the order written,
/// answered whole before the next starts (unit C5): its start (its
/// materialisation, wave 0, the count reads, the placement, the own
/// reads), then what finishes it (the compiled reads); then the
/// final values, the reads after every statement,
/// and the answer.  Each probe and each read stands under the tree of the
/// statement it is for.
#[test]
fn the_execution_is_printed_in_the_order_it_ran() {
    let text = explain(
        TEST_INPUT_A,
        "@x \"a\" { };\n@y \"b\";\n#x union #y { }",
        None,
    );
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
        "own reads:" => Some((0, 4)),
        "compiled:" => Some((1, 0)),
        _ => None,
    };
    let number = |s: &str| s.trim_start_matches('%').parse::<usize>().unwrap();
    // (rank of the top heading, tree, start 1 or what finishes it 2), and under it
    // the last sub-heading.
    let mut tops: Vec<(usize, usize, usize)> = Vec::new();
    let mut sub: Option<(usize, usize)> = None;
    for line in execution.lines() {
        let top = match line {
            "preparation:" => Some((0, 0, 0)),
            "results:" => Some((3, 0, 0)),
            "after the statements:" => Some((4, 0, 0)),
            "answer:" => Some((5, 0, 0)),
            "time:" => Some((6, 0, 0)),
            _ => {
                if let Some(t) = line
                    .strip_prefix("start of ")
                    .and_then(|r| r.strip_suffix(':'))
                {
                    Some((1, number(t), 1))
                } else {
                    line.strip_prefix("reads of ")
                        .and_then(|r| r.strip_suffix(':'))
                        .map(|t| (1, number(t), 2))
                }
            }
        };
        if let Some(top) = top {
            tops.push(top);
            sub = None;
            continue;
        }
        if let Some(rank) = sub_rank(line) {
            let (_, tree, kind) = *tops.last().expect("a sub-heading under a heading");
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
        // (A placed read, `Rk = read %v`, is the placement's, not a
        // statement's read.)
        let for_statement = Some(line)
            .filter(|l| l.starts_with('%'))
            .and_then(|l| {
                l.split_once(" = probe %")
                    .or_else(|| l.split_once(" = read %"))
            })
            .map(|(_, rest)| number(rest.split(' ').next().unwrap()));
        if let Some(statement) = for_statement {
            let (rank, tree, _) = *tops.last().unwrap();
            assert!(rank == 1, "{line} is under no tree:\n{text}");
            assert_eq!(
                trees[&statement], tree,
                "{line} under the wrong tree:\n{text}"
            );
        }
    }
    let starts: Vec<usize> = tops
        .iter()
        .filter(|t| t.0 == 1 && t.2 == 1)
        .map(|t| t.1)
        .collect();
    assert_eq!(starts.len(), 3, "{text}");
    // The first tree is finished before the second starts.
    assert!(
        tops.contains(&(1, starts[0], 2)),
        "the first tree is finished:\n{text}"
    );
    let mut sorted = tops.clone();
    sorted.sort();
    assert_eq!(
        tops, sorted,
        "the headings out of the engine's order:\n{text}"
    );
    assert_eq!(tops.first(), Some(&(0, 0, 0)), "{text}");
    assert_eq!(tops.last(), Some(&(5, 0, 0)), "{text}");
}

/// THE LEGEND'S LINE, as a parser: its group, its token and its meaning.
///
/// ```text
/// legend   := "legend:" (NL entry)*          -- the last section
/// entry    := 5 spaces group " "+ token " "+ meaning
/// group    := op | field | role | entry | key | word | mode
/// token    := word                           -- op, field, role, entry, word, mode
///           | key "=" [word]                 -- key: the key alone, or a word after it
/// meaning  := text                           -- prose
/// ```
fn legend_line(line: &str) -> Result<(String, String, String), String> {
    const GROUPS: [&str; 7] = ["op", "field", "role", "entry", "key", "word", "mode"];
    let rest = line
        .strip_prefix("     ")
        .filter(|r| !r.starts_with(' '))
        .ok_or("a legend line is indented five spaces")?;
    let (group, rest) = rest.split_once(' ').ok_or("no token")?;
    if !GROUPS.contains(&group) {
        return Err(format!("group `{group}`"));
    }
    let (token, meaning) = rest.trim_start().split_once(' ').ok_or("no meaning")?;
    let meaning = meaning.trim_start();
    if meaning.is_empty() {
        return Err(format!("`{token}` means nothing"));
    }
    let one = |w: &str| is_word(w) && !w.contains('|');
    let fits = match (group, token.split_once('=')) {
        ("key", Some((key, word))) => one(key) && (word.is_empty() || one(word)),
        (_, None) => one(token),
        _ => false,
    };
    if !fits {
        return Err(format!("token `{token}` of group `{group}`"));
    }
    Ok((group.to_string(), token.to_string(), meaning.to_string()))
}

/// The lines of `text`'s legend, each with its number: every line after the
/// `legend:` heading.
fn legend_lines(text: &str) -> Vec<(usize, &str)> {
    text.lines()
        .enumerate()
        .skip_while(|(_, l)| *l != "legend:")
        .skip(1)
        .map(|(at, l)| (at + 1, l))
        .collect()
}

/// The tokens `text` printed, each with the legend group it stands in, read
/// off its token lines by position ([`token_lines`]; the line grammar of
/// [`parse_line`]): the operation (a record's field under a statement, a
/// context entry's kind at seven spaces), the role after `role`, a bare word
/// (a flag, a path, a cache branch or outcome), a key (`k=`) and the word
/// after it (`k=w`; a flag after a key, `root=none`, is the flag), the mode
/// in the type; a relationship word, `has` of `has|refs`, a bare word too
/// (unit N12), and every word of `edge=` and of `relates` is one, whatever
/// it is spelled.  The query's words are not tokens: what is quoted, the row
/// types, numbers and value names.
fn printed_tokens(text: &str) -> std::collections::BTreeSet<(String, String)> {
    use crate::explain::vocab::Flag;
    let relationship = |w: &str| {
        w.split('|')
            .all(|w| crate::relationship::Word::ALL.iter().any(|r| r.text() == w))
    };
    let flag = |w: &str| Flag::ALL.iter().any(|f| f.word() == w);
    let mut tokens = std::collections::BTreeSet::new();
    let mut add = |group: &str, token: String| {
        tokens.insert((group.to_string(), token));
    };
    let words = |w: &str, add: &mut dyn FnMut(&str, String)| {
        for word in w.split('|') {
            add("word", word.to_string());
        }
    };
    let attr_tokens = |part: &str, add: &mut dyn FnMut(&str, String)| {
        if let Some((key, value)) = part.split_once('=') {
            add("key", format!("{key}="));
            if is_quoted(value) {
                return;
            }
            // A condition's edge is relationship words, by its place.
            if key == "edge" && is_word(value) {
                words(value, add);
                return;
            }
            for atom in value.split(',') {
                let word = atom.split_once(':').map_or(atom, |(w, _)| w);
                if relationship(word) {
                    words(word, add);
                    continue;
                }
                if !is_word(word) {
                    continue;
                }
                if flag(word) {
                    add("word", word.to_string());
                } else {
                    add("key", format!("{key}={word}"));
                }
            }
        } else if relationship(part) {
            words(part, add);
        } else if is_word(part) {
            add("word", part.to_string());
        }
    };
    let mut in_record = false;
    for (_, line) in token_lines(text) {
        if line.is_empty() || ["askl explain", "== IR ==", "== execution =="].contains(&line) {
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        let rest = &line[indent..];
        let (body, op_group) = match indent {
            0 => {
                in_record = false;
                let named = rest.split_once(" = ").filter(|(name, _)| {
                    name.strip_prefix('%')
                        .or_else(|| name.strip_prefix('R'))
                        .or_else(|| name.strip_prefix('S'))
                        .is_some_and(is_number)
                });
                if let Some((_, body)) = named {
                    in_record = body.starts_with("statement ");
                    (body, "op")
                } else if let Some((_, attrs)) = heading(rest) {
                    for part in split_parts(attrs).unwrap() {
                        attr_tokens(&part, &mut add);
                    }
                    continue;
                } else {
                    (rest, "op")
                }
            }
            5 if in_record => (rest, "field"),
            5 => (rest, "op"),
            _ => (rest, "entry"),
        };
        let (head, ty) = split_type(body);
        if let Some(ty) = ty {
            let mode = ty
                .strip_prefix("Set<")
                .and_then(|t| t.split_once('>'))
                .and_then(|(inside, _)| inside.split_once(", "))
                .map_or(ty, |(_, mode)| mode);
            if is_word(mode) {
                add("mode", mode.to_string());
            }
        }
        let parts = split_parts(head).unwrap();
        let mut parts = parts.iter().peekable();
        let op = parts.next().expect("an operation");
        add(op_group, op.clone());
        let mut subject = false;
        while let Some(part) = parts.peek() {
            if is_ref(part) || is_quoted(part) {
                parts.next();
                subject = true;
            } else {
                break;
            }
        }
        if !subject {
            if let Some(part) = parts.peek() {
                if is_word(part) {
                    let word = parts.next().unwrap();
                    if op_group == "field" && op == "role" {
                        add("role", word.clone());
                    } else if op_group == "field" && op == "relates" {
                        // A statement's relationship is relationship words
                        // (or `none`), by its place.
                        words(word, &mut add);
                    } else if op_group == "op" && op == "arm" {
                        // The relation an arm walks (`refs`, `has`), which
                        // the operation's own meaning names.
                    } else if relationship(word) {
                        words(word, &mut add);
                    } else {
                        add("word", word.clone());
                    }
                }
            }
        }
        for part in parts {
            attr_tokens(part, &mut add);
        }
    }
    tokens
}

/// An edge is read off its line by position: every word of `edge=` and of a
/// record's `relates` is a word of its own, in the group `word`, whatever
/// it is spelled -- so a word the legend lacks (`unstated`, which no
/// relationship word asks for) is a printed token the legend's law sees.
#[test]
fn the_words_of_an_edge_are_tokens_by_their_place() {
    let condition =
        "%3 = condition %2 in=%1 edge=calls|unstated visits=Reference : Set<Instance>\n";
    let record =
        "%2 = statement `\"x\"` line=1 : Set<Instance>\n     relates  calls|unstated line=1\n";
    for text in [condition, record] {
        let printed = printed_tokens(text);
        for word in ["calls", "unstated"] {
            assert!(
                printed.contains(&("word".to_string(), word.to_string())),
                "`{word}` is no word token of {text}: {printed:?}"
            );
        }
        assert!(
            printed.iter().all(|(_, token)| !token.contains('|')),
            "{text}: {printed:?}"
        );
    }
}

/// THE LEGEND'S LAW, for one explanation printed with its legend: its
/// legend names every token its token lines print and no other, once each,
/// in the legend's order (by group, then by token), each line as the full
/// legend has it; an explanation that printed no token has no legend.
fn the_legend_holds(text: &str) {
    let (explanation, legend) = match text.rfind("\nlegend:\n") {
        Some(at) => (&text[..at + 1], Some(&text[at + "\nlegend:\n".len()..])),
        None => (text, None),
    };
    let printed = printed_tokens(explanation);
    let Some(legend) = legend else {
        assert!(
            printed.is_empty(),
            "tokens printed and no legend: {printed:?}\n{text}"
        );
        return;
    };
    let full = full_legend();
    let full: std::collections::BTreeSet<&str> = full.lines().skip(1).collect();
    let order = ["op", "field", "role", "entry", "key", "word", "mode"];
    let mut named = std::collections::BTreeSet::new();
    let mut ranks = Vec::new();
    for line in legend.lines() {
        let (group, token, _) = legend_line(line).unwrap_or_else(|e| panic!("{e}: {line}"));
        assert!(full.contains(line), "not a line of the full legend: {line}");
        ranks.push((order.iter().position(|g| *g == group), token.clone()));
        assert!(named.insert((group, token)), "named twice: {line}");
    }
    let mut sorted = ranks.clone();
    sorted.sort();
    assert_eq!(ranks, sorted, "the legend is out of order:\n{legend}");
    let missing: Vec<_> = printed.difference(&named).collect();
    let extra: Vec<_> = named.difference(&printed).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "printed and not in the legend: {missing:?}\nin the legend and not printed: {extra:?}\n{text}"
    );
}

/// THE LEGEND'S LAW for every snapshot query: the query of every snapshot
/// that prints one, explained on every test fixture (the law holds whatever
/// the run found, a failure included), with its legend under both
/// sections.  The runs of the snapshot tests themselves, with their caps
/// and budgets, are held to it as they run ([`explain_in`], [`ir_of`]).
#[test]
fn the_legend_names_every_printed_token_and_no_other() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("explain");
    let mut queries = Vec::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("explain") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        if let Some(query) = snapshot_query(&text) {
            queries.push(query);
        }
    }
    queries.sort();
    queries.dedup();
    assert!(queries.len() >= 20, "only {} queries", queries.len());
    for query in &queries {
        for fixture in [
            TEST_INPUT_A,
            TEST_INPUT_ESCALATION,
            TEST_INPUT_MODULES,
            crate::test_util::VERB_TEST,
        ] {
            for text in explain_in(
                fixture,
                query,
                None,
                None,
                None,
                &[(Sections::All, Legend::On), (Sections::Ir, Legend::On)],
            ) {
                the_legend_holds(&text);
            }
        }
    }
}

/// THE FULL LEGEND: every token of every family with its meaning, in the
/// legend's format, kept as `askld/explain/legend.txt` (the docs' vocabulary
/// is copied from it); re-recorded with `ASKL_EXPLAIN=record` as the
/// snapshots are.
#[test]
fn the_full_legend_is_the_golden_file() {
    let text = full_legend();
    assert!(text.starts_with("legend:\n"), "{text}");
    let mut named = std::collections::BTreeSet::new();
    for line in text.lines().skip(1) {
        let (group, token, _) = legend_line(line).unwrap_or_else(|e| panic!("{e}: {line}"));
        assert!(named.insert((group, token)), "named twice: {line}");
    }
    for (family, tokens) in crate::explain::vocab::families() {
        for (word, meaning) in tokens {
            assert!(
                text.lines().any(|l| {
                    let token = l.split_whitespace().nth(1).unwrap_or("");
                    (token == word
                        || token.strip_suffix('=') == Some(word)
                        || token.split_once('=').map(|(_, w)| w) == Some(word))
                        && l.ends_with(meaning)
                }),
                "{family}: `{word}` is not in the full legend"
            );
        }
    }
    golden(
        &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("explain")
            .join("legend.txt"),
        &text,
        "the_full_legend_is_the_golden_file",
    );
}

/// An explanation with its legend (`legend=true`): the explanation, then
/// the tokens it printed, each with its meaning.
#[test]
fn an_explanation_ends_with_its_legend() {
    let query = r#"mod("modx") { some { "lock" } }"#;
    let run = || {
        explain_in(
            TEST_INPUT_ESCALATION,
            query,
            Some(5),
            None,
            None,
            &[(Sections::All, Legend::On)],
        )
        .remove(0)
    };
    let first = run();
    assert_eq!(first, run(), "two runs of `{query}` explain differently");
    assert!(first.contains("\n\nlegend:\n     op    "), "{first}");
    snapshot("an_explanation_ends_with_its_legend", &first);
}

/// `legend=` is `true` or `false` (absent: `false`); any other value is
/// refused with both named.
#[test]
fn legend_is_true_or_false() {
    assert_eq!(Legend::from_name(None), Ok(Legend::Off));
    assert_eq!(Legend::from_name(Some("false")), Ok(Legend::Off));
    assert_eq!(Legend::from_name(Some("true")), Ok(Legend::On));
    for other in ["yes", "1", "TRUE", ""] {
        assert_eq!(
            Legend::from_name(Some(other)),
            Err(format!(
                "unknown legend '{other}'; expected 'true' or 'false'"
            ))
        );
    }
}

// ---- Unit N8: the record lists what holds for the statement, not what its
// own terms replaced. ----

/// The `context` entries of the IR record of the statement printed as
/// `` statement `{text}` `` in `query`'s IR from a fresh parse, each
/// without its indent; empty for `context none`.
fn context_entries(query: &str, text: &str) -> Vec<String> {
    let ir = fresh_ir(query).expect("the query is not refused");
    let head = format!(" = statement `{text}` ");
    let mut lines = ir.lines().skip_while(|l| !l.contains(&head));
    assert!(
        lines.next().is_some(),
        "`{query}` has a statement `{text}`:\n{ir}"
    );
    let mut lines = lines.skip_while(|l| !l.trim_start().starts_with("context"));
    let field = lines.next().expect("a record has a context field");
    if field.trim() == "context  none" {
        return Vec::new();
    }
    lines
        .take_while(|l| l.starts_with("       "))
        .map(|l| l.trim().to_string())
        .collect()
}

#[test]
fn a_type_replaced_by_a_type_is_not_listed() {
    let q = r#""x" { context func; data "y" }"#;
    assert_eq!(context_entries(q, r#"data "y""#), Vec::<String>::new());
    // The line's own statement is no statement of the block.
    let q = r#""x" { context func; "z"; data "y" }"#;
    assert_eq!(context_entries(q, r#""z""#), ["type `func` line=1"]);
}

#[test]
fn a_project_replaced_by_a_project_is_not_listed() {
    let q = r#""x" { context project("a"); project("b") "y" }"#;
    assert_eq!(
        context_entries(q, r#"project("b") "y""#),
        Vec::<String>::new()
    );
}

/// A name branch beside a type writes the type (`Verb::writes`) without
/// holding it: the statement is read without the line's type, and the
/// record says so.
#[test]
fn a_name_branch_that_writes_the_type_replaces_it() {
    let q = r#""x" { context func; "y" or data }"#;
    assert_eq!(context_entries(q, r#""y" or data"#), Vec::<String>::new());
    let q = r#""vfs_read" { context func; data or macro }"#;
    assert_eq!(context_entries(q, "data or macro"), Vec::<String>::new());
}

#[test]
fn any_type_replaces_the_type() {
    let q = r#""x" { context func; any(type) "y" }"#;
    assert_eq!(context_entries(q, r#"any(type) "y""#), Vec::<String>::new());
    // On a `context` line it is the setting of the type for the block.
    let q = r#""x" { context any(type); "y" }"#;
    assert_eq!(context_entries(q, r#""y""#), ["type `any(type)` line=1"]);
}

/// A statement's own relationship word replaces the line's for it: its
/// record does not list the line's, its `relates` names its own.
#[test]
fn a_relationship_word_replaces_the_lines_relationship() {
    let q = r#""x" { context has; refs "y" { "z" } }"#;
    assert_eq!(
        context_entries(q, r#"refs "y" { … }"#),
        Vec::<String>::new()
    );
    assert_eq!(context_entries(q, r#""z""#), ["relationship `has` line=1"]);
}

#[test]
fn a_setting_not_replaced_stays_listed() {
    let q = r#""x" { context func project("a"); project("b") "y" }"#;
    assert_eq!(
        context_entries(q, r#"project("b") "y""#),
        ["type `func` line=1"]
    );
    let q = r#""x" { context func hide("a"); data "y" }"#;
    assert_eq!(
        context_entries(q, r#"data "y""#),
        [r#"hidden `hide("a")` line=1"#]
    );
}

#[test]
fn a_nearer_context_line_replaces_a_farther_one() {
    let q = r#""x" { context func; "y" { context data; "z" } }"#;
    assert_eq!(context_entries(q, r#""z""#), ["type `data` line=1"]);
    assert_eq!(context_entries(q, r#""y" { … }"#), ["type `func` line=1"]);
}

/// A limit holds while it sets a field no nearer term sets; a nesting
/// marker while no nearer one replaces it.
#[test]
fn a_limit_or_a_nesting_replaced_is_not_listed() {
    let q = r#""x" { context limits(symbols=5); limits(symbols=3) "y" }"#;
    assert_eq!(
        context_entries(q, r#"limits(symbols=3) "y""#),
        Vec::<String>::new()
    );
    let q = r#""x" { context limits(symbols=5, listing=9); limits(symbols=3) "y" }"#;
    assert_eq!(
        context_entries(q, r#"limits(symbols=3) "y""#),
        ["limits `limits(symbols=5, listing=9)` line=1"]
    );
    let q = r#""x" { context nested; unnest "y" }"#;
    assert_eq!(context_entries(q, r#"unnest "y""#), Vec::<String>::new());
    let q = r#""x" { context nested; "y" }"#;
    assert_eq!(context_entries(q, r#""y""#), ["nesting `nested` line=1"]);
}

/// A `no` child (unit NO1): its record says `no` and why it is required,
/// its line is an antijoin on its parent, and (unit NO2) the compiled read
/// of its parent prints the antijoin it tested.
#[test]
fn a_no_child_is_explained_as_an_antijoin() {
    let text = explain(
        crate::test_util::TEST_INPUT_ADVERSARIAL_CASES,
        r#""vfs_read" { no "kfree" }"#,
        None,
    );
    let ir = ir_block(&text).unwrap_or_else(|| panic!("the IR is printed:\n{text}"));
    assert!(
        ir.lines()
            .any(|l| l.starts_with("%3 = antijoin %2 in=%1 ")
                && l.ends_with(" bodies : Set<Instance>")),
        "{ir}"
    );
    assert!(!ir.contains("= condition"), "{ir}");
    assert!(ir.lines().any(|l| l.trim() == "no"), "{ir}");
    // Since NO2 the engine runs it: the antijoin is a test of its parent's
    // compiled read, printed under it.
    assert!(
        text.lines()
            .any(|l| l.trim() == "antijoin %2 in=%1 how=ids"),
        "{text}"
    );
    // A `no` statement that names nothing is required by its word: it
    // starts its own component.
    let text = explain(
        crate::test_util::TEST_INPUT_ADVERSARIAL_CASES,
        r#""vfs_read" { no func }"#,
        None,
    );
    let ir = ir_block(&text).unwrap_or_else(|| panic!("the IR is printed:\n{text}"));
    assert!(ir.contains("role     required why=no"), "{ir}");
}

/// A set step (unit ST1a): one instruction per word, over the operands of
/// its statement (or an earlier step of it), saying what `minus` and
/// `intersect` compare a row by; the engine's refusal (until ST1b) is
/// printed after the IR.
#[test]
fn a_set_step_is_explained_over_its_operands() {
    let ir = |query: &str| {
        let text = explain(crate::test_util::TEST_INPUT_ADVERSARIAL_CASES, query, None);
        ir_block(&text)
            .unwrap_or_else(|| panic!("the IR is printed:\n{text}"))
            .to_string()
    };
    let text = ir(r#"@a "vfs_read"; @b "vfs_write"; #a minus instances(#b)"#);
    assert!(
        text.lines()
            .any(|l| l == "%6 = minus %4 %5 by=rows : Set<Instance>"),
        "{text}"
    );
    let text = ir(r#"@a "vfs_read"; @b "vfs_write"; (#a intersect #b) union #a"#);
    assert!(
        text.lines()
            .any(|l| l == "%7 = intersect %4 %5 by=symbols : Set<Instance>"),
        "{text}"
    );
    assert!(
        text.lines()
            .any(|l| l == "%8 = union %7 %6 : Set<Instance>"),
        "{text}"
    );
}

/// A line whose relationship expression is decided on the pair (unit PA1)
/// prints the expression as written and its class in place of `edge=`; its
/// statement's record quotes the expression; a two-table expression runs
/// (unit TT1).
#[test]
fn a_pair_expression_is_explained_on_its_line() {
    let text = explain(
        crate::test_util::TEST_INPUT_ADVERSARIAL_CASES,
        r#""x" { some refs and not calls func ; has and not refs }"#,
        None,
    );
    let ir = ir_block(&text).unwrap_or_else(|| panic!("the IR is printed:\n{text}"));
    assert!(
        ir.lines()
            .any(|l| l.contains("pair=`refs and not calls` class=group")),
        "{ir}"
    );
    assert!(
        text.contains("relates  `refs and not calls`"),
        "the record quotes the expression:\n{text}"
    );
    assert!(!text.contains("is not supported yet"), "{text}");
    let text = explain(
        crate::test_util::TEST_INPUT_ADVERSARIAL_CASES,
        r#"file("/fs/read_write.c") { some has and not refs func }"#,
        None,
    );
    let ir = ir_block(&text).unwrap_or_else(|| panic!("the IR is printed:\n{text}"));
    assert!(
        ir.lines()
            .any(|l| l.contains("pair=`has and not refs` class=twotable")),
        "{ir}"
    );
}

/// A LINE DECIDED ON THE PAIR IS READ GROUPED (unit PA2): the compiled read
/// prints, under the core, what its grouped read decided: how many pairs the
/// expression is true, unknown and false of.  Fixture R: `x` calls t1 and
/// t4 (t4 also with no role), names t2 with no role, writes t3: the lines
/// of `x` to its child's symbols are read (unit TT1: both ends in hand, the
/// lines to the child's symbols), so `refs and not calls` is true of t3,
/// unknown of t2, false of t1; the line keeps t3.
#[test]
fn a_line_decided_on_the_pair_is_read_grouped() {
    let text = explain(
        crate::test_util::TEST_INPUT_ADVERSARIAL_CASES,
        r#""x" { refs and not calls "t1" or "t2" or "t3" }"#,
        None,
    );
    assert!(
        text.lines()
            .any(|l| l.trim_start().starts_with("grouped %2 pairs=1,1,1")),
        "{text}"
    );
    explained(
        "a_line_decided_on_the_pair_is_read_grouped",
        crate::test_util::TEST_INPUT_ADVERSARIAL_CASES,
        r#""x" { refs and not calls "t1" or "t2" or "t3" }"#,
        None,
    );
}

/// A LINE OVER TWO TABLES SAYS WHICH TABLE DROVE IT (unit TT1): read from
/// the parent's rows (`drove=parent`), both tables are read from them; a
/// parent of a core found from its child (two names below it) is found by
/// the line's driver, `has` for `has and not refs` (`drove=containment`).  `read_write.c` holds vfs_read,
/// rw_verify_area, vfs_write, vfs_readv, ksys_read, vfs_fsync and `ret`
/// (inside vfs_read); the functions it refers to are not kept.
#[test]
fn a_line_over_two_tables_says_which_table_drove_it() {
    let text = explain(
        crate::test_util::TEST_INPUT_ADVERSARIAL_CASES,
        r#"file("/fs/read_write.c") { some has and not refs func }"#,
        None,
    );
    assert!(
        text.lines().any(|l| {
            let l = l.trim_start();
            l.starts_with("grouped %") && l.ends_with("drove=parent")
        }),
        "{text}"
    );
    let text = explain(
        crate::test_util::TEST_INPUT_ADVERSARIAL_CASES,
        r#"file { has and not refs "vfs_write" ; "rw_verify_area" }"#,
        None,
    );
    assert!(
        text.lines().any(|l| {
            let l = l.trim_start();
            l.starts_with("grouped %") && l.ends_with("drove=containment")
        }),
        "{text}"
    );
    // Both ends in hand (a file and one name below it): the lines to the
    // child's symbols, read by target from the parent's places.
    let text = explain(
        crate::test_util::TEST_INPUT_ADVERSARIAL_CASES,
        r#"file("/fs/read_write.c") { has and not refs "vfs_write" }"#,
        None,
    );
    assert!(
        text.lines().any(|l| {
            let l = l.trim_start();
            l.starts_with("grouped %") && l.ends_with("drove=child")
        }),
        "{text}"
    );
    explained(
        "a_narrow_child_is_read_by_its_symbols",
        crate::test_util::TEST_INPUT_ADVERSARIAL_CASES,
        r#"file("/fs/read_write.c") { has and not refs "vfs_write" }"#,
        None,
    );
    explained(
        "a_line_over_two_tables_says_which_table_drove_it",
        crate::test_util::TEST_INPUT_ADVERSARIAL_CASES,
        r#"file("/fs/read_write.c") { some has and not refs func }"#,
        None,
    );
}
