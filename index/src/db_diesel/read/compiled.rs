//! A CORE COMPILED AS NESTED TESTS (units A4, A4b; `2-algebra.md` §5,
//! `7-ir.md` §3, §4 and §10, decisions 10 to 12).
//!
//! A core is an acyclic join and its meaning is the full reduction: every
//! statement keeps exactly the rows that take part in a match of the whole
//! core.  "The reduction is compiled as nested tests from the resolved end:
//! one statement; then the rest is read top-down from the survivors"
//! (`2-algebra.md` §5).  One [`CoreRead`] is the whole core, from its root,
//! in ONE statement: it returns every statement's rows, tagged by the
//! statement (`CoreNode::tag`).
//!
//! As SQL, a chain of materialised steps, set at a time, in three passes:
//!
//! ```text
//! WITH core_1_candidates AS MATERIALIZED (<the root's rows>),
//!      -- OUTWARD: each statement beyond, walked from the candidates of
//!      -- the statement before it along their line (fenced at the walk's
//!      -- budget), each walk keeping the pairs it found (near, far); or its
//!      -- ids when it was read whole
//!      core_2_walk_… AS MATERIALIZED (SELECT <near>, <far> … LIMIT budget+1),
//!      core_3_candidates AS MATERIALIZED ((<arm>) UNION (<arm>)),
//!      -- INWARD: a statement's survivors are its candidates with a pair to
//!      -- a survivor of every statement beyond it (a walked line), or that
//!      -- pass the test against it (a line to rows read whole)
//!      core_4_kept AS MATERIALIZED (SELECT DISTINCT … FROM core_2_walk_… w
//!                                   WHERE <far side> IN core_5_survivors),
//!      core_6_survivors AS MATERIALIZED (SELECT … FROM core_1_candidates c
//!                                       WHERE c.id IN (SELECT near FROM core_4_kept)),
//!      -- BACK OUT: the root's rows to the read cap; then each statement's
//!      -- survivors that pair with (or pass the test against) the rows kept
//!      -- of its neighbour toward the root, to the read cap
//!      core_7_out AS MATERIALIZED (SELECT … FROM core_6_survivors c LIMIT cap+1),
//!      core_8_out AS MATERIALIZED (SELECT … FROM core_5_survivors c
//!                                 WHERE (c.symbol, c.id) IN (… core_4_kept …
//!                                       WHERE near IN core_7_out) LIMIT cap+1)
//! ((SELECT 1, id FROM core_7_out) UNION ALL (SELECT 3, id FROM core_8_out))
//!   UNION ALL (SELECT 0, 0 WHERE <a bounded step ran past its budget>)
//! ```
//!
//! The inward pass is the nested test of `7-ir.md` §3; the pass back out is
//! "the rest read top-down from the survivors".  WHY PAIRS, AND WHY ONE READ
//! (A4b, measured on the kernel): A4 tested a statement's candidates back
//! against the survivors beyond it with the probe's test, made for a small
//! resolved neighbour; against a large walked set that test crossed every
//! distinct far symbol with every candidate (`mod("amdgpu") { some func }`:
//! 21.6 million index probes, 16.9 s).  The walk had already found which
//! near row each far row came from; keeping that pair makes the test a
//! semi-join on rows the walk read (the same query: 0.58 s, its extent walk
//! at the 500,000 budget is most of it).  And A4 read the core once per
//! statement, each read walking its far subtree again (`dir("/linux/mm") {
//! some func { "kfree" } }`: 0.77 s in three reads, 0.40 s in one).
//!
//! A line to a statement read whole by itself (its ids given) has no walk
//! and no pairs: it is a test both ways, [`relates`]: the probe's tests,
//! except that "encloses a reference to one of these symbols" is read from
//! the smaller side ([`references_to::smaller_side_test`]).
//!
//! Every walk is bounded (`plan::Budgets`: about 30,000 references from a
//! target, about 500,000 rows for an extent), the root's own rows too, and
//! each statement's rows are kept to the request's read cap (`LIMIT cap+1`,
//! the "+1" saying there were more).
//!
//! A CUT WALK KEEPS WHAT IT FOUND AS A LOWER BOUND (decisions 11, 12): a
//! step that ran past its budget is reported by the overflow row, and every
//! statement's rows are returned all the same, each marked cut.  Why every
//! row returned is still a row of a full match when walks are cut, with
//! pairs (the reasoning is about what a cut can remove, never add):
//!
//! 1. A walk's rows are a SUBSET of the true pairs: its `LIMIT` drops rows,
//!    and every row it keeps satisfies the relation (the join and the role's
//!    test are the relation's text, unchanged by the cut).  A candidate is
//!    admitted only by a pair the walk kept, so every candidate truly
//!    relates to some candidate of its neighbour toward the root.
//! 2. Inward, by induction from the leaves: a survivor of a statement has,
//!    for each line beyond it, a kept pair (a true relation) to a survivor
//!    there, or passes the test against that statement's survivors (tests
//!    are not cut); so the subtree beyond it has a match rooted at it.  A
//!    cut walk can only make a survivor missing, not make one wrong.
//! 3. Back out, by induction from the root: a row kept of the root is a
//!    survivor, so the whole core has a match rooted at it.  A row kept of a
//!    statement further out is a survivor (a match of its own subtree) with
//!    a true pair (or a passed test) to a kept row of its neighbour toward
//!    the root, which by induction lies on a full match; the core is a tree,
//!    so replacing that match's part beyond the line by this row and its own
//!    subtree's match gives a full match through this row.
//! 4. The read cap only drops rows of a statement's `out` step, and what is
//!    read from it outward only drops rows too: (3) holds for whatever rows
//!    `out` kept.
//!
//! So a cut read returns true rows and possibly not all of them: "at least
//! N".  Where the probe's walk is no answer when cut
//! ([`Relation::complete_sql`] guards it), here nothing is guarded.
//!
//! Read under the request's combined visibility, as the probes are: every
//! layered table of every step names its layers.
//!
//! # A LEAF TESTED PER ROW, NOT WALKED (unit A4f)
//!
//! A line marked [`CoreLine::tested`] (the engine's rule: a `some` leaf
//! whose parent's ids are given) is not walked to the walk budget.  Its
//! parent's survivors are decided per row, and the leaf's rows are streamed
//! out to the read cap (the step numbers are those of a core of two
//! statements with both arms; the steps of an arm the line does not have
//! are left out):
//!
//! ```text
//! core_2_tested_held   per row c: (held, held_read), a LATERAL that reads at
//!                      most k+1 held instances and stops at the first that is
//!                      a row of the leaf (containment::held_prefix_test)
//! core_3_tested_pairs  per row c not decided above: its first k+1 references
//!                      (references_in::prefix_pairs_from_rows)
//! core_4/5_tested_hits the symbols of the pairs that are the leaf's (each
//!                      tested once), then the rows whose prefix names one
//! core_7_tested        per row: held, refs in {1 yes, 0 no, -1 undecided} and
//!                      the rows each arm read
//! core_8 .. core_15    ROUND 2, per arm: the rows left undecided there; their
//!                      rows on the arm counted to what the rows round 1
//!                      decided did not read of the budget; walked (and their
//!                      hits found) only when they fit
//! core_16_decided      the rows a hit decided, in either round
//! ... survivors: c.id IN (SELECT id FROM core_16_decided) AND the other lines
//! core_18_out          the parent's rows kept, to the read cap
//! core_19_outermost, core_20_stream_held, core_21_stream_referred
//! core_22_out          the leaf: (what the outermost kept rows hold, that is a
//!                      row of the leaf) UNION ALL (the leaf's instances of what
//!                      ANY kept row refers to, held by none of the outermost),
//!                      LIMIT cap+1
//! UNION ALL (SELECT 0, 0 WHERE a row is undecided after round 2)
//! UNION ALL (SELECT -<leaf>, 0 WHERE the leaf has fewer than cap+1 rows and a
//!                      stream arm ran past the extent budget)
//! ```
//!
//! WHY IT IS TRUE.  A row is kept only on a hit: a held instance, or a
//! reference the line's test admits, that is a row of the leaf (the
//! predicate is the leaf's own, [`Steps::rows_of`]'s); it relates.  A row
//! is dropped as a "no" only when every arm read all its rows (a prefix that
//! ended before `k + 1`, or a round-2 walk within what it was given) and
//! none was a hit.  Any other row is UNDECIDED: dropped, and the whole core
//! is cut, "at least N" (decision 12), never "no": the rows read out from
//! the parent depend on its rows, and so does every statement inward of it.
//! The leaf's stream reads from the parent's rows kept (`out`) only, so
//! every row it shows relates to a kept row; whole, it shows all of them
//! (the held arm reaches each held instance from the one outermost kept
//! row around it; the referred arm reads the references of EVERY kept row,
//! since a relation row is attributed only to the declaration it sits
//! directly in, the critic's amendment 3), and the two arms are disjoint by
//! the anti-join, so N streamed rows are N distinct rows.  With cap+1 rows
//! it is cut by the cap; with fewer, it is cut only when a stream arm ran
//! past the extent budget (the negative mark), which cuts the leaf alone:
//! the parent was decided without it.
//!
//! THE BUDGETS (`7-ir.md` §4 rule 3).  Round 1 reads at most `k + 1` rows
//! per row and arm (`LeafTest::per_row`, `⌊extent budget / rows⌋`), so at
//! most the extent budget (plus one per row) per arm.  Round 2 gives the
//! rows left undecided on an arm what the rows round 1 DECIDED did not read
//! of the budget, and reads their rows from their start: their prefixes are
//! read again, so the test reads at most the budget plus the undecided
//! prefixes (at most `k + 1` per undecided row) per arm.  That is what keeps
//! class (d) out: where the line's walk fits the budget, the undecided rows'
//! rows fit what the decided ones left, so round 2 decides them all; a test
//! is cut only where the walk would be.  (Charging the undecided prefixes
//! to round 1, the reading that keeps the reads within the budget itself,
//! cut `dir("/linux/sound/soc/codecs") { some mod }`, whole by the walk.)
//! Round 2 counts before it walks (the count reads no symbol), and walks
//! only rows that fit, so a line past its budget pays a count, not a walk.
//! The stream's arms read at most the extent budget each.  No `ORDER BY`
//! anywhere: which rows a cut stream shows is the executor's order (cut
//! reads stay unordered).
//!
//! WHERE THE CHOICE LIVES.  This is a hand-built variant of ONE LINE'S READ
//! (`7-ir.md` §4: "a rule that only makes a correct plan faster belongs in
//! that relation's SQL variant"), not a placement: `place_reads` still
//! fuses the leaf into its parent's line read as a test, with the same
//! walk arms and budgets, and the root is the same statement.  What changes
//! is how that one line is spelled.  The choice is the engine's (it reads
//! facts the plan does not: `some`, a label's definition, a later reader)
//! and is handed to the read as [`CoreLine::tested`].
//!
//! Measured through the engine (kernel, dev, `askld:a4f`, warm third run,
//! the read's time in the SQL trace; the request's time against `askld:a4e`
//! in brackets, unit A4f's notes): `mod("amdgpu") { some func }` 63 ms
//! (request 0.86 -> 0.33 s; the worklist 0.38 s): 923 module rows, whole,
//! where the walk said "at least 923" (round 1 leaves one row of 18,872
//! references undecided, round 2 decides it); `dir("/linux/mm") { some func
//! }` 18 ms (0.27 -> 0.12 s); the files under `amd/include/asic_reg/` with
//! `{ some func }` 510 ms (1.24 -> 0.58 s) and `{ some type }` 531 ms (1.30
//! -> 0.62 s); `dir(".../asic_reg/dcn") { some mod }` 747 ms (1.25 -> 0.72
//! s); `.../nbio` 560 ms (1.32 -> 0.55 s); `mod("amdgpu") { some mod }` 332
//! ms (0.31 -> 0.31 s); `dir("/linux/sound/soc/codecs") { some mod }` 604 ms
//! (0.41 -> 0.60 s: SLOWER, a leaf that matches nowhere costs a walk's
//! worth of prefixes and then the walk of the undecided rows; OPEN (A4f)).

