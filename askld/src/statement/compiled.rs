//! `compile_core`: THE EXECUTOR OF A CORE (unit A4), behind the switch
//! [`ExecutionContext::compile_core`], on by default since unit A6.  With
//! the switch off (`ASKL_COMPILE_CORE=off`) the worklist answers every core
//! as before A4; the off value and the worklist's core path go with unit A7.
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
//! Phase M and wave 0 of the probes run as without the switch.  Then:
//!
//! 1. The plan of the query is placed ([`crate::plan`]) from wave 0
//!    (`Counts::own`) and, for a core whose direction is in doubt, from the
//!    count reads made right after it ([`count_walks`], unit A4d:
//!    `Counts::walks`, which choose the core's root), and the cores of the
//!    tree the compiler takes are decided ([`TreePlan`], unit A4c).  Their statements are not
//!    refined (the refinement rounds resolve a statement for the worklist;
//!    the compiled read resolves it), except in a core with an edge narrowed
//!    to a role word, whose notice reads those probes
//!    ([`TreePlan::not_refined`]); and their own reads (phase R) are not
//!    made: what those said that a user sees, "matched no symbols", is said
//!    from wave 0 ([`own_words_matched`], `Command::own_read_notices`).  A
//!    statement whose label a later tree uses keeps its own read
//!    ([`feeds_a_later_tree`]), and so does one with no wave-0 probe.
//! 2. For each core of two or more statements whose form the compiler takes
//!    ([`unsupported`]), ONE compiled read ([`index::db_diesel::CoreRead`],
//!    unit A4b), when the tree's worklist starts: from the root, the
//!    statements beyond are walked to outward
//!    (each walk keeping the pairs it found), their survivors kept inward
//!    (the nested tests), and each statement's rows read back out from the
//!    rows kept of its neighbour toward the root; every statement's rows
//!    come back tagged by the statement.  A statement the plan reads by
//!    itself (`Placement::Read`: its wave-0 probe resolved it, whole) is not
//!    walked to: its ids are bound and its line is a test, both ways.
//! 3. Each statement's kept rows are read back by id with their families
//!    ([`crate::verb::find_symbol_by_instance_id`], the read the worklist
//!    derives with), concurrently, each scope binding a compiled neighbour
//!    by what the read kept of it ([`CompiledFacts::kept_of`]), and
//!    installed as its selection: the form the rest of the engine consumes
//!    (the families draw the answer's edges beyond the edge cap, and feed
//!    the listings).  The statement is FINAL: the worklist sends it no
//!    notification.
//! 4. The worklist then runs as it does without the switch, and derives the
//!    listings, outward, from what the compiled core kept.  Drawn statements,
//!    edges, notices and the response are produced by the code that exists.
//!
//! A `some` LEAF IS TESTED, NOT WALKED (unit A4f; [`Nodes::tested`]).  A
//! statement of a compiled core that starts by `some`, has nothing beyond
//! it in the core, is no label's definition and is read by no later
//! statement, is not under `no`, and whose neighbour toward the root (its
//! parent) was read whole with its ids bound, is tested per row of that
//! neighbour instead of walked to: the neighbour's rows are kept by a
//! bounded per-row test (`Budgets::per_row_prefix` rows per row and arm,
//! then, for the rows left undecided, what the decided rows did not read
//! of the extent budget, counted before it is walked; a
//! row still undecided is dropped and the core is cut, "at least N"), and
//! the leaf's rows are streamed from the rows kept to the read cap.  Named
//! leaves keep the walk (the user's choice, 2026-12-03).  The choice is a
//! hand-built variant of the line's read, not a placement: `place_reads`
//! fuses the leaf into its parent's line as before, and the read spells
//! that line differently (`index::db_diesel::read::compiled`, "a leaf
//! tested per row", which says why and what it measured).  The engine
//! makes the choice because it reads what the plan does not see (`some`,
//! labels, later readers), and hands it to the read on the line.
//!
//! WHERE A STATEMENT FUSED AS A TEST GETS ITS ROWS (it is still drawn):
//! from the pass back out of the core's read, from the rows its neighbour
//! toward the root kept.  `2-algebra.md` §5 says it ("then the rest is read
//! top-down from the survivors"); `7-ir.md` does not say more.
//!
//! # A cut walk keeps its survivors (decisions 11, 12)
//!
//! A walk that ran past its budget, a root whose own rows ran past theirs:
//! every statement of the core is CUT, and what the read kept is returned
//! all the same.  A statement whose rows ran past the read cap is cut, and
//! so is every statement read back out from it.  Each kept row is a true row
//! of the full reduction (rule (c) of A5; the argument, with the pairs, is
//! in `index::db_diesel::read::compiled`).  The answer carries the "at least
//! N" notice on each cut statement ([`at_least`]).
//!
//! The root does not enter that argument: it holds for whichever statement
//! the read starts from, and every walk of the read, from any root, is cut
//! only by dropping pairs.  What a different root changes is WHICH walks
//! there are, so which can be cut: read from `"kfree"`, `dir("/linux/mm") {
//! some func { "kfree" } }` walks the references to `kfree` and is cut at
//! 30,000 of them; read from the directory (unit A4d) it walks the
//! directory's extents, within their budget, and is whole.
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
//! - A4's reading "phase R still runs" is replaced (unit A4c, above).  A
//!   "too many results" (`Truncation`) warning of a compiled statement that
//!   kept its own read is still dropped: the compiled read says its own
//!   (the "at least N" notice).
//! - The notes the worklist's notifications say when a neighbour empties a
//!   statement ("matched symbols, but none of them relate to …", "`some …`
//!   found nothing that relates to …") are said for a compiled core of two
//!   statements from wave 0 and the read's empty, uncut rows, on the
//!   statement read from the root (unit A5b, [`emptiness_note`]).  OPEN
//!   (A5b): a core of three or more statements says neither; which line
//!   emptied it is not in what the read returns.
//! - OPEN (A4): every statement's rows are read to the request's read cap
//!   (the safety cap every discovery read has, `LIMIT cap+1`), its walks to
//!   the plan's budgets.  Alternative: the budgets alone, which would let
//!   one statement draw up to 30,000 rows.
//! - OPEN (A4b): one walk serves the pass back out.  A4 walked a statement
//!   again from the rows kept of its neighbour (at most the read cap), with
//!   a fresh budget; the core's one read reads it back out from the pairs of
//!   the walk made from all the neighbour's candidates.  Whole answers are
//!   the same; where that walk was cut, the lower bound may be a different
//!   one (smaller where A4's second walk would have stayed within its
//!   budget).  Alternative: a second read per statement whose walk was cut,
//!   walking again from the kept rows; not done, since a cut walk already
//!   marks the whole core cut.
//! - OPEN (A4): a statement placed `Read` (whole by itself) is bound by the
//!   ids its probe resolved: wave 0's, its own words (unit A4c: it is no
//!   longer refined, unless its core keeps the refinement rounds for the
//!   role notice; then a later round's, narrowed by resolved neighbours, a
//!   superset of its reduced rows).
//! - OPEN (A4): the text of the "at least N" notice ([`at_least`]); the
//!   design gives "at least N" and nothing more.
//! - OPEN (A4): reads under the combined visibility, as the probes are;
//!   whether the persistent half of a compiled read can be shared across
//!   ephemeral chains is A5's measurement.

