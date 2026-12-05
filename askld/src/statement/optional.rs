//! AN OPTIONAL STATEMENT IS READ FROM ITS NEIGHBOUR'S FINAL ROWS (unit O1b),
//! behind the switch [`ExecutionContext::compile_core`].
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
//! read ([`super::compiled::compile_tree`]), the lone label uses given
//! ([`super::given::give_lone`]) and the worklist run over the cores that
//! fell back to it.  Those are the cores the worklist still answers (a plan
//! stop, the `union` of two source kinds, `_` beside a name); it notifies no
//! optional statement, so the optional statements of a fallback core are read
//! here too, from its final rows, as those of every other core are.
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
//! by id with their families (`find_symbol_by_instance_id`), as a
//! notification derived them.  WITHOUT THE PROBE IDS (`within`): a probe of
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
//!
//! AN EDGE TO AN OPTIONAL STATEMENT IS READ ONCE, BY THE OPTIONAL STATEMENT
//! (unit O1c).  The read's families toward the neighbour, bound by the
//! neighbour's final rows, are the edge between them: the neighbour did not
//! read its family toward a statement read after it, and this read does not
//! read toward the optional statements read after it
//! ([`super::scope_helpers`], `read_later`).  And an optional statement is
//! not probed: its read binds no probe, and the scopes toward it are not
//! built.  What still reads a probe of it is a notice: the one about what a
//! role word could not decide, so a region of optional statements around an
//! edge narrowed to a role word keeps its refinement rounds
//! ([`super::compiled::TreePlan::not_refined`]); and the notices about an
//! empty statement, which fall back to its probe (`notices::rows`) and find
//! none for an optional statement now.
//!
//! The read is stated for any statement and one neighbour ([`FromNeighbour`]:
//! where the neighbour stands, the line, the neighbour's rows and whether
//! they are whole); the test is the statement's own (`fused`, else its
//! filter conjunction: an optional statement has no emitting selector).
//!
//! With the switch off the worklist derives every optional statement by its
//! notifications, as before.

use super::*;
use crate::execution_context::selector_state_with;
use crate::plan::place::{Driver, Stage};
use crate::plan::{Ir, Placed, Value};
use crate::span::Span;
use crate::statement::compiled::at_least;
use crate::verb::{find_symbol_by_instance_id, LeftOut};
use index::db_diesel::Index;
use index::db_diesel::Traversal;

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
    /// The neighbour's final rows: whole, or cut (then a lower bound, and
    /// what is read from them is cut).
    pub(crate) rows: Operand<SymbolInstanceId>,
    /// The neighbour's rows stopped at the result budget; carried to the
    /// statement read from a parent, as a notification carried it.
    budget_bounded: bool,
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
    /// false, as the notification from a child bound it).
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
        let (edge, children_scope) = match at {
            Neighbour::Parent => (
                statement.edge_expr().row_test(),
                build_children_scope(statement, ctx),
            ),
            Neighbour::Child => (
                neighbour.edge_expr().row_test(),
                ScopeContext::Scope {
                    ids: index::db_diesel::canonical_ids(match &rows {
                        Operand::Whole(rows) => rows.ids().to_vec(),
                        Operand::Cut(rows) => rows.legacy_cut_ids().to_vec(),
                    }),
                    filter: None,
                    whole_side: false,
                },
            ),
        };
        let bound = ReadBound::of(
            &ctx.eph,
            !either_side_scoped(&parent_scope, &children_scope),
        );
        Some(FromNeighbour {
            at,
            edge,
            rows,
            budget_bounded: selection.budget_bounded,
            mode: statement.listing_mode(),
            lists: statement.get_state().role == Role::Optional,
            parent_scope,
            children_scope,
            demands: build_family_demands(statement),
            bound,
        })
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
}