//!
//! # WHAT SURVIVES BELOW A STATEMENT WALKED TO FROM ITS CHILD (unit N2)
//!
//! A statement the read walks to from a statement in its braces (a line
//! toward the parent: the root lies inside its braces) has as its
//! candidates its rows that relate to the candidates of that child, and the
//! child's in turn were reached from inside the braces: no statement outside
//! its braces had a part in them.  The read returns them too, one arm per
//! such statement, `(tag + BELOW_TAG, id)`, to the read cap
//! ([`CoreBelow`]):
//!
//! ```text
//! UNION ALL (SELECT <tag + 2^32>, c.id FROM core_9_candidates c LIMIT cap+1)
//! ```
//!
//! It is what the notice of a slot passed over asks of the statements below
//! a listing (`askld::statement::notices`, unit N2), which it walked down
//! level by level before.  A statement walked to from its parent has
//! candidates that the parent's rows chose, and a given one has its ids:
//! neither is returned.
//!
//! # THE FACTS OF AN EMPTY CORE (unit A5c)
//!
//! When the root kept no row, the read also returns what tells which line
//! emptied the core (the engine's rule is `askld::statement::compiled`,
//! `emptiness_note`), as rows `(-tag, code)` ([`CoreFact`]), each returned
//! when its fact holds; of every statement with a line beyond it:
//!
//! ```text
//! Reaches(x)    EXISTS (SELECT 1 FROM <x's candidates>)
//! Holds(x)      EXISTS (SELECT 1 FROM <x's survivors>)          (not the root)
//! Alone(x, i)   EXISTS (<x's candidates> c WHERE <line i's test>)   (2+ lines)
//! Others(x, i)  EXISTS (<x's candidates> c WHERE <every other line's test>)  (3+ lines)
//! ```
//!
//! Each behind the gate `NOT EXISTS (SELECT 1 FROM <the root's out>)`,
//! written first in its `WHERE`: for a core that is not empty the gate is
//! false and no fact's sub-select runs (`EXPLAIN (ANALYZE)`: "never
//! executed"); no further read is made either way.  The tests are the
//! inward pass's own conditions over its own steps, so a fact reads only
//! what the read made, or would have made had a test not stopped first.
//! A line's "alone" when it is the only one is the statement's survivors'
//! fact, and its "others" the candidates' fact; of two lines, each line's
//! "others" is the other's "alone" ([`CoreFacts`]): those are not asked.

use super::probe::instance_member_sql;
use super::*;
use std::collections::HashSet;

/// The columns every candidates, survivors and out step has, in this order:
/// what a test reads of a candidate `c`.
const ROW_COLUMNS: &str = "symbols.id AS symbol, symbol_instances.id AS id, \
     symbol_instances.object_id AS object_id, \
     symbol_instances.dfs_enter AS dfs_enter, \
     symbol_instances.dfs_exit AS dfs_exit, \
     symbol_instances.nesting_level AS nesting_level";

/// [`ROW_COLUMNS`] of a step's row `c`.
const ROW_OF_C: &str = "c.symbol AS symbol, c.id AS id, c.object_id AS object_id, \
     c.dfs_enter AS dfs_enter, c.dfs_exit AS dfs_exit, c.nesting_level AS nesting_level";

/// One statement of a core as the compiled read sees it: what its rows are,
/// and the statements beyond it (away from the root).
#[derive(Debug, Clone)]
pub struct CoreNode {
    /// What the statement's rows are tagged with in the read's output (the
    /// engine's plan value of the statement; never 0, the overflow row's).
    pub tag: usize,
    /// The statement's rows: its filters, its own words, its hidden set.
    pub predicate: NodePredicate,
    /// Leave folded (macro-generated) symbols out: a statement that names
    /// nothing, in the core, without `unnest` (`DECISIONS.md` §4b).
    pub unfolded_only: bool,
    /// The statement was read whole by itself (its probe resolved): its
    /// rows are these ids, bound, and never walked to.
    pub given: Option<Vec<SymbolInstanceId>>,
    /// The lines to the statements beyond it.
    pub beyond: Vec<CoreLine>,
}

/// A line of a core, from the statement nearer the root to the one beyond
/// it.
#[derive(Debug, Clone)]
pub struct CoreLine {
    /// The line's edge: the child's relationship (`Statement::edge_expr`).
    pub edge: Edge,
    /// The statement beyond is the CHILD of the one nearer (its braces hold
    /// it); otherwise it is its parent.
    pub beyond_is_child: bool,
    pub node: CoreNode,
    /// The statement beyond is TESTED per row of the nearer one, not walked
    /// to (unit A4f, "a `some` leaf is tested, not walked"), under these
    /// bounds.  The engine sets it by its rule
    /// (`askld::statement::compiled`); the read honours it only on a line
    /// from a statement whose ids are given to a CHILD with no statement
    /// beyond it, and walks the line otherwise.
    pub tested: Option<LeafTest>,
}

/// The bounds of a line tested per row (unit A4f; `7-ir.md` §4 rule 3): the
/// test reads at most `total` rows per arm of the line (containment, the
/// references), the extent budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeafTest {
    /// FIRST ROUND: rows each arm reads of ONE row of the nearer statement,
    /// in index order, before that row is undecided:
    /// `⌊total / its rows⌋` (`askld::plan::Budgets::per_row_prefix`).
    pub per_row: u64,
    /// The budget of the whole test, per arm.  SECOND ROUND: what the rows
    /// the first round decided did not read of it is given to the undecided
    /// rows, counted and, when they fit, walked together; a row still
    /// undecided after it is dropped and the core is cut ("at least N",
    /// decision 12).
    pub total: u64,
}

/// The budgets a compiled read's walks are bounded by (`plan::Budgets`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalkBudgets {
    /// References read by a walk from a target.
    pub target_walk: u64,
    /// Rows read by an extent walk.
    pub extent_walk: u64,
    /// Rows read of the root's own rows when it is not given: the extent
    /// budget, or, for a root that reads the source `all`, the smaller
    /// budget of a core nothing else starts (the engine's choice, unit C4).
    pub root_rows: u64,
}

/// The compiled read of a core: from its root, every statement of it.
#[derive(Debug, Clone)]
pub struct CoreRead {
    pub root: CoreNode,
    pub budgets: WalkBudgets,
}

/// What the read kept of one statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreKept {
    pub tag: usize,
    /// The statement's rows that lie on a full match: canonical.
    pub ids: Set<SymbolInstanceId, Whole>,
    /// A walk ran past its budget, or the statement's rows ran past the
    /// read cap, or its neighbour toward the root was cut (its rows were
    /// read from part of that neighbour's): the ids are true rows but not
    /// necessarily all of them.
    pub cut: bool,
}

/// WHAT SURVIVES BELOW A STATEMENT WALKED TO FROM ITS CHILD (unit N2): its
/// candidates.  The read reached it from the candidates of `from`, a
/// statement in its braces, and from nothing else: they are its rows that
/// relate along that line to `from`'s candidates, and its parent (beyond it,
/// read later) had no part in them.  Read to the read cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreBelow {
    pub tag: usize,
    /// The child it was walked to from.
    pub from: usize,
    pub ids: Set<SymbolInstanceId, Whole>,
    /// Past the read cap, or a walk of the read ran past its budget: true
    /// rows, not necessarily all of them.
    pub cut: bool,
}

/// What a compiled read returned: each statement's kept rows, the root
/// first, then outward in the order of the tree (pre-order).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreRows {
    pub kept: Vec<CoreKept>,
    /// The candidates of each statement walked to from its child
    /// ([`CoreBelow`]), in the order the read walked to them.
    pub below: Vec<CoreBelow>,
    /// The facts of an empty core (unit A5c): `Some` exactly when the root
    /// kept no row.
    pub facts: Option<CoreFacts>,
    /// How many fact rows the read returned: none when the root kept a row.
    pub fact_rows: usize,
}

/// ONE FACT OF AN EMPTY CORE (unit A5c): what the read returns, besides the
/// statements' rows, when its root kept no row, about one statement by its
/// tag; a line by its position among the statement's lines beyond it
/// (`CoreNode::beyond`).  Each is a row `(-tag, code)`, the statement's tag
/// negated and a positive code ([`CoreFact::row`]), returned when the fact
/// holds: a statement's rows have its positive tag (and an instance id of
/// either sign: an ephemeral instance's is negative), the marks tag 0 or a
/// negated tag with id 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CoreFact {
    /// The statement's CANDIDATES are not empty: the rows the read reached
    /// it with (walked to from the candidates of its neighbour toward the
    /// root, or its own rows at the root and when given).
    Reaches(usize),
    /// Its SURVIVORS are not empty: some candidate passes the test of every
    /// line beyond it (relates to a survivor beyond each).
    Holds(usize),
    /// Some candidate passes the test of this line ALONE.
    Alone(usize, usize),
    /// Some candidate passes the tests of every line beyond it but this one.
    Others(usize, usize),
}