use super::*;
use crate::plan::place::{bound_to_beat, largest_walk, root_of_counted, CoreWalk, Placement, Stop};
use crate::plan::{Arm, ConditionOp, Count, Counts, End, Ir, Placed, Value, Walk};
use index::db_diesel::{
    BoundedCount, CoreLine, CoreNode, CoreRead, CountedWalk, LeafTest, SideCount, WalkBudgets,
};
use std::collections::BTreeMap;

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
    /// What each compiled core's read kept of each of its statements, by
    /// identity, from the moment the read returns: the scope builders bind
    /// a compiled neighbour by these rows ([`Self::kept_of`]), so the rows'
    /// read-back does not wait on, nor depend on, the order the
    /// statements are installed in.
    kept: HashMap<usize, Kept>,
    /// The walks counted to choose a compiled core's root (unit A4d,
    /// [`count_walks`]), by the identity of the child statement of the line
    /// walked and the walk: what `plan::build::counts_of` gives the plan as
    /// `Counts::walks`.
    pub(crate) walk_counts: BTreeMap<(usize, Walk), Count>,
    /// How many count reads the request issued (`Step::Count`).
    counts_made: usize,
}

/// What a compiled core's read kept of one statement.
#[derive(Debug, Clone)]
pub struct Kept {
    pub ids: Vec<SymbolInstanceId>,
    /// A lower bound: the statement is cut ([`CompiledStatement::lower_bound`]).
    pub lower_bound: bool,
}

