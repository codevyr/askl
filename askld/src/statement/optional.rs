//! AN OPTIONAL STATEMENT IS READ FROM ITS NEIGHBOUR'S FINAL ROWS (unit O1b).
//!
//! An optional statement lists what its one neighbour's rows relate to and
//! never removes a row from its neighbour (law 8, [`super::core`]).  Its
//! neighbour is the next statement toward its core
//! ([`crate::plan::place::toward_cores`], unit O1a): its parent below the
//! core (an echo, `"a" { { } }`), its child on the path to the core above
//! it (`{ { "a" } }`).  So once its tree's cores are final, each optional
//! statement is ONE read from its neighbour's final rows, with its own words
//! as the test in SQL, and nothing is read back toward the core.
//!
//! # When
//!
//! Last in its tree ([`Statement::run_trees`]): after the compiled cores are
//! read ([`super::compiled::compile_tree`]; a core too big for one read is
//! read in stages, unit G1a) and the lone label uses given
//! ([`super::given::give_lone`]).
//!
//! The placed reads (`stage=after driver=kept from=%n`) are executed in the
//! order placed, LEVEL BY LEVEL OUTWARD FROM THE CORE: the statements next
//! to a core first, then those next to them.  No two statements of one level
//! are neighbours, and a read binds only its own neighbours' rows (its
//! scopes), so the reads of one level run concurrently and are applied in
//! the order placed.
//!
//! # The read ([`FromNeighbour`], [`read`])
//!
//! The derive reads that exist (`index::db_diesel::read::derive`): from a
//! parent, the children of its rows (`find_child_instance_ids`); from a
//! child, the parents of its rows (`find_parent_instance_ids`); then the rows
//! by id with their families (`find_symbol_by_instance_id`).  WITHOUT THE PROBE IDS (`within`): a probe of
//! the statement bound by its neighbour reads a superset of what the
//! neighbour's final rows relate to, so it removes nothing, and without it
//! the read is a function of the neighbour's final ids, the statement's
//! words, the line, its mode and the visible layers, the same with a probe
//! or without one (cached per statement).
//!
//! - The neighbour whole and the read within its limits: the statement is
//!   whole.  The read at its limit or its reference budget, or the neighbour
//!   cut: the statement is cut, each row a true row (it relates to a true
//!   row of the neighbour), unordered.  It says so with the lower bound a
//!   cut core's statement says ([`super::compiled::at_least`]: "at least N
//!   in …", "none found in … there may be some" when it kept nothing), also
//!   when only its neighbour was cut (unit O1d).
//! - An optional statement read whole that passed over folded symbols says
//!   so (the same read with the complement of its filter, as before).
//! - An optional statement that finds nothing says so (unit N5): "`X` found
//!   nothing that relates to `P`", `P` its neighbour, when its read kept no
//!   row and was whole, its neighbour's rows are whole and not empty, and
//!   nothing folded was passed over: every fact from this read.  Not said
//!   where a notice says why (hiding, a relationship word);
//!   [`found_nothing_notes`].
//!
//! AN EDGE TO AN OPTIONAL STATEMENT IS READ ONCE, BY THE OPTIONAL STATEMENT
//! (unit O1c).  The read's families toward the neighbour, bound by the
//! neighbour's final rows, are the edge between them: the neighbour did not
//! read its family toward a statement read after it, and this read does not
//! read toward the optional statements read after it
//! ([`super::scope_helpers`], `read_later`).  And an optional statement is
//! not probed: its read binds no probe, and the scopes toward it are not
//! built.  Its read, when whole, is what the notices take as its rows across
//! every edge but the one it was read from (`CompiledFacts::read_from`,
//! `notices::rows_not_read_through`).
//!
//! THE READ FOLLOWS THE LAW OF A LINE (`DECISIONS.md` §4h, unit M2): a
//! statement stands for instances, or, when it says `symbol`, for symbols.
//! Read from a parent, the parent's rows are its things (a place of a
//! container every place of it; a row of a marked parent every instance of
//! its symbol, `Drivers::Things`), and the child is the instances they hold
//! and the symbols they refer to ([`child_keeps`]: every row of those
//! symbols where the child is marked and has braces).  Read from a child,
//! the parent is what holds an instance of the child's things (every
//! instance of a marked child's symbol) or refers to its symbols.
//!
//! The read is stated for any statement and one neighbour ([`FromNeighbour`]:
//! where the neighbour stands, the line, the neighbour's rows and whether
//! they are whole); the test is the statement's own (`fused`, else its
//! filter conjunction: an optional statement has no emitting selector).

use super::*;
use crate::execution_context::selector_state_with;
use crate::plan::place::{Driver, Stage};
use crate::plan::{Ir, Placed, Value};
use crate::statement::compiled::{at_least, symbols_shown};
use crate::verb::{find_symbol_by_instance_id_and, LeftOut};
use index::db_diesel::Traversal;
use index::db_diesel::{CapOutcome, ChildKeeps, CoreRead, Drivers, Index, WalkBudgets};

