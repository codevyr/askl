//! The limit a read applies.
//!
//! A READ IS CUT WHEN IT RETURNS AS MANY ROWS AS ITS LIMIT.
//!
//! A read that can stop short is written with a `LIMIT` one row above what
//! it may keep (`read_cap + 1`, a page of `n` asks for `n + 1`), and the row
//! count it returns says whether it stopped short: as many rows as the limit
//! is a cut.  [`ReadLimit`] is that one value: the site binds it, tests its
//! rows against it, and hands it to the SQL trace, which records it and says
//! "cut" by the same comparison (`sql_trace::TracedLimit`).  The three cannot
//! disagree because there is one number and one test.
//!
//! A bounded `WITH` step (`relation::Relation::bounded`) is not a read
//! limit: its overflow is reported by a row of the statement's own, and its
//! budget is no `LIMIT` the rows are counted against.

use super::selection::{EphContext, ResultBudget};

/// The `LIMIT` a read is written with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ReadLimit(i64);

impl ReadLimit {
    /// No limit: `i64::MAX`, which keeps every `.limit()` call uniform and
    /// never cuts.
    pub const UNLIMITED: ReadLimit = ReadLimit(i64::MAX);

    /// The safety limit of a request whose per-read cap is `read_cap`: one
    /// row more than the cap, or none when the cap is `0` (disabled).
    pub fn safety(read_cap: usize) -> Self {
        match read_cap {
            0 => Self::UNLIMITED,
            cap => Self(cap as i64 + 1),
        }
    }

    /// The safety limit of the request `eph` is the context of.
    pub fn of(eph: &EphContext) -> Self {
        Self::safety(eph.read_cap())
    }

    /// One row more than `n`: a page of `n`, a count capped at `n`, a probe
    /// that may resolve up to `n` ids.
    pub fn one_more_than(n: usize) -> Self {
        Self(n as i64 + 1)
    }

    /// Exactly `limit` rows.
    pub const fn rows(limit: i64) -> Self {
        Self(limit)
    }

    /// The value the `LIMIT` is written with.
    pub const fn get(self) -> i64 {
        self.0
    }

    /// Whether a read that returned `rows` rows under this limit was cut:
    /// it returned as many rows as the limit (`rows >= limit`).  For a
    /// capped count, `rows` is the count.
    pub fn is_cut(self, rows: usize) -> bool {
        rows as i128 >= self.0 as i128
    }
}

/// The bound a statement's own read runs under, decided by its caller.
///
/// Two limits meet in it:
///
///  * the RESULT BUDGET's leaf limit (`ResultBudget::leaf_limit`, cap × 8
///    rows), for a BARE statement only: one whose rows nobody else reads.
///    It shapes the answer, and a read it cut is `budget_bounded`.  A
///    statement that is not bare drops it, because its rows feed a
///    neighbour's intersection and a cut below the resolved set would drop
///    valid results.  Whether a statement is bare is the caller's decision
///    (`stage_read`: no edge consumes its rows, and no `Scope` on either
///    side).
///  * the SAFETY limit, `read_cap + 1` (`ReadLimit::safety`): no read
///    returns too much data, bare or not.  `read_cap == 0` disables it.
///
/// The read applies the tighter of the two ([`ReadBound::limit`]); a read
/// that filled it is `capped`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadBound {
    budget: Option<ReadLimit>,
    safety: ReadLimit,
}

impl ReadBound {
    /// The bound of a bare statement: the budget's leaf limit, if there is
    /// a budget, under the safety limit.
    pub fn bare(budget: ResultBudget, read_cap: usize) -> Self {
        Self {
            budget: budget.leaf_limit(),
            safety: ReadLimit::safety(read_cap),
        }
    }

    /// The bound of a statement that is not bare: the safety limit alone.
    pub fn composed(read_cap: usize) -> Self {
        Self {
            budget: None,
            safety: ReadLimit::safety(read_cap),
        }
    }

    /// The bound under `eph`'s result budget and read cap, for a statement
    /// that is `bare` or not.
    pub fn of(eph: &EphContext, bare: bool) -> Self {
        if bare {
            Self::bare(eph.result_budget(), eph.read_cap())
        } else {
            Self::composed(eph.read_cap())
        }
    }

    /// The budget's leaf limit, when it applies.
    pub fn budget(self) -> Option<ReadLimit> {
        self.budget
    }

    /// The limit the read is written with: the tighter of the two.
    pub fn limit(self) -> ReadLimit {
        self.budget
            .map_or(self.safety, |budget| budget.min(self.safety))
    }

    /// Whether a read that returned `rows` rows was cut by the budget.
    pub fn budget_bounded(self, rows: usize) -> bool {
        self.budget.is_some_and(|budget| budget.is_cut(rows))
    }

