//! The budgets of `place_reads` (`7-ir.md` §4 rule 3; decision 11).
//!
//! One value, injected: [`crate::execution_context::ExecutionContext::budgets`]
//! holds the request's, which `askl explain` places the plan with and a test
//! sets; the bounded count read (`index::db_diesel::SideCount`) is given its
//! bounds from it.
//!
//! WHAT THESE ARE NOT.  The engine's caps of today are other quantities and
//! stay where they are (unit A3 merges none of them): the read cap and the
//! probe cap (1,000 instances: how many rows one statement's read or probe
//! returns before it is cut), the per-node edge cap, and the probe walk's
//! fence (`PROBE_ROLE_ROWS_PER_CAP` = 10 rows per row of the probe cap) and
//! the ask's (`ASK_REFERENCES_PER_CAP` = 200).  The budgets here bound the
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
    /// K: one read holds at most this many tests.  A sanity ceiling, not a
    /// bound on cost (`7-ir.md` §5: no plan went bad up to eight tests).
    pub tests: usize,
    /// D: the tests of one read nest at most this deep.
    pub depth: usize,
}

/// Decision 11: the walk budget from a target, in references.
pub const TARGET_WALK: u64 = 30_000;
/// The extent budget, in rows (`2-algebra.md` §5).
pub const EXTENT_WALK: u64 = 500_000;
/// K = 16 (`7-ir.md` §4 rule 3).
pub const TESTS: usize = 16;
/// D.  OPEN (A3): the design gives no number ("depth D is not measured
/// yet", `7-ir.md` §4 rule 3).  Eight is taken: twice the deepest core of
/// the adversarial cases (case 17, a chain of four under a directory), and
/// the number of tests up to which `7-ir.md` §5 measured that no plan went
/// bad.  To be measured with A4's compiled cores.
pub const DEPTH: usize = 8;

impl Default for Budgets {
    fn default() -> Self {
        Self {
            target_walk: TARGET_WALK,
            extent_walk: EXTENT_WALK,
            tests: TESTS,
            depth: DEPTH,
        }
    }
}
