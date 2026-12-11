//! The budgets of `place_reads` (`7-ir.md` §4 rule 3; decision 11).
//!
//! One value, injected: [`crate::execution_context::ExecutionContext::budgets`]
//! holds the request's, which `askl explain` places the plan with and a test
//! sets; the bounded count read (`index::db_diesel::SideCount`) is given its
//! bounds from it.
//!
//! WHAT THESE ARE NOT.  The engine's caps of today are other quantities and
//! stay where they are (unit A3 merges none of them): the read cap (1,000
//! symbols, every row of each: how many symbols one statement's read keeps
//! before it is cut, its rows bounded by 10 × the cap, `KEPT_ROWS_PER_CAP`,
//! unit U2) and the
//! probe cap (1,000 instances: how many rows a probe returns before it is
//! cut), the per-node edge cap, the derive's budget
//! of references (`PROBE_ROLE_ROWS_PER_CAP` = 10 rows per row of the read
//! cap) and the ask's (`ASK_REFERENCES_PER_CAP` = 200).  The budgets here bound the
//! WALK a read is driven by, counted in the rows the walk visits, and how
//! many tests one read may hold.

/// The budgets a placement keeps every read within.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budgets {
    /// A walk from a target (references to a set of symbols) reads at most
    /// this many references (decision 11: about 30,000).
    pub target_walk: u64,
    /// A walk of an extent (what a set of instances holds or refers to, or
    /// a statement's own rows) reads at most this many rows, counted in the
    /// row type it visits (about 500,000).
    pub extent_walk: u64,
    /// A core nothing names a start of spends at most this many rows on its
    /// driver and on each walk from it (unit C4, [`ALL_ROWS`]).
    pub all_rows: u64,
    /// K: one read holds at most this many tests ([`TESTS`]).
    pub tests: usize,
    /// D: the tests of one read nest at most this deep ([`DEPTH`]).
    pub depth: usize,
}

/// Decision 11: the walk budget from a target, in references.
pub const TARGET_WALK: u64 = 30_000;
/// The extent budget, in rows (`2-algebra.md` §5).
pub const EXTENT_WALK: u64 = 500_000;
/// A CORE NOTHING STARTS SPENDS AT MOST THIS MANY ROWS ON ITS DRIVER AND ON
/// EACH WALK FROM IT (unit C4), in place of the extent and target budgets:
/// such a core (`all { some func }`) is bound to be cut on a large index and
/// needs only the read cap of each statement.  Past it the read is cut, "at
/// least N" of every statement.  First measured with the root alone bounded
/// (the walks at the extent budget):
/// Measured on the kernel (dev, warm, third of three `EXPLAIN (ANALYZE,
/// BUFFERS)`, JIT taken out): at the extent budget (500,000 rows) `all {
/// some func }` took 8.1 s and `all where func { some func }` 2.9 s; with
/// the root read to 5,000 / 10,000 / 30,000 / 100,000 rows, 334 / 375 / 585
/// / 1,252 ms and 393 / 502 / 1,138 / 1,626 ms.  The owner, 2026-12-04:
/// "500000 is far too much I think even 5000 or 10000 is enough"; 10,000
/// keeps both reads at about 0.5 s or below.  About 320 ms of each is a floor
/// that does not depend on it (the far statement's candidates, read from
/// the whole index under its words and semi-joined to the walk); the rest
/// grows by about 10 to 30 µs per root row.  A read that stops as soon as
/// enough rows pass is a later unit.
pub const ALL_ROWS: u64 = 10_000;
/// K = 48 tests in one read (unit C4, the owner's decision of 2026-12-04
/// after `13-one-read-limits.md`).  Measured on the kernel (dev, warm,
/// third run): one statement with T children costs about 75 ms of planning
/// and 35 ms of execution at T = 48, 133 ms and 70 ms at 64; planning is
/// quadratic in fan-out (the empty-core facts repeat the other children's
/// tests per child) and crosses 100 ms at about 56 children.  It was 16, the
/// sanity ceiling of `7-ir.md` §4 rule 3.
pub const TESTS: usize = 48;
/// D = 8 levels of tests in one read (unit D8, the owner's decision of
/// 2026-12-05 after `14-m1-report.md`: "Lower it to 8").  A chain of named
/// statements costs about 0.7 ms of planning a statement at any depth (each
/// is read whole by itself and is no test), but a run of unnamed (`some`)
/// levels makes one read walk everything reachable, level after level.
/// Measured on the kernel (dev, warm, third run): `"vfs_read" { some func
/// ×10 { "rcu_report_unblock_qs_rnp" } }` (12 statements, 10 unnamed
/// levels, within D = 16) took 3.0 s as one read and came back cut with no
/// rows, where its stages answer it whole, 17 rows, in about 0.2 s of
/// reads; a run of 6 unnamed levels is 11.5 ms as one read and 203 ms
/// staged.  The line to a named end is a test too: a run of 7 unnamed
/// levels between two names nests 8, one of 8 nests 9 and is staged.  A
/// core past K or D is read in stages (unit G1a, `plan::place::StagedCore`),
/// and a ring is held to this limit.  It was 8 until unit C4 raised it to 16
/// ("I think 16 for staging should be enough", `13-one-read-limits.md`).
pub const DEPTH: usize = 8;

impl Budgets {
    /// THE FIRST ROUND OF A PER-ROW TEST (unit A4f, "a `some` leaf is
    /// tested, not walked"; `7-ir.md` §4 rule 3): the rows each arm of the
    /// test reads of ONE of `rows` rows before that row is undecided,
    /// `⌊extent_walk / rows⌋`, so the round reads at most the extent budget
    /// per arm (one more per row: a prefix is read to `k + 1` to tell "ran
    /// out" from "more", as every bounded read here).  With no rows, the
    /// whole budget.  The second round gives the undecided rows what the
    /// rows the first decided did not read of [`Self::extent_walk`].
    pub fn per_row_prefix(&self, rows: usize) -> u64 {
        self.extent_walk / (rows.max(1) as u64)
    }
}

impl Default for Budgets {
    fn default() -> Self {
        Self {
            target_walk: TARGET_WALK,
            extent_walk: EXTENT_WALK,
            all_rows: ALL_ROWS,
            tests: TESTS,
            depth: DEPTH,
        }
    }
}