impl CoreFact {
    /// The fact's row: its statement's tag negated and a positive code.
    pub fn row(self) -> (i64, i64) {
        let tag = |t: usize| -(t as i64);
        let line = |l: usize| l as i64;
        match self {
            CoreFact::Reaches(t) => (tag(t), 1),
            CoreFact::Holds(t) => (tag(t), 2),
            CoreFact::Alone(t, l) => (tag(t), 3 + 2 * line(l)),
            CoreFact::Others(t, l) => (tag(t), 4 + 2 * line(l)),
        }
    }

    /// The fact a row `(tag, code)` is, if it is one.
    fn of_row(tag: i64, code: i64) -> Option<Self> {
        if tag >= 0 || code <= 0 {
            return None;
        }
        let t = tag.unsigned_abs() as usize;
        Some(match code {
            1 => CoreFact::Reaches(t),
            2 => CoreFact::Holds(t),
            n if n % 2 == 1 => CoreFact::Alone(t, ((n - 3) / 2) as usize),
            n => CoreFact::Others(t, ((n - 4) / 2) as usize),
        })
    }
}

/// THE FACTS OF AN EMPTY CORE (unit A5c), as the engine's rule reads them.
/// Each answer is `None` where the read did not ask (a leaf has no lines;
/// a fact the read does not ask is derived from one it does, below) and
/// otherwise whether the fact holds.  Asked only when the root kept no row,
/// so the root's survivors are known empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreFacts {
    root: usize,
    /// How many lines beyond each statement, by tag.
    lines: HashMap<usize, usize>,
    held: HashSet<CoreFact>,
}

impl CoreFacts {
    fn asked(&self, tag: usize) -> Option<usize> {
        self.lines.get(&tag).copied().filter(|&n| n > 0)
    }

    /// [`CoreFact::Reaches`] of a statement with a line beyond it.
    pub fn reaches(&self, tag: usize) -> Option<bool> {
        self.asked(tag)?;
        Some(self.held.contains(&CoreFact::Reaches(tag)))
    }

    /// [`CoreFact::Holds`] of a statement with a line beyond it (the root's
    /// is false: it kept no row).
    pub fn holds(&self, tag: usize) -> Option<bool> {
        self.asked(tag)?;
        Some(tag != self.root && self.held.contains(&CoreFact::Holds(tag)))
    }

    /// [`CoreFact::Alone`] of line `line` of `tag`: of its only line, its
    /// survivors' fact.
    pub fn alone(&self, tag: usize, line: usize) -> Option<bool> {
        let n = self.asked(tag)?;
        if line >= n {
            return None;
        }
        if n == 1 {
            return self.holds(tag);
        }
        Some(self.held.contains(&CoreFact::Alone(tag, line)))
    }

    /// [`CoreFact::Others`] of line `line` of `tag`: of its only line, its
    /// candidates' fact; of one of two, the other's "alone".
    pub fn others(&self, tag: usize, line: usize) -> Option<bool> {
        let n = self.asked(tag)?;
        match n {
            _ if line >= n => None,
            1 => self.reaches(tag),
            2 => self.alone(tag, 1 - line),
            _ => Some(self.held.contains(&CoreFact::Others(tag, line))),
        }
    }
}

/// How a walked line keeps its pairs: which columns are the near side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PairKind {
    /// An extent walk (`(near, symbol)`): the near instance holds a
    /// reference to the far SYMBOL.
    Referred,
    /// A walk from a target (`(near_symbol, symbol, id)`): the far instance
    /// holds a reference to the near SYMBOL.
    Referring,
    /// Containment either way (`(near, symbol, id)`): instance to instance.
    Contained,
}

impl PairKind {
    /// The pairs of `walk` whose far side is a row of `survivors`.
    fn kept(self, walk: &RelationName, survivors: &RelationName) -> String {
        match self {
            PairKind::Referred => format!(
                "SELECT DISTINCT w.near AS near, w.symbol AS symbol FROM {walk} w \
                 WHERE w.symbol IN (SELECT symbol FROM {survivors})"
            ),
            PairKind::Referring => format!(
                "SELECT DISTINCT w.near_symbol AS near_symbol, w.symbol AS symbol, w.id AS id \
                 FROM {walk} w WHERE (w.symbol, w.id) IN (SELECT symbol, id FROM {survivors})"
            ),
            PairKind::Contained => format!(
                "SELECT DISTINCT w.near AS near, w.symbol AS symbol, w.id AS id \
                 FROM {walk} w WHERE (w.symbol, w.id) IN (SELECT symbol, id FROM {survivors})"
            ),
        }
    }

    /// Inward: the near row `c` has a kept pair.
    fn near_has_pair(self, kept: &RelationName) -> String {
        match self {
            PairKind::Referred | PairKind::Contained => {
                format!("c.id IN (SELECT near FROM {kept})")
            }
            PairKind::Referring => format!("c.symbol IN (SELECT near_symbol FROM {kept})"),
        }
    }

    /// Back out: the far row `c` has a kept pair whose near side is a row of
    /// `out` (the rows kept of the neighbour toward the root).
    fn far_pairs_with(self, kept: &RelationName, out: &RelationName) -> String {
        match self {
            PairKind::Referred => format!(
                "c.symbol IN (SELECT w.symbol FROM {kept} w WHERE w.near IN (SELECT id FROM {out}))"
            ),
            PairKind::Referring => format!(
                "(c.symbol, c.id) IN (SELECT w.symbol, w.id FROM {kept} w \
                 WHERE w.near_symbol IN (SELECT symbol FROM {out}))"
            ),
            PairKind::Contained => format!(
                "(c.symbol, c.id) IN (SELECT w.symbol, w.id FROM {kept} w \
                 WHERE w.near IN (SELECT id FROM {out}))"
            ),
        }
    }
}

/// How a line was read inward, for the pass back out.
enum LineRead {
    /// Walked: its kept pairs, one per kind of relation the edge accepts.
    Walked(Vec<(PairKind, RelationName)>),
    /// The statement beyond was read whole: a test.
    Given,
    /// The statement beyond (a leaf) was tested per row of the nearer one
    /// (unit A4f): it has no step of its own inward; back out its rows are
    /// streamed from the rows kept of the nearer one, to the read cap.
    Tested(CoreNode),
}

/// A statement as the inward pass left it: its survivors, and its lines.
struct Inward {
    tag: usize,
    survivors: RelationName,
    lines: Vec<(Edge, bool, LineRead, Inward)>,
}

/// The compiled test "relates to `seed` along `edge`" of the rows of
/// `candidates`, as relations and a condition on `c`: the probe's tests
/// (`relates_test`), except the arm "encloses a reference to one of the
/// seed's symbols", read from the smaller side.  `parent_side`: the seed is
/// the candidates' parent.
fn relates(
    seed: &InstanceSet,
    parent_side: bool,
    edge: Edge,
    prefix: &str,
    candidates: &RelationName,
    vis: &EphVisibility,
) -> (Vec<Relation>, String) {
    let mut relations = Vec::new();
    let mut tests: Vec<String> = Vec::new();
    let extents = Relation::new(
        format!("{prefix}_extents"),
        EphSqlFragment::<diesel::sql_types::BigInt>::builder()
            .sql(
                "SELECT x.symbol AS symbol, x.object_id AS object_id, \
                        x.dfs_enter AS dfs_enter, x.dfs_exit AS dfs_exit, \
                        x.nesting_level AS nesting_level \
                 FROM index.symbol_instances x WHERE ",
            )
            .eph_visibility("x.layer", vis)
            .sql(" AND ")
            .in_set("x.id", seed)
            .build(),
    );
    let extents_name = extents.name().clone();
    relations.push(extents);
    if edge.has() {
        let held = Relation::new(
            format!("{prefix}_has"),
            containment::held_test(candidates, &extents_name, parent_side),
        );
        tests.push(held.name().holds("c.id", "id"));
        relations.push(held);
    }
    match (edge.refs(), parent_side) {
        (Some(test), true) => {
            let referred = Relation::new(
                format!("{prefix}_refs"),
                references_in::lateral_test(candidates, &extents_name, test, vis),
            );
            tests.push(referred.name().holds("c.symbol", "symbol"));
            relations.push(referred);
        }
        (Some(test), false) => {
            let steps =
                references_to::smaller_side_test(prefix, candidates, &extents_name, test, vis);
            let refers = steps.last().expect("a test step").name().clone();
            tests.push(refers.holds("c.id", "id"));
            relations.extend(steps);
        }
        (None, _) => {}
    }
    (relations, format!("({})", tests.join(" OR ")))
}

/// Steps in the making, with a counter for their names.
struct Steps<'a> {
    vis: &'a EphVisibility,
    budgets: WalkBudgets,
    limit: ReadLimit,
    relations: Vec<Relation>,
    next: usize,
    /// Rows the outer query returns besides the statements' rows, each
    /// `(tag, condition)`: tag 0 cuts every statement (a tested row left
    /// undecided), a negative tag `-t` the statement tagged `t` alone (a
    /// tested leaf whose stream ran past its budget).
    marks: Vec<(i64, String)>,
    /// What the read returns when the root kept no row (unit A5c), each
    /// `(fact, condition)`: see [`CoreFact`].
    facts: Vec<(CoreFact, String)>,
    /// The root's tag: its survivors are known empty when the facts are
    /// asked, so they are not asked.
    root: usize,
    /// The candidates of each statement walked to from its child, each
    /// `(tag, the child's tag, candidates)` ([`CoreBelow`]).
    below: Vec<(usize, usize, RelationName)>,
}

/// The rows of [`CoreBelow`] are tagged by their statement's tag plus this:
/// a statement's rows have its tag (a plan value, far smaller), the marks
/// and facts tag 0 or a negated tag.
const BELOW_TAG: i64 = 1 << 32;

