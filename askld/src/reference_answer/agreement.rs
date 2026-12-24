//! The reference evaluator against the present engine, over every query of
//! the suite it can answer.
//!
//! THE RULE (`4-roadmap.md`, under the Part A table; the rule A4 and A5 will
//! use): where the engine's answer is whole (no `Truncation` warning: no
//! cut, no "at least N", no "not every instance"), every drawn statement's rows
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

use super::corpus::{Case, ADVERSARIAL, CORPUS, LAW, NO, PAIR, SET};
use super::{made_layers, reference_answer, reference_answer_layered, MadeLayers, ReferenceAnswer};
use crate::cfg::ControlFlowGraph;
use crate::diagnostic::{Cut, DiagnosticKind};
use crate::execution_context::ExecutionContext;
use crate::statement::ExecutionResult;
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

/// None: the engine asks the body rule (`DECISIONS.md` §4j, unit BE) as the
/// oracle does, and the three search hits inside a declaration that unit
/// BO pinned here agree.
pub(super) const KNOWN: &[Known] = &[];

/// NOT COMPARED UNTIL UNIT TT1: the engine refuses a query whose
/// relationship expression is decided on the pair over two tables when it
/// runs ("`has and not refs` is not supported yet: the engine cannot run
/// it"), while the oracle answers it (point 3).  One condition, for every
/// such query ([`crate::statement::not_run_yet`]); it goes with the refusal.
/// A group expression runs from unit PA2 and is compared.
const NOT_RUN_UNTIL_TT1: &str = "the engine reads a two-table pair expression from unit TT1";

/// Whether the engine refuses `query` when it runs, until unit TT1.
fn not_run_until_tt1(query: &str) -> bool {
    let Ok(ast) = crate::parser::parse(query) else {
        return false;
    };
    let mut statements = Vec::new();
    let _ = crate::scope::visit::<_, ()>(ast.scope(), &mut |s| {
        statements.push(s);
        Ok(true)
    });
    crate::statement::not_run_yet(&statements).is_some()
}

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
    /// Not compared, for the one stated reason ([`NOT_RUN_UNTIL_TT1`]).
    NotCompared(&'static str),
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

fn compare(oracle: &ReferenceAnswer, res: &ExecutionResult, query: &str) -> Outcome {
    let cut = res
        .warnings
        .iter()
        .any(|w| w.kind == DiagnosticKind::Truncation);
    // A CUT IS SAID OF A TOP-LEVEL STATEMENT (unit ST2): a statement is held
    // to being within the oracle's rows only when its own top-level
    // statement says it is cut.  An earlier statement's cut (a `quiet`
    // label's notice stays in the answer) reaches a later one only through
    // what it was given, which says so in the later one's own words.
    let tops: Vec<(usize, usize)> = crate::parser::parse(query)
        .map(|ast| {
            ast.scope()
                .statements()
                .map(|s| (s.command().span().start(), s.command().span().end()))
                .collect()
        })
        .unwrap_or_default();
    let top_of = |at: usize| tops.iter().copied().find(|&(a, b)| a <= at && at < b);
    let cut_at = |span: (usize, usize)| -> bool {
        match top_of(span.0) {
            Some((a, b)) => res.warnings.iter().any(|w| {
                w.kind == DiagnosticKind::Truncation && a <= w.span.start() && w.span.start() < b
            }),
            None => cut,
        }
    };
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
        let ok = if cut_at(*span) {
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
    // A STATEMENT WITH NOT EVERY INSTANCE READ KEEPS A ROW OF EVERY SYMBOL (unit D2): the
    // second outcome says every symbol is here, so the symbols it draws are
    // the oracle's.
    for w in res.warnings.iter() {
        if !matches!(w.cut, Some(Cut::NotEveryInstance(_))) {
            continue;
        }
        // The warning stands at the statement's place; its nodes name it by
        // its span on the wire.
        let place = (w.span.start(), w.span.end());
        let span = oracle
            .statements
            .iter()
            .find(|s| s.place == place)
            .map_or(place, |s| s.span);
        let want: BTreeSet<i64> = oracle
            .statements
            .iter()
            .filter(|s| s.drawn && s.span == span)
            .flat_map(|s| s.symbols.iter().copied())
            .collect();
        let got: BTreeSet<i64> = res
            .nodes
            .0
            .iter()
            .filter(|n| n.query_statements.iter().any(|q| (q.start, q.end) == span))
            .map(|n| n.symbol.id.into())
            .collect();
        if got != want {
            let _ = writeln!(
                details,
                "    not every instance read at {span:?} with symbols {got:?}, the oracle's {want:?}"
            );
        }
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
        .chain(NO.iter())
        .chain(SET.iter())
        .chain(PAIR.iter())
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
            if not_run_until_tt1(case.query) {
                out.push((*case, Outcome::NotCompared(NOT_RUN_UNTIL_TT1)));
                continue;
            }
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
                (Ok((res, _)), Ok(oracle)) => compare(&oracle, &res, case.query),
                (Ok((res, made)), Err(_)) if !made.is_empty() => {
                    match reference_answer_layered(case.fixture, case.query, &made) {
                        Ok(oracle) => compare(&oracle, &res, case.query),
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
            Outcome::NotCompared(why) => why,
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