    /// Whether a read that returned `rows` rows was cut by the limit it
    /// was written with.
    pub fn capped(self, rows: usize) -> bool {
        self.limit().is_cut(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const READ_CAP: usize = 1000;

    #[test]
    fn a_bare_read_under_a_budget_is_bounded_by_the_budget() {
        // One symbol of budget is a leaf limit of 8 rows, tighter than the
        // safety limit of 1001.
        let bound = ReadBound::bare(ResultBudget::symbols(1), READ_CAP);
        assert_eq!(bound.budget(), Some(ReadLimit::rows(8)));
        assert_eq!(bound.limit(), ReadLimit::rows(8));
        assert!(!bound.budget_bounded(7));
        assert!(!bound.capped(7));
        assert!(bound.budget_bounded(8));
        assert!(bound.capped(8));
    }

    #[test]
    fn a_bare_read_under_a_large_budget_is_bounded_by_the_safety_limit() {
        // 1000 symbols of budget is 8000 rows, looser than 1001.
        let bound = ReadBound::bare(ResultBudget::symbols(READ_CAP), READ_CAP);
        assert_eq!(bound.budget(), Some(ReadLimit::rows(8000)));
        assert_eq!(bound.limit(), ReadLimit::safety(READ_CAP));
        assert!(bound.capped(READ_CAP + 1));
        assert!(!bound.budget_bounded(READ_CAP + 1));
    }

    #[test]
    fn a_bare_read_without_a_budget_has_the_safety_limit_alone() {
        let bound = ReadBound::bare(ResultBudget::UNLIMITED, READ_CAP);
        assert_eq!(bound.budget(), None);
        assert_eq!(bound.limit(), ReadLimit::safety(READ_CAP));
        assert!(!bound.capped(READ_CAP));
        assert!(bound.capped(READ_CAP + 1));
        assert!(!bound.budget_bounded(READ_CAP + 1));
        assert_eq!(bound, ReadBound::composed(READ_CAP));
    }

    #[test]
    fn a_read_that_is_not_bare_drops_the_budget() {
        let bound = ReadBound::composed(READ_CAP);
        assert_eq!(bound.budget(), None);
        assert_eq!(bound.limit(), ReadLimit::safety(READ_CAP));
        assert!(!bound.budget_bounded(READ_CAP + 1));
        assert!(bound.capped(READ_CAP + 1));
    }

    #[test]
    fn a_read_cap_of_zero_leaves_the_budget_alone_or_nothing() {
        let budgeted = ReadBound::bare(ResultBudget::symbols(1), 0);
        assert_eq!(budgeted.limit(), ReadLimit::rows(8));
        assert!(budgeted.budget_bounded(8));
        assert!(budgeted.capped(8));

        for unbounded in [
            ReadBound::bare(ResultBudget::UNLIMITED, 0),
            ReadBound::composed(0),
        ] {
            assert_eq!(unbounded.budget(), None);
            assert_eq!(unbounded.limit(), ReadLimit::UNLIMITED);
            assert!(!unbounded.capped(isize::MAX as usize - 1));
            assert!(!unbounded.budget_bounded(isize::MAX as usize - 1));
        }
    }

    #[test]
    fn the_bound_of_a_context_is_its_budget_and_read_cap() {
        let mut eph = EphContext::rooted(vec![]);
        eph.set_read_cap(READ_CAP);
        eph.set_result_budget(ResultBudget::symbols(1));
        assert_eq!(
            ReadBound::of(&eph, true),
            ReadBound::bare(ResultBudget::symbols(1), READ_CAP)
        );
        assert_eq!(ReadBound::of(&eph, false), ReadBound::composed(READ_CAP));
    }

    #[test]
    fn a_read_the_budget_cut_is_capped_too() {
        // The limit applied is never looser than the budget, so a read the
        // budget cut filled the applied limit as well.
        for bound in [
            ReadBound::bare(ResultBudget::symbols(1), READ_CAP),
            ReadBound::bare(ResultBudget::symbols(READ_CAP), READ_CAP),
            ReadBound::bare(ResultBudget::symbols(1), 0),
        ] {
            for rows in [0, 7, 8, 9, READ_CAP, READ_CAP + 1, 8000, 8001] {
                assert!(!bound.budget_bounded(rows) || bound.capped(rows));
            }
        }
    }

    #[test]
    fn a_read_is_cut_from_as_many_rows_as_its_limit() {
        let limit = ReadLimit::rows(4);
        assert!(!limit.is_cut(3));
        assert!(limit.is_cut(4));
        assert!(limit.is_cut(5));
    }

    #[test]
    fn the_safety_limit_is_one_row_above_the_cap_and_none_without_one() {
        assert_eq!(ReadLimit::safety(3).get(), 4);
        assert!(!ReadLimit::safety(3).is_cut(3));
        assert!(ReadLimit::safety(3).is_cut(4));
        assert_eq!(ReadLimit::safety(0), ReadLimit::UNLIMITED);
        assert_eq!(ReadLimit::safety(0).get(), i64::MAX);
        assert!(!ReadLimit::UNLIMITED.is_cut(isize::MAX as usize - 1));
    }

    #[test]
    fn one_more_than_n_is_cut_by_n_plus_one_rows() {
        assert_eq!(ReadLimit::one_more_than(10).get(), 11);
        assert!(!ReadLimit::one_more_than(10).is_cut(10));
        assert!(ReadLimit::one_more_than(10).is_cut(11));
        // A probe cap of 0 still reads one row: there is no "disabled" here.
        assert_eq!(ReadLimit::one_more_than(0).get(), 1);
        assert!(ReadLimit::one_more_than(0).is_cut(1));
    }

    #[test]
    fn the_tighter_of_two_limits_is_the_smaller() {
        assert_eq!(
            ReadLimit::rows(8).min(ReadLimit::safety(1000)),
            ReadLimit::rows(8)
        );
        assert_eq!(
            ReadLimit::rows(8).min(ReadLimit::UNLIMITED),
            ReadLimit::rows(8)
        );
    }
}
