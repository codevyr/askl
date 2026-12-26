//! `compile_core`: THE EXECUTOR OF A CORE (unit A4).
//!
//! A core is an acyclic join; its meaning is the full reduction, every row
//! of every statement taking part in a match of the whole core (`2-algebra.md`
//! §5).  The core is read as the design compiles it: "as nested tests from the resolved end: one
//! statement; then the rest is read top-down from the survivors"
//! (`2-algebra.md` §5), from the root the plan chose
//! ([`crate::plan::place_reads`], unit A3).
//!
//! # What it does, per top-level statement
//!
//! Phase M and wave 0 of the probes run first.  Then:
//!
//! 1. The plan of the query is placed ([`crate::plan`]) from wave 0
//!    (`Counts::own`) and, for a core whose direction is in doubt, from the
//!    count reads made right after it ([`count_walks`], unit A4d:
//!    `Counts::walks`, which choose the core's root), and the cores of the
//!    tree are decided ([`TreePlan`], unit A4c).  Their own reads (phase
//!    R) are not made: what those said that a user sees, "matched no symbols", is said
//!    from wave 0 ([`own_words_matched`], `Command::own_read_notices`).  A
//!    statement with no wave-0 probe keeps its own read.
//! 2. For each core of two or more statements (every one: a core too big
//!    for one read is read in stages first, [`super::staged`]), ONE compiled read ([`index::db_diesel::CoreRead`],
//!    unit A4b), after the tree's own reads: from the
//!    root, the statements beyond are walked to outward (each walk keeping the pairs it found), their survivors kept inward
//!    (the nested tests), and each statement's rows read back out from the
//!    rows kept of its neighbour toward the root; every statement's rows
//!    come back tagged by the statement.  A statement the plan reads by
//!    itself (`Placement::Read`: its wave-0 probe resolved it, whole) is not
//!    walked to: its ids are bound and its line is a test, both ways.
//! 3. Each statement's kept rows are read back by id with their families
//!    ([`crate::verb::find_symbol_by_instance_id`]), concurrently, each scope binding a compiled neighbour by
//!    what the read kept of it ([`CompiledFacts::kept_of`]), and installed as
//!    its selection: the form the rest of the engine consumes (the families
//!    draw the answer's edges beyond the edge cap, and feed the optional
//!    statements).  The statement is FINAL: nothing after the read changes
//!    its rows.
//! 4. The lone label uses are given their rows ([`super::given::give_lone`]);
//!    the optional statements are read last, outward, each from the final
//!    rows of its neighbour toward its core ([`super::optional`], unit
//!    O1b).  Drawn
//!    statements, edges, notices and the response are produced by the code that
//!    exists.
//!
//! A `some` LEAF IS TESTED, NOT WALKED (unit A4f; [`Nodes::tested`]).  A
//! statement of a compiled core that starts by `some`, has nothing beyond
//! it in the core, is no label's definition, is not under `no`, and whose
//! neighbour toward the root (its parent) was read whole with its ids
//! bound, is tested per row of that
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
//! all the same.  A statement whose rows ran past the read cap (more than
//! `cap` symbols, or past the kept-rows budget) is cut, and so is every statement
//! read back out from it.  Each kept row is a true row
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
//! # A label use is given the rows its label holds (units C1, U4b, M3)
//!
//! A statement whose sources are label uses only stands for what its
//! labels hold (`DECISIONS.md` §4h: the instances their statements ended
//! with, a container whole, every instance of a marked statement's
//! symbols; with `symbol` on the use, every row of their symbols): it is
//! given those rows that pass its own words, right
//! after wave 0 and before the tree is placed ([`super::given`]), to the
//! probe cap: within it the plan counts them (whole: exact; a cut label:
//! more than what it gave) and the core's read binds them as the
//! statement's ids, as it binds a statement the placement reads by itself;
//! past it the statement's predicate in the core's read is its words AND
//! "a row the label holds", as a layer too large to give is read.
//! A cut label's rows are bound the same way, as a test of the statement's
//! rows, and every statement of the core is then cut ("at least N",
//! [`CompiledStatement::cut_label`]).
//!
//! # `all` is a source like any other (unit E2, after unit C2)
//!
//! A statement that reads the source `all` is placed as any statement
//! (`plan::place`): whole when its own read (its wave-0 probe) came back
//! whole, and then bound by its ids; cut, it is fused, and the core's read
//! walks to it from its neighbour, its filter conjunction (its one
//! predicate: `all` adds no test of its own) the test of the rows that walk
//! reaches.  Its rows are then what the read kept of it, cut as any walked
//! statement's are.  A lone `all` statement is its own read.
//!
//! # A core nothing starts is read within its budget (unit C4)
//!
//! A core no statement of which names a start (`all { some func }`, `all
//! where func { some func }`) is driven by the statement the plan chose
//! (`plan::place`, `RootWhy::Budgeted`): one with a test of its own, else
//! the one that reads `all`.  The driver is never given by ids, whatever its
//! probe resolved ([`Nodes::given`]): its candidates are its own rows, and
//! the core's one read spends at most `Budgets::all_rows` rows on them and
//! on each walk from them (`WalkBudgets`, every budget of the read set to
//! it), in place of the extent and target budgets (the owner: "500000 is
//! far too much I think even 5000 or 10000 is enough").  Past it the read is
//! cut: every statement of the core is a lower bound ("at least N"),
//! unordered, and every row kept is a row of the full reduction (the
//! argument of `index::db_diesel::read::compiled` holds for whichever root
//! the read starts from and whatever its walks' bounds).

//! # A materialised source gives its layer's rows (unit C3)
//!
//! A statement whose sources are materialised (`search(…)`, `loc(…)`,
//! `layer { … }`) has as its rows the rows of the layers its tree made for
//! it in phase M that pass its own words.  They are read right after wave
//! 0, before the tree is placed ([`super::given`]), to the probe cap: within
//! it they are given as a label use's rows are (counted exact, bound into
//! the core's read as ids); past it nothing is bound, and the statement's
//! predicate in the core's read is its filter conjunction and "in one of
//! these layers" ([`super::given::Layered`],
//! `index::db_diesel::InstanceLayerMixin`): the core's one read reads the
//! layer's rows by the layers' ids, as its root's own rows or as the test
//! of the rows a walk reaches, and a cut is a lower bound as for any
//! statement.  Its own read (phase R) is not made; its notices are said
//! from that read and from phase M ([`own_words_matched`]).
//!
//! # A union of sources gives the union of their rows (unit X2)
//!
//! A statement that joins label uses and materialised sources under one
//! `union` is given both operands' rows before the tree is placed, each read
//! by its own kind's read ([`super::given`]): the union of the ids when the
//! layers are within the probe cap (cut when a label is), else its words AND
//! (in these layers OR one of these label rows) as its predicate in the
//! core's read.  A union with `all` is `all`: the statement is read as one
//! that reads `all` (unit E2), its filter conjunction its predicate, or
//! drives a core nothing else starts (unit C4).
//!
//! # A core too big for one read is read in stages (unit G1a)
//!
//! A core about which the plan stops (`Stop`: past K tests or D levels in
//! one read) is read in stages from its whole statements first
//! ([`super::staged`]): each statement next to a whole one by itself, bound
//! by its whole neighbours, handed on as ids when whole and as a test when
//! cut; then the core is read once here, as placed when every statement is
//! whole or handed on.  A core of one statement needs no compiling: its own
//! read is its answer (a lone label use is given its rows by
//! [`super::given::give_lone`]).
//!
//! # A core says what survives below a statement walked to from its child (unit N2)
//!
//! A read whose root lies in the braces of a statement walks to it from its
//! child, and its candidates there are its rows that the statements below
//! keep, unnarrowed by anything outside its braces.  The read returns them
//! (`index::db_diesel::CoreBelow`) and [`record_below`] keeps them, whole,
//! by statement, for the notice of a slot passed over, which takes them in
//! place of walking down the statements below where the walk would end the
//! same way (`notices::rows_read_from_below`).  A statement walked to from
//! its parent has candidates its parent chose: nothing is kept of it, and
//! the notice walks as before.
//!
//! # Readings the design does not settle
//!
//! - A4's reading "phase R still runs" is replaced (unit A4c, above).  A
//!   `Truncation` warning of a compiled statement that kept its own read
//!   is still dropped: the compiled read says its own (the "at least N"
//!   notice).
//! - The notes of a neighbour that empties a statement ("matched symbols,
//!   but none of them relate to …", "`some …` found nothing that relates to
//!   …") are said for a compiled core of two
//!   statements from wave 0 and the read's empty, uncut rows (unit A5b), and
//!   for a core of any size from the facts the read returns when its root
//!   kept no row (unit A5c, [`emptiness_note`], which states the reading
//!   the notes are true under, OPEN (A5c)).
//! - OPEN (A4): every statement's rows are read to the request's read cap,
//!   its walks to the plan's budgets.  The read cap counts SYMBOLS
//!   (`DECISIONS.md` §4g, unit U2): a statement keeps the rows of at most
//!   `cap + 1` symbols, every row of each, within 10 × the cap in rows
//!   (`index::db_diesel::SymbolCap`, `KEPT_ROWS_PER_CAP`), and its rows are read back by id
//!   bounded by those ids alone (`ReadBound::by_ids`); "at least N" counts
//!   symbols.  Alternative: the budgets alone, which would let one statement
//!   draw up to 30,000 rows.
//! - OPEN (A4b): one walk serves the pass back out.  A4 walked a statement
//!   again from the rows kept of its neighbour (at most the read cap), with
//!   a fresh budget; the core's one read reads it back out from the pairs of
//!   the walk made from all the neighbour's candidates.  Whole answers are
//!   the same; where that walk was cut, the lower bound may be a different
//!   one (smaller where A4's second walk would have stayed within its
//!   budget).  Alternative: a second read per statement whose walk was cut,
//!   walking again from the kept rows; not done, since a cut walk already
//!   marks the whole core cut.
//! - A statement placed `Read` (whole by itself) is bound by the ids its
//!   probe resolved on its own words.
//! - The text of the "at least N" notice ([`at_least`]): the design gives
//!   "at least N" and nothing more.  A cut statement that kept no row says
//!   "none found in … within the read's limit; there may be some" (the
//!   owner's wording, 2026-12-04): "at least 0" counted what was not found.
//! - OPEN (A4): reads under the combined visibility, as the probes are;
//!   whether the persistent half of a compiled read can be shared across
//!   ephemeral chains is A5's measurement.