/// `coalesce((<predicate>) AND NOT symbols.folded, false)` of `node`, over
/// the unaliased `symbols`, `symbol_instances`, `projects` and `objects`:
/// whether a row there is one of the statement's (its words, its hidden set,
/// its fold rule), never NULL.  What [`Steps::rows_of`] filters by, as a
/// column.
fn leaf_hit(node: &CoreNode, vis: &EphVisibility) -> relation::Spliced {
    let mut hit = relation::Spliced::new().sql("coalesce((");
    hit = match node.predicate.compose_current(vis) {
        Some(expr) => hit.part(expr),
        None => hit.sql("true"),
    };
    hit.sql(if node.unfolded_only {
        ") AND NOT symbols.folded, false)"
    } else {
        "), false)"
    })
}

impl Steps<'_> {
    fn name(&mut self, what: &str) -> String {
        self.next += 1;
        format!("core_{}_{what}", self.next)
    }

    fn push(&mut self, relation: Relation) -> RelationName {
        let out = relation.name().clone();
        self.relations.push(relation);
        out
    }

    /// A raw step over the read's own relations.
    fn raw(&mut self, what: &str, sql: String) -> RelationName {
        let name = self.name(what);
        self.push(Relation::new(
            name,
            EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                .sql(sql)
                .build(),
        ))
    }

    /// The `symbols ⋈ symbol_instances` rows of `node` that pass its
    /// predicate (and its fold rule), with the [`ROW_COLUMNS`].
    fn rows_of(&self, node: &CoreNode) -> CurrentIdQuery<'static> {
        let mut q = build_current_id_query(self.vis);
        if let Some(expr) = node.predicate.compose_current(self.vis) {
            q = q.filter(expr);
        }
        if node.unfolded_only {
            q = q.filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
                "NOT symbols.folded",
            ));
        }
        q
    }

    fn select_rows(
        q: CurrentIdQuery<'static>,
    ) -> Box<dyn diesel::query_builder::QueryFragment<Pg> + Send> {
        Box::new(q.select(diesel::dsl::sql::<(
            diesel::sql_types::BigInt,
            diesel::sql_types::BigInt,
            diesel::sql_types::Integer,
            diesel::sql_types::BigInt,
            diesel::sql_types::BigInt,
            diesel::sql_types::Integer,
        )>(ROW_COLUMNS)))
    }

    /// A statement's candidates when nothing is walked to it: its ids when
    /// given, else (the root) its own rows, bounded by
    /// [`WalkBudgets::root_rows`].
    fn own_candidates(&mut self, node: &CoreNode) -> RelationName {
        let name = self.name("candidates");
        let relation = match &node.given {
            Some(ids) => {
                let q = build_current_id_query(self.vis).filter(
                    InstanceSet::Ids(canonical_ids(ids.iter().copied()))
                        .holds("symbol_instances.id"),
                );
                Relation::new(name, Self::select_rows(q))
            }
            None => Relation::new(name, Self::select_rows(self.rows_of(node)))
                .bounded(bound(self.budgets.root_rows)),
        };
        self.push(relation)
    }

    /// The candidates of `node` reached from `seed_rows` (the candidates of
    /// the statement nearer the root, a step of this read) along `edge`: one
    /// bounded walk per kind of relation the edge accepts, each keeping its
    /// pairs, the rows they lead to unioned.  `seed_is_parent`: the seed's
    /// statement holds this one in its braces.
    fn walked_candidates(
        &mut self,
        node: &CoreNode,
        seed_rows: &RelationName,
        edge: Edge,
        seed_is_parent: bool,
    ) -> (RelationName, Vec<(PairKind, RelationName)>) {
        let mut arms: Vec<Box<dyn diesel::query_builder::QueryFragment<Pg> + Send>> = Vec::new();
        let mut walks = Vec::new();
        let vis = self.vis;
        let seed = &InstanceSet::Of(seed_rows.clone());
        if let Some(test) = edge.refs() {
            if seed_is_parent {
                // An extent walk: the symbols referred to from within the
                // seed's instances, each with the instance it is in.
                let name = self.name("walk_referred");
                let referred =
                    Relation::new(name, references_in::walk_referred_pairs(seed, test, vis))
                        .bounded(bound(self.budgets.extent_walk));
                let admits = referred.name().holds("symbols.id", "symbol");
                walks.push((PairKind::Referred, self.push(referred)));
                arms.push(Self::select_rows(
                    self.rows_of(node)
                        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&admits)),
                ));
            } else {
                // A walk from a target: the references to the seed's
                // symbols (fenced on the references), then the declarations
                // around them, whether or not the references were all read,
                // each with the symbol its reference names.
                let name = self.name("walk_points");
                let points =
                    Relation::new(name, references_to::walk_points_paired(seed, test, vis))
                        .bounded(bound(self.budgets.target_walk));
                let name = self.name("walk_referring");
                let around =
                    Relation::new(name, references_to::walk_referring_paired(&points, vis));
                let admits = instance_member_sql(around.name());
                self.push(points);
                walks.push((PairKind::Referring, self.push(around)));
                arms.push(Self::select_rows(
                    self.rows_of(node)
                        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&admits)),
                ));
            }
        }
        if edge.has() {
            let name = self.name(if seed_is_parent {
                "walk_held"
            } else {
                "walk_holding"
            });
            let related = Relation::new(
                name,
                containment::has_pairs_from_rows(seed_rows, seed_is_parent, vis),
            )
            .bounded(bound(self.budgets.extent_walk));
            let admits = instance_member_sql(related.name());
            walks.push((PairKind::Contained, self.push(related)));
            arms.push(Self::select_rows(
                self.rows_of(node)
                    .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&admits)),
            ));
        }
        let name = self.name("candidates");
        let candidates = self.push(Relation::new(name, relation::UnionOf::new(arms)));
        (candidates, walks)
    }

    /// INWARD: the survivors of `node` among its `candidates`: those with a
    /// kept pair to a survivor beyond each walked line, and that pass the
    /// test against the survivors beyond each line to rows read whole.
    fn inward(&mut self, node: &CoreNode, candidates: RelationName) -> Inward {
        let mut tests: Vec<String> = Vec::new();
        let mut lines = Vec::new();
        for line in &node.beyond {
            let tested = line
                .tested
                .filter(|_| node.given.is_some() && line.beyond_is_child)
                .filter(|_| line.node.beyond.is_empty() && line.node.given.is_none());
            if let Some(bounds) = tested {
                let decided = self.tested_line(&line.node, &candidates, line.edge, bounds);
                tests.push(decided.holds("c.id", "id"));
                lines.push((
                    line.edge,
                    true,
                    LineRead::Tested(line.node.clone()),
                    Inward {
                        tag: line.node.tag,
                        survivors: decided,
                        lines: Vec::new(),
                    },
                ));
            } else if line.node.given.is_some() {
                // Read whole by itself: its ids, bound; the line is a test.
                let beyond = self.own_candidates(&line.node);
                let beyond = self.inward(&line.node, beyond);
                let prefix = self.name("test");
                let (steps, test) = relates(
                    &InstanceSet::Of(beyond.survivors.clone()),
                    !line.beyond_is_child,
                    line.edge,
                    &prefix,
                    &candidates,
                    self.vis,
                );
                self.relations.extend(steps);
                tests.push(test);
                lines.push((line.edge, line.beyond_is_child, LineRead::Given, beyond));
            } else {
                let (beyond, walks) = self.walked_candidates(
                    &line.node,
                    &candidates,
                    line.edge,
                    line.beyond_is_child,
                );
                // Walked to from its child: what it can have below it.
                if !line.beyond_is_child {
                    self.below.push((line.node.tag, node.tag, beyond.clone()));
                }
                let beyond = self.inward(&line.node, beyond);
                let mut kept = Vec::new();
                let mut any = Vec::new();
                for (kind, walk) in walks {
                    let pairs = self.raw("kept", kind.kept(&walk, &beyond.survivors));
                    any.push(kind.near_has_pair(&pairs));
                    kept.push((kind, pairs));
                }
                tests.push(format!("({})", any.join(" OR ")));
                lines.push((
                    line.edge,
                    line.beyond_is_child,
                    LineRead::Walked(kept),
                    beyond,
                ));
            }
        }
        let survivors = if tests.is_empty() {
            candidates.clone()
        } else {
            self.raw(
                "survivors",
                format!(
                    "SELECT {ROW_OF_C} FROM {candidates} c WHERE {}",
                    tests.join(" AND ")
                ),
            )
        };
        self.ask_facts(node, &candidates, &survivors, &tests);
        Inward {
            tag: node.tag,
            survivors,
            lines,
        }
    }

    /// THE FACTS OF AN EMPTY CORE (unit A5c) about `node`, whose
    /// `candidates` and `survivors` are steps of this read and whose lines
    /// beyond have the `tests` (one per line, in order): asked of every
    /// statement with a line beyond it, the smallest set the engine's rule
    /// reads (`askld::statement::compiled::emptiness_note`).  A leaf is
    /// asked nothing (its survivors are its candidates and the rule needs
    /// neither); one line's "alone" is the survivors' fact and its
    /// "others" the candidates', two lines' "others" each the other's
    /// "alone", so neither is asked again.
    fn ask_facts(
        &mut self,
        node: &CoreNode,
        candidates: &RelationName,
        survivors: &RelationName,
        tests: &[String],
    ) {
        if tests.is_empty() {
            return;
        }
        let tag = node.tag;
        self.facts.push((
            CoreFact::Reaches(tag),
            format!("EXISTS (SELECT 1 FROM {candidates})"),
        ));
        if tag != self.root {
            self.facts.push((
                CoreFact::Holds(tag),
                format!("EXISTS (SELECT 1 FROM {survivors})"),
            ));
        }
        if tests.len() >= 2 {
            for (line, test) in tests.iter().enumerate() {
                self.facts.push((
                    CoreFact::Alone(tag, line),
                    format!("EXISTS (SELECT 1 FROM {candidates} c WHERE {test})"),
                ));
            }
        }
        if tests.len() >= 3 {
            for line in 0..tests.len() {
                let others: Vec<&str> = tests
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != line)
                    .map(|(_, t)| t.as_str())
                    .collect();
                self.facts.push((
                    CoreFact::Others(tag, line),
                    format!(
                        "EXISTS (SELECT 1 FROM {candidates} c WHERE {})",
                        others.join(" AND ")
                    ),
                ));
            }
        }
    }

    /// A LEAF TESTED PER ROW (unit A4f): the rows of `rows` (the candidates
    /// of a statement given by id) that relate along `edge` to some row of
    /// `leaf`, decided per row under `bounds`, as a step with an `id`
    /// column; a row left undecided is not in it, and the read is cut
    /// (a mark of tag 0).  See the module doc for the two rounds.
    fn tested_line(
        &mut self,
        leaf: &CoreNode,
        rows: &RelationName,
        edge: Edge,
        bounds: LeafTest,
    ) -> RelationName {
        let vis = self.vis;
        let k = bounds.per_row;
        let total = bounds.total;
        // ROUND 1, containment: each row's first k+1 held instances, the
        // first hit deciding.
        let held = if edge.has() {
            let name = self.name("tested_held");
            let body = relation::Spliced::new()
                .sql(format!(
                    "SELECT {ROW_OF_C}, h.held AS held, h.held_read AS held_read \
                     FROM {rows} c CROSS JOIN LATERAL "
                ))
                .part(containment::held_prefix_test(k, leaf_hit(leaf, vis), vis))
                .sql(" h");
            Some(self.push(Relation::new(name, body)))
        } else {
            None
        };
        let near = held.clone().unwrap_or_else(|| rows.clone());
        let held_cols = if held.is_some() {
            "c.held AS held, c.held_read AS held_read"
        } else {
            "0 AS held, 0::bigint AS held_read"
        };
        // ROUND 1, the references: each row's first k+1 references (of the
        // rows containment did not decide), their symbols tested once each.
        let tested = match edge.refs() {
            Some(test) => {
                let name = self.name("tested_pairs");
                let gate = if held.is_some() { "c.held <> 1" } else { "true" };
                let pairs = self.push(Relation::new(
                    name,
                    references_in::prefix_pairs_from_rows(&near, gate, k, test, vis),
                ));
                let hits = self.symbols_of_leaf("tested_hits", leaf, &pairs);
                let counts = self.raw(
                    "tested_counts",
                    format!("SELECT near AS id, count(*) AS n FROM {pairs} GROUP BY near"),
                );
                self.raw(
                    "tested",
                    format!(
                        "SELECT {ROW_OF_C}, {held_cols}, \
                         CASE WHEN {held_yes} THEN 0 WHEN c.id IN (SELECT id FROM {hits}) THEN 1 \
                         WHEN coalesce(n.n, 0) <= {k} THEN 0 ELSE -1 END AS refs, \
                         coalesce(n.n, 0) AS refs_read \
                         FROM {near} c LEFT JOIN {counts} n ON n.id = c.id",
                        held_yes = if held.is_some() { "c.held = 1" } else { "false" },
                    ),
                )
            }
            None => self.raw(
                "tested",
                format!("SELECT {ROW_OF_C}, {held_cols}, 0 AS refs, 0::bigint AS refs_read FROM {near} c"),
            ),
        };
        // ROUND 2: what the rows round 1 DECIDED on an arm did not read of
        // that arm's budget is given to the rows it left undecided there:
        // their rows on the arm are COUNTED to it first (no predicate, so a
        // read of the index alone), and walked together, from their start,
        // only when they fit it; otherwise they stay undecided.  Not what
        // all of round 1 read: the prefixes of the undecided rows are read
        // again, and charged to round 1 they would cut a test whose walk
        // fits the budget (`dir("/linux/sound/soc/codecs") { some mod }`:
        // 213,754 references in round 1, 189 rows undecided whose
        // references, prefixes included, are more than the 286,246 left;
        // the walk of all 716 rows fits 500,000).  So a test is cut only
        // where the line's walk would be: the undecided rows' rows are at
        // most the walk's less what the decided rows read.  And not walked
        // past the budget to learn it: where they do not fit (the line's
        // walk is past its budget), the count stops at what is left, and
        // the walk, which tests each row against the leaf, is not made
        // (`dir(".../asic_reg/dcn") { some mod }`: 435,228 held instances
        // walked to the budget took the read from 0.73 to 1.55 s).
        let left = |arm: &str, other: &str| {
            format!(
                "greatest({total} - (SELECT coalesce(sum({arm}_read), 0) FROM {tested} \
                 WHERE NOT ({arm} = -1 AND {other} <> 1)), 0)"
            )
        };
        let open = "c.held <> 1 AND c.refs <> 1";
        let mut yes = vec![format!(
            "SELECT c.id AS id FROM {tested} c WHERE c.held = 1 OR c.refs = 1"
        )];
        let mut undecided = Vec::new();
        if edge.has() {
            let rows_open = self.raw(
                "open_held",
                format!("SELECT {ROW_OF_C} FROM {tested} c WHERE c.held = -1 AND {open}"),
            );
            let left = left("held", "refs");
            let name = self.name("count_held");
            let counted = self.push(Relation::new(
                name,
                relation::Spliced::new()
                    .sql("SELECT count(*) AS n FROM (")
                    .part(containment::held_count_from_rows(&rows_open, vis))
                    .sql(format!(" LIMIT {left} + 1) x")),
            ));
            let fits = format!("(SELECT n FROM {counted}) <= {left}");
            let name = self.name("second_held");
            let body = containment::held_hits_from_rows(&rows_open, leaf_hit(leaf, vis), vis)
                .sql(format!(" AND {fits} LIMIT {left} + 1"));
            let second = self.push(Relation::new(name, body));
            yes.push(format!("SELECT w.near AS id FROM {second} w WHERE w.hit"));
            undecided.push(format!("(c.held = -1 AND NOT {fits})"));
        }
        if let Some(test) = edge.refs() {
            let rows_open = self.raw(
                "open_refs",
                format!("SELECT {ROW_OF_C} FROM {tested} c WHERE c.refs = -1 AND {open}"),
            );
            let left = left("refs", "held");
            let name = self.name("count_refs");
            let counted = self.push(Relation::new(
                name,
                relation::Spliced::new()
                    .sql("SELECT count(*) AS n FROM (")
                    .part(references_in::walk_referred_pairs(
                        &InstanceSet::Of(rows_open.clone()),
                        test,
                        vis,
                    ))
                    .sql(format!(" LIMIT {left} + 1) x")),
            ));
            let fits = format!("(SELECT n FROM {counted}) <= {left}");
            let name = self.name("second_refs");
            let body = relation::Spliced::new()
                .part(references_in::walk_referred_pairs(
                    &InstanceSet::Of(rows_open),
                    test,
                    vis,
                ))
                .sql(format!(" AND {fits} LIMIT {left} + 1"));
            let second = self.push(Relation::new(name, body));
            let hits = self.symbols_of_leaf("second_hits", leaf, &second);
            yes.push(format!("SELECT id FROM {hits}"));
            undecided.push(format!("(c.refs = -1 AND NOT {fits})"));
        }
        let decided = self.raw(
            "decided",
            yes.iter()
                .map(|arm| format!("({arm})"))
                .collect::<Vec<_>>()
                .join(" UNION "),
        );
        // A row neither side decided: dropped, and the core is a lower bound.
        self.marks.push((
            0,
            format!(
                "EXISTS (SELECT 1 FROM {tested} c WHERE {open} AND \
                 c.id NOT IN (SELECT id FROM {decided}) AND ({}))",
                undecided.join(" OR ")
            ),
        ));
        decided
    }

    /// The `near` rows of the pairs `pairs` (`near`, `symbol`) whose symbol
    /// is one of `leaf`'s, as `id`: each distinct symbol tested once against
    /// the leaf's rows ([`Self::rows_of`]).
    fn symbols_of_leaf(
        &mut self,
        what: &str,
        leaf: &CoreNode,
        pairs: &RelationName,
    ) -> RelationName {
        // The matching symbols are a step of their own: as an `IN` over the
        // pairs, the planner tested them again for every pair (383,670
        // times, 722 ms, `mod("amdgpu") { some mod }`'s second round).
        let name = self.name(&format!("{what}_symbols"));
        let leaf_rows = self
            .rows_of(leaf)
            .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
                "symbols.id = d.symbol",
            ));
        let symbols = self.push(Relation::new(
            name,
            relation::Spliced::new()
                .sql(format!(
                    "SELECT d.symbol AS symbol FROM (SELECT DISTINCT symbol FROM {pairs}) d \
                     WHERE EXISTS ("
                ))
                .part(leaf_rows)
                .sql(")"),
        ));
        self.raw(
            what,
            format!(
                "SELECT DISTINCT p.near AS id FROM {pairs} p \
                 WHERE p.symbol IN (SELECT symbol FROM {symbols})"
            ),
        )
    }

    /// BACK OUT, a tested leaf (unit A4f): its rows streamed from `out`
    /// (the rows kept of the nearer statement) to the read cap: what the
    /// outermost of them hold (each held instance is reached from one), then
    /// the instances of what any of them refers to that none of them holds,
    /// each arm bounded by the extent budget.  A stream cut by its budget
    /// before the cap cuts the leaf alone (a negative mark).
    fn tested_out(&mut self, leaf: &CoreNode, edge: Edge, out: &RelationName) -> RelationName {
        let vis = self.vis;
        let budget = bound(self.budgets.extent_walk);
        let mut arms: Vec<Box<dyn diesel::query_builder::QueryFragment<Pg> + Send>> = Vec::new();
        let mut walks = Vec::new();
        let outermost = if edge.has() {
            let outermost = self.raw(
                "outermost",
                format!(
                    "SELECT {ROW_OF_C} FROM {out} c WHERE NOT EXISTS (SELECT 1 FROM {out} d \
                     WHERE d.object_id = c.object_id AND {})",
                    crate::db_diesel::fragments::contains("d", "c")
                ),
            );
            let name = self.name("stream_held");
            let body = containment::held_hits_from_rows(&outermost, leaf_hit(leaf, vis), vis)
                .sql(format!(" LIMIT {}", budget + 1));
            let held = self.push(Relation::new(name, body));
            arms.push(Box::new(
                relation::Spliced::new()
                    .sql(format!("SELECT {ROW_OF_C} FROM {held} c WHERE c.hit")),
            ));
            walks.push(held);
            Some(outermost)
        } else {
            None
        };
        if let Some(test) = edge.refs() {
            let name = self.name("stream_referred");
            let body = relation::Spliced::new()
                .part(references_in::walk_referred_pairs(
                    &InstanceSet::Of(out.clone()),
                    test,
                    vis,
                ))
                .sql(format!(" LIMIT {}", budget + 1));
            let referred = self.push(Relation::new(name, body));
            let mut q = self
                .rows_of(leaf)
                .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
                    &referred.holds("symbols.id", "symbol"),
                ));
            if let Some(outermost) = &outermost {
                q = q.filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&format!(
                    "NOT EXISTS (SELECT 1 FROM {outermost} h \
                     WHERE h.object_id = symbol_instances.object_id AND {})",
                    crate::db_diesel::fragments::contains("h", "symbol_instances")
                )));
            }
            arms.push(Self::select_rows(q));
            walks.push(referred);
        }
        let name = self.name("out");
        let mut body = relation::Spliced::new().sql(format!("SELECT {ROW_OF_C} FROM ("));
        for (i, arm) in arms.into_iter().enumerate() {
            body = body
                .sql(if i == 0 { "(" } else { " UNION ALL (" })
                .part(arm)
                .sql(")");
        }
        let leaf_out = self.push(Relation::new(
            name,
            body.sql(format!(") c LIMIT {}", self.limit.get())),
        ));
        let past: Vec<String> = walks
            .iter()
            .map(|w| format!("(SELECT count(*) FROM {w}) > {budget}"))
            .collect();
        self.marks.push((
            -(leaf.tag as i64),
            format!(
                "(SELECT count(*) FROM {leaf_out}) < {} AND ({})",
                self.limit.get(),
                past.join(" OR ")
            ),
        ));
        leaf_out
    }

    /// BACK OUT: the rows kept of each statement beyond `near`, whose rows
    /// kept are `out`: its survivors that pair with (or pass the test
    /// against) them, to the read cap.  Pushes `(tag, out)` in pre-order.
    fn outward(&mut self, near: Inward, out: RelationName, kept: &mut Vec<(usize, RelationName)>) {
        kept.push((near.tag, out.clone()));
        for (edge, beyond_is_child, read, beyond) in near.lines {
            if let LineRead::Tested(leaf) = &read {
                let leaf_out = self.tested_out(leaf, edge, &out);
                kept.push((beyond.tag, leaf_out));
                continue;
            }
            let test = match read {
                LineRead::Tested(_) => unreachable!("streamed above"),
                LineRead::Walked(pairs) => {
                    let any: Vec<String> = pairs
                        .iter()
                        .map(|(kind, pairs)| kind.far_pairs_with(pairs, &out))
                        .collect();
                    format!("({})", any.join(" OR "))
                }
                LineRead::Given => {
                    // The near statement is the parent when the one beyond
                    // is its child.
                    let prefix = self.name("test");
                    let (steps, test) = relates(
                        &InstanceSet::Of(out.clone()),
                        beyond_is_child,
                        edge,
                        &prefix,
                        &beyond.survivors,
                        self.vis,
                    );
                    self.relations.extend(steps);
                    test
                }
            };
            let beyond_out = self.raw(
                "out",
                format!(
                    "SELECT {ROW_OF_C} FROM {} c WHERE {test} LIMIT {}",
                    beyond.survivors,
                    self.limit.get()
                ),
            );
            self.outward(beyond, beyond_out, kept);
        }
    }
}

