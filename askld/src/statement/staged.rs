//! A CORE TOO BIG FOR ONE READ IS READ IN STAGES FROM ITS WHOLE STATEMENTS
//! (unit G1a; `14-to-d1-plan.md` §3.1; `DECISIONS.md` §4d: "the engine
//! splits the core as if with labels, plus a pass back"), with the switch of
//! unit A4 on.
//!
//! A core whose one read the plan stops at (more than K tests or D levels,
//! `plan::place::Stop`) is read statement by statement from what is
//! already known, round by round, each round placed by
//! [`crate::plan::place_reads`] from what the rounds before it found
//! ([`crate::plan::place::StagedCore`], which states the rule).  The engine
//! loops here, one round at a time:
//!
//! - SEEDS: the core's whole statements: those whose wave-0 probe resolved,
//!   and those a source gave their rows (units C1, C3, X2).
//! - A ROUND reads every statement next to a whole one by itself, bound by
//!   all its whole neighbours: one compiled read of the sub-core {the
//!   statement, those neighbours} ([`Nodes`] with that sub-core's lines,
//!   rooted at the smallest of them), the round's reads concurrently.
//! - WHOLE (no walk past its budget, its rows within the read cap): the
//!   statement becomes whole, its rows handed on as ids exactly as unit C1
//!   hands on a label's ([`StagedHow::Whole`], bound by [`Nodes::given`],
//!   counted exact by `plan::build::counts_of`).  Its rows are a superset of
//!   its final rows (each final row relates to a final row, so to a row, of
//!   each whole neighbour), which is all a later read needs of them.  A
//!   WHOLE STAGE WITH NO ROWS ENDS THE CORE: every statement of it is
//!   empty, whole, and the note is the one that stage's read gives.
//! - CUT: not trusted as a set; read again only once a further neighbour is
//!   whole ([`StagedHow::Cut`] records the neighbours it was read from).
//!   When no round is left to read, a cut statement is HANDED ON CUT
//!   ([`StagedHow::Handed`]): what it kept is bound into the core's read as
//!   a test of its rows, unit C1's cut label, and every statement of the
//!   core is then a lower bound ("at least N" / "none found …",
//!   [`super::compiled::at_least`]).
//! - THE BUDGET: at most [`STAGE_READS_PER_STATEMENT`] stage reads per
//!   statement of the core; a round past it is not read, and every
//!   statement not yet whole or handed on is handed on cut with what it
//!   kept (nothing, if it was never read).
//! - THE PASS BACK: once every statement is whole or handed on, the plan no
//!   longer stages the core, and it is read once as any other
//!   ([`super::compiled`]): outward, inward, read back out, then the
//!   read-backs by id and the optional statements, unchanged.
//!
//! Every row shown is a true row: the core's last read is the full
//! reduction of the whole core, and what the stages give it only narrows
//! it (a whole stage's rows hold every final row; a cut one's bound as a
//! test can only remove rows, and then the answer says so).
//!
//! DEPARTURES FROM `14-to-d1-plan.md` §3.1 (no rings yet, unit G1b), each
//! the conservative reading:
//! - A statement no whole statement is next to, once nothing more can be
//!   read from whole ones and every cut one is handed on, is read from the
//!   neighbours handed on (its stage is cut: its input is a lower bound),
//!   rather than left unread; and a core with no whole statement at all is
//!   started by reading its root by itself (its own rows).  So every
//!   statement ends whole or handed on, and the core's read binds them
//!   all.
//! - A stage read binds all the statement's whole neighbours, however many:
//!   it is one level deep, and K is not applied to it (a statement with 49
//!   children that test it is read bound by all 49).

use super::compiled::{
    emptiness_note, failed, lines_of, outward, record_below, CompiledStatement, EndedNote, Nodes,
    Plan,
};
use super::*;
use crate::plan::place::{CorePlan, Driver, Read as PlacedRead, RootWhy, Round, Stop};
use crate::plan::{ConditionOp, Value};
use index::db_diesel::{CoreRead, CoreRows, WalkBudgets};
use std::collections::BTreeSet;

/// At most this many stage reads per statement of a core read in stages
/// (`14-to-d1-plan.md` §3.1 step 7, a default): past it, every statement
/// not yet whole or handed on is handed on cut.
pub const STAGE_READS_PER_STATEMENT: usize = 4;

