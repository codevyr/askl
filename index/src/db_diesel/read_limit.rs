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

/// WHAT THE READ CAP COUNTS: SYMBOLS (`DECISIONS.md` §4g, units U2, U2b).
///
/// EVERY READ THAT KEEPS A STATEMENT'S ROWS keeps the rows of at most
/// `cap + 1` SYMBOLS, every row it has of each, and at most
/// `cap × KEPT_ROWS_PER_CAP` rows in all (the kept-rows budget, 10,000 at
/// the default cap of 1,000): a statement read on its own (its own read,
/// unit U2b), a probe (with the probe cap, unit U2b), the compiled core's
/// rows of each statement (`read::compiled`), the derive reads an optional
/// statement lists from (`read::derive`) and the leaf a core tests per row.
/// Under the law one symbol brings all its things (`init_module`: 9,714
/// declarations; a directory: 1,524 places), so a cap on rows cut answers
/// that are whole in symbols; the rows are still bounded, by a budget of
/// their own, so that a cut read reads a bounded number of rows and a
/// statement hands a bounded number on.  What an answer carries per node is
/// bounded by the answer itself (its first instances and their total), not
/// here.  A statement's rows read back by the ids such a read chose are
/// bounded by those ids ([`ReadBound::by_ids`]).  With the cap disabled
/// (`read_cap == 0`) neither bound applies.
///
/// A CUT SAYS WHAT IS MISSING ([`CapOutcome`]): past the cap in symbols,
/// symbols are missing; past the row budget with every symbol found, rows
/// of some symbols are ("not every instance read").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SymbolCap {
    symbols: ReadLimit,
    rows: ReadLimit,
}

/// What a read kept to a [`SymbolCap`] found (unit U2b).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapOutcome {
    /// Every row of every symbol: within the cap and the row budget.
    Whole,
    /// Every symbol, some of them in part: within the cap in symbols, past
    /// the row budget in rows.  Only a read that counted its symbols over
    /// all the rows that pass can say it (the symbols step reads the whole
    /// source); what is read from these rows is a lower bound.
    InPart,
    /// More symbols than the cap: symbols are missing.
    Cut,
}

impl CapOutcome {
    /// Whether the rows are a lower bound: in part or cut.
    pub fn is_cut(self) -> bool {
        !matches!(self, CapOutcome::Whole)
    }

    /// The outcome of two reads whose rows are taken together, each of
    /// which found what it says: symbols missing from either are missing
    /// from both; every symbol of each found, every symbol of both is.
    pub fn and(self, other: CapOutcome) -> CapOutcome {
        match (self, other) {
            (CapOutcome::Cut, _) | (_, CapOutcome::Cut) => CapOutcome::Cut,
            (CapOutcome::InPart, _) | (_, CapOutcome::InPart) => CapOutcome::InPart,
            (CapOutcome::Whole, CapOutcome::Whole) => CapOutcome::Whole,
        }
    }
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

    /// A cap of `symbols` and `rows` limits of its own, not tied by
    /// `KEPT_ROWS_PER_CAP`: a test of a small fixture runs past a budget of
    /// a few rows.
    #[cfg(test)]
    pub(crate) fn of_parts(symbols: ReadLimit, rows: ReadLimit) -> Self {
        Self { symbols, rows }
    }

    /// The cap of the request `eph` is the context of.
    pub fn of(eph: &EphContext) -> Self {
        Self::of_limit(ReadLimit::of(eph))
    }