/// Read `statement` from its neighbour's final rows ([`FromNeighbour`]): the
/// ids its words admit among what those rows relate to, then those rows by
/// id with their families.  Cut when the neighbour is cut or the read hit
/// its limit; an optional statement read whole says what it passed over
/// folded.
pub(crate) async fn read(
    statement: &Statement,
    from: &FromNeighbour,
    index: &Index,
    eph: &EphContext,
) -> Result<ReadFrom, pest::error::Error<Rule>> {
    let predicate = statement.predicate();
    let test = predicate.fused().unwrap_or(predicate.conjunction());
    let derived = match from.at {
        Neighbour::Parent => {
            let traversal = match from.mode {
                TraversalMode::Unnest => Traversal::default().into(),
                mode => Traversal::default()
                    .direct_only(mode)
                    .outer_parent(from.ids()),
            };
            index
                .find_child_instance_ids(&from.rows, from.edge, &traversal, test, None, eph)
                .await
        }
        Neighbour::Child => {
            let traversal = match from.mode {
                TraversalMode::Unnest => Traversal::default(),
                mode => Traversal::default().innermost_only(mode),
            };
            index
                .find_parent_instance_ids(&from.rows, from.edge, &traversal, test, None, eph)
                .await
        }
    }
    .map_err(|e| failed(statement, "read from its neighbour", e))?;
    let capped = derived.is_cut();
    let ids: Vec<SymbolInstanceId> = match derived {
        Operand::Whole(rows) => rows.into_ids(),
        Operand::Cut(rows) => rows.legacy_cut_ids().to_vec(),
    };
    let mut selection = find_symbol_by_instance_id(
        index,
        predicate,
        &ids,
        from.parent_scope.clone(),
        from.children_scope.clone(),
        from.demands,
        from.bound,
        eph,
    )
    .await
    .map_err(|e| failed(statement, "read its rows by id", e))?;
    if from.at == Neighbour::Parent {
        selection.budget_bounded |= from.budget_bounded;
    }
    // What is read from a cut neighbour is cut: it relates to the rows the
    // neighbour holds, not to all it means.
    if capped || from.rows.is_cut() {
        selection.mark_cut();
    }

    let mut warnings = Vec::new();
    let span = statement
        .command()
        .selectors()
        .next()
        .map(|s| Span::from_pest(s.span(), statement.command().span().input()));
    if selection.cut() {
        // A CUT OPTIONAL STATEMENT SAYS AT LEAST N (unit O1d): every row it
        // shows is a true row, cut by its own read or by its neighbour's, so
        // it says the lower bound a cut core's statement says.
        warnings.push(at_least(statement, selection.nodes.len()));
    } else if from.lists && from.mode == TraversalMode::Unfolded {
        // "An optional statement that passes over a folded symbol says so":
        // the same read with the complement of its filter.  Not of a cut
        // one: its complement would read on through all the limit spared it.
        let folded = Traversal::default().folded_only();
        let found = match from.at {
            Neighbour::Parent => {
                index
                    .find_child_instance_ids(
                        &from.rows,
                        from.edge,
                        &folded.outer_parent(from.ids()),
                        test,
                        None,
                        eph,
                    )
                    .await
            }
            Neighbour::Child => {
                index
                    .find_parent_instance_ids(&from.rows, from.edge, &folded, test, None, eph)
                    .await
            }
        }
        .map_err(|e| failed(statement, "read what an optional statement left out", e))?;
        let left_out = LeftOut::named(index, found, eph)
            .await
            .map_err(|e| failed(statement, "read what an optional statement left out", e))?;
        if let (Some(left_out), Some(span)) = (left_out, &span) {
            warnings.push(Diagnostic::left_out(
                span.clone(),
                &left_out.names,
                left_out.at_least,
            ));
        }
    }
    Ok(ReadFrom {
        selection,
        warnings,
    })
}

