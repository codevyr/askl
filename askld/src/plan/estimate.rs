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
//! 3. KEPT ≤ WALKED, where the SQL shows it: a walk along containment keeps
//!    at most the pairs it walked (the compiled read's walk,
//!    `containment::has_pairs_from_rows`, reads no pair the count's
//!    `has_role_cte_body` does not, and keeps distinct instances of them).
//!    NOT for the reference arms: a plain reference belongs to every
//!    declaration around it (`attribution::belongs_to`, `relation = 0`), so
//!    a walk from a target keeps more declarations than it walked
//!    references; an extent walk keeps every instance of each symbol
//!    referred to, more instances than references.  Their counts give
//!    `kept` no `hi`.
//! 4. UNKNOWN IS LARGEST: with no `hi` and no guess a size compares above
//!    every other ([`Point`]).
//! 6. PURE: an estimate is a function of the facts and the budgets.
//! 7. MUTE: no guess reaches a decision: [`Estimator::over`],
//!    [`Estimator::certified`] and [`Estimator::within_budget`] read `lo`
//!    and `hi` only.  In unit E1 nothing in the placement reads a guess.
//!
//! What it does not do yet (later units): order reads by work (`cheaper`,
//! E4), name the counts that would settle a guess (`to_measure`), law 2
//! (dominance by own words, E3).

use std::cmp::Ordering;

use super::{Arm, Budgets, Count, Counts, End, Value, Walk};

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

/// The one module that says how large a read is (unit E1).
#[derive(Debug, Clone, Copy)]
pub struct Estimator<'a> {
    facts: &'a Counts,
    budgets: &'a Budgets,
    /// The read cap kept rows are judged against; `None` where the caller
    /// has none (the placement of unit E1, whose modes are decided by the
    /// walk budgets alone).
    cap: Option<u64>,
}

impl<'a> Estimator<'a> {
    pub fn new(facts: &'a Counts, budgets: &'a Budgets, cap: Option<u64>) -> Self {
        Self {
            facts,
            budgets,
            cap,
        }
    }

    /// THE ONE QUESTION: what `ask` works and keeps.
    ///
    /// - An own read: its rows are what its count says (a probe, the given
    ///   or label rows, a stage), both kept and worked; a whole probe is
    ///   measured, a cut one at least the cap plus one; with no count,
    ///   nothing is known.
    /// - A walk counted: its work is the count (exact: measured; past its
    ///   bound: at least the bound plus one); along containment, what it
    ///   keeps is at most what it walked (law 3).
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
                let kept = match (count, walk.arm) {
                    (Some(Count::Exact(n)), Arm::Containment) => Size::between(0, n),
                    _ => Size::at_least(0),
                };
                let seed = self.own(from, self.budgets.extent_walk).kept;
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

    fn own(&self, v: Value, budget: u64) -> Estimate {
        let rows = rows_of(self.facts.own.get(&v).copied());
        Estimate {
            work: rows.map(|r| Share::new(r, budget)),
            kept: as_kept(rows),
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const CAP: u64 = 1000;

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
        let est = Estimator::new(&f, &b, Some(CAP));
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
    /// containment it bounds what the read keeps (law 3); along the
    /// references it does not.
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
        let est = Estimator::new(&f, &b, Some(CAP));
        let walk = |line, walk| Ask::Walk {
            from: 1,
            line,
            walk,
        };
        let held = est.of(walk(10, HELD));
        assert_eq!(held.work, Size::measured(share(900, b.extent_walk)));
        assert_eq!(held.kept, Size::between(0, 900));
        assert_eq!(est.of(walk(11, HOLDING)).kept, Size::between(0, 12));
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
        assert!(est.certified(&[walk(11, HOLDING)]));
        assert!(est.certified(&[walk(10, HELD)]));
        let small = Estimator::new(&f, &b, Some(899));
        assert!(!small.certified(&[walk(10, HELD)]));
        assert!(Estimator::new(&f, &b, Some(900)).certified(&[walk(10, HELD)]));
        assert!(!est.certified(&[walk(12, TARGET)]));
    }

    /// A count past its budget gives the work's `lo`: known over budget,
    /// and nothing of `hi`.  A count stopped below the budget (a later
    /// candidate's, `bound_to_beat`) says neither.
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
        let est = Estimator::new(&f, &b, Some(CAP));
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
        let est = Estimator::new(&f, &b, Some(CAP));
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
        let est = Estimator::new(&f, &b, Some(CAP));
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
        let est = Estimator::new(&f, &b, Some(CAP));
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
        let est = Estimator::new(&f, &b, Some(CAP));
        let walk = Ask::Walk {
            from: 1,
            line: 10,
            walk: HELD,
        };
        assert!(est.of(walk).work.guess().is_some_and(|g| g.within()));
        assert!(!est.certified(&[walk]));
        assert!(!est.within_budget(&[walk]));
        let blind = Estimator::new(&f, &b, None);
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
        let one = Estimator::new(&f, &b, Some(CAP));
        let copy = f.clone();
        let other = Estimator::new(&copy, &b, Some(CAP));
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
}