/// What the stages of a core read in stages found of one statement.
#[derive(Debug, Clone)]
pub struct StagedRows {
    /// The rows its last stage kept.
    pub ids: Vec<SymbolInstanceId>,
    pub how: StagedHow,
    /// The neighbours its last stage read was bound by, by the engine's
    /// identity for them (`statement_key`): its rows were READ THROUGH the
    /// edges to these, and through any other edge they are every row the
    /// statement can have there, as a probe's are through the neighbours it
    /// was not bound by (`ProbeFacts::through`).  `None` when no stage read
    /// gave the rows (handed on unread, or emptied by a stage that ended
    /// the core).
    pub bound_by: Option<Vec<usize>>,
}

/// How a stage left a statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StagedHow {
    /// Whole: its rows are known exactly and bound into later reads as ids.
    Whole,
    /// Read bound by the whole neighbours `from` and cut: read again once a
    /// neighbour beyond them is whole, else handed on.
    Cut { from: BTreeSet<Value> },
    /// Handed on cut: bound into later reads as a test of its rows.
    Handed,
}

/// What `askl explain` prints of a core read in stages.
#[derive(Debug, Clone)]
pub struct Staging {
    pub tree: usize,
    pub statements: Vec<Value>,
    /// The stop of its one read, as first placed.
    pub stop: Option<Stop>,
    pub rounds: Vec<StageRound>,
}

/// One round of a core read in stages.
#[derive(Debug, Clone)]
pub enum StageRound {
    /// The statements read by themselves, each a placed read and what its
    /// read kept of it.
    Read(Vec<StageRead>),
    /// The statements handed on cut, each with how many rows it kept: no
    /// round was left to read, or the stage budget was spent.
    Hand(Vec<(Value, usize)>),
}

/// One stage read and what it kept of its statement.
#[derive(Debug, Clone)]
pub struct StageRead {
    /// Its position among the request's stage reads (`Step::Stage`).
    pub number: usize,
    pub read: PlacedRead,
    pub kept: CompiledStatement,
}

/// One stage read, prepared from the round placed.
struct Prepared {
    statement: Value,
    root: Value,
    lines: Vec<(Value, ConditionOp)>,
    read: CoreRead,
    /// What it is bound by makes it cut, whatever its walks.
    cut_by_input: bool,
    /// The whole statements it is bound by.
    from: BTreeSet<Value>,
    /// Every statement it is bound by, whole or not (the walk's start
    /// included).
    bound_by: BTreeSet<Value>,
    tested: Option<index::db_diesel::LeafTest>,
    number: usize,
    placed: PlacedRead,
}

/// What a core read in stages leaves for its one read: the plan it is read
/// from, the core as placed in it, the note of a whole, empty stage that
/// ended it, and the rows of a last stage read that already was the core's
/// read ([`covers_the_core`]).
pub(super) type StagedCore = (Plan, CorePlan, Option<EndedNote>, Option<CoreRows>);

