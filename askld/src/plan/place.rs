//! `place_reads`: WHERE SQL ENDS (`7-ir.md` §4 and §10; decisions 10 to 12).
//!
//! A pure function of the IR, the bounded counts and the budgets: no
//! database, no clock, no cache state, no global.  The IR is built unfused
//! (each instruction a read of its own); this decides, instruction by
//! instruction, whether it stays a read of its own -- its result whole,
//! combined in the engine (bound as ids, or an operand of a set step) -- or
//! whether it would generate too much and is FUSED INTO ITS CONSUMER AS A
//! TEST in the consumer's SQL (the user, 2026-11-30: "we can fuse if
//! individual instructions generate too much results").
//!
//! How one core is placed (`2-algebra.md` §5: "root the core at its
//! smallest whole statement and plan outward"):
//!
//! - THE ROOT: OF ALTERNATIVE DRIVERS, THE CHEAPEST DRIVES (unit E4,
//!   `17-estimator.md` §2; the owner, `DECISIONS.md` §4e: "we pick the
//!   cheapest set first").  Every statement the core can be read from (its
//!   rows bound by ids: whole, or handed on by a stage; or its words or
//!   sources naming a start) is an alternative, and each is the list of the
//!   asks of the read rooted there ([`Placer::root_asks`]: its own rows and
//!   every walk from a statement bound by ids to one that is not).  The
//!   estimator's [`Estimator::cheapest`] chooses by work (rows over the
//!   budget they are read under, summed): a range certainly below another
//!   wins, else points (measured, else the clamped guess, else unknown, the
//!   largest), A TIE TO THE LOWER NUMBER.  The same function chooses the
//!   neighbour a stage is walked from ([`Placer::stage_read`]) and the
//!   centre of a ring ([`Placer::ring`]).  An estimate only orders: every
//!   read still reports whole or cut by its own limit and fences.  WHICH
//!   COUNTS ARE MADE before choosing is the estimator's too
//!   ([`Estimator::to_measure`], asked by the engine's count reads over
//!   [`root_choices`]): where the alternatives differ in walks not measured,
//!   so that the choice may decide whether the read is whole (A4d: the
//!   kernel's `dir("/linux/mm") { some func { "kfree" } }`, whose guesses
//!   pick `"kfree"`, 4 of 30,000, where its references run past their
//!   budget; counted, the directory's 102,833 and 13,931 of 500,000 win,
//!   whole, 185 ms against 429 ms cut).  With nothing that names a start,
//!   the root is a budgeted driver ([`RootWhy::Budgeted`], unit C4, below).
//! - FROM THE ROOT OUTWARD, line by line (lines in number order): a line
//!   from a statement read whole is a read of its own, walking from that
//!   statement's ids; the statement at the other end is read by itself when
//!   it is whole (its ids bound into the line's read as a test) and fused
//!   into the line's read as a test when it is not.  A line from a fused
//!   statement, or from a root that was not read whole, is fused into the
//!   same read one level deeper, and so is the statement beyond it unless
//!   it is whole.
//! - OPTIONAL STATEMENTS are read after their core, outward, each from the
//!   final rows of the next statement toward its core ([`toward_cores`],
//!   unit O1a): its parent below the core, its child on the path to the
//!   core above it (`2-algebra.md` §5: "an optional statement is an outer
//!   step run after the core, and may be cut"; the input of an optional
//!   statement may be cut, modes table of §2).  An optional statement is
//!   never fused and never narrows.
//! - OPERANDS: a label whose value was whole and a materialised source are
//!   read by themselves, before the statement that combines them; a label
//!   that was cut (or whose value is not known) and `all` are fused into
//!   the statement's read (`7-ir.md` §10.4).  A materialised source is made
//!   into its layer before anything is read; where its statement is fused
//!   it is a test of that read, "in one of its layers", never ids (unit C3).
//!
//! THE RULES, each held by a test of `super::tests`:
//!
//! 1. Never split across a cut value: a value that is not whole is never a
//!    read whose rows another read is driven by or binds; it is fused
//!    (`never_split_across_a_cut_value`).
//! 2. A read before every set operand: a whole operand is read by itself
//!    before the statement that combines it; a cut one is fused into that
//!    statement's read (`a_read_before_every_set_operand`).
//! 3. The budget is the driver's extent: a walk from a target reads at most
//!    [`Budgets::target_walk`] references, an extent walk (and a root's own
//!    rows) at most [`Budgets::extent_walk`] rows of the type it visits; a
//!    read counted past its budget is [`ReadMode::Cut`], a lower bound
//!    (decision 12), one counted within it [`ReadMode::Whole`], one not
//!    counted to its budget [`ReadMode::AtRunTime`]; at most
//!    [`Budgets::tests`] tests and [`Budgets::depth`] levels in one read,
//!    else a stop (`a_walk_is_whole_to_its_budget_and_cut_past_it`,
//!    `one_read_holds_at_most_k_tests`, `one_read_nests_at_most_d_deep`).
//! 4. Staging only from a whole stage: ids are bound into a later read only
//!    from a read that is whole; a root that is not read whole has its
//!    lines fused into its own read (`staging_only_from_a_whole_stage`).
//! 5. A fence on every walk from a target and on every bound id array that
//!    is not the read's sole anchor (`a_fence_on_every_walk_from_a_target`,
//!    `a_fence_on_every_bound_id_array_that_is_not_the_sole_anchor`).  A
//!    fused line is a test of each row of its read (a lookup, `LIMIT 1`),
//!    not a walk, and has no fence.
//!
//! (`7-ir.md` §4 rule 6, `where` in the reads of the sources of its
//! statement, is the engine's already: a source reads its statement's
//! filter.  Its last sentence, a label never fused, is replaced by §10.4.)
//!
//! And the sentence that stops the list from growing (`7-ir.md` §4, kept by
//! §10.5): A RULE OF `place_reads` EXISTS ONLY TO KEEP A READ EXACT OR
//! WITHIN ITS BUDGET; A RULE THAT ONLY MAKES A CORRECT PLAN FASTER BELONGS
//! IN THAT RELATION'S SQL VARIANT, PROVED BY `EXPLAIN ANALYZE`.
//!
//! OPEN (A3), each the conservative reading:
//! - K counts every instruction fused into a read and every id array bound
//!   into it that does not drive it (a fused line and the statement beyond
//!   it are two tests); `7-ir.md` says only "K = 16 tests" (K is 48 since
//!   unit C4, [`super::budgets::TESTS`]).
//! - D is the depth of the deepest fused instruction (a test of the read's
//!   own rows is depth 1); its default is in [`super::budgets::DEPTH`].
//! - A walk from a child along containment (what holds the child) is
//!   counted as an extent walk, unfenced: rule 5 names walks from a target,
//!   and a target is what references name.
//! - A `some` statement and one between two that start have no read of
//!   their own words (they name nothing), so they are never whole by
//!   themselves and never a root: they are fused.
//! - `all` IS A SOURCE LIKE ANY OTHER (unit E2, which deleted unit C2's
//!   "walked to, never read"): a statement that reads `all` is whole when
//!   its own read (its wave-0 probe) came back whole within the budget, and
//!   is then handed on as ids and may be the root; when that read was cut
//!   it is known over and fused, its filter conjunction the test of the
//!   walk that reaches it, as any cut statement.
//! - A CORE NOTHING STARTS IS READ WITHIN ITS BUDGET (unit C4;
//!   `DECISIONS.md` §4d, "a core with no start is run within its budget,
//!   not refused"; the owner: "500000 is far too much I think even 5000 or
//!   10000 is enough"): when no statement of a core names a start, its
//!   driver ([`RootWhy::Budgeted`]) is the statement the estimator finds
//!   smallest ([`Estimator::smallest`], unit E3): by what is known of the
//!   sizes, then by law 2 (a statement with a test of its own is no larger
//!   than the same words without it, so `some func` drives `all { some
//!   func }`), then the first written (`all { some }` reads `all`).  The
//!   driver's own rows, and every walk from them,
//!   are read to [`Budgets::all_rows`] in place of the extent and target
//!   budgets: such a core is bound to be cut on a large index and needs only
//!   the read cap of each statement.  The driver is never staged: the rest
//!   of the core is fused into its read as tests.  Every core has a root:
//!   the parser refuses a tree that starts from nothing
//!   (`statement::anchor`), so the stop `nostart` is gone with C4.
//! - A `quiet` statement is placed as any other: it is computed.
//! - A drawn statement is a core of its own (it has no condition).
//! - The stop texts are not in the design: a stop is a token
//!   ([`Stop::why`]), its sentence the token's meaning.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use super::estimate::{self, Ask, Estimator, Known, Over, Said, Weighed};
use super::{
    Arm, Budgets, ConditionOp, Count, Counts, End, Ir, RowType, Source, StageCount, StatementOp,
    Value, Walk,
};
use crate::explain::vocab::{Key, Op, StopWhy};
use crate::statement::Role;
/// The plan placed: the reads, where every instruction went, the cores and
/// their roots, and the stops.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub budgets: Budgets,
    pub cores: Vec<CorePlan>,
    pub reads: Vec<Read>,
    pub placement: BTreeMap<Value, Placement>,
    pub stops: Vec<Stop>,
    /// The cores read in stages (unit G1a, [`StagedCore`]), each with its
    /// next round: a core whose one read stops, until every statement of it
    /// is whole or handed on cut ([`Counts::stages`]).  Its reads and stops
    /// above are those of its one read as it would be placed now.
    pub staged: Vec<StagedCore>,
}

