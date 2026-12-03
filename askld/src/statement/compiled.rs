//! `compile_core`: THE SECOND EXECUTOR OF A CORE (unit A4), behind the
//! switch [`ExecutionContext::compile_core`], off by default.
//!
//! A core is an acyclic join; its meaning is the full reduction, every row
//! of every statement taking part in a match of the whole core (`2-algebra.md`
//! §5).  The worklist approximates it by notifications between statements,
//! and under a cut it can keep rows that lie on no match (adversarial case
//! 17; `reference_answer/agreement.rs::KNOWN`).  Here the core is read as
//! the design compiles it: "as nested tests from the resolved end: one
//! statement; then the rest is read top-down from the survivors"
//! (`2-algebra.md` §5), from the root the plan chose
//! ([`crate::plan::place_reads`], unit A3).
//!
//! # What it does, per top-level statement
//!
//! After the probes and the statements' own reads (phases M, P, R, as
//! without the switch), before the worklist:
//!
//! 1. The plan of the query is placed ([`crate::plan`]), from the probes
//!    the execution made, as `askl explain` places it.
//! 2. For each core of two or more statements whose form the compiler takes
//!    ([`unsupported`]), one compiled read per statement
//!    ([`index::db_diesel::CoreRead`]): the root's first, its rows that have
//!    a full match of every other statement of the core, by nested tests;
//!    then each statement outward from the root, walked from the rows the
//!    read before it kept of its neighbour toward the root, again with the
//!    statements beyond it as nested tests.  A statement the plan reads by
//!    itself (`Placement::Read`: its probe resolved it, whole) is not walked
//!    to: its ids are bound and its line is a test.
//! 3. Each statement's kept rows are read back by id
//!    ([`crate::verb::find_symbol_by_instance_id`], the read the worklist
//!    derives with) and installed as its selection: the form the rest of
//!    the engine consumes.  The statement is FINAL: the worklist sends it
//!    no notification.
//! 4. The worklist then runs as it does without the switch, and derives the
//!    listings, outward, from what the compiled core kept.  Drawn statements,
//!    edges, notices and the response are produced by the code that exists.
//!
//! WHERE A STATEMENT FUSED AS A TEST GETS ITS ROWS (it is still drawn):
//! from its own top-down read, walked from the rows its neighbour toward the
//! root kept, with the statements beyond it tested.  `2-algebra.md` §5 says
//! it ("then the rest is read top-down from the survivors"); `7-ir.md` does
//! not say more.
//!
//! # A cut walk keeps its survivors (decisions 11, 12)
//!
//! A walk that ran past its budget, a root whose own rows ran past theirs,
//! or rows past the read cap: the read is CUT, and what it kept is
//! returned all the same.  Each kept row has a full match among the rows
//! the walks reached, so it is a true row of the full reduction (rule (c)
//! of A5).  The statement is marked cut, every statement read from it is
//! cut too (its rows came from a part of its neighbour), and the answer
//! carries the "at least N" notice on each ([`at_least`]).
//!
//! # What falls back to the worklist
//!
//! A core whose statements include a source (a label use, `search`, `loc`,
//! a layer, `all`), whose words the engine cannot say as one predicate, or
//! about which the plan stops (`Stop`), is answered by the worklist as
//! without the switch; the fallback is recorded with why
//! ([`CompiledFacts::fallbacks`]).  A core of one statement needs no
//! compiling: its own read is its answer, as without the switch.
//!
//! # Readings the design does not settle
//!
//! - OPEN (A4): the statements' own reads (phase R) are made as without
//!   the switch, and their warnings stand, except a "too many results"
//!   (`Truncation`) warning of a compiled statement, which spoke of a read
//!   whose rows no longer decide the answer; the compiled read says its
//!   own (the "at least N" notice).  Alternative: skip phase R for the
//!   statements of a compiled core, which loses the no-match notices their
//!   own reads raise.
//! - OPEN (A4): every compiled read's rows are read to the request's read
//!   cap (the safety cap every discovery read has, `LIMIT cap+1`), its walks
//!   to the plan's budgets.  Alternative: the budgets alone, which would let
//!   one statement draw up to 30,000 rows.
//! - OPEN (A4): a statement placed `Read` (whole by itself) is bound by the
//!   ids its probe resolved, which may be a later round's (narrowed by
//!   resolved neighbours, a superset of its reduced rows).
//! - OPEN (A4): the text of the "at least N" notice ([`at_least`]); the
//!   design gives "at least N" and nothing more.
//! - OPEN (A4): reads under the combined visibility, as the probes are;
//!   whether the persistent half of a compiled read can be shared across
//!   ephemeral chains is A5's measurement.