/// READ CORE `core` IN STAGES until every statement of it is whole or
/// handed on; return the plan the core's one read is then read from, the
/// core as placed in it, and, when a whole, empty stage ended the core, the
/// note that stage's read gave.  `root` is the query's root statement.
///
/// When the last round read one statement bound by all its neighbours, and
/// they are every other statement of the core with every line of it, that
/// stage read WAS the core's read: what it kept of each statement lies on a
/// full match of the whole core.  Whole and with a match, its rows are
/// returned too, and the core is not read again from what it found
/// (`compiled::compile_core`): the read would ask the same question of rows
/// that only narrow it, and keep the same rows.
pub(super) async fn stage_core(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statements: &[Rc<Statement>],
    root: &Statement,
    core: &CorePlan,
) -> Result<StagedCore, pest::error::Error<Rule>> {
    let budget = STAGE_READS_PER_STATEMENT * core.statements.len();
    let mut made = 0;
    let mut ended: Option<EndedNote> = None;
    let mut covered: Option<CoreRows> = None;
    let mut staging: Option<Staging> = None;
    loop {
        let plan = Plan::of(statements, root, ctx);
        let next = plan
            .placed
            .staged
            .iter()
            .find(|s| s.statements == core.statements)
            .cloned();
        let staging = staging.get_or_insert_with(|| Staging {
            tree: core.tree,
            statements: core.statements.clone(),
            stop: next.as_ref().and_then(|s| s.stop),
            rounds: Vec::new(),
        });
        let Some(next) = next else {
            let placed = plan
                .placed
                .cores
                .iter()
                .find(|c| c.statements == core.statements)
                .cloned()
                .expect("a core is placed every time");
            ctx.compiled.stagings.push(staging.clone());
            return Ok((plan, placed, ended, covered));
        };
        let key = |v: Value| statement_key(&statements[v - 1]);
        match next.round {
            Round::Hand(handed) => {
                covered = None;
                let mut record = Vec::new();
                for v in handed {
                    let rows = hand_on(ctx, key(v));
                    record.push((v, rows));
                }
                staging.rounds.push(StageRound::Hand(record));
            }
            Round::Read(reads) if made + reads.len() > budget => {
                // THE BUDGET IS SPENT: every statement not yet whole or
                // handed on is handed on cut, with what it kept.
                covered = None;
                let mut record = Vec::new();
                for &v in &core.statements {
                    if crate::plan::place::bound_by_ids(&plan.ir, &plan.counts, &ctx.budgets, v) {
                        continue;
                    }
                    let rows = hand_on(ctx, key(v));
                    record.push((v, rows));
                }
                staging.rounds.push(StageRound::Hand(record));
            }
            Round::Read(reads) => {
                made += reads.len();
                let (record, end, covering) =
                    read_round(ctx, cfg, statements, &plan, core, reads).await?;
                covered = covering;
                staging.rounds.push(StageRound::Read(record));
                if let Some(note) = end {
                    // A WHOLE STAGE WITH NO ROWS ENDS THE CORE: no match of
                    // the core can pass it, so every statement is empty.
                    ended = Some(note);
                    let plan = Plan::of(statements, root, ctx);
                    for &v in &core.statements {
                        if !crate::plan::place::bound_by_ids(
                            &plan.ir,
                            &plan.counts,
                            &ctx.budgets,
                            v,
                        ) {
                            ctx.compiled.staged.insert(
                                key(v),
                                StagedRows {
                                    ids: Vec::new(),
                                    how: StagedHow::Whole,
                                    bound_by: None,
                                },
                            );
                        }
                    }
                }
            }
        }
    }
}

/// Hand the statement (by identity) on cut with what its stages kept of it
/// (nothing, when none read it); how many rows that is.
fn hand_on(ctx: &mut ExecutionContext, key: usize) -> usize {
    let (ids, bound_by) = ctx
        .compiled
        .staged
        .get(&key)
        .map(|s| (s.ids.clone(), s.bound_by.clone()))
        .unwrap_or_default();
    let rows = ids.len();
    ctx.compiled.staged.insert(
        key,
        StagedRows {
            ids,
            how: StagedHow::Handed,
            bound_by,
        },
    );
    rows
}

