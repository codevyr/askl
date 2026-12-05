//! A SOURCE GIVES ITS STATEMENT'S ROWS (units C1 and C3), with the switch
//! of unit A4 on.  `13-a7-plan.md` §2(b); `7-ir.md` §10.  Two sources, one
//! law, two reads:
//!
//! - A LABEL USE IS GIVEN ITS LABEL'S ROWS (unit C1).
//! - A MATERIALISED SOURCE GIVES ITS LAYER'S ROWS (unit C3).
//!
//! # A label use (unit C1)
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
//! # A materialised source (unit C3)
//!
//! A statement whose sources are all materialised (`search(…)`, `loc(…)`,
//! `layer { … }`, joined by `union`) has as its rows THE ROWS OF THE LAYERS
//! ITS TREE MADE FOR IT IN PHASE M that pass its own words: the rows its own
//! read (phase R, `Command::compute_selection`) lists by the layers' ids.
//! In a core the compiler takes they are read right after wave 0, before
//! the tree is placed ([`give_before_placement`], [`Step::Given`]), by the
//! statement's filter conjunction and the test "in one of these layers"
//! ([`index::db_diesel::InstanceLayerMixin`]), to the probe cap, as a
//! wave-0 probe reads a statement's own words:
//!
//! - **few** (within the probe cap): whole, and given as a label use's rows
//!   are: counted exact for the plan, bound into the core's read as ids;
//! - **many** (past the probe cap): nothing is bound.  The statement's
//!   predicate in the core's read is its conjunction AND its layers
//!   ([`Layered::predicate`]), so the core's one read reads the layer's rows
//!   by the layers' ids: as its root's own rows (bounded by the root
//!   budget), or as the test of the rows a walk reaches.  Counted "more
//!   than the probe cap" for the plan.
//!
//! The statement's own read (phase R) is not made: what it would have said
//! that a user sees, "matched no symbols", is said from this read, and the
//! layer's own notice (a `search` cut at its `limit`) from phase M, as
//! before.  A layer is the source as it was materialised: a `search` cut at
//! its `limit` gives the rows its layer holds, whole for the core, as the
//! worklist reads it.
//!
//! # A union of the two (unit X2)
//!
//! A statement that joins label uses and materialised sources under one
//! `union` is given THE UNION OF THEIR ROWS ([`give_union`]): each operand
//! read by its own kind's read, the layers to the probe cap, the labels by
//! id under its words.  Within the cap it is given the union of the ids (cut
//! when a label is); past it its predicate in the core's read is its words
//! AND (in these layers OR one of these label rows).  A union with `all` is
//! `all`, and nothing is read for it here (unit C2 walks to it).
//!
//! A source in a core the compiler leaves to the worklist (a stopped plan,
//! or a core with the unit `_` beside a name) takes its rows as before: a
//! label use by notification, a materialised source by its own read.

use super::*;
use crate::execution_context::selector_state_with;
use crate::plan::{Ir, Op, Source};
use index::db_diesel::{FamilyDemand, InstanceLayerMixin, NodePredicate, SymbolInstanceIdMixin};

/// What a label use was given before its tree was placed.
#[derive(Debug, Clone)]
pub struct Given {
    /// Its rows: its labels' rows that pass its own words.
    pub ids: Vec<SymbolInstanceId>,
    /// A label it reads was cut, or the read was: a lower bound.
    pub cut: bool,
}

/// A materialised source's rows too many to give (past the probe cap, unit
/// C3): the core's read reads them by their layers.
#[derive(Debug, Clone)]
pub struct Layered {
    /// The statement's rows in the core's read: its filter conjunction and
    /// "in one of the layers its tree made for it" (for a union with label
    /// uses, unit X2: "or one of the labels' rows").
    pub predicate: NodePredicate,
    /// A label of the union was cut (unit X2): its missing rows may hold
    /// matches the read did not see, so every statement of the core is cut.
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

/// How the compiler takes one statement of a core, by its sources: none
/// (its words are one predicate), all label uses, all materialised, label
/// uses and materialised sources joined under `union` (unit X2), or any of
/// them with `all`, which is `all`.  `None`: a statement it does not take
/// (its words are no one predicate: the unit `_` beside a name).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Taken {
    Words,
    Labels,
    Materialised,
    /// Label uses and materialised sources under one `union`: given both
    /// operands' rows ([`give_union`]).
    Union,
    /// `all`, alone or under `union` with other sources: a union with `all`
    /// is `all`, walked to with the statement's words as the test (unit C2).
    All,
}