use super::*;
use crate::plan::place::{Placement, Stop};
use crate::plan::{ConditionOp, Ir, Placed, Value};
use index::db_diesel::{CoreLine, CoreNode, CoreRead, CoreStart, Selection, WalkBudgets};

/// What the compiled cores of a request read and kept, and the cores that
/// fell back to the worklist.
#[derive(Debug, Clone, Default)]
pub struct CompiledFacts {
    pub cores: Vec<CompiledCore>,
    pub fallbacks: Vec<Fallback>,
    /// The statements of the compiled cores, by identity: final, the
    /// worklist notifies them of nothing.
    finals: HashSet<usize>,
    /// How many compiled reads the request issued.
    reads: usize,
}

impl CompiledFacts {
    /// Whether `statement` (by identity) was answered by a compiled core.
    pub fn is_final(&self, statement: usize) -> bool {
        self.finals.contains(&statement)
    }
}

/// One compiled core: its statements (plan values), its root, its reads in
/// the order issued.
#[derive(Debug, Clone)]
pub struct CompiledCore {
    pub tree: usize,
    pub statements: Vec<Value>,
    pub conditions: Vec<Value>,
    pub root: Value,
    pub reads: Vec<CompiledRead>,
}

/// One compiled read: for which statement, from which neighbour, which
/// statements it tested and at what depth, which it bound by id, and what it
/// kept.
#[derive(Debug, Clone)]
pub struct CompiledRead {
    /// Its position among the request's compiled reads (`Step::Compiled`).
    pub number: usize,
    pub statement: Value,
    /// The neighbour toward the root it was walked from (its kept rows);
    /// `None` for the root.
    pub from: Option<Value>,
    /// The line it was walked along from `from`.
    pub along: Option<Value>,
    /// The statement's own rows were given (whole, by id), not walked to.
    pub given: bool,
    /// The statements beyond it, tested, each with its depth (1: a test of
    /// the read's own rows) and whether it was bound by id.
    pub tests: Vec<(Value, usize, bool)>,
    /// The rows it kept.
    pub rows: usize,
    /// Its own walks or rows were cut.
    pub cut: bool,
    /// What it kept is a lower bound: it was cut, or the neighbour it was
    /// walked from was.
    pub lower_bound: bool,
    /// Not issued: the neighbour it would walk from kept nothing.
    pub skipped: bool,
}

/// A core the worklist answered, and why.
#[derive(Debug, Clone)]
pub struct Fallback {
    pub tree: usize,
    pub statements: Vec<Value>,
    pub why: String,
}

/// The plan the compiled cores of a query are read from.
pub(super) struct Plan {
    pub(super) ir: Ir,
    pub(super) placed: Placed,
}

impl Plan {
    /// The query's plan, placed from the probes the execution made, as
    /// `askl explain` places it.  `statements` in pre-order, the root left
    /// out.
    pub(super) fn of(
        statements: &[Rc<Statement>],
        root: &Statement,
        ctx: &ExecutionContext,
    ) -> Self {
        let root_key = root as *const Statement as usize;
        let (ir, numbers) = crate::plan::build::of_statements_under(statements, root_key);
        let counts = crate::plan::build::counts_of(statements, &numbers, &ir, ctx);
        let placed = crate::plan::place_reads(&ir, &counts, &ctx.budgets);
        Plan { ir, placed }
    }
}

