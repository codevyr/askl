//! A CORE TOO BIG FOR ONE READ IS READ IN STAGES FROM ITS WHOLE STATEMENTS
//! (unit G1a; `14-to-d1-plan.md` §3.1; `DECISIONS.md` §4d: "the engine
//! splits the core as if with labels, plus a pass back").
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
//! - A ROUND reads a statement next to a whole one by itself, bound by
//!   all its whole neighbours: one compiled read of the sub-core {the
//!   statement, those neighbours} ([`Nodes`] with that sub-core's lines,
//!   rooted at the one whose walk is cheapest, unit E4).  READS ARE MADE
//!   CHEAPEST FIRST (unit E5): of the statements that could be read, the
//!   round reads the one whose read the estimator finds cheapest, and
//!   beside it, concurrently, those that cannot be wasted (every neighbour
//!   whole: `plan::place::Placer::cheapest_first`).
//! - WHAT A READ WALKED IS FED BACK (unit E5, law 5 "fresh"): each bounded
//!   step from the whole statement a stage or ring is driven from is the
//!   count of that walk ([`walked_counts`]), as a count read would have
//!   found it, so the next round is placed from it.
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
//! - A CUT STAGE IS READ WITH ITS NEIGHBOURS (unit G1b; the owner: "starting
//!   with z, caching it and if it is cut, fuse into {z} and so on"): when no
//!   statement is left next to a whole one, the cut statement whose ring
//!   is the cheapest read (unit E4) is read in a RING ([`crate::plan::place::Ring`]): with
//!   the pending statements within distance k of it and the whole ones
//!   bounding them, as one compiled read, k = 1, 2, … while the ring's
//!   placement stays within the limits of one read.  Whole: every statement
//!   of it is whole and the rounds go on.  Cut: each keeps what the ring
//!   kept, and only a larger ring is read next.  A ring read counts against
//!   the stage budget once for each of its pending statements.
//!   When no ring is left to read, a cut statement is HANDED ON CUT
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
//! DEPARTURES FROM `14-to-d1-plan.md` §3.1, each the conservative reading:
//! - A ring is held to the limits of one read ([`crate::plan::budgets::TESTS`],
//!   [`crate::plan::budgets::DEPTH`]), not to the request's K and D: those
//!   decide only that a core is read in stages (a test lowers them to
//!   stage every core).
//! - No ring is read once it cannot make the answer whole: after a
//!   statement of the core was handed on, or while a cut statement has
//!   only whole neighbours (its stage was bound by all of them).  A ring
//!   still cut at its largest hands on every cut statement, its own with
//!   what it kept, as unit G1a hands them on.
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
use crate::plan::place::{CorePlan, Driver, Read as PlacedRead, Ring, RootWhy, Round, Stop};
use crate::plan::{Arm, ConditionOp, Count, End, Value, Walk};
use index::db_diesel::{CoreNode, CoreRead, CoreRows, CoreWalked, WalkBudgets, WalkedArm};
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
    /// statement can have there (`notices::rows_not_read_through`).  `None`
    /// when no stage read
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
    /// neighbour beyond them is whole, else read with its neighbours or
    /// handed on.  `ring`: the pending statements of the largest ring read
    /// around it, found cut (unit G1b, [`crate::plan::place::Ring`]).
    Cut {
        from: BTreeSet<Value>,
        ring: Option<BTreeSet<Value>>,
    },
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
    /// A ring read (unit G1b): the read as placed, and what it kept of each
    /// of its pending statements, in the order read.
    Ring(RingRead),
}

/// One ring read and what it kept of its pending statements (unit G1b).
#[derive(Debug, Clone)]
pub struct RingRead {
    /// Its position among the request's stage reads (`Step::Stage`).
    pub number: usize,
    pub read: PlacedRead,
    pub kept: Vec<CompiledStatement>,
    /// How many rows each bounded step of its read walked (unit E8).
    pub walked: Vec<index::db_diesel::CoreWalked>,
}