/// WHAT AN OPTIONAL CHILD KEEPS (the oracle's points 2 and 7, units W2 and
/// M2): a statement stands for instances, so the rows its parent's line
/// reaches (the instances held, every row of a symbol referred to), with
/// braces or without; one that says `symbol` and has braces (a statement in
/// them that is not a `context` line, in the engine's parent relation)
/// every row of each symbol it matched, so that the lines in its braces
/// start from every instance of them.  A `no` statement in them starts
/// nothing and keeps no row: it only removes rows of its parent
/// (`27-chair.md`, unit NO3), so braces that hold only `no` statements keep
/// the rows the parent's line reaches, and the antijoin asks each of their
/// symbols as a whole from those rows (`optional::antijoin_read`).
pub(crate) fn child_keeps(statement: &Statement) -> ChildKeeps {
    if statement.stands_for_symbols()
        && statement
            .children()
            .any(|c| !c.is_context_line() && !matches!(c.kind(), super::ChildKind::No))
    {
        ChildKeeps::Symbols
    } else {
        ChildKeeps::Witnesses
    }
}

/// Where the neighbour a statement is read from stands to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Neighbour {
    /// Its parent: the statement's rows are what the parent's rows hold or
    /// refer to.
    Parent,
    /// One of its children: the statement's rows are what holds the child's
    /// rows or refers to them.
    Child,
}

/// One statement read from one neighbour's final rows: everything the read
/// takes, gathered from the execution before it runs, so that reads of one
/// level run concurrently.
pub(crate) struct FromNeighbour {
    pub(crate) at: Neighbour,
    /// The line between them, as the engine reads it (its row test).
    pub(crate) edge: Edge,
    /// The line decided on the pair (unit PA2): its expression, where it is
    /// more than a row test.  `edge` is then the rows its pairs are made of,
    /// and every read along it is the grouped read ([`Self::line`]).
    pub(crate) pair: Option<index::edge::EdgeNf>,
    /// The neighbour's final rows: whole, or cut (then a lower bound, and
    /// what is read from them is cut).
    pub(crate) rows: Operand<SymbolInstanceId>,
    /// The neighbour says `symbol` (`DECISIONS.md` §4h): each of its rows
    /// stands for every instance of its symbol, and a line is followed from
    /// any of them (unit M2).
    by_symbol: bool,
    /// How far the statement reaches into containment
    /// ([`Statement::listing_mode`]).
    mode: TraversalMode,
    /// Whether the statement lists (an optional statement): what it passed
    /// over folded is said.
    lists: bool,
    parent_scope: ScopeContext,
    children_scope: ScopeContext,
    demands: FamilyDemands,
    bound: ReadBound,
}

impl FromNeighbour {
    /// The read of `statement` from `neighbour`, its parent or one of its
    /// children, as the execution stands; `None` when the neighbour has no
    /// rows to read from (a statement with no selectors, or none computed).
    ///
    /// The scopes are the statement's own: from a parent, its parent and
    /// children scopes as they are built now; from a child, its parent scope
    /// and the child's rows (the side it is read from, part of it: `whole_side`
    /// false).
    pub(crate) fn of(
        statement: &Statement,
        neighbour: &Statement,
        ctx: &ExecutionContext,
    ) -> Option<Self> {
        if !neighbour.command().has_selectors() {
            return None;
        }
        let selection = neighbour.get_selection(ctx)?;
        let rows = selection.instance_ids();
        let at = match statement.parent().and_then(|p| p.upgrade()) {
            Some(p) if std::ptr::eq(Rc::as_ptr(&p), neighbour) => Neighbour::Parent,
            _ => Neighbour::Child,
        };
        let parent_scope = build_parent_scope(statement, ctx);
        // The statement whose relationship the line is: the child.
        let line = match at {
            Neighbour::Parent => statement.edge_expr(),
            Neighbour::Child => neighbour.edge_expr(),
        };
        let pair = line
            .pair()
            .filter(|pair| pair.class() == index::edge::EdgeClass::Group)
            .map(|pair| pair.normal_form().clone());
        let (edge, children_scope) = match at {
            Neighbour::Parent => (
                statement.edge_expr().row_test(),
                build_children_scope(statement, ctx),
            ),
            Neighbour::Child => (
                neighbour.edge_expr().row_test(),
                ScopeContext::of_ids(
                    match &rows {
                        Operand::Whole(rows) => rows.ids().to_vec(),
                        Operand::Cut(rows) => rows.legacy_cut_ids().to_vec(),
                    },
                    None,
                    false,
                ),
            ),
        };
        let bound = ReadBound::of(&ctx.eph);
        Some(FromNeighbour {
            at,
            edge,
            pair,
            rows,
            by_symbol: neighbour.stands_for_symbols(),
            mode: statement.listing_mode(),
            lists: statement.get_state().role == Role::Optional,
            parent_scope,
            children_scope,
            demands: build_family_demands(statement),
            bound,
        })
    }