use super::*;
use crate::plan::estimate::{Ask, Estimator};
use crate::plan::place::Placement;
use crate::plan::{Arm, ConditionOp, Count, Counts, End, Ir, Placed, Source, Value, Walk};
use index::db_diesel::{
    CoreLine, CoreNode, CoreRead, CountedWalk, LeafTest, SideCount, WalkBudgets,
};
use std::collections::BTreeMap;

/// What the compiled cores of a request read and kept.
#[derive(Debug, Clone, Default)]
pub struct CompiledFacts {
    pub cores: Vec<CompiledCore>,
    /// The cores read in stages, in the order read (unit G1a,
    /// [`super::staged`]): what `askl explain` prints of their rounds.
    pub stagings: Vec<super::staged::Staging>,
    /// What the stages of a core too big for one read found of its
    /// statements, by identity (unit G1a): whole, read and cut, or handed
    /// on cut.  The plan counts them ([`crate::plan::build::counts_of`]) and
    /// the reads bind them ([`Nodes::given`], [`Nodes::cut_label`]).
    pub(crate) staged: HashMap<usize, super::staged::StagedRows>,
    /// How many stage reads the request issued (`Step::Stage`).
    pub(crate) stage_reads: usize,
    /// The statements of the compiled cores, by identity: final, given no
    /// rows from a label after their core's read ([`super::given::give_lone`]).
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
    /// The placement the engine made of each top-level statement, by its
    /// position, in the order the trees were placed: what
    /// [`crate::plan::place_reads`] gave right after the tree's wave 0 and
    /// count reads ([`TreePlan::decide`]).  The query is placed whole each
    /// time; the tree's own part of it is what the engine decided for that
    /// tree.  `askl explain` prints these and computes none of its own: a
    /// tree the execution failed before placing has none.
    pub placements: Vec<(usize, Placed)>,
    /// The label uses of the cores the compiler takes, by identity: the
    /// rows each was given before its tree was placed (unit C1,
    /// [`super::given::give_before_placement`]).
    pub(crate) given: HashMap<usize, super::given::Given>,
    /// The layers each statement with a materialised source made in phase
    /// M of its tree, by identity (unit C3): what its rows are read from,
    /// and what the reference evaluator reads a statement's layers by (unit
    /// L1).
    pub(crate) layers_made: HashMap<usize, Vec<i64>>,
    /// The materialised sources of the cores the compiler takes whose
    /// layers' rows were too many to give (unit C3): the core's read reads
    /// them by their layers ([`super::given::Layered`]).  Those within the
    /// probe cap are in [`Self::given`].
    pub(crate) layered: HashMap<usize, super::given::Layered>,
    /// The set statements of the request, by identity (unit ST1b): the
    /// source test each is given its rows by, whether it is cut, and what
    /// each of its steps combined ([`super::set_value`]).
    pub set_values: HashMap<usize, super::set_value::SetValue>,
    /// Whether a materialised source's layers hold rows that pass its own
    /// words, from the read that gave them (unit C3): what its own read
    /// would have said "matched no symbols" from.
    pub(crate) layer_matched: HashMap<usize, bool>,
    /// WHAT SURVIVES BELOW each statement a compiled read (a core's or a
    /// stage's) walked to from its child, by identity, whole (unit N2,
    /// [`Below`]): what the notice of a slot passed over takes in place of
    /// walking down the statements below ([`crate::statement::notices`]).
    pub(crate) below: HashMap<usize, Below>,
    /// The neighbour each optional statement was read from, both by
    /// identity ([`super::optional`]): its rows are bound by that neighbour
    /// alone, so through any other edge they are every row it can have
    /// (what the notices read, `notices::rows_not_read_through`).
    pub(crate) read_from: HashMap<usize, usize>,
    /// The optional statements, by identity, whose read from their
    /// neighbour ([`super::optional`], unit N5) kept no row, whole, from
    /// whole rows of that neighbour that are not empty, and passed no folded
    /// symbol over (its folded read whole and empty, or not made): nothing
    /// relates to that neighbour.  What is said of them is decided once the
    /// notices have run ([`super::optional::found_nothing_notes`]).
    pub(crate) found_nothing: HashSet<usize>,
    /// WHAT `no` LEFT OUT WITHOUT A KNOWN LINE (unit NO2), by the identity
    /// of the parent statement, summed over its reads
    /// ([`index::db_diesel::CoreUndecided`]): the rows undecided because a
    /// step of the `no` subtree ran past its budget, and those dropped only
    /// by a reference that states no role.  Read by nothing yet: the
    /// notices are unit NO3's.
    pub(crate) undecided: HashMap<usize, Undecided>,
    /// WHAT EACH `no` LINE FOUND OF ITS PARENT'S ROWS (unit NO3), by the
    /// identities of the parent and the `no` statement, summed over the
    /// reads ([`index::db_diesel::Tested`]): what the notices of what `no`
    /// did not test are said from (`notices::not_tested`).
    pub(crate) tested: HashMap<(usize, usize), NoCounts>,
    /// WHETHER A ROW REACHED EACH `no` LINE OF AN EMPTY CORE, by the
    /// identities of the parent and the `no` statement ([`spared_by_no`]):
    /// what sentence 6 of `notices::not_tested` and the notes of the core's
    /// other lines are decided from.
    pub(crate) spared: HashMap<(usize, usize), Spared>,
    /// The statements, by identity, whose layers' read stopped at its
    /// limit in phase M (a `search` past its `limit`): their source's value
    /// is a lower bound ([`CoreNode::cut_source`]).
    pub(crate) layers_cut: HashSet<usize>,
    /// THE READ THAT DEFINES EACH STATEMENT OF A COMPILED CORE (unit ST2,
    /// [`super::members`]): by statement, the core's read (an index into
    /// `core_reads`) and the statement's tag in it.  The membership test of
    /// a label is its statement's core read from the rows asked about.
    pub(crate) defining: HashMap<usize, (usize, Value)>,
    pub(crate) core_reads: Vec<CoreRead>,
}

/// What [`CompiledFacts::spared`] holds of one `no` line of an empty core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Spared {
    /// Some row passed every other test of the core: the core has a match
    /// with this `no` line not tested, so this line is what emptied it.
    pub(crate) passed: bool,
    /// The parent has another line to a child (a start, `some`, or the
    /// child it was found from): the sentence says "that passes its other
    /// tests".
    pub(crate) others: bool,
}

/// How many `no` lines of one empty core are checked by reading
/// ([`spared_by_no`]): at most this many extra reads per empty core, each
/// bounded by the core's own budgets.
pub(crate) const MOST_NO_CHECKS: usize = 3;

/// The `no` lines of the core's own statements (none under a `no`), each
/// `(the `no` statement, its parent)`, and the core's own statements.
fn core_no_lines(root: &CoreNode) -> (Vec<(Value, Value)>, Vec<Value>) {
    fn walk(node: &CoreNode, lines: &mut Vec<(Value, Value)>, own: &mut Vec<Value>) {
        own.push(node.tag);
        for line in &node.beyond {
            if line.negated {
                lines.push((line.node.tag, node.tag));
            } else {
                walk(&line.node, lines, own);
            }
        }
    }
    let (mut lines, mut own) = (Vec::new(), Vec::new());
    walk(root, &mut lines, &mut own);
    (lines, own)
}

/// Whether the statement tagged `tag` has a line to a child of its own in
/// the core (not a `no` line): read outward from it, or the line toward the
/// root, where the neighbour toward the root is its child.
fn has_child_line(root: &CoreNode, tag: Value) -> bool {
    root.beyond.iter().any(|line| {
        !line.negated
            && ((root.tag == tag && line.beyond_is_child)
                || (line.node.tag == tag && !line.beyond_is_child)
                || has_child_line(&line.node, tag))
    })
}

/// WHAT EMPTIED AN EMPTY CORE BESIDE `no` (the owner's law of 2026-12-24:
/// no notice may be a wrong sentence): for each `no` line of the core's own
/// statements, whether some row passed every other test of the core.  The
/// read's counts ([`NoCounts`]) are taken over the parent's own rows, which
/// a line read after the antijoin, or the line toward the root of a parent
/// given its rows, narrows only afterwards: they cannot tell.  So, where the
/// core has a statement besides the parent, the core is read again without
/// that line, for one survivor of its root ([`CoreRead::without_no_line`],
/// as unit M4's check): a match is a row that passed every other test.
/// Where the parent is the core's only statement, its counts tell: a row
/// asked, none kept.  A check that stops at a budget without a match proves
/// nothing and reads as no match.
async fn spared_by_no(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statements: &[Rc<Statement>],
    read: &CoreRead,
    number: usize,
) -> Result<(), pest::error::Error<Rule>> {
    let (no_lines, own) = core_no_lines(&read.root);
    for &(no, parent) in no_lines.iter().take(MOST_NO_CHECKS) {
        let key = (
            statement_key(&statements[parent - 1]),
            statement_key(&statements[no - 1]),
        );
        let passed = if own.len() == 1 {
            ctx.compiled
                .tested
                .get(&key)
                .is_some_and(|c| c.asked > 0 && c.kept == 0)
        } else {
            let statement = &statements[parent - 1];
            let issuer = Issuer {
                statement: Some(statement_key(statement)),
                step: Step::Spared(number),
            };
            issued_for(
                issuer,
                cfg.index
                    .core_has_match(&read.without_no_line(parent, no), &ctx.eph),
            )
            .await
            .map_err(|e| failed(statement, "check a compiled core without a `no` line", e))?
        };
        ctx.compiled.spared.insert(
            key,
            Spared {
                passed,
                others: has_child_line(&read.root, parent),
            },
        );
    }
    Ok(())
}

/// The counts of [`CompiledFacts::tested`] of one `no` line, in symbols of
/// its parent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct NoCounts {
    /// Asked: they start a line and pass the parent's other lines.
    pub(crate) asked: u64,
    /// Kept by the `no` line.
    pub(crate) kept: u64,
    /// Left out undecided: a step of the `no` subtree ran past its budget.
    pub(crate) by_budget: u64,
    /// Left out only by a reference that states no role (choice 4).
    pub(crate) by_unstated_role: u64,
    /// Left out with no line to a survivor of the `no` statement whose
    /// symbol has a body: what it relates to is only declared.
    pub(crate) by_unknown: u64,
}