impl CompiledFacts {
    /// Whether `statement` (by identity) was answered by a compiled core.
    pub fn is_final(&self, statement: usize) -> bool {
        self.finals.contains(&statement)
    }

    /// What a compiled core kept of `statement` (by identity), once its read
    /// has returned; `None` for every other statement, and always with the
    /// switch off.
    pub fn kept_of(&self, statement: usize) -> Option<&Kept> {
        self.kept.get(&statement)
    }
}

/// One compiled core: its statements (plan values), its root, its read, and
/// what the read kept of each statement, the root first, then outward.
#[derive(Debug, Clone)]
pub struct CompiledCore {
    pub tree: usize,
    pub statements: Vec<Value>,
    pub conditions: Vec<Value>,
    pub root: Value,
    /// The read's position among the request's compiled reads
    /// (`Step::Compiled`).
    pub read: usize,
    pub kept: Vec<CompiledStatement>,
}

/// What the core's read kept of one statement, and how it reached it.
#[derive(Debug, Clone)]
pub struct CompiledStatement {
    pub statement: Value,
    /// The neighbour toward the root it was read back out from; `None` for
    /// the root.
    pub from: Option<Value>,
    /// The line between them.
    pub along: Option<Value>,
    /// The statement's own rows were given (whole, by id), not walked to.
    pub given: bool,
    /// The line from `from` was tested per row of `from` under these
    /// bounds, and the statement's rows streamed from what was kept of
    /// `from` to the read cap (unit A4f); `None`: walked, or a test both
    /// ways (`given`).
    pub tested: Option<LeafTest>,
    /// The rows it kept.
    pub rows: usize,
    /// What it kept is a lower bound: a walk of the core was cut, or its
    /// rows ran past the read cap, or those of a neighbour toward the root
    /// did.
    pub lower_bound: bool,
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
    counts: Counts,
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
        Plan { ir, placed, counts }
    }
}

/// What the compiler does with the cores of one top-level statement: the
/// cores it takes, and those it leaves to the worklist with why.  Decided
/// once per tree, right after wave 0 of the tree's probes (unit A4c): the
/// plan reads wave 0 alone ([`crate::plan::build::counts_of`]), so the
/// decision is the same one later, and what the compiled read replaces
/// (the refinement rounds, phase R) is not paid for these statements.
pub(super) struct TreePlan {
    pub(super) plan: Plan,
    tree: usize,
    cores: Vec<crate::plan::place::CorePlan>,
    fallbacks: Vec<Fallback>,
}

impl TreePlan {
    /// Decide for top-level statement `tree` (by position).
    pub(super) fn decide(plan: Plan, statements: &[Rc<Statement>], tree: usize) -> Self {
        let mut cores = Vec::new();
        let mut fallbacks = Vec::new();
        for core in plan
            .placed
            .cores
            .iter()
            .filter(|c| c.tree == tree && c.statements.len() > 1)
        {
            let why = match core.root {
                None => Some("nothing in the core names where to start".to_string()),
                Some(_) => unsupported(&plan, &core.statements, statements),
            };
            match why {
                Some(why) => fallbacks.push(Fallback {
                    tree,
                    statements: core.statements.clone(),
                    why,
                }),
                None => cores.push(core.clone()),
            }
        }
        TreePlan {
            plan,
            tree,
            cores,
            fallbacks,
        }
    }

    /// The statements (by identity) of the cores the compiler takes.
    pub(super) fn compiled(&self, statements: &[Rc<Statement>]) -> HashSet<usize> {
        self.cores
            .iter()
            .flat_map(|c| c.statements.iter())
            .map(|&v| statement_key(&statements[v - 1]))
            .collect()
    }

