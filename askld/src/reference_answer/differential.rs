//! THE DIFFERENTIAL RUN OF THE COMPILED CORE (unit A4): over the corpus
//! (`corpus.rs`, the adversarial cases capped and uncapped included), the
//! engine with the switch off, in two tie orders, and with it on, against
//! the oracle, every query classified by THE RULE OF A5 (`4-roadmap.md`):
//!
//! - (a) the worklist agrees with itself under two orders and is whole:
//!   the new answer is equal to it;
//! - (b) the two orders disagree: the new answer equals the oracle (every
//!   new row is the oracle's, all of them where the new answer says whole);
//! - (c) the worklist is cut or warns: every new row is in the oracle's
//!   answer, and the new answer equals it where it says whole;
//! - (d) the old answer was whole and the new one is cut: REJECTED.
//!
//! A query with no core the compiler took (a fallback, or no core of two
//! statements) must answer as with the switch off, except its optional
//! statements: with the switch on they are read from their neighbours'
//! final rows (unit O1b), where the worklist interleaved them with a
//! fallback core's notifications, so they keep to the oracle's rule (equal
//! to the oracle's rows where the answer is whole, within them where it is
//! cut; never cut where the worklist's answer was whole).  Rows are
//! instances by the span each answer node names; "cut" is a `Truncation`
//! warning, as in `agreement.rs`.  Notices and warnings are not compared
//! (unit A5 does).  A query outside the rule fails the test unless it is
//! pinned in [`KNOWN`] with the reason.

use super::agreement::engine_rows;
use super::corpus::{Case, ADVERSARIAL, CORPUS};
use super::{
    made_layers, reference_answer, reference_answer_layered, MadeLayers, Part, ReferenceAnswer,
};
use crate::cfg::ControlFlowGraph;
use crate::diagnostic::DiagnosticKind;
use crate::execution_context::{ExecutionContext, TieBreak, TieOrder};
use crate::statement::compiled::FallbackWhy;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

pub(super) type Rows = BTreeMap<(usize, usize), BTreeSet<i64>>;

/// A query outside the rule that is not the compiled core's fault: the
/// query, its read cap, and why.
struct Known {
    query: &'static str,
    read_cap: Option<usize>,
    why: &'static str,
}

const KNOWN: &[Known] = &[];

/// One engine run, as the rule reads it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Answer {
    pub(super) rows: Rows,
    pub(super) cut: bool,
    /// Cores the compiled core answered.
    pub(super) compiled: usize,
    /// Cores that fell back to the worklist, with why.
    pub(super) fallbacks: Vec<FallbackWhy>,
    /// Every warning and notice, as `kind: message` (unit A5 compares them).
    pub(super) notices: BTreeSet<String>,
    /// The layers the run made, per statement: what the oracle reads a
    /// layer query over (unit L1).
    pub(super) layers: MadeLayers,
}

async fn run(
    index: index::db_diesel::Index,
    case: &Case,
    order: TieOrder,
    compile_core: bool,
) -> anyhow::Result<Answer> {
    run_with(index, case, order, compile_core, None).await
}

/// [`run`] with the walk budgets given (unit A5's small-budget run).
pub(super) async fn run_with(
    index: index::db_diesel::Index,
    case: &Case,
    order: TieOrder,
    compile_core: bool,
    budgets: Option<crate::plan::Budgets>,
) -> anyhow::Result<Answer> {
    let roots = index.load_root_layers().await?;
    let cfg = ControlFlowGraph::from_symbols(index);
    let ast = crate::parser::parse(case.query)?;
    let mut ctx = ExecutionContext::new(roots);
    if let Some(cap) = case.read_cap {
        ctx.probe_cap = cap;
        ctx.eph.set_read_cap(cap);
    }
    if let Some(cap) = case.probe_cap {
        ctx.probe_cap = cap;
    }
    ctx.tie_break = TieBreak::new(order);
    ctx.compile_core = compile_core;
    if let Some(budgets) = budgets {
        ctx.budgets = budgets;
    }
    let res = ast.execute(&mut ctx, &cfg).await?;
    Ok(Answer {
        rows: engine_rows(&res).into_iter().collect(),
        cut: res
            .warnings
            .iter()
            .any(|w| w.kind == DiagnosticKind::Truncation),
        compiled: ctx.compiled.cores.len(),
        fallbacks: ctx
            .compiled
            .fallbacks
            .iter()
            .map(|f| f.why.clone())
            .collect(),
        notices: res
            .warnings
            .iter()
            .map(|w| format!("{:?}: {}", w.kind, w.message))
            .collect(),
        layers: made_layers(&ast, &ctx),
    })
}