fn taken(ir: &Ir, v: crate::plan::Value, statement: &Statement) -> Option<Taken> {
    let op = ir.statement(v)?;
    let sources: Vec<Source> = op
        .operands
        .iter()
        .filter_map(|&o| match ir.get(o) {
            Some(Op::Operand(operand)) => Some(operand.source),
            _ => None,
        })
        .collect();
    if sources.is_empty() {
        return (!statement.command().has_layer_spec()
            && statement.predicate().refinement().is_some())
        .then_some(Taken::Words);
    }
    if sources.contains(&Source::All) {
        return Some(Taken::All);
    }
    let label = |s: &Source| matches!(s, Source::Label { provider: Some(_) });
    if sources.iter().all(label) {
        return uses_labels_only(statement).then_some(Taken::Labels);
    }
    if sources.iter().all(|s| *s == Source::Materialised) {
        return Some(Taken::Materialised);
    }
    sources
        .iter()
        .all(|s| label(s) || *s == Source::Materialised)
        .then_some(Taken::Union)
}

/// Whether the compiler takes statement `v` (`statement`) of a core.
#[cfg(test)]
pub(crate) fn takes(ir: &Ir, v: crate::plan::Value, statement: &Statement) -> bool {
    taken(ir, v, statement).is_some()
}

/// The statements of tree `tree` (by position) whose sources give them
/// their rows, in the cores the compiler can take: a core of two or more
/// statements every one of which it takes ([`taken`]).  Each with how it is
/// taken: [`Taken::Labels`], [`Taken::Materialised`] or [`Taken::Union`].  Read from the IR,
/// which counts nothing; whether the plan then stops at the core is decided
/// after it is placed, and a stopped core falls back to the worklist, which
/// answers it as before.
fn in_cores_taken(
    statements: &[Rc<Statement>],
    root: &Statement,
    tree: usize,
) -> Vec<(usize, Taken)> {
    let root_key = root as *const Statement as usize;
    let (ir, _) = crate::plan::build::of_statements_under(statements, root_key);
    let mut out = Vec::new();
    for (members, _) in crate::plan::place::cores(&ir, tree) {
        if members.len() < 2 {
            continue;
        }
        let how: Option<Vec<Taken>> = members
            .iter()
            .map(|&v| taken(&ir, v, &statements[v - 1]))
            .collect();
        let Some(how) = how else {
            continue;
        };
        out.extend(
            members
                .iter()
                .zip(how)
                .filter(|(_, how)| {
                    matches!(how, Taken::Labels | Taken::Materialised | Taken::Union)
                })
                .map(|(&v, how)| (v, how)),
        );
    }
    out
}

/// THE READS THAT GIVE A STATEMENT ITS SOURCES' ROWS IN A CORE THE COMPILER
/// TAKES, made right after wave 0 of tree `tree`, before it is placed, each
/// issued as [`Step::Given`]; what each gives is kept in
/// [`super::compiled::CompiledFacts::given`] (and, for a layer too large to
/// give, [`super::compiled::CompiledFacts::layered`]):
///
/// - a label use (unit C1): its labels' rows filtered by its own words
///   ([`find_symbol_by_instance_id`], the read a notification derives it
///   with), its rows only.  With no words of its own it is its labels' rows
///   and nothing is read.
/// - a materialised source (unit C3, [`give_layer`]): its layers' rows that
///   pass its words, to the probe cap.
pub(super) async fn give_before_placement(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statements: &[Rc<Statement>],
    root: &Statement,
    tree: usize,
) -> Result<(), pest::error::Error<Rule>> {
    for (v, how) in in_cores_taken(statements, root, tree) {
        let statement = &statements[v - 1];
        match how {
            Taken::Materialised => give_layer(ctx, cfg, statement).await?,
            Taken::Union => give_union(ctx, cfg, statement).await?,
            _ => {
                let (ids, cut) = labels_rows(ctx, statement);
                let given = labels_rows_under_words(ctx, cfg, statement, ids, cut).await?;
                ctx.compiled.given.insert(statement_key(statement), given);
            }
        }
    }
    Ok(())
}

