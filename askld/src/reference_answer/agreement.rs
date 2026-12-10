//! The reference evaluator against the present engine, over every query of
//! the suite it can answer.
//!
//! THE RULE (`4-roadmap.md`, under the Part A table; the rule A4 and A5 will
//! use): where the engine's answer is whole (no `Truncation` warning: no
//! cut, no "too many results", no "at least"), every drawn statement's rows
//! equal the oracle's; where the engine is cut or warns, every row the
//! engine draws for a statement is in the oracle's rows for it.  Rows are
//! instances, matched to statements by the span every answer node names
//! (`query_statements`).
//!
//! The corpus ([`super::corpus::CORPUS`]) is every query the suite runs
//! through its funnels, as `askld/golden/` records them, whose fixture can
//! be told from its test; plus the thirty adversarial cases at the read cap
//! their tests use and uncapped.  The engine runs here outside the funnels
//! (no golden file is read or written), at the funnel's read cap or probe
//! cap.
//!
//! A disagreement is a finding.  One that is the engine's is pinned in
//! [`KNOWN`] with the reason and the engine unit that removes it; the test
//! fails on any other, and on a pin that no longer disagrees.  The other
//! tests that hold the engine to the oracle pass a listed query through
//! [`unless_known`].

use super::corpus::{Case, ADVERSARIAL, CORPUS, LAW};
use super::{made_layers, reference_answer, reference_answer_layered, MadeLayers, ReferenceAnswer};
use crate::cfg::ControlFlowGraph;
use crate::diagnostic::DiagnosticKind;
use crate::execution_context::ExecutionContext;
use crate::statement::ExecutionResult;
use crate::test_util;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;

/// A disagreement that is the engine's, not the oracle's: the oracle
/// answers by the law of `DECISIONS.md` §4g and the engine does not yet.
/// `unit` is the engine unit after which the two agree (`18-engine-plan.md`
/// §5).  Every entry is run here: the test fails when an entry agrees.
pub(super) struct Known {
    fixture: &'static str,
    query: &'static str,
    read_cap: Option<usize>,
    unit: &'static str,
    why: &'static str,
}