/// A CORE TOO BIG FOR ONE READ IS READ IN STAGES FROM ITS WHOLE STATEMENTS
/// (unit G1a, `14-to-d1-plan.md` §3.1; `DECISIONS.md` §4d: "the engine
/// splits the core as if with labels, plus a pass back").  A core whose one
/// read stops ([`Stop`]: more than K tests or D levels) is read statement by
/// statement from what is known, one round at a time; the engine loops,
/// placing each round from the counts the rounds before it left
/// ([`Counts::stages`]), so this stays a pure function of the IR and the
/// counts.  A round ([`Round`]), decided by what is whole, ties by statement
/// number:
///
/// 1. every statement of the core not yet whole or handed on that is next
///    to a WHOLE statement (its rows known exactly: its probe resolved, its
///    source gave them, or an earlier stage was whole) is read by itself,
///    bound by ALL its whole neighbours, walked to from the one whose walk
///    is cheapest (unit E4) ([`Stage::Staged`]); a statement read before and cut is read again
///    only when a neighbour beyond those it was read from has become whole
///    (it is not read twice on the same inputs).  OF THESE, A ROUND READS
///    THE CHEAPEST, AND BESIDE IT ONLY THOSE THAT CANNOT BE WASTED (unit
///    E5, [`Placer::cheapest_first`]: a statement whose every neighbour is
///    whole); the others wait for the round placed from what it found;
/// 2. A CUT STAGE IS READ WITH ITS NEIGHBOURS (unit G1b, `14-to-d1-plan.md`
///    §3.1 step 4): when there is none, and a statement was read and cut,
///    the statements around one of them are read with it as ONE read, a
///    RING ([`Ring`], [`Round::Ring`]): around the cut statement whose ring
///    is the cheapest read (unit E4; then the first written), the pending statements within
///    distance k of it, and the whole statements bounding them, their ids
///    bound; k = 1, 2, …, the next ring only once a smaller one was read and
///    found cut, and only while the ring's own placement keeps it within
///    [`super::budgets::TESTS`] and [`super::budgets::DEPTH`], the limits of
///    one read.  Whole, every statement of it is whole and the rounds go
///    on.  No ring is read when one cannot make the answer whole: once a
///    statement of the core was handed on, or when a cut statement has only
///    whole neighbours (a larger ring cannot narrow it);
/// 3. when there is none, every statement read and cut is HANDED ON CUT
///    ([`Round::Hand`]): what it kept is bound into later reads as a test, a
///    lower bound (unit C1's cut label);
/// 4. when there is none either, every statement next to one handed on is
///    read by itself from those (it is cut: its input is a lower bound);
/// 5. when nothing is known at all (no statement of the core was read
///    whole), its root is read by itself, alone.
///
/// Once every statement is whole or handed on, the core is placed as any
/// other (a line between two such statements is a read of its own that
/// binds both), and is no longer staged: that read is the pass back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedCore {
    pub tree: usize,
    pub statements: Vec<Value>,
    /// The first stop of the core's one read, when it stops as placed now.
    pub stop: Option<Stop>,
    pub round: Round,
}

/// The next round of a core read in stages ([`StagedCore`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Round {
    /// Read these statements, each by itself (`Read::of`), concurrently:
    /// the cheapest of a round and those that cannot be wasted (unit E5),
    /// or every read from statements handed on.
    Read(Vec<Read>),
    /// Nothing can be read from a whole statement: hand these on cut.
    Hand(Vec<Value>),
    /// Read this ring, one read (unit G1b).
    Ring(Box<Ring>),
}

impl Round {
    /// How many stage reads it costs against the budget of a core read in
    /// stages: one per statement read, a ring once for each of its pending
    /// statements, a hand-over none.
    pub fn reads(&self) -> usize {
        match self {
            Round::Read(reads) => reads.len(),
            Round::Hand(_) => 0,
            Round::Ring(ring) => ring.statements.len(),
        }
    }
}

/// A RING (unit G1b, [`StagedCore`] rule 2): a cut statement of a core read
/// in stages, read with the pending statements within distance k of it and
/// the whole statements bounding them, as one compiled read of that part of
/// the core, placed as any core is ([`Placer::core`]) and within the limits
/// of one read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ring {
    /// The cut statement it is read around.
    pub around: Value,
    /// Its distance from `around`.
    pub k: usize,
    /// Its pending statements (`around` and those within distance k of it,
    /// reached through pending statements), in order.
    pub statements: Vec<Value>,
    /// The whole statements next to them, their ids bound, in order.
    pub bound: Vec<Value>,
    /// Its lines: every line of the core between two of its statements with
    /// a pending one at an end, in order.
    pub lines: Vec<Value>,
    /// The statement it is read from, as its placement chose it, and why.
    pub root: Value,
    pub why: RootWhy,
    /// The read as `askl explain` prints it, in the shape of a stage read:
    /// driven from `root`, its pending statements its tests (each at its
    /// distance from `root`), its other whole statements bound as ids.
    pub read: Read,
}

/// One core: its statements and lines, and the statement it is read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorePlan {
    pub tree: usize,
    /// Its statements, in order.
    pub statements: Vec<Value>,
    /// Its lines, in order.
    pub conditions: Vec<Value>,
    pub root: Value,
    pub why: RootWhy,
    /// The statements its root was chosen among, as they were weighed
    /// ([`Alternative`]).
    pub compared: Vec<Alternative>,
}

/// ONE ALTERNATIVE OF A CHOICE THE ESTIMATOR MADE ([`Estimator::choose`]):
/// a statement a core can be read from, a neighbour a stage can be walked
/// from, or a cut statement a ring can be read around, with what its read
/// was weighed at.  A choice keeps every alternative it compared, the
/// chosen one too, in the order compared; none when it compared fewer than
/// two, or knew nothing of any ([`RootWhy::First`]).  A record for `askl
/// explain`: nothing reads it to decide anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alternative {
    pub of: Value,
    pub weighed: Weighed,
}

/// The alternatives of one choice, `of` each weighed as `weighed`, in
/// order, as [`Alternative`] says they are kept.
fn compared(of: impl Iterator<Item = Value>, weighed: Vec<Weighed>) -> Vec<Alternative> {
    if weighed.len() < 2 || weighed.iter().all(|w| w.total.unknown()) {
        return Vec::new();
    }
    of.zip(weighed)
        .map(|(of, weighed)| Alternative { of, weighed })
        .collect()
}

/// Why a core's root is the statement it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootWhy {
    /// OF ALTERNATIVE DRIVERS, THE CHEAPEST DRIVES (unit E4): the read
    /// rooted here works the least of every statement the core can be read
    /// from ([`Estimator::cheapest`] over [`Placer::root_asks`]), a tie to
    /// the lower number; its own count, when one was made.
    Cheapest(Option<Count>),
    /// As [`Self::Cheapest`], but nothing is known of any alternative's
    /// work (every own read cut or not counted): no estimate ordered them,
    /// the lower number decided alone.
    First,
    /// Nothing in the core names where to start (unit C4): the statement
    /// the estimator finds smallest drives the core (unit E3), its own rows
    /// read to [`Budgets::all_rows`] and every walk from them bounded by it
    /// too; its count when one was made.
    Budgeted(Option<Count>),
}

/// Where one instruction went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// Read by itself: the read at this position of [`Placed::reads`].
    Read(usize),
    /// Fused into that read as a test, `depth` levels down.
    Fused { read: usize, depth: usize },
}

/// When a read runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// A set operand, read before the statement that combines it.
    Operand,
    /// A read of a core.
    Core,
    /// An optional statement, read after its core from what the core kept.
    Optional,
    /// A stage of a core too big for one read ([`StagedCore`]): one
    /// statement read by itself, bound by its whole neighbours.
    Staged,
    /// A ring of a core read in stages ([`Ring`], unit G1b): a cut
    /// statement read with the pending statements around it, bound by the
    /// whole ones beyond them.
    Ring,
}