    /// The statements (by identity) of the compiled cores whose refinement
    /// probes nothing needs: every compiled core but one with an edge
    /// narrowed to a role word at one of its statements
    /// ([`super::notices::edge_is_narrowed_to_roles`]).  Notice 3 (what a
    /// role word passed over) is worked out at such an edge whether or not
    /// the answer is empty, from what a probe resolved its ends to without
    /// being bound by the edge (`ProbeFacts::through`), and of the rows of
    /// the other statements around it; the compiled read keeps only rows
    /// chosen through every edge, so for such a core the refinement rounds
    /// are kept, as without unit A4c.  OPEN (A4c): the alternative is that
    /// the compiled read returns, per statement, the rows its walk reached
    /// before the reduction (its candidates), which the notice could read
    /// from instead.
    pub(super) fn not_refined(&self, statements: &[Rc<Statement>]) -> HashSet<usize> {
        self.cores
            .iter()
            .filter(|c| {
                !c.statements.iter().any(|&v| {
                    let s = &statements[v - 1];
                    super::notices::edge_is_narrowed_to_roles(s)
                        || s.children()
                            .any(|child| super::notices::edge_is_narrowed_to_roles(&child))
                })
            })
            .flat_map(|c| c.statements.iter())
            .map(|&v| statement_key(&statements[v - 1]))
            .collect()
    }
}