    /// The line as a derive reads it: what is known true of a pair, where
    /// the line is decided on the pair (a listing is never under `no`).
    fn line(&self) -> index::db_diesel::DeriveLine {
        index::db_diesel::DeriveLine {
            edge: self.edge,
            pair: self.pair.clone().map(|nf| {
                index::db_diesel::pair_verdict::PairTest::new(
                    nf,
                    index::db_diesel::pair_verdict::PairKeep::Sure,
                )
            }),
        }
    }

    /// The neighbour's ids, as a derive reads from them.
    fn ids(&self) -> &[SymbolInstanceId] {
        match &self.rows {
            Operand::Whole(rows) => rows.ids(),
            Operand::Cut(rows) => rows.legacy_cut_ids(),
        }
    }
}

/// What a read from a neighbour gave a statement: its rows, with their
/// families, and what it says.
pub(crate) struct ReadFrom {
    pub(crate) selection: Selection,
    pub(crate) warnings: Vec<Diagnostic>,
    /// The read found nothing that relates to the neighbour (unit N5): it
    /// kept no row, whole, of the neighbour's whole rows, which are not
    /// empty, and passed no folded symbol over.
    pub(crate) found_nothing: bool,
    /// What its `no` children left out without a known line (unit NO2).
    pub(crate) undecided: Vec<index::db_diesel::CoreUndecided>,
}

/// Read `statement` from its neighbour's final rows ([`FromNeighbour`]): the
/// ids its words admit among what those rows relate to, then those rows by
/// id with their families.  Cut when the neighbour is cut or the read hit
/// its limit; an optional statement read whole says what it passed over
/// folded.
pub(crate) async fn read(
    statement: &Statement,
    from: &FromNeighbour,
    antijoin: Option<&CoreRead>,
    set: Option<&super::set_value::SetValue>,
    index: &Index,
    eph: &EphContext,
) -> Result<ReadFrom, pest::error::Error<Rule>> {
    let predicate = statement.predicate();
    // A set statement's rows are those of its source test (unit ST1b): `{
    // all minus #x }` lists what the parent relates to outside x.
    let test = predicate.fused().unwrap_or(predicate.conjunction());
    let with_set = set.map(|set| {
        NodePredicate::and(vec![
            predicate.conjunction().filter().clone(),
            set.test.clone(),
        ])
    });
    let test = with_set.as_ref().unwrap_or(test);
    let derived = match from.at {
        Neighbour::Parent => {
            let traversal = match from.mode {
                TraversalMode::Unnest => Traversal::default().into(),
                mode => Traversal::default()
                    .direct_only(mode)
                    .outer_parent(from.ids()),
            };
            index
                .find_child_instance_ids(
                    &from.rows,
                    from.line(),
                    &traversal,
                    test,
                    child_keeps(statement),
                    Drivers::Things {
                        by_symbol: from.by_symbol,
                    },
                    None,
                    eph,
                )
                .await
        }
        Neighbour::Child => {
            let traversal = match from.mode {
                TraversalMode::Unnest => Traversal::default(),
                mode => Traversal::default().innermost_only(mode),
            };
            index
                .find_parent_instance_ids(
                    &from.rows,
                    from.by_symbol,
                    statement.stands_for_symbols(),
                    from.line(),
                    &traversal,
                    test,
                    None,
                    eph,
                )
                .await
        }
    }
    .map_err(|e| failed(statement, "read from its neighbour", e))?;
    let mut outcome = derived.outcome;
    let mut ids: Vec<SymbolInstanceId> = match derived.ids {
        Operand::Whole(rows) => rows.into_ids(),
        Operand::Cut(rows) => rows.legacy_cut_ids().to_vec(),
    };
    // A STATEMENT WITH A `no` CHILD keeps of what it lists the rows the
    // antijoin keeps (`DECISIONS.md` §4j, unit NO2): its read, with the rows
    // listed given as its own ([`antijoin_read`]).  What it lists was kept to
    // the read cap before the test: where that cut it, the rows kept are a
    // lower bound, as they would be anyway.
    let mut undecided = Vec::new();
    if let Some(antijoin) = antijoin {
        let mut read = antijoin.clone();
        read.root.given = Some(ids.clone());
        let rows = index
            .read_core(&read, eph)
            .await
            .map_err(|e| failed(statement, "test what it lists against `no`", e))?;
        let kept = &rows.kept[0];
        if kept.cut || kept.not_every_instance_read {
            outcome = CapOutcome::Cut;
        }
        ids = kept.ids.ids().to_vec();
        undecided = rows.undecided;
    }
    let mut selection = find_symbol_by_instance_id_and(
        index,
        predicate,
        set.map(|set| &set.test),
        &ids,
        from.parent_scope.clone(),
        from.children_scope.clone(),
        from.demands,
        from.bound,
        eph,
    )
    .await
    .map_err(|e| failed(statement, "read its rows by id", e))?;
    // What is read from a cut neighbour is cut: it relates to the rows the
    // neighbour holds, not to all it means, and symbols may be missing
    // from it whatever the read found (a neighbour with not every instance read too).  Of
    // a whole neighbour, the read says what it found missing (unit D1):
    // symbols, or, every symbol found, rows of some of them.
    if from.rows.is_cut() || outcome == CapOutcome::Cut || set.is_some_and(|set| set.cut) {
        selection.mark_cut();
    } else if outcome == CapOutcome::InPart {
        selection.mark_not_every_instance_read();
    }

    let mut warnings = Vec::new();
    // FOUND NOTHING THAT RELATES (unit N5), from this read alone: it kept
    // no row and was not cut, its neighbour's rows are whole and not empty.
    // Folded symbols passed over are found below, by the read that says so.
    let mut found_nothing = selection.is_empty()
        && !selection.cut()
        && !selection.not_every_instance_read()
        && !from.rows.is_cut()
        && !from.ids().is_empty();
    if selection.not_every_instance_read() {
        // NOT EVERY INSTANCE READ (unit D1): every symbol the line reaches is here,
        // some with only some of their rows; the words of a statement read
        // alone or in a core (unit U2b).
        warnings.push(Diagnostic::not_every_instance(
            statement.command().place().clone(),
            &statement.command().name(),
            symbols_shown(&selection),
        ));
    } else if selection.cut() {
        // A CUT OPTIONAL STATEMENT SAYS AT LEAST N (unit O1d): every row it
        // shows is a true row, cut by its own read or by its neighbour's, so
        // it says the lower bound a cut core's statement says.
        warnings.push(at_least(statement, symbols_shown(&selection)));
    } else if from.lists && from.mode == TraversalMode::Unfolded {
        // "An optional statement that passes over a folded symbol says so":
        // the same read with the complement of its filter.  Not of a cut
        // one: its complement would read on through all the limit spared it.
        // A notice's read (unit F2): from the parent's rows as given, a
        // lower bound that says so ("at least") where a kept container place
        // has a place not kept.
        let folded = Traversal::default().folded_only();
        let found = match from.at {
            Neighbour::Parent => {
                index
                    .find_child_instance_ids(
                        &from.rows,
                        from.line(),
                        &folded.outer_parent(from.ids()),
                        test,
                        child_keeps(statement),
                        Drivers::Given {
                            by_symbol: from.by_symbol,
                        },
                        None,
                        eph,
                    )
                    .await
            }
            Neighbour::Child => {
                index
                    .find_parent_instance_ids(
                        &from.rows,
                        from.by_symbol,
                        statement.stands_for_symbols(),
                        from.line(),
                        &folded,
                        test,
                        None,
                        eph,
                    )
                    .await
            }
        }
        .map_err(|e| failed(statement, "read what an optional statement left out", e))?;
        // Nothing relates only when nothing folded was passed over either:
        // that read whole and empty (a cut one that kept nothing may have
        // stopped short of one).
        found_nothing &= matches!(&found.ids, Operand::Whole(rows) if rows.ids().is_empty());
        // A notice's read: not every instance read or cut, a lower bound (unit F2).
        let left_out = LeftOut::named(index, found.ids, eph)
            .await
            .map_err(|e| failed(statement, "read what an optional statement left out", e))?;
        if let Some(left_out) = left_out {
            warnings.push(Diagnostic::left_out(
                statement.command().place().clone(),
                &statement.command().name(),
                &left_out.names,
                left_out.at_least,
            ));
        }
    }
    Ok(ReadFrom {
        selection,
        warnings,
        found_nothing,
        undecided,
    })
}