    /// The cap of a probe at `cap` (unit U2b): `cap` symbols, `cap ×
    /// KEPT_ROWS_PER_CAP` rows.  A probe cap of 0 resolves nothing but an
    /// empty statement, as it always did.
    pub fn of_probe(cap: usize) -> Self {
        Self::of_limit(ReadLimit::one_more_than(cap))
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

    /// What a read found that counted `symbols` distinct symbols over all
    /// the rows that pass, and kept `rows` rows of them: cut past the cap
    /// in symbols, in part past the row budget.
    pub fn outcome(self, symbols: usize, rows: usize) -> CapOutcome {
        if self.symbols.is_cut(symbols) {
            CapOutcome::Cut
        } else if self.rows.is_cut(rows) {
            CapOutcome::InPart
        } else {
            CapOutcome::Whole
        }
    }

    /// Whether `rows` rows ran past the kept-rows budget.
    pub fn rows_cut(self, rows: usize) -> bool {
        self.rows.is_cut(rows)
    }

    /// THE `LIMIT` OF A LOOK PAST THE ROW BUDGET (unit H1): one more than
    /// twice the kept-rows budget (20,000 rows at the default cap); none
    /// with no row budget.
    ///
    /// A read past its row budget with every symbol within the cap looks
    /// once more at the step that ran past it, for a row of a symbol it did
    /// not keep ([`CapOutcome`]: found, symbols are missing; none, every
    /// symbol is kept and only rows are).  Unbounded, that look reads the
    /// whole step when it finds nothing: every row of the statement's words,
    /// every reference to the children's symbols, the extents of up to
    /// 10,000 places.  So it is read to this limit, counted as every read
    /// here is (the limit is one row past the budget, the overflow seen in
    /// SQL): it reads the rows the step read once more, and as many again
    /// past them.  A look that reads its step to the end within the limit
    /// settles the question as before; one that runs out has settled
    /// nothing, and the read says the coarse outcome, which is always
    /// true: CUT ("at least N symbols … there may be more"), never "all N
    /// symbols … are here".  Its rows are what the read kept either way.
    pub fn look(self) -> ReadLimit {
        if self.rows == ReadLimit::UNLIMITED {
            ReadLimit::UNLIMITED
        } else {
            let budget = self.rows.get().saturating_sub(1).max(0);
            ReadLimit::rows(budget.saturating_mul(2).saturating_add(1))
        }
    }
}

/// The bound a statement's own read runs under, decided by its caller.
///
/// - Its OWN ROWS are kept to the read cap ([`SymbolCap`], unit U2b): the
///   rows of at most `cap + 1` symbols, within the kept-rows budget; or,
///   read BY ID ([`Self::by_ids`]), bounded by the ids a read kept to the
///   cap chose, and cut by nothing.
/// - The NEIGHBOUR FAMILIES read with them keep the SAFETY limit,
///   `read_cap + 1` rows (`ReadLimit::safety`): no read returns too much
///   data.  `read_cap == 0` disables both.
///
/// The answer's symbol cap (`?limit=`, `limits(symbols=…)`) bounds what the
/// answer shows, after the reads (an assembly cap, which never warns); it
/// bounds no read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadBound {
    safety: ReadLimit,
    /// The statement's rows are read BY ID ([`Self::by_ids`]): at most
    /// this many, the ids a read kept to the read cap chose.
    ids: Option<ReadLimit>,
    /// The statement's symbols were kept already ([`Self::by_kept`]):
    /// whether symbols are missing.
    kept: Option<bool>,
}

/// How a statement's own rows are bounded ([`ReadBound::own`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnRows {
    /// Kept to the read cap: symbols first, then their rows.
    Capped(SymbolCap),
    /// Read by the ids a read kept to the cap chose: at most this many.
    ById(ReadLimit),
    /// The symbols step was made already (the statement's probe at the
    /// read cap, [`ReadBound::by_kept`]): the rows of the symbols it kept,
    /// to the row budget; `cut` when it found more symbols than the cap.
    Kept { cap: SymbolCap, cut: bool },
}

impl ReadBound {
    /// The bound under the read cap `read_cap`.
    pub fn new(read_cap: usize) -> Self {
        Self {
            safety: ReadLimit::safety(read_cap),
            ids: None,
            kept: None,
        }
    }

    /// The bound under `eph`'s read cap.
    pub fn of(eph: &EphContext) -> Self {
        Self::new(eph.read_cap())
    }

    /// THE STATEMENT'S ROWS ARE READ BY THESE `ids` (unit U2): a read
    /// kept to the read cap chose them ([`SymbolCap`]: the rows of at most
    /// `cap + 1` symbols, within the kept-rows budget) and said whether it was
    /// cut, so the read of those rows is bounded by the ids and cut by
    /// nothing: its own `LIMIT` is one more than their number.  The
    /// neighbour families read with them keep [`Self::limit`].
    pub fn by_ids(self, ids: usize) -> Self {
        Self {
            ids: Some(ReadLimit::one_more_than(ids)),
            ..self
        }
    }

    /// THE STATEMENT'S SYMBOLS WERE KEPT ALREADY (unit U2b): its probe, at
    /// a probe cap equal to the read cap, made the symbols step of its own
    /// read ([`super::Index::kept_symbols`]) and the caller wrote the
    /// symbols into the read's predicate, so the read is its rows step:
    /// the rows of those symbols, to the row budget.  `cut`: the probe
    /// found more symbols than the cap.  Without the SQL cache the step
    /// would be read twice: 25 to 35 ms of every glob on the kernel.
    pub fn by_kept(self, cut: bool) -> Self {
        Self {
            kept: Some(cut),
            ..self
        }
    }