/// A budget as the relation takes it.
fn bound(rows: u64) -> i64 {
    i64::try_from(rows).unwrap_or(i64::MAX - 1)
}

/// The outer query of a compiled read: `(statement tag, id)` rows.
pub(super) struct CoreOut {
    sql: String,
}

impl diesel::query_builder::QueryId for CoreOut {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl diesel::query_builder::Query for CoreOut {
    type SqlType = (diesel::sql_types::BigInt, diesel::sql_types::BigInt);
}

impl diesel::query_builder::QueryFragment<Pg> for CoreOut {
    fn walk_ast<'b>(
        &'b self,
        mut out: diesel::query_builder::AstPass<'_, 'b, Pg>,
    ) -> diesel::QueryResult<()> {
        out.push_sql(&self.sql);
        Ok(())
    }
}

impl CoreRead {
    /// The read as SQL under `vis`, each statement's rows read to `limit`.
    pub(super) fn render(&self, vis: &EphVisibility, limit: ReadLimit) -> With<CoreOut> {
        let mut steps = Steps {
            vis,
            budgets: self.budgets,
            limit,
            relations: Vec::new(),
            next: 0,
            marks: Vec::new(),
            facts: Vec::new(),
            root: self.root.tag,
            below: Vec::new(),
        };
        let candidates = steps.own_candidates(&self.root);
        let root = steps.inward(&self.root, candidates);
        let root_out = steps.raw(
            "out",
            format!(
                "SELECT {ROW_OF_C} FROM {} c LIMIT {}",
                root.survivors,
                limit.get()
            ),
        );
        let mut kept = Vec::new();
        steps.outward(root, root_out.clone(), &mut kept);
        // The facts, behind the gate: asked only when the root kept no row,
        // the gate first so that a core that is not empty reads none of them.
        let gate = format!("NOT EXISTS (SELECT 1 FROM {root_out})");
        let sql =
            kept.iter()
                .map(|(tag, out)| {
                    format!("(SELECT {tag}::bigint AS statement, c.id AS id FROM {out} c)")
                })
                .chain(steps.below.iter().map(|(tag, _, candidates)| {
                    format!(
                        "(SELECT {}::bigint AS statement, c.id AS id FROM {candidates} c LIMIT {})",
                        BELOW_TAG + *tag as i64,
                        limit.get()
                    )
                }))
                .chain(
                    steps.marks.iter().map(|(tag, when)| {
                        format!("(SELECT ({tag})::bigint, 0::bigint WHERE {when})")
                    }),
                )
                .chain(steps.facts.iter().map(|(fact, when)| {
                    let (tag, code) = fact.row();
                    format!("(SELECT ({tag})::bigint, {code}::bigint WHERE {gate} AND {when})")
                }))
                .collect::<Vec<_>>()
                .join(" UNION ALL ");
        With::new(steps.relations, CoreOut { sql })
            .or_overflow_row(format!("0::bigint, {}::bigint", relation::PROBE_OVERFLOW))
    }

