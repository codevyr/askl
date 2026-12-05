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
//! cap, in the default tie order.
//!
//! A disagreement is a finding.  One that is the engine's is pinned in
//! [`KNOWN`] with the reason; the test fails on any other, and on a pin that
//! no longer disagrees.

use super::corpus::{Case, ADVERSARIAL, CORPUS};
use super::{made_layers, reference_answer, reference_answer_layered, MadeLayers, ReferenceAnswer};
use crate::cfg::ControlFlowGraph;
use crate::diagnostic::DiagnosticKind;
use crate::execution_context::{ExecutionContext, TieBreak, TieOrder};
use crate::statement::ExecutionResult;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;

/// A disagreement that is the engine's, not the oracle's: the query, its
/// read cap, the tie order it shows under (`None`: every order the suite
/// was run under), and why.
struct Known {
    query: &'static str,
    read_cap: Option<usize>,
    tie_order: Option<TieOrder>,
    why: &'static str,
}

impl Known {
    /// Every pin is the worklist's: the compiled core, the engine's executor
    /// since unit A6, keeps to the oracle on both, so a pin applies only to
    /// a suite run under the worklist (`ASKL_SUITE_COMPILE_CORE=off`; the
    /// pins go with the worklist, unit A7).
    fn applies(&self) -> bool {
        !crate::test_util::suite_compile_core()
            && self.tie_order.map_or(true, |order| order == tie_order())
    }
}

const KNOWN: &[Known] = &[
    // Adversarial case 17 (`adversarial_test.rs`, ignored there as failing
    // today).  At a read cap of 8 the engine's middle statements are cut and
    // warn "too many results", and it draws rows that lie on no chain:
    // /mm's instance over slab.c (910007), kfree as a `has func` row (130),
    // mm_f1..5 (5110..5150), vfs_write (40) and both_1..8 (3010..3080).
    // Under a cut every row must still be a true row (the rule of A5, (c));
    // these are not in any full match of the core.  The oracle's answer is
    // the exact one the case asks for (/mm over chain.c, m1, m2, m3,
    // kfree), and it is also what the engine answers uncapped.  The engine
    // is wrong: a cut middle statement is intersected with its neighbours'
    // cut reads instead of being re-read scoped by them (A6 should fix it).
    Known {
        query: r#"dir("/mm") { has func { func { func { "kfree" } } } }"#,
        read_cap: Some(8),
        tie_order: None,
        why: "adversarial case 17: the engine draws rows on no chain under a cut (engine wrong)",
    },
    // N4's group A8 (`N4-tie-order-report.md`): in the reversed tie order,
    // at a read cap of 8, the cut `"flood" or "brook"` lets the child
    // statement keep `spare` (instance 130), which no parent row relates
    // to; the oracle keeps `knob` (110) alone, and so does the engine in
    // the default order.  Under a cut every row must be a true row: the
    // engine is wrong, and only in this order (the worklist's order
    // dependence, `4-review-compiler.md` finding 1).
    Known {
        query: r#""flood" or "brook" { "knob" or "spare" }"#,
        read_cap: Some(8),
        tie_order: Some(TieOrder::Reversed),
        why: "N4 group A8: under the reversed order a cut parent leaves a child row no parent relates to (engine wrong)",
    },
    // Unit C3's one difference of the executors, decided by the oracle over
    // the search's layer (unit L1): at a read cap of 2 the search is cut,
    // and the worklist keeps `"fn_basic"` (instance 110), which takes part
    // in no full match (no match of `foo` is related to it); the oracle's
    // answer is empty, and so is the compiled read's (whole), and the
    // worklist's uncapped.  Under a cut every row must be a true row: the
    // worklist is wrong (`layered.rs`,
    // `the_worklist_under_a_cut_search_draws_only_true_rows`, ignored).
    Known {
        query: r#"search("foo") { "fn_basic" }"#,
        read_cap: Some(2),
        tie_order: None,
        why: "unit C3's difference: under a cut search the worklist keeps a child row on no full match (engine wrong)",
    },
];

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

/// The order the engine takes equally ready statements in: the suite's
/// `ASKL_TIE_ORDER` (`as-written`, `reverse`, `shuffle:<seed>`), the
/// engine's default when unset.  The pins in [`KNOWN`] hold for the
/// default; under another order the report shows what the order changes.
fn tie_order() -> TieOrder {
    match std::env::var("ASKL_TIE_ORDER").as_deref() {
        Err(_) | Ok("") => TieOrder::default(),
        Ok(name) => name
            .parse()
            .unwrap_or_else(|e| panic!("ASKL_TIE_ORDER: {e}")),
    }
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
    ctx.tie_break = TieBreak::new(tie_order());
    ctx.compile_core = crate::test_util::suite_compile_core();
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
    let cases: Vec<&Case> = CORPUS.iter().chain(ADVERSARIAL.iter()).collect();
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
                .position(|k| k.applies() && k.query == case.query && k.read_cap == case.read_cap);
            let _ = writeln!(
                report,
                "{} [{}] {} read_cap={:?} probe_cap={:?} ({}){}\n{detail}",
                if pin.is_some() { "KNOWN" } else { "NEW" },
                case.fixture,
                case.query.replace('\n', " "),
                case.read_cap,
                case.probe_cap,
                case.test,
                pin.map(|p| format!(": {}", KNOWN[p].why))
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
        .filter(|(k, seen)| k.applies() && !**seen)
        .map(|(k, _)| k.query)
        .collect();
    assert!(
        unexpected.is_empty(),
        "{} disagreements not pinned in KNOWN (the report above has each)",
        unexpected.len()
    );
    assert!(stale.is_empty(), "pins that no longer disagree: {stale:#?}");
}