/// THE READ OF AN OPTIONAL STATEMENT'S `no` CHILDREN (unit NO2): the
/// compiled read rooted at `v`, whose rows are given when it runs (what `v`
/// lists, [`read`]), with every antijoin from it and the components they
/// lead to ([`super::compiled::negated_lines`]); `None` when `v` has no `no`
/// child.
fn antijoin_read(
    plan: &super::compiled::Plan,
    statements: &[Rc<Statement>],
    v: Value,
    ctx: &ExecutionContext,
) -> Option<CoreRead> {
    if !super::compiled::has_antijoin(&plan.ir, v) {
        return None;
    }
    let (antijoins, lines) = super::compiled::negated_lines(plan);
    let nodes = super::compiled::Nodes {
        plan,
        budgeted: None,
        statements,
        lines: &lines,
        antijoins: &antijoins,
        ctx,
    };
    let mut root = nodes.node(v, None);
    root.by_words = false;
    Some(CoreRead {
        root,
        budgets: WalkBudgets {
            target_walk: ctx.budgets.target_walk,
            extent_walk: ctx.budgets.extent_walk,
            root_rows: ctx.budgets.extent_walk,
        },
    })
}

/// THE READ THAT DEFINES AN OPTIONAL STATEMENT (unit ST2,
/// [`super::members`]): the statement `v`, its `no` children as its own read
/// tests them (`antijoin`), and a line to the neighbour `n` it is read from,
/// given that neighbour's final rows (a lower bound when they are cut: its
/// [`index::db_diesel::CoreNode::cut_source`]).  Read from the statement, its
/// survivors are the rows it would have listed: its candidates that relate
/// along the line to a final row of its neighbour.  `None` for a statement
/// that reaches one level of containment only (`nested`), which a core's
/// line does not spell.
fn defining_read(
    statement: &Statement,
    neighbour: &Statement,
    from: &FromNeighbour,
    antijoin: Option<&CoreRead>,
    (v, n): (Value, Value),
    ctx: &ExecutionContext,
) -> Option<CoreRead> {
    if from.mode == TraversalMode::Nested {
        return None;
    }
    let mut root = match antijoin {
        Some(read) => read.root.clone(),
        None => index::db_diesel::CoreNode {
            tag: v,
            predicate: statement.predicate().one_predicate()?.clone(),
            unfolded_only: !statement.names_a_start()
                && statement.listing_mode() != TraversalMode::Unnest,
            given: None,
            by_words: false,
            childless: true,
            by_symbol: statement.stands_for_symbols(),
            cut_source: false,
            value: false,
            beyond: Vec::new(),
        },
    };
    let (ids, cut) = match &from.rows {
        Operand::Whole(rows) => (rows.ids().to_vec(), false),
        Operand::Cut(rows) => (rows.legacy_cut_ids().to_vec(), true),
    };
    root.beyond.push(index::db_diesel::CoreLine {
        edge: from.edge,
        beyond_is_child: matches!(from.at, Neighbour::Child),
        node: index::db_diesel::CoreNode {
            tag: n,
            predicate: neighbour.predicate().conjunction().clone(),
            unfolded_only: false,
            given: Some(ids),
            by_words: false,
            childless: false,
            by_symbol: from.by_symbol,
            cut_source: cut,
            value: false,
            beyond: Vec::new(),
        },
        tested: None,
        negated: false,
        pair: from.pair.clone(),
    });
    Some(CoreRead {
        root,
        budgets: WalkBudgets {
            target_walk: ctx.budgets.target_walk,
            extent_walk: ctx.budgets.extent_walk,
            root_rows: ctx.budgets.extent_walk,
        },
    })
}