/// The oracle's answer of a case given the runs of it: the plain oracle
/// when it answers; otherwise, for a query that makes layers, the oracle
/// over the layers the first run made (unit L1), provided every run made
/// the same ones (a materialisation is the same under both executors and
/// every tie order; when it is not, that is said, not compared).
pub(super) fn oracle_of_runs(
    case: &Case,
    runs: &[&anyhow::Result<Answer>],
) -> Result<ReferenceAnswer, String> {
    let plain = match reference_answer(case.fixture, case.query) {
        Ok(a) => return Ok(a),
        Err(e) => e.to_string(),
    };
    let Some(Ok(first)) = runs.first() else {
        return Err(plain);
    };
    if first.layers.is_empty() {
        return Err(plain);
    }
    if let Some(other) = runs.iter().find_map(|r| {
        r.as_ref()
            .ok()
            .filter(|r| r.layers != first.layers)
            .map(|r| &r.layers)
    }) {
        return Err(format!(
            "the runs made different layers: {:?} and {other:?}",
            first.layers
        ));
    }
    reference_answer_layered(case.fixture, case.query, &first.layers).map_err(|e| e.to_string())
}

/// The oracle's rows of the drawn statements, by span (two statements of
/// one span: their union, as the answer names them).
pub(super) fn oracle_rows(oracle: &ReferenceAnswer) -> Rows {
    let mut rows = Rows::new();
    for s in oracle.statements.iter().filter(|s| s.drawn) {
        rows.entry(s.span)
            .or_default()
            .extend(s.instances.iter().copied());
    }
    rows
}

/// Whether every row of `got` is in `want`, span by span, and, when
/// `equal`, they are the same; the differences when not.
pub(super) fn within(got: &Rows, want: &Rows, equal: bool) -> Option<String> {
    let mut details = String::new();
    let spans: BTreeSet<&(usize, usize)> = got.keys().chain(want.keys()).collect();
    let empty = BTreeSet::new();
    for span in spans {
        let g = got.get(span).unwrap_or(&empty);
        let w = want.get(span).unwrap_or(&empty);
        let ok = if equal { g == w } else { g.is_subset(w) };
        if !ok {
            let extra: Vec<&i64> = g.difference(w).collect();
            let missing: Vec<&i64> = w.difference(g).collect();
            let _ = writeln!(
                details,
                "      {span:?}: {g:?} vs {w:?} (only left {extra:?}, only right {missing:?})"
            );
        }
    }
    (!details.is_empty()).then_some(details)
}

#[derive(Debug)]
pub(super) enum Class {
    A,
    B,
    C,
    /// No core the compiler took: the answer must be the switch-off one.
    /// Why each core fell back.
    Fallback(Vec<FallbackWhy>),
    NothingToCompile,
    /// No core the compiler took, and an optional statement's rows differ
    /// from the worklist's (unit O1b): every other statement's are the
    /// worklist's, and the optional statements' keep to the oracle's rule
    /// (`cut`: within the oracle's rows; else equal to them).  Why each core
    /// fell back, if any did.
    Optional {
        cut: bool,
        fallbacks: Vec<FallbackWhy>,
    },
    NotSupported,
    /// Both executors refuse the query alike.
    Refused,
    /// Outside the rule: the details.
    Finding(String),
}

fn classify(oracle: &ReferenceAnswer, old: &Answer, reversed: &Answer, new: &Answer) -> Class {
    classify_orders(oracle, &[old, reversed], new)
}