/// One read: one SQL statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    /// The instruction it computes.
    pub of: Value,
    pub stage: Stage,
    pub driver: Driver,
    /// Whole values bound into it as id arrays that do not drive it, each
    /// fenced or not.
    pub bound: Vec<Bound>,
    /// The instructions fused into it, each with its depth (1: a test of
    /// the read's own rows).
    pub tests: Vec<(Value, usize)>,
    pub mode: ReadMode,
    /// What the estimator said of it when it was placed (unit E6): printed
    /// beside it and checked against what it kept, never read to decide
    /// anything.  `None` for an optional statement's read: driven from its
    /// neighbour's final rows, it is no read the estimator is asked of.
    pub said: Option<Said>,
    /// What its driver was chosen among, as they were weighed
    /// ([`Alternative`]): for a stage read, the neighbours it could be walked
    /// from (or, read by itself, the statements its core could be read
    /// from); for a ring, the cut statements it could be read around.
    /// Empty for every other read.
    pub compared: Vec<Alternative>,
}

/// What leads to a read's rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Driver {
    /// The statement's own words, by the index.
    Own,
    /// The whole value of an earlier statement (a label's definition), as
    /// it was read.
    Given(Value),
    /// The rows a source materialised into its layer.
    Materialised,
    /// The statement's operands: one, bound as ids, or their `union`,
    /// combined in the engine and bound as one array.
    Operands(Vec<Value>),
    /// A walk from a whole value along a line.
    Walk { from: Value, arms: Vec<WalkArm> },
    /// The final rows of the optional statement's neighbour, the next
    /// statement toward its core ([`toward_cores`]).
    Kept(Value),
}

/// One relation a walk reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalkArm {
    pub walk: Walk,
    pub kind: WalkKind,
    /// The row type the walk visits, which its budget counts.
    pub rows: RowType,
    pub budget: u64,
    /// `MATERIALIZED`, read no further than the budget (rule 5).
    pub fenced: bool,
    pub count: Option<Count>,
}

/// The two budgets a walk is under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkKind {
    /// From a target: references to a set of symbols.
    Target,
    /// An extent: what a set of instances holds or refers to, or what holds
    /// them.
    Extent,
}

/// A whole value bound into a read that it does not drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bound {
    pub value: Value,
    pub fenced: bool,
}

/// What a read returns, as far as the counts say before it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadMode {
    /// Its driver fits its budget: the read is exact.
    Whole,
    /// Its driver is past its budget: the read keeps what it reached, a
    /// lower bound (decision 12).
    Cut,
    /// Not counted to its budget: its fence decides when it runs.
    AtRunTime,
}

/// Where no placement keeps the reads within the rules and the budgets.
/// Each names the statement the refusal is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// One read would hold more tests than K.
    TooManyTests {
        statement: Value,
        read: usize,
        tests: usize,
    },
    /// One read would nest its tests deeper than D.
    TooDeep {
        statement: Value,
        read: usize,
        depth: usize,
    },
}

/// The cores of tree `tree` (by position) of `ir`: its required
/// statements joined by their lines, each core its statements and its lines
/// in order, the cores in the order of their first statement.  A drawn
/// statement has no line to its parent, so it is not joined to it.  Read
/// from the IR alone: no count decides it.  The placement reads them
/// ([`place_reads`]) and `askl explain` prints them in the IR part.
pub fn cores(ir: &Ir, tree: usize) -> Vec<(Vec<Value>, Vec<(Value, ConditionOp)>)> {
    let in_core: BTreeSet<Value> = ir
        .statements()
        .filter(|(_, s)| s.tree == tree && s.role == Role::Required)
        .map(|(v, _)| v)
        .collect();
    let lines: Vec<(Value, ConditionOp)> = ir
        .conditions()
        .filter(|(_, c)| in_core.contains(&c.child) && in_core.contains(&c.parent))
        .map(|(v, c)| (v, c.clone()))
        .collect();
    let mut component: BTreeMap<Value, Value> = in_core.iter().map(|v| (*v, *v)).collect();
    fn find(component: &mut BTreeMap<Value, Value>, v: Value) -> Value {
        let p = component[&v];
        if p == v {
            return v;
        }
        let r = find(component, p);
        component.insert(v, r);
        r
    }
    for (_, c) in &lines {
        let (a, b) = (
            find(&mut component, c.parent),
            find(&mut component, c.child),
        );
        let (lo, hi) = (a.min(b), a.max(b));
        component.insert(hi, lo);
    }
    let mut cores: BTreeMap<Value, Vec<Value>> = BTreeMap::new();
    for &v in &in_core {
        let r = find(&mut component, v);
        cores.entry(r).or_default().push(v);
    }
    cores
        .into_values()
        .map(|members| {
            let set: BTreeSet<Value> = members.iter().copied().collect();
            let core_lines: Vec<(Value, ConditionOp)> = lines
                .iter()
                .filter(|(_, c)| set.contains(&c.child))
                .cloned()
                .collect();
            (members, core_lines)
        })
        .collect()
}

/// AN OPTIONAL STATEMENT'S NEIGHBOUR IS THE NEXT STATEMENT TOWARD ITS CORE
/// (unit O1a).  The optional statements of `statements` (one tree's, in
/// order), each with that neighbour, nearest to a core first, then in order.
///
/// A statement's lines are to its parent and to its children, the lines of
/// the engine's parent-child relation: a drawn statement has none to its
/// parent (it is a core of its own), and neither has a `no` statement (its
/// line is an antijoin in its parent's read, and it keeps no rows to read
/// from), whichever order its siblings are written in.  The optional statements of a tree hang
/// off its cores as trees (law 8: an optional statement uses no label), so
/// each is reached from a core by one path, and its neighbour is the
/// statement before it on that path: its parent below the core (an echo,
/// `"a" { { } }`), its child toward the core above it (`{ { "a" } }`: the
/// inner braces from `"a"`, the outer from the inner).  `None` for an
/// optional statement no core reaches.
pub(crate) fn toward_cores(ir: &Ir, statements: &[Value]) -> Vec<(Value, Option<Value>)> {
    let op = |v: Value| ir.statement(v).expect("a statement");
    let in_tree: BTreeSet<Value> = statements.iter().copied().collect();
    // The parent-child lines of the tree, both ways.
    let mut next: BTreeMap<Value, Vec<Value>> = BTreeMap::new();
    for &v in statements {
        let s = op(v);
        // A drawn statement's line is its own core's; a `no` statement's
        // line to its parent is an antijoin, a test in the parent's read
        // that no read goes along: neither is a way toward a core.  (A `no`
        // statement read nothing of its own, so a parent placed after it
        // would be read from rows that do not exist.)
        if matches!(s.kind, super::Kind::Drawn | super::Kind::No) {
            continue;
        }
        if let Some(p) = s.parent.filter(|p| in_tree.contains(p)) {
            next.entry(v).or_default().push(p);
            next.entry(p).or_default().push(v);
        }
    }
    // Outward from every core at once, breadth first.
    let mut reached: BTreeMap<Value, (usize, Option<Value>)> = BTreeMap::new();
    let mut queue: VecDeque<Value> = VecDeque::new();
    for &v in statements {
        if op(v).role == Role::Required {
            reached.insert(v, (0, None));
            queue.push_back(v);
        }
    }
    while let Some(v) = queue.pop_front() {
        let distance = reached[&v].0;
        for &w in next.get(&v).into_iter().flatten() {
            if let std::collections::btree_map::Entry::Vacant(at) = reached.entry(w) {
                at.insert((distance + 1, Some(v)));
                queue.push_back(w);
            }
        }
    }
    let mut optional: Vec<(usize, Value, Option<Value>)> = statements
        .iter()
        .copied()
        .filter(|&v| op(v).role == Role::Optional)
        .map(|v| match reached.get(&v) {
            Some(&(distance, neighbour)) => (distance, v, neighbour),
            None => (usize::MAX, v, None),
        })
        .collect();
    optional.sort();
    optional.into_iter().map(|(_, v, n)| (v, n)).collect()
}

impl Stop {
    /// The statement the stop is about.
    pub fn statement(&self) -> Value {
        match *self {
            Stop::TooManyTests { statement, .. } | Stop::TooDeep { statement, .. } => statement,
        }
    }

    /// Why the placement stops: a token, whose meaning is the sentence
    /// (`crate::explain::vocab`).  A stop reaches no user as a refusal: the
    /// core is read in stages ([`StagedCore`], unit G1a).
    pub fn why(&self) -> StopWhy {
        match self {
            Stop::TooManyTests { .. } => StopWhy::Tests,
            Stop::TooDeep { .. } => StopWhy::Depth,
        }
    }

