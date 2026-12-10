//! EVERY SIZE PLACEMENT READS COMES FROM ONE ESTIMATOR (unit E1,
//! `17-estimator.md` §1; `DECISIONS.md` §4e).
//!
//! A pure function of the facts ([`Counts`]: the wave-0 probes, the given
//! and label rows, the bounded counts, the stages and rings) and the
//! budgets: no database, no clock, no cache state.  One question, [`of`]:
//! what a read ([`Ask`]) will WORK (the share of its walk's budget it reads)
//! and what it will KEEP (the rows it returns), each a [`Size`] that says how
//! it is known ([`Known`]).  Two questions are derived from it, so that the
//! laws live here and nowhere else: [`over`] (known past a budget or the
//! cap, from `lo` only) and [`certified`] (within both, from `hi` only);
//! [`within_budget`] is the budget half of `certified`, the one a read's
//! mode ([`super::place::ReadMode`]) is decided by.
//!
//! [`of`]: Estimator::of
//! [`over`]: Estimator::over
//! [`certified`]: Estimator::certified
//! [`within_budget`]: Estimator::within_budget
//!
//! THE LAWS IT HOLDS (`17-estimator.md` §1), each a test below:
//!
//! 1. PROVENANCE: a measurement beats a bound beats a guess; a guess is
//!    clamped into `[lo, hi]` and never widens it ([`Size`]).
//! 2. MONOTONE (unit E3): a test never adds rows, and a union is no smaller
//!    than any of its parts.  Applied to own reads by their words
//!    ([`Words::no_larger_than`]: every conjunct of the other and a source
//!    no larger, `all` the largest): a statement no larger than one whose
//!    size is known takes that size's upper end, and one no smaller takes
//!    its lower end, so a cut under more conditions proves the cut under
//!    fewer.  Only facts feed it (a count's `lo` and `hi`), never a guess,
//!    and a statement's own measurement is not widened by it.  Where two
//!    reads tie on what is known of them, the one no larger by its words is
//!    the smaller ([`Estimator::smallest`]).
//! 3. KEPT ≤ WALKED, where the SQL shows it: a walk along containment FROM
//!    THE PARENT keeps at most the pairs it walked (the compiled read's
//!    walk, `containment::has_pairs_from_rows`, reads no pair the count's
//!    `has_role_cte_body` does not, and keeps distinct held instances of
//!    them).  NOT from the child: a parent is kept by its thing, every place
//!    of a container (`DECISIONS.md` §4g), so one pair walked to a
//!    directory keeps all its places.  NOT for the reference arms: a plain
//!    reference belongs to every declaration around it
//!    (`attribution::belongs_to`, `relation = 0`), so a walk from a target
//!    keeps more declarations than it walked references; an extent walk
//!    keeps every instance of each symbol referred to, more instances than
//!    references.  Their counts give `kept` no `hi`.
//! 4. UNKNOWN IS LARGEST: with no `hi` and no guess a size compares above
//!    every other ([`Point`]); ties go to the lower statement number.
//! 6. PURE: an estimate is a function of the facts and the budgets.
//! 7. MUTE: no guess reaches a decision: [`Estimator::over`],
//!    [`Estimator::certified`] and [`Estimator::within_budget`] read `lo`
//!    and `hi` only.  In unit E1 nothing in the placement reads a guess.
//!
//! VISIBLE AND CHECKED (unit E6): the placement keeps what the estimator
//! said of each read it placed ([`Said`], [`Estimator::said`]), `askl
//! explain` prints it beside the read with what the read kept, and a debug
//! build refuses a query on which a measured or bound `kept` was exceeded
//! ([`Said::contradicted_by`]), so the test suite gates laws 2 and 3 as
//! claimed.
//!
//! WORK CHECKED (unit E8): every compiled read returns how many rows each
//! of its bounded steps walked ([`Walked`]), in the unit of the budgets and
//! the bounded counts; `askl explain` prints it beside the work said, and
//! the same debug check refuses a measured work a step's rows contradict
//! ([`Said::work_contradicted_by`]) and, on a read along containment from
//! the parent only, a statement that kept more rows than its arms walked
//! (law 3, [`kept_past_walked`]).  Recorded only: no placement reads it.
//!
//! OF ALTERNATIVE DRIVERS, THE CHEAPEST DRIVES (unit E4): where one result
//! can be read from more than one end (a core's root, the neighbour a stage
//! is walked from, the centre of a ring), each way is the list of its asks
//! and [`Estimator::cheaper`] / [`Estimator::cheapest`] choose by work
//! summed over them: a range certainly below another wins, else points,
//! else the order the caller lists them in (statement number, then
//! driver).  [`Estimator::to_measure`] names the bounded counts worth
//! making before choosing: none where the alternatives leave the same walks
//! unmeasured; else the cheapest one's to their budgets until one is
//! measured within them, then a later one's only as far as it could still
//! win.  An estimate orders reads; every read still says whole or cut by
//! its own limit.

use std::cmp::Ordering;

use super::{Arm, Budgets, Count, Counts, End, Ir, StageCount, Value, Walk, Words};

/// One read whose size is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// A statement's (or an operand's) own rows, read to the extent budget.
    Own(Value),
    /// The own rows of the driver of a core nothing starts, read to
    /// [`Budgets::all_rows`] (unit C4).
    Budgeted(Value),
    /// The walk along `line` from the rows of `from` (a set already read),
    /// through one relation: one arm of a walk.
    Walk {
        from: Value,
        line: Value,
        walk: Walk,
    },
}

/// How a size is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Known {
    /// `lo == hi`.
    Measured,
    /// `hi` given.
    Bound,
    /// Neither: at most a guess, and `lo`.
    Guess,
}

/// A size: at least `lo`, at most `hi` when known, and perhaps a guess
/// between them.  Built only through its constructors, which keep `lo ≤
/// guess ≤ hi`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size<Q> {
    lo: Q,
    hi: Option<Q>,
    guess: Option<Q>,
}

/// A size as one point, for ordering (law 4): what is known of it, else
/// [`Point::Unknown`], which compares above every known point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Point<Q> {
    Known(Q),
    Unknown,
}

impl<Q: Copy + Ord> Size<Q> {
    /// Exactly `n`.
    pub fn measured(n: Q) -> Self {
        Self {
            lo: n,
            hi: Some(n),
            guess: None,
        }
    }

    /// At least `lo`, nothing more known.
    pub fn at_least(lo: Q) -> Self {
        Self {
            lo,
            hi: None,
            guess: None,
        }
    }

    /// Between `lo` and `hi`.
    pub fn between(lo: Q, hi: Q) -> Self {
        assert!(lo <= hi, "a size's bounds are ordered");
        Self {
            lo,
            hi: Some(hi),
            guess: None,
        }
    }

    /// With a guess `g`, clamped into `[lo, hi]`: a guess never widens what
    /// is known (law 1).  A measurement takes none: it is its own point.
    pub fn guessed(self, g: Q) -> Self {
        if self.known() == Known::Measured {
            return self;
        }
        let g = g.max(self.lo);
        let g = match self.hi {
            Some(hi) => g.min(hi),
            None => g,
        };
        Self {
            guess: Some(g),
            ..self
        }
    }

    /// Both facts at once (law 1): the larger `lo`, the smaller `hi`, so a
    /// measurement beats a bound and a bound a guess; the guess of either
    /// (this one's first), clamped.  The facts agree (`lo ≤ hi` across
    /// them), as facts of one read do.
    pub fn and(self, other: Self) -> Self {
        let lo = self.lo.max(other.lo);
        let hi = match (self.hi, other.hi) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let hi = hi.map(|h| h.max(lo));
        let known = Self {
            lo,
            hi,
            guess: None,
        };
        match self.guess.or(other.guess) {
            Some(g) => known.guessed(g),
            None => known,
        }
    }

    pub fn lo(&self) -> Q {
        self.lo
    }

    pub fn hi(&self) -> Option<Q> {
        self.hi
    }

    pub fn guess(&self) -> Option<Q> {
        self.guess
    }

    pub fn known(&self) -> Known {
        match self.hi {
            Some(hi) if hi == self.lo => Known::Measured,
            Some(_) => Known::Bound,
            None => Known::Guess,
        }
    }

    /// The value when measured.
    pub fn measured_value(&self) -> Option<Q> {
        (self.known() == Known::Measured).then_some(self.lo)
    }

    /// One point for ordering: the measured value, else the guess, else the
    /// upper bound, else unknown (law 4).
    pub fn point(&self) -> Point<Q> {
        match self.measured_value().or(self.guess).or(self.hi) {
            Some(q) => Point::Known(q),
            None => Point::Unknown,
        }
    }

    fn map<R>(self, f: impl Fn(Q) -> R) -> Size<R> {
        Size {
            lo: f(self.lo),
            hi: self.hi.map(&f),
            guess: self.guess.map(&f),
        }
    }
}

/// Rows read as a share of the budget they are read under: `rows /
/// budget`, exact (no floats).  `1` is the whole budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Share {
    rows: u128,
    budget: u64,
}

impl Share {
    pub fn new(rows: u128, budget: u64) -> Self {
        Self { rows, budget }
    }

    pub fn rows(&self) -> u128 {
        self.rows
    }

    pub fn budget(&self) -> u64 {
        self.budget
    }

    /// At most the whole budget.
    pub fn within(&self) -> bool {
        self.rows <= u128::from(self.budget)
    }

    /// Past the budget.
    pub fn past(&self) -> bool {
        !self.within()
    }
}

impl Ord for Share {
    /// By the share, cross-multiplied: `a/b` against `c/d` as `a·d` against
    /// `c·b`, then by the budget and the rows, so that only equal values
    /// compare equal.
    fn cmp(&self, other: &Self) -> Ordering {
        let a = self.rows.saturating_mul(u128::from(other.budget));
        let b = other.rows.saturating_mul(u128::from(self.budget));
        a.cmp(&b)
            .then(self.budget.cmp(&other.budget))
            .then(self.rows.cmp(&other.rows))
    }
}

impl PartialOrd for Share {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// What a read works and keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Estimate {
    /// The rows it reads, as a share of its budget.
    pub work: Size<Share>,
    /// The rows it returns.
    pub kept: Size<u64>,
}