/// The rows the labels `statement` uses hold, each label's statement read
/// whole or cut (a cut one gives the rows it has, and the union is cut),
/// with no word of the use applied.
fn labels_rows(ctx: &ExecutionContext, statement: &Statement) -> (Vec<SymbolInstanceId>, bool) {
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
    (index::db_diesel::canonical_ids(ids), cut)
}

/// The label rows `ids` (cut when `cut`) that pass `statement`'s own words,
/// read by id ([`find_symbol_by_instance_id`], the read a notification
/// derives a label use with), its rows only; with no words of its own they
/// are its rows and nothing is read.
async fn labels_rows_under_words(
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
    statement: &Rc<Statement>,
    ids: Vec<SymbolInstanceId>,
    cut: bool,
) -> Result<Given, pest::error::Error<Rule>> {
    if statement.predicate().filter_parts().is_empty() {
        return Ok(Given { ids, cut });
    }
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
    .map_err(|e| failed_to_read(statement, "a label's rows", e))?;
    let cut = cut || rows.cut();
    let ids = match rows.instance_ids() {
        Operand::Whole(rows) => rows.into_ids(),
        Operand::Cut(rows) => rows.legacy_cut_ids().to_vec(),
    };
    Ok(Given { ids, cut })
}

fn failed_to_read(statement: &Statement, what: &str, e: anyhow::Error) -> pest::error::Error<Rule> {
    pest::error::Error::new_from_span(
        pest::error::ErrorVariant::CustomError {
            message: format!("Failed to read {what}: {e}"),
        },
        statement.command().query_statement_span().as_pest_span(),
    )
}

/// THE READ OF A MATERIALISED SOURCE'S LAYER (unit C3): the instances of the
/// layers its tree made for `statement` in phase M that pass its filter
/// conjunction, to the probe cap (the bounded read a wave-0 probe makes of
/// a statement's own words, its predicate the conjunction and the layers).
/// Within the cap they are its rows, whole, given as a label use's are;
/// past it nothing is given, and the core's read reads the layers by their
/// ids ([`Layered`]).  A statement whose tree made it no layer (no project
/// is visible) is given no rows; its own read says why.
async fn give_layer(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statement: &Rc<Statement>,
) -> Result<(), pest::error::Error<Rule>> {
    let key = statement_key(statement);
    match layer_rows(ctx, cfg, statement).await? {
        LayerRows::None => {
            ctx.compiled.given.insert(
                key,
                Given {
                    ids: Vec::new(),
                    cut: false,
                },
            );
        }
        LayerRows::Few(ids) => {
            ctx.compiled.layer_matched.insert(key, !ids.is_empty());
            ctx.compiled.given.insert(key, Given { ids, cut: false });
        }
        LayerRows::Many { words, layers } => {
            ctx.compiled.layer_matched.insert(key, true);
            let mut parts = words;
            parts.push(layers);
            ctx.compiled.layered.insert(
                key,
                Layered {
                    predicate: NodePredicate::and(parts),
                    cut: false,
                },
            );
        }
    }
    Ok(())
}

/// What the read of a materialised source's layers found.
enum LayerRows {
    /// Its tree made it no layer (no project is visible).
    None,
    /// Within the probe cap: its rows, whole.
    Few(Vec<SymbolInstanceId>),
    /// Past the probe cap: the statement's words (its filter terms) and the
    /// test "in one of its layers", for the core's read to read them by.
    Many {
        words: Vec<index::db_diesel::CompositeFilter>,
        layers: index::db_diesel::CompositeFilter,
    },
}