fn failed(statement: &Statement, what: &str, e: anyhow::Error) -> pest::error::Error<Rule> {
    pest::error::Error::new_from_span(
        pest::error::ErrorVariant::CustomError {
            message: format!("Failed to {what}: {e}"),
        },
        statement.command().query_statement_span().as_pest_span(),
    )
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
    ir: &Ir,
    placed: &Placed,
    tree: usize,
) -> Result<(), pest::error::Error<Rule>> {
    let reads = placed_reads(ir, placed, tree);
    let mut at = 0;
    while at < reads.len() {
        let level = reads[at].2;
        let end = reads[at..]
            .iter()
            .position(|r| r.2 != level)
            .map_or(reads.len(), |n| at + n);
        let mut prepared: Vec<(Rc<Statement>, Issuer, FromNeighbour)> = Vec::new();
        for &(v, n, _) in &reads[at..end] {
            let statement = &statements[v - 1];
            let neighbour = &statements[n - 1];
            debug_assert!(
                statement.command().is_unit(),
                "an optional statement has unit selectors only: `{}`",
                statement.command().span().as_str()
            );
            if let Some(from) = FromNeighbour::of(statement, neighbour, ctx) {
                let issuer = Issuer {
                    statement: Some(statement_key(statement)),
                    step: Step::After(statement_key(neighbour)),
                };
                prepared.push((statement.clone(), issuer, from));
            }
        }
        let eph = ctx.eph.clone();
        let futs = prepared.iter().map(|(statement, issuer, from)| {
            Box::pin(issued_for(*issuer, read(statement, from, &cfg.index, &eph)))
        });
        let results = futures::future::join_all(futs).await;
        // Check every result before applying any: no partial state on error.
        let results = results.into_iter().collect::<Result<Vec<_>, _>>()?;
        for ((statement, _, _), result) in prepared.iter().zip(results) {
            apply(ctx, statement, result);
        }
        at = end;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::cfg::ControlFlowGraph;
    use crate::diagnostic::{Diagnostic, DiagnosticKind};
    use crate::execution_context::{statement_key, ExecutionContext};
    use crate::hierarchy::Hierarchy;
    use crate::span::Span;
    use crate::statement::compiled::at_least;
    use crate::statement::Statement;
    use crate::test_util::{
        get_shared_index, run_query_with_executor, TEST_INPUT_A, TEST_INPUT_ESCALATION,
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
                        i.statement == Some(optional)
                            && matches!(i.step, Step::After(_) | Step::Notify(_))
                    })
                })
                .map(|r| r.rendered.clone())
                .collect();
            rendered.sort();
            (resolved, rendered)
        })
    }

    /// AN OPTIONAL STATEMENT'S READ IS THE SAME WITH A PROBE AND WITHOUT ONE
    /// (unit O1b): read from its neighbour's final rows, it binds no probe
    /// ids, so its cache key is a function of the neighbour's rows, its
    /// words, the line, its mode and the layers.  Since unit O1c an optional
    /// statement is probed only at an edge narrowed to a role word, so the
    /// edges here are `calls`, on the fixture whose references state roles.
    /// At a probe cap of 0 the optional statement's probe is cut, so it
    /// resolves nothing; at the default it resolves.
    #[test]
    fn an_optional_statement_is_read_the_same_with_a_probe_and_without() {
        for (query, top) in [
            (r#""caller" { calls }"#, false),
            (r#"{ calls "hook" }"#, true),
        ] {
            let fixture = TEST_INPUT_REFERENCE_ROLES;
            let (resolved, with_probe) = optional_read(fixture, query, top, 1000);
            let (unresolved, without_probe) = optional_read(fixture, query, top, 0);
            assert!(
                resolved && !unresolved,
                "premise of `{query}`: a probe resolves the optional statement at the \
                 default cap only"
            );
            assert!(
                !with_probe.is_empty(),
                "`{query}` reads its optional statement"
            );
            assert_eq!(with_probe, without_probe, "`{query}`");
        }
    }

    /// Runs `query` on fixture A under the executor chosen (`compile_core`)
    /// and returns its answer, written out sorted (nodes, reference edges
    /// with where each is written, containment edges, warnings), and how
    /// many SQL statements the request issued.
    fn answer_and_statements(query: &str, compile_core: bool) -> (Vec<String>, usize) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let local = tokio::task::LocalSet::new();
        local.block_on(&rt, async {
            let index = get_shared_index(TEST_INPUT_A).await;
            let trace = SqlTrace::new();
            let res = trace
                .scope(async {
                    let roots = index.load_root_layers().await.unwrap();
                    let cfg = ControlFlowGraph::from_symbols(index);
                    let root = crate::parser::parse(query).unwrap();
                    let mut ctx = ExecutionContext::new(roots);
                    ctx.compile_core = compile_core;
                    root.execute(&mut ctx, &cfg).await.unwrap()
                })
                .await;
            let mut answer: Vec<String> = Vec::new();
            answer.extend(res.nodes.as_vec().iter().map(|n| format!("node {n:?}")));
            answer.extend(res.edges.as_vec().iter().map(|(from, to, at)| {
                format!(
                    "edge {:?}/{:?} -> {:?}/{:?} at {at:?}",
                    from.symbol_id, from.instance_id, to.symbol_id, to.instance_id
                )
            }));
            answer.extend(res.has_edges.as_vec().iter().map(|h| format!("has {h:?}")));
            answer.extend(res.warnings.iter().map(|w| format!("warning {w:?}")));
            answer.sort();
            (answer, trace.records().len())
        })
    }

    /// AN EDGE TO AN OPTIONAL STATEMENT IS READ ONCE, BY THE OPTIONAL
    /// STATEMENT (unit O1c).  `"main" { { } }`: the core `"main"` does not
    /// read what it refers to and holds toward `{ }` before `{ }` is read,
    /// and `{ }` does not read toward `{ { } }`'s child before that one is;
    /// the optional statements are not refined.  Before the unit the request
    /// issued 29 statements: the reads of the refinement probes of the two
    /// optional statements (4) go, and so do the families read toward a
    /// statement not yet read: what `"main"` and `{ }` each refer to, the
    /// instances those references end on and what each holds (6).
    #[test]
    fn an_edge_to_an_optional_statement_is_read_once() {
        let (_, statements) = answer_and_statements(r#""main" { { } }"#, true);
        assert_eq!(statements, 19, "`\"main\" {{ {{ }} }}`");
    }

    /// The answer is the same with the edges read once: the nodes, the
    /// reference edges (with the instance each is drawn to and where it is
    /// written) and the containment edges, beside the worklist's (with the
    /// switch off, which this unit does not touch), for a chain of optional
    /// statements below a core and above one, and for a fan.
    #[test]
    fn an_edge_read_once_draws_the_same_answer() {
        for query in [
            r#""main" { { } }"#,
            r#""main" { { { } } }"#,
            r#""main" { { } ; func }"#,
            r#"{ { "b" } }"#,
            r#"{ "b" ; { } }"#,
            r#"func { "b" { } }"#,
        ] {
            let (compiled, _) = answer_and_statements(query, true);
            let (worklist, _) = answer_and_statements(query, false);
            assert!(!compiled.is_empty(), "`{query}` answers something");
            assert_eq!(compiled, worklist, "`{query}`");
        }
    }

    /// One warning as a test reads it: its span's start, its kind, its words.
    type Said = (usize, DiagnosticKind, String);

    /// What `query` says on `fixture` at read cap `cap` under the executor
    /// chosen: each warning's span start, kind and message, and how many
    /// rows of the answer each statement shows (by the start of its span).
    fn notices(
        fixture: &str,
        query: &str,
        cap: usize,
        compile_core: bool,
    ) -> (Vec<Said>, HashMap<usize, usize>) {
        let (res, _) = run_query_with_executor(fixture, query, compile_core, Some(cap));
        let mut rows: HashMap<usize, usize> = HashMap::new();
        for node in res.nodes.0.iter() {
            for s in &node.query_statements {
                *rows.entry(s.start).or_default() += 1;
            }
        }
        let said = res
            .warnings
            .iter()
            .map(|w| (w.span.start(), w.kind.clone(), w.message.clone()))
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
    /// statement of `query` says on `fixture` at read cap `cap`, with the
    /// switch on, is one notice, the lower bound [`at_least`] writes for the
    /// rows it shows, said as a truncation (what marks the answer
    /// incomplete), and no statement of the query says "too many results"
    /// unless it is listed in `lone` (a core of one cut by its own read,
    /// which keeps that notice).  Returns the rows it shows.
    fn says_at_least(fixture: &str, query: &str, cap: usize, n: usize, lone: &[usize]) -> usize {
        let statement = statement_at(query, n);
        let start = statement.command().query_statement_span().start();
        let (said, rows) = notices(fixture, query, cap, true);
        let shown = rows.get(&start).copied().unwrap_or(0);
        let own: Vec<&Said> = said.iter().filter(|w| w.0 == start).collect();
        let expected = at_least(&statement, shown);
        assert_eq!(
            own,
            vec![&(start, DiagnosticKind::Truncation, expected.message)],
            "`{query}` at a read cap of {cap}: {said:?}"
        );
        let lone: Vec<usize> = lone
            .iter()
            .map(|&l| {
                statement_at(query, l)
                    .command()
                    .query_statement_span()
                    .start()
            })
            .collect();
        assert!(
            said.iter()
                .all(|w| !w.2.contains("too many results") || lone.contains(&w.0)),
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
            let (said, _) = notices(fixture, query, 1000, true);
            assert!(
                said.iter().all(|w| w.1 != DiagnosticKind::Truncation),
                "`{query}`: {said:?}"
            );
        }
    }

    /// With the switch off the worklist says what it said: "too many
    /// results" on the cut optional statement, never "at least".
    #[test]
    fn the_worklist_still_says_too_many_results() {
        for (fixture, query, cap, n) in [
            (TEST_INPUT_HIDDEN_CHILDREN, r#""wide" { }"#, 3, 1),
            (TEST_INPUT_ESCALATION, r#"g"in_*" { data }"#, 2, 1),
            (TEST_INPUT_ESCALATION, r#"g"in_*" { }"#, 2, 1),
        ] {
            let statement = statement_at(query, n);
            let selector = statement.command().selectors().next().unwrap();
            let start = statement.command().query_statement_span().start();
            let incomplete = Diagnostic::incomplete(Span::from_pest(
                selector.span(),
                statement.command().span().input(),
            ));
            let (said, _) = notices(fixture, query, cap, false);
            let own: Vec<&String> = said.iter().filter(|w| w.0 == start).map(|w| &w.2).collect();
            assert!(!own.is_empty(), "`{query}`: {said:?}");
            assert!(
                own.iter().all(|m| **m == incomplete.message),
                "`{query}`: {said:?}"
            );
        }
    }
}
