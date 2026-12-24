//! A SOURCE GIVES ITS STATEMENT'S ROWS (units C1 and C3).  `13-a7-plan.md` §2(b); `7-ir.md` §10.  Two sources, one
//! law, two reads:
//!
//! - A LABEL USE IS GIVEN THE ROWS ITS LABEL HOLDS (units C1, U4b, M3).
//! - A MATERIALISED SOURCE GIVES ITS LAYER'S ROWS (unit C3).
//!
//! # A label use (units C1, U4b, M3)
//!
//! A statement whose sources are all label uses (`#x`, `use("x")`, joined by
//! `union`) is GIVEN its rows: its labels' statements, in earlier top-level
//! statements, are answered before its tree starts (unit C5).  A LABEL USE
//! IS A STATEMENT LIKE ANY OTHER (`DECISIONS.md` §4h, "A label use stands
//! for instances; `symbol` widens it"): a label holds what its statements
//! stood for and ended with, each kept row's thing whole (a container with
//! all its places; every instance of a symbol a statement that says
//! `symbol` ended with; [`crate::verb::Held`], [`labels_held`]).  An
//! unmarked use stands for those instances, a use that says `symbol` for
//! their symbols, every row of them (unit U4b's read, now asked for by the
//! mark).  Its rows are those that pass its own words, in SQL
//! ([`LabelRowsMixin`]), and its braces are judged on one of what it stands
//! for.  Two places:
//!
//! - **In a core the compiler takes** ([`give_before_placement`]): right
//!   after wave 0, before the tree is placed, as the plan's `stage=before`
//!   operand read, read as a materialised source's layer is (below), the
//!   test "a row the label holds" in place of "in one of these
//!   layers": within the probe cap its rows are given, counted exact and
//!   bound into the core's read as the statement's ids
//!   (`compiled::Nodes::given`); past it nothing is bound, and the
//!   statement's predicate in the core's read is its words AND that test
//!   ([`Layered`]), counted "more than the probe cap".
//!
//!   A CUT LABEL (its statement's answer was cut, a lower bound) gives the
//!   rows it has: a lower bound of what the label holds.  Within the probe
//!   cap their rows are bound into the core's read as a test (the
//!   statement's rows must be among them); past it they are the test of the
//!   predicate; either way every statement of the core is then cut, "at
//!   least N": a missing row of the label may hold matches the read did
//!   not see.  `7-ir.md` §10.4 would fuse the label's own definition into
//!   the core's read as the test, which makes the read exact wherever it is
//!   anchored; that reads another tree's statement inside this one and is
//!   not done here.  OPEN (C1).
//! - **A lone label use** (a core of one, or a statement drawn by itself;
//!   [`give_lone`]): after the tree's compiled cores, by
//!   [`crate::verb::Selector::derive_from_provider`]: the statement's own
//!   read of its words AND "a row the label holds", with its scopes,
//!   family demands and bound, so its rows come with its families and the
//!   read cap (in symbols) and the row budget bound it as any statement's.
//!   A lone statement that joins label uses and other sources under `union`
//!   has its other sources' rows from its own read (phase R) and its label
//!   uses' rows from here.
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
//! its `limit` gives the rows its layer holds, whole for the core.
//!
//! # A union of the two (unit X2)
//!
//! A statement that joins label uses and materialised sources under one
//! `union` is given THE UNION OF THEIR ROWS ([`give_union`]): its words AND
//! (in these layers OR a row its labels hold), read to the
//! probe cap as either source alone is.  Within the cap it is given the ids
//! (cut when a label is); past it that is its predicate in the core's read.
//! A union with `all` is
//! `all`, and nothing is read for it here (its probe is its own read, unit
//! E2).
//!
//! A source in a core too big for one read is given its rows the same way:
//! that core is read in stages (unit G1a, [`super::staged`]), and its stages
//! bind them as its one read does.

use super::*;
use crate::execution_context::selector_state_with;
use crate::plan::{Ir, Op, Source};
use crate::verb::Held;
#[cfg(doc)]
use index::db_diesel::LabelRowsMixin;
use index::db_diesel::{InstanceLayerMixin, NodePredicate};

/// What a source gave its statement before its tree was placed, within
/// the probe cap.
#[derive(Debug, Clone)]
pub struct Given {
    /// Its rows: its source's rows (a layer's, or the rows its labels hold)
    /// that pass its own words.
    pub ids: Vec<SymbolInstanceId>,
    /// A label it reads was cut, or the read was: a lower bound.
    pub cut: bool,
}