/// [`classify`] against the worklist under any number of tie orders, the
/// first of them the as-written one: the orders agree when all of them do.
pub(super) fn classify_orders(
    reference: &ReferenceAnswer,
    olds: &[&Answer],
    new: &Answer,
) -> Class {
    let oracle = oracle_rows(reference);
    let old = olds[0];
    if new.compiled == 0 {
        if new.rows == old.rows && new.cut == old.cut {
            return if new.fallbacks.is_empty() {
                Class::NothingToCompile
            } else {
                Class::Fallback(new.fallbacks.clone())
            };
        }
        return optional_from_final_rows(reference, &oracle, old, new);
    }
    let orders_agree = olds.iter().all(|o| o.rows == old.rows && o.cut == old.cut);
    let cut = |a: &Answer| if a.cut { "cut" } else { "whole" };
    let report = |rule: &str, d: String| {
        Class::Finding(format!(
            "    {rule}: new {} / old {} / other orders {:?}\n{d}      new  {:?}\n      old  {:?}\n      oracle {:?}",
            cut(new),
            cut(old),
            olds[1..].iter().map(|o| cut(o)).collect::<Vec<_>>(),
            new.rows,
            old.rows,
            oracle
        ))
    };
    if !orders_agree {
        return match within(&new.rows, &oracle, !new.cut) {
            None => Class::B,
            Some(d) => report(
                "(b) the orders disagree and the new answer is not the oracle's",
                d,
            ),
        };
    }
    if old.cut {
        return match within(&new.rows, &oracle, !new.cut) {
            None => Class::C,
            Some(d) => report(
                "(c) a new row is not the oracle's, or a whole new answer is not all of it",
                d,
            ),
        };
    }
    if new.cut {
        return report(
            "(d) REJECTED: the old answer was whole and the new one is cut",
            String::new(),
        );
    }
    match within(&new.rows, &old.rows, true) {
        None => Class::A,
        Some(d) => report(
            "(a) the old answer is whole and the new one differs from it",
            d,
        ),
    }
}

/// A query with no core the compiler took whose answer differs from the
/// worklist's: only its optional statements may differ, by the oracle's
/// rule ([`Class::Optional`]).
fn optional_from_final_rows(
    reference: &ReferenceAnswer,
    oracle: &Rows,
    old: &Answer,
    new: &Answer,
) -> Class {
    let optional: BTreeSet<(usize, usize)> = reference
        .statements
        .iter()
        .filter(|s| s.drawn && s.part == Part::Optional)
        .map(|s| s.span)
        .collect();
    let part = |rows: &Rows, optional_part: bool| -> Rows {
        rows.iter()
            .filter(|(span, _)| optional.contains(span) == optional_part)
            .map(|(span, r)| (*span, r.clone()))
            .collect()
    };
    let finding = |what: &str, d: Option<String>| {
        Class::Finding(format!(
            "    nothing compiled ({:?}) and {what}:\n{}",
            new.fallbacks,
            d.unwrap_or_default()
        ))
    };
    if let Some(d) = within(&part(&new.rows, false), &part(&old.rows, false), true) {
        return finding("a statement that is not optional changed", Some(d));
    }
    if new.cut && !old.cut {
        return finding(
            "REJECTED: the old answer was whole and the new one is cut",
            within(&new.rows, &old.rows, true),
        );
    }
    match within(&part(&new.rows, true), &part(oracle, true), !new.cut) {
        None => Class::Optional {
            cut: new.cut,
            fallbacks: new.fallbacks.clone(),
        },
        Some(d) => finding(
            "an optional statement is not within the oracle's rows, or a whole one is not all of them",
            Some(d),
        ),
    }
}

/// Whether some statement of the query makes a layer.
pub(super) fn makes_a_layer(root: &crate::statement::Statement) -> bool {
    let mut found = false;
    let _ = crate::scope::visit::<_, ()>(root.scope(), &mut |s| {
        found |= s.command().has_layer_spec();
        Ok(true)
    });
    found
}