    /// The read's SQL under `eph`'s combined visibility with its binds
    /// (`diesel::debug_query`): what the plan corpus explains on dev.
    pub fn debug_sql(&self, eph: &EphContext) -> String {
        let vis = EphVisibility::combined(eph);
        format!(
            "{}",
            diesel::debug_query::<Pg, _>(&self.render(&vis, ReadLimit::of(eph)))
        )
    }
}

impl CoreRows {
    /// What the `(tag, id)` rows of `read` under `limit` say: each
    /// statement's ids, and whether they are a lower bound.
    fn of(read: &CoreRead, limit: ReadLimit, rows: &[(i64, i64)]) -> Self {
        let overflow = rows.iter().any(|(tag, _)| *tag == 0);
        // A negative tag with id 0 marks the statement it negates cut by
        // itself (a tested leaf whose stream ran past its budget); with a
        // positive id it is a fact of an empty core.
        let marked: HashSet<usize> = rows
            .iter()
            .filter(|(tag, id)| *tag < 0 && *id == 0)
            .map(|(tag, _)| tag.unsigned_abs() as usize)
            .collect();
        let mut by_tag: HashMap<usize, Vec<i64>> = HashMap::new();
        let mut below_of: HashMap<usize, Vec<i64>> = HashMap::new();
        for (tag, id) in rows {
            if *tag >= BELOW_TAG {
                below_of
                    .entry((*tag - BELOW_TAG) as usize)
                    .or_default()
                    .push(*id);
            } else if *tag > 0 {
                by_tag.entry(*tag as usize).or_default().push(*id);
            }
        }
        // The statements walked to from their child, as the read walked to
        // them (`Steps::inward`: a line toward a parent is never tested).
        let mut below = Vec::new();
        fn walked_up(
            node: &CoreNode,
            overflow: bool,
            limit: ReadLimit,
            below_of: &mut HashMap<usize, Vec<i64>>,
            below: &mut Vec<CoreBelow>,
        ) {
            for line in &node.beyond {
                if !line.beyond_is_child && line.node.given.is_none() {
                    let ids = below_of.remove(&line.node.tag).unwrap_or_default();
                    below.push(CoreBelow {
                        tag: line.node.tag,
                        from: node.tag,
                        cut: overflow || limit.is_cut(ids.len()),
                        ids: Set::canonical(SymbolInstanceId::all(ids)),
                    });
                }
                walked_up(&line.node, overflow, limit, below_of, below);
            }
        }
        walked_up(&read.root, overflow, limit, &mut below_of, &mut below);
        let mut kept = Vec::new();
        struct Walk<'a> {
            overflow: bool,
            marked: &'a HashSet<usize>,
            limit: ReadLimit,
        }
        fn walk(
            node: &CoreNode,
            near_cut: bool,
            how: &Walk<'_>,
            by_tag: &mut HashMap<usize, Vec<i64>>,
            kept: &mut Vec<CoreKept>,
        ) {
            let ids = by_tag.remove(&node.tag).unwrap_or_default();
            let cut = how.overflow
                || near_cut
                || how.limit.is_cut(ids.len())
                || how.marked.contains(&node.tag);
            kept.push(CoreKept {
                tag: node.tag,
                ids: Set::canonical(SymbolInstanceId::all(ids)),
                cut,
            });
            for line in &node.beyond {
                walk(&line.node, cut, how, by_tag, kept);
            }
        }
        let how = Walk {
            overflow,
            marked: &marked,
            limit,
        };
        walk(&read.root, false, &how, &mut by_tag, &mut kept);
        let held: HashSet<CoreFact> = rows
            .iter()
            .filter_map(|&(tag, code)| CoreFact::of_row(tag, code))
            .collect();
        let fact_rows = rows
            .iter()
            .filter(|&&(tag, code)| CoreFact::of_row(tag, code).is_some())
            .count();
        let facts = kept[0].ids.ids().is_empty().then(|| {
            let mut lines = HashMap::new();
            fn count(node: &CoreNode, lines: &mut HashMap<usize, usize>) {
                lines.insert(node.tag, node.beyond.len());
                for line in &node.beyond {
                    count(&line.node, lines);
                }
            }
            count(&read.root, &mut lines);
            CoreFacts {
                root: read.root.tag,
                lines,
                held,
            }
        });
        CoreRows {
            kept,
            below,
            facts,
            fact_rows,
        }
    }
}