    /// The limit the neighbour families are read with: the safety limit.
    pub fn limit(self) -> ReadLimit {
        self.safety
    }

    /// How the statement's own rows are bounded: by id, or kept to the
    /// read cap.
    pub fn own(self) -> OwnRows {
        match (self.ids, self.kept) {
            (Some(ids), _) => OwnRows::ById(ids),
            (None, Some(cut)) => OwnRows::Kept {
                cap: SymbolCap::of_limit(self.safety),
                cut,
            },
            (None, None) => OwnRows::Capped(SymbolCap::of_limit(self.safety)),
        }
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

    /// A cut says what is missing (unit U2b): past the cap in symbols,
    /// symbols; past the row budget with every symbol found, rows.
    #[test]
    fn a_cut_says_whether_symbols_or_rows_are_missing() {
        let cap = SymbolCap::of_limit(ReadLimit::safety(READ_CAP));
        assert_eq!(cap.outcome(1, 9_714), CapOutcome::Whole);
        assert_eq!(cap.outcome(READ_CAP, 10_000), CapOutcome::Whole);
        assert_eq!(cap.outcome(1, 10_001), CapOutcome::InPart);
        assert_eq!(cap.outcome(READ_CAP, 10_001), CapOutcome::InPart);
        assert_eq!(cap.outcome(READ_CAP + 1, 1_001), CapOutcome::Cut);
        assert_eq!(cap.outcome(READ_CAP + 1, 10_001), CapOutcome::Cut);
        assert!(CapOutcome::InPart.is_cut() && CapOutcome::Cut.is_cut());
        assert!(!CapOutcome::Whole.is_cut());
        let probe = SymbolCap::of_probe(8);
        assert_eq!(
            (probe.symbols(), probe.rows()),
            (ReadLimit::rows(9), ReadLimit::rows(81))
        );
        assert_eq!(SymbolCap::of_probe(0).symbols(), ReadLimit::rows(1));
    }

    /// A LOOK PAST THE ROW BUDGET HAS A BUDGET (unit H1): twice the
    /// kept-rows budget, one row more; none with the cap disabled.
    #[test]
    fn a_look_reads_at_most_twice_the_row_budget() {
        let cap = SymbolCap::of_limit(ReadLimit::safety(READ_CAP));
        assert_eq!(cap.look(), ReadLimit::rows(20_001));
        assert!(!cap.look().is_cut(20_000));
        assert!(cap.look().is_cut(20_001));
        assert_eq!(
            SymbolCap::of_limit(ReadLimit::safety(1)).look(),
            ReadLimit::rows(21)
        );
        let small = SymbolCap::of_parts(ReadLimit::rows(2), ReadLimit::rows(5));
        assert_eq!(small.look(), ReadLimit::rows(9));
        let off = SymbolCap::of_limit(ReadLimit::safety(0));
        assert_eq!(off.look(), ReadLimit::UNLIMITED);
    }

    /// A statement's rows read by the ids a read kept to the cap chose are
    /// bounded by those ids and cut by nothing; its families keep the limit.
    #[test]
    fn rows_read_by_id_are_bounded_by_the_ids() {
        let bound = ReadBound::new(READ_CAP).by_ids(9_714);
        assert_eq!(bound.own(), OwnRows::ById(ReadLimit::rows(9_715)));
        assert_eq!(bound.limit(), ReadLimit::safety(READ_CAP));
    }

    /// A statement's own rows are kept to the read cap in symbols, its
    /// families to the safety limit; a read cap of 0 bounds neither.
    #[test]
    fn a_statements_own_rows_are_kept_to_the_read_cap() {
        let bound = ReadBound::new(READ_CAP);
        assert_eq!(
            bound.own(),
            OwnRows::Capped(SymbolCap::of_limit(ReadLimit::safety(READ_CAP)))
        );
        assert_eq!(bound.limit(), ReadLimit::safety(READ_CAP));
        let off = ReadBound::new(0);
        assert_eq!(off.limit(), ReadLimit::UNLIMITED);
        assert_eq!(
            off.own(),
            OwnRows::Capped(SymbolCap::of_limit(ReadLimit::UNLIMITED))
        );
        let mut eph = EphContext::rooted(vec![]);
        eph.set_read_cap(READ_CAP);
        assert_eq!(ReadBound::of(&eph), bound);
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
