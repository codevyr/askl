//! A LABEL USE IS GIVEN ITS LABEL'S ROWS (unit C1), with the switch of unit
//! A4 on.  `13-a7-plan.md` §2(b); `7-ir.md` §10.
//!
//! A statement whose sources are all label uses (`#x`, `use("x")`, joined by
//! `union`) is GIVEN its rows: its labels' statements, in earlier top-level
//! statements, are answered whole before its tree starts (unit C5), and the
//! use's rows are theirs, filtered by the use's own words, in SQL.  That is
//! the read [`crate::verb::Selector::derive_from_provider`] makes, made here
//! without a notification, issued as [`Step::Given`].  Two places:
//!
//! - **In a core the compiler takes** ([`give_before_placement`]): right
//!   after wave 0, before the tree is placed, as the plan's `stage=before`
//!   operand read.  Its rows are counted for the plan
//!   ([`crate::plan::build::counts_of`]) and bound into the core's read as
//!   the statement's ids, as a statement the placement reads by itself is
//!   (`compiled::Nodes::given`).  The read keeps the rows only (no
//!   neighbour families): the core's read-back reads the families of what
//!   the core kept.
//!
//!   A CUT LABEL (its statement's answer was cut, a lower bound) gives the
//!   rows it has.  They are bound into the core's read as a test (the
//!   statement's rows must be among them), and every statement of the core
//!   is then cut, "at least N": a missing row of the label may hold matches
//!   the read did not see.  `7-ir.md` §10.4 would fuse the label's own
//!   definition into the core's read as the test, which makes the read
//!   exact wherever it is anchored; that reads another tree's statement
//!   inside this one and is not done here.  OPEN (C1).
//! - **A lone label use** (a core of one, or a statement drawn by itself;
//!   [`give_lone`]): after the tree's compiled cores, before its worklist,
//!   with the scopes and family demands a notification's read has, so its
//!   rows and families are what the notification gave.  Its worklist then
//!   sends it no notification from its labels.
//!
//! A label use in a core the compiler leaves to the worklist (with `all`,
//! `search`, `loc` or a layer beside it, or a stopped plan) takes its rows
//! by notification, as before.

use super::*;
use crate::execution_context::selector_state_with;
use crate::plan::{Op, Source};
use index::db_diesel::FamilyDemand;

/// What a label use was given before its tree was placed.
#[derive(Debug, Clone)]
pub struct Given {
    /// Its rows: its labels' rows that pass its own words.
    pub ids: Vec<SymbolInstanceId>,
    /// A label it reads was cut, or the read was: a lower bound.
    pub cut: bool,
}

/// Whether every source of `statement` is a label use, and it has one.
pub(crate) fn uses_labels_only(statement: &Statement) -> bool {
    let mut sources = statement
        .command()
        .all_verbs()
        .filter(|v| v.is_source())
        .peekable();
    sources.peek().is_some() && sources.all(|v| v.label_used().is_some())
}

/// The statements whose labels give `statement` its rows: its label uses'
/// providers, each once, in the order of its dependencies.
fn providers(statement: &Statement) -> Vec<Rc<Statement>> {
    let mut out: Vec<Rc<Statement>> = Vec::new();
    for d in statement
        .get_state()
        .dependencies
        .iter()
        .filter(|d| d.dependency_role == DependencyRole::User)
    {
        if !out.iter().any(|p| Rc::ptr_eq(p, &d.dependency)) {
            out.push(d.dependency.clone());
        }
    }
    out
}

/// The label uses of tree `tree` (by position) whose core the compiler can
/// take: a core of two or more statements in which every other statement
/// is one the compiler reads (no source, no layer, one predicate).  Read
/// from the IR, which counts nothing; whether the plan then stops at the
/// core is decided after it is placed, and a stopped core falls back to
/// the worklist, which notifies the use as before.
fn in_cores_taken(statements: &[Rc<Statement>], root: &Statement, tree: usize) -> Vec<usize> {
    let root_key = root as *const Statement as usize;
    let (ir, _) = crate::plan::build::of_statements_under(statements, root_key);
    let mut out = Vec::new();
    for (members, _) in crate::plan::place::cores(&ir, tree) {
        if members.len() < 2 {
            continue;
        }
        let takes = members.iter().all(|&v| {
            let statement = &statements[v - 1];
            let Some(op) = ir.statement(v) else {
                return false;
            };
            if op.operands.is_empty() {
                return !statement.command().has_layer_spec()
                    && statement.predicate().refinement().is_some();
            }
            uses_labels_only(statement)
                && op.operands.iter().all(|&o| {
                    matches!(
                        ir.get(o),
                        Some(Op::Operand(operand))
                            if matches!(operand.source, Source::Label { provider: Some(_) })
                    )
                })
        });
        if takes {
            out.extend(
                members
                    .iter()
                    .filter(|&&v| uses_labels_only(&statements[v - 1])),
            );
        }
    }
    out
}