    /// The stop as `askl explain` prints it: `stop %s why=tests tests=T
    /// budget=K`, `stop %s why=depth depth=D budget=K`, the budget being
    /// `budgets`' (the placement's).
    pub fn line(&self, budgets: &Budgets) -> String {
        let head = format!(
            "{} %{} {}={}",
            Op::Stop,
            self.statement(),
            Key::Why,
            self.why()
        );
        match *self {
            Stop::TooManyTests { tests, .. } => format!(
                "{head} {}={tests} {}={}",
                Key::Tests,
                Key::Budget,
                budgets.tests
            ),
            Stop::TooDeep { depth, .. } => format!(
                "{head} {}={depth} {}={}",
                Key::Depth,
                Key::Budget,
                budgets.depth
            ),
        }
    }
}

/// THE ALTERNATIVE ROOTS OF THE CORES OF `ir` (unit E4), given what was
/// counted: per core, every statement it can be read from, in number
/// order, with the asks of the read rooted there ([`Placer::root_asks`]).
/// What the engine's count reads ask [`Estimator::to_measure`] of, and what
/// the placement asks [`Estimator::cheapest`] of: one list for both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootChoice {
    pub tree: usize,
    pub statements: Vec<Value>,
    pub alternatives: Vec<(Value, Vec<Ask>)>,
}

pub fn root_choices(ir: &Ir, counts: &Counts, budgets: &Budgets) -> Vec<RootChoice> {
    let placed = place_reads(ir, counts, budgets);
    let placer = Placer::new(ir, counts, budgets);
    placed
        .cores
        .iter()
        .map(|core| {
            let lines: Vec<(Value, ConditionOp)> = core
                .conditions
                .iter()
                .filter_map(|&c| match ir.get(c) {
                    Some(super::Op::Condition(op)) => Some((c, op.clone())),
                    _ => None,
                })
                .collect();
            RootChoice {
                tree: core.tree,
                statements: core.statements.clone(),
                alternatives: placer.root_alternatives(&core.statements, &lines),
            }
        })
        .collect()
}

/// Where a statement's rows are, once placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Host {
    /// Read whole by itself: its ids can drive a later read.
    Staged,
    /// Inside that read, `depth` levels down (0: the read's own rows).
    In { read: usize, depth: usize },
}

struct Placer<'a> {
    ir: &'a Ir,
    counts: &'a Counts,
    budgets: &'a Budgets,
    /// Every size the placement decides by (unit E1).
    est: Estimator<'a>,
    reads: Vec<Read>,
    /// For each read, the statement a stop about it names.
    about: Vec<Value>,
    placement: BTreeMap<Value, Placement>,
    cores: Vec<CorePlan>,
    stops: Vec<Stop>,
}

/// Whether statement `v`'s rows are bound into reads as ids, given what was
/// counted: whole by itself (its probe resolved, its source gave them, a
/// stage was whole), or handed on cut by a stage (unit G1a).  A core read in
/// stages is done once every statement of it is.
pub(crate) fn bound_by_ids(ir: &Ir, counts: &Counts, budgets: &Budgets, v: Value) -> bool {
    Placer::new(ir, counts, budgets).bound_by_ids(v)
}

/// Place the reads of `ir`, given what was counted, within `budgets`.
pub fn place_reads(ir: &Ir, counts: &Counts, budgets: &Budgets) -> Placed {
    let mut placer = Placer::new(ir, counts, budgets);
    let trees: BTreeSet<usize> = ir.statements().map(|(_, s)| s.tree).collect();
    for tree in trees {
        placer.tree(tree);
    }
    placer.order_reads();
    placer.check_budgets();
    let staged = placer.staged();
    Placed {
        budgets: *budgets,
        cores: placer.cores,
        reads: placer.reads,
        placement: placer.placement,
        stops: placer.stops,
        staged,
    }
}

impl Placed {
    /// The placements made of several trees, joined into one (`askl
    /// explain`, which prints the placements the engine made:
    /// `CompiledFacts::placements`).  Each part is the whole query placed
    /// for one tree; of it, the tree's own cores, reads, placements and
    /// stops are kept, the reads numbered on from the parts before it.  A
    /// tree with no part is placed nowhere here.
    pub fn joined(ir: &Ir, parts: &[(usize, Placed)], budgets: Budgets) -> Placed {
        let mut joined = Placed {
            budgets,
            cores: Vec::new(),
            reads: Vec::new(),
            placement: BTreeMap::new(),
            stops: Vec::new(),
            staged: Vec::new(),
        };
        for (tree, placed) in parts {
            let ours = |v: Value| ir.tree_of(v) == Some(*tree);
            let mut renumbered: HashMap<usize, usize> = HashMap::new();
            for (at, read) in placed.reads.iter().enumerate() {
                if ours(read.of) {
                    renumbered.insert(at, joined.reads.len());
                    joined.reads.push(read.clone());
                }
            }
            // A tree's instruction is placed in a read of its tree
            // (`Placer::tree`); one that were not is left unplaced here
            // rather than failing the explanation.
            let read = |at: usize| renumbered.get(&at).copied();
            joined
                .cores
                .extend(placed.cores.iter().filter(|c| c.tree == *tree).cloned());
            for (&value, &placement) in &placed.placement {
                if !ours(value) {
                    continue;
                }
                let placement = match placement {
                    Placement::Read(at) => read(at).map(Placement::Read),
                    Placement::Fused { read: at, depth } => {
                        read(at).map(|read| Placement::Fused { read, depth })
                    }
                };
                if let Some(placement) = placement {
                    joined.placement.insert(value, placement);
                }
            }
            for stop in &placed.stops {
                let stop = match *stop {
                    Stop::TooManyTests {
                        statement,
                        read: at,
                        tests,
                    } if ours(statement) => read(at).map(|read| Stop::TooManyTests {
                        statement,
                        read,
                        tests,
                    }),
                    Stop::TooDeep {
                        statement,
                        read: at,
                        depth,
                    } if ours(statement) => read(at).map(|read| Stop::TooDeep {
                        statement,
                        read,
                        depth,
                    }),
                    _ => None,
                };
                joined.stops.extend(stop);
            }
        }
        joined
    }
}

impl<'a> Placer<'a> {
    fn new(ir: &'a Ir, counts: &'a Counts, budgets: &'a Budgets) -> Self {
        Placer {
            ir,
            counts,
            budgets,
            // The placement has no read cap: its modes are decided by the
            // walk budgets alone.
            est: Estimator::new(ir, counts, budgets, None),
            reads: Vec::new(),
            about: Vec::new(),
            placement: BTreeMap::new(),
            cores: Vec::new(),
            stops: Vec::new(),
        }
    }
}