/// Read one round's stage reads, concurrently, and record what each found.
/// Also, when one of them was whole and empty (the first by statement), the
/// note its read gives; and, when the round was one read that
/// [`covers_the_core`], whole and with a match, its rows.
async fn read_round(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statements: &[Rc<Statement>],
    plan: &Plan,
    core: &CorePlan,
    reads: Vec<PlacedRead>,
) -> Result<(Vec<StageRead>, Option<EndedNote>, Option<CoreRows>), pest::error::Error<Rule>> {
    let all_lines = lines_of(plan, &core.conditions);
    let first = ctx.compiled.stage_reads;
    ctx.compiled.stage_reads += reads.len();
    let mut prepared = Vec::with_capacity(reads.len());
    for (at, placed) in reads.into_iter().enumerate() {
        let statement = placed.of;
        let (root, mut members) = match &placed.driver {
            Driver::Walk { from, .. } => (*from, vec![*from, statement]),
            _ => (statement, vec![statement]),
        };
        members.extend(placed.bound.iter().map(|b| b.value));
        let lines: Vec<(Value, ConditionOp)> = all_lines
            .iter()
            .filter(|(_, l)| {
                (l.parent == statement && members.contains(&l.child))
                    || (l.child == statement && members.contains(&l.parent))
            })
            .copied()
            .collect();
        // A core nothing starts (unit C4) read from its driver by itself
        // spends its budget on it.
        let budgeted = root == statement
            && plan.placed.cores.iter().any(|c| {
                c.statements == core.statements
                    && c.root == statement
                    && matches!(c.why, RootWhy::Budgeted(_))
            });
        let budgets = if budgeted {
            let rows = ctx.budgets.all_rows;
            WalkBudgets {
                target_walk: rows,
                extent_walk: rows,
                root_rows: rows,
            }
        } else {
            WalkBudgets {
                target_walk: ctx.budgets.target_walk,
                extent_walk: ctx.budgets.extent_walk,
                root_rows: ctx.budgets.extent_walk,
            }
        };
        let nodes = Nodes {
            plan,
            budgeted: budgeted.then_some(root),
            statements,
            lines: &lines,
            ctx,
        };
        let read = CoreRead {
            root: nodes.node(root, None),
            budgets,
        };
        let tested = read
            .root
            .beyond
            .iter()
            .find(|l| l.node.tag == statement)
            .and_then(|l| l.tested);
        let from: BTreeSet<Value> = members
            .iter()
            .copied()
            .filter(|&w| w != statement && nodes.given(w).is_some())
            .collect();
        let cut_by_input = nodes.cut_by_input(&members);
        let bound_by: BTreeSet<Value> = members
            .iter()
            .copied()
            .filter(|&w| w != statement)
            .collect();
        prepared.push(Prepared {
            statement,
            root,
            lines,
            read,
            cut_by_input,
            from,
            bound_by,
            tested,
            number: first + at,
            placed,
        });
    }

    let eph = ctx.eph.clone();
    let futs = prepared.iter().map(|p| {
        let issuer = Issuer {
            statement: Some(statement_key(&statements[p.statement - 1])),
            step: Step::Stage(p.number),
        };
        issued_for(issuer, cfg.index.read_core(&p.read, &eph))
    });
    let results = futures::future::join_all(futs).await;

    let mut record = Vec::with_capacity(prepared.len());
    let mut end: Option<EndedNote> = None;
    let mut covering: Option<CoreRows> = None;
    let one_read = prepared.len() == 1;
    for (p, result) in prepared.into_iter().zip(results) {
        let statement = &statements[p.statement - 1];
        let rows = result.map_err(|e| failed(statement, "read a stage of a core", e))?;
        record_below(ctx, statements, &p.read, &rows, p.cut_by_input);
        if one_read
            && covers_the_core(&p, core, &all_lines)
            && !p.cut_by_input
            && rows.kept.iter().all(|k| !k.cut && !k.ids.is_empty())
        {
            covering = Some(rows.clone());
        }
        // What the read kept of each statement of the stage, in its order:
        // the note of an empty stage reads all of them.
        let mut kept: Vec<CompiledStatement> = Vec::new();
        let mut ids = Vec::new();
        let mut cut = false;
        for (v, near) in outward(p.root, &p.lines) {
            let Some(k) = rows.kept.iter().find(|k| k.tag == v) else {
                continue;
            };
            let lower_bound = k.cut || p.cut_by_input;
            if v == p.statement {
                ids = k.ids.ids().to_vec();
                cut = lower_bound;
            }
            kept.push(CompiledStatement {
                staged: false,
                cut_staged: false,
                statement: v,
                from: near.map(|(n, _, _)| n),
                along: near.map(|(_, c, _)| c),
                given: v != p.statement,
                cut_label: false,
                tested: if v == p.statement { p.tested } else { None },
                rows: k.ids.ids().len(),
                lower_bound,
            });
        }
        if !cut && ids.is_empty() && end.is_none() {
            let note = emptiness_note(
                ctx,
                statements,
                &p.lines,
                &p.read,
                rows.facts.as_ref(),
                &kept,
            );
            end = Some(note);
        }
        let how = if cut {
            StagedHow::Cut {
                from: p.from.clone(),
            }
        } else {
            StagedHow::Whole
        };
        let bound_by = p
            .bound_by
            .iter()
            .map(|&w| statement_key(&statements[w - 1]))
            .collect();
        ctx.compiled.staged.insert(
            statement_key(statement),
            StagedRows {
                ids,
                how,
                bound_by: Some(bound_by),
            },
        );
        let mine = kept
            .into_iter()
            .find(|k| k.statement == p.statement)
            .expect("a stage keeps its statement");
        record.push(StageRead {
            number: p.number,
            read: p.placed,
            kept: mine,
        });
    }
    Ok((record, end, covering))
}

/// Whether a stage read is the read of its whole core: it binds every other
/// statement of the core, by every line of the core.
fn covers_the_core(p: &Prepared, core: &CorePlan, all_lines: &[(Value, ConditionOp)]) -> bool {
    p.lines.len() == all_lines.len()
        && core
            .statements
            .iter()
            .all(|&v| v == p.statement || p.bound_by.contains(&v))
}