/// WHAT THE ESTIMATOR SAID OF ONE PLACED READ, before it ran (unit E6,
/// `17-estimator.md` §5): kept by the placement on the read, printed by
/// `askl explain` beside it, and checked against what the read kept
/// ([`Said::contradicted_by`]).  It is a record: nothing reads it to decide
/// anything (law 7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    /// The work of each of its asks, in order: one per arm of a walk, one
    /// for an own read.  Each is a share of its own budget, so they are not
    /// summed.
    pub work: Vec<Size<Share>>,
    /// The rows it keeps of [`Self::keeps`]: of one ask, that ask's; of the
    /// arms of a walk, their union: at least what any arm keeps, at most
    /// what they keep together when each says.
    pub kept: Size<u64>,
    /// The statement whose rows [`Self::kept`] counts: an own read's
    /// statement (or operand), the statement a walk reaches.
    pub keeps: Value,
}

impl Said {
    /// How the work is known: as the least known of its asks
    /// ([`Provenance`]'s order).
    pub fn work_provenance(&self) -> Provenance {
        self.work
            .iter()
            .map(|w| w.provenance())
            .max()
            .unwrap_or(Provenance::Unknown)
    }

    /// THE SOUNDNESS CHECK of one read (unit E6): whether `actual`, the rows
    /// the executed read kept of [`Self::keeps`] after the rest of the read
    /// narrowed them, contradicts what was said.  Narrowing only removes
    /// rows, so `actual` is at most what the read itself kept: it
    /// contradicts a measurement or a bound only by exceeding its upper
    /// end, and can never contradict a lower end.  A guess is never
    /// checked.
    pub fn contradicted_by(&self, actual: u64) -> bool {
        self.kept.hi().is_some_and(|hi| actual > hi)
    }
}

/// WHAT ONE ARM OF AN EXECUTED READ WALKED (unit E8): the rows its bounded
/// step read, in the unit its budget counts (and a bounded count of the
/// same walk counts), exactly, or, when the step stopped at its budget, at
/// least that many (`budget + 1`, its `LIMIT`).  A record of the read, as
/// it returned it (`index::db_diesel::CoreWalked`): nothing reads it to
/// decide anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Walked {
    pub rows: u64,
    pub budget: u64,
    pub stopped: bool,
}

impl Walked {
    /// The rows as a size of the work's kind: measured, or at least
    /// `rows` when the step stopped.
    pub fn size(&self) -> Size<Share> {
        let rows = Share::new(u128::from(self.rows), self.budget);
        if self.stopped {
            Size::at_least(rows)
        } else {
            Size::measured(rows)
        }
    }

    /// As `askl explain` prints it, in the form of `work=`: `n/budget`, or
    /// `l../budget` when it stopped.
    pub fn atom(&self) -> String {
        self.size().atom()
    }
}

impl Said {
    /// THE WORK CHECK of one read (unit E8): the arms (by position) whose
    /// work, as said, a fact contradicts: what the arm walked (`walked`,
    /// one per arm, `None` where the read reports nothing) lies outside
    /// what the estimator knew of it.  A measured work must equal the rows
    /// a step that did not stop walked; a bound or a lower end must contain
    /// them; a step that stopped walked at least its budget plus one, which
    /// an upper end below contradicts.  A guess is never checked.
    pub fn work_contradicted_by(&self, walked: &[Option<Walked>]) -> Vec<usize> {
        self.work
            .iter()
            .zip(walked)
            .enumerate()
            .filter_map(|(at, (said, walked))| {
                let walked = walked.as_ref()?;
                let rows = u128::from(walked.rows);
                let below = said.hi().is_some_and(|hi| hi.rows() < rows);
                let above = !walked.stopped && said.lo().rows() > rows;
                (below || above).then_some(at)
            })
            .collect()
    }
}

/// LAW 3, CHECKED (unit E8): whether `actual`, the rows a read kept of the
/// statement it reaches, exceeds what its arms walked, for a read whose
/// arms are all along containment from the parent (each kept row is a held
/// instance reached by a walked pair; not from the child, where a parent
/// keeps every place of its thing, nor for the reference arms, module doc).
/// `arms` is each arm's walk and what it walked; `false` (no contradiction)
/// when an arm is not such a walk or reports nothing.
pub fn kept_past_walked(actual: u64, arms: &[(Walk, Option<Walked>)]) -> bool {
    let held = |walk: &Walk| walk.from == End::Parent && walk.arm == Arm::Containment;
    if arms.is_empty() || !arms.iter().all(|(walk, _)| held(walk)) {
        return false;
    }
    let walked: Option<u64> = arms
        .iter()
        .map(|(_, w)| w.map(|w| w.rows))
        .try_fold(0u64, |sum, rows| rows.map(|r| sum.saturating_add(r)));
    walked.is_some_and(|walked| actual > walked)
}

/// A size as `askl explain` prints it (unit E6): `n` measured, `l..h` or
/// `..h` (from 0) a bound, `l..` at least `l`, a guess `~g` written after
/// what is known (`~g` alone: nothing else known), `?` nothing known.
fn atom_of<Q: Copy + Ord + std::fmt::Display + Default>(size: &Size<Q>) -> String {
    let zero = Q::default();
    let lo = if size.lo > zero {
        size.lo.to_string()
    } else {
        String::new()
    };
    let known = match (size.known(), size.hi) {
        (Known::Measured, _) => return size.lo.to_string(),
        (_, Some(hi)) => format!("{lo}..{hi}"),
        (_, None) if size.lo > zero => format!("{lo}.."),
        (_, None) => String::new(),
    };
    match size.guess {
        Some(g) => format!("{known}~{g}"),
        None if known.is_empty() => "?".to_string(),
        None => known,
    }
}

impl Size<u64> {
    /// The rows, as `askl explain` prints them ([`atom_of`]).
    pub fn atom(&self) -> String {
        atom_of(self)
    }
}

impl Size<Share> {
    /// The work, as `askl explain` prints it: the rows ([`atom_of`]) over
    /// the budget they are a share of, `rows/budget`.
    pub fn atom(&self) -> String {
        format!("{}/{}", atom_of(&self.map(|s| s.rows)), self.lo.budget)
    }
}

/// HOW A SIZE IS KNOWN, AS `askl explain` SAYS IT (unit E6): five cases,
/// decided from the size alone, so that no fact is called a guess.  Only
/// printed and counted: every decision reads [`Known`] (`lo` and `hi`),
/// which this refines without changing.  Ordered from the best known to
/// the least, so a read's work is as known as its least known arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Provenance {
    /// `lo == hi`.
    Measured,
    /// An upper end given (a lower end may be too).
    Bound,
    /// A lower end above zero, no upper end; perhaps a guess beside it.
    AtLeast,
    /// Only a guess: no upper end, no lower end above zero.
    Guess,
    /// Nothing.
    Unknown,
}

impl<Q: Copy + Ord> Size<Q> {
    /// How it is known, in five cases ([`Provenance`]); `positive` says
    /// whether a lower end is above zero.
    fn provenance_by(&self, positive: impl Fn(Q) -> bool) -> Provenance {
        match (self.known(), positive(self.lo), self.guess) {
            (Known::Measured, _, _) => Provenance::Measured,
            (Known::Bound, _, _) => Provenance::Bound,
            (Known::Guess, true, _) => Provenance::AtLeast,
            (Known::Guess, false, Some(_)) => Provenance::Guess,
            (Known::Guess, false, None) => Provenance::Unknown,
        }
    }
}

impl Size<u64> {
    /// How the rows are known ([`Provenance`]).
    pub fn provenance(&self) -> Provenance {
        self.provenance_by(|lo| lo > 0)
    }
}

impl Size<Share> {
    /// How the work is known ([`Provenance`]): by its rows.
    pub fn provenance(&self) -> Provenance {
        self.provenance_by(|lo| lo.rows > 0)
    }
}

/// Why a read is known not to be whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Over {
    /// Its work is past its budget.
    Budget,
    /// It keeps more than the read cap.
    Cap,
}

impl Size<Share> {
    /// The verdict of a work size on its budget: `Some(true)` within it
    /// (from `hi`), `Some(false)` past it (from `lo`), `None` when not
    /// known.  Never from a guess.
    pub fn fits(&self) -> Option<bool> {
        if self.hi.is_some_and(|hi| hi.within()) {
            Some(true)
        } else if self.lo.past() {
            Some(false)
        } else {
            None
        }
    }
}

/// The rows a bounded count says: exactly `n`, at least `m + 1`, or nothing
/// known.
fn rows_of(count: Option<Count>) -> Size<u128> {
    match count {
        Some(Count::Exact(n)) => Size::measured(u128::from(n)),
        Some(Count::MoreThan(m)) => Size::at_least(u128::from(m) + 1),
        None => Size::at_least(0),
    }
}

fn as_kept(rows: Size<u128>) -> Size<u64> {
    rows.map(|r| u64::try_from(r).unwrap_or(u64::MAX))
}

/// The work of a walk with budget `budget` as its count says (`None`: not
/// counted).  What a root is chosen by (`place::Fit`) and the estimator's
/// counted walk, written once.
pub(crate) fn walk_work(count: Option<Count>, budget: u64) -> Size<Share> {
    rows_of(count).map(|r| Share::new(r, budget))
}

/// Whether a walk starts from a target (references to a set of symbols),
/// read under [`Budgets::target_walk`]; every other walk is an extent walk.
pub(crate) fn from_target(walk: Walk) -> bool {
    matches!((walk.from, walk.arm), (End::Child, Arm::References))
}

/// The budget a walk is read under.
pub(crate) fn walk_budget(walk: Walk, budgets: &Budgets) -> u64 {
    if from_target(walk) {
        budgets.target_walk
    } else {
        budgets.extent_walk
    }
}

/// The numbers a tie between two reads goes by (law 4): the statement read
/// (a walk's: the one it starts from), then the line walked.
fn number(ask: Ask) -> (Value, Value) {
    match ask {
        Ask::Own(v) | Ask::Budgeted(v) => (v, 0),
        Ask::Walk { from, line, .. } => (from, line),
    }
}

/// The one module that says how large a read is (unit E1).
#[derive(Debug, Clone, Copy)]
pub struct Estimator<'a> {
    /// The words of the statements, which law 2 compares.
    ir: &'a Ir,
    facts: &'a Counts,
    budgets: &'a Budgets,
    /// The read cap kept rows are judged against; `None` where the caller
    /// has none (the placement of unit E1, whose modes are decided by the
    /// walk budgets alone).
    cap: Option<u64>,
}

impl<'a> Estimator<'a> {
    pub fn new(ir: &'a Ir, facts: &'a Counts, budgets: &'a Budgets, cap: Option<u64>) -> Self {
        Self {
            ir,
            facts,
            budgets,
            cap,
        }
    }