fn failed(statement: &Statement, what: &str, e: anyhow::Error) -> pest::error::Error<Rule> {
    statement.command().failed(format!("Failed to {what}: {e}"))
}

/// Install what a read gave `statement`: its selection, on each of its
/// selectors, and what it says.
fn apply(ctx: &mut ExecutionContext, statement: &Statement, read: ReadFrom) {
    for selector in statement.command().selectors() {
        let selection = read.selection.clone();
        selector_state_with(&mut ctx.registry, selector, |state| {
            state.set_selection_reporting_change(Some(selection))
        });
    }
    statement.get_state_mut().warnings.extend(read.warnings);
}

/// The placed reads of tree `tree`'s optional statements, in the order
/// placed (outward), each with its neighbour and its level: 1 next to a
/// core, one more for each optional statement between.
fn placed_reads(ir: &Ir, placed: &Placed, tree: usize) -> Vec<(Value, Value, usize)> {
    let mut level: HashMap<Value, usize> = HashMap::new();
    let mut reads = Vec::new();
    for read in placed
        .reads
        .iter()
        .filter(|r| r.stage == Stage::Optional && ir.tree_of(r.of) == Some(tree))
    {
        let Driver::Kept(neighbour) = read.driver else {
            continue;
        };
        let at = level.get(&neighbour).copied().unwrap_or(0) + 1;
        level.insert(read.of, at);
        reads.push((read.of, neighbour, at));
    }
    reads
}