/// Record what a read's antijoins found ([`CompiledFacts::undecided`],
/// [`CompiledFacts::tested`]).
pub(super) fn record_antijoins(
    ctx: &mut ExecutionContext,
    statements: &[Rc<Statement>],
    rows: &[index::db_diesel::CoreUndecided],
) {
    use index::db_diesel::Tested;
    for u in rows {
        let parent = statement_key(&statements[u.tag - 1]);
        let child = statement_key(&statements[u.child - 1]);
        let counts = ctx.compiled.tested.entry((parent, child)).or_default();
        match u.why {
            Tested::Asked => counts.asked += u.rows,
            Tested::Kept => counts.kept += u.rows,
            Tested::Budget => counts.by_budget += u.rows,
            Tested::Unstated => counts.by_unstated_role += u.rows,
            Tested::Unknown => counts.by_unknown += u.rows,
        }
        let undecided = ctx.compiled.undecided.entry(parent).or_default();
        match u.why {
            Tested::Budget => undecided.by_budget += u.rows,
            Tested::Unstated => undecided.by_unstated_role += u.rows,
            _ => {}
        }
    }
}

/// The counts of [`CompiledFacts::undecided`] of one statement.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Undecided {
    /// Rows dropped as undecided: a step of the `no` subtree ran past its
    /// budget (the read is cut).
    pub(crate) by_budget: u64,
    /// Rows dropped only by a reference that states no role, under a `no`
    /// child whose word asks roles (`DECISIONS.md` §4j choice 4).
    pub(crate) by_unstated_role: u64,
}

/// What a compiled read found below a statement it walked to from its child
/// (unit N2, [`index::db_diesel::CoreBelow`]): its rows that relate, along
/// the line to that child, to the child's rows in the read, which no
/// statement outside its braces narrowed.  Whole, to the read cap.
#[derive(Debug, Clone)]
pub(crate) struct Below {
    pub ids: Set<SymbolInstanceId, Whole>,
    /// The child it was walked to from, by identity.
    pub from: usize,
    /// The child's rows in the read (canonical), when known whole: the ids
    /// it was given, or what was below it there.
    pub from_rows: Option<Vec<SymbolInstanceId>>,
}

/// Record what `rows`, the rows of `read`, found below the statements it
/// walked to from their child ([`CompiledFacts::below`]): whole, the read
/// not cut by what it was bound by.  A statement it found cut there is
/// forgotten: what an earlier read found of it is not the latest word.
pub(super) fn record_below(
    ctx: &mut ExecutionContext,
    statements: &[Rc<Statement>],
    read: &CoreRead,
    rows: &index::db_diesel::CoreRows,
    cut_by_input: bool,
) {
    fn find(node: &CoreNode, tag: Value) -> Option<&CoreNode> {
        if node.tag == tag {
            return Some(node);
        }
        node.beyond.iter().find_map(|line| find(&line.node, tag))
    }
    let key = |v: Value| statement_key(&statements[v - 1]);
    for below in &rows.below {
        if below.cut || cut_by_input {
            ctx.compiled.below.remove(&key(below.tag));
            continue;
        }
        let from_rows = match find(&read.root, below.from).and_then(|n| n.given.as_ref()) {
            Some(given) => Some(index::db_diesel::canonical_ids(given.iter().copied())),
            None => rows
                .below
                .iter()
                .find(|b| b.tag == below.from && !b.cut)
                .map(|b| b.ids.ids().to_vec()),
        };
        ctx.compiled.below.insert(
            key(below.tag),
            Below {
                ids: below.ids.clone(),
                from: key(below.from),
                from_rows,
            },
        );
    }
}

/// What a compiled core's read kept of one statement.
#[derive(Debug, Clone)]
pub struct Kept {
    pub ids: Vec<SymbolInstanceId>,
    /// A lower bound: the statement is cut ([`CompiledStatement::lower_bound`]).
    pub lower_bound: bool,
    /// Of which only in rows (unit U2b): every symbol is here, some shown
    /// in part ([`index::db_diesel::CoreKept::not_every_instance_read`]).
    pub not_every_instance_read: bool,
}

impl CompiledFacts {
    /// Whether `statement` (by identity) was answered by a compiled core.
    pub fn is_final(&self, statement: usize) -> bool {
        self.finals.contains(&statement)
    }

    /// Whether `statement` was given its rows before its tree was placed,
    /// or, for a materialised source, had its layers' rows read then.
    pub fn given_before_placement(&self, statement: usize) -> bool {
        self.given.contains_key(&statement) || self.layered.contains_key(&statement)
    }

    /// Whether `statement` (by identity) takes its rows from its layers in a
    /// compiled core (unit C3), and whether they hold any that pass its
    /// words; `None` for every other statement.
    pub(crate) fn layer_matched(&self, statement: usize) -> Option<bool> {
        self.layer_matched.get(&statement).copied()
    }

    /// What a compiled core kept of `statement` (by identity), once its read
    /// has returned; `None` for every other statement.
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
    /// How many fact rows the read returned (unit A5c): none unless the
    /// root kept no row.
    pub fact_rows: usize,
    /// The line an empty core's note names, and its ends ([`emptiness_note`]).
    pub emptied: Option<Emptied>,
    /// The checks of the mark the note names (unit M4, [`mark_that_matches`]),
    /// in the order made: each statement checked, and whether the core
    /// matched with `symbol` written on it.  Empty unless the core said
    /// "none of them relate".
    pub marks: Vec<(Value, bool)>,
    /// THE PLAIN NOTE OF `emptied`, WHICH GIVES WAY TO A REASON (the owner,
    /// 2026-12-25, "Reason only"): the "`S` matched symbols, but none of
    /// them [also] relate to `N`" notes as they were said, with the
    /// statement at the child end of the line they name (its
    /// [`statement_key`]).  Where a notice says why that line kept nothing
    /// (`notices::EdgeNotices::reasoned`), the request says the reason and
    /// not these.  `None` where the note is another sentence (a `some` that
    /// found nothing, a statement only declared) or carries an offer (the
    /// mark that matches).
    pub plain_note: Option<(usize, Vec<Diagnostic>)>,
    /// How many rows each bounded step of its read walked (unit E8,
    /// [`index::db_diesel::CoreWalked`]).
    pub walked: Vec<index::db_diesel::CoreWalked>,
    /// What each grouped read of a line decided on the pair decided (unit
    /// PA2, [`index::db_diesel::CorePairs`]), by the statement walked to.
    pub pairs: Vec<index::db_diesel::CorePairs>,
    /// The antijoins the read tested (unit NO2), in the order read: each
    /// `(the `no` statement, its parent, whether the `no` statement was
    /// read whole by itself)`.
    pub antijoins: Vec<(Value, Value, bool)>,
}

/// What the core's read kept of one statement, and how it reached it.
#[derive(Debug, Clone)]
pub struct CompiledStatement {
    /// Its ids were given by a whole stage of a core read in stages (unit
    /// G1a), bound as a statement read whole is.
    pub staged: bool,
    /// The rows a cut stage kept of it, handed on cut (unit G1a): bound as a
    /// test of its rows, as a cut label's are, and every statement of the
    /// core is cut.
    pub cut_staged: bool,
    pub statement: Value,
    /// The neighbour toward the root it was read back out from; `None` for
    /// the root.
    pub from: Option<Value>,
    /// The line between them.
    pub along: Option<Value>,
    /// The statement's own rows were given (whole, by id), not walked to.
    pub given: bool,
    /// A label use given the rows of a CUT label (unit C1): they were bound
    /// as a test of its rows, and every statement of the core is cut.
    pub cut_label: bool,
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

/// The plan the compiled cores of a query are read from.
pub(super) struct Plan {
    pub(super) ir: Ir,
    pub(super) placed: Placed,
    pub(super) counts: Counts,
}

impl Plan {
    /// The query's plan, placed from the probes the execution made; the
    /// one each tree is decided from is kept for `askl explain`
    /// ([`CompiledFacts::placements`]).  `statements` in pre-order, the root
    /// left out.
    pub(super) fn of(
        statements: &[Rc<Statement>],
        root: &Statement,
        ctx: &ExecutionContext,
    ) -> Self {
        let root_key = root as *const Statement as usize;
        let (ir, numbers) = crate::plan::build::of_statements_under(statements, root_key);
        let counts = crate::plan::build::counts_of(&numbers, &ir, ctx);
        let placed = crate::plan::place_reads(&ir, &counts, &ctx.budgets);
        Plan { ir, placed, counts }
    }
}

/// What the compiler does with the cores of one top-level statement: the
/// cores of two or more statements it reads, every one of them: in one read,
/// or in stages when one read would stop (unit G1a).  Decided
/// once per tree, right after wave 0 of the tree's probes (unit A4c): the
/// plan reads wave 0 alone ([`crate::plan::build::counts_of`]), so the
/// decision is the same one later, and what the compiled read replaces
/// (phase R) is not paid for these statements.
pub(super) struct TreePlan {
    pub(super) plan: Plan,
    tree: usize,
    cores: Vec<crate::plan::place::CorePlan>,
    /// The statements of the tree under `no` (a `no` statement and its
    /// subtree, `Ir::under_no`): never read by themselves, nor placed as a
    /// core (`plan::place`).  Each is read inside the read of its parent's
    /// statement, as the test of an antijoin ([`Nodes::node`]).
    negated: Vec<Value>,
}

impl TreePlan {
    /// Decide for top-level statement `tree` (by position).  `given`: the
    /// label uses given their rows before the tree was placed (unit C1).
    pub(super) fn decide(
        plan: Plan,
        statements: &[Rc<Statement>],
        tree: usize,
        given: &HashMap<usize, super::given::Given>,
        layered: &HashMap<usize, super::given::Layered>,
    ) -> Self {
        // A core whose statement has a `no` child is read by the compiler
        // even when it is one statement: the antijoin is part of its read, so
        // its read cap counts what survives it.  What `no` starts is placed
        // as no core (`plan::place`): it is the test of its parent's read.
        let cores: Vec<crate::plan::place::CorePlan> = plan
            .placed
            .cores
            .iter()
            .filter(|c| c.tree == tree)
            .filter(|c| {
                c.statements.len() > 1 || c.statements.iter().any(|&v| has_antijoin(&plan.ir, v))
            })
            .cloned()
            .collect();
        let negated: Vec<Value> = plan
            .ir
            .statements()
            .filter(|(v, s)| s.tree == tree && plan.ir.under_no(*v))
            .map(|(v, _)| v)
            .collect();
        debug_assert!(
            cores.iter().all(|c| every_source_is_taken(
                &plan,
                &c.statements,
                statements,
                given,
                layered
            )),
            "a source of a core was not given its rows"
        );
        TreePlan {
            plan,
            tree,
            cores,
            negated,
        }
    }