/// One stage read and what it kept of its statement.
#[derive(Debug, Clone)]
pub struct StageRead {
    /// Its position among the request's stage reads (`Step::Stage`).
    pub number: usize,
    pub read: PlacedRead,
    pub kept: CompiledStatement,
    /// How many rows each bounded step of its read walked (unit E8).
    pub walked: Vec<index::db_diesel::CoreWalked>,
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
/// full match of the whole core.  Whole, its rows are returned too, and the
/// core is not read again from what it found (`compiled::compile_core`): the
/// read would ask the same question of rows that only narrow it, and keep
/// the same rows; whole and empty, it keeps none, as the stage did (unit U3).
///
/// CUT, the core IS read again (unit U3): its statements are handed on with
/// what it kept, and the pass back is a different read (every statement
/// bound as ids, every line a test, nothing walked), which can keep fewer
/// rows than the cut read (those toward the root of a statement cut at the
/// read cap, whose matches ran through rows past the cap) or more of a whole
/// statement (rows whose walk out of it was cut short).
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
            round if made + round.reads() > budget => {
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
                    ended = Some(note);
                    end_the_core(ctx, statements, root, core);
                }
            }
            Round::Ring(ring) => {
                made += ring.statements.len();
                let (record, end, covering) =
                    read_ring(ctx, cfg, statements, &plan, core, *ring).await?;
                covered = covering;
                staging.rounds.push(StageRound::Ring(record));
                if let Some(note) = end {
                    ended = Some(note);
                    end_the_core(ctx, statements, root, core);
                }
            }
        }
    }
}

/// A WHOLE STAGE (or ring) WITH NO ROWS ENDS THE CORE: no match of the core
/// can pass it, so every statement not yet whole or handed on is empty and
/// whole.
fn end_the_core(
    ctx: &mut ExecutionContext,
    statements: &[Rc<Statement>],
    root: &Statement,
    core: &CorePlan,
) {
    let plan = Plan::of(statements, root, ctx);
    for &v in &core.statements {
        if !crate::plan::place::bound_by_ids(&plan.ir, &plan.counts, &ctx.budgets, v) {
            ctx.compiled.staged.insert(
                statement_key(&statements[v - 1]),
                StagedRows {
                    ids: Vec::new(),
                    how: StagedHow::Whole,
                    bound_by: None,
                },
            );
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
/// [`covers_the_core`], whole, its rows (empty or not).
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
            .cloned()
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
            antijoins: &[],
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
        if p.from.contains(&p.root) {
            feed_walked(ctx, statements, p.root, &p.lines, &rows.walked);
        }
        if one_read
            && covers_the_core(&p, core, &all_lines)
            && !p.cut_by_input
            && rows.kept.iter().all(|k| !k.cut)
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
            // Not every instance read (unit U2b) is a lower bound of rows: a stage
            // binds it as cut.
            let lower_bound = k.cut || k.not_every_instance_read || p.cut_by_input;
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
                ring: None,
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
            walked: rows.walked.clone(),
        });
    }
    Ok((record, end, covering))
}