/// Why a core cannot be compiled, if it cannot: the first statement whose
/// form the compiler does not take, or the plan's stop.
fn unsupported(plan: &Plan, members: &[Value], statements: &[Rc<Statement>]) -> Option<String> {
    if let Some(stop) = plan
        .placed
        .stops
        .iter()
        .find(|s| members.contains(&stop_statement(s)))
    {
        return Some(format!(
            "the plan stops: {}",
            stop.sentence(&plan.ir, &plan.placed)
        ));
    }
    for &v in members {
        let op = plan.ir.statement(v)?;
        let statement = &statements[v - 1];
        if let Some(&o) = op.operands.first() {
            let text = plan.ir.operand(o).map_or("?", |o| o.text.as_str());
            return Some(format!("`{}` reads a source (`{text}`)", op.text));
        }
        if statement.command().has_layer_spec() {
            return Some(format!("`{}` materialises a layer", op.text));
        }
        if statement.predicate().refinement().is_none() {
            return Some(format!(
                "`{}`: its words are not one predicate the compiler can read",
                op.text
            ));
        }
    }
    None
}

fn stop_statement(stop: &Stop) -> Value {
    match *stop {
        Stop::NothingAnchors { statement }
        | Stop::TooManyTests { statement, .. }
        | Stop::TooDeep { statement, .. } => statement,
    }
}

/// The lines of a core, each `(value, condition)`.
fn lines_of(plan: &Plan, conditions: &[Value]) -> Vec<(Value, ConditionOp)> {
    conditions
        .iter()
        .filter_map(|&c| match plan.ir.get(c) {
            Some(crate::plan::Op::Condition(op)) => Some((c, *op)),
            _ => None,
        })
        .collect()
}

/// The order a core is read in from `root`: the root, then outward
/// breadth-first, lines in number order; each statement with the
/// neighbour toward the root, the line between them, and whether that
/// neighbour is its parent.
pub(crate) fn outward(
    root: Value,
    lines: &[(Value, ConditionOp)],
) -> Vec<(Value, Option<(Value, Value, bool)>)> {
    let mut order = vec![(root, None)];
    let mut seen: HashSet<Value> = HashSet::from([root]);
    let mut at = 0;
    while at < order.len() {
        let x = order[at].0;
        for (c, line) in lines {
            let (y, near_is_parent) = if line.parent == x {
                (line.child, true)
            } else if line.child == x {
                (line.parent, false)
            } else {
                continue;
            };
            if seen.insert(y) {
                order.push((y, Some((x, *c, near_is_parent))));
            }
        }
        at += 1;
    }
    order
}

/// The statements beyond `v`, away from `from`, as nodes of a compiled read,
/// with each statement's depth and whether it was given, in the order they
/// are tested.
struct Nodes<'a> {
    plan: &'a Plan,
    statements: &'a [Rc<Statement>],
    lines: &'a [(Value, ConditionOp)],
    ctx: &'a ExecutionContext,
}