impl Index {
    /// The compiled read of a core ([`CoreRead`]), each statement's rows read
    /// to the request's read cap, under the request's combined visibility.
    pub async fn read_core(&self, read: &CoreRead, eph: &EphContext) -> Result<CoreRows> {
        let _span = tracing::info_span!("read_core").entered();
        let vis = EphVisibility::combined(eph);
        let limit = ReadLimit::of(eph);
        // Loaded without a traced limit: the read has one `LIMIT` per
        // statement, not one for its rows, and a trace that compared the
        // rows of every statement together with one statement's limit would
        // call a whole read cut.  Each statement's cut is in `CoreRows`.
        let rows: std::sync::Arc<Vec<(i64, i64)>> =
            self.cached_load(read.render(&vis, limit)).await?;
        Ok(CoreRows::of(read, limit, &rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_diesel::ExactNameMixin;

    fn eph() -> EphContext {
        EphContext::rooted(vec![RootLayer {
            project_id: 1,
            id: 424242,
            name: "p1".to_string(),
            hash: vec![0x42; 32],
        }])
    }

    fn text<Q: diesel::query_builder::QueryFragment<Pg>>(query: &Q) -> String {
        format!("{}", diesel::debug_query::<Pg, _>(query))
    }

    fn named(name: &str) -> NodePredicate {
        NodePredicate::leaf(ExactNameMixin::new(name))
    }

    fn node(tag: usize, predicate: NodePredicate, beyond: Vec<CoreLine>) -> CoreNode {
        CoreNode {
            tag,
            predicate,
            unfolded_only: false,
            given: None,
            beyond,
        }
    }

    const BUDGETS: WalkBudgets = WalkBudgets {
        target_walk: 30_000,
        extent_walk: 500_000,
        root_rows: 500_000,
    };

    fn ids(raw: &[i64]) -> Vec<SymbolInstanceId> {
        SymbolInstanceId::all(raw.iter().copied())
    }

    /// `"a" { func { "b" } }` from the root `"a"`: the root's own rows
    /// bounded by the extent budget, the middle walked from them, `"b"`
    /// walked from the middle, every walk keeping its pairs; inward, each
    /// statement keeps the candidates with a pair to a survivor beyond (no
    /// test back against a walked set); back out, each statement's
    /// survivors that pair with the rows kept of its neighbour, to the read
    /// cap; one output, tagged by statement.  Nothing is guarded by a
    /// completeness test, every bounded step reports its overflow, and no
    /// order is paid.
    #[test]
    fn a_core_is_one_read_that_keeps_the_pairs_of_its_walks() {
        let eph = eph();
        let vis = EphVisibility::combined(&eph);
        let read = CoreRead {
            root: node(
                1,
                named("a"),
                vec![CoreLine {
                    tested: None,
                    edge: Edge::EVERY_REFERENCE,
                    beyond_is_child: true,
                    node: CoreNode {
                        unfolded_only: true,
                        ..node(
                            2,
                            NodePredicate::and(vec![]),
                            vec![CoreLine {
                                tested: None,
                                edge: Edge::EVERY_REFERENCE,
                                beyond_is_child: true,
                                node: node(3, named("b"), vec![]),
                            }],
                        )
                    },
                }],
            ),
            budgets: BUDGETS,
        };
        let sql = text(&read.render(&vis, ReadLimit::one_more_than(8)));
        assert!(
            sql.starts_with("WITH core_1_candidates AS MATERIALIZED (SELECT "),
            "{sql}"
        );
        assert!(
            sql.contains(" LIMIT 500001) "),
            "the root is bounded: {sql}"
        );
        for step in [
            ", core_2_walk_referred AS MATERIALIZED (SELECT pd.id AS near, sr.to_symbol AS symbol ",
            ", core_3_candidates AS MATERIALIZED ((",
            ", core_4_walk_referred AS MATERIALIZED (SELECT pd.id AS near, ",
            ", core_5_candidates AS MATERIALIZED ((",
            ", core_6_kept AS MATERIALIZED (SELECT DISTINCT w.near AS near, w.symbol AS symbol \
               FROM core_4_walk_referred w WHERE w.symbol IN (SELECT symbol FROM core_5_candidates))",
            ", core_7_survivors AS MATERIALIZED (SELECT c.symbol AS symbol, c.id AS id, \
               c.object_id AS object_id, c.dfs_enter AS dfs_enter, c.dfs_exit AS dfs_exit, \
               c.nesting_level AS nesting_level FROM core_3_candidates c \
               WHERE (c.id IN (SELECT near FROM core_6_kept)))",
            ", core_8_kept AS MATERIALIZED (SELECT DISTINCT w.near AS near, w.symbol AS symbol \
               FROM core_2_walk_referred w WHERE w.symbol IN (SELECT symbol FROM core_7_survivors))",
            ", core_9_survivors AS MATERIALIZED (",
            ", core_10_out AS MATERIALIZED (SELECT c.symbol AS symbol, c.id AS id, \
               c.object_id AS object_id, c.dfs_enter AS dfs_enter, c.dfs_exit AS dfs_exit, \
               c.nesting_level AS nesting_level FROM core_9_survivors c LIMIT 9)",
            "FROM core_7_survivors c WHERE (c.symbol IN (SELECT w.symbol FROM core_8_kept w \
               WHERE w.near IN (SELECT id FROM core_10_out))) LIMIT 9)",
            "FROM core_5_candidates c WHERE (c.symbol IN (SELECT w.symbol FROM core_6_kept w \
               WHERE w.near IN (SELECT id FROM core_11_out))) LIMIT 9)",
            "((SELECT 1::bigint AS statement, c.id AS id FROM core_10_out c) \
               UNION ALL (SELECT 2::bigint AS statement, c.id AS id FROM core_11_out c) \
               UNION ALL (SELECT 3::bigint AS statement, c.id AS id FROM core_12_out c) \
               UNION ALL (SELECT (-2)::bigint, 1::bigint WHERE NOT EXISTS (SELECT 1 FROM core_10_out) ",
            ") UNION ALL (SELECT 0::bigint, 0::bigint WHERE ",
        ] {
            let step = step.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(sql.contains(&step), "{step}: {sql}");
        }
        assert!(
            !sql.contains("LATERAL") && !sql.contains("_test_"),
            "no line is tested back against a walked set: {sql}"
        );
        assert_eq!(sql.matches("NOT symbols.folded").count(), 1, "{sql}");
        assert!(!sql.contains("<= 500000"), "nothing is guarded: {sql}");
        assert!(!sql.contains("ORDER BY"), "{sql}");
        let missing = crate::db_diesel::sql::layers_named::unnamed_layers(&sql);
        assert!(missing.is_empty(), "{missing:?}: {sql}");
    }

    /// A statement read whole by itself is not walked to but bound, and its
    /// line is a test both ways: inward the nearer statement's candidates
    /// against it, back out it against the rows kept of the nearer one.
    /// "Encloses a reference to one of these symbols" is read from the
    /// smaller side; a walk from a target keeps the symbol its reference
    /// names, a walk along containment the instance it started from.
    #[test]
    fn a_line_to_rows_read_whole_is_a_test_both_ways() {
        let eph = eph();
        let vis = EphVisibility::combined(&eph);
        let read = CoreRead {
            root: CoreNode {
                given: Some(ids(&[3, 1, 2])),
                ..node(
                    1,
                    named("a"),
                    vec![CoreLine {
                        tested: None,
                        edge: Edge::ALL,
                        beyond_is_child: false,
                        node: node(
                            2,
                            NodePredicate::and(vec![]),
                            vec![CoreLine {
                                tested: None,
                                edge: Edge::ALL,
                                beyond_is_child: false,
                                node: CoreNode {
                                    given: Some(ids(&[9, 8])),
                                    ..node(3, named("b"), vec![])
                                },
                            }],
                        ),
                    }],
                )
            },
            budgets: BUDGETS,
        };
        let sql = text(&read.render(&vis, ReadLimit::one_more_than(4)));
        let holding = format!(
            "{} JOIN index.symbols os ON os.id = o.symbol WHERE ",
            crate::db_diesel::fragments::contains("o", "c")
        );
        assert!(sql.contains(&holding), "{holding}: {sql}");
        for step in [
            "core_2_walk_points AS MATERIALIZED (SELECT sr.to_symbol AS near_symbol, ",
            " LIMIT 30001) ",
            "core_3_walk_referring AS MATERIALIZED (SELECT pt.near_symbol AS near_symbol, \
               pd.symbol AS symbol, pd.id AS id FROM core_2_walk_points pt ",
            // Containment walked from the step's own columns (A4d).
            "core_4_walk_holding AS MATERIALIZED (SELECT c.id AS near, o.symbol AS symbol, \
               o.id AS id FROM core_1_candidates c JOIN index.symbol_instances o \
               ON o.object_id = c.object_id AND ",
            // Inward: the middle's candidates against `b`, which is their
            // parent: the probe's tests.
            "core_7_test_extents AS MATERIALIZED (",
            "core_7_test_has AS MATERIALIZED (",
            "core_7_test_refs AS MATERIALIZED (SELECT d.symbol AS symbol ",
            // The root against the middle by the pairs.
            "WHERE (c.symbol IN (SELECT near_symbol FROM core_9_kept) \
               OR c.id IN (SELECT near FROM core_10_kept))",
            // Back out: `b` against the rows kept of the middle, its child:
            // the smaller side.
            "core_14_test_probes AS MATERIALIZED (SELECT (SELECT count(*) FROM core_6_candidates) \
               * (SELECT count(DISTINCT symbol) FROM core_14_test_extents) AS probes)",
            "core_14_test_visits AS MATERIALIZED (SELECT count(*) AS refs FROM (SELECT 1 ",
            "LIMIT (SELECT probes FROM core_14_test_probes) + 1) x)",
            "core_14_test_refs AS MATERIALIZED ((SELECT c.id AS id FROM \
               (SELECT DISTINCT symbol FROM core_14_test_extents) n \
               JOIN index.symbol_refs sr ON sr.to_symbol = n.symbol JOIN core_6_candidates c ON ",
            "WHERE NOT ((SELECT refs FROM core_14_test_visits) <= (SELECT probes FROM core_14_test_probes))))",
        ] {
            let step = step.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(sql.contains(&step), "{step}: {sql}");
        }
        let binds = sql.split("-- binds: ").nth(1).expect("binds");
        assert!(
            binds.contains("[1, 2, 3]") && binds.contains("[8, 9]"),
            "{binds}"
        );
        assert!(!sql.contains("ORDER BY"), "{sql}");
        let missing = crate::db_diesel::sql::layers_named::unnamed_layers(&sql);
        assert!(missing.is_empty(), "{missing:?}: {sql}");
    }

    /// The overflow row cuts every statement and their rows stay; a
    /// statement that came back with as many rows as its limit is cut, and
    /// so is every statement read back out from it, not its siblings.
    #[test]
    fn a_cut_read_keeps_its_rows_as_a_lower_bound() {
        let leaf = |tag| node(tag, named("x"), vec![]);
        let line = |n| CoreLine {
            tested: None,
            edge: Edge::ALL,
            beyond_is_child: true,
            node: n,
        };
        // 1 { 2 { 3 } ; 4 }
        let read = CoreRead {
            root: node(
                1,
                named("x"),
                vec![
                    line(node(2, named("x"), vec![line(leaf(3))])),
                    line(leaf(4)),
                ],
            ),
            budgets: BUDGETS,
        };
        let limit = ReadLimit::one_more_than(2);
        let cuts = |rows: &[(i64, i64)]| {
            CoreRows::of(&read, limit, rows)
                .kept
                .iter()
                .map(|k| (k.tag, k.ids.ids().len(), k.cut))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            cuts(&[(1, 5), (2, 6), (3, 7), (4, 8)]),
            vec![(1, 1, false), (2, 1, false), (3, 1, false), (4, 1, false)]
        );
        assert_eq!(
            cuts(&[(1, 5), (2, 6), (2, 9), (2, 10), (3, 7), (4, 8)]),
            vec![(1, 1, false), (2, 3, true), (3, 1, true), (4, 1, false)]
        );
        assert_eq!(
            cuts(&[(1, 5), (0, relation::PROBE_OVERFLOW), (4, 8)]),
            vec![(1, 1, true), (2, 0, true), (3, 0, true), (4, 1, true)]
        );
        // A negative mark cuts its statement alone (a tested leaf whose
        // stream ran past its budget).
        assert_eq!(
            cuts(&[(1, 5), (2, 6), (3, 7), (4, 8), (-4, 0)]),
            vec![(1, 1, false), (2, 1, false), (3, 1, false), (4, 1, true)]
        );
    }

    /// A LEAF TESTED PER ROW (unit A4f): the given parent's rows decided
    /// per row (a prefix of `per_row + 1` rows per arm, then a second round
    /// bounded by what the first did not read), the leaf streamed from the
    /// rows kept to the read cap, each stream arm bounded by the extent
    /// budget; a mark of tag 0 for a row left undecided, a negative one for
    /// a stream past its budget; no walk of the line to the budget, no
    /// order, every layered table naming its layers.  A line marked tested
    /// from a parent that is not given is walked.
    #[test]
    fn a_tested_leaf_is_decided_per_row_and_streamed_to_the_cap() {
        let eph = eph();
        let vis = EphVisibility::combined(&eph);
        let read = |given: Option<Vec<SymbolInstanceId>>| CoreRead {
            root: CoreNode {
                given,
                ..node(
                    1,
                    named("a"),
                    vec![CoreLine {
                        edge: Edge::ALL,
                        beyond_is_child: true,
                        node: CoreNode {
                            unfolded_only: true,
                            ..node(2, NodePredicate::and(vec![]), vec![])
                        },
                        tested: Some(LeafTest {
                            per_row: 7,
                            total: 21,
                        }),
                    }],
                )
            },
            budgets: BUDGETS,
        };
        let sql = text(&read(Some(ids(&[1, 2, 3]))).render(&vis, ReadLimit::one_more_than(4)));
        for step in [
            "core_2_tested_held AS MATERIALIZED (SELECT c.symbol AS symbol, ",
            " LIMIT 8) UNION ALL (SELECT NULL::boolean)) y) z WHERE z.hit IS NOT FALSE OR z.rn > 7 LIMIT 1) h",
            "core_3_tested_pairs AS MATERIALIZED (SELECT c.id AS near, x.symbol AS symbol FROM core_2_tested_held c CROSS JOIN LATERAL",
            " LIMIT 8) x WHERE c.held <> 1)",
            "greatest(21 - (SELECT coalesce(sum(held_read), 0) FROM core_7_tested \
               WHERE NOT (held = -1 AND refs <> 1)), 0)",
            "greatest(21 - (SELECT coalesce(sum(refs_read), 0) FROM core_7_tested \
               WHERE NOT (refs = -1 AND held <> 1)), 0)",
            "core_9_count_held AS MATERIALIZED (SELECT count(*) AS n FROM (SELECT 1 FROM core_8_open_held c ",
            "AND (SELECT n FROM core_9_count_held) <= greatest(",
            "FROM core_1_candidates c WHERE c.id IN (SELECT id FROM core_16_decided))",
            " LIMIT 500001)",
            ") c LIMIT 5)",
            "(SELECT (0)::bigint, 0::bigint WHERE EXISTS (SELECT 1 FROM core_7_tested c",
            "(SELECT (-2)::bigint, 0::bigint WHERE (SELECT count(*) FROM core_22_out) < 5 AND ",
            "AND NOT symbols.folded, false)",
        ] {
            let step = step.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(sql.contains(&step), "{step}: {sql}");
        }
        assert!(
            !sql.contains("walk_referred AS") && !sql.contains("walk_held AS"),
            "the line is not walked: {sql}"
        );
        assert!(!sql.contains("ORDER BY"), "{sql}");
        let missing = crate::db_diesel::sql::layers_named::unnamed_layers(&sql);
        assert!(missing.is_empty(), "{missing:?}: {sql}");
        let walked = text(&read(None).render(&vis, ReadLimit::one_more_than(4)));
        assert!(
            walked.contains("walk_referred AS") && !walked.contains("tested"),
            "{walked}"
        );
    }

    /// THE FACTS OF AN EMPTY CORE (unit A5c): asked of every statement with
    /// a line beyond it, each behind the gate on the root's rows, the gate
    /// written first; nothing ordered, every layered table naming its
    /// layers.
    #[test]
    fn the_facts_of_an_empty_core_are_behind_the_gate() {
        let eph = eph();
        let vis = EphVisibility::combined(&eph);
        let line = |n| CoreLine {
            tested: None,
            edge: Edge::ALL,
            beyond_is_child: true,
            node: n,
        };
        // 1 { 2 { 3 } ; 4 ; 5 }
        let read = CoreRead {
            root: node(
                1,
                named("a"),
                vec![
                    line(node(2, named("b"), vec![line(node(3, named("c"), vec![]))])),
                    line(node(4, named("d"), vec![])),
                    line(node(5, named("e"), vec![])),
                ],
            ),
            budgets: BUDGETS,
        };
        let sql = text(&read.render(&vis, ReadLimit::one_more_than(8)));
        let gate = "WHERE NOT EXISTS (SELECT 1 FROM core_";
        // Statement 2 (one line): reaches and holds; statement 1 (the root,
        // three lines): reaches, alone and others per line; the leaves
        // nothing.
        for (tag, code) in [
            (-2, 1),
            (-2, 2),
            (-1, 1),
            (-1, 3),
            (-1, 5),
            (-1, 7),
            (-1, 4),
            (-1, 6),
            (-1, 8),
        ] {
            let row = format!("(SELECT ({tag})::bigint, {code}::bigint {gate}");
            assert!(sql.contains(&row), "{row}: {sql}");
        }
        for absent in [
            "(SELECT (-1)::bigint, 2::bigint",
            "(SELECT (-3)::bigint",
            "(SELECT (-4)::bigint",
            "(SELECT (-5)::bigint",
        ] {
            assert!(!sql.contains(absent), "{absent}: {sql}");
        }
        assert_eq!(sql.matches(gate).count(), 9, "{sql}");
        assert!(!sql.contains("ORDER BY"), "{sql}");
        let missing = crate::db_diesel::sql::layers_named::unnamed_layers(&sql);
        assert!(missing.is_empty(), "{missing:?}: {sql}");
    }

    /// The facts come back only when the root kept no row, and are told
    /// from the statements' rows (an ephemeral instance's id is negative)
    /// and from the marks; the facts not asked are derived.
    #[test]
    fn the_facts_are_read_from_their_rows() {
        let line = |n| CoreLine {
            tested: None,
            edge: Edge::ALL,
            beyond_is_child: true,
            node: n,
        };
        // 1 { 2 { 3 } ; 4 }
        let read = CoreRead {
            root: node(
                1,
                named("x"),
                vec![
                    line(node(2, named("x"), vec![line(node(3, named("x"), vec![]))])),
                    line(node(4, named("x"), vec![])),
                ],
            ),
            budgets: BUDGETS,
        };
        let limit = ReadLimit::one_more_than(8);
        // Not empty: an ephemeral row of 3 and the root's row; no facts.
        let rows = CoreRows::of(&read, limit, &[(1, 5), (3, -77), (2, 6), (4, 8)]);
        assert_eq!(rows.facts, None);
        assert_eq!(rows.kept[2].ids.ids().len(), 1);
        assert_eq!(rows.fact_rows, 0);
        // Empty: 2 reached rows that kept none; 1's first line passes alone.
        let facts = [
            CoreFact::Reaches(2),
            CoreFact::Reaches(1),
            CoreFact::Alone(1, 0),
        ];
        let raw: Vec<(i64, i64)> = facts.iter().map(|f| f.row()).collect();
        let rows = CoreRows::of(&read, limit, &raw);
        assert_eq!(rows.fact_rows, 3);
        assert!(rows.kept.iter().all(|k| k.ids.ids().is_empty() && !k.cut));
        let f = rows.facts.expect("the root kept no row");
        assert_eq!(f.reaches(2), Some(true));
        assert_eq!(f.holds(2), Some(false));
        assert_eq!(f.alone(2, 0), Some(false), "one line: its survivors");
        assert_eq!(f.others(2, 0), Some(true), "one line: its candidates");
        assert_eq!(f.holds(1), Some(false), "the root kept none");
        assert_eq!(f.alone(1, 0), Some(true));
        assert_eq!(f.alone(1, 1), Some(false));
        assert_eq!(f.others(1, 0), Some(false), "two lines: the other alone");
        assert_eq!(f.others(1, 1), Some(true));
        assert_eq!(f.reaches(3), None, "a leaf is asked nothing");
        assert_eq!(f.alone(1, 2), None);
    }
}