/// Read the optional statements of tree `tree` (by position) from their
/// neighbours' final rows, level by level outward, as placed (`placed`, the
/// tree's plan over `ir`, numbered over `statements`, the query's statements
/// in pre-order).  Run once the tree's cores are final.
pub(super) async fn read_optional_statements(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statements: &[Rc<Statement>],
    plan: &super::compiled::Plan,
    tree: usize,
) -> Result<(), pest::error::Error<Rule>> {
    let reads = placed_reads(&plan.ir, &plan.placed, tree);
    let mut at = 0;
    while at < reads.len() {
        let level = reads[at].2;
        let end = reads[at..]
            .iter()
            .position(|r| r.2 != level)
            .map_or(reads.len(), |n| at + n);
        #[allow(clippy::type_complexity)]
        let mut prepared: Vec<(
            Rc<Statement>,
            Issuer,
            FromNeighbour,
            Option<CoreRead>,
            Option<super::set_value::SetValue>,
        )> = Vec::new();
        for &(v, n, _) in &reads[at..end] {
            let statement = &statements[v - 1];
            let neighbour = &statements[n - 1];
            debug_assert!(
                statement.command().is_unit() || super::set_value::is_set_statement(statement),
                "an optional statement has unit selectors only: `{}`",
                statement.command().span().as_str()
            );
            if let Some(from) = FromNeighbour::of(statement, neighbour, ctx) {
                let issuer = Issuer {
                    statement: Some(statement_key(statement)),
                    step: Step::After(statement_key(neighbour)),
                };
                let antijoin = antijoin_read(plan, statements, v, ctx);
                // The read that defines it, for the membership test of a
                // label it holds (unit ST2).
                if let Some(read) =
                    defining_read(statement, neighbour, &from, antijoin.as_ref(), (v, n), ctx)
                {
                    let at = ctx.compiled.core_reads.len();
                    ctx.compiled.core_reads.push(read);
                    ctx.compiled
                        .defining
                        .insert(statement_key(statement), (at, v));
                }
                let set = ctx
                    .compiled
                    .set_values
                    .get(&statement_key(statement))
                    .cloned();
                prepared.push((statement.clone(), issuer, from, antijoin, set));
            }
        }
        let eph = ctx.eph.clone();
        let futs = prepared
            .iter()
            .map(|(statement, issuer, from, antijoin, set)| {
                Box::pin(issued_for(
                    *issuer,
                    read(
                        statement,
                        from,
                        antijoin.as_ref(),
                        set.as_ref(),
                        &cfg.index,
                        &eph,
                    ),
                ))
            });
        let results = futures::future::join_all(futs).await;
        // Check every result before applying any: no partial state on error.
        let results = results.into_iter().collect::<Result<Vec<_>, _>>()?;
        for ((statement, issuer, _, antijoin, _), result) in prepared.iter().zip(results) {
            // What its `no` children tested is not shown (choice 7).
            // What it says of a label's statement read in place of a cut
            // label use (unit ST2) is not this statement's.
            let foreign = antijoin
                .as_ref()
                .map(|a| super::compiled::foreign_tags(statements, &a.root, statement))
                .unwrap_or_default();
            if let Some(antijoin) = antijoin {
                for t in super::compiled::tested_under_no(&antijoin.root)
                    .into_iter()
                    .filter(|t| !foreign.contains(t))
                {
                    let tested = &statements[t - 1];
                    for selector in tested.command().selectors() {
                        selector_state_with(&mut ctx.registry, selector, |state| {
                            state.set_selection_reporting_change(Some(Selection::new()))
                        });
                    }
                }
            }
            let undecided: Vec<_> = result
                .undecided
                .iter()
                .filter(|u| !foreign.contains(&u.tag) && !foreign.contains(&u.child))
                .copied()
                .collect();
            super::compiled::record_antijoins(ctx, statements, &undecided);
            if let Step::After(neighbour) = issuer.step {
                ctx.compiled
                    .read_from
                    .insert(statement_key(statement), neighbour);
            }
            if result.found_nothing {
                ctx.compiled.found_nothing.insert(statement_key(statement));
            } else {
                ctx.compiled.found_nothing.remove(&statement_key(statement));
            }
            apply(ctx, statement, result);
        }
        at = end;
    }
    Ok(())
}