impl Nodes<'_> {
    /// The ids `v` was read whole by itself to, when the plan reads it by
    /// itself and its probe resolved it.
    fn given(&self, v: Value) -> Option<Vec<SymbolInstanceId>> {
        if !matches!(self.plan.placed.placement.get(&v), Some(Placement::Read(_))) {
            return None;
        }
        self.ctx
            .probes
            .resolved(statement_key(&self.statements[v - 1]))
            .map(|ids| ids.ids().to_vec())
    }

    fn node(
        &self,
        v: Value,
        from: Option<Value>,
        depth: usize,
        tests: &mut Vec<(Value, usize, bool)>,
    ) -> CoreNode {
        let statement = &self.statements[v - 1];
        let given = self.given(v);
        if depth > 0 {
            tests.push((v, depth, given.is_some()));
        }
        let mut beyond = Vec::new();
        for (_, line) in self.lines {
            let (y, beyond_is_child) = if line.parent == v {
                (line.child, true)
            } else if line.child == v {
                (line.parent, false)
            } else {
                continue;
            };
            if Some(y) == from {
                continue;
            }
            beyond.push(CoreLine {
                edge: line.edge,
                beyond_is_child,
                node: self.node(y, Some(v), depth + 1, tests),
            });
        }
        CoreNode {
            predicate: statement
                .predicate()
                .refinement()
                .expect("checked by `unsupported`")
                .clone(),
            unfolded_only: !statement.names_a_start()
                && statement.listing_mode() != TraversalMode::Unnest,
            given,
            beyond,
        }
    }
}

/// The "at least N" notice of a statement a cut walk left a lower bound of.
/// OPEN (A4): the design gives the words "at least N" and no sentence.
pub(crate) fn at_least(statement: &Statement, rows: usize) -> Diagnostic {
    let span = statement.command().query_statement_span().clone();
    let text = span.as_str().trim().to_string();
    Diagnostic::truncation(
        span,
        format!(
            "at least {rows} in `{text}`: the read that found them stopped at its limit, so \
             each is a true match and there may be more. Narrow it with a name or glob, a \
             type filter, `hide(...)`, `project(...)`, or fewer hops"
        ),
    )
}

fn failed(statement: &Statement, what: &str, e: anyhow::Error) -> pest::error::Error<Rule> {
    pest::error::Error::new_from_span(
        pest::error::ErrorVariant::CustomError {
            message: format!("Failed to {what}: {e}"),
        },
        statement.command().query_statement_span().as_pest_span(),
    )
}