    /// THE ONE QUESTION: what `ask` works and keeps.
    ///
    /// - An own read: its rows are what its count says (a probe, the given
    ///   or label rows, a stage), both kept and worked; a whole probe is
    ///   measured, a cut one at least the cap plus one.  Not measured, law 2
    ///   adds what the counts of other statements say ([`Self::own_rows`]);
    ///   with neither, nothing is known.
    /// - A walk counted: its work is the count (exact: measured; past its
    ///   bound: at least the bound plus one); along containment from the
    ///   parent, what it keeps is at most what it walked (law 3).
    /// - A walk not counted: nothing known; its work is guessed at the
    ///   rows of its seed, an equal fan-out per seed row, so that no
    ///   constant enters a comparison of two guesses.
    pub fn of(&self, ask: Ask) -> Estimate {
        match ask {
            Ask::Own(v) => self.own(v, self.budgets.extent_walk),
            Ask::Budgeted(v) => self.own(v, self.budgets.all_rows),
            Ask::Walk { from, line, walk } => {
                let budget = walk_budget(walk, self.budgets);
                let count = self.facts.walks.get(&(line, walk)).copied();
                let rows = rows_of(count);
                let kept = match (count, walk.from, walk.arm) {
                    (Some(Count::Exact(n)), End::Parent, Arm::Containment) => Size::between(0, n),
                    _ => Size::at_least(0),
                };
                let seed = self.seed(from);
                let rows = match seed.measured_value().or(seed.guess()) {
                    Some(g) => rows.guessed(u128::from(g)),
                    None => rows,
                };
                Estimate {
                    work: rows.map(|r| Share::new(r, budget)),
                    kept,
                }
            }
        }
    }

    /// What it says of one placed read whose asks are `asks` (an own read's
    /// one, a walk's arms) and which keeps the rows of `keeps` (unit E6): a
    /// record of [`Self::of`], composed here so that the union of the arms
    /// is the estimator's.
    pub fn said(&self, asks: &[Ask], keeps: Value) -> Said {
        let estimates: Vec<Estimate> = asks.iter().map(|a| self.of(*a)).collect();
        let kept = match estimates.as_slice() {
            [one] => one.kept,
            many => {
                // A union keeps at least what any part keeps, and at most
                // what they keep together, when each part says.
                let lo = many.iter().map(|e| e.kept.lo()).max().unwrap_or(0);
                let hi = many
                    .iter()
                    .map(|e| e.kept.hi())
                    .try_fold(0u64, |sum, hi| hi.map(|h| sum.saturating_add(h)));
                match hi {
                    Some(hi) if !many.is_empty() => Size::between(lo.min(hi), hi),
                    _ => Size::at_least(lo),
                }
            }
        };
        Said {
            work: estimates.iter().map(|e| e.work).collect(),
            kept,
            keeps,
        }
    }

    fn own(&self, v: Value, budget: u64) -> Estimate {
        let rows = self.own_rows(v);
        // A statement handed on is read from the rows it was handed with
        // (unit E4): its read works exactly those, though the statement
        // has more.
        let work = match self.handed_rows(v) {
            Some(n) => Size::measured(n),
            None => rows,
        };
        Estimate {
            work: work.map(|r| Share::new(r, budget)),
            kept: as_kept(rows),
        }
    }

    /// The rows a walk from `v` starts from: those it was handed on with
    /// (unit E4: a handed set is a seed in hand), else its own rows.
    fn seed(&self, v: Value) -> Size<u64> {
        match self.handed_rows(v) {
            Some(n) => as_kept(Size::measured(n)),
            None => self.own(v, self.budgets.extent_walk).kept,
        }
    }

    /// The rows a stage handed `v` on with, when it was.
    fn handed_rows(&self, v: Value) -> Option<u128> {
        if !matches!(self.facts.stages.get(&v), Some(StageCount::Handed)) {
            return None;
        }
        self.facts.own.get(&v).map(|c| u128::from(c.rank().0))
    }

    /// The words of `v`, when it is a statement whose words the IR holds.
    fn words(&self, v: Value) -> Option<&Words> {
        self.ir.statement(v).and_then(|s| s.words.as_ref())
    }

    /// The rows of `v`'s own read: its own count; not measured, with what
    /// law 2 derives from every other statement's count.  Of a statement no
    /// smaller by its words, the count's upper end (exact: `hi`); of one no
    /// larger, its lower end (cut: at least the cap plus one, so known over
    /// too).  Only counts feed it, never a guess and never a derived size,
    /// which needs no chain: a statement no larger than one no larger than
    /// a third is no larger than the third by its words alone.  What it
    /// derives is never a measurement: a statement is measured (and so
    /// whole, its ids in hand) only by a count of its own read.
    fn own_rows(&self, v: Value) -> Size<u128> {
        let own = rows_of(self.facts.own.get(&v).copied());
        if own.known() == Known::Measured {
            return own;
        }
        let Some(words) = self.words(v) else {
            return own;
        };
        let (mut lo, mut hi) = (own.lo(), None::<u128>);
        for (&u, &count) in &self.facts.own {
            let Some(theirs) = self.words(u).filter(|_| u != v) else {
                continue;
            };
            let known = rows_of(Some(count));
            if theirs.no_larger_than(words) {
                lo = lo.max(known.lo());
            }
            if let Some(h) = known.hi().filter(|_| words.no_larger_than(theirs)) {
                hi = Some(hi.map_or(h, |hi| hi.min(h)));
            }
        }
        // An upper end at or below the lower end is no bound: it would read
        // as a measurement of rows nobody read (and facts that disagree say
        // nothing).  Only a statement's own count measures it.
        match hi {
            Some(hi) if hi > lo => Size::between(lo, hi),
            _ => Size::at_least(lo),
        }
    }

    /// THE SMALLEST OF `asks`, by the work each will do: the smallest point
    /// (law 4: unknown the largest); of those that tie, one no larger by its
    /// words than every other tied one it can be compared with (law 2: a
    /// read with a test of its own is no larger than the same read without
    /// it); of those, the lower statement number, then the lower line.
    pub fn smallest(&self, asks: &[Ask]) -> Option<Ask> {
        let point = |a: Ask| self.of(a).work.point();
        let least = asks.iter().map(|&a| point(a)).min()?;
        let tied: Vec<Ask> = asks
            .iter()
            .copied()
            .filter(|&a| point(a) == least)
            .collect();
        let larger = |a: Ask, b: Ask| match (self.words_of(a), self.words_of(b)) {
            // `b` is strictly smaller than `a` by their words.
            (Some(wa), Some(wb)) => wb.no_larger_than(wa) && !wa.no_larger_than(wb),
            _ => false,
        };
        tied.iter()
            .copied()
            .filter(|&a| !tied.iter().any(|&b| larger(a, b)))
            .min_by_key(|&a| number(a))
    }

    /// The words of an own read.
    fn words_of(&self, ask: Ask) -> Option<&Words> {
        match ask {
            Ask::Own(v) | Ask::Budgeted(v) => self.words(v),
            Ask::Walk { .. } => None,
        }
    }

    /// KNOWN NOT WHOLE, from `lo` only: [`Over::Budget`] when some read's
    /// work is past its budget, else [`Over::Cap`] when some read keeps
    /// more than the cap; never from a guess.
    pub fn over(&self, reads: &[Ask]) -> Option<Over> {
        let estimates: Vec<Estimate> = reads.iter().map(|a| self.of(*a)).collect();
        if estimates.iter().any(|e| e.work.lo().past()) {
            return Some(Over::Budget);
        }
        let cap = self.cap?;
        estimates
            .iter()
            .any(|e| e.kept.lo() > cap)
            .then_some(Over::Cap)
    }

    /// Every read's work within its budget, from `hi` only: the half of
    /// [`Self::certified`] a read's mode is decided by.
    pub fn within_budget(&self, reads: &[Ask]) -> bool {
        reads
            .iter()
            .all(|a| self.of(*a).work.hi().is_some_and(|hi| hi.within()))
    }

    /// CERTIFIED WHOLE, from `hi` only: every read keeps at most the cap and
    /// works within its budget; never from a guess, and never without a cap.
    pub fn certified(&self, reads: &[Ask]) -> bool {
        let Some(cap) = self.cap else {
            return false;
        };
        self.within_budget(reads)
            && reads
                .iter()
                .all(|a| self.of(*a).kept.hi().is_some_and(|hi| hi <= cap))
    }

    // ---- unit E4: of alternative drivers, the cheapest drives -------------

    /// The work of one way to read a result, its asks summed (each as the
    /// share of its own budget, `17-estimator.md` §1 decision 1).
    pub fn total(&self, asks: &[Ask]) -> Total {
        self.weigh(asks).total
    }

    /// One way to read a result, weighed: the work of each of its asks, in
    /// order, and their sum ([`Self::total`]), from the same estimates.
    pub fn weigh(&self, asks: &[Ask]) -> Weighed {
        let mut lo = Work::ZERO;
        let mut hi = Some(Work::ZERO);
        let mut point = Point::Known(Work::ZERO);
        let mut over = false;
        let mut each = Vec::with_capacity(asks.len());
        for &ask in asks {
            let work = self.of(ask).work;
            over |= work.lo().past() || self.read_cut(ask);
            lo = lo.plus(Work::from(work.lo()));
            hi = match (hi, work.hi()) {
                (Some(sum), Some(h)) => Some(sum.plus(Work::from(h))),
                _ => None,
            };
            point = match (point, work.point()) {
                (Point::Known(sum), Point::Known(p)) => Point::Known(sum.plus(Work::from(p))),
                _ => Point::Unknown,
            };
            each.push(work);
        }
        Weighed {
            work: each,
            total: Total {
                over,
                lo,
                hi,
                point,
            },
        }
    }

    /// WHICH OF TWO WAYS TO READ ONE RESULT IS CHEAPER, by work
    /// (`17-estimator.md` §2): one known to be cut (an ask past its budget,
    /// from `lo`, or an own read already made and cut: facts, never a
    /// guess) after one that is not, so a read known cut is not chosen where
    /// another may be whole; then one whose work is at most less
    /// than the other's least is cheaper for certain; otherwise their points decide
    /// (measured, else the guess clamped into what is known, else unknown,
    /// the largest).  `None`: a tie, which the caller breaks by the order
    /// it lists them in ([`Self::cheapest`]).
    pub fn cheaper(&self, a: &[Ask], b: &[Ask]) -> Option<Ordering> {
        self.total(a).against(&self.total(b))
    }

    /// THE CHEAPEST OF `alternatives`, ways to read one result: by
    /// [`Self::cheaper`], a tie to the one listed first.  Callers list them
    /// by statement number, then driver number (law 4).
    pub fn cheapest(&self, alternatives: &[&[Ask]]) -> Option<usize> {
        self.choose(alternatives).0
    }