/// The read of the layers its tree made for `statement` in phase M, under
/// its filter conjunction, to the probe cap (unit C3), issued as
/// [`Step::Given`].
async fn layer_rows(
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
    statement: &Rc<Statement>,
) -> Result<LayerRows, pest::error::Error<Rule>> {
    let key = statement_key(statement);
    let layers = ctx
        .compiled
        .layers_made
        .get(&key)
        .cloned()
        .unwrap_or_default();
    if layers.is_empty() {
        return Ok(LayerRows::None);
    }
    let words = statement.predicate().filter_parts().to_vec();
    let layers = index::db_diesel::CompositeFilter::leaf(InstanceLayerMixin::new(&layers));
    let mut parts = words.clone();
    parts.push(layers.clone());
    let predicate = NodePredicate::and(parts);
    let issuer = Issuer {
        statement: Some(key),
        step: Step::Given,
    };
    let outcome = issued_for(
        issuer,
        cfg.index
            .probe_instance_ids(&predicate, Vec::new(), ctx.probe_cap, &ctx.eph),
    )
    .await
    .map_err(|e| failed_to_read(statement, "a layer's rows", e))?;
    Ok(match outcome {
        index::db_diesel::ProbeOutcome::Resolved(ids) => LayerRows::Few(ids.into_ids()),
        index::db_diesel::ProbeOutcome::Capped => LayerRows::Many { words, layers },
    })
}

/// A UNION OF SOURCES GIVES THE UNION OF THEIR ROWS (unit X2): a statement
/// that joins label uses and materialised sources under one `union` reads
/// each operand by its own kind's read, the layers first ([`layer_rows`],
/// to the probe cap), then the labels' rows under its words
/// ([`labels_rows_under_words`]):
///
/// - the layers within the probe cap: it is given the union of both ids,
///   counted exact; a cut label makes it cut, as a cut label use is (its
///   known rows bound as a test, every statement of the core "at least N");
/// - the layers past it: nothing is bound, and its predicate in the core's
///   read is its words AND (in one of these layers OR one of the labels'
///   rows) ([`Layered`]; the labels' rows unfiltered, since the words are
///   in the predicate), counted "more than the probe cap"; a cut label makes
///   every statement of the core cut.
///
/// What its own read would have said "matched no symbols" of (its
/// materialised operands, [`Command::own_read_notices`]) is said from the
/// layers' read, as for a materialised source alone (unit C3).
async fn give_union(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statement: &Rc<Statement>,
) -> Result<(), pest::error::Error<Rule>> {
    let key = statement_key(statement);
    let (labels, cut) = labels_rows(ctx, statement);
    match layer_rows(ctx, cfg, statement).await? {
        LayerRows::Many { words, layers } => {
            ctx.compiled.layer_matched.insert(key, true);
            let mut parts = words;
            parts.push(if labels.is_empty() {
                layers
            } else {
                index::db_diesel::CompositeFilter::or(vec![
                    layers,
                    index::db_diesel::CompositeFilter::leaf(SymbolInstanceIdMixin::new(&labels)),
                ])
            });
            ctx.compiled.layered.insert(
                key,
                Layered {
                    predicate: NodePredicate::and(parts),
                    cut,
                },
            );
        }
        few => {
            let mut ids = match few {
                LayerRows::Few(ids) => {
                    ctx.compiled.layer_matched.insert(key, !ids.is_empty());
                    ids
                }
                _ => Vec::new(),
            };
            let given = labels_rows_under_words(ctx, cfg, statement, labels, cut).await?;
            ids.extend(given.ids);
            ctx.compiled.given.insert(
                key,
                Given {
                    ids: index::db_diesel::canonical_ids(ids),
                    cut: given.cut,
                },
            );
        }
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