/// Compile the cores of top-level statement `tree` (by position) that can
/// be compiled: read them, install their rows as the statements'
/// selections, and mark the statements final.
pub(super) async fn compile_tree(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statements: &[Rc<Statement>],
    plan: &Plan,
    tree: usize,
) -> Result<(), pest::error::Error<Rule>> {
    let cores: Vec<crate::plan::place::CorePlan> = plan
        .placed
        .cores
        .iter()
        .filter(|c| c.tree == tree && c.statements.len() > 1)
        .cloned()
        .collect();
    for core in cores {
        let Some(root) = core.root else {
            ctx.compiled.fallbacks.push(Fallback {
                tree,
                statements: core.statements.clone(),
                why: "nothing in the core names where to start".to_string(),
            });
            continue;
        };
        if let Some(why) = unsupported(plan, &core.statements, statements) {
            ctx.compiled.fallbacks.push(Fallback {
                tree,
                statements: core.statements.clone(),
                why,
            });
            continue;
        }
        let lines = lines_of(plan, &core.conditions);
        let budgets = WalkBudgets {
            target_walk: ctx.budgets.target_walk,
            extent_walk: ctx.budgets.extent_walk,
        };

        // The reads, root first, outward.
        let mut kept: HashMap<Value, (Vec<SymbolInstanceId>, bool)> = HashMap::new();
        let mut reads: Vec<CompiledRead> = Vec::new();
        for (v, near) in outward(root, &lines) {
            let statement = &statements[v - 1];
            let mut tests = Vec::new();
            let nodes = Nodes {
                plan,
                statements,
                lines: &lines,
                ctx,
            };
            let node = nodes.node(v, near.map(|(n, _, _)| n), 0, &mut tests);
            let given = node.given.is_some();
            let number = ctx.compiled.reads;
            ctx.compiled.reads += 1;
            let (start, near_cut) = match near {
                None => (Some(CoreStart::Root), false),
                Some((n, c, near_is_parent)) => {
                    let (rows, cut) = &kept[&n];
                    let edge = lines
                        .iter()
                        .find(|(value, _)| *value == c)
                        .map(|(_, line)| line.edge)
                        .expect("a line of the core");
                    // Nothing kept of the neighbour: nothing relates to it.
                    let start = (!rows.is_empty()).then(|| CoreStart::From {
                        near: rows.clone(),
                        edge,
                        near_is_parent,
                    });
                    (start, *cut)
                }
            };
            let (ids, cut, skipped) = match start {
                Some(start) => {
                    let read = CoreRead {
                        start,
                        node,
                        budgets,
                    };
                    let issuer = Issuer {
                        statement: Some(statement_key(statement)),
                        step: Step::Compiled(number),
                    };
                    let rows = issued_for(issuer, cfg.index.read_core(&read, &ctx.eph))
                        .await
                        .map_err(|e| failed(statement, "read a compiled core", e))?;
                    (rows.ids.into_ids(), rows.cut, false)
                }
                None => (Vec::new(), false, true),
            };
            reads.push(CompiledRead {
                number,
                statement: v,
                from: near.map(|(n, _, _)| n),
                along: near.map(|(_, c, _)| c),
                given,
                tests,
                rows: ids.len(),
                cut,
                lower_bound: cut || near_cut,
                skipped,
            });
            kept.insert(v, (ids, cut || near_cut));
        }

        // Each statement's rows, read back by id, are its selection.
        for read in &reads {
            let statement = statements[read.statement - 1].clone();
            let (ids, lower_bound) = kept[&read.statement].clone();
            let (eph, parent_scope, children_scope, demands, bound) = stage_read(ctx, &statement);
            let issuer = Issuer {
                statement: Some(statement_key(&statement)),
                step: Step::Compiled(read.number),
            };
            let mut selection: Selection = issued_for(
                issuer,
                crate::verb::find_symbol_by_instance_id(
                    &cfg.index,
                    statement.predicate(),
                    &ids,
                    parent_scope,
                    children_scope,
                    demands,
                    bound,
                    &eph,
                ),
            )
            .await
            .map_err(|e| failed(&statement, "read a compiled core's rows", e))?;
            if lower_bound {
                selection.mark_cut();
            }
            let selectors: Vec<crate::verb::SelectorId> =
                statement.command().selectors().map(|s| s.id()).collect();
            for id in selectors {
                ctx.registry.add_by_id(id, Some(selection.clone()));
            }
            let mut state = statement.get_state_mut();
            state
                .warnings
                .retain(|w| w.kind != DiagnosticKind::Truncation);
            if lower_bound {
                state
                    .warnings
                    .push(at_least(&statement, selection.nodes.len()));
            }
            drop(state);
            ctx.compiled.finals.insert(statement_key(&statement));
        }
        ctx.compiled.cores.push(CompiledCore {
            tree,
            statements: core.statements.clone(),
            conditions: core.conditions.clone(),
            root,
            reads,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use index::edge::Edge;

    fn line(parent: Value, child: Value) -> ConditionOp {
        ConditionOp {
            parent,
            child,
            edge: Edge::ALL,
        }
    }

    /// From the root outward, breadth-first, lines in number order: each
    /// statement once, with the neighbour toward the root and the line.
    #[test]
    fn a_core_is_read_from_its_root_outward() {
        // %1 { %2 { %3 } ; %4 }, lines %5 (%2 in %1), %6 (%3 in %2), %7 (%4 in %1).
        let lines = vec![(5, line(1, 2)), (6, line(2, 3)), (7, line(1, 4))];
        assert_eq!(
            outward(3, &lines),
            vec![
                (3, None),
                (2, Some((3, 6, false))),
                (1, Some((2, 5, false))),
                (4, Some((1, 7, true))),
            ]
        );
        assert_eq!(
            outward(1, &lines),
            vec![
                (1, None),
                (2, Some((1, 5, true))),
                (4, Some((1, 7, true))),
                (3, Some((2, 6, true))),
            ]
        );
    }
}