    /// [`Self::cheapest`], with every alternative as it was weighed
    /// ([`Self::weigh`]), in the order listed: what the choice was made by,
    /// which `askl explain` prints beside it.
    pub fn choose(&self, alternatives: &[&[Ask]]) -> (Option<usize>, Vec<Weighed>) {
        let weighed: Vec<Weighed> = alternatives.iter().map(|a| self.weigh(a)).collect();
        let totals: Vec<Total> = weighed.iter().map(|w| w.total).collect();
        (cheapest_of(&totals, 0..totals.len()), weighed)
    }

    /// THE BOUNDED COUNTS WORTH MAKING BEFORE CHOOSING among
    /// `alternatives` (ways to read one result, listed as for
    /// [`Self::cheapest`]), each a walk and the count to stop it at; empty
    /// when nothing is to be counted.  ONE RULE: where the alternatives
    /// differ in walks whose work is not measured (so which one drives may
    /// decide whether the result is whole), the unmeasured walks are
    /// counted, cheapest alternative first: until one alternative is
    /// measured within its budgets, all of the cheapest one's walks to
    /// their budgets; after that, a later one's next walk only as far as
    /// it could still be cheaper than the cheapest measured one, and none
    /// of one that could not.  An alternative known cut is not counted, nor
    /// one that no count can make known (an own read not measured), and
    /// with fewer than two others left nothing is: the choice is made.
    /// Called again after every count: the facts decide alone.
    pub fn to_measure(&self, alternatives: &[&[Ask]]) -> Vec<(Ask, u64)> {
        let open: Vec<Vec<Ask>> = alternatives
            .iter()
            .map(|asks| {
                asks.iter()
                    .copied()
                    .filter(|&a| self.countable(a))
                    .collect()
            })
            .collect();
        // The choice cannot change what is whole where every alternative
        // leaves the same walks unmeasured.
        let set = |asks: &[Ask]| -> std::collections::BTreeSet<(Value, Value, Walk)> {
            asks.iter()
                .filter_map(|a| match *a {
                    Ask::Walk { from, line, walk } => Some((from, line, walk)),
                    _ => None,
                })
                .collect()
        };
        // No count can make it known: an ask not countable with nothing
        // known of it (an own read cut or not counted).  It is no
        // alternative a count could choose.
        let blind = |i: usize| {
            alternatives[i]
                .iter()
                .any(|&a| !self.countable(a) && self.of(a).work.point() == Point::Unknown)
        };
        let totals: Vec<Total> = alternatives.iter().map(|a| self.total(a)).collect();
        // Known cut (an ask past its budget, an own read already cut): it
        // is chosen only when every alternative is, and then nothing a count
        // finds makes it whole.
        let over = |i: usize| totals[i].over;
        let seen: Vec<usize> = (0..alternatives.len())
            .filter(|&i| !blind(i) && !over(i))
            .collect();
        if seen.len() < 2 || seen.iter().all(|&i| set(&open[i]) == set(&open[seen[0]])) {
            return Vec::new();
        }
        let settled: Vec<usize> = (0..alternatives.len())
            .filter(|&i| !over(i) && open[i].is_empty() && !blind(i))
            .collect();
        let best = cheapest_of(&totals, settled.iter().copied());
        let mut waiting: Vec<usize> = (0..alternatives.len())
            .filter(|&i| !over(i) && !open[i].is_empty() && !blind(i))
            .collect();
        while let Some(i) = cheapest_of(&totals, waiting.iter().copied()) {
            waiting.retain(|&j| j != i);
            let Some(best) = best else {
                return open[i].iter().map(|&a| (a, self.budget_of(a))).collect();
            };
            let Point::Known(target) = totals[best].point else {
                continue;
            };
            // Its next walk, the others at what is least known of them.
            let next = open[i][0];
            let others = alternatives[i]
                .iter()
                .filter(|&&a| a != next)
                .fold(Work::ZERO, |sum, &a| {
                    sum.plus(Work::from(self.of(a).work.lo()))
                });
            // A tie goes to the one listed first.
            if let Some(bound) = target.rows_left(others, self.budget_of(next), i < best) {
                let known = self.of(next).work.lo().rows();
                if u128::from(bound) >= known {
                    return vec![(next, bound)];
                }
            }
        }
        Vec::new()
    }

    /// A walk a count can be made of: from a statement whose rows are
    /// measured (ids in hand), its work neither measured nor known past its
    /// budget.
    fn countable(&self, ask: Ask) -> bool {
        let Ask::Walk { from, .. } = ask else {
            return false;
        };
        let work = self.of(ask).work;
        self.own_rows(from).known() == Known::Measured
            && work.known() != Known::Measured
            && !work.lo().past()
    }

    /// An own read already made and cut (a probe past the probe cap, a
    /// label or a stage that kept a lower bound): read again, it is cut
    /// again (`17-estimator.md` §3 (a)).
    fn read_cut(&self, ask: Ask) -> bool {
        match ask {
            Ask::Own(v) | Ask::Budgeted(v) => {
                matches!(self.facts.own.get(&v), Some(Count::MoreThan(_)))
            }
            Ask::Walk { .. } => false,
        }
    }

    /// The budget an ask's work is a share of.
    fn budget_of(&self, ask: Ask) -> u64 {
        match ask {
            Ask::Own(_) => self.budgets.extent_walk,
            Ask::Budgeted(_) => self.budgets.all_rows,
            Ask::Walk { walk, .. } => walk_budget(walk, self.budgets),
        }
    }
}

/// The cheapest of `of` among `totals`, a tie to the lower position.
fn cheapest_of(totals: &[Total], of: impl Iterator<Item = usize>) -> Option<usize> {
    of.fold(None, |best: Option<usize>, i| match best {
        Some(b) if totals[i].against(&totals[b]) != Some(Ordering::Less) => Some(b),
        _ => Some(i),
    })
}

/// Work summed over asks of different budgets: an exact rational, `num /
/// den`, each ask's rows over its budget.
#[derive(Debug, Clone, Copy)]
pub struct Work {
    num: u128,
    den: u128,
}

impl Work {
    pub const ZERO: Work = Work { num: 0, den: 1 };

    pub fn new(rows: u128, budget: u64) -> Self {
        Work {
            num: rows,
            den: u128::from(budget.max(1)),
        }
    }

    fn plus(self, other: Work) -> Work {
        fn gcd(a: u128, b: u128) -> u128 {
            if b == 0 {
                a
            } else {
                gcd(b, a % b)
            }
        }
        let g = gcd(self.den, other.den).max(1);
        let den = (self.den / g).saturating_mul(other.den);
        Work {
            num: self
                .num
                .saturating_mul(den / self.den)
                .saturating_add(other.num.saturating_mul(den / other.den)),
            den,
        }
    }

    /// The most rows of a walk under `budget` that, added to `others`, keep
    /// the sum below this work (at or below it when `tie_wins`), at most the
    /// budget; `None` when not even none does.
    fn rows_left(self, others: Work, budget: u64, tie_wins: bool) -> Option<u64> {
        // others + r/budget < self  ⇔  r < (self − others) · budget.
        let lhs = self.num.saturating_mul(others.den);
        let rhs = others.num.saturating_mul(self.den);
        if lhs < rhs || (lhs == rhs && !tie_wins) {
            return None;
        }
        let num = (lhs - rhs).saturating_mul(u128::from(budget));
        let den = self.den.saturating_mul(others.den);
        let r = if tie_wins { num / den } else { (num - 1) / den };
        Some(u64::try_from(r).unwrap_or(u64::MAX).min(budget))
    }
}

impl From<Share> for Work {
    fn from(s: Share) -> Self {
        Work::new(s.rows, s.budget)
    }
}

impl PartialEq for Work {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Work {}

impl Ord for Work {
    fn cmp(&self, other: &Self) -> Ordering {
        self.num
            .saturating_mul(other.den)
            .cmp(&other.num.saturating_mul(self.den))
    }
}

impl PartialOrd for Work {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// ONE WAY TO READ A RESULT, WEIGHED ([`Estimator::weigh`]): the work of
/// each of its asks, in order, each a share of its own budget, and their
/// sum.  What [`Estimator::choose`] compares, kept by the placement beside
/// its choice so that `askl explain` prints what the choice was made by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Weighed {
    pub work: Vec<Size<Share>>,
    pub total: Total,
}

/// The work of one way to read a result ([`Estimator::total`]): at least
/// `lo`, at most `hi` when every ask has an upper end, and one point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Total {
    /// Some ask known past its budget, or an own read already cut: the
    /// read is cut for certain.
    pub over: bool,
    pub lo: Work,
    pub hi: Option<Work>,
    pub point: Point<Work>,
}

impl Total {
    /// The comparison rule of `17-estimator.md` §2; `None` a tie.
    fn against(&self, other: &Total) -> Option<Ordering> {
        if self.over != other.over {
            return Some(if self.over {
                Ordering::Greater
            } else {
                Ordering::Less
            });
        }
        if self.hi.is_some_and(|h| h < other.lo) {
            return Some(Ordering::Less);
        }
        if other.hi.is_some_and(|h| h < self.lo) {
            return Some(Ordering::Greater);
        }
        match self.point.cmp(&other.point) {
            Ordering::Equal => None,
            o => Some(o),
        }
    }