/// READ A RING (unit G1b): one compiled read of the ring's part of the core,
/// from the root its placement chose, its whole statements' ids bound.
/// Whole (no walk past its budget, every statement's rows within the read
/// cap, nothing cut bound into it): every pending statement of it becomes
/// whole with what the read kept of it; a whole statement with no row ends
/// the core, as a whole, empty stage does.  Cut: each keeps what the read
/// kept of it, cut, and the statement it was read around records the ring,
/// so that only a larger one is read next.  Each records what it was
/// narrowed by: every other statement of the ring.  Also, when the ring is
/// the whole core and whole, its rows (empty or not; the core is not read
/// again, as for a stage that [`covers_the_core`]).
async fn read_ring(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statements: &[Rc<Statement>],
    plan: &Plan,
    core: &CorePlan,
    ring: Ring,
) -> Result<(RingRead, Option<EndedNote>, Option<CoreRows>), pest::error::Error<Rule>> {
    fn tested_in(node: &CoreNode, v: Value) -> Option<index::db_diesel::LeafTest> {
        node.beyond.iter().find_map(|l| {
            if l.node.tag == v {
                l.tested
            } else {
                tested_in(&l.node, v)
            }
        })
    }
    let all_lines = lines_of(plan, &core.conditions);
    let lines: Vec<(Value, ConditionOp)> = all_lines
        .iter()
        .filter(|(c, _)| ring.lines.contains(c))
        .cloned()
        .collect();
    let members: Vec<Value> = ring.statements.iter().chain(&ring.bound).copied().collect();
    let number = ctx.compiled.stage_reads;
    ctx.compiled.stage_reads += 1;
    // A core nothing starts (unit C4) read from its driver spends its budget
    // on it.
    let budgeted = matches!(ring.why, RootWhy::Budgeted(_));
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
        budgeted: budgeted.then_some(ring.root),
        statements,
        lines: &lines,
        antijoins: &[],
        ctx,
    };
    let read = CoreRead {
        root: nodes.node(ring.root, None),
        budgets,
    };
    let cut_by_input = nodes.cut_by_input(&members);
    let root_whole = nodes.given(ring.root).is_some();
    // The whole neighbours of each pending statement, in the whole core.
    let whole_neighbours: Vec<BTreeSet<Value>> = ring
        .statements
        .iter()
        .map(|&v| {
            all_lines
                .iter()
                .filter_map(|(_, l)| {
                    if l.parent == v {
                        Some(l.child)
                    } else if l.child == v {
                        Some(l.parent)
                    } else {
                        None
                    }
                })
                .filter(|&w| nodes.given(w).is_some())
                .collect()
        })
        .collect();

    let issuer = Issuer {
        statement: Some(statement_key(&statements[ring.around - 1])),
        step: Step::Stage(number),
    };
    let eph = ctx.eph.clone();
    let rows = issued_for(issuer, cfg.index.read_core(&read, &eph))
        .await
        .map_err(|e| failed(&statements[ring.around - 1], "read a ring of a core", e))?;
    record_below(ctx, statements, &read, &rows, cut_by_input);
    if root_whole {
        feed_walked(ctx, statements, ring.root, &lines, &rows.walked);
    }

    let whole = !cut_by_input
        && rows
            .kept
            .iter()
            .all(|k| !k.cut && !k.not_every_instance_read)
        && rows.kept.len() == members.len();
    let mut kept: Vec<CompiledStatement> = Vec::new();
    let mut found: Vec<(Value, Vec<SymbolInstanceId>)> = Vec::new();
    for (v, near) in outward(ring.root, &lines) {
        let Some(k) = rows.kept.iter().find(|k| k.tag == v) else {
            continue;
        };
        let pending = ring.statements.contains(&v);
        kept.push(CompiledStatement {
            staged: false,
            cut_staged: false,
            statement: v,
            from: near.map(|(n, _, _)| n),
            along: near.map(|(_, c, _)| c),
            given: !pending,
            cut_label: false,
            tested: tested_in(&read.root, v),
            rows: k.ids.ids().len(),
            lower_bound: k.cut || k.not_every_instance_read || cut_by_input,
        });
        if pending {
            found.push((v, k.ids.ids().to_vec()));
        }
    }
    let end = if whole && found.iter().any(|(_, ids)| ids.is_empty()) {
        Some(emptiness_note(
            ctx,
            statements,
            &lines,
            &read,
            rows.facts.as_ref(),
            &kept,
        ))
    } else {
        None
    };
    let covering =
        (whole && members.len() == core.statements.len() && lines.len() == all_lines.len())
            .then(|| rows.clone());
    let tried: BTreeSet<Value> = ring.statements.iter().copied().collect();
    for (at, &v) in ring.statements.iter().enumerate() {
        let ids = found
            .iter()
            .find(|(w, _)| *w == v)
            .map(|(_, ids)| ids.clone())
            .unwrap_or_default();
        let how = if whole {
            StagedHow::Whole
        } else {
            StagedHow::Cut {
                from: whole_neighbours[at].clone(),
                ring: (v == ring.around).then(|| tried.clone()),
            }
        };
        let bound_by = members
            .iter()
            .filter(|&&w| w != v)
            .map(|&w| statement_key(&statements[w - 1]))
            .collect();
        ctx.compiled.staged.insert(
            statement_key(&statements[v - 1]),
            StagedRows {
                ids,
                how,
                bound_by: Some(bound_by),
            },
        );
    }
    let kept = kept.into_iter().filter(|k| !k.given).collect();
    Ok((
        RingRead {
            number,
            read: ring.read,
            kept,
            walked: rows.walked.clone(),
        },
        end,
        covering,
    ))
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