/// The engine units remove these: U1 keys a parent by its thing, U3 has
/// a has line reach the child's symbol, U4 does the same for optional
/// statements and label uses.
#[rustfmt::skip]
pub(super) const KNOWN: &[Known] = &[
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"dir("/mm") { has func { func { func { "kfree" } } } }"#, read_cap: Some(8), unit: "U1", why: "/mm is one thing: both its places" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"dir("/mm") { has func { func { func { "kfree" } } } }"#, read_cap: None, unit: "U1", why: "/mm is one thing: both its places" },
    Known { fixture: test_util::TEST_INPUT_ONE_NAME_MANY_FILES, query: r#"mod("drivers") { has "probe_3" }"#, read_cap: Some(5), unit: "U1", why: "the module is one thing: all its places" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"mod("lwmod") { has func("lw_check") ; has func("lw_b") }"#, read_cap: None, unit: "U1", why: "a module over two files holds both" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"dir("/law/core") { has func("lw_check") ; has func("lw_a") }"#, read_cap: None, unit: "U1", why: "a directory over two files holds both" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"mod("gopkg") { has func("go_alpha") ; has func("go_beta") }"#, read_cap: None, unit: "U1", why: "a Go package over two files holds both" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"dir("/law/gopkg") { has func("go_alpha") ; has func("go_beta") }"#, read_cap: None, unit: "U1", why: "a directory over two files holds both" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"mod("lwmod") { "lw_deep" ; "lw_b" }"#, read_cap: None, unit: "U1", why: "a module refers from two files" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"dir("/law/core") { has func("lw_read") { "lw_check" } }"#, read_cap: None, unit: "U1", why: "the directory is one thing: both its places" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"dir("/mm") { has func("kfree") ; has func("m1") }"#, read_cap: None, unit: "U1", why: "case 11a: a directory over two files holds both" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"dir("/drivers") { "__weak" ; "NULL" }"#, read_cap: None, unit: "U1", why: "case 11b: a directory refers from two files" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"dir("/drivers") { some has data }"#, read_cap: None, unit: "U1", why: "the tested root is one thing: all its places" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"dir("/drivers") { some refs data }"#, read_cap: None, unit: "U1", why: "the tested root is one thing: all its places" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"dir("/drivers") { some }"#, read_cap: None, unit: "U3", why: "the leaf reaches the symbol: every hyperv_cleanup row" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"dir("/drivers") { some func }"#, read_cap: None, unit: "U3", why: "the leaf reaches the symbol: every hyperv_cleanup row" },
    Known { fixture: test_util::TEST_INPUT_ONE_NAME_MANY_FILES, query: r#"file("/drv_3.c") { has "init_module" }"#, read_cap: Some(5), unit: "U3", why: "has reaches the symbol: every declaration" },
    Known { fixture: test_util::TEST_INPUT_ONE_NAME_MANY_FILES, query: r#"file("/drv_3.c") { "init_module" }"#, read_cap: Some(5), unit: "U3", why: "has reaches the symbol: every declaration" },
    Known { fixture: test_util::TEST_INPUT_ONE_NAME_TWO_PROGRAMS, query: r#"file("/b.c") { func("main") { "print_version" } }"#, read_cap: None, unit: "U3", why: "b.c holds main; the main of a.c refers (one merged symbol)" },
    Known { fixture: test_util::VERB_TEST, query: r#"layer { ephemeral_instance(symbol_id=4, object_id=1, start=911, end=912, instance_type=1) }; "foo" { has "tar" }"#, read_cap: None, unit: "U3", why: "has reaches the symbol: the persistent tar too" },
    Known { fixture: test_util::VERB_TEST, query: r#"{ layer { ephemeral_instance(symbol_id=1, object_id=1, start=87000, end=87100, instance_type=1) } ; layer { ephemeral_instance(symbol_id=1, object_id=1, start=87200, end=87300, instance_type=1) } }; layer { ephemeral_instance(symbol_id=1, object_id=1, start=87400, end=87500, instance_type=1) }"#, read_cap: None, unit: "U3", why: "the parent holds persistent rows of the layers' symbol" },
    Known { fixture: test_util::VERB_TEST, query: r#"layer { ephemeral_instance(symbol_id=1, object_id=1, start=86000, end=86100, instance_type=1) }; { layer { ephemeral_instance(symbol_id=1, object_id=1, start=86200, end=86300, instance_type=1) } ; layer { ephemeral_instance(symbol_id=1, object_id=1, start=86400, end=86500, instance_type=1) } }; layer { ephemeral_instance(symbol_id=1, object_id=1, start=86600, end=86700, instance_type=1) }"#, read_cap: None, unit: "U3", why: "the parent holds persistent rows of the layers' symbol" },
    Known { fixture: test_util::TEST_INPUT_SEARCH, query: r#"{ search("foo", limit=44) ; search("foo", limit=44) }"#, read_cap: None, unit: "U3", why: "has reaches the symbol of a match" },
    Known { fixture: test_util::TEST_INPUT_SEARCH, query: r#"layer { ephemeral_instance(symbol_id=10, object_id=1, start=88000, end=88100, instance_type=1) }; { search("foo", limit=41) ; search("hello", limit=41) ; search("foo", limit=42) }"#, read_cap: None, unit: "U3", why: "has reaches the symbol of a match" },
    Known { fixture: test_util::TEST_INPUT_B, query: r#""e" { has "M" }"#, read_cap: None, unit: "U3", why: "has reaches the symbol: both rows of M" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"file("/law/inc/lw.h") { has func("lw_read") { "lw_check" } }"#, read_cap: None, unit: "U3", why: "the header holds the declaration; the definition refers" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"file("/law/inc/lw.h") { has func("lw_two") { "lw_a" } }"#, read_cap: None, unit: "U3", why: "the header holds the declaration; a definition refers" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"dir("/law/drv") { has func("lw_two") { "lw_a" } }"#, read_cap: None, unit: "U3", why: "the directory holds lw_two; the other definition refers" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"file("/include/fs.h") { has func("vfs_read") { "rw_verify_area" } }"#, read_cap: None, unit: "U3", why: "case 1: the header holds the declaration" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"file("/include/hyperv.h") { has func("hyperv_cleanup") { "hv_set_msr" } }"#, read_cap: None, unit: "U3", why: "case 3: the header holds the declaration" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"dir("/law/inc") { has func("lw_read") { "lw_check" } }"#, read_cap: None, unit: "U3", why: "case 7: the directory holds the declaration" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"dir("/drivers") { has func("hyperv_cleanup") { "hv_set_msr" } }"#, read_cap: None, unit: "U3", why: "case 8: the other definition refers (and U1: all places)" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"file("/law/inc/lw.h") { has func("lw_read") { func("lw_check") { "lw_deep" } } }"#, read_cap: None, unit: "U3", why: "case 9: the header holds the declaration" },
    Known { fixture: test_util::TEST_INPUT_B, query: r#""e" { "M" {} }"#, read_cap: None, unit: "U4", why: "M by its symbol (U3), then its optional child" },
    Known { fixture: test_util::TEST_INPUT_B, query: r#""g" { "M" {} }"#, read_cap: None, unit: "U4", why: "M by its symbol (U3), then its optional child" },
    Known { fixture: test_util::TEST_INPUT_B, query: r#""e" { "M" { unnest } }"#, read_cap: None, unit: "U4", why: "M by its symbol (U3), then its optional child" },
    Known { fixture: test_util::TEST_INPUT_B, query: r#""e" label("parent") { "M" {} }; "g" { forced #parent }"#, read_cap: None, unit: "U4", why: "M by its symbol (U3), then its optional child" },
    Known { fixture: test_util::TEST_INPUT_B, query: r#"@res "e" { "M" { @found } }; #found"#, read_cap: None, unit: "U4", why: "M by its symbol (U3), then its optional child and the label" },
    Known { fixture: test_util::TEST_INPUT_B, query: r#"@res "g" { "M" { @found } }; #found"#, read_cap: None, unit: "U4", why: "M by its symbol (U3), then its optional child and the label" },
    Known { fixture: test_util::TEST_INPUT_B, query: r#"@a_branch "e" { "M" {} }; @b_branch "g" { "M" {} }"#, read_cap: None, unit: "U4", why: "M by its symbol (U3), then its optional child" },
    Known { fixture: test_util::TEST_INPUT_MODULES, query: r#"{ "test.f" }"#, read_cap: None, unit: "U4", why: "an optional parent lists whole things: every place of /" },
    Known { fixture: test_util::TEST_INPUT_ADVERSARIAL_CASES, query: r#"file { has macro("LW_NAME") { "LW_T" } }"#, read_cap: None, unit: "U4", why: "an optional parent from the symbol: every file of LW_NAME" },
    Known { fixture: test_util::TEST_INPUT_SEARCH, query: r#"quiet @x search("foo"); func("fn_basic") { #x }"#, read_cap: None, unit: "U4", why: "a label use under has reaches the symbol of a match" },
];

/// `detail`, a disagreement another test found between the engine and the
/// oracle on `query`, unless `query` is in [`KNOWN`] (at any read cap).
/// Whether a listed query still disagrees is checked here, by the agreement
/// test, which runs every entry.
pub(super) fn unless_known(query: &str, detail: Option<String>) -> Option<String> {
    match KNOWN.iter().find(|k| k.query == query) {
        Some(k) if detail.is_some() => {
            println!("known disagreement ({}): {query}: {}", k.unit, k.why);
            None
        }
        _ => detail,
    }
}

/// How one query came out.
#[derive(Debug)]
enum Outcome {
    /// The engine is whole and equal.
    Equal,
    /// The engine is cut or warns, and every row it draws is the oracle's.
    WithinUnderCut,
    /// The oracle does not answer the form.
    NotSupported(String),
    /// The oracle answers and the engine refuses.
    EngineRefuses(String),
    /// Anything else: the details.
    Differs(String),
}

async fn engine_answer(
    index: index::db_diesel::Index,
    query: &str,
    case: &Case,
) -> anyhow::Result<(ExecutionResult, MadeLayers)> {
    let roots = index.load_root_layers().await?;
    let cfg = ControlFlowGraph::from_symbols(index);
    let ast = crate::parser::parse(query)?;
    let mut ctx = ExecutionContext::new(roots);
    if let Some(cap) = case.read_cap {
        ctx.probe_cap = cap;
        ctx.eph.set_read_cap(cap);
    }
    if let Some(cap) = case.probe_cap {
        ctx.probe_cap = cap;
    }
    let res = ast.execute(&mut ctx, &cfg).await?;
    Ok((res, made_layers(&ast, &ctx)))
}

/// The instances the engine draws for each statement, by span.
pub(super) fn engine_rows(res: &ExecutionResult) -> HashMap<(usize, usize), BTreeSet<i64>> {
    let mut rows: HashMap<(usize, usize), BTreeSet<i64>> = HashMap::new();
    for node in res.nodes.0.iter() {
        for stmt in &node.query_statements {
            rows.entry((stmt.start, stmt.end))
                .or_default()
                .insert(node.symbol_instance.id);
        }
    }
    rows
}

fn compare(oracle: &ReferenceAnswer, res: &ExecutionResult) -> Outcome {
    let cut = res
        .warnings
        .iter()
        .any(|w| w.kind == DiagnosticKind::Truncation);
    let mut engine = engine_rows(res);
    let mut details = String::new();
    // The answer names a statement by its span, and two statements can
    // share one: `{ { } }` (the outer braces' span is its child's), or
    // braces that hold only a `context` line, which the parser gives an
    // empty statement of the same span.  What the answer says of a span is
    // the union of those statements' rows, so that is what is compared.
    let mut oracle_rows: BTreeMap<(usize, usize), (String, BTreeSet<i64>)> = BTreeMap::new();
    for s in oracle.statements.iter().filter(|s| s.drawn) {
        let entry = oracle_rows
            .entry(s.span)
            .or_insert_with(|| (s.text.trim().to_string(), BTreeSet::new()));
        entry.1.extend(s.instances.iter().copied());
    }
    for (span, (text, want)) in &oracle_rows {
        let got = engine.remove(span).unwrap_or_default();
        let ok = if cut {
            got.is_subset(want)
        } else {
            got == *want
        };
        if !ok {
            let extra: Vec<&i64> = got.difference(want).collect();
            let missing: Vec<&i64> = want.difference(&got).collect();
            let _ = writeln!(
                details,
                "    `{text}`: engine {got:?}, oracle {want:?} (engine only {extra:?}, oracle only {missing:?})"
            );
        }
    }
    for (span, got) in engine {
        let _ = writeln!(
            details,
            "    engine rows for a span the oracle has no drawn statement at {span:?}: {got:?}"
        );
    }
    match (details.is_empty(), cut) {
        (true, false) => Outcome::Equal,
        (true, true) => Outcome::WithinUnderCut,
        (false, _) => Outcome::Differs(format!(
            "  engine {}:\n{details}    warnings: {:?}",
            if cut { "cut / warns" } else { "whole" },
            res.warnings
                .iter()
                .map(|w| w.message.as_str())
                .collect::<Vec<_>>()
        )),
    }
}

#[test]
fn the_oracle_agrees_with_the_engine_wherever_the_engine_is_whole() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let local = tokio::task::LocalSet::new();
    let listed: Vec<&Case> = CORPUS
        .iter()
        .chain(ADVERSARIAL.iter())
        .chain(LAW.iter())
        .collect();
    // A known disagreement found by another test is run here too.
    let extra: Vec<Case> = KNOWN
        .iter()
        .filter(|k| {
            !listed
                .iter()
                .any(|c| c.fixture == k.fixture && c.query == k.query && c.read_cap == k.read_cap)
        })
        .map(|k| Case {
            test: "agreement::KNOWN",
            fixture: k.fixture,
            query: k.query,
            read_cap: k.read_cap,
            probe_cap: None,
        })
        .collect();
    let cases: Vec<&Case> = listed.into_iter().chain(extra.iter()).collect();
    let results: Vec<(&Case, Outcome)> = local.block_on(&rt, async {
        let mut indexes: HashMap<&str, index::db_diesel::Index> = HashMap::new();
        let mut out = Vec::new();
        for case in &cases {
            // A query the plain oracle does not answer is run when it makes
            // layers: the oracle then reads the layers the run made (unit
            // L1).
            let plain = reference_answer(case.fixture, case.query);
            let makes_layers = crate::parser::parse(case.query)
                .is_ok_and(|ast| super::differential::makes_a_layer(&ast));
            if let (Err(e), false) = (&plain, makes_layers) {
                out.push((*case, Outcome::NotSupported(e.0.clone())));
                continue;
            }
            if !indexes.contains_key(case.fixture) {
                let index = crate::test_util::get_shared_index(case.fixture).await;
                indexes.insert(case.fixture, index);
            }
            let index = indexes[case.fixture].clone();
            let outcome = match (engine_answer(index, case.query, case).await, plain) {
                (Ok((res, _)), Ok(oracle)) => compare(&oracle, &res),
                (Ok((res, made)), Err(_)) if !made.is_empty() => {
                    match reference_answer_layered(case.fixture, case.query, &made) {
                        Ok(oracle) => compare(&oracle, &res),
                        Err(e) => Outcome::NotSupported(e.0),
                    }
                }
                (_, Err(e)) => Outcome::NotSupported(e.0),
                (Err(e), Ok(_)) => Outcome::EngineRefuses(e.to_string()),
            };
            out.push((*case, outcome));
        }
        out
    });

    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut report = String::new();
    let mut unexpected = Vec::new();
    let mut pinned_seen = vec![false; KNOWN.len()];
    let mut not_supported: BTreeMap<String, usize> = BTreeMap::new();
    let mut unanswered = String::new();
    for (case, outcome) in &results {
        let name = match outcome {
            Outcome::Equal => "equal",
            Outcome::WithinUnderCut => "within the oracle under a cut",
            Outcome::NotSupported(_) => "not supported",
            Outcome::EngineRefuses(_) => "engine refuses",
            Outcome::Differs(_) => "differs",
        };
        *counts.entry(name).or_default() += 1;
        if let Outcome::NotSupported(why) = outcome {
            let reason = why.split(':').next().unwrap_or(why).to_string();
            let reason = if reason.starts_with('`') {
                why.rsplit(':').next().unwrap_or(why).trim().to_string()
            } else {
                reason
            };
            *not_supported.entry(reason).or_default() += 1;
            let _ = writeln!(
                unanswered,
                "  [{}] {} read_cap={:?}: {why}",
                case.fixture,
                case.query.replace('\n', " "),
                case.read_cap
            );
        }
        let detail = match outcome {
            Outcome::EngineRefuses(e) => Some(format!("  engine refuses: {e}")),
            Outcome::Differs(d) => Some(d.clone()),
            _ => None,
        };
        if let Some(detail) = detail {
            let pin = KNOWN
                .iter()
                .position(|k| k.query == case.query && k.read_cap == case.read_cap);
            let _ = writeln!(
                report,
                "{} [{}] {} read_cap={:?} probe_cap={:?} ({}){}\n{detail}",
                if pin.is_some() { "KNOWN" } else { "NEW" },
                case.fixture,
                case.query.replace('\n', " "),
                case.read_cap,
                case.probe_cap,
                case.test,
                pin.map(|p| format!(": {} ({})", KNOWN[p].why, KNOWN[p].unit))
                    .unwrap_or_default()
            );
            match pin {
                Some(p) => pinned_seen[p] = true,
                None => unexpected.push(case.query),
            }
        }
    }
    println!("AGREEMENT: {} queries: {counts:?}", results.len());
    println!("NOT SUPPORTED, by reason: {not_supported:#?}");
    println!("{report}");
    println!("NOT SUPPORTED, each:\n{unanswered}");
    let stale: Vec<&str> = KNOWN
        .iter()
        .zip(&pinned_seen)
        .filter(|(_, seen)| !**seen)
        .map(|(k, _)| k.query)
        .collect();
    assert!(
        unexpected.is_empty(),
        "{} disagreements not pinned in KNOWN (the report above has each)",
        unexpected.len()
    );
    assert!(stale.is_empty(), "pins that no longer disagree: {stale:#?}");
}
