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

/// WHAT THE READ CAP COUNTS: SYMBOLS (`DECISIONS.md` §4g, unit U2).
///
/// A read that keeps a statement's rows "to the read cap" keeps the rows of
/// at most `cap + 1` SYMBOLS, every row it has of each, and at most
/// `cap × KEPT_ROWS_PER_CAP` rows in all (the kept-rows budget, 10,000 at
/// the default cap of 1,000).  It is cut when it found more than `cap`
/// symbols (it kept `cap + 1`, the "+1" saying there were more), or when
/// its rows ran past the kept-rows budget.  Under the law one symbol brings
/// all its things (`init_module`: 9,714 declarations; a directory: 1,524
/// places), so a cap on rows cut answers that are whole in symbols; the
/// rows are still bounded, by a budget of their own, so that a cut read
/// reads a bounded number of rows to count its symbols and a statement
/// hands a bounded number on.  What an answer carries per node is bounded
/// by the answer itself (its first instances and their total), not here.
///
/// Every read with a cap follows this one rule: the compiled core's rows of
/// each statement (`read::compiled`), the derive reads an optional statement
/// lists from (`read::derive`), the leaf a core tests per row, and the rows
/// of a statement read back by id ([`ReadBound::by_ids`]: bounded by the ids
/// the read that chose them kept).  With the cap disabled (`read_cap == 0`)
/// neither bound applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SymbolCap {
    symbols: ReadLimit,
    rows: ReadLimit,
}

impl SymbolCap {
    /// The cap whose symbols are limited by `symbols` (one more than the
    /// read cap, [`ReadLimit::safety`]): at most `cap × KEPT_ROWS_PER_CAP`
    /// rows; with no symbol limit, no row limit either.
    pub fn of_limit(symbols: ReadLimit) -> Self {
        let rows = if symbols == ReadLimit::UNLIMITED {
            ReadLimit::UNLIMITED
        } else {
            let cap = symbols.get().saturating_sub(1).max(0);
            let per = super::read::KEPT_ROWS_PER_CAP as i64;
            ReadLimit::rows(cap.saturating_mul(per).saturating_add(1))
        };
        Self { symbols, rows }
    }

    /// The cap of the request `eph` is the context of.
    pub fn of(eph: &EphContext) -> Self {
        Self::of_limit(ReadLimit::of(eph))
    }

    /// The `LIMIT` of the distinct symbols kept: one more than the cap.
    pub fn symbols(self) -> ReadLimit {
        self.symbols
    }

    /// The `LIMIT` of the rows kept: one more than the kept-rows budget.
    pub fn rows(self) -> ReadLimit {
        self.rows
    }

    /// Whether a read that kept `rows` rows of `symbols` distinct symbols
    /// was cut: more symbols than the cap, or rows past the budget.
    pub fn is_cut(self, symbols: usize, rows: usize) -> bool {
        self.symbols.is_cut(symbols) || self.rows.is_cut(rows)
    }

    /// Whether `rows` rows ran past the kept-rows budget.
    pub fn rows_cut(self, rows: usize) -> bool {
        self.rows.is_cut(rows)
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
    /// The statement's rows are read BY ID ([`Self::by_ids`]): at most
    /// this many, the ids a read kept to the read cap chose.
    ids: Option<ReadLimit>,
}

impl ReadBound {
    /// The bound of a bare statement: the budget's leaf limit, if there is
    /// a budget, under the safety limit.
    pub fn bare(budget: ResultBudget, read_cap: usize) -> Self {
        Self {
            budget: budget.leaf_limit(),
            safety: ReadLimit::safety(read_cap),
            ids: None,
        }
    }

    /// The bound of a statement that is not bare: the safety limit alone.
    pub fn composed(read_cap: usize) -> Self {
        Self {
            budget: None,
            safety: ReadLimit::safety(read_cap),
            ids: None,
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

    /// THE STATEMENT'S ROWS ARE READ BY THESE `ids` (unit U2): a read
    /// kept to the read cap chose them ([`SymbolCap`]: the rows of at most
    /// `cap + 1` symbols, within the kept-rows budget) and said whether it was
    /// cut, so the read of those rows is bounded by the ids and cut by
    /// nothing: its own `LIMIT` is one more than their number, and neither
    /// the safety limit (which counts rows, not symbols) nor the budget
    /// cuts it.  The neighbour families read with them keep [`Self::limit`].
    pub fn by_ids(self, ids: usize) -> Self {
        Self {
            ids: Some(ReadLimit::one_more_than(ids)),
            ..self
        }
    }

    /// The limit the read is written with: the tighter of the two.  The
    /// statement's own rows read by id are bounded by [`Self::rows_limit`].
    pub fn limit(self) -> ReadLimit {
        self.budget
            .map_or(self.safety, |budget| budget.min(self.safety))
    }

    /// The limit the statement's own rows are read with: [`Self::limit`],
    /// or, read by id, one more than the ids ([`Self::by_ids`]).
    pub fn rows_limit(self) -> ReadLimit {
        self.ids.unwrap_or_else(|| self.limit())
    }

    /// Whether a read that returned `rows` rows was cut by the budget (a
    /// read by id never is).
    pub fn budget_bounded(self, rows: usize) -> bool {
        self.ids.is_none() && self.budget.is_some_and(|budget| budget.is_cut(rows))
    }

    /// Whether a read of the statement's own rows that returned `rows` rows
    /// was cut by the limit it was written with ([`Self::rows_limit`]).
    pub fn capped(self, rows: usize) -> bool {
        self.rows_limit().is_cut(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const READ_CAP: usize = 1000;

    /// THE READ CAP COUNTS SYMBOLS (unit U2): cut past `cap` symbols or past
    /// the kept-rows budget (10 × the cap); disabled with the cap.
    #[test]
    fn the_read_cap_counts_symbols_within_a_row_budget() {
        let cap = SymbolCap::of_limit(ReadLimit::safety(READ_CAP));
        assert_eq!(cap.symbols(), ReadLimit::rows(1001));
        assert_eq!(cap.rows(), ReadLimit::rows(10_001));
        assert!(!cap.is_cut(1, 9_714), "one symbol with many rows is whole");
        assert!(!cap.is_cut(READ_CAP, 10_000));
        assert!(cap.is_cut(READ_CAP + 1, 1_001));
        assert!(cap.is_cut(1, 10_001), "past the kept-rows budget");
        assert_eq!(
            SymbolCap::of_limit(ReadLimit::safety(8)).rows(),
            ReadLimit::rows(81)
        );
        let off = SymbolCap::of_limit(ReadLimit::safety(0));
        assert_eq!(off.rows(), ReadLimit::UNLIMITED);
        assert!(!off.is_cut(isize::MAX as usize - 1, isize::MAX as usize - 1));
    }

    /// A statement's rows read by the ids a read kept to the cap chose are
    /// bounded by those ids and cut by nothing; its families keep the limit.
    #[test]
    fn rows_read_by_id_are_bounded_by_the_ids() {
        let bound = ReadBound::composed(READ_CAP).by_ids(9_714);
        assert_eq!(bound.rows_limit(), ReadLimit::rows(9_715));
        assert_eq!(bound.limit(), ReadLimit::safety(READ_CAP));
        assert!(!bound.capped(9_714));
        let bare = ReadBound::bare(ResultBudget::symbols(1), READ_CAP).by_ids(9_714);
        assert!(!bare.budget_bounded(9_714) && !bare.capped(9_714));
    }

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