/// THE COUNT READS THAT CHOOSE A COMPILED CORE'S ROOT (units A4d and A4e),
/// made for top-level statement `tree` after its wave 0, before its plan is
/// placed, only with the switch on.  For each core the compiler takes whose
/// direction is in doubt ([`crate::plan::place::doubts`]: two or more of its
/// statements read whole, and the read would walk differently from each),
/// the walks each candidate root would make from rows in hand are counted
/// ([`SideCount::of_ids`], seeded by the ids the statement was read whole
/// to), candidate by candidate in the order the root is chosen without
/// counts.  UNTIL A CANDIDATE'S WALKS ALL FIT, each walk is counted to its
/// budget (A4d: the first that fits is the root unless a later one beats
/// it).  AFTER IT, EACH WALK OF A LATER CANDIDATE IS COUNTED ONLY TO THE
/// LARGEST COUNT WITH WHICH IT COULD STILL TAKE THE ROOT FROM THE ROOT SO
/// FAR ([`bound_to_beat`]: less than a quarter of the root so far's largest
/// share of its budget, so at most a quarter of the walk's own budget): a
/// count past that bound says "more than" and its candidate cannot be the
/// root; one within it is exact, and the placement compares it
/// ([`root_of_counted`], the same function).  The bounds only shrink as the
/// root so far gets smaller, so a walk counted for an earlier candidate is
/// never needed further.  Where the root so far walks nothing, no later
/// candidate is counted.  The walks of a candidate counted to their budgets
/// are counted concurrently; those of a later candidate one at a time, in
/// the order of [`crate::plan::place::Placer::walks_from`], stopping at the
/// first that comes back past its bound.
///
/// Measured on the kernel (A4d, warm, third run, as the engine waited):
/// `mod("amdgpu") { { "spinlock_t" } }`, the references to `spinlock_t`
/// (5,001) and what holds it: 2.5 and 1.7 ms;
/// `dir("/linux/mm") { some func { "kfree" } }`, the references to `kfree`
/// past 30,000 (6 ms), then the directory's two walks (21 and 29 ms):
/// read from the directory.  What the bound saves (A4e, the module's walks
/// counted to their whole budgets as a later candidate: about 94 and 69 ms
/// on `mod("amdgpu") { func { "drm_dev_enter" } }`): those walks are counted
/// to 874 rows behind 210 of 30,000 references.
/// OPEN (A4d): where the first candidate's walk is past its budget and the
/// next one's is too (`mod("amdgpu") { unnest func { "kfree" } }`: the
/// module's references past 500,000), that count reads its whole budget
/// (100 ms, beside 67 ms for what the module holds) to learn that the root
/// stays.  No fact in hand before it says so (the module's own count, 931
/// instances, does not), and A4e's bound does not apply: no candidate
/// before it fits.  Alternatives: no count of a later candidate (the
/// directory query above would stay cut); a count bounded below the budget
/// (it could not say "fits").
pub(super) async fn count_walks(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statements: &[Rc<Statement>],
    root: &Statement,
    tree: usize,
) -> Result<(), pest::error::Error<Rule>> {
    let plan = Plan::of(statements, root, ctx);
    let taken: Vec<Vec<Value>> =
        TreePlan::decide(Plan::of(statements, root, ctx), statements, tree)
            .cores
            .iter()
            .map(|c| c.statements.clone())
            .collect();
    let doubts: Vec<_> = crate::plan::place::doubts(&plan.ir, &plan.counts, &ctx.budgets)
        .into_iter()
        .filter(|d| d.tree == tree && taken.contains(&d.statements))
        .collect();
    let condition = |line: Value| match plan.ir.get(line) {
        Some(crate::plan::Op::Condition(c)) => *c,
        _ => unreachable!("a walk is along a line"),
    };
    // A count is kept by the identity of the child statement of its line.
    let key = |w: &CoreWalk| {
        (
            statement_key(&statements[condition(w.line).child - 1]),
            w.walk,
        )
    };
    for doubt in doubts {
        for (at, (_, walks)) in doubt.candidates.iter().enumerate() {
            let counted = |w: &CoreWalk| ctx.compiled.walk_counts.get(&key(w)).copied();
            // The root so far: past it, a candidate is counted only as far
            // as it must be to take the root (unit A4e).
            let over = root_of_counted(&doubt.candidates[..at], counted).map(|(first, moved)| {
                largest_walk(&doubt.candidates[moved.unwrap_or(first)].1, counted)
            });
            let mut budgets = Vec::with_capacity(walks.len());
            for w in walks {
                budgets.push(match over {
                    None => Some(w.budget),
                    // It walks nothing: nothing takes the root from it.
                    Some(None) => None,
                    Some(Some(over)) => bound_to_beat(over, w.budget),
                });
            }
            if budgets.iter().any(Option::is_none) {
                break;
            }
            let eph = ctx.eph.clone();
            let mut asked: Vec<(CoreWalk, SideCount, usize)> = Vec::new();
            for (w, budget) in walks.iter().zip(budgets) {
                if ctx.compiled.walk_counts.contains_key(&key(w)) {
                    continue;
                }
                let seed = statement_key(&statements[w.from - 1]);
                let Some(ids) = ctx.probes.resolved(seed) else {
                    continue;
                };
                let refs = || condition(w.line).edge.refs().expect("a reference walk");
                let walk = match (w.walk.from, w.walk.arm) {
                    (End::Child, Arm::References) => CountedWalk::ReferencesTo(refs()),
                    (End::Parent, Arm::References) => CountedWalk::ReferencesIn(refs()),
                    (End::Parent, Arm::Containment) => CountedWalk::HeldBy,
                    (End::Child, Arm::Containment) => CountedWalk::Holding,
                };
                asked.push((
                    *w,
                    SideCount::of_ids(
                        ids.ids().to_vec(),
                        walk,
                        budget.expect("every walk has a bound"),
                    ),
                    seed,
                ));
            }
            let mut issue = |seed: usize| {
                let issuer = Issuer {
                    statement: Some(seed),
                    step: Step::Count(ctx.compiled.counts_made),
                };
                ctx.compiled.counts_made += 1;
                issuer
            };
            let answers = if over.is_none() {
                let issuers: Vec<Issuer> = asked.iter().map(|(_, _, seed)| issue(*seed)).collect();
                let futs = asked.iter().zip(&issuers).map(|((_, side, _), issuer)| {
                    issued_for(*issuer, cfg.index.count_side(side, &eph))
                });
                futures::future::join_all(futs).await
            } else {
                // A later candidate: one walk at a time, stopping at the
                // first past its bound (it cannot take the root then).
                let mut answers = Vec::with_capacity(asked.len());
                for (_, side, seed) in &asked {
                    let answer = issued_for(issue(*seed), cfg.index.count_side(side, &eph)).await;
                    let past = matches!(answer, Ok(BoundedCount::MoreThan(_)));
                    answers.push(answer);
                    if past {
                        break;
                    }
                }
                answers
            };
            for ((w, _, _), answer) in asked.iter().zip(answers) {
                let count =
                    answer.map_err(|e| failed(&statements[w.from - 1], "count a walk", e))?;
                ctx.compiled.walk_counts.insert(key(w), Count::from(count));
            }
        }
    }
    Ok(())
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

/// The statements of a core as nodes of its compiled read, from the root.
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

    /// THE RULE OF UNIT A4f: the line from `near` to `y` is tested per row
    /// of `near`, not walked, when `y` starts by `some`, has nothing beyond
    /// it in the core, is no label's definition and is read by no later
    /// statement, is not under `no`, and its neighbour toward the root,
    /// `near`, is its parent and was read whole with its ids bound.  The
    /// bounds: `Budgets::per_row_prefix` of `near`'s rows, and the extent
    /// budget for the whole test.  (The language has no `no` yet: the
    /// parser refuses it, so that condition holds of every statement here;
    /// when `no` comes, a statement under it must not take this path until
    /// its notice for an undecided row is written.)
    fn tested(&self, near: Value, y: Value, line: &ConditionOp) -> Option<LeafTest> {
        let statement = &self.statements[y - 1];
        let leaf = self
            .lines
            .iter()
            .filter(|(_, l)| l.parent == y || l.child == y)
            .count()
            == 1;
        let fires = line.parent == near
            && matches!(statement.kind(), ChildKind::Some)
            && leaf
            && statement.command().get_labels().is_empty()
            && !feeds_a_later_tree(statement);
        if !fires {
            return None;
        }
        let ids = self.given(near)?;
        Some(LeafTest {
            per_row: self.ctx.budgets.per_row_prefix(ids.len()),
            total: self.ctx.budgets.extent_walk,
        })
    }

    fn node(&self, v: Value, from: Option<Value>) -> CoreNode {
        let statement = &self.statements[v - 1];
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
                node: self.node(y, Some(v)),
                tested: self.tested(v, y, line),
            });
        }
        CoreNode {
            tag: v,
            predicate: statement
                .predicate()
                .refinement()
                .expect("checked by `unsupported`")
                .clone(),
            unfolded_only: !statement.names_a_start()
                && statement.listing_mode() != TraversalMode::Unnest,
            given: self.given(v),
            beyond,
        }
    }
}