    /// Nothing known of it: no estimate can order it.
    pub fn unknown(&self) -> bool {
        self.point == Point::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const CAP: u64 = 1000;

    /// An IR with no statements: no words to compare.
    static NO_WORDS: Ir = Ir {
        instructions: Vec::new(),
    };

    fn budgets() -> Budgets {
        Budgets::default()
    }

    fn facts(own: &[(Value, Count)], walks: &[((Value, Walk), Count)]) -> Counts {
        Counts {
            own: own.iter().copied().collect(),
            walks: walks.iter().copied().collect(),
            stages: BTreeMap::new(),
        }
    }

    const TARGET: Walk = Walk {
        from: End::Child,
        arm: Arm::References,
    };
    const REFERRED: Walk = Walk {
        from: End::Parent,
        arm: Arm::References,
    };
    const HELD: Walk = Walk {
        from: End::Parent,
        arm: Arm::Containment,
    };
    const HOLDING: Walk = Walk {
        from: End::Child,
        arm: Arm::Containment,
    };

    fn share(rows: u128, budget: u64) -> Share {
        Share::new(rows, budget)
    }

    /// Law 1: a measurement beats a bound beats a guess; a guess is clamped
    /// into `[lo, hi]` and never widens it.
    #[test]
    fn a_measurement_beats_a_bound_beats_a_guess() {
        let measured = Size::measured(5u64);
        let bound = Size::between(0u64, 10);
        let guessed = Size::at_least(0u64).guessed(20);
        assert_eq!(measured.known(), Known::Measured);
        assert_eq!(bound.known(), Known::Bound);
        assert_eq!(guessed.known(), Known::Guess);
        // Combined either way round, the stronger fact stands.
        for (a, b) in [(measured, bound), (bound, measured)] {
            assert_eq!(a.and(b).known(), Known::Measured);
            assert_eq!(a.and(b).point(), Point::Known(5));
        }
        for (a, b) in [(bound, guessed), (guessed, bound)] {
            let both = a.and(b);
            assert_eq!(both.known(), Known::Bound);
            assert_eq!(both.hi(), Some(10), "a guess never widens a bound");
            assert_eq!(both.guess(), Some(10), "the guess is clamped to it");
        }
        assert_eq!(measured.and(guessed).point(), Point::Known(5));
        // Clamped from below and from above.
        assert_eq!(Size::at_least(7u64).guessed(3).guess(), Some(7));
        assert_eq!(Size::between(2u64, 4).guessed(9).guess(), Some(4));
        assert_eq!(Size::between(2u64, 4).guessed(3).guess(), Some(3));
        assert_eq!(Size::measured(6u64).guessed(1).point(), Point::Known(6));
    }

    /// A whole probe is measured, kept and worked alike; a cut one keeps at
    /// least the cap plus one and has no `hi`.
    #[test]
    fn a_whole_probe_is_measured_and_a_cut_one_is_more_than_the_cap() {
        let f = facts(&[(1, Count::Exact(37)), (2, Count::MoreThan(CAP))], &[]);
        let b = budgets();
        let est = Estimator::new(&NO_WORDS, &f, &b, Some(CAP));
        let whole = est.of(Ask::Own(1));
        assert_eq!(whole.kept, Size::measured(37));
        assert_eq!(whole.work, Size::measured(share(37, b.extent_walk)));
        let cut = est.of(Ask::Own(2));
        assert_eq!(cut.kept.lo(), CAP + 1);
        assert_eq!(cut.kept.hi(), None);
        assert_eq!(cut.kept.known(), Known::Guess);
        assert_eq!(est.over(&[Ask::Own(2)]), Some(Over::Cap));
        assert_eq!(est.over(&[Ask::Own(1)]), None);
        assert!(est.certified(&[Ask::Own(1)]));
        assert!(!est.certified(&[Ask::Own(2)]));
        // The driver of a core nothing starts is judged against its own
        // budget.
        let budgeted = est.of(Ask::Budgeted(1));
        assert_eq!(budgeted.work, Size::measured(share(37, b.all_rows)));
    }

    /// A bounded count within its budget is measured work; along
    /// containment from the parent it bounds what the read keeps (law 3);
    /// from the child, and along the references, it does not.
    #[test]
    fn a_count_within_its_budget_is_measured_work() {
        let f = facts(
            &[(1, Count::Exact(4))],
            &[
                ((10, HELD), Count::Exact(900)),
                ((11, HOLDING), Count::Exact(12)),
                ((12, TARGET), Count::Exact(18_252)),
                ((13, REFERRED), Count::Exact(3_370)),
            ],
        );
        let b = budgets();
        let est = Estimator::new(&NO_WORDS, &f, &b, Some(CAP));
        let walk = |line, walk| Ask::Walk {
            from: 1,
            line,
            walk,
        };
        let held = est.of(walk(10, HELD));
        assert_eq!(held.work, Size::measured(share(900, b.extent_walk)));
        assert_eq!(held.kept, Size::between(0, 900));
        assert_eq!(
            est.of(walk(11, HOLDING)).kept.hi(),
            None,
            "a parent keeps every place of its thing"
        );
        let target = est.of(walk(12, TARGET));
        assert_eq!(target.work, Size::measured(share(18_252, b.target_walk)));
        assert_eq!(target.kept.hi(), None, "a reference has many owners");
        let referred = est.of(walk(13, REFERRED));
        assert_eq!(referred.work.known(), Known::Measured);
        assert_eq!(referred.kept.hi(), None, "a symbol has many instances");
        // Within budget: whole by the budgets; certified only where kept
        // is bounded within the cap.
        assert!(est.within_budget(&[walk(10, HELD), walk(12, TARGET)]));
        assert_eq!(est.over(&[walk(10, HELD), walk(12, TARGET)]), None);
        assert!(!est.certified(&[walk(11, HOLDING)]));
        assert!(est.certified(&[walk(10, HELD)]));
        let small = Estimator::new(&NO_WORDS, &f, &b, Some(899));
        assert!(!small.certified(&[walk(10, HELD)]));
        assert!(Estimator::new(&NO_WORDS, &f, &b, Some(900)).certified(&[walk(10, HELD)]));
        assert!(!est.certified(&[walk(12, TARGET)]));
    }

    /// A count past its budget gives the work's `lo`: known over budget,
    /// and nothing of `hi`.  A count stopped below the budget (a later
    /// alternative's, [`Estimator::to_measure`]) says neither.
    #[test]
    fn a_count_past_its_budget_gives_the_works_lo() {
        let b = budgets();
        let f = facts(
            &[(1, Count::Exact(4))],
            &[
                ((10, TARGET), Count::MoreThan(b.target_walk)),
                ((11, HELD), Count::MoreThan(100)),
            ],
        );
        let est = Estimator::new(&NO_WORDS, &f, &b, Some(CAP));
        let past = Ask::Walk {
            from: 1,
            line: 10,
            walk: TARGET,
        };
        let short = Ask::Walk {
            from: 1,
            line: 11,
            walk: HELD,
        };
        let work = est.of(past).work;
        assert_eq!(
            work.lo(),
            share(u128::from(b.target_walk) + 1, b.target_walk)
        );
        assert_eq!(work.hi(), None);
        assert_eq!(work.fits(), Some(false));
        assert_eq!(est.over(&[past]), Some(Over::Budget));
        assert_eq!(est.over(&[short, past]), Some(Over::Budget));
        assert!(!est.within_budget(&[past]));
        assert_eq!(est.of(short).work.fits(), None);
        assert_eq!(est.over(&[short]), None);
        assert!(!est.within_budget(&[short]));
    }

    /// The verdict on a budget is `Count::fits`'s, at every edge.
    #[test]
    fn the_verdict_on_a_budget_is_the_counts() {
        for budget in [0, 1, 5, 30_000, u64::MAX] {
            for count in [
                Count::Exact(0),
                Count::Exact(4),
                Count::Exact(5),
                Count::Exact(6),
                Count::MoreThan(0),
                Count::MoreThan(4),
                Count::MoreThan(5),
                Count::MoreThan(u64::MAX),
            ] {
                let expected = match count {
                    Count::Exact(n) => Some(n <= budget),
                    Count::MoreThan(m) if m >= budget => Some(false),
                    Count::MoreThan(_) => None,
                };
                assert_eq!(
                    walk_work(Some(count), budget).fits(),
                    expected,
                    "{count:?} of {budget}"
                );
            }
            assert_eq!(walk_work(None, budget).fits(), None);
        }
    }

    /// Law 4: with no `hi` and no guess a size compares above every other.
    #[test]
    fn unknown_is_the_largest() {
        let unknown = Size::at_least(u64::MAX - 1).point();
        assert_eq!(unknown, Point::Unknown);
        for known in [
            Size::measured(u64::MAX).point(),
            Size::between(0, u64::MAX).point(),
            Size::at_least(0u64).guessed(u64::MAX).point(),
        ] {
            assert!(known < unknown, "{known:?}");
        }
        // An uncounted walk from an unknown seed is unknown work.
        let f = facts(&[], &[]);
        let b = budgets();
        let est = Estimator::new(&NO_WORDS, &f, &b, Some(CAP));
        let work = est
            .of(Ask::Walk {
                from: 1,
                line: 10,
                walk: TARGET,
            })
            .work;
        assert_eq!(work.point(), Point::Unknown);
        assert_eq!(est.of(Ask::Own(1)).kept.point(), Point::Unknown);
    }

    /// An uncounted walk is guessed at its seed's rows, against its own
    /// budget: a guess, never a bound.
    #[test]
    fn an_uncounted_walk_is_guessed_from_its_seed() {
        let b = budgets();
        let f = facts(&[(1, Count::Exact(150)), (2, Count::Exact(4))], &[]);
        let est = Estimator::new(&NO_WORDS, &f, &b, Some(CAP));
        let dir = est
            .of(Ask::Walk {
                from: 1,
                line: 10,
                walk: HELD,
            })
            .work;
        let kfree = est
            .of(Ask::Walk {
                from: 2,
                line: 11,
                walk: TARGET,
            })
            .work;
        assert_eq!(dir.known(), Known::Guess);
        assert_eq!(dir.guess(), Some(share(150, b.extent_walk)));
        assert_eq!(kfree.guess(), Some(share(4, b.target_walk)));
        // 4/30,000 < 150/500,000: the guesses order `"kfree"` first, which
        // is why a guess never decides (17-estimator.md §2, rule 7).
        assert!(kfree.point() < dir.point());
    }

    /// Law 7: `over` is never true from a guess, however large.
    #[test]
    fn over_is_never_true_from_a_guess() {
        let b = budgets();
        let f = facts(&[(1, Count::Exact(u64::MAX))], &[]);
        let est = Estimator::new(&NO_WORDS, &f, &b, Some(CAP));
        let walk = Ask::Walk {
            from: 1,
            line: 10,
            walk: TARGET,
        };
        let work = est.of(walk).work;
        assert!(work.guess().is_some_and(|g| g.past()));
        assert_eq!(work.fits(), None);
        assert_eq!(est.over(&[walk]), None);
        assert!(!est.within_budget(&[walk]));
    }

    /// Law 7: `certified` is never true from a guess, however small, and
    /// never without a cap.
    #[test]
    fn certified_is_never_true_from_a_guess() {
        let b = budgets();
        let f = facts(&[(1, Count::Exact(1))], &[]);
        let est = Estimator::new(&NO_WORDS, &f, &b, Some(CAP));
        let walk = Ask::Walk {
            from: 1,
            line: 10,
            walk: HELD,
        };
        assert!(est.of(walk).work.guess().is_some_and(|g| g.within()));
        assert!(!est.certified(&[walk]));
        assert!(!est.within_budget(&[walk]));
        let blind = Estimator::new(&NO_WORDS, &f, &b, None);
        assert!(blind.within_budget(&[Ask::Own(1)]));
        assert!(!blind.certified(&[Ask::Own(1)]));
        assert_eq!(blind.over(&[Ask::Own(1)]), None);
    }

    /// Law 6: the same facts, budgets and cap give the same estimates, by
    /// two estimators or twice by one.
    #[test]
    fn an_estimate_is_pure() {
        let b = budgets();
        let f = facts(
            &[(1, Count::Exact(30)), (2, Count::MoreThan(CAP))],
            &[
                ((10, HELD), Count::Exact(7)),
                ((11, TARGET), Count::MoreThan(9)),
            ],
        );
        let asks = [
            Ask::Own(1),
            Ask::Own(2),
            Ask::Own(3),
            Ask::Budgeted(2),
            Ask::Walk {
                from: 1,
                line: 10,
                walk: HELD,
            },
            Ask::Walk {
                from: 2,
                line: 11,
                walk: TARGET,
            },
            Ask::Walk {
                from: 1,
                line: 12,
                walk: REFERRED,
            },
        ];
        let one = Estimator::new(&NO_WORDS, &f, &b, Some(CAP));
        let copy = f.clone();
        let other = Estimator::new(&NO_WORDS, &copy, &b, Some(CAP));
        for ask in asks {
            assert_eq!(one.of(ask), one.of(ask));
            assert_eq!(one.of(ask), other.of(ask));
            assert_eq!(one.over(&[ask]), other.over(&[ask]));
            assert_eq!(one.certified(&[ask]), other.certified(&[ask]));
        }
    }

    /// The budget of a walk: from a target, the target budget; every other
    /// walk, the extent budget.
    #[test]
    fn a_walk_from_a_target_is_under_the_target_budget() {
        let b = budgets();
        assert_eq!(walk_budget(TARGET, &b), b.target_walk);
        for walk in [REFERRED, HELD, HOLDING] {
            assert_eq!(walk_budget(walk, &b), b.extent_walk);
        }
    }

    // ---- law 2: a test never adds rows (unit E3) ---------------------------

    /// Words with these conjuncts and sources (`None`: `all`).
    fn w(conjuncts: &[&str], sources: Option<&[&str]>) -> Words {
        Words {
            conjuncts: conjuncts.iter().map(|c| c.to_string()).collect(),
            sources: sources.map(|s| s.iter().map(|s| s.to_string()).collect()),
        }
    }

    /// An IR of statements `%1, %2, …` with these words.
    fn ir_of(words: &[Words]) -> Ir {
        Ir::new(
            words
                .iter()
                .enumerate()
                .map(|(i, words)| super::super::Instruction {
                    value: i + 1,
                    op: super::super::Op::Statement(super::super::StatementOp {
                        tree: 0,
                        parent: None,
                        role: crate::statement::Role::Required,
                        kind: super::super::Kind::Plain,
                        tests_name: false,
                        words: Some(words.clone()),
                        quiet: false,
                        operands: Vec::new(),
                        text: String::new(),
                    }),
                })
                .collect(),
        )
    }

    /// No larger by its words: every conjunct of the other, and a source no
    /// larger (`all` the largest; a union no smaller than its parts).
    #[test]
    fn dominance_is_more_conjuncts_and_a_source_no_larger() {
        let all = w(&[], None);
        let func = w(&["func"], None);
        let func_p = w(&["func", "p"], None);
        let data = w(&["data"], None);
        let x = w(&["func"], Some(&["#x"]));
        let xy = w(&["func"], Some(&["#x", "#y"]));
        for (a, b, no_larger) in [
            (&func, &all, true),
            (&all, &func, false),
            (&func_p, &func, true),
            (&func, &func_p, false),
            (&func, &data, false),
            (&data, &func, false),
            (&func, &func, true),
            (&x, &func, true),
            (&func, &x, false),
            (&x, &xy, true),
            (&xy, &x, false),
            (&xy, &func, true),
            (&w(&[], Some(&["#x"])), &func, false),
        ] {
            assert_eq!(a.no_larger_than(b), no_larger, "{a:?} against {b:?}");
        }
    }

    /// Law 2: a statement no larger by its words than one counted exactly
    /// takes that count as its upper end (a bound, never measured, never a
    /// guess); one no smaller takes it as its lower end; one that cannot be
    /// compared takes nothing.
    #[test]
    fn dominance_gives_an_upper_end() {
        let ir = ir_of(&[
            w(&["func"], None),
            w(&["func", "p"], None),
            w(&["data"], None),
            w(&[], None),
        ]);
        let f = facts(&[(1, Count::Exact(30))], &[]);
        let b = budgets();
        let est = Estimator::new(&ir, &f, &b, Some(CAP));
        let narrower = est.of(Ask::Own(2));
        assert_eq!(narrower.kept, Size::between(0, 30));
        assert_eq!(narrower.kept.known(), Known::Bound);
        assert_eq!(narrower.kept.guess(), None);
        assert_eq!(narrower.work.hi(), Some(share(30, b.extent_walk)));
        assert!(est.within_budget(&[Ask::Own(2)]));
        assert!(est.certified(&[Ask::Own(2)]));
        assert_eq!(est.of(Ask::Own(3)).kept, Size::at_least(0));
        let wider = est.of(Ask::Own(4)).kept;
        assert_eq!((wider.lo(), wider.hi()), (30, None));
        // The driver of a core nothing starts, under its own budget.
        assert_eq!(
            est.of(Ask::Budgeted(2)).work.hi(),
            Some(share(30, b.all_rows))
        );
    }

    /// Law 2, `17-estimator.md` §3 (b), (c): a cut under more conditions
    /// proves the cut under fewer, so the statement with fewer is known over
    /// though nothing counted it; a cut under fewer proves nothing of more.
    #[test]
    fn a_cut_under_more_tests_proves_a_cut_under_fewer() {
        let ir = ir_of(&[
            w(&["func"], None),
            w(&["func", "p"], None),
            w(&["func", "p", "q"], None),
            w(&[], None),
        ]);
        let f = facts(&[(2, Count::MoreThan(CAP))], &[]);
        let b = budgets();
        let est = Estimator::new(&ir, &f, &b, Some(CAP));
        for fewer in [1, 4] {
            let kept = est.of(Ask::Own(fewer)).kept;
            assert_eq!((kept.lo(), kept.hi()), (CAP + 1, None), "%{fewer}");
            assert_eq!(est.over(&[Ask::Own(fewer)]), Some(Over::Cap), "%{fewer}");
        }
        assert_eq!(est.of(Ask::Own(3)).kept, Size::at_least(0));
        assert_eq!(est.over(&[Ask::Own(3)]), None);
        // Past a budget it is known over the budget too.
        let f = facts(&[(2, Count::MoreThan(b.all_rows))], &[]);
        let est = Estimator::new(&ir, &f, &b, None);
        assert_eq!(est.over(&[Ask::Budgeted(1)]), Some(Over::Budget));
        assert_eq!(est.over(&[Ask::Budgeted(3)]), None);
    }

    /// Law 2: a union is no smaller than any of its parts, and `all` no
    /// smaller than any source.
    #[test]
    fn a_union_is_no_smaller_than_its_parts() {
        let ir = ir_of(&[
            w(&[], Some(&["#x"])),
            w(&[], Some(&["#x", "#y"])),
            w(&[], None),
        ]);
        let b = budgets();
        let f = facts(&[(1, Count::Exact(5))], &[]);
        let est = Estimator::new(&ir, &f, &b, Some(CAP));
        for union in [2, 3] {
            let kept = est.of(Ask::Own(union)).kept;
            assert_eq!((kept.lo(), kept.hi()), (5, None), "%{union}");
        }
        let f = facts(&[(2, Count::Exact(9))], &[]);
        let est = Estimator::new(&ir, &f, &b, Some(CAP));
        assert_eq!(est.of(Ask::Own(1)).kept, Size::between(0, 9));
        let kept = est.of(Ask::Own(3)).kept;
        assert_eq!((kept.lo(), kept.hi()), (9, None));
    }

    /// Law 2 is fed by counts only: a statement's own measurement is not
    /// widened by it, a statement with no count gives nothing, and what it
    /// derives carries no guess.
    #[test]
    fn a_guess_never_feeds_law_2() {
        let ir = ir_of(&[w(&["func"], None), w(&["func", "p"], None), w(&[], None)]);
        let b = budgets();
        // %1 measured: neither %2's cut nor anything else moves it.
        let f = facts(&[(1, Count::Exact(7)), (2, Count::MoreThan(CAP))], &[]);
        let est = Estimator::new(&ir, &f, &b, Some(CAP));
        assert_eq!(est.of(Ask::Own(1)).kept, Size::measured(7));
        // A walk from %1 has a guess; nothing of it reaches an own read.
        let walk = Ask::Walk {
            from: 1,
            line: 10,
            walk: HELD,
        };
        assert!(est.of(walk).work.guess().is_some());
        for v in [2, 3] {
            assert_eq!(est.of(Ask::Own(v)).kept.guess(), None, "%{v}");
            assert_eq!(est.of(Ask::Own(v)).work.guess(), None, "%{v}");
        }
        // Nothing counted: nothing derived.
        let none = facts(&[], &[]);
        let est = Estimator::new(&ir, &none, &b, Some(CAP));
        for v in [1, 2, 3] {
            assert_eq!(est.of(Ask::Own(v)).kept.point(), Point::Unknown, "%{v}");
            assert_eq!(est.over(&[Ask::Own(v)]), None);
            assert!(!est.certified(&[Ask::Own(v)]));
        }
    }

    /// Law 2 never measures: a statement whose ends meet by what others'
    /// counts say was still not read, so it is not whole (no ids are in
    /// hand); a bound at its lower end is dropped.
    #[test]
    fn law_2_never_measures() {
        let ir = ir_of(&[
            w(&["func"], None),
            w(&["func", "p"], None),
            w(&["func", "p", "q"], None),
        ]);
        let b = budgets();
        let f = facts(&[(1, Count::Exact(1001)), (3, Count::MoreThan(CAP))], &[]);
        let est = Estimator::new(&ir, &f, &b, Some(CAP));
        let kept = est.of(Ask::Own(2)).kept;
        assert_eq!((kept.lo(), kept.hi()), (CAP + 1, None));
        assert_ne!(kept.known(), Known::Measured);
        let f = facts(&[(1, Count::Exact(0))], &[]);
        let est = Estimator::new(&ir, &f, &b, Some(CAP));
        assert_eq!(est.of(Ask::Own(2)).kept, Size::at_least(0));
    }

    /// THE SMALLEST (laws 2 and 4): the smallest point; unknown the
    /// largest; of a tie, one no larger by its words than the others; then
    /// the lower number.
    #[test]
    fn the_smallest_is_by_size_then_by_words_then_by_number() {
        let ir = ir_of(&[
            w(&[], None),
            w(&["func"], None),
            w(&["data"], None),
            w(&[], None),
        ]);
        let b = budgets();
        let own = |vs: &[Value]| vs.iter().map(|&v| Ask::Budgeted(v)).collect::<Vec<_>>();
        let smallest =
            |f: &Counts, vs: &[Value]| Estimator::new(&ir, f, &b, None).smallest(&own(vs));
        // `all { some func }`: `all` cut, `func` not counted: law 2.
        let cut_all = facts(&[(1, Count::MoreThan(CAP))], &[]);
        assert_eq!(smallest(&cut_all, &[1, 2]), Some(Ask::Budgeted(2)));
        assert_eq!(smallest(&cut_all, &[2, 1]), Some(Ask::Budgeted(2)));
        // `all { some }`: the same words, the first written.
        assert_eq!(smallest(&cut_all, &[1, 4]), Some(Ask::Budgeted(1)));
        assert_eq!(smallest(&cut_all, &[4, 1]), Some(Ask::Budgeted(1)));
        // Two tests that cannot be compared: the first written.
        assert_eq!(smallest(&cut_all, &[1, 3, 2]), Some(Ask::Budgeted(2)));
        // A size known beats words and number: unknown is the largest.
        let small_data = facts(&[(3, Count::Exact(5))], &[]);
        assert_eq!(smallest(&small_data, &[1, 2, 3]), Some(Ask::Budgeted(3)));
        // `all` counted gives what is no larger its upper end: they tie on
        // it, and the words decide.
        let small_all = facts(&[(1, Count::Exact(3))], &[]);
        assert_eq!(smallest(&small_all, &[1, 3]), Some(Ask::Budgeted(3)));
        let data_counted = facts(&[(3, Count::Exact(40)), (2, Count::Exact(41))], &[]);
        assert_eq!(smallest(&data_counted, &[1, 2, 3]), Some(Ask::Budgeted(3)));
        assert_eq!(smallest(&cut_all, &[]), None);
    }

    /// Shares compare as fractions (A4e's two cores).
    #[test]
    fn shares_compare_as_fractions() {
        // "Run" against "Errorf".
        assert!(share(3_533, 500_000) < share(18_252, 30_000));
        // sched/core.c: the file against "schedule".
        assert!(share(920, 500_000) < share(556, 30_000));
        assert!(share(1, 2) > share(2, 5));
        assert!(share(30_000, 30_000).within());
        assert!(share(30_001, 30_000).past());
    }

    // ---- unit E4: of alternative drivers, the cheapest drives -------------

    fn w_(from: Value, line: Value, walk: Walk) -> Ask {
        Ask::Walk { from, line, walk }
    }

    /// CHEAPER, THE TABLE (`17-estimator.md` §2): a range certainly below
    /// another wins; else points (measured, else the clamped guess, else
    /// unknown, the largest); else a tie (`None`).  Work is summed over
    /// asks, each the share of its own budget.
    #[test]
    fn cheaper_by_ranges_then_points_then_a_tie() {
        use Ordering::{Greater, Less};
        let b = budgets();
        let f = facts(
            &[
                (1, Count::Exact(150)),
                (2, Count::Exact(4)),
                (3, Count::MoreThan(CAP)),
            ],
            &[
                ((10, TARGET), Count::MoreThan(30_000)),
                ((11, HELD), Count::Exact(102_833)),
                ((12, HELD), Count::Exact(13_931)),
                ((13, HELD), Count::MoreThan(100)),
                ((14, TARGET), Count::Exact(15_000)),
                ((15, HELD), Count::Exact(250_000)),
                ((16, HELD), Count::Exact(250_001)),
            ],
        );
        let est = Estimator::new(&NO_WORDS, &f, &b, None);
        let kfree = [Ask::Own(2), w_(2, 10, TARGET)];
        let dir = [Ask::Own(1), w_(1, 11, HELD), w_(1, 12, HELD)];
        type Case = (Vec<Ask>, Vec<Ask>, Option<Ordering>, &'static str);
        let cases: Vec<Case> = vec![
            // A range certainly below: the measured directory against
            // references past their budget.
            (
                dir.to_vec(),
                kfree.to_vec(),
                Some(Less),
                "measured below at least",
            ),
            (
                kfree.to_vec(),
                dir.to_vec(),
                Some(Greater),
                "the same, the other way",
            ),
            // Known past a budget after one that is not, though it works
            // less in all: 30,001 of 30,000 against three halves.
            (
                vec![w_(2, 10, TARGET)],
                vec![w_(1, 14, TARGET), w_(1, 14, TARGET), w_(1, 14, TARGET)],
                Some(Greater),
                "known over last",
            ),
            // Points: a guess orders where nothing settles it (4/30,000
            // against 150/500,000).
            (
                vec![w_(2, 20, TARGET)],
                vec![w_(1, 21, HELD)],
                Some(Less),
                "two guesses",
            ),
            // A guess below a measurement: the guess, as a point.
            (
                vec![w_(2, 20, TARGET)],
                vec![w_(1, 11, HELD)],
                Some(Less),
                "guess < measured",
            ),
            // A guess clamped up to what is known: at least 101 rows from a
            // seed of 4.
            (
                vec![w_(2, 13, HELD)],
                vec![w_(2, 22, HELD)],
                Some(Greater),
                "clamped guess",
            ),
            // Unknown is the largest: a walk from a cut statement.
            (
                vec![w_(3, 23, HELD)],
                vec![w_(1, 11, HELD)],
                Some(Greater),
                "unknown largest",
            ),
            (
                vec![w_(3, 23, HELD)],
                vec![w_(3, 24, TARGET)],
                None,
                "two unknowns tie",
            ),
            (
                vec![Ask::Own(3)],
                vec![Ask::Own(4)],
                Some(Greater),
                "a read already cut after one never read",
            ),
            // Summed across budgets: 15,000 of 30,000 is 250,000 of 500,000.
            (
                vec![w_(1, 14, TARGET)],
                vec![w_(1, 15, HELD)],
                None,
                "equal shares",
            ),
            (
                vec![w_(1, 14, TARGET)],
                vec![w_(1, 16, HELD)],
                Some(Less),
                "one row more",
            ),
            (
                vec![w_(1, 14, TARGET), w_(1, 14, TARGET)],
                vec![w_(1, 16, HELD)],
                Some(Greater),
                "two halves",
            ),
        ];
        for (a, b2, expected, why) in cases {
            assert_eq!(est.cheaper(&a, &b2), expected, "{why}");
        }
        // The cheapest: a tie to the one listed first.
        let (half_t, half_e, blind) = ([w_(1, 14, TARGET)], [w_(1, 15, HELD)], [w_(3, 23, HELD)]);
        assert_eq!(est.cheapest(&[&half_e, &half_t]), Some(0));
        assert_eq!(est.cheapest(&[&half_t, &half_e]), Some(0));
        let three: [&[Ask]; 3] = [&kfree, &dir, &blind];
        assert_eq!(est.cheapest(&three), Some(1));
        assert_eq!(est.cheapest(&[]), None);
    }

    /// TO_MEASURE, THE TABLE: nothing where fewer than two alternatives a
    /// count could choose differ in walks not measured; the cheapest by the
    /// guesses to their budgets until one is measured within them; then a
    /// later one's next walk only as far as it could still win (a tie to
    /// the one listed first); none of one known past a budget, past its
    /// bound, or that no count can make known.
    #[test]
    fn to_measure_names_the_counts_that_could_change_the_choice() {
        let b = budgets();
        let est_of = |f: &Counts| -> Vec<Vec<(Ask, u64)>> {
            let est = Estimator::new(&NO_WORDS, f, &b, None);
            let a: [Ask; 3] = [Ask::Own(1), w_(1, 10, HELD), w_(1, 10, REFERRED)];
            let c: [Ask; 2] = [Ask::Own(2), w_(2, 11, TARGET)];
            let blind: [Ask; 1] = [Ask::Own(3)];
            vec![
                est.to_measure(&[&a, &c]),
                est.to_measure(&[&a]),
                est.to_measure(&[&a, &blind]),
                est.to_measure(&[&a, &a]),
            ]
        };
        let own = [
            (1, Count::Exact(150)),
            (2, Count::Exact(4)),
            (3, Count::MoreThan(CAP)),
        ];
        // Nothing counted: `c` is the cheaper guess, counted to its budget.
        let got = est_of(&facts(&own, &[]));
        assert_eq!(got[0], vec![(w_(2, 11, TARGET), b.target_walk)]);
        assert!(got[1].is_empty(), "one alternative");
        assert!(got[2].is_empty(), "the other no count makes known");
        assert!(got[3].is_empty(), "the same walks");
        // `c` past its budget: known cut, `a` is the one left; nothing to
        // count, the choice is made.
        let past = facts(&own, &[((11, TARGET), Count::MoreThan(30_000))]);
        assert!(est_of(&past)[0].is_empty());
        // With a third alternative still open, the cheaper of the two left
        // is counted to its budgets.
        let est = Estimator::new(&NO_WORDS, &past, &b, None);
        let a: [Ask; 3] = [Ask::Own(1), w_(1, 10, HELD), w_(1, 10, REFERRED)];
        let c: [Ask; 2] = [Ask::Own(2), w_(2, 11, TARGET)];
        let d: [Ask; 2] = [Ask::Own(2), w_(2, 12, HELD)];
        assert_eq!(
            est.to_measure(&[&a, &c, &d]),
            vec![(w_(2, 12, HELD), 500_000)]
        );
        // `c` measured (6,000 of 30,000 + 4 of 500,000 = 100,004 of
        // 500,000): `a`'s first walk as far as it could still win, its own
        // 150 counted in, a tie to `a` (listed first).
        let c_known = facts(&own, &[((11, TARGET), Count::Exact(6_000))]);
        assert_eq!(est_of(&c_known)[0], vec![(w_(1, 10, HELD), 99_854)]);
        let one = facts(
            &own,
            &[
                ((11, TARGET), Count::Exact(6_000)),
                ((10, HELD), Count::Exact(854)),
            ],
        );
        assert_eq!(est_of(&one)[0], vec![(w_(1, 10, REFERRED), 99_000)]);
        // Past its bound: no more.
        let beyond = facts(
            &own,
            &[
                ((11, TARGET), Count::Exact(6_000)),
                ((10, HELD), Count::MoreThan(99_854)),
            ],
        );
        assert!(est_of(&beyond)[0].is_empty());
        // Everything measured: nothing.
        let all = facts(
            &own,
            &[
                ((11, TARGET), Count::Exact(6_000)),
                ((10, HELD), Count::Exact(854)),
                ((10, REFERRED), Count::Exact(1)),
            ],
        );
        assert!(est_of(&all)[0].is_empty());
        // Listed the other way, the tie goes to `c`: one row less.
        let est = Estimator::new(&NO_WORDS, &c_known, &b, None);
        let a: [Ask; 3] = [Ask::Own(1), w_(1, 10, HELD), w_(1, 10, REFERRED)];
        let c: [Ask; 2] = [Ask::Own(2), w_(2, 11, TARGET)];
        assert_eq!(est.to_measure(&[&c, &a]), vec![(w_(1, 10, HELD), 99_853)]);
        // `a` measured first and cheaper by the guesses no longer: `c`
        // counted only as far as it could still win.
        let a_known = facts(
            &own,
            &[
                ((10, HELD), Count::Exact(10)),
                ((10, REFERRED), Count::Exact(10)),
            ],
        );
        let est = Estimator::new(&NO_WORDS, &a_known, &b, None);
        // `a`: 170 of 500,000; `c`: its own 4, so 166 of 500,000 left,
        // 9.96 of 30,000: 9 (a tie goes to `a`).
        assert_eq!(est.to_measure(&[&a, &c]), vec![(w_(2, 11, TARGET), 9)]);
    }

    /// The most rows that keep a sum below a target, at every edge.
    #[test]
    fn the_rows_left_to_win() {
        let t = Work::new(10, 100);
        assert_eq!(t.rows_left(Work::ZERO, 100, false), Some(9));
        assert_eq!(t.rows_left(Work::ZERO, 100, true), Some(10));
        assert_eq!(t.rows_left(Work::new(10, 100), 100, false), None);
        assert_eq!(t.rows_left(Work::new(10, 100), 100, true), Some(0));
        assert_eq!(t.rows_left(Work::new(11, 100), 100, true), None);
        // Across budgets: 1/10 of 30,000 is 3,000.
        assert_eq!(t.rows_left(Work::ZERO, 30_000, true), Some(3_000));
        // At most the budget.
        assert_eq!(
            Work::new(5, 1).rows_left(Work::ZERO, 30_000, true),
            Some(30_000)
        );
    }

    // ---- unit E6: every read is printed against its estimate --------------

    /// The atoms `askl explain` prints a size as: measured, a bound (from 0
    /// or not), at least, a guess after what is known, unknown; a work over
    /// its budget.
    #[test]
    fn a_size_prints_as_what_is_known_of_it() {
        for (size, atom) in [
            (Size::measured(7u64), "7"),
            (Size::measured(0u64), "0"),
            (Size::between(0u64, 9), "..9"),
            (Size::between(3u64, 9), "3..9"),
            (Size::at_least(1001u64), "1001.."),
            (Size::at_least(0u64), "?"),
            (Size::at_least(0u64).guessed(4), "~4"),
            (Size::at_least(5u64).guessed(40), "5..~40"),
            (Size::between(0u64, 9).guessed(4), "..9~4"),
        ] {
            assert_eq!(size.atom(), atom, "{size:?}");
        }
        // Five cases, one word each: no fact is called a guess.
        for (size, provenance) in [
            (Size::measured(7u64), Provenance::Measured),
            (Size::between(0u64, 9), Provenance::Bound),
            (Size::between(3u64, 9).guessed(4), Provenance::Bound),
            (Size::at_least(1001u64), Provenance::AtLeast),
            (Size::at_least(5u64).guessed(40), Provenance::AtLeast),
            (Size::at_least(0u64).guessed(4), Provenance::Guess),
            (Size::at_least(0u64), Provenance::Unknown),
        ] {
            assert_eq!(size.provenance(), provenance, "{size:?}");
        }
        assert_eq!(
            walk_work(None, 500_000).provenance(),
            Provenance::Unknown,
            "no rows of a budget is nothing known"
        );
        assert_eq!(
            walk_work(Some(Count::MoreThan(9)), 500_000).provenance(),
            Provenance::AtLeast
        );
        let b = budgets();
        assert_eq!(
            walk_work(Some(Count::Exact(3_533)), b.extent_walk).atom(),
            "3533/500000"
        );
        assert_eq!(
            walk_work(Some(Count::MoreThan(b.target_walk)), b.target_walk).atom(),
            "30001../30000"
        );
        assert_eq!(walk_work(None, b.target_walk).atom(), "?/30000");
        assert_eq!(
            walk_work(None, b.target_walk)
                .guessed(share(4, b.target_walk))
                .atom(),
            "~4/30000"
        );
    }

    /// What is said of a read: its one ask's estimate, or of a walk's arms
    /// each one's work and the union of what they keep (at least any arm's,
    /// at most their sum when every arm has an upper end: only containment
    /// from the parent has one).
    #[test]
    fn a_walks_arms_keep_their_union() {
        let b = budgets();
        let f = facts(
            &[(1, Count::Exact(4))],
            &[
                ((10, HELD), Count::Exact(9)),
                ((10, REFERRED), Count::Exact(30)),
                ((11, HELD), Count::Exact(2)),
                ((11, HOLDING), Count::Exact(3)),
            ],
        );
        let est = Estimator::new(&NO_WORDS, &f, &b, Some(CAP));
        let walk = |line, walk| Ask::Walk {
            from: 1,
            line,
            walk,
        };
        let own = est.said(&[Ask::Own(1)], 1);
        assert_eq!(own.kept, Size::measured(4));
        assert_eq!(own.work, vec![Size::measured(share(4, b.extent_walk))]);
        assert_eq!(
            (own.keeps, own.work_provenance()),
            (1, Provenance::Measured)
        );
        // A reference arm has no upper end: neither has the union.
        let mixed = est.said(&[walk(10, REFERRED), walk(10, HELD)], 2);
        assert_eq!(mixed.kept, Size::at_least(0));
        assert_eq!(mixed.work.len(), 2);
        assert_eq!(mixed.work_provenance(), Provenance::Measured);
        // Containment from the parent: at most what it walked.
        let held = est.said(&[walk(11, HELD)], 2);
        assert_eq!(held.kept, Size::between(0, 2));
        // From the child, a parent keeps every place of its thing: no upper
        // end, and none for a union with it.
        let both = est.said(&[walk(11, HELD), walk(11, HOLDING)], 2);
        assert_eq!(both.kept, Size::at_least(0));
        // Uncounted: its work a guess.
        let blind = est.said(&[walk(12, HELD)], 2);
        assert_eq!(blind.work_provenance(), Provenance::Guess);
        assert_eq!(blind.kept.atom(), "?");
    }

    /// THE SOUNDNESS CHECK: what a read kept contradicts a measurement or a
    /// bound only past its upper end; never a lower end, never a guess.
    #[test]
    fn an_actual_contradicts_only_an_upper_end() {
        let said = |kept: Size<u64>| Said {
            work: Vec::new(),
            kept,
            keeps: 1,
        };
        assert!(!said(Size::measured(5)).contradicted_by(5));
        assert!(!said(Size::measured(5)).contradicted_by(0));
        assert!(said(Size::measured(5)).contradicted_by(6));
        assert!(!said(Size::between(2, 9)).contradicted_by(9));
        assert!(!said(Size::between(2, 9)).contradicted_by(1));
        assert!(said(Size::between(2, 9)).contradicted_by(10));
        assert!(!said(Size::at_least(1001)).contradicted_by(3));
        assert!(!said(Size::at_least(0).guessed(2)).contradicted_by(u64::MAX));
    }

    /// WHAT A READ WALKED AGAINST ITS WORK (unit E8): a measured work must
    /// be what a step that did not stop walked; a bound or a lower end must
    /// hold it; a step that stopped walked at least its budget plus one,
    /// which only an upper end below contradicts; a guess, or an arm that
    /// reports nothing, is never checked.  Printed in the form of `work=`.
    #[test]
    fn a_walk_contradicts_only_what_was_known_of_its_work() {
        let share = |n: u128| Share::new(n, 500_000);
        let said = |work: Vec<Size<Share>>| Said {
            work,
            kept: Size::at_least(0),
            keeps: 1,
        };
        let walked = |rows: u64, stopped: bool| {
            Some(Walked {
                rows,
                budget: 500_000,
                stopped,
            })
        };
        let measured = said(vec![Size::measured(share(37)), Size::measured(share(0))]);
        assert!(measured
            .work_contradicted_by(&[walked(37, false), walked(0, false)])
            .is_empty());
        assert_eq!(
            measured.work_contradicted_by(&[walked(36, false), walked(1, false)]),
            vec![0, 1]
        );
        assert_eq!(
            measured.work_contradicted_by(&[walked(500_001, true), None]),
            vec![0]
        );
        let bound = said(vec![Size::between(share(2), share(9))]);
        assert!(bound.work_contradicted_by(&[walked(9, false)]).is_empty());
        assert_eq!(bound.work_contradicted_by(&[walked(1, false)]), vec![0]);
        assert_eq!(bound.work_contradicted_by(&[walked(10, false)]), vec![0]);
        let past = said(vec![Size::at_least(share(500_001))]);
        assert!(past
            .work_contradicted_by(&[walked(500_001, true)])
            .is_empty());
        assert_eq!(past.work_contradicted_by(&[walked(40, false)]), vec![0]);
        let guess = said(vec![Size::at_least(share(0)).guessed(share(150))]);
        assert!(guess
            .work_contradicted_by(&[walked(102_833, false)])
            .is_empty());
        assert!(guess.work_contradicted_by(&[None]).is_empty());
        assert_eq!(walked(37, false).unwrap().atom(), "37/500000");
        assert_eq!(walked(500_001, true).unwrap().atom(), "500001../500000");
    }

    /// LAW 3 CHECKED (unit E8): along containment alone, a read keeps at
    /// most the pairs its arms walked; a reference arm, or an arm that
    /// reports nothing, leaves it unchecked.
    #[test]
    fn kept_past_walked_is_checked_along_containment_from_the_parent_only() {
        let walked = |rows: u64| {
            Some(Walked {
                rows,
                budget: 500_000,
                stopped: false,
            })
        };
        let referred = Walk {
            from: End::Parent,
            arm: Arm::References,
        };
        assert!(!kept_past_walked(3, &[(HELD, walked(3))]));
        assert!(kept_past_walked(4, &[(HELD, walked(3))]));
        assert!(!kept_past_walked(
            4,
            &[(HELD, walked(3)), (referred, walked(0))]
        ));
        assert!(!kept_past_walked(4, &[(HELD, None)]));
        assert!(!kept_past_walked(4, &[]));
        // A parent walked to from its child keeps every place of its
        // thing: one pair to a directory, all its places.
        assert!(!kept_past_walked(1_524, &[(HOLDING, walked(1))]));
    }
}