pub(super) fn case_line(case: &Case) -> String {
    format!(
        "[{}] {} read_cap={:?} probe_cap={:?} ({})",
        case.fixture,
        case.query.replace('\n', " "),
        case.read_cap,
        case.probe_cap,
        case.test
    )
}

#[test]
fn the_compiled_core_keeps_to_the_rule_of_a5_over_the_corpus() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let local = tokio::task::LocalSet::new();
    let cases: Vec<&Case> = CORPUS.iter().chain(ADVERSARIAL.iter()).collect();
    let results: Vec<(&Case, Class)> = local.block_on(&rt, async {
        let mut indexes: BTreeMap<&str, index::db_diesel::Index> = BTreeMap::new();
        let mut out = Vec::new();
        for case in &cases {
            // A query the plain oracle does not answer is run only when it
            // makes layers (unit L1): the oracle then reads them.
            let plain = reference_answer(case.fixture, case.query);
            let makes_layers =
                crate::parser::parse(case.query).is_ok_and(|ast| makes_a_layer(&ast));
            if plain.is_err() && !makes_layers {
                out.push((*case, Class::NotSupported));
                continue;
            }
            if !indexes.contains_key(case.fixture) {
                let index = crate::test_util::get_shared_index(case.fixture).await;
                indexes.insert(case.fixture, index);
            }
            let index = indexes[case.fixture].clone();
            let old = run(index.clone(), case, TieOrder::AsWritten, false).await;
            let reversed = run(index.clone(), case, TieOrder::Reversed, false).await;
            let new = run(index, case, TieOrder::AsWritten, true).await;
            let oracle = match plain {
                Ok(a) => a,
                Err(_) => match oracle_of_runs(case, &[&new, &old, &reversed]) {
                    Ok(a) => a,
                    Err(_) => {
                        out.push((*case, Class::NotSupported));
                        continue;
                    }
                },
            };
            let class = match (old, reversed, new) {
                (Ok(old), Ok(reversed), Ok(new)) => classify(&oracle, &old, &reversed, &new),
                (Err(a), Err(_), Err(c)) if a.to_string() == c.to_string() => Class::Refused,
                (old, reversed, new) => Class::Finding(format!(
                    "    an executor failed: old {:?}, reversed {:?}, new {:?}",
                    old.err().map(|e| e.to_string()),
                    reversed.err().map(|e| e.to_string()),
                    new.err().map(|e| e.to_string())
                )),
            };
            out.push((*case, class));
        }
        out
    });

    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut report = String::new();
    let mut unexpected = Vec::new();
    let mut pinned_seen = vec![false; KNOWN.len()];
    for (case, class) in &results {
        let name = match class {
            Class::A => "(a) whole, equal to the worklist",
            Class::B => "(b) orders disagree, the oracle's",
            Class::C => "(c) worklist cut, within the oracle",
            Class::Fallback(_) => "fallback to the worklist",
            Class::NothingToCompile => "no core of two statements",
            Class::Optional { cut: false, .. } => {
                "nothing compiled, optional statements whole and the oracle's"
            }
            Class::Optional { cut: true, .. } => {
                "nothing compiled, optional statements cut and within the oracle"
            }
            Class::NotSupported => "not supported by the oracle",
            Class::Refused => "refused by both",
            Class::Finding(_) => "OUTSIDE THE RULE",
        };
        *counts.entry(name).or_default() += 1;
        if matches!(class, Class::B | Class::C) {
            let _ = writeln!(report, "{} {}", &name[..3], case_line(case));
        }
        if matches!(class, Class::Optional { .. }) {
            let _ = writeln!(report, "({name}) {}", case_line(case));
        }
        if let Class::Finding(details) = class {
            let pin = KNOWN
                .iter()
                .position(|k| k.query == case.query && k.read_cap == case.read_cap);
            let _ = writeln!(
                report,
                "{} {}{}\n{details}",
                if pin.is_some() { "KNOWN" } else { "NEW" },
                case_line(case),
                pin.map(|p| format!(": {}", KNOWN[p].why))
                    .unwrap_or_default()
            );
            match pin {
                Some(p) => pinned_seen[p] = true,
                None => unexpected.push(case.query),
            }
        }
    }
    // Why the cores of the fallbacks fell back, by the reason's kind.
    let mut fallbacks: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, class) in &results {
        if let Class::Fallback(why) = class {
            for why in why {
                *fallbacks.entry(why.token().meaning()).or_default() += 1;
            }
        }
    }
    println!("DIFFERENTIAL: {} queries: {counts:#?}", results.len());
    println!("FALLBACKS, cores by reason: {fallbacks:#?}");
    println!("{report}");
    let stale: Vec<&str> = KNOWN
        .iter()
        .zip(&pinned_seen)
        .filter(|(_, seen)| !**seen)
        .map(|(k, _)| k.query)
        .collect();
    assert!(
        unexpected.is_empty(),
        "{} queries outside the rule of A5 (the report above has each)",
        unexpected.len()
    );
    assert!(stale.is_empty(), "pins that no longer apply: {stale:#?}");
}