/// A source's rows too many to give (past the probe cap, units C3, U4b):
/// the core's read reads them by their layers or what their labels hold.
#[derive(Debug, Clone)]
pub struct Layered {
    /// The statement's rows in the core's read: its filter conjunction and
    /// "in one of the layers its tree made for it" or "a row its labels
    /// hold" (for a union, unit X2, either).
    pub predicate: NodePredicate,
    /// A label it reads was cut: its missing rows may hold matches the read
    /// did not see, so every statement of the core is cut.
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
pub(super) fn providers(statement: &Statement) -> Vec<Rc<Statement>> {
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
/// them with `all`, which is `all`.  `None`: a statement it does not take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Taken {
    Words,
    Labels,
    Materialised,
    /// Label uses and materialised sources under one `union`: given both
    /// operands' rows ([`give_union`]).
    Union,
    /// `all`, alone or under `union` with other sources: a union with `all`
    /// is `all`, read with the statement's words as its predicate (unit E2).
    All,
    /// A set expression that compares (unit ST1b): given the rows that pass
    /// its words and its source test ([`give_set`]).
    Set,
}

fn taken(ir: &Ir, v: crate::plan::Value, statement: &Statement) -> Option<Taken> {
    let op = ir.statement(v)?;
    if super::set_value::is_set_statement(statement) {
        return Some(Taken::Set);
    }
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
            && statement.predicate().one_predicate().is_some())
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
/// after it is placed, and a stopped core is read in stages (unit G1a),
/// which bind these rows as its one read does.
fn in_cores_taken(
    statements: &[Rc<Statement>],
    root: &Statement,
    tree: usize,
) -> Vec<(usize, Taken)> {
    let root_key = root as *const Statement as usize;
    let (ir, _) = crate::plan::build::of_statements_under(statements, root_key);
    let mut out = Vec::new();
    for (members, _) in crate::plan::place::cores(&ir, tree) {
        // The compiler takes a core of two or more statements, and one that
        // `no` touches: a `no` statement's component, read in its parent's
        // read, and a core whose statement has a `no` child (unit NO2).
        let touched_by_no = members
            .iter()
            .any(|&v| ir.under_no(v) || super::compiled::has_antijoin(&ir, v));
        if members.len() < 2 && !touched_by_no {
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
                    matches!(
                        how,
                        Taken::Labels | Taken::Materialised | Taken::Union | Taken::Set
                    )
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
/// - a label use (units C1, U4b, M3, [`give_labels`]): the rows its labels
///   hold (with `symbol`, every row of their symbols) that pass its words,
///   to the probe cap.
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
            Taken::Set => give_set(ctx, cfg, statement).await?,
            _ => give_labels(ctx, cfg, statement).await?,
        }
    }
    Ok(())
}

/// What the labels `statement` uses hold ([`Held`]): what each label's
/// statement ended with, and whether one of them was cut (then it is a lower
/// bound).
pub(crate) fn labels_held(ctx: &ExecutionContext, statement: &Statement) -> Held {
    let mut held = Held::default();
    for provider in providers(statement) {
        if let Some(rows) = provider.get_selection(ctx) {
            held.add(&provider, &rows);
        }
    }
    held
}

/// A LABEL USE STANDS FOR WHAT ITS LABEL HOLDS (units U4b, M3): its rows
/// are the visible rows its labels hold (with `symbol`, every row of their
/// symbols) that pass its own words, read as a materialised source's are
/// ([`source_rows`]), the test "a row the label holds" ([`Held::test`]) in
/// place of "in one of these layers": within the probe cap they are given
/// as ids, counted exact; past it its predicate in the core's read is its
/// words AND that test ([`Layered`]), so the core's one read reads them as
/// its root's own rows (bounded by the root budget) or as the test of the
/// rows a walk reaches.  A cut label makes it cut either way.
async fn give_labels(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statement: &Rc<Statement>,
) -> Result<(), pest::error::Error<Rule>> {
    let key = statement_key(statement);
    let held = labels_held(ctx, statement);
    if held.is_empty() {
        ctx.compiled.given.insert(
            key,
            Given {
                ids: Vec::new(),
                cut: held.cut(statement.stands_for_symbols()),
            },
        );
        return Ok(());
    }
    let test = held.test(statement.stands_for_symbols());
    let rows = source_rows(ctx, cfg, statement, test, "a label's rows").await?;
    give(ctx, key, rows, held.cut(statement.stands_for_symbols()));
    Ok(())
}

/// The rows of `statement` whose source test is `source` (its layers, its
/// labels' symbols, or either) that pass its filter conjunction, to the
/// probe cap (the bounded read a wave-0 probe makes of a statement's own
/// words), issued as [`Step::Given`].
async fn source_rows(
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
    statement: &Rc<Statement>,
    source: index::db_diesel::CompositeFilter,
    what: &str,
) -> Result<SourceRows, pest::error::Error<Rule>> {
    let mut parts = statement.predicate().filter_parts().to_vec();
    parts.push(source);
    let predicate = NodePredicate::and(parts);
    let issuer = Issuer {
        statement: Some(statement_key(statement)),
        step: Step::Given,
    };
    let outcome = issued_for(
        issuer,
        cfg.index
            .probe_instance_ids(&predicate, ctx.probe_cap, &ctx.eph),
    )
    .await
    .map_err(|e| failed_to_read(statement, what, e))?;
    Ok(match outcome {
        index::db_diesel::ProbeOutcome::Resolved(ids) => SourceRows::Few(ids.into_ids()),
        index::db_diesel::ProbeOutcome::Capped(_) => SourceRows::Many(predicate),
    })
}

/// What [`source_rows`] found.
enum SourceRows {
    /// Within the probe cap: its rows, whole.
    Few(Vec<SymbolInstanceId>),
    /// Past it: the predicate the core's read reads them by, the
    /// statement's words and its source test.
    Many(NodePredicate),
}

fn failed_to_read(statement: &Statement, what: &str, e: anyhow::Error) -> pest::error::Error<Rule> {
    statement
        .command()
        .failed(format!("Failed to read {what}: {e}"))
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
    let Some(layers) = layers_leaf(ctx, statement) else {
        ctx.compiled.given.insert(
            key,
            Given {
                ids: Vec::new(),
                cut: false,
            },
        );
        return Ok(());
    };
    let rows = source_rows(ctx, cfg, statement, layers, "a layer's rows").await?;
    ctx.compiled.layer_matched.insert(key, matched(&rows));
    give(ctx, key, rows, false);
    Ok(())
}

/// What a source's rows read to the probe cap give its statement: within
/// the cap, its ids; past it, the predicate the core's read reads them by
/// ([`Layered`]).  `cut`: a label it reads was cut.  A layer's read says
/// whether the layer's rows matched its words.
fn give(ctx: &mut ExecutionContext, key: usize, rows: SourceRows, cut: bool) {
    match rows {
        SourceRows::Few(ids) => {
            ctx.compiled.given.insert(key, Given { ids, cut });
        }
        SourceRows::Many(predicate) => {
            ctx.compiled.layered.insert(key, Layered { predicate, cut });
        }
    }
}

/// The test "in one of the layers its tree made for `statement` in phase
/// M" (unit C3), when it made any (none when no project is visible).
fn layers_leaf(
    ctx: &ExecutionContext,
    statement: &Rc<Statement>,
) -> Option<index::db_diesel::CompositeFilter> {
    let layers = ctx
        .compiled
        .layers_made
        .get(&statement_key(statement))
        .cloned()
        .unwrap_or_default();
    (!layers.is_empty())
        .then(|| index::db_diesel::CompositeFilter::leaf(InstanceLayerMixin::new(&layers)))
}

/// Whether a layer's rows matched its statement's words, for the notice its
/// own read would have given (unit C3).
fn matched(rows: &SourceRows) -> bool {
    match rows {
        SourceRows::Few(ids) => !ids.is_empty(),
        SourceRows::Many(_) => true,
    }
}

/// A UNION OF SOURCES GIVES THE UNION OF THEIR ROWS (unit X2): a statement
/// that joins label uses and materialised sources under one `union` is
/// given the rows that pass its words and are in one of its layers OR held
/// by one of its labels (units U4b, M3), read to the probe cap as either
/// source alone is ([`source_rows`]): within it, the ids, counted exact;
/// past it, that predicate in the core's read ([`Layered`]), counted "more
/// than the probe cap".  A cut label makes every statement of the core cut.
///
/// What its own read would have said "matched no symbols" of (its
/// materialised operands, [`Command::own_read_notices`]) is said from a
/// read of the layers alone, as for a materialised source alone (unit C3).
async fn give_union(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statement: &Rc<Statement>,
) -> Result<(), pest::error::Error<Rule>> {
    let key = statement_key(statement);
    let held = labels_held(ctx, statement);
    let layers = layers_leaf(ctx, statement);
    let layer_rows = match &layers {
        Some(layers) => {
            let rows = source_rows(ctx, cfg, statement, layers.clone(), "a layer's rows").await?;
            ctx.compiled.layer_matched.insert(key, matched(&rows));
            Some(rows)
        }
        None => None,
    };
    let rows = if held.is_empty() {
        layer_rows
    } else {
        let labels = held.test(statement.stands_for_symbols());
        let source = match layers {
            Some(layers) => index::db_diesel::CompositeFilter::or(vec![layers, labels]),
            None => labels,
        };
        Some(source_rows(ctx, cfg, statement, source, "a union's rows").await?)
    };
    give(
        ctx,
        key,
        rows.unwrap_or(SourceRows::Few(Vec::new())),
        held.cut(statement.stands_for_symbols()),
    );
    Ok(())
}

/// A SET STATEMENT IS GIVEN THE ROWS OF ITS SOURCE TEST (unit ST1b,
/// [`super::set_value`]): the rows that pass its words and the test its
/// steps combined, read to the probe cap as a label use's are
/// ([`source_rows`]): within it, the ids; past it, that predicate in the
/// core's read ([`Layered`]).  A cut value makes every statement of the core
/// cut, as a cut label does.
async fn give_set(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statement: &Rc<Statement>,
) -> Result<(), pest::error::Error<Rule>> {
    let key = statement_key(statement);
    let value = ctx
        .compiled
        .set_values
        .get(&key)
        .cloned()
        .expect("a set statement's value is computed before its tree is placed");
    let rows = source_rows(ctx, cfg, statement, value.test, "a set step's rows").await?;
    give(ctx, key, rows, value.cut);
    Ok(())
}

/// A LONE SET STATEMENT (in no compiled core) is read once, by its words
/// and its source test, with the scopes, family demands and bound of its own
/// read; its rows are every selector's (they are one source).  A cut value
/// makes it cut, and it says so.
async fn give_set_lone(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statement: &Rc<Statement>,
) -> Result<(), pest::error::Error<Rule>> {
    let key = statement_key(statement);
    let Some(value) = ctx.compiled.set_values.get(&key).cloned() else {
        return Ok(());
    };
    let mut parts = statement.predicate().filter_parts().to_vec();
    parts.push(value.test);
    let filter = NodePredicate::and(parts);
    let issuer = Issuer {
        statement: Some(key),
        step: Step::Given,
    };
    // A value whose test names its symbols, at most the read cap of them,
    // is read as its rows step: a symbols step would name them a second
    // time (unit ST2: two lists of the same symbols in one predicate cost a
    // scan of the project's symbols, 4.8 s on dev, where one costs 52 ms).
    let bound = match value.pinned {
        Some(n) if n <= ctx.eph.read_cap() => ReadBound::of(&ctx.eph).by_kept(false),
        _ => ReadBound::of(&ctx.eph),
    };
    let mut selection = issued_for(
        issuer,
        cfg.index.find_symbol(
            &filter,
            build_parent_scope(statement, ctx),
            build_children_scope(statement, ctx),
            build_family_demands(statement),
            bound,
            &ctx.eph,
        ),
    )
    .await
    .map_err(|e| failed_to_read(statement, "a set step's rows", e))?
    .into_inner();
    if value.cut {
        selection.mark_cut();
    }
    let command = statement.command();
    if selection.cut() {
        statement
            .get_state_mut()
            .warnings
            .push(Diagnostic::cut_read(
                command.place().clone(),
                &command.name(),
                &selection,
                Diagnostic::NARROW,
            ));
    }
    for selector in command.selectors() {
        let selection = selection.clone();
        selector_state_with(&mut ctx.registry, selector, |state| {
            state.set_selection_reporting_change(Some(selection))
        });
    }
    Ok(())
}

/// THE LONE LABEL USES OF A TREE (`statements`, its members), given their
/// rows after its compiled cores: every statement that uses a label and is
/// in no compiled core (every core of two or more statements is compiled,
/// in one read or in stages, unit G1a), whether it uses labels only or joins
/// them with other sources under `union`.  Each of its label uses is read
/// from its label's statement ([`crate::verb::Selector::derive_from_provider`],
/// with the scopes, family demands and bound of the statement's own read),
/// and says a cut where its label is cut.
pub(super) async fn give_lone(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statements: &[Rc<Statement>],
) -> Result<(), pest::error::Error<Rule>> {
    for statement in statements {
        let key = statement_key(statement);
        if super::set_value::is_set_statement(statement) {
            // An optional one is read from its neighbour (`optional`).
            if !ctx.compiled.is_final(key)
                && !statement.is_under_no()
                && statement.get_state().role != Role::Optional
            {
                give_set_lone(ctx, cfg, statement).await?;
            }
            continue;
        }
        let providers = providers(statement);
        // A label use under `no` is part of its parent's read (unit NO2).
        if providers.is_empty() || ctx.compiled.is_final(key) || statement.is_under_no() {
            continue;
        }
        let parent_scope = build_parent_scope(statement, ctx);
        let children_scope = build_children_scope(statement, ctx);
        let demands = build_family_demands(statement);
        let bound = ReadBound::of(&ctx.eph);
        let command = statement.command();
        let mut cut_said = false;
        for provider in providers {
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
                        statement,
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
                if let Some(sel) = selection.as_ref().filter(|sel| sel.cut() && !cut_said) {
                    cut_said = true;
                    statement
                        .get_state_mut()
                        .warnings
                        .push(Diagnostic::cut_read(
                            command.place().clone(),
                            &command.name(),
                            sel,
                            selector.narrowed_by(),
                        ));
                }
                selector_state_with(&mut ctx.registry, selector, |state| {
                    state.set_selection_reporting_change(selection)
                });
            }
        }
    }
    Ok(())
}