impl Placer<'_> {
    fn statement(&self, v: Value) -> &StatementOp {
        self.ir.statement(v).expect("a statement")
    }

    fn count(&self, v: Value) -> Option<Count> {
        self.counts.own.get(&v).copied()
    }

    /// Read whole by itself: an exact count within the extent budget,
    /// whatever its source (a statement that reads `all` too, unit E2).
    fn whole(&self, v: Value) -> bool {
        if matches!(self.counts.stages.get(&v), Some(StageCount::Whole)) {
            return true;
        }
        let own = Ask::Own(v);
        self.est.of(own).kept.known() == Known::Measured && self.est.within_budget(&[own])
    }

    /// Handed on cut by a stage of its core (unit G1a): its kept rows are
    /// bound into its reads as a test, so it hosts the lines from it as a
    /// whole statement does, and what those reads return is a lower bound.
    fn handed(&self, v: Value) -> bool {
        matches!(self.counts.stages.get(&v), Some(StageCount::Handed))
    }

    /// Its rows are bound into the reads as ids: whole, or handed on cut.
    fn bound_by_ids(&self, v: Value) -> bool {
        self.whole(v) || self.handed(v)
    }

    /// A read of a statement's own rows (or an operand's): whole within the
    /// extent budget, cut past it, else decided at run time.
    fn own_mode(&self, v: Value) -> ReadMode {
        if self.handed(v) {
            return ReadMode::Cut;
        }
        self.mode(&[Ask::Own(v)])
    }

    /// The mode of a read whose walks are `asks`, by the estimator: cut
    /// when one is known past its budget, whole when every one is known
    /// within it, else decided at run time.
    fn mode(&self, asks: &[Ask]) -> ReadMode {
        if self.est.over(asks) == Some(Over::Budget) {
            ReadMode::Cut
        } else if self.est.within_budget(asks) {
            ReadMode::Whole
        } else {
            ReadMode::AtRunTime
        }
    }

    /// A walk's mode: cut when an arm is counted past its budget, whole
    /// when every arm is counted within it, else decided at run time.
    fn walk_mode(&self, from: Value, line: Value, arms: &[WalkArm]) -> ReadMode {
        let asks: Vec<Ask> = arms
            .iter()
            .map(|a| Ask::Walk {
                from,
                line,
                walk: a.walk,
            })
            .collect();
        self.mode(&asks)
    }

    /// What the estimator says of a walk from `from` along `line`, one ask
    /// per arm, which reaches `reached` (unit E6).
    fn walk_said(&self, from: Value, line: Value, arms: &[WalkArm], reached: Value) -> Said {
        let asks: Vec<Ask> = arms
            .iter()
            .map(|a| Ask::Walk {
                from,
                line,
                walk: a.walk,
            })
            .collect();
        self.est.said(&asks, reached)
    }

    /// Whether the statement's words or sources name where to start.  Its
    /// sources do when each of them does: their `union` is no smaller than
    /// any of them, so a union with `all` is `all` (unit X2) and names no
    /// start.
    fn anchored(&self, s: &StatementOp) -> bool {
        s.tests_name
            || (!s.operands.is_empty()
                && s.operands.iter().all(|o| {
                    !matches!(
                        self.ir.operand(*o).map(|o| o.source),
                        Some(Source::All) | None
                    )
                }))
    }

    fn push(&mut self, read: Read, about: Value) -> usize {
        self.reads.push(read);
        self.about.push(about);
        self.reads.len() - 1
    }

    fn fuse(&mut self, v: Value, read: usize, depth: usize) {
        self.placement.insert(v, Placement::Fused { read, depth });
        self.reads[read].tests.push((v, depth));
    }

    fn tree(&mut self, tree: usize) {
        let statements: Vec<Value> = self
            .ir
            .statements()
            .filter(|(_, s)| s.tree == tree)
            .map(|(v, _)| v)
            .collect();

        // The operands read by themselves come first: a read before every
        // set operand (rule 2).
        for &v in &statements {
            for &o in &self.statement(v).operands.clone() {
                let Some(operand) = self.ir.operand(o) else {
                    continue;
                };
                let driver = match operand.source {
                    Source::Label { provider: Some(p) } if self.whole(o) => Driver::Given(p),
                    Source::Materialised => Driver::Materialised,
                    _ => continue,
                };
                let mode = self.own_mode(o);
                let at = self.push(
                    Read {
                        of: o,
                        stage: Stage::Operand,
                        driver,
                        bound: Vec::new(),
                        tests: Vec::new(),
                        mode,
                        said: Some(self.est.said(&[Ask::Own(o)], o)),
                        compared: Vec::new(),
                    },
                    v,
                );
                self.placement.insert(o, Placement::Read(at));
            }
        }

        // The cores: the statements in the core joined by their lines
        // ([`cores`]).  A core a `no` statement starts is no read of its
        // own: it is the test of an antijoin, in its parent's read (below).
        for (members, core_lines) in cores(self.ir, tree) {
            if members.iter().any(|&v| self.ir.under_no(v)) {
                continue;
            }
            self.core(tree, members, core_lines);
        }

        // The optional statements, after their cores, outward: each from the
        // next statement toward its core (unit O1a), nearer ones first.
        for (v, neighbour) in toward_cores(self.ir, &statements) {
            let driver = match neighbour {
                Some(n) => Driver::Kept(n),
                None => Driver::Own,
            };
            let at = self.push(
                Read {
                    of: v,
                    stage: Stage::Optional,
                    driver,
                    bound: Vec::new(),
                    tests: Vec::new(),
                    mode: ReadMode::AtRunTime,
                    said: None,
                    compared: Vec::new(),
                },
                v,
            );
            self.placement.insert(v, Placement::Read(at));
        }

        // THE ANTIJOINS (`no`, unit NO2): each a test fused into the read of
        // its parent, one level down, and the statements of the component
        // its `no` statement starts fused under it, a level further each;
        // in the order written, so that a `no` inside `no` finds its parent
        // placed.
        let antijoins: Vec<(Value, ConditionOp)> = self
            .ir
            .antijoins()
            .filter(|(_, a)| self.statement(a.parent).tree == tree)
            .map(|(v, a)| (v, a.clone()))
            .collect();
        for (value, antijoin) in antijoins {
            let (read, depth) = match self.placement.get(&antijoin.parent) {
                Some(Placement::Read(at)) => (*at, 0),
                Some(Placement::Fused { read, depth }) => (*read, *depth),
                None => continue,
            };
            self.fuse(value, read, depth + 1);
            self.fuse_statement(antijoin.child, read, depth + 1);
            let mut queue = VecDeque::from([(antijoin.child, depth + 1)]);
            while let Some((x, at)) = queue.pop_front() {
                let below: Vec<(Value, Value)> = self
                    .ir
                    .conditions()
                    .filter(|(_, c)| c.parent == x)
                    .map(|(v, c)| (v, c.child))
                    .collect();
                for (line, child) in below {
                    self.fuse(line, read, at + 1);
                    self.fuse_statement(child, read, at + 1);
                    queue.push_back((child, at + 1));
                }
            }
        }
    }

    /// The root of a core, and why: OF ALTERNATIVE DRIVERS, THE CHEAPEST
    /// DRIVES (unit E4).  Every statement the core can be read from (bound
    /// by ids, or naming a start) is an alternative, the asks of the read
    /// rooted there ([`Self::root_asks`]); the estimator's
    /// [`Estimator::cheapest`] chooses, a tie to the lower number.  With no
    /// such statement, the budgeted driver of unit C4.
    fn root(
        &self,
        members: &[Value],
        lines: &[(Value, ConditionOp)],
    ) -> (Value, RootWhy, Vec<Alternative>) {
        let alternatives = self.root_alternatives(members, lines);
        let asks: Vec<&[Ask]> = alternatives.iter().map(|(_, a)| a.as_slice()).collect();
        let (cheapest, weighed) = self.est.choose(&asks);
        if let Some(at) = cheapest {
            let v = alternatives[at].0;
            let why = if weighed.iter().all(|w| w.total.unknown()) {
                RootWhy::First
            } else {
                RootWhy::Cheapest(self.count(v))
            };
            let compared = compared(alternatives.iter().map(|(v, _)| *v), weighed);
            return (v, why, compared);
        }
        // A CORE NOTHING STARTS IS READ WITHIN ITS BUDGET (unit C4): its
        // driver is the statement whose own read the estimator finds
        // smallest (unit E3), read to the budget of such a core
        // ([`Budgets::all_rows`]).  With nothing whole, the sizes known are
        // cut probes and no counts, which tie; law 2 then orders a statement
        // with a test of its own below `all` (`all { some func }`: `some
        // func`), and the rest go to the first written (`all { some }`:
        // `all`; `all where file { some func }`: `all where file`).  A core
        // with no statement that reads `all` is refused by the parser (a
        // tree that starts from nothing, `statement::anchor`).
        // U7 removes this: the 10,000-row budget is chosen by shape ("no start").
        let asks: Vec<Ask> = members.iter().map(|&v| Ask::Budgeted(v)).collect();
        let v = match self.est.smallest(&asks) {
            Some(Ask::Budgeted(v)) => v,
            _ => members[0],
        };
        (v, RootWhy::Budgeted(self.count(v)), Vec::new())
    }

    /// The statements a core can be read from, in number order, each with
    /// the asks of the read rooted there: bound by ids (whole, or handed on
    /// by a stage), or naming a start.
    fn root_alternatives(
        &self,
        members: &[Value],
        lines: &[(Value, ConditionOp)],
    ) -> Vec<(Value, Vec<Ask>)> {
        members
            .iter()
            .copied()
            .filter(|&v| self.bound_by_ids(v) || self.anchored(self.statement(v)))
            .map(|v| (v, self.root_asks(v, lines)))
            .collect()
    }

    /// THE ASKS OF A CORE'S READ ROOTED AT `root` (unit E4): its own rows,
    /// then every walk it makes from a statement bound by ids to one that is
    /// not ([`Self::walks_from`]).  A line between two statements bound by
    /// ids is no ask: what it keeps is bounded by both ends (law 2), and it
    /// is in every alternative one way or the other.
    pub(crate) fn root_asks(&self, root: Value, lines: &[(Value, ConditionOp)]) -> Vec<Ask> {
        std::iter::once(Ask::Own(root))
            .chain(self.walks_from(root, lines))
            .collect()
    }

    /// The walks a core's read makes from statements bound by ids when it
    /// is read from `root`: outward from the root, breadth-first, lines in
    /// number order (the order of `statement::compiled::outward`), each line
    /// from a statement bound by ids to one that is not, one walk per
    /// relation its edge reads.  The only walks a count can be made of
    /// before the read: their seeds are ids in hand.
    fn walks_from(&self, root: Value, lines: &[(Value, ConditionOp)]) -> Vec<Ask> {
        let mut walks = Vec::new();
        let mut order = vec![root];
        let mut seen: BTreeSet<Value> = BTreeSet::from([root]);
        let mut at = 0;
        while at < order.len() {
            let x = order[at];
            for (value, line) in lines {
                let (y, from) = if line.parent == x {
                    (line.child, End::Parent)
                } else if line.child == x {
                    (line.parent, End::Child)
                } else {
                    continue;
                };
                if !seen.insert(y) {
                    continue;
                }
                order.push(y);
                if self.bound_by_ids(x) && !self.bound_by_ids(y) {
                    for arm in self.arms(*value, line, from) {
                        walks.push(Ask::Walk {
                            from: x,
                            line: *value,
                            walk: arm.walk,
                        });
                    }
                }
            }
            at += 1;
        }
        walks
    }

    /// A statement's own read: from its sources when it has any that name
    /// a start, else from its words.  Its operands that are not read by
    /// themselves are fused into it.
    fn read_statement(&mut self, v: Value, stage: Stage, about: Value) -> usize {
        let s = self.statement(v).clone();
        let anchoring: Vec<Value> = s
            .operands
            .iter()
            .copied()
            .filter(|o| !matches!(self.ir.operand(*o).map(|o| o.source), Some(Source::All)))
            .collect();
        let driver = if anchoring.is_empty() {
            Driver::Own
        } else {
            Driver::Operands(anchoring)
        };
        let mode = self.own_mode(v);
        let at = self.push(
            Read {
                of: v,
                stage,
                driver,
                bound: Vec::new(),
                tests: Vec::new(),
                mode,
                said: Some(self.est.said(&[Ask::Own(v)], v)),
                compared: Vec::new(),
            },
            about,
        );
        self.placement.insert(v, Placement::Read(at));
        for &o in &s.operands {
            if !self.placement.contains_key(&o) {
                self.fuse(o, at, 1);
            }
        }
        at
    }

    /// A statement fused into `read` at `depth`: its whole operands bound
    /// into that read (fenced: they do not drive it), the rest fused there.
    /// A materialised source is read before its statement (it is made into
    /// its layer) and, when its statement is fused, is the test "in one of
    /// its layers" of the rows that read reaches (unit C3): a test, not ids.
    fn fuse_statement(&mut self, v: Value, read: usize, depth: usize) {
        self.fuse(v, read, depth);
        for o in self.statement(v).operands.clone() {
            let materialised = matches!(
                self.ir.operand(o).map(|o| o.source),
                Some(Source::Materialised)
            );
            if materialised {
                self.reads[read].tests.push((o, depth));
            } else if matches!(self.placement.get(&o), Some(Placement::Read(_))) {
                self.reads[read].bound.push(Bound {
                    value: o,
                    fenced: true,
                });
            } else {
                self.fuse(o, read, depth);
            }
        }
    }

    /// The arms of a walk along `line` from its `from` end.
    fn arms(&self, value: Value, line: &ConditionOp, from: End) -> Vec<WalkArm> {
        let mut arms = Vec::new();
        let mut arm = |walk_arm: Arm, rows: RowType| {
            let walk = Walk {
                from,
                arm: walk_arm,
            };
            let kind = if estimate::from_target(walk) {
                WalkKind::Target
            } else {
                WalkKind::Extent
            };
            let budget = estimate::walk_budget(walk, self.budgets);
            arms.push(WalkArm {
                walk,
                kind,
                rows,
                budget,
                fenced: kind == WalkKind::Target,
                count: self.counts.walks.get(&(value, walk)).copied(),
            });
        };
        if line.edge.refs().is_some() {
            arm(Arm::References, RowType::Reference);
        }
        if line.edge.has() {
            arm(Arm::Containment, RowType::Instance);
        }
        arms
    }

    fn core(&mut self, tree: usize, members: Vec<Value>, lines: Vec<(Value, ConditionOp)>) {
        let (root, why, compared) = self.root(&members, &lines);
        self.cores.push(CorePlan {
            tree,
            statements: members.clone(),
            conditions: lines.iter().map(|(v, _)| *v).collect(),
            root,
            why,
            compared,
        });

        let r = self.read_statement(root, Stage::Core, root);
        // The driver of a core nothing starts is read to that core's
        // budget (unit C4).
        // U7 removes this: the 10,000-row budget is chosen by shape ("no start").
        let budgeted = members.len() > 1 && matches!(why, RootWhy::Budgeted(_));
        if budgeted {
            self.reads[r].mode = self.mode(&[Ask::Budgeted(root)]);
            self.reads[r].said = Some(self.est.said(&[Ask::Budgeted(root)], root));
        }
        let mut host: HashMap<Value, Host> = HashMap::new();
        // The driver of a core nothing starts (unit C4) is never staged,
        // whole or not: the rest of its core is fused into its read as
        // tests, under the same budget.
        host.insert(
            root,
            if (self.reads[r].mode == ReadMode::Whole || self.handed(root)) && !budgeted {
                Host::Staged
            } else {
                Host::In { read: r, depth: 0 }
            },
        );
        let mut queue = VecDeque::from([root]);
        while let Some(x) = queue.pop_front() {
            // The lines at x, in number order, with the statement beyond.
            let at_x: Vec<(Value, ConditionOp, End, Value)> = lines
                .iter()
                .filter_map(|(v, c)| {
                    if c.parent == x {
                        Some((*v, c.clone(), End::Parent, c.child))
                    } else if c.child == x {
                        Some((*v, c.clone(), End::Child, c.parent))
                    } else {
                        None
                    }
                })
                .collect();
            for (value, line, from, y) in at_x {
                if host.contains_key(&y) {
                    continue;
                }
                match host[&x] {
                    Host::Staged => {
                        let arms = self.arms(value, &line, from);
                        let mode = self.walk_mode(x, value, &arms);
                        let said = self.walk_said(x, value, &arms, y);
                        let at = self.push(
                            Read {
                                of: value,
                                stage: Stage::Core,
                                driver: Driver::Walk { from: x, arms },
                                bound: Vec::new(),
                                tests: Vec::new(),
                                mode,
                                said: Some(said),
                                compared: Vec::new(),
                            },
                            root,
                        );
                        self.placement.insert(value, Placement::Read(at));
                        if self.bound_by_ids(y) {
                            self.read_statement(y, Stage::Core, root);
                            self.reads[at].bound.push(Bound {
                                value: y,
                                fenced: true,
                            });
                            host.insert(y, Host::Staged);
                        } else {
                            self.fuse_statement(y, at, 1);
                            host.insert(y, Host::In { read: at, depth: 1 });
                        }
                    }
                    Host::In { read, depth } => {
                        self.fuse(value, read, depth + 1);
                        if self.bound_by_ids(y) {
                            self.read_statement(y, Stage::Core, root);
                            self.reads[read].bound.push(Bound {
                                value: y,
                                fenced: true,
                            });
                            host.insert(y, Host::Staged);
                        } else {
                            self.fuse_statement(y, read, depth + 1);
                            host.insert(
                                y,
                                Host::In {
                                    read,
                                    depth: depth + 1,
                                },
                            );
                        }
                    }
                }
                queue.push_back(y);
            }
        }
    }

    /// Put every read after the reads whose rows it is driven by or binds,
    /// otherwise in the order placed (the lowest position first).
    fn order_reads(&mut self) {
        let host = |v: &Value| match self.placement.get(v) {
            Some(Placement::Read(r)) => Some(*r),
            Some(Placement::Fused { read, .. }) => Some(*read),
            None => None,
        };
        let needs: Vec<Vec<usize>> = self
            .reads
            .iter()
            .enumerate()
            .map(|(at, read)| {
                let mut values: Vec<Value> = read.bound.iter().map(|b| b.value).collect();
                match &read.driver {
                    Driver::Walk { from, .. } | Driver::Kept(from) => values.push(*from),
                    Driver::Operands(operands) => values.extend(operands.iter().copied()),
                    Driver::Own | Driver::Given(_) | Driver::Materialised => {}
                }
                values
                    .iter()
                    .filter_map(host)
                    .filter(|r| *r != at)
                    .collect()
            })
            .collect();
        let n = self.reads.len();
        let mut done = vec![false; n];
        let mut order: Vec<usize> = Vec::with_capacity(n);
        while order.len() < n {
            let next = (0..n)
                .find(|&r| !done[r] && needs[r].iter().all(|d| done[*d]))
                // A cycle cannot be built; should one be, keep the order placed.
                .unwrap_or_else(|| (0..n).find(|&r| !done[r]).expect("a read left"));
            done[next] = true;
            order.push(next);
        }
        let mut position = vec![0; n];
        for (new, old) in order.iter().enumerate() {
            position[*old] = new;
        }
        let reads = std::mem::take(&mut self.reads);
        let about = std::mem::take(&mut self.about);
        let mut slots: Vec<Option<(Read, Value)>> =
            reads.into_iter().zip(about).map(Some).collect();
        for old in &order {
            let (read, about) = slots[*old].take().expect("each read once");
            self.reads.push(read);
            self.about.push(about);
        }
        for placement in self.placement.values_mut() {
            match placement {
                Placement::Read(r) => *r = position[*r],
                Placement::Fused { read, .. } => *read = position[*read],
            }
        }
    }

    /// THE CORES READ IN STAGES, each with its next round ([`StagedCore`]):
    /// a core of two or more statements whose one read stops, or one a
    /// stage has read already ([`Counts::stages`]), while a statement of it
    /// is neither whole nor handed on.
    fn staged(&self) -> Vec<StagedCore> {
        let mut out = Vec::new();
        for core in &self.cores {
            if core.statements.len() < 2 {
                continue;
            }
            let stop = self
                .stops
                .iter()
                .find(|s| core.statements.contains(&s.statement()))
                .copied();
            let begun = core
                .statements
                .iter()
                .any(|v| self.counts.stages.contains_key(v));
            if stop.is_none() && !begun {
                continue;
            }
            let lines: Vec<(Value, ConditionOp)> = core
                .conditions
                .iter()
                .filter_map(|&c| match self.ir.get(c) {
                    Some(super::Op::Condition(op)) => Some((c, op.clone())),
                    _ => None,
                })
                .collect();
            if let Some(round) = self.round(core.tree, &core.statements, &lines) {
                out.push(StagedCore {
                    tree: core.tree,
                    statements: core.statements.clone(),
                    stop,
                    round,
                });
            }
        }
        out
    }

    /// The next round of a core read in stages, by the rule of
    /// [`StagedCore`]; `None` once every statement is whole or handed on.
    fn round(
        &self,
        tree: usize,
        members: &[Value],
        lines: &[(Value, ConditionOp)],
    ) -> Option<Round> {
        let neighbours = |v: Value| neighbours_of(lines, v);
        let pending: Vec<Value> = members
            .iter()
            .copied()
            .filter(|&v| !self.bound_by_ids(v))
            .collect();
        if pending.is_empty() {
            return None;
        }
        let cut_from = |v: Value| match self.counts.stages.get(&v) {
            Some(StageCount::Cut { from, .. }) => Some(from.clone()),
            _ => None,
        };
        // 1. Next to a whole statement, bound by all of them; not read
        // again on the same inputs.  Of these, the cheapest, and beside it
        // those that cannot be wasted (unit E5).
        let mut reads = Vec::new();
        let mut settled = Vec::new();
        for &v in &pending {
            let near = neighbours(v);
            let whole: Vec<Value> = near.iter().copied().filter(|&w| self.whole(w)).collect();
            if whole.is_empty() {
                continue;
            }
            if let Some(from) = cut_from(v) {
                if whole.iter().copied().collect::<BTreeSet<Value>>() == from {
                    continue;
                }
            }
            reads.push(self.stage_read(v, &whole, lines));
            settled.push(whole.len() == near.len());
        }
        if !reads.is_empty() {
            return Some(Round::Read(self.cheapest_first(reads, &settled, lines)));
        }
        // 2. A cut stage is read with its neighbours (unit G1b).
        if let Some(ring) = self.ring(tree, members, lines, &pending) {
            return Some(Round::Ring(Box::new(ring)));
        }
        // 3. Nothing more to read from a whole statement: every cut one is
        // handed on.
        let cut: Vec<Value> = pending
            .iter()
            .copied()
            .filter(|&v| cut_from(v).is_some())
            .collect();
        if !cut.is_empty() {
            return Some(Round::Hand(cut));
        }
        // 4. Read from the statements handed on, the only ones known.  All
        // of them at once: none can be wasted (unit E5), as each is cut by
        // its input, handed on next, and never read again, whatever the
        // others return.
        for &v in &pending {
            let handed: Vec<Value> = neighbours(v)
                .into_iter()
                .filter(|&w| self.handed(w))
                .collect();
            if !handed.is_empty() {
                reads.push(self.stage_read(v, &handed, lines));
            }
        }
        if !reads.is_empty() {
            return Some(Round::Read(reads));
        }
        // 5. Nothing of the core is known: its root, by itself.
        let (root, why, compared) = self.root(members, lines);
        let mut mode = self.own_mode(root);
        let mut ask = Ask::Own(root);
        // U7 removes this: the 10,000-row budget is chosen by shape ("no start").
        if let RootWhy::Budgeted(_) = why {
            ask = Ask::Budgeted(root);
            mode = self.mode(&[ask]);
        }
        Some(Round::Read(vec![Read {
            of: root,
            stage: Stage::Staged,
            driver: Driver::Own,
            bound: Vec::new(),
            tests: Vec::new(),
            mode,
            said: Some(self.est.said(&[ask], root)),
            compared,
        }]))
    }

    /// READS ARE MADE CHEAPEST FIRST; ONLY CERTAIN READS RUN TOGETHER (unit
    /// E5, `17-estimator.md` §2 "the loop"): of the stage reads the law
    /// allows now (`reads`, in statement order), the one the estimator finds
    /// cheapest ([`Estimator::cheapest`] over each read's walks from its
    /// driver; a tie to the lower number), and beside it every one that
    /// CANNOT BE WASTED (`settled`): a statement whose every neighbour is
    /// whole is read bound by all of them, so no later read can change what
    /// it is read from (it is never read again, rule 17) and its result is
    /// used whatever the others return.  Every other read waits for the
    /// next round, which is placed again from what this one found (law 5):
    /// one may then be bound by more whole neighbours, walked from a
    /// cheaper one, or not needed at all.
    fn cheapest_first(
        &self,
        reads: Vec<Read>,
        settled: &[bool],
        lines: &[(Value, ConditionOp)],
    ) -> Vec<Read> {
        let walks: Vec<Vec<Ask>> = reads
            .iter()
            .map(|read| match &read.driver {
                Driver::Walk { from, arms } => {
                    let (value, _, _) = Self::line_between(lines, *from, read.of);
                    arms.iter()
                        .map(|a| Ask::Walk {
                            from: *from,
                            line: value,
                            walk: a.walk,
                        })
                        .collect()
                }
                _ => vec![Ask::Own(read.of)],
            })
            .collect();
        let asks: Vec<&[Ask]> = walks.iter().map(Vec::as_slice).collect();
        let cheapest = self.est.cheapest(&asks);
        reads
            .into_iter()
            .zip(settled)
            .enumerate()
            .filter(|&(at, (_, &settled))| settled || Some(at) == cheapest)
            .map(|(_, (read, _))| read)
            .collect()
    }

    /// The line between neighbours `from` and `v`, and the end `from` is at.
    fn line_between(
        lines: &[(Value, ConditionOp)],
        from: Value,
        v: Value,
    ) -> (Value, ConditionOp, End) {
        lines
            .iter()
            .find_map(|(c, l)| {
                if l.parent == from && l.child == v {
                    Some((*c, l.clone(), End::Parent))
                } else if l.child == from && l.parent == v {
                    Some((*c, l.clone(), End::Child))
                } else {
                    None
                }
            })
            .expect("a neighbour is joined by a line")
    }

    /// The stage read of `v` bound by `by` (its whole neighbours, or those
    /// handed on, in number order): walked to from the one whose walk the
    /// estimator finds cheapest (unit E4, [`Estimator::cheapest`]; a tie to
    /// the lower number), the others bound as ids.  A read from a statement
    /// handed on is cut: its input is a lower bound.
    fn stage_read(&self, v: Value, by: &[Value], lines: &[(Value, ConditionOp)]) -> Read {
        let walks: Vec<Vec<Ask>> = by
            .iter()
            .map(|&w| {
                let (value, line, end) = Self::line_between(lines, w, v);
                self.arms(value, &line, end)
                    .iter()
                    .map(|a| Ask::Walk {
                        from: w,
                        line: value,
                        walk: a.walk,
                    })
                    .collect()
            })
            .collect();
        let asks: Vec<&[Ask]> = walks.iter().map(Vec::as_slice).collect();
        let (cheapest, weighed) = self.est.choose(&asks);
        let from = by[cheapest.expect("a stage is bound by a neighbour")];
        let (value, line, end) = Self::line_between(lines, from, v);
        let arms = self.arms(value, &line, end);
        let mode = if by.iter().any(|&w| self.handed(w)) {
            ReadMode::Cut
        } else {
            self.walk_mode(from, value, &arms)
        };
        let said = self.walk_said(from, value, &arms, v);
        Read {
            of: v,
            stage: Stage::Staged,
            driver: Driver::Walk { from, arms },
            bound: by
                .iter()
                .copied()
                .filter(|&w| w != from)
                .map(|value| Bound {
                    value,
                    fenced: true,
                })
                .collect(),
            tests: vec![(v, 1)],
            mode,
            said: Some(said),
            compared: compared(by.iter().copied(), weighed),
        }
    }

    /// THE NEXT RING of a core read in stages (unit G1b, rule 2 of
    /// [`StagedCore`]), when one can make its answer whole: nothing of the
    /// core handed on, a statement read and cut, and none cut with only
    /// whole neighbours.  Around the cut statement a ring was read around
    /// already (the one found cut), else the one whose ring is the cheapest
    /// read (unit E4; then the first written); the smallest k whose ring
    /// holds a statement the last ring around it did not.  `None` when there is no such ring,
    /// or when its placement is past the limits of one read (a larger one
    /// is too).
    fn ring(
        &self,
        tree: usize,
        members: &[Value],
        lines: &[(Value, ConditionOp)],
        pending: &[Value],
    ) -> Option<Ring> {
        if members.iter().any(|&v| self.handed(v)) {
            return None;
        }
        let cut: Vec<(Value, Option<&BTreeSet<Value>>)> = pending
            .iter()
            .filter_map(|&v| match self.counts.stages.get(&v) {
                Some(StageCount::Cut { ring, .. }) => Some((v, ring.as_ref())),
                _ => None,
            })
            .collect();
        // A cut statement whose every neighbour is whole was read bound by
        // all of them: no ring narrows it, and the answer is cut whatever
        // else is read.
        if cut.is_empty()
            || cut.iter().any(|&(v, _)| {
                neighbours_of(lines, v)
                    .into_iter()
                    .all(|w| self.bound_by_ids(w))
            })
        {
            return None;
        }
        // A ring read and found cut grows (the law's growth); else, of the
        // rings around each cut statement, the cheapest (unit E4,
        // [`Estimator::cheapest`] over each ring's read; a tie to the lower
        // number), of those within the limits of one read.
        if let Some(&(around, tried)) = cut.iter().find(|(_, ring)| ring.is_some()) {
            return self
                .ring_around(tree, lines, pending, around, tried)
                .map(|(ring, _)| ring);
        }
        let rings: Vec<(Ring, Vec<Ask>)> = cut
            .iter()
            .filter_map(|&(around, tried)| self.ring_around(tree, lines, pending, around, tried))
            .collect();
        let asks: Vec<&[Ask]> = rings.iter().map(|(_, a)| a.as_slice()).collect();
        let (cheapest, weighed) = self.est.choose(&asks);
        let at = cheapest?;
        let centres = compared(rings.iter().map(|(ring, _)| ring.around), weighed);
        rings.into_iter().nth(at).map(|(mut ring, _)| {
            ring.read.compared = centres;
            ring
        })
    }

    /// The next ring around cut statement `around` (`tried`: the pending
    /// statements of the largest ring read around it), and the asks of its
    /// read ([`Self::root_asks`] of its placement's root); `None` when no
    /// larger ring is left or its placement is past the limits of one read.
    fn ring_around(
        &self,
        tree: usize,
        lines: &[(Value, ConditionOp)],
        pending: &[Value],
        around: Value,
        tried: Option<&BTreeSet<Value>>,
    ) -> Option<(Ring, Vec<Ask>)> {
        // The pending statements by their distance from it, reached through
        // pending statements.
        let is_pending = |v: Value| pending.contains(&v);
        let mut distance: BTreeMap<Value, usize> = BTreeMap::from([(around, 0)]);
        let mut queue = VecDeque::from([around]);
        while let Some(x) = queue.pop_front() {
            for y in neighbours_of(lines, x) {
                if is_pending(y) && !distance.contains_key(&y) {
                    distance.insert(y, distance[&x] + 1);
                    queue.push_back(y);
                }
            }
        }
        let last: BTreeSet<Value> = tried.cloned().unwrap_or_else(|| BTreeSet::from([around]));
        let farthest = distance.values().copied().max().unwrap_or(0);
        let k =
            (1..=farthest).find(|&k| distance.iter().any(|(v, &d)| d <= k && !last.contains(v)))?;
        let statements: Vec<Value> = distance
            .iter()
            .filter(|(_, &d)| d <= k)
            .map(|(&v, _)| v)
            .collect();
        let bound: Vec<Value> = statements
            .iter()
            .flat_map(|&v| neighbours_of(lines, v))
            .filter(|w| !statements.contains(w) && !is_pending(*w))
            .collect::<BTreeSet<Value>>()
            .into_iter()
            .collect();
        let ring_lines: Vec<(Value, ConditionOp)> = lines
            .iter()
            .filter(|(_, l)| {
                let inside = |v: Value| statements.contains(&v) || bound.contains(&v);
                (statements.contains(&l.parent) || statements.contains(&l.child))
                    && inside(l.parent)
                    && inside(l.child)
            })
            .cloned()
            .collect();
        let mut sub_members: Vec<Value> = statements.iter().chain(&bound).copied().collect();
        sub_members.sort_unstable();
        // Placed as any core is, within the limits of one read: the request's
        // K and D decide only that the core is read in stages.
        let limits = Budgets {
            tests: super::budgets::TESTS,
            depth: super::budgets::DEPTH,
            ..*self.budgets
        };
        let mut sub = Placer::new(self.ir, self.counts, &limits);
        sub.core(tree, sub_members, ring_lines.clone());
        sub.check_budgets();
        if !sub.stops.is_empty() {
            return None;
        }
        let placed = sub.cores.pop().expect("the ring is placed");
        let (root, why) = (placed.root, placed.why);
        let asks = sub.root_asks(root, &ring_lines);
        let mode = if sub.reads.iter().any(|r| r.mode == ReadMode::Cut) {
            ReadMode::Cut
        } else if sub.reads.iter().all(|r| r.mode == ReadMode::Whole) {
            ReadMode::Whole
        } else {
            ReadMode::AtRunTime
        };
        // Its one line: from the root, each pending statement at its
        // distance from it.
        let mut depth: BTreeMap<Value, usize> = BTreeMap::from([(root, 0)]);
        let mut queue = VecDeque::from([root]);
        let mut first_line: Option<(Value, ConditionOp, End)> = None;
        while let Some(x) = queue.pop_front() {
            for (c, l) in &ring_lines {
                let (y, end) = if l.parent == x {
                    (l.child, End::Parent)
                } else if l.child == x {
                    (l.parent, End::Child)
                } else {
                    continue;
                };
                if depth.contains_key(&y) {
                    continue;
                }
                if x == root && first_line.is_none() {
                    first_line = Some((*c, l.clone(), end));
                }
                depth.insert(y, depth[&x] + 1);
                queue.push_back(y);
            }
        }
        let (driver, said) = match first_line {
            Some((c, l, end)) if bound.contains(&root) => {
                let arms = self.arms(c, &l, end);
                let reached = if end == End::Parent {
                    l.child
                } else {
                    l.parent
                };
                let said = self.walk_said(root, c, &arms, reached);
                (Driver::Walk { from: root, arms }, said)
            }
            _ => (Driver::Own, self.est.said(&[Ask::Own(root)], root)),
        };
        let read = Read {
            of: around,
            stage: Stage::Ring,
            driver,
            bound: bound
                .iter()
                .copied()
                .filter(|&w| w != root)
                .map(|value| Bound {
                    value,
                    fenced: true,
                })
                .collect(),
            tests: statements
                .iter()
                .copied()
                .filter(|&v| v != root)
                .map(|v| (v, depth[&v]))
                .collect(),
            mode,
            said: Some(said),
            compared: Vec::new(),
        };
        Some((
            Ring {
                around,
                k,
                statements,
                bound,
                lines: ring_lines.iter().map(|(c, _)| *c).collect(),
                root,
                why,
                read,
            },
            asks,
        ))
    }

    /// K and D, read by read.
    fn check_budgets(&mut self) {
        for (at, read) in self.reads.iter().enumerate() {
            let tests = read.tests.len() + read.bound.len();
            if tests > self.budgets.tests {
                self.stops.push(Stop::TooManyTests {
                    statement: self.about[at],
                    read: at,
                    tests,
                });
            }
            let depth = read.tests.iter().map(|(_, d)| *d).max().unwrap_or(0);
            if depth > self.budgets.depth {
                self.stops.push(Stop::TooDeep {
                    statement: self.about[at],
                    read: at,
                    depth,
                });
            }
        }
    }
}

/// The statements joined to `v` by one of `lines`, in order.
fn neighbours_of(lines: &[(Value, ConditionOp)], v: Value) -> Vec<Value> {
    let mut n: Vec<Value> = lines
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
        .collect();
    n.sort_unstable();
    n
}