/// Adversarial case 17 at read cap 8: the worklist draws rows on no chain
/// under a cut (pinned in `agreement.rs::KNOWN`); the compiled core keeps
/// every row it draws inside the oracle's answer, rule (c) of A5.
#[test]
fn adversarial_case_17_compiled_keeps_to_the_oracle() {
    let case = ADVERSARIAL
        .iter()
        .find(|c| {
            c.query == r#"dir("/mm") { has func { func { func { "kfree" } } } }"#
                && c.read_cap == Some(8)
        })
        .expect("case 17 at read cap 8");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&rt, async {
        let oracle = oracle_rows(&reference_answer(case.fixture, case.query).unwrap());
        let index = crate::test_util::get_shared_index(case.fixture).await;
        let new = run(index, case, TieOrder::AsWritten, true).await.unwrap();
        assert_eq!(new.compiled, 1, "{new:?}");
        assert_eq!(
            within(&new.rows, &oracle, !new.cut),
            None,
            "new {new:?}, oracle {oracle:?}"
        );
    });
}

/// THE ROOT MOVED TO THE SMALLER WALK (unit A4e) answers the same: on the
/// escalation fixture, `mod("modx") { some { "lock" } }` is read from
/// `"lock"` under an extent budget of 12 (what the module holds takes 10 of
/// it) and from `mod("modx")` under the default budgets; both answers are
/// whole and the same, and the same as the worklist's and the oracle's.
#[test]
fn a_root_moved_to_its_smaller_walk_answers_the_same() {
    let case = Case {
        test: "a_root_moved_to_its_smaller_walk_answers_the_same",
        fixture: crate::test_util::TEST_INPUT_ESCALATION,
        query: r#"mod("modx") { some { "lock" } }"#,
        read_cap: None,
        probe_cap: None,
    };
    let rt = tokio::runtime::Runtime::new().unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&rt, async {
        let oracle = oracle_rows(&reference_answer(case.fixture, case.query).unwrap());
        let index = || crate::test_util::get_shared_index(case.fixture);
        let small = crate::plan::Budgets {
            extent_walk: 12,
            ..crate::plan::Budgets::default()
        };
        let moved = run_with(index().await, &case, TieOrder::AsWritten, true, Some(small))
            .await
            .unwrap();
        let stayed = run(index().await, &case, TieOrder::AsWritten, true)
            .await
            .unwrap();
        let worklist = run(index().await, &case, TieOrder::AsWritten, false)
            .await
            .unwrap();
        assert_eq!(moved.compiled, 1, "{moved:?}");
        assert_eq!(stayed.compiled, 1, "{stayed:?}");
        assert!(!moved.cut && !stayed.cut, "{moved:?} {stayed:?}");
        assert!(!moved.rows.is_empty(), "{moved:?}");
        assert_eq!(moved.rows, stayed.rows);
        assert_eq!(moved.rows, worklist.rows);
        assert_eq!(
            within(&moved.rows, &oracle, true),
            None,
            "{moved:?} {oracle:?}"
        );
    });
}