/// THE OPERAND READ OF A LABEL USE IN A CORE THE COMPILER TAKES, made right
/// after wave 0 of tree `tree`, before it is placed: for each such use, its
/// labels' rows filtered by its own words ([`find_symbol_by_instance_id`],
/// the read a notification derives it with), its rows only.  With no words
/// of its own it is its labels' rows and nothing is read.  What it gives is
/// kept in [`super::compiled::CompiledFacts::given`].
pub(super) async fn give_before_placement(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statements: &[Rc<Statement>],
    root: &Statement,
    tree: usize,
) -> Result<(), pest::error::Error<Rule>> {
    for v in in_cores_taken(statements, root, tree) {
        let statement = &statements[v - 1];
        let mut ids: Vec<SymbolInstanceId> = Vec::new();
        let mut cut = false;
        for provider in providers(statement) {
            let Some(rows) = provider.get_selection(ctx) else {
                continue;
            };
            match rows.instance_ids() {
                Operand::Whole(rows) => ids.extend(rows.into_ids()),
                Operand::Cut(rows) => {
                    cut = true;
                    ids.extend(rows.legacy_cut_ids().iter().copied());
                }
            }
        }
        let mut ids = index::db_diesel::canonical_ids(ids);
        if !statement.predicate().filter_parts().is_empty() {
            let none = FamilyDemand {
                refs: None,
                has: false,
                listing: None,
            };
            let issuer = Issuer {
                statement: Some(statement_key(statement)),
                step: Step::Given,
            };
            let rows = issued_for(
                issuer,
                crate::verb::find_symbol_by_instance_id(
                    &cfg.index,
                    statement.predicate(),
                    &ids,
                    ScopeContext::Absent,
                    ScopeContext::Absent,
                    FamilyDemands {
                        parent: none,
                        children: none,
                    },
                    ReadBound::of(&ctx.eph, false),
                    &ctx.eph,
                ),
            )
            .await
            .map_err(|e| {
                pest::error::Error::new_from_span(
                    pest::error::ErrorVariant::CustomError {
                        message: format!("Failed to read a label's rows: {e}"),
                    },
                    statement.command().query_statement_span().as_pest_span(),
                )
            })?;
            cut |= rows.cut();
            ids = match rows.instance_ids() {
                Operand::Whole(rows) => rows.into_ids(),
                Operand::Cut(rows) => rows.legacy_cut_ids().to_vec(),
            };
        }
        ctx.compiled
            .given
            .insert(statement_key(statement), Given { ids, cut });
    }
    Ok(())
}

/// THE LONE LABEL USES OF A TREE (`statements`, its members), given their
/// rows after its compiled cores and before its worklist: every statement
/// that uses labels only and is neither in a compiled core nor in a core
/// left to the worklist.  Each of its label uses derives from its label's
/// statement as a notification would have it derive (the same read, with
/// the same scopes, family demands and bound, made at the same point), and
/// says a cut as the notification says it.
pub(super) async fn give_lone(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statements: &[Rc<Statement>],
    in_fallbacks: &HashSet<usize>,
) -> Result<(), pest::error::Error<Rule>> {
    for statement in statements {
        let key = statement_key(statement);
        if !uses_labels_only(statement) || ctx.compiled.is_final(key) || in_fallbacks.contains(&key)
        {
            continue;
        }
        let parent_scope = build_parent_scope(statement, ctx);
        let children_scope = build_children_scope(statement, ctx);
        let demands = build_family_demands(statement);
        let bound = ReadBound::of(
            &ctx.eph,
            !either_side_scoped(&parent_scope, &children_scope),
        );
        let command = statement.command();
        let mut cut_said = false;
        for provider in providers(statement) {
            if !provider.command().has_selectors() || provider.get_selection(ctx).is_none() {
                continue;
            }
            let labels = provider.command().get_labels();
            for selector in command.selectors() {
                if !selector.get_label().is_some_and(|l| labels.contains(&l)) {
                    continue;
                }
                let issuer = Issuer {
                    statement: Some(key),
                    step: Step::Given,
                };
                let selection = issued_for(
                    issuer,
                    selector.derive_from_provider(
                        ctx,
                        &cfg.index,
                        &provider,
                        statement.predicate(),
                        parent_scope.clone(),
                        children_scope.clone(),
                        demands,
                        bound,
                    ),
                )
                .await
                .map_err(|e| {
                    pest::error::Error::new_from_span(
                        pest::error::ErrorVariant::CustomError {
                            message: format!("Failed to derive selection: {}", e),
                        },
                        selector.span(),
                    )
                })?;
                if selection.as_ref().is_some_and(|sel| sel.cut()) && !cut_said {
                    cut_said = true;
                    statement
                        .get_state_mut()
                        .warnings
                        .push(Diagnostic::incomplete(crate::span::Span::from_pest(
                            selector.span(),
                            command.span().input(),
                        )));
                }
                selector_state_with(&mut ctx.registry, selector, |state| {
                    state.set_selection_reporting_change(selection)
                });
            }
        }
        ctx.compiled.lone.insert(key);
    }
    Ok(())
}