    /// Whether the core of `statements` is read in stages: its one read
    /// stops (unit G1a).
    fn staged(&self, core: &crate::plan::place::CorePlan) -> bool {
        self.plan
            .placed
            .staged
            .iter()
            .any(|s| s.statements == core.statements)
    }

    /// The statements (by identity) of the cores the compiler takes, those
    /// under `no` included: their read is their parent's.
    pub(super) fn compiled(&self, statements: &[Rc<Statement>]) -> HashSet<usize> {
        self.cores
            .iter()
            .flat_map(|c| c.statements.iter())
            .chain(&self.negated)
            .map(|&v| statement_key(&statements[v - 1]))
            .collect()
    }
}

/// THE COUNT READS THAT CHOOSE A COMPILED CORE'S ROOT (units A4d, A4e, E4),
/// made for top-level statement `tree` after its wave 0, before its plan is
/// placed.  WHAT IS COUNTED, AND HOW FAR, IS THE
/// ESTIMATOR'S ([`Estimator::to_measure`], unit E4) over each core's
/// alternative roots ([`crate::plan::place::root_choices`]): where they
/// differ in walks not measured, the cheapest alternative's walks to their
/// budgets until one alternative is measured within them, then a later
/// one's next walk only as far as it could still be cheaper (A4e's bound,
/// without a factor).  The engine loops: count what is named (a batch
/// concurrently, as asked), feed it back, ask again, until nothing is
/// named.  Each count is seeded by the ids the statement was read whole to
/// ([`SideCount::of_ids`]); a walk whose seed has no ids in hand is not
/// counted, and nothing named that cannot be counted is asked twice.
///
/// Measured on the kernel (A4d, warm, third run, as the engine waited):
/// `mod("amdgpu") { { "spinlock_t" } }`, the references to `spinlock_t`
/// (5,001) and what holds it: 2.5 and 1.7 ms;
/// `dir("/linux/mm") { some func { "kfree" } }`, the references to `kfree`
/// past 30,000 (6 ms), then the directory's two walks (21 and 29 ms):
/// read from the directory.
/// OPEN (A4d): where the first alternative's walk is past its budget and the
/// next one's is too (`mod("amdgpu") { unnest func { "kfree" } }`: the
/// module's references past 500,000), that count reads its whole budget
/// (100 ms, beside 67 ms for what the module holds) to learn that the root
/// stays: no alternative is measured within its budgets before it.
pub(super) async fn count_walks(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statements: &[Rc<Statement>],
    root: &Statement,
    tree: usize,
) -> Result<(), pest::error::Error<Rule>> {
    let plan = Plan::of(statements, root, ctx);
    let taken: Vec<Vec<Value>> = TreePlan::decide(
        Plan::of(statements, root, ctx),
        statements,
        tree,
        &ctx.compiled.given,
        &ctx.compiled.layered,
    )
    .cores
    .iter()
    .filter(|c| {
        !plan
            .placed
            .staged
            .iter()
            .any(|s| s.statements == c.statements)
    })
    .map(|c| c.statements.clone())
    .collect();
    loop {
        let plan = Plan::of(statements, root, ctx);
        let est = Estimator::new(&plan.ir, &plan.counts, &ctx.budgets, None);
        let condition = |line: Value| match plan.ir.get(line) {
            Some(crate::plan::Op::Condition(c)) => c.clone(),
            _ => unreachable!("a walk is along a line"),
        };
        // A count is kept by the identity of the child statement of its line.
        let key =
            |line: Value, walk: Walk| (statement_key(&statements[condition(line).child - 1]), walk);
        let mut asked: Vec<((usize, Walk), SideCount, usize)> = Vec::new();
        // The first core with something to count that can be counted.
        for choice in crate::plan::place::root_choices(&plan.ir, &plan.counts, &ctx.budgets) {
            if choice.tree != tree || !taken.contains(&choice.statements) {
                continue;
            }
            let alternatives: Vec<&[Ask]> = choice
                .alternatives
                .iter()
                .map(|(_, a)| a.as_slice())
                .collect();
            for (ask, bound) in est.to_measure(&alternatives) {
                let Ask::Walk { from, line, walk } = ask else {
                    continue;
                };
                let at = key(line, walk);
                // Counted as far already: asked again it would say the same.
                match ctx.compiled.walk_counts.get(&at) {
                    Some(Count::Exact(_)) => continue,
                    Some(Count::MoreThan(m)) if *m >= bound => continue,
                    _ => {}
                }
                let seed = statement_key(&statements[from - 1]);
                let Some(ids) = resolved_ids(ctx, seed) else {
                    continue;
                };
                let refs = || condition(line).edge.refs().expect("a reference walk");
                let counted = match (walk.from, walk.arm) {
                    (End::Child, Arm::References) => CountedWalk::ReferencesTo(refs()),
                    (End::Parent, Arm::References) => CountedWalk::ReferencesIn(refs()),
                    (End::Parent, Arm::Containment) => CountedWalk::HeldBy,
                    // From a child that says `symbol`, every instance of
                    // its symbols (`DECISIONS.md` §4h); else its rows.
                    (End::Child, Arm::Containment)
                        if statements[condition(line).child - 1].stands_for_symbols() =>
                    {
                        CountedWalk::HoldingSymbols
                    }
                    (End::Child, Arm::Containment) => CountedWalk::Holding,
                };
                asked.push((at, SideCount::of_ids(ids, counted, bound), seed));
            }
            if !asked.is_empty() {
                break;
            }
        }
        if asked.is_empty() {
            return Ok(());
        }
        let mut issuers = Vec::with_capacity(asked.len());
        for (_, _, seed) in &asked {
            issuers.push(Issuer {
                statement: Some(*seed),
                step: Step::Count(ctx.compiled.counts_made),
            });
            ctx.compiled.counts_made += 1;
        }
        let eph = ctx.eph.clone();
        let futs = asked
            .iter()
            .zip(&issuers)
            .map(|((_, side, _), issuer)| issued_for(*issuer, cfg.index.count_side(side, &eph)));
        let answers = futures::future::join_all(futs).await;
        for ((at, _, seed), answer) in asked.iter().zip(answers) {
            let count = answer.map_err(|e| {
                let statement = statements
                    .iter()
                    .find(|s| statement_key(s) == *seed)
                    .expect("a seed is a statement");
                failed(statement, "count a walk", e)
            })?;
            ctx.compiled.walk_counts.insert(*at, Count::from(count));
        }
    }
}

/// The ids a statement was read whole to by itself: what its probe resolved
/// it to, or, for a label use, the rows its labels gave it when none of
/// them was cut (unit C1).
fn resolved_ids(ctx: &ExecutionContext, statement: usize) -> Option<Vec<SymbolInstanceId>> {
    match ctx.compiled.given.get(&statement) {
        Some(given) => (!given.cut).then(|| given.ids.clone()),
        None => ctx.probes.resolved(statement).map(|ids| ids.ids().to_vec()),
    }
}

/// EVERY SOURCE OF A CORE IS TAKEN.  A statement with no source is one
/// predicate
/// (`reference_answer::layer_cores::a_layer_is_made_by_a_source_and_every_statement_without_one_is_one_predicate`),
/// and every source is taken: a label use, a materialised source and a union
/// of the two are given their rows before the tree is placed (units C1, C3,
/// X2; `given`, `layered`), and a statement that reads `all`, alone or under
/// `union`, is read with its words as its predicate, by its ids when whole,
/// walked to when cut (unit E2), or as the root of a core nothing else
/// starts (unit C4)
/// (`reference_answer::layer_cores::every_statement_with_sources_is_taken`).
/// And a core one read cannot take is read in stages (unit G1a).
fn every_source_is_taken(
    plan: &Plan,
    members: &[Value],
    statements: &[Rc<Statement>],
    given: &HashMap<usize, super::given::Given>,
    layered: &HashMap<usize, super::given::Layered>,
) -> bool {
    members.iter().all(|&v| {
        let key = statement_key(&statements[v - 1]);
        plan.ir.statement(v).is_none_or(|op| op.operands.is_empty())
            || reads_all(plan, v)
            || given.contains_key(&key)
            || layered.contains_key(&key)
    })
}

/// Whether statement `v` reads the source `all`, alone or under `union`
/// with other sources: a union with `all` is `all` (unit X2).
fn reads_all(plan: &Plan, v: Value) -> bool {
    plan.ir.statement(v).is_some_and(|s| {
        s.operands
            .iter()
            .filter_map(|&o| plan.ir.operand(o))
            .any(|o| o.source == Source::All)
    })
}

/// The lines of a core, each `(value, condition)`.
pub(super) fn lines_of(plan: &Plan, conditions: &[Value]) -> Vec<(Value, ConditionOp)> {
    conditions
        .iter()
        .filter_map(|&c| match plan.ir.get(c) {
            Some(crate::plan::Op::Condition(op)) => Some((c, op.clone())),
            _ => None,
        })
        .collect()
}

/// Whether statement `v` has a `no` child: the parent of an antijoin.
pub(super) fn has_antijoin(ir: &Ir, v: Value) -> bool {
    ir.antijoins().any(|(_, a)| a.parent == v)
}

/// THE LINES A READ FOLLOWS INTO `no` (`DECISIONS.md` §4j, unit NO2): every
/// antijoin of the plan, and every line between two statements under `no`
/// (`Ir::under_no`).  A `no` statement's component is read only inside the
/// read of its parent ([`Nodes::node`]), so the lines of every such
/// component are given to every read; a read follows only those it reaches
/// through an antijoin.
pub(super) fn negated_lines(plan: &Plan) -> (Vec<(Value, ConditionOp)>, Vec<(Value, ConditionOp)>) {
    let antijoins: Vec<(Value, ConditionOp)> =
        plan.ir.antijoins().map(|(v, a)| (v, a.clone())).collect();
    let lines = plan
        .ir
        .conditions()
        .filter(|(_, c)| plan.ir.under_no(c.child))
        .map(|(v, c)| (v, c.clone()))
        .collect();
    (antijoins, lines)
}

/// The antijoins of a read, in the order read: `(the `no` statement, its
/// parent, whether the `no` statement was read whole by itself)`.
pub(super) fn antijoins_of(root: &CoreNode) -> Vec<(Value, Value, bool)> {
    fn walk(node: &CoreNode, out: &mut Vec<(Value, Value, bool)>) {
        for line in &node.beyond {
            if line.negated {
                out.push((line.node.tag, node.tag, line.node.given.is_some()));
            }
            walk(&line.node, out);
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

/// The tags of `root`'s read that are statements of a tree other than
/// `owner`'s (unit ST2): the statements of a label read in place of its use
/// under `no` ([`super::members::graft`]).
pub(super) fn foreign_tags(
    statements: &[Rc<Statement>],
    root: &CoreNode,
    owner: &Statement,
) -> HashSet<Value> {
    fn top(statement: &Statement) -> *const Statement {
        let mut at: *const Statement = statement;
        let mut parent = statement.written_parent();
        while let Some(p) = parent {
            at = Rc::as_ptr(&p);
            parent = p.written_parent();
        }
        at
    }
    fn walk(node: &CoreNode, out: &mut Vec<Value>) {
        out.push(node.tag);
        for line in &node.beyond {
            walk(&line.node, out);
        }
    }
    let mut tags = Vec::new();
    walk(root, &mut tags);
    let own = top(owner);
    tags.into_iter()
        .filter(|&t| top(&statements[t - 1]) != own)
        .collect()
}

/// `rows` without what it says of the `foreign` statements.
pub(super) fn drop_foreign(rows: &mut index::db_diesel::CoreRows, foreign: &HashSet<Value>) {
    if foreign.is_empty() {
        return;
    }
    rows.kept.retain(|k| !foreign.contains(&k.tag));
    rows.below
        .retain(|b| !foreign.contains(&b.tag) && !foreign.contains(&b.from));
    rows.walked.retain(|w| !foreign.contains(&w.tag));
    rows.undecided
        .retain(|u| !foreign.contains(&u.tag) && !foreign.contains(&u.child));
}

/// The statements a read reaches through an antijoin (a `no` statement and
/// its subtree), in the order of the read.
pub(super) fn tested_under_no(root: &CoreNode) -> Vec<Value> {
    fn all(node: &CoreNode, out: &mut Vec<Value>) {
        out.push(node.tag);
        for line in &node.beyond {
            all(&line.node, out);
        }
    }
    fn walk(node: &CoreNode, out: &mut Vec<Value>) {
        for line in &node.beyond {
            if line.negated {
                all(&line.node, out);
            } else {
                walk(&line.node, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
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

/// The statements of a core as nodes of its compiled read, from the root;
/// or of a stage's read, the lines of that stage alone (unit G1a).
pub(super) struct Nodes<'a> {
    pub(super) plan: &'a Plan,
    /// The driver of a core nothing starts (unit C4), if this is one.
    pub(super) budgeted: Option<Value>,
    pub(super) statements: &'a [Rc<Statement>],
    pub(super) lines: &'a [(Value, ConditionOp)],
    /// The antijoins the read follows (`no`, [`negated_lines`]); the lines
    /// of the components they lead to are among `lines`.  None in a stage's
    /// read: what a stage hands on is narrowed by the core's own read.
    pub(super) antijoins: &'a [(Value, ConditionOp)],
    pub(super) ctx: &'a ExecutionContext,
}

impl Nodes<'_> {
    /// The ids `v` was read whole by itself to, when the plan reads it by
    /// itself and its probe resolved it; for a label use, the rows its
    /// labels gave it when none was cut (unit C1: a whole value, read by
    /// itself, `stage=before`).
    pub(super) fn given(&self, v: Value) -> Option<Vec<SymbolInstanceId>> {
        self.given_how(v).map(|(ids, _)| ids)
    }

    /// [`Self::given`], and whether the ids are EVERY ROW OF THE
    /// STATEMENT'S WORDS (unit P1, [`CoreNode::by_words`]): its own probe
    /// resolved it (at most the cap in symbols, every row of them read),
    /// and its node's predicate is that probe's (`one_predicate` is the
    /// probe when there is one; a label use, a layer and a statement that
    /// reads `all` are read by other predicates, a stage by the rows it
    /// kept).
    fn given_how(&self, v: Value) -> Option<(Vec<SymbolInstanceId>, bool)> {
        let key = statement_key(&self.statements[v - 1]);
        if let Some(given) = self.ctx.compiled.given.get(&key) {
            return (!given.cut).then(|| (given.ids.clone(), false));
        }
        // A whole stage of a core read in stages (unit G1a) gave its ids.
        if let Some(staged) = self.ctx.compiled.staged.get(&key) {
            if staged.how == super::staged::StagedHow::Whole {
                return Some((staged.ids.clone(), false));
            }
        }
        // A statement under `no` is fused into its parent's read
        // (`plan::place`), and is given there as any statement its probe
        // read whole.
        if !matches!(self.plan.placed.placement.get(&v), Some(Placement::Read(_)))
            && !self.plan.ir.under_no(v)
        {
            return None;
        }
        // The driver of a core nothing starts (unit C4) is read by its own
        // rows to that core's budget, whatever its probe resolved.
        if self.budgeted == Some(v) {
            return None;
        }
        let by_words = !self.ctx.compiled.layered.contains_key(&key) && !reads_all(self.plan, v);
        self.ctx
            .probes
            .resolved(key)
            .map(|ids| (ids.ids().to_vec(), by_words))
    }

    /// The rows a CUT label gave `v` (unit C1): bound into the read as a
    /// test of `v`'s rows, a lower bound of them; what the core keeps is cut.
    pub(super) fn cut_label(&self, v: Value) -> Option<Vec<SymbolInstanceId>> {
        let key = statement_key(&self.statements[v - 1]);
        let label = self
            .ctx
            .compiled
            .given
            .get(&key)
            .filter(|given| given.cut)
            .map(|given| given.ids.clone());
        // A stage handed on cut (unit G1a): its kept rows, bound the same
        // way.
        label.or_else(|| {
            self.ctx
                .compiled
                .staged
                .get(&key)
                .filter(|staged| staged.how == super::staged::StagedHow::Handed)
                .map(|staged| staged.ids.clone())
        })
    }

    /// Whether what a read of these nodes keeps is cut by what it is bound
    /// by, whatever its walks: a cut label, a cut stage handed on, or a
    /// layer read with a cut label (units C1, X2, G1a), at one of `members`.
    pub(super) fn cut_by_input(&self, members: &[Value]) -> bool {
        members.iter().any(|&v| {
            self.cut_label(v).is_some()
                || self
                    .ctx
                    .compiled
                    .layered
                    .get(&statement_key(&self.statements[v - 1]))
                    .is_some_and(|l| l.cut)
        })
    }

    /// THE RULE OF UNIT A4f: the line from `near` to `y` is tested per row
    /// of `near`, not walked, when `y` starts by `some`, has nothing beyond
    /// it in the core, is no label's definition (the only statement a later
    /// one reads), is not under `no`, and its neighbour toward the root,
    /// `near`, is its parent and was read whole with its ids bound.  The
    /// bounds: `Budgets::per_row_prefix` of `near`'s rows, and the extent
    /// budget for the whole test.  A statement under `no` stays off this
    /// path (unit NO2): a row the test leaves undecided is dropped, which
    /// under an odd number of `no` would keep a parent; the antijoin's own
    /// undecided rows are those of its walks ([`index::db_diesel::CoreUndecided`]).
    fn tested(&self, near: Value, y: Value, line: &ConditionOp) -> Option<LeafTest> {
        let statement = &self.statements[y - 1];
        let leaf = self
            .lines
            .iter()
            .filter(|(_, l)| l.parent == y || l.child == y)
            .count()
            == 1;
        // A statement whose rows are bound (a stage gave them, unit G1a) is
        // a test both ways, never streamed.
        let fires = line.parent == near
            && matches!(statement.kind(), ChildKind::Some)
            && !statement.is_under_no()
            && leaf
            && statement.command().get_labels().is_empty()
            && self.given(y).is_none()
            && self.cut_label(y).is_none();
        if !fires {
            return None;
        }
        let ids = self.given(near)?;
        Some(LeafTest {
            per_row: self.ctx.budgets.per_row_prefix(ids.len()),
            total: self.ctx.budgets.extent_walk,
        })
    }

    pub(super) fn node(&self, v: Value, from: Option<Value>) -> CoreNode {
        // A line decided on the pair (units PA2, TT1): its expression, for
        // the grouped read, of the reference table or of both tables.
        let group = |line: &crate::plan::ConditionOp| {
            line.pair.as_ref().map(|pair| pair.normal_form().clone())
        };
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
                negated: false,
                pair: group(line),
            });
        }
        // The antijoins from it (`no`), after its own lines: its `no`
        // children, each with its subtree, read as a test of its rows.
        for (_, line) in self.antijoins.iter().filter(|(_, a)| a.parent == v) {
            beyond.push(CoreLine {
                edge: line.edge,
                beyond_is_child: true,
                node: self.node(line.child, Some(v)),
                tested: None,
                negated: true,
                pair: group(line),
            });
        }
        // A source's statement is read by the rows it was given (a label
        // use's, or a layer's within the probe cap: its own words are in
        // them); the predicate is its filter, which those rows pass.  A
        // layer too large to give is read by its layers (unit C3).
        // A statement that reads `all` (alone or under `union`: a union with
        // `all` is `all`, unit X2) is its filter conjunction: `all` adds no
        // test of its own.
        let key = statement_key(statement);
        let predicate = if let Some(layered) = self.ctx.compiled.layered.get(&key) {
            layered.predicate.clone()
        } else if self.ctx.compiled.given.contains_key(&key) || reads_all(self.plan, v) {
            statement.predicate().conjunction().clone()
        } else {
            statement
                .predicate()
                .one_predicate()
                .expect("a statement with no source is one predicate (`a_layer_is_made_by_a_source_and_every_statement_without_one_is_one_predicate`)")
                .clone()
        };
        // A CUT LABEL USE UNDER AN ODD NUMBER OF `no` IS READ AS ITS LABEL'S
        // STATEMENT (unit ST2, [`super::members::graft`]): absence from a
        // lower bound is unknown there, so each row the parent's line
        // reaches is asked of the statement that defines the label, inside
        // this read, as a value ([`CoreNode::value`]).  Where the graft has
        // no read, the use stays a cut source (unit NO5).
        let cut_label_use = self
            .ctx
            .compiled
            .given
            .get(&key)
            .is_some_and(|given| given.cut)
            || self.ctx.compiled.layered.get(&key).is_some_and(|l| l.cut);
        // A use with braces of its own is not: its braces are asked under
        // `no` by the rule for braces there, the label's statement as a
        // value, and one read cannot hold both of a row.
        if cut_label_use && beyond.is_empty() && super::set_value::odd_under_no(statement) {
            if let Some(mut root) = super::members::graft(self.ctx, statement) {
                root.tag = v;
                root.value = true;
                return root;
            }
        }
        let given = self.given_how(v);
        CoreNode {
            tag: v,
            predicate,
            unfolded_only: !statement.names_a_start()
                && statement.listing_mode() != TraversalMode::Unnest,
            by_words: given.as_ref().is_some_and(|(_, by_words)| *by_words),
            given: given.map(|(ids, _)| ids).or_else(|| self.cut_label(v)),
            // No statement in its braces (in the core or not): what it keeps
            // is what the line to its parent reaches (unit W1).  A `no`
            // child is a test, not a child it keeps rows by.
            childless: statement
                .children()
                .all(|c| c.is_context_line() || matches!(c.kind(), ChildKind::No)),
            // It stands for symbols, not instances (`DECISIONS.md` §4h).
            by_symbol: statement.stands_for_symbols(),
            // Its source held a lower bound: what `no` reads of it is not
            // every row (the read's antijoin, `Steps::antijoin`).
            cut_source: self.cut_by_input(&[v]) || self.ctx.compiled.layers_cut.contains(&key),
            value: false,
            beyond,
        }
    }
}

/// What the statement's own read (phase R) would have found of its own
/// words, as far as its no-match notices need it: whether they match
/// anything, from its wave-0 probe.  That probe reads the predicate the own
/// read reads (`StatementPredicate::probe` is `fused` when it exists: every
/// selector fusable, the statement anchored), so the probe resolving to no
/// row is the own read finding none, and a probe resolved to rows or capped
/// is the own read finding some.  `None` when the statement had no wave-0
/// probe: its own read is then made.
///
/// A materialised source of a compiled core (unit C3) has no wave-0 probe:
/// what its own read would have found is what the read of its layers'
/// rows before placement found ([`super::given`], `layer_matched`).
pub(super) fn own_words_matched(ctx: &ExecutionContext, statement: &Rc<Statement>) -> Option<bool> {
    let key = statement_key(statement);
    if let Some(matched) = ctx.compiled.layer_matched(key) {
        return Some(matched);
    }
    ctx.probes
        .activations()
        .iter()
        .find(|a| a.statement == key)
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
    // A layer too large to give holds rows that pass its words (unit C3).
    if ctx.compiled.layered.contains_key(&statement_key(statement)) {
        return OwnWords::Matched;
    }
    // A label use's (or a layer's) words matched what it was given (units
    // C1, C3).
    if let Some(given) = ctx.compiled.given.get(&statement_key(statement)) {
        return if given.ids.is_empty() {
            OwnWords::Nothing
        } else {
            OwnWords::Matched
        };
    }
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

/// The line an empty core's note names (unit A5c): the statement it is
/// said on, the neighbour it names, the line between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Emptied {
    pub receiver: Value,
    pub neighbour: Value,
    pub along: Value,
}

/// THE NOTE OF AN EMPTY CORE (units A5b, A5c): what is said when a
/// neighbour empties a statement of a compiled core.  At most one note per
/// core: the line it names and the notes said on its receiver (one per
/// selector of a "none of them" receiver).
///
/// THE READING THE NOTES ARE TRUE UNDER (OPEN (A5c)).  "`S` matched symbols,
/// but none of them [also] relate to `N`", said along the line between `S`
/// and `N`: `S`'s words match rows, `N` AS THE REST OF THE QUERY BEYOND IT
/// (AWAY FROM `S`) NARROWS IT has rows, and no row `S`'s words match relates
/// along the line to one of those.  "Also" (`N` is `S`'s child, which
/// narrows it together with its siblings) only weakens the claim, so a note
/// true without it is true with it.  "`some S` found nothing that relates to
/// `P`, so `P` is left out" (`S` a `some` statement with no words of its
/// own, `P` its parent): nothing of `S`'s kind relates to `P` as the rest
/// beyond `P` narrows it, and the core is empty, so `P` keeps no row.  The
/// alternative reading (OPEN (A5c)): "them" is `S`'s rows as the rest of the
/// query on `S`'s side narrows them; under it every note said here is true
/// as well (its rows are a subset), and some notes that are false under
/// this one are true (`all_tests::non_existent_child_warning`).
///
/// WHAT IS KNOWN.  Wave 0 (or the own read of a statement without a probe)
/// says what each statement's words match ([`own_words`]); the read kept no
/// row of any statement and was not cut; and, because its root kept no row,
/// the read returned its facts ([`index::db_diesel::CoreFacts`]): for every
/// statement `x` with a line beyond it, whether its candidates `cand(x)` and
/// its survivors `surv(x)` are empty, and per line whether that line's test
/// alone, and the other lines' tests together, leave a candidate.  From the
/// read's own construction, with `p` the neighbour of `v` toward the root
/// and `R_p` = `p` as the rest beyond it (away from `v`) narrows it, `H_v` =
/// `v`'s rows with a match of the part of the core beyond `v`:
///
/// - `surv(v)` = `cand(v)` ∩ `H_v`, and a candidate of `p` passes the line's
///   test exactly when it relates to a row of `H_v` (the walk kept every
///   pair it found, a given statement's survivors are `H_v`).
/// - `R_p` ⊆ `cand(p)`.  `R_p` = `cand(p)` narrowed by `p`'s other lines when
///   `p` is WHOLE ON ITS SIDE: the root, or walked to (not given, not
///   tested) from a statement whole on its side that has `p` as its only
///   line beyond.
/// - All of this holds of a given statement only when its ids are its
///   words' rows (its probe, or label rows given whole).
/// - A walked `v` has `cand(v)` = the rows of `v`'s words that relate to
///   `cand(p)`.
///
/// THE RULE.  Over the lines of the read in its order (from the root,
/// pre-order), the first line `p` → `v` for which one of these holds, in
/// this order, names the line:
///
/// - (F) on `v`, naming `p`, when `p` is whole on its side, the other lines
///   of `p` leave it a candidate (so `R_p` has rows), and `v` is a leaf
///   (then a row of `v` relating to `R_p` would be a full match) or is
///   walked and reached no candidate (`v`'s rows relate to no row of
///   `cand(p)` ⊇ `R_p`).  Said when `v`'s words matched ("`v` matched
///   symbols, but none of them [also] relate to `p`") or `v` is a `some`
///   child of `p` with no words of its own (the failed-`some` note).
/// - (N) on `p`, naming `v`, when `p` is the root or given (its candidates
///   are its words' rows), this line's test alone leaves it no candidate (no
///   row of `p` relates to `H_v`), and `H_v` has rows (`v`'s survivors are
///   not empty, or `v` is a leaf whose words matched).  Said when `p`'s
///   words matched.
///
/// On a core of two statements this is A5b's rule: the one line, from the
/// root `a` (a candidate: its words matched) to the leaf `b`, by (F), on
/// `b`.  A core with a statement whose words matched nothing says no note:
/// that statement has its "matched no symbols", the cause, and nothing more
/// is said (another line can be empty as well: `"main" { type
/// "a"; has "a" }`, where the second line is empty too, is true but not
/// said).  A cut read says "at least N" of every
/// statement and no note: what it did not read may relate.  Where no line
/// satisfies a case the core says nothing (`emptiness_note` is silent
/// rather than guessing from the query's shape): a given statement in the
/// middle of the root's side, a fan away from the root, a walked statement
/// with rows beyond it that its walk did reach (the module doc of
/// `empty_core_test.rs` and the unit's report list the shapes).
pub(super) fn emptiness_note(
    ctx: &ExecutionContext,
    statements: &[Rc<Statement>],
    lines: &[(Value, ConditionOp)],
    read: &CoreRead,
    facts: Option<&index::db_diesel::CoreFacts>,
    kept: &[CompiledStatement],
) -> Option<(Emptied, Vec<Diagnostic>)> {
    if kept.iter().any(|k| k.rows > 0 || k.lower_bound) {
        return None;
    }
    // A core with `no` in it is told by the same rule: its facts are of the
    // core's own lines, each asked with the antijoins among a line's others
    // (`Steps::ask_facts`), so a note said is true of it as well; what `no`
    // itself left out is said by `notices::not_tested`.
    let facts = facts?;
    let statement = |v: Value| &statements[v - 1];
    // A statement whose words matched nothing is the cause, and says so
    // ("matched no symbols"); nothing else is said of the core
    // (`an_inherited_emptiness_is_not_reported_again`).
    if kept
        .iter()
        .any(|k| own_words(ctx, statement(k.statement)) == OwnWords::Nothing)
    {
        return None;
    }
    let along = |p: &CoreNode, line: &CoreLine| {
        let (parent, child) = if line.beyond_is_child {
            (p.tag, line.node.tag)
        } else {
            (line.node.tag, p.tag)
        };
        lines
            .iter()
            .find(|(_, l)| l.parent == parent && l.child == child)
            .map(|(c, _)| *c)
    };
    // "`own` matched symbols, but none of them [also] relate to
    // `neighbour`", once per selector of `own`.
    let none_relate = |own: Value, neighbour: Value, conjoined: bool| -> Vec<Diagnostic> {
        let receiver = statement(own);
        let command = receiver.command();
        let neighbour = statement(neighbour).command();
        command
            .selectors()
            .map(|selector| {
                // A unit selector is written nowhere: it stands for the
                // statement, and the note stands where the statement does.
                let at = if selector.is_unit() {
                    command.place().clone()
                } else {
                    crate::span::Span::from_pest(selector.span(), command.span().input())
                };
                crate::verb::none_of_them_relate(at, command, neighbour, conjoined)
            })
            .collect()
    };
    // Whether a statement's candidates are the rows of its words: walked
    // to or read by its own rows, or given by its probe, on its own words.
    let by_own_words = |node: &CoreNode| {
        let key = statement_key(statement(node.tag));
        node.given.is_none()
            || ctx.compiled.given.get(&key).is_some_and(|g| !g.cut)
            || ctx.probes.resolved(key).is_some()
    };
    // The lines in the read's order, each with whether its near end is
    // whole on its side.
    let mut order: Vec<(&CoreNode, usize, &CoreLine, bool)> = Vec::new();
    fn collect<'a>(
        p: &'a CoreNode,
        whole: bool,
        order: &mut Vec<(&'a CoreNode, usize, &'a CoreLine, bool)>,
    ) {
        for (i, line) in p.beyond.iter().enumerate() {
            order.push((p, i, line, whole));
            let walked = line.node.given.is_none() && line.tested.is_none();
            collect(&line.node, whole && p.beyond.len() == 1 && walked, order);
        }
    }
    collect(&read.root, by_own_words(&read.root), &mut order);
    for (p, i, line, whole) in order {
        let v = &line.node;
        let leaf = v.beyond.is_empty();
        let walked = v.given.is_none() && line.tested.is_none();
        let Some(along) = along(p, line) else {
            continue;
        };
        let emptied = |receiver: Value, neighbour: Value| Emptied {
            receiver,
            neighbour,
            along,
        };
        // (F): on `v`, naming `p`.
        let far = whole
            && facts.others(p.tag, i) == Some(true)
            && (leaf || (walked && facts.reaches(v.tag) == Some(false)));
        if far {
            match own_words(ctx, statement(v.tag)) {
                OwnWords::Matched => {
                    return Some((
                        emptied(v.tag, p.tag),
                        none_relate(v.tag, p.tag, !line.beyond_is_child),
                    ));
                }
                OwnWords::Derived
                    if line.beyond_is_child
                        && matches!(statement(v.tag).kind(), ChildKind::Some) =>
                {
                    let note = crate::verb::a_failed_some(
                        statement(v.tag).command(),
                        statement(p.tag).command(),
                    );
                    return Some((emptied(v.tag, p.tag), vec![note]));
                }
                _ => {}
            }
        }
        // (N): on `p`, naming `v`.
        let own_rows = (p.tag == read.root.tag || p.given.is_some()) && by_own_words(p);
        let beyond_has_rows = facts.holds(v.tag) == Some(true)
            || (leaf && own_words(ctx, statement(v.tag)) == OwnWords::Matched);
        let near = own_rows
            && by_own_words(v)
            && facts.alone(p.tag, i) == Some(false)
            && beyond_has_rows
            && own_words(ctx, statement(p.tag)) == OwnWords::Matched;
        if near {
            return Some((
                emptied(p.tag, v.tag),
                none_relate(p.tag, v.tag, line.beyond_is_child),
            ));
        }
    }
    None
}

/// How many checks an empty core's note makes of the mark it may name (unit
/// M4): at most this many extra reads per empty core, each bounded by the
/// core's own budgets.
pub(crate) const MOST_MARK_CHECKS: usize = 3;

/// THE STATEMENTS AN EMPTY CORE'S NOTE MAY NAME THE MARK OF (unit M4), in
/// the order they are checked: the note's neighbour, then the statement it
/// is said on, then the core's other statements in the order written;
/// each only when `symbol` can change it: not marked already, and not a
/// container (a statement whose every row is a module or a directory: one
/// thing by nature, `DECISIONS.md` §4h, so the mark changes nothing on it);
/// at most [`MOST_MARK_CHECKS`] of them.
fn mark_candidates(
    statements: &[Rc<Statement>],
    core: &crate::plan::place::CorePlan,
    read: &CoreRead,
    emptied: Emptied,
) -> Vec<Value> {
    fn find(node: &CoreNode, tag: Value) -> Option<&CoreNode> {
        if node.tag == tag {
            return Some(node);
        }
        node.beyond.iter().find_map(|line| find(&line.node, tag))
    }
    const CONTAINERS: [i32; 2] = [
        index::symbols::SymbolType::Module as i32,
        index::symbols::SymbolType::Directory as i32,
    ];
    let mut written: Vec<Value> = core.statements.clone();
    written.sort_unstable();
    let mut order: Vec<Value> = vec![emptied.neighbour, emptied.receiver];
    for v in written {
        if !order.contains(&v) {
            order.push(v);
        }
    }
    order
        .into_iter()
        .filter(|&v| {
            !statements[v - 1].stands_for_symbols()
                && find(&read.root, v).is_some_and(|node| {
                    !crate::verb::only_of_types(node.predicate.filter(), &CONTAINERS)
                })
        })
        .take(MOST_MARK_CHECKS)
        .collect()
}

/// THE MARK AN EMPTY CORE'S NOTE NAMES (unit M4; `DECISIONS.md` §4h, "the
/// notice names the mark only when the answer is empty"): the first of
/// [`mark_candidates`] with which the core has a full match, CHECKED BY
/// READING: the core's own read with that statement standing for symbols
/// ([`CoreRead::with_symbol`]), asked for one survivor of its root
/// ([`index::db_diesel::Index::core_has_match`]), under the core's budgets.
/// A read that stops at a budget without a match proves nothing, and the
/// next candidate is checked; none matching, `None`, and the note says
/// nothing more.  Each check is recorded in `marks`.
///
/// Called only for a core that kept no row and said "none of them relate":
/// a core that keeps a row reads nothing more.  (A query whose other
/// statements draw rows can still have such a core: `@a … ; #a { … }`.)
#[allow(clippy::too_many_arguments)]
async fn mark_that_matches(
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
    statements: &[Rc<Statement>],
    core: &crate::plan::place::CorePlan,
    read: &CoreRead,
    emptied: Emptied,
    number: usize,
    marks: &mut Vec<(Value, bool)>,
) -> Result<Option<Value>, pest::error::Error<Rule>> {
    for v in mark_candidates(statements, core, read, emptied) {
        let statement = &statements[v - 1];
        let issuer = Issuer {
            statement: Some(statement_key(statement)),
            step: Step::Marked(number),
        };
        let found = issued_for(
            issuer,
            cfg.index.core_has_match(&read.with_symbol(v), &ctx.eph),
        )
        .await
        .map_err(|e| failed(statement, "check a compiled core with `symbol`", e))?;
        marks.push((v, found));
        if found {
            return Ok(Some(v));
        }
    }
    Ok(None)
}

/// The "at least N" notice of a statement a cut walk left a lower bound of,
/// N the SYMBOLS it shows (unit U2: the read cap counts symbols, each with
/// every row the statement has of it): [`Diagnostic::at_least`], the one
/// text for a lower bound, at the statement.
pub(crate) fn at_least(statement: &Statement, symbols: usize) -> Diagnostic {
    let command = statement.command();
    Diagnostic::at_least(command.place().clone(), &command.name(), symbols)
}

/// How many symbols a selection shows: what [`at_least`] counts.
pub(crate) fn symbols_shown(selection: &Selection) -> usize {
    selection
        .nodes
        .iter()
        .map(|n| n.symbol_id())
        .collect::<HashSet<_>>()
        .len()
}

pub(super) fn failed(
    statement: &Statement,
    what: &str,
    e: anyhow::Error,
) -> pest::error::Error<Rule> {
    statement.command().failed(format!("Failed to {what}: {e}"))
}

/// Compile the cores of one top-level statement ([`TreePlan`]): read each,
/// install its rows as the statements' selections, and mark the statements
/// final.  A core whose one read stops is read in stages first
/// ([`super::staged`], unit G1a), then once, as placed when every statement
/// of it is whole or handed on.  `root` is the query's root statement.
pub(super) async fn compile_tree(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statements: &[Rc<Statement>],
    root: &Statement,
    tree_plan: &TreePlan,
) -> Result<(), pest::error::Error<Rule>> {
    let tree = tree_plan.tree;
    for core in &tree_plan.cores {
        if tree_plan.staged(core) {
            let (plan, core, ended, covered) =
                super::staged::stage_core(ctx, cfg, statements, root, core).await?;
            compile_core(ctx, cfg, statements, &plan, &core, tree, ended, covered).await?;
        } else {
            compile_core(
                ctx,
                cfg,
                statements,
                &tree_plan.plan,
                core,
                tree,
                None,
                None,
            )
            .await?;
        }
    }
    Ok(())
}

/// The note an empty core says, when it is known before its read: a core
/// read in stages that a whole, empty stage ended (unit G1a) says the note
/// of that stage's read, if any.
pub(super) type EndedNote = Option<(Emptied, Vec<Diagnostic>)>;

/// Read one core of tree `tree` from `plan` (unit A4): its one read, the
/// read-backs of its statements' rows, their installation.  `ended`: the
/// note of a core a stage ended (unit G1a), said in place of the one its
/// read's facts would give.  `covered`: the rows of the core's last stage
/// read, when that read was already the read of the whole core
/// (`staged::stage_core`); they are its rows, and it is not read again.
#[allow(clippy::too_many_arguments)]
async fn compile_core(
    ctx: &mut ExecutionContext,
    cfg: &ControlFlowGraph,
    statements: &[Rc<Statement>],
    plan: &Plan,
    core: &crate::plan::place::CorePlan,
    tree: usize,
    ended: Option<EndedNote>,
    covered: Option<index::db_diesel::CoreRows>,
) -> Result<(), pest::error::Error<Rule>> {
    {
        let root = core.root;
        let lines = lines_of(plan, &core.conditions);
        // The read follows the antijoins into the components `no` starts.
        let (antijoins, negated) = negated_lines(plan);
        let read_lines: Vec<(Value, ConditionOp)> = lines.iter().chain(&negated).cloned().collect();
        // A CORE NOTHING STARTS SPENDS AT MOST `all_rows` ROWS ON ITS ROOT
        // AND ON EACH WALK FROM IT (unit C4), in place of the extent and
        // target budgets: it is bound to be cut on a large index and needs
        // only the read cap of each statement.
        let budgeted = matches!(core.why, crate::plan::place::RootWhy::Budgeted(_));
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

        // The core's read, from its root.
        let nodes = Nodes {
            plan,
            budgeted: budgeted.then_some(root),
            statements,
            lines: &read_lines,
            antijoins: &antijoins,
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
        // A cut label bound into the read (unit C1), or a cut stage handed
        // on (unit G1a): its missing rows may hold matches the read did not
        // see, so every statement it keeps is a lower bound.
        let core_cut_by_label = nodes.cut_by_input(&core.statements);
        // Kept as the read that defines each statement of the core, for the
        // membership test of a label it holds (unit ST2).
        let at = ctx.compiled.core_reads.len();
        ctx.compiled.core_reads.push(read.clone());
        for &v in &core.statements {
            ctx.compiled
                .defining
                .insert(statement_key(&statements[v - 1]), (at, v));
        }
        let staged_how: HashMap<Value, super::staged::StagedHow> = core
            .statements
            .iter()
            .filter_map(|&v| {
                ctx.compiled
                    .staged
                    .get(&statement_key(&statements[v - 1]))
                    .map(|s| (v, s.how.clone()))
            })
            .collect();
        let number = ctx.compiled.reads;
        ctx.compiled.reads += 1;
        let root_statement = &statements[root - 1];
        // The statements of another tree the read holds: those of a label's
        // statement read in place of a cut label use under `no` (unit ST2,
        // [`super::members::graft`]).  Nothing the read says of them is this
        // core's: they are neither kept, nor tested, nor counted here.
        let foreign = foreign_tags(statements, &read.root, root_statement);
        let issuer = Issuer {
            statement: Some(statement_key(root_statement)),
            step: Step::Compiled(number),
        };
        let rows = match covered {
            // The stage that was the core's read recorded what it found
            // below its statements.
            Some(rows) => rows,
            None => {
                let mut rows = issued_for(issuer, cfg.index.read_core(&read, &ctx.eph))
                    .await
                    .map_err(|e| failed(root_statement, "read a compiled core", e))?;
                drop_foreign(&mut rows, &foreign);
                record_below(ctx, statements, &read, &rows, core_cut_by_label);
                rows
            }
        };
        let core_facts = rows.facts;
        let fact_rows = rows.fact_rows;
        let walked = rows.walked;
        let pairs = rows.pairs;
        record_antijoins(ctx, statements, &rows.undecided);
        let mut by_tag: HashMap<Value, index::db_diesel::CoreKept> =
            rows.kept.into_iter().map(|k| (k.tag, k)).collect();
        let mut kept: Vec<CompiledStatement> = Vec::new();
        for (v, near) in outward(root, &lines) {
            let k = by_tag
                .remove(&v)
                .expect("the read keeps every statement of the core");
            // Not every instance read (unit U2b): every symbol, rows past the budget.
            // A lower bound of rows for whatever binds it, said as such.
            let lower_bound = k.cut || k.not_every_instance_read || core_cut_by_label;
            let not_every_instance_read = k.not_every_instance_read && !core_cut_by_label;
            let cut_label = ctx
                .compiled
                .given
                .get(&statement_key(&statements[v - 1]))
                .is_some_and(|g| g.cut);
            let how = staged_how.get(&v).cloned();
            kept.push(CompiledStatement {
                staged: how == Some(super::staged::StagedHow::Whole),
                cut_staged: how == Some(super::staged::StagedHow::Handed),
                statement: v,
                from: near.map(|(n, _, _)| n),
                along: near.map(|(_, c, _)| c),
                given: given.contains(&v),
                cut_label,
                tested: tested.get(&v).copied(),
                rows: k.ids.ids().len(),
                lower_bound,
            });
            ctx.compiled.kept.insert(
                statement_key(&statements[v - 1]),
                Kept {
                    ids: k.ids.into_ids(),
                    lower_bound,
                    not_every_instance_read,
                },
            );
        }

        // An empty core beside `no`: whether a row reached each `no` line.
        let empty = !kept.iter().any(|k| k.rows > 0 || k.lower_bound);
        let mut emptied_by_no = false;
        if empty {
            spared_by_no(ctx, cfg, statements, &read, number).await?;
            let (no_lines, _) = core_no_lines(&read.root);
            emptied_by_no = no_lines.iter().any(|&(no, parent)| {
                ctx.compiled
                    .spared
                    .get(&(
                        statement_key(&statements[parent - 1]),
                        statement_key(&statements[no - 1]),
                    ))
                    .is_some_and(|s| s.passed)
            });
        }
        // The note of an empty core, decided before the compiled rows take
        // the place of what the statements' own reads found.  Where a `no`
        // line emptied it, rows did relate before that line: the note of
        // another line would be false, and sentence 6 of
        // `notices::not_tested` says what is true.
        let note = match ended {
            _ if emptied_by_no => None,
            Some(note) => note,
            None => emptiness_note(ctx, statements, &lines, &read, core_facts.as_ref(), &kept),
        };
        // The mark it names, checked by reading (unit M4).
        let mut marks: Vec<(Value, bool)> = Vec::new();
        let note = match note {
            Some((emptied, mut notes))
                if own_words(ctx, &statements[emptied.receiver - 1]) == OwnWords::Matched =>
            {
                let marked = mark_that_matches(
                    ctx, cfg, statements, core, &read, emptied, number, &mut marks,
                )
                .await?;
                if let Some(v) = marked {
                    let marked = statements[v - 1].command();
                    for note in &mut notes {
                        crate::verb::another_instance_does(note, marked);
                    }
                }
                Some((emptied, notes))
            }
            note => note,
        };
        // A STATEMENT ONLY DECLARED EVERYWHERE (unit BN; `DECISIONS.md` §4j):
        // where the form with `symbol` found nothing, the note gives way, on
        // the statement at the parent end of the line that emptied the core,
        // when every symbol that statement's words matched has no body
        // anywhere it can be asked ([`super::notices::not_asked::only_declared`]).
        // The note said of it read as if the declaration did not name what
        // the braces asked for.
        let mut said_at = note.as_ref().map(|(emptied, _)| emptied.receiver);
        let mut plain_note: Option<(usize, Vec<Diagnostic>)> = None;
        let note = match note {
            Some((emptied, notes)) if !marks.iter().any(|(_, found)| *found) => {
                let parent = lines
                    .iter()
                    .find(|(c, _)| *c == emptied.along)
                    .map(|(_, line)| line.parent);
                let declared = match parent {
                    Some(p) if own_words(ctx, &statements[p - 1]) == OwnWords::Matched => {
                        let statement = &statements[p - 1];
                        let issuer = Issuer {
                            statement: Some(statement_key(statement)),
                            step: Step::Notices,
                        };
                        match issued_for(
                            issuer,
                            super::notices::not_asked::only_declared(statement, ctx, cfg),
                        )
                        .await
                        {
                            Ok(said) => said.map(|said| (p, said)),
                            Err(e) => {
                                tracing::debug!("whether a statement is only declared: {}", e);
                                None
                            }
                        }
                    }
                    _ => None,
                };
                match declared {
                    Some((p, said)) => {
                        said_at = Some(p);
                        Some((emptied, vec![said]))
                    }
                    None => {
                        // "None of them relate" as it stands: said of a
                        // statement whose own words matched, with no offer.
                        let child = lines
                            .iter()
                            .find(|(c, _)| *c == emptied.along)
                            .map(|(_, line)| line.child);
                        if let Some(child) = child.filter(|_| {
                            own_words(ctx, &statements[emptied.receiver - 1]) == OwnWords::Matched
                        }) {
                            plain_note =
                                Some((statement_key(&statements[child - 1]), notes.clone()));
                        }
                        Some((emptied, notes))
                    }
                }
            }
            note => note,
        };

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
            read_back.push((
                statement.clone(),
                kept.lower_bound,
                kept.not_every_instance_read,
                selection,
            ));
        }
        for (statement, lower_bound, not_every_instance_read, mut selection) in read_back {
            if not_every_instance_read {
                selection.mark_not_every_instance_read();
            } else if lower_bound {
                selection.mark_cut();
            }
            let selectors: Vec<crate::verb::SelectorId> =
                statement.command().selectors().map(|s| s.id()).collect();
            for id in selectors {
                ctx.registry.add_by_id(id, Some(selection.clone()));
            }
            let mut state = statement.get_state_mut();
            // What a materialised source carries is its layer's own notice
            // (a `search` cut at its `limit`, phase M): its own read, whose
            // cut it would replace, was not made (unit C3).
            if ctx
                .compiled
                .layer_matched(statement_key(&statement))
                .is_none()
            {
                state
                    .warnings
                    .retain(|w| w.kind != DiagnosticKind::Truncation);
            }
            if not_every_instance_read {
                state.warnings.push(Diagnostic::not_every_instance(
                    statement.command().place().clone(),
                    &statement.command().name(),
                    symbols_shown(&selection),
                ));
            } else if lower_bound {
                state
                    .warnings
                    .push(at_least(&statement, symbols_shown(&selection)));
            }
            drop(state);
            ctx.compiled.finals.insert(statement_key(&statement));
        }
        // WHAT `no` TESTED IS NOT SHOWN (`DECISIONS.md` §4j choice 7): the
        // statements the read reached through an antijoin keep no row.
        for v in tested_under_no(&read.root)
            .into_iter()
            .filter(|v| !foreign.contains(v))
        {
            let statement = &statements[v - 1];
            for id in statement
                .command()
                .selectors()
                .map(|s| s.id())
                .collect::<Vec<_>>()
            {
                ctx.registry.add_by_id(id, Some(Selection::new()));
            }
            ctx.compiled.finals.insert(statement_key(statement));
        }
        let emptied = note.as_ref().map(|(emptied, _)| *emptied);
        if let (Some((_, notes)), Some(at)) = (note, said_at) {
            statements[at - 1].get_state_mut().warnings.extend(notes);
        }
        let antijoins: Vec<_> = antijoins_of(&read.root)
            .into_iter()
            .filter(|(no, _, _)| !foreign.contains(no))
            .collect();
        ctx.compiled.cores.push(CompiledCore {
            tree,
            statements: core.statements.clone(),
            conditions: core.conditions.clone(),
            root,
            read: number,
            kept,
            fact_rows,
            emptied,
            plain_note,
            marks,
            walked,
            pairs,
            antijoins,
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
            pair: None,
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
