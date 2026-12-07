//! AN ENGINE RUN AS THE ORACLE READS IT: the rows of a run by the span
//! each answer node names, whether it is cut (a `Truncation` warning, as in
//! `agreement.rs`), its notices and how its cores were read; the oracle's
//! answer of a case given its runs (over the layers they made, unit L1);
//! and the rule a run is held to: where it is whole, its rows are the
//! oracle's; where it is cut, every row is one of the oracle's ([`within`]).
//! What the tests of `reference_answer` and the corpus measurements
//! (`a5.rs`) read.

use super::agreement::engine_rows;
use super::corpus::{Case, ADVERSARIAL};
use super::{made_layers, reference_answer, reference_answer_layered, MadeLayers, ReferenceAnswer};
use crate::cfg::ControlFlowGraph;
use crate::diagnostic::DiagnosticKind;
use crate::execution_context::{ExecutionContext, TieBreak, TieOrder};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

pub(super) type Rows = BTreeMap<(usize, usize), BTreeSet<i64>>;

/// One engine run, as the rule reads it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Answer {
    pub(super) rows: Rows,
    pub(super) cut: bool,
    /// Cores the compiled core answered.
    pub(super) compiled: usize,
    /// Cores of two or more statements the placements of the run hold:
    /// every one of them is compiled.
    pub(super) cores: usize,
    /// Cores read in stages (unit G1a).
    pub(super) staged: usize,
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
) -> anyhow::Result<Answer> {
    run_with(index, case, order, None).await
}

/// [`run`] with the walk budgets given (unit A5's small-budget run).
pub(super) async fn run_with(
    index: index::db_diesel::Index,
    case: &Case,
    order: TieOrder,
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
        cores: ctx
            .compiled
            .placements
            .iter()
            .flat_map(|(tree, placed)| placed.cores.iter().filter(move |c| c.tree == *tree))
            .filter(|c| c.statements.len() > 1)
            .count(),
        staged: ctx.compiled.stagings.len(),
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
/// the same ones (a materialisation is the same under every tie order;
/// when it is not, that is said, not compared).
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

/// Adversarial case 17 at read cap 8: the compiled core keeps every row it
/// draws inside the oracle's answer, rule (c) of A5.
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
        let new = run(index, case, TieOrder::AsWritten).await.unwrap();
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
/// whole and the same, and the same as the oracle's.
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
        let moved = run_with(index().await, &case, TieOrder::AsWritten, Some(small))
            .await
            .unwrap();
        let stayed = run(index().await, &case, TieOrder::AsWritten)
            .await
            .unwrap();
        assert_eq!(moved.compiled, 1, "{moved:?}");
        assert_eq!(stayed.compiled, 1, "{stayed:?}");
        assert!(!moved.cut && !stayed.cut, "{moved:?} {stayed:?}");
        assert!(!moved.rows.is_empty(), "{moved:?}");
        assert_eq!(moved.rows, stayed.rows);
        assert_eq!(
            within(&moved.rows, &oracle, true),
            None,
            "{moved:?} {oracle:?}"
        );
    });
}