/// Whether a later top-level statement reads `statement`'s rows before the
/// compiled read runs: a label it defines is used later (its rows seed a
/// layer in phase M of that tree, or are the use's rows).  Such a statement
/// keeps its own read (phase R), as without unit A4c, so what the later tree
/// reads is unchanged.  OPEN (A4c): the alternative is to run the compiled
/// read of a tree before the next tree starts, so the label is given the
/// compiled rows; that changes what a label holds with the switch on, which
/// is A5's to compare.
pub(super) fn feeds_a_later_tree(statement: &Statement) -> bool {
    statement.get_state().dependents.iter().any(|d| {
        matches!(
            d.dependency_role,
            DependencyRole::PreSeedLabel(_) | DependencyRole::User
        )
    })
}

/// What the statement's own read (phase R) would have found of its own
/// words, as far as its no-match notices need it: whether they match
/// anything, from its wave-0 probe.  That probe reads the predicate the own
/// read reads (`StatementPredicate::probe` is `fused` when it exists: every
/// selector fusable, the statement anchored), so the probe resolving to no
/// row is the own read finding none, and a probe resolved to rows or capped
/// is the own read finding some.  `None` when the statement had no wave-0
/// probe: its own read is then made.
pub(super) fn own_words_matched(ctx: &ExecutionContext, statement: &Rc<Statement>) -> Option<bool> {
    let key = statement_key(statement);
    ctx.probes
        .activations()
        .iter()
        .find(|a| {
            a.statement == key && a.round == 0 && a.asked == crate::execution_context::Asked::Alone
        })
        .map(|a| a.resolved != Some(0))
}

/// What is known of a statement's own words without its own read, for the
/// note of an empty core ([`emptiness_note`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnWords {
    /// Its words match symbols: its wave-0 probe resolved to rows or was
    /// capped, or (no probe) its own read found rows.
    Matched,
    /// Its words match nothing: "matched no symbols" is said of it.
    Nothing,
    /// No probe, and its own read gave it no rows of its own: its rows are
    /// derived from a neighbour's (`some func`).
    Derived,
}

/// [`OwnWords`] of `statement`, from wave 0 ([`own_words_matched`]), or,
/// without a wave-0 probe, from what its own read (made in that case, phase
/// R) installed; read before the compiled rows take its place.
fn own_words(ctx: &ExecutionContext, statement: &Rc<Statement>) -> OwnWords {
    match own_words_matched(ctx, statement) {
        Some(true) => OwnWords::Matched,
        Some(false) => OwnWords::Nothing,
        None => match statement.get_selection(ctx) {
            None => OwnWords::Derived,
            Some(selection) if selection.nodes.is_empty() => OwnWords::Nothing,
            Some(_) => OwnWords::Matched,
        },
    }
}