/// AN OPTIONAL STATEMENT THAT FINDS NOTHING SAYS SO (unit N5; the owner,
/// 2026-12-13, "generic note, everywhere"): "`X` found nothing that relates
/// to `P`", at `X`, `P` the neighbour it was read from, the same sentence
/// under every neighbour.  Decided from what X's own read returned
/// (`CompiledFacts::found_nothing`) and
/// from the notes the answer already says, after they are worked out: no
/// read of its own.
///
/// Not said where another note says why X is empty: a hiding emptied it
/// (`hidden`, the `(start, end)` of the statements a hiding notice was said
/// of, or could not be decided for), or a note was said of the line X was
/// read along, which is what a relationship word passed over (`edges`, by
/// the identity of the line's child).  One note per statement: the facts
/// are a set.
pub(super) fn found_nothing_notes(
    statements: &[Rc<Statement>],
    ctx: &ExecutionContext,
    edges: &HashSet<usize>,
    hidden: &[(usize, usize)],
) -> Vec<Diagnostic> {
    let by_key: HashMap<usize, &Rc<Statement>> =
        statements.iter().map(|s| (statement_key(s), s)).collect();
    statements
        .iter()
        .filter_map(|statement| {
            let key = statement_key(statement);
            if !ctx.compiled.found_nothing.contains(&key) {
                return None;
            }
            let neighbour = by_key.get(ctx.compiled.read_from.get(&key)?)?;
            let own = statement.command().place();
            if hidden.contains(&(own.start(), own.end())) {
                return None;
            }
            // The line X was read along, by its child: X below its parent,
            // its child above.
            let below = statement
                .parent()
                .and_then(|p| p.upgrade())
                .is_some_and(|p| Rc::ptr_eq(&p, neighbour));
            let line = if below { key } else { statement_key(neighbour) };
            if edges.contains(&line) {
                return None;
            }
            Some(crate::verb::found_nothing_that_relates(
                statement.command(),
                neighbour.command(),
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::cfg::ControlFlowGraph;
    use crate::diagnostic::{Cut, DiagnosticKind};
    use crate::execution_context::{statement_key, ExecutionContext};
    use crate::hierarchy::Hierarchy;
    use crate::statement::compiled::at_least;
    use crate::statement::Statement;
    use crate::test_util::{
        get_shared_index, run_query_with_context, TEST_INPUT_A, TEST_INPUT_ESCALATION,
        TEST_INPUT_HIDDEN_CHILDREN, TEST_INPUT_REFERENCE_ROLES,
    };
    use index::db_diesel::sql_trace::{SqlTrace, Step};
    use std::collections::HashMap;
    use std::rc::Rc;

    /// Runs `query` (one top-level statement with one child) on `fixture`
    /// under `probe_cap`, and returns whether a probe resolved its optional
    /// statement (the top-level one when `top`, else the child), and how
    /// each SQL statement issued to read it from its neighbour was rendered
    /// (what the result cache keys it by), sorted.
    fn optional_read(
        fixture: &str,
        query: &str,
        top: bool,
        probe_cap: usize,
    ) -> (bool, Vec<String>) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let local = tokio::task::LocalSet::new();
        local.block_on(&rt, async {
            let index = get_shared_index(fixture).await;
            let trace = SqlTrace::new();
            let (resolved, optional) = trace
                .scope(async {
                    let roots = index.load_root_layers().await.unwrap();
                    let cfg = ControlFlowGraph::from_symbols(index);
                    let root = crate::parser::parse(query).unwrap();
                    let mut ctx = ExecutionContext::new(roots);
                    ctx.probe_cap = probe_cap;
                    root.execute(&mut ctx, &cfg).await.unwrap();
                    let first = root.children().next().unwrap();
                    let optional = if top {
                        first
                    } else {
                        first.children().next().unwrap()
                    };
                    let key = statement_key(&optional);
                    (ctx.probes.resolved(key).is_some(), key)
                })
                .await;
            let mut rendered: Vec<String> = trace
                .records()
                .iter()
                .filter(|r| {
                    r.issuer.is_some_and(|i| {
                        i.statement == Some(optional) && matches!(i.step, Step::After(_))
                    })
                })
                .map(|r| r.rendered.clone())
                .collect();
            rendered.sort();
            (resolved, rendered)
        })
    }

    /// AN OPTIONAL STATEMENT'S READ DOES NOT DEPEND ON THE PROBE CAP (unit
    /// O1b): read from its neighbour's final rows, it binds no probe ids, so
    /// its cache key is a function of the neighbour's rows, its words, the
    /// line, its mode and the layers.  It is not probed at any cap.
    #[test]
    fn an_optional_statement_is_read_the_same_at_any_probe_cap() {
        for (query, top) in [
            (r#""caller" { calls }"#, false),
            (r#"{ calls "hook" }"#, true),
        ] {
            let fixture = TEST_INPUT_REFERENCE_ROLES;
            let (probed, at_default) = optional_read(fixture, query, top, 1000);
            let (probed_at_0, at_0) = optional_read(fixture, query, top, 0);
            assert!(
                !probed && !probed_at_0,
                "`{query}`: the optional statement is not probed"
            );
            assert!(
                !at_default.is_empty(),
                "`{query}` reads its optional statement"
            );
            assert_eq!(at_default, at_0, "`{query}`");
        }
    }

    /// Runs `query` on fixture A and returns how many SQL statements the
    /// request issued.
    fn statements_issued(query: &str) -> usize {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let local = tokio::task::LocalSet::new();
        local.block_on(&rt, async {
            let index = get_shared_index(TEST_INPUT_A).await;
            let trace = SqlTrace::new();
            trace
                .scope(async {
                    let roots = index.load_root_layers().await.unwrap();
                    let cfg = ControlFlowGraph::from_symbols(index);
                    let root = crate::parser::parse(query).unwrap();
                    let mut ctx = ExecutionContext::new(roots);
                    root.execute(&mut ctx, &cfg).await.unwrap();
                })
                .await;
            trace.records().len()
        })
    }

    /// AN EDGE TO AN OPTIONAL STATEMENT IS READ ONCE, BY THE OPTIONAL
    /// STATEMENT (unit O1c).  `"main" { { } }`: the core `"main"` does not
    /// read what it refers to and holds toward `{ }` before `{ }` is read,
    /// and `{ }` does not read toward `{ { } }`'s child before that one is;
    /// the optional statements are not probed.  Nor are the families read
    /// toward a statement not yet read: what `"main"` and `{ }` each refer
    /// to, the instances those references end on and what each holds.
    #[test]
    fn an_edge_to_an_optional_statement_is_read_once() {
        let statements = statements_issued(r#""main" { { } }"#);
        // 19, and since unit BC the read of the answer's comments.
        assert_eq!(statements, 19 + 1, "`\"main\" {{ {{ }} }}`");
    }

    /// One warning as a test reads it: its span's start, its kind, its
    /// words, and the cut outcome it says.
    type Said = (usize, DiagnosticKind, String, Option<Cut>);

    /// What `query` says on `fixture` at read cap `cap`: each warning's span start, kind and message, and how many
    /// rows of the answer each statement shows (by the start of its span).
    fn notices(fixture: &str, query: &str, cap: usize) -> (Vec<Said>, HashMap<usize, usize>) {
        let (res, _) = run_query_with_context(fixture, query, Some(cap));
        let mut rows: HashMap<usize, usize> = HashMap::new();
        for node in res.nodes.0.iter() {
            for s in &node.query_statements {
                *rows.entry(s.start).or_default() += 1;
            }
        }
        let said = res
            .warnings
            .iter()
            .map(|w| (w.span.start(), w.kind.clone(), w.message.clone(), w.cut))
            .collect();
        (said, rows)
    }

    /// The `n`th statement of `query` in pre-order (0: the first top-level
    /// one).
    fn statement_at(query: &str, n: usize) -> Rc<Statement> {
        let root = crate::parser::parse(query).unwrap();
        let mut all = Vec::new();
        crate::scope::visit(root.scope(), &mut |s| -> Result<bool, ()> {
            all.push(s);
            Ok(true)
        })
        .unwrap();
        all.swap_remove(n)
    }

    /// A CUT OPTIONAL STATEMENT SAYS AT LEAST N (unit O1d): what the `n`th
    /// statement of `query` says on `fixture` at read cap `cap` is one notice, the lower bound [`at_least`] writes for the
    /// rows it shows, said as a truncation (what marks the answer
    /// incomplete), and no statement of the query says a lower bound of
    /// other than the rows it shows unless it is listed in `lone` (a core of
    /// one cut by its own read, which keeps the count that read kept).
    /// Returns the rows it shows.
    fn says_at_least(fixture: &str, query: &str, cap: usize, n: usize, lone: &[usize]) -> usize {
        let statement = statement_at(query, n);
        let start = statement.command().place().start();
        let (said, rows) = notices(fixture, query, cap);
        let shown = rows.get(&start).copied().unwrap_or(0);
        let own: Vec<&Said> = said.iter().filter(|w| w.0 == start).collect();
        let expected = at_least(&statement, shown);
        assert_eq!(
            own,
            vec![&(
                start,
                DiagnosticKind::Truncation,
                expected.message,
                expected.cut
            )],
            "`{query}` at a read cap of {cap}: {said:?}"
        );
        let lone: Vec<usize> = lone
            .iter()
            .map(|&l| statement_at(query, l).command().place().start())
            .collect();
        assert!(
            said.iter().all(|w| match w.3 {
                Some(Cut::AtLeast(n)) => {
                    lone.contains(&w.0) || n == rows.get(&w.0).copied().unwrap_or(0)
                }
                _ => true,
            }),
            "`{query}` at a read cap of {cap}: {said:?}"
        );
        shown
    }

    /// An optional statement whose own read is cut says "at least N", N the
    /// rows it shows: `"wide"` is read whole and holds more than the read
    /// cap lets `{ }` list.
    #[test]
    fn an_optional_statement_cut_by_its_own_read_says_at_least() {
        let shown = says_at_least(TEST_INPUT_HIDDEN_CHILDREN, r#""wide" { }"#, 3, 1, &[]);
        assert!(shown > 0, "premise: `{{ }}` shows rows");
    }

    /// One that keeps nothing in a cut read says "none found … there may be
    /// some": `g"in_*"` is cut at a read cap of 2, and what the two
    /// functions it kept refer to is no data symbol.
    #[test]
    fn a_cut_optional_statement_that_kept_nothing_says_none_found() {
        let shown = says_at_least(TEST_INPUT_ESCALATION, r#"g"in_*" { data }"#, 2, 1, &[0]);
        assert_eq!(shown, 0, "premise: `data` shows nothing");
    }

    /// One whose own read is whole but whose neighbour is cut is a lower
    /// bound too: `g"in_*"` is cut at a read cap of 2, and `{ }` lists the one
    /// symbol the functions it kept refer to, well within its own read's
    /// limit.  And a chain: an optional statement read from a cut optional
    /// statement says it as well.
    #[test]
    fn an_optional_statement_of_a_cut_neighbour_says_at_least() {
        let shown = says_at_least(TEST_INPUT_ESCALATION, r#"g"in_*" { }"#, 2, 1, &[0]);
        assert_eq!(shown, 1, "premise: `{{ }}` lists `lock` alone");
        let query = r#"mod("modx") { func { } }"#;
        says_at_least(TEST_INPUT_ESCALATION, query, 3, 1, &[]);
        says_at_least(TEST_INPUT_ESCALATION, query, 3, 2, &[]);
    }

    /// A whole optional statement of a whole neighbour says nothing.
    #[test]
    fn a_whole_optional_statement_says_nothing() {
        for (fixture, query) in [
            (TEST_INPUT_ESCALATION, r#"g"in_*" { }"#),
            (TEST_INPUT_ESCALATION, r#"mod("modx") { func { } }"#),
            (TEST_INPUT_A, r#""main" { { { } } }"#),
        ] {
            let (said, _) = notices(fixture, query, 1000);
            assert!(
                said.iter().all(|w| w.1 != DiagnosticKind::Truncation),
                "`{query}`: {said:?}"
            );
        }
    }
}
