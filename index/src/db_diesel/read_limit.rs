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

use super::selection::EphContext;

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

#[cfg(test)]
mod tests {
    use super::*;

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