/// THE NOTE OF AN EMPTY CORE (unit A5b): what the worklist says when a
/// neighbour empties a statement, said for a compiled core of TWO
/// statements, which the worklist does not notify.  The receiver and the
/// notes said on it.
///
/// What is known, with no read: wave 0 (or the own read of a statement
/// without a probe) says what each statement's words match ([`own_words`]),
/// and the compiled read kept no row of either and was not cut.  A core of
/// two statements has one line, so the rows of one statement relate to no
/// row of the other's, and the note is true as written:
///
/// - both statements matched symbols: "`B` matched symbols, but none of
///   them [also] relate to `A`", on the statement read back out from the
///   root (`B`, from the root `A`), with "also" when the root is its child
///   (the worklist's words for a child narrowing its parent).  The worklist
///   says it on whichever of the two its notification reached second; the
///   compiled core's rule is the read's: the root is the statement the
///   other is read from.
/// - a `some` condition with no rows of its own whose parent matched
///   symbols: "`some …` found nothing that relates to `P`, so `P` is left
///   out", on the condition.
/// - otherwise nothing: a statement that matched nothing has its "matched
///   no symbols", which explains the emptiness (the worklist says nothing
///   more either); a derived statement that is not a `some` condition is
///   derived empty, which the worklist does not say.
///
/// A cut read says "at least N" of every statement and no note: what it did
/// not read may relate.  OPEN (A5b): a core of three or more statements
/// says no note.  Every statement kept none, and which line emptied it (the
/// one statement the worklist names) is not in what the read returns: in
/// `X { Y { Z } }` the empty line may be either, and the note on the other
/// would be false.  Alternative: the read returns, per statement, whether
/// its candidates and survivors were empty (no further read; it changes the
/// compiled read's SQL).
fn emptiness_note(
    ctx: &ExecutionContext,
    statements: &[Rc<Statement>],
    lines: &[(Value, ConditionOp)],
    kept: &[CompiledStatement],
) -> Option<(Value, Vec<Diagnostic>)> {
    let [root, other] = kept else {
        return None;
    };
    if kept.iter().any(|k| k.rows > 0 || k.lower_bound) {
        return None;
    }
    let line = lines.iter().find(|(c, _)| Some(*c) == other.along)?.1;
    let (a, b) = (root.statement, other.statement);
    let statement = |v: Value| &statements[v - 1];
    match (own_words(ctx, statement(a)), own_words(ctx, statement(b))) {
        (OwnWords::Matched, OwnWords::Matched) => {
            let receiver = statement(b);
            let command = receiver.command();
            let own = command.query_statement_span();
            let neighbour = statement(a).command().query_statement_span();
            let conjoined = line.child == a;
            let notes = command
                .selectors()
                .map(|selector| {
                    crate::verb::none_of_them_relate(
                        crate::span::Span::from_pest(selector.span(), command.span().input()),
                        own,
                        neighbour,
                        conjoined,
                    )
                })
                .collect();
            Some((b, notes))
        }
        (OwnWords::Matched, OwnWords::Derived) | (OwnWords::Derived, OwnWords::Matched) => {
            let (condition, parent) = (line.child, line.parent);
            let derived = if own_words(ctx, statement(a)) == OwnWords::Derived {
                a
            } else {
                b
            };
            if derived != condition || !matches!(statement(condition).kind(), ChildKind::Some) {
                return None;
            }
            let note = crate::verb::a_failed_some(
                statement(condition).command().query_statement_span(),
                statement(parent).command().query_statement_span(),
            );
            Some((condition, vec![note]))
        }
        _ => None,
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

/// Compile the cores of one top-level statement that the compiler takes
/// ([`TreePlan`]): read each, install its rows as the statements'
/// selections, and mark the statements final.  The cores it does not take
/// are recorded as fallbacks.
pub(super) async fn compile_tree(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statements: &[Rc<Statement>],
    tree_plan: &TreePlan,
) -> Result<(), pest::error::Error<Rule>> {
    let plan = &tree_plan.plan;
    let tree = tree_plan.tree;
    ctx.compiled
        .fallbacks
        .extend(tree_plan.fallbacks.iter().cloned());
    for core in &tree_plan.cores {
        let root = core.root.expect("a core without a root falls back");
        let lines = lines_of(plan, &core.conditions);
        let budgets = WalkBudgets {
            target_walk: ctx.budgets.target_walk,
            extent_walk: ctx.budgets.extent_walk,
        };

        // The core's read, from its root.
        let nodes = Nodes {
            plan,
            statements,
            lines: &lines,
            ctx,
        };
        let read = CoreRead {
            root: nodes.node(root, None),
            budgets,
        };
        let mut tested: HashMap<Value, LeafTest> = HashMap::new();
        fn tested_of(node: &CoreNode, out: &mut HashMap<Value, LeafTest>) {
            for line in &node.beyond {
                if let Some(bounds) = line.tested {
                    out.insert(line.node.tag, bounds);
                }
                tested_of(&line.node, out);
            }
        }
        tested_of(&read.root, &mut tested);
        let given: HashSet<Value> = core
            .statements
            .iter()
            .copied()
            .filter(|&v| nodes.given(v).is_some())
            .collect();
        let number = ctx.compiled.reads;
        ctx.compiled.reads += 1;
        let root_statement = &statements[root - 1];
        let issuer = Issuer {
            statement: Some(statement_key(root_statement)),
            step: Step::Compiled(number),
        };
        let rows = issued_for(issuer, cfg.index.read_core(&read, &ctx.eph))
            .await
            .map_err(|e| failed(root_statement, "read a compiled core", e))?;
        let mut by_tag: HashMap<Value, index::db_diesel::CoreKept> =
            rows.kept.into_iter().map(|k| (k.tag, k)).collect();
        let mut kept: Vec<CompiledStatement> = Vec::new();
        for (v, near) in outward(root, &lines) {
            let k = by_tag
                .remove(&v)
                .expect("the read keeps every statement of the core");
            kept.push(CompiledStatement {
                statement: v,
                from: near.map(|(n, _, _)| n),
                along: near.map(|(_, c, _)| c),
                given: given.contains(&v),
                tested: tested.get(&v).copied(),
                rows: k.ids.ids().len(),
                lower_bound: k.cut,
            });
            ctx.compiled.kept.insert(
                statement_key(&statements[v - 1]),
                Kept {
                    ids: k.ids.into_ids(),
                    lower_bound: k.cut,
                },
            );
        }

        // The note of an empty core, decided before the compiled rows take
        // the place of what the statements' own reads found.
        let note = emptiness_note(ctx, statements, &lines, &kept);

        // Each statement's rows, read back by id with their families, are
        // its selection.  The scopes bind each compiled neighbour by what the
        // read kept of it (`CompiledFacts::kept_of`), so the read-backs of a
        // core depend on nothing but the read and run concurrently.
        let staged: Vec<_> = kept
            .iter()
            .map(|one| {
                let statement = statements[one.statement - 1].clone();
                let kept = ctx.compiled.kept[&statement_key(&statement)].clone();
                let (eph, parent_scope, children_scope, demands, bound) =
                    stage_read(ctx, &statement);
                (
                    statement,
                    kept,
                    eph,
                    parent_scope,
                    children_scope,
                    demands,
                    bound,
                )
            })
            .collect();
        let futs = staged.iter().map(
            |(statement, kept, eph, parent_scope, children_scope, demands, bound)| {
                let issuer = Issuer {
                    statement: Some(statement_key(statement)),
                    step: Step::CompiledRows(number),
                };
                issued_for(
                    issuer,
                    crate::verb::find_symbol_by_instance_id(
                        &cfg.index,
                        statement.predicate(),
                        &kept.ids,
                        parent_scope.clone(),
                        children_scope.clone(),
                        *demands,
                        *bound,
                        eph,
                    ),
                )
            },
        );
        let selections = futures::future::join_all(futs).await;
        let mut read_back = Vec::with_capacity(staged.len());
        for ((statement, kept, ..), selection) in staged.iter().zip(selections) {
            let selection =
                selection.map_err(|e| failed(statement, "read a compiled core's rows", e))?;
            read_back.push((statement.clone(), kept.lower_bound, selection));
        }
        for (statement, lower_bound, mut selection) in read_back {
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
        if let Some((receiver, notes)) = note {
            statements[receiver - 1]
                .get_state_mut()
                .warnings
                .extend(notes);
        }
        ctx.compiled.cores.push(CompiledCore {
            tree,
            statements: core.statements.clone(),
            conditions: core.conditions.clone(),
            root,
            read: number,
            kept,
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