/// WHAT A FINISHED READ WALKED, FED BACK (unit E5, `17-estimator.md` law 5
/// "fresh"): each count [`walked_counts`] finds in it is kept as the count
/// of its walk, by the identity of the child statement of the line, as a
/// count read keeps one (`compiled::count_walks`), unless one as informative
/// is known already (exact over a lower end, a higher lower end over a
/// lower one).
fn feed_walked(
    ctx: &mut ExecutionContext,
    statements: &[Rc<Statement>],
    root: Value,
    lines: &[(Value, ConditionOp)],
    walked: &[CoreWalked],
) {
    for ((child, walk), count) in walked_counts(root, lines, walked) {
        let at = (statement_key(&statements[child - 1]), walk);
        let better = match (ctx.compiled.walk_counts.get(&at), count) {
            (None, _) => true,
            (Some(Count::MoreThan(_)), Count::Exact(_)) => true,
            (Some(Count::MoreThan(m)), Count::MoreThan(n)) => n > *m,
            (Some(Count::Exact(_)), _) => false,
        };
        if better {
            ctx.compiled.walk_counts.insert(at, count);
        }
    }
}

/// THE WALKS A READ DRIVEN FROM `root` MEASURED, from what its bounded
/// steps walked (unit E8): each step from `root`'s rows along a line of
/// `lines` to its neighbour is the count of that walk (the line by its
/// child statement, the walk by the end it starts from and its relation),
/// exact when the step did not stop, more than its budget when it did.  The
/// same quantity a count read of the walk finds (`index` `count_side`; unit
/// E8's check holds them equal).  Only the steps from `root` are walks from
/// a set in hand; `root` must be a whole statement, its ids given.
fn walked_counts(
    root: Value,
    lines: &[(Value, ConditionOp)],
    walked: &[CoreWalked],
) -> Vec<((Value, Walk), Count)> {
    walked
        .iter()
        .filter(|w| w.from == root && w.tag != root)
        .filter_map(|w| {
            let (_, line) = lines.iter().find(|(_, l)| {
                (l.parent == root && l.child == w.tag) || (l.child == root && l.parent == w.tag)
            })?;
            let end = if line.parent == root {
                End::Parent
            } else {
                End::Child
            };
            let arm = match (w.arm, end) {
                (WalkedArm::Referred, End::Parent) | (WalkedArm::Referring, End::Child) => {
                    Arm::References
                }
                (WalkedArm::Contained, _) => Arm::Containment,
                _ => return None,
            };
            let child = if end == End::Parent { w.tag } else { root };
            let count = if w.stopped() {
                Count::MoreThan(w.budget)
            } else {
                Count::Exact(w.rows)
            };
            Some(((child, Walk { from: end, arm }), count))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use index::edge::Edge;

    fn walked(tag: usize, from: usize, arm: WalkedArm, rows: u64, budget: u64) -> CoreWalked {
        CoreWalked {
            tag,
            from,
            arm,
            rows,
            budget,
        }
    }

    /// `"a" { %2 { "b" } }`, %2 read from "b" (3) up its line (5), and
    /// from "a" (1) down its line (4): each step from the root is the count
    /// of its walk, by the child of the line and the end walked from; a
    /// step that stopped is more than its budget; steps from elsewhere (the
    /// root's own rows, a step beyond the first statement) are not walks
    /// from a set in hand.
    #[test]
    fn what_a_read_walked_from_its_root_is_the_count_of_the_walk() {
        let lines = [
            (
                4,
                ConditionOp {
                    parent: 1,
                    child: 2,
                    edge: Edge::ALL,
                    pair: None,
                },
            ),
            (
                5,
                ConditionOp {
                    parent: 2,
                    child: 3,
                    edge: Edge::ALL,
                    pair: None,
                },
            ),
        ];
        let up = [
            walked(3, 3, WalkedArm::Own, 1, 500_000),
            walked(2, 3, WalkedArm::Referring, 5_133, 30_000),
            walked(2, 3, WalkedArm::Contained, 4, 500_000),
            walked(1, 2, WalkedArm::Referring, 30_001, 30_000),
        ];
        let from_c = |arm| Walk {
            from: End::Child,
            arm,
        };
        assert_eq!(
            walked_counts(3, &lines, &up),
            vec![
                ((3, from_c(Arm::References)), Count::Exact(5_133)),
                ((3, from_c(Arm::Containment)), Count::Exact(4)),
            ]
        );
        let down = [
            walked(2, 1, WalkedArm::Referred, 500_001, 500_000),
            walked(2, 1, WalkedArm::Contained, 98, 500_000),
        ];
        let from_p = |arm| Walk {
            from: End::Parent,
            arm,
        };
        assert_eq!(
            walked_counts(1, &lines, &down),
            vec![
                ((2, from_p(Arm::References)), Count::MoreThan(500_000)),
                ((2, from_p(Arm::Containment)), Count::Exact(98)),
            ]
        );
    }
}
