//! The verdict of an edge expression on a pair, as SQL.
//!
//! **The verdict is rendered once, in SQL, over the columns a grouped read
//! of the pair carries; the engine only splits true from unknown in the
//! bits returned** (`2-algebra.md` §4, `3-architecture.md` §3).
//!
//! A grouped read of a pair carries its summary as eight boolean columns
//! ([`SUMMARY_COLUMNS`]): `has` from the numbering, the other seven
//! aggregated over the pair's rows of `symbol_refs` by
//! [`reference_aggregates`], each the `bool_or` of the row test that is
//! already the one SQL spelling of that fact
//! ([`super::reference_test::passes`]).  [`verdict_sql`] is a boolean SQL
//! expression over those columns, in SQL's own three values: TRUE, NULL for
//! unknown, FALSE.  SQL's `AND`, `OR` and `NOT` on NULL are Kleene's strong
//! connectives, which are the connectives of the edge algebra, so the
//! expression is the normal form written out word for word:
//!
//! - a relationship is `(col IS TRUE)`, or `(col IS NOT TRUE)` negated;
//! - a role is `CASE WHEN role THEN TRUE WHEN unstated THEN NULL ELSE FALSE
//!   END`, and its negation the same with TRUE and FALSE exchanged.
//!
//! A column that is NULL (an outer join found no row of its table) is read
//! as the fact's absence, never as unknown: unknown comes only from the
//! `unstated` column.  `WHERE (verdict)` keeps the pairs where it is true,
//! the only ones a query returns; `WHERE (verdict) IS NULL` are the
//! undecided pairs a notice counts.
//!
//! No symbol or instance type appears here; the relation and role numbers
//! in the aggregates are rendered from their enums by `passes`, as every
//! read renders them.  No regex.
//!
//! An agreement test pins this rendering to [`PairSummary::verdict`] and to
//! the direct evaluation of the expression as written, on every summary a
//! pair can have, in Postgres.
//!
//! THE GROUPED READ (unit PA2) groups the reference rows a read already
//! made by pair and keeps the pairs [`PairTest::having`] says, over the
//! aggregates themselves ([`SummaryColumns::aggregated`]): the compiled
//! core's walks (`read/compiled.rs`, `Steps::judged`) and the derives
//! (`read/derive.rs`).  What a pair is kept for is [`PairKeep`]: what is
//! known true, what may be (under an odd number of `no`, the sign law), or
//! exactly what is unknown (what a notice counts).

use super::reference_test::passes;
#[cfg(doc)]
use crate::edge::PairSummary;
use crate::edge::{AtomSet, Conj, EdgeAtom, EdgeNf, RefTest};
use crate::roles::{Relation, Roles};

/// The names a grouped read gives the eight summary columns, in the order
/// of their bits ([`EdgeAtom::bit`], then `unstated`).
pub const SUMMARY_COLUMNS: [&str; 8] = [
    "has", "refs", "declares", "holds", "calls", "writes", "takes", "unstated",
];

/// Where the summary columns of a pair are: one SQL expression per bit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummaryColumns {
    columns: [String; 8],
}

impl SummaryColumns {
    /// The columns of [`SUMMARY_COLUMNS`] on the relation `alias`
    /// (`s.has`, `s.refs`, …).
    pub fn qualified(alias: &str) -> SummaryColumns {
        SummaryColumns {
            columns: SUMMARY_COLUMNS.map(|name| format!("{alias}.{name}")),
        }
    }

    /// The columns of a pair as the aggregates over its reference rows,
    /// named `rows` (columns `roles` and `relation`), for a `HAVING`: the
    /// seven of [`reference_aggregates`], and `has` false.  A group
    /// expression (`EdgeClass::Group`) has no `has`, so it reads none.
    pub fn aggregated(rows: &str) -> SummaryColumns {
        let aggregates = reference_aggregates(rows);
        let mut columns: [String; 8] = Default::default();
        columns[0] = "FALSE".to_string();
        for (i, (_, sql)) in aggregates.into_iter().enumerate() {
            columns[i + 1] = sql;
        }
        SummaryColumns { columns }
    }

    /// The columns of a pair over BOTH TABLES (unit TT1), as the aggregates
    /// over its rows named `rows`: a reference row carries its `roles` and
    /// `relation`, a containment row NULL in both and `contained` true (the
    /// parent holds an instance of the target symbol).  `has` is
    /// `bool_or(contained)`; the other seven are [`Self::aggregated`]'s,
    /// which a containment row leaves alone (`bool_or` skips its NULL).
    pub fn two_tables(rows: &str) -> SummaryColumns {
        let mut columns = Self::aggregated(rows);
        columns.columns[0] = format!("bool_or({rows}.contained)");
        columns
    }

    /// The SQL of each bit, in the order of [`SUMMARY_COLUMNS`]: what a
    /// grouped read selects, named by them.
    pub fn select_list(&self) -> String {
        self.columns
            .iter()
            .zip(SUMMARY_COLUMNS)
            .map(|(sql, name)| format!("{sql} AS {name}"))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn atom(&self, atom: EdgeAtom) -> &str {
        &self.columns[atom as usize]
    }

    fn unstated(&self) -> &str {
        &self.columns[7]
    }
}

/// SQL: the verdict of `e` on the pair whose summary is in `cols`: TRUE,
/// NULL (unknown) or FALSE.  Parenthesised.
pub fn verdict_sql(e: &EdgeNf, cols: &SummaryColumns) -> String {
    let conjs: Vec<String> = e
        .conjunctions()
        .iter()
        .map(|conj| conj_sql(*conj, cols))
        .collect();
    format!("({})", conjs.join(" OR "))
}

fn conj_sql(conj: Conj, cols: &SummaryColumns) -> String {
    let literals: Vec<String> = literals(conj.positive(), true, cols)
        .chain(literals(conj.negative(), false, cols))
        .collect();
    format!("({})", literals.join(" AND "))
}

fn literals(
    atoms: AtomSet,
    positive: bool,
    cols: &SummaryColumns,
) -> impl Iterator<Item = String> + '_ {
    atoms.iter().map(move |atom| {
        let col = cols.atom(atom);
        match (atom.is_role(), positive) {
            (false, true) => format!("({col} IS TRUE)"),
            (false, false) => format!("({col} IS NOT TRUE)"),
            (true, true) => format!(
                "(CASE WHEN {col} THEN TRUE WHEN {} THEN NULL ELSE FALSE END)",
                cols.unstated()
            ),
            (true, false) => format!(
                "(CASE WHEN {col} THEN FALSE WHEN {} THEN NULL ELSE TRUE END)",
                cols.unstated()
            ),
        }
    })
}

/// SQL: WHAT A PAIR SHOWS (unit TT1, [`EdgeNf::shows_symbol`] written out):
/// TRUE where a kept pair shows its target SYMBOL (every row of it), FALSE
/// where it shows the instances the parent holds.  A conjunction counts by
/// `keep` (`Sure`: true; otherwise true or unknown), and shows the symbol
/// when `has` is not among its positive words and it has one, or has none
/// and a reference relates the pair.  Only read of a pair `keep` keeps.
pub fn shows_symbol_sql(e: &EdgeNf, keep: PairKeep, cols: &SummaryColumns) -> String {
    let counts = match keep {
        PairKeep::Sure => PairKeep::Sure,
        PairKeep::Possible | PairKeep::Unknown => PairKeep::Possible,
    };
    let arms: Vec<String> = e
        .conjunctions()
        .iter()
        .filter(|conj| !conj.positive().contains(EdgeAtom::Has))
        .map(|conj| {
            let counted = counts.sql(&conj_sql(*conj, cols));
            if conj.positive().is_empty() {
                format!(
                    "({counted} AND ({} IS TRUE OR {} IS TRUE OR {} IS TRUE))",
                    cols.atom(EdgeAtom::Refs),
                    cols.atom(EdgeAtom::Declares),
                    cols.atom(EdgeAtom::Holds)
                )
            } else {
                counted
            }
        })
        .collect();
    if arms.is_empty() {
        "FALSE".to_string()
    } else {
        format!("({})", arms.join(" OR "))
    }
}

/// WHICH PAIRS A GROUPED READ KEEPS (unit PA2; `DECISIONS.md` "The pair
/// test", the sign law): a pair is kept or shown only on what is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PairKeep {
    /// The expression is known true of the pair: what a line keeps under an
    /// even number of `no` (none at all included).
    Sure,
    /// True or unknown: under an odd number of `no` what may be there counts
    /// as present (the antijoin's line, or a line inside it).
    Possible,
    /// Exactly unknown: the pairs a notice counts as undecided.
    Unknown,
}

impl PairKeep {
    /// The keep of a line under the sign law: `possible` when an unknown
    /// pair counts as present there (`Under::widens`, the reference
    /// evaluator's `line_test`).
    pub fn of_sign(possible: bool) -> PairKeep {
        if possible {
            PairKeep::Possible
        } else {
            PairKeep::Sure
        }
    }

    /// SQL: `verdict` (TRUE, NULL or FALSE) is one this keeps.
    pub fn sql(self, verdict: &str) -> String {
        match self {
            PairKeep::Sure => format!("({verdict} IS TRUE)"),
            PairKeep::Possible => format!("({verdict} IS NOT FALSE)"),
            PairKeep::Unknown => format!("({verdict} IS NULL)"),
        }
    }
}

/// A LINE DECIDED ON THE PAIR, as a read takes it (unit PA2): the
/// expression's normal form and which pairs it keeps.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PairTest {
    pub nf: EdgeNf,
    pub keep: PairKeep,
}

impl PairTest {
    pub fn new(nf: EdgeNf, keep: PairKeep) -> PairTest {
        PairTest { nf, keep }
    }

    /// THE EXPRESSION IS READ OVER TWO TABLES (unit TT1,
    /// [`EdgeClass::TwoTable`](crate::edge::EdgeClass::TwoTable)): `has`
    /// beside a reference word in one conjunction, or a conjunction with no
    /// positive word (a bare `not calls`).  Its pairs are made of reference
    /// rows and containment rows together ([`SummaryColumns::two_tables`]).
    pub fn two_tables(&self) -> bool {
        self.nf.class() == crate::edge::EdgeClass::TwoTable
    }

    /// The summary columns of a group of `rows`: over the reference rows,
    /// or over both tables' rows ([`Self::two_tables`]).
    pub fn columns(&self, rows: &str) -> SummaryColumns {
        if self.two_tables() {
            SummaryColumns::two_tables(rows)
        } else {
            SummaryColumns::aggregated(rows)
        }
    }

    /// SQL for a `HAVING`: the pair whose rows are the group of `rows`
    /// (columns `roles` and `relation`, and `contained` over two tables) is
    /// one this keeps.
    pub fn having(&self, rows: &str) -> String {
        self.keep.sql(&verdict_sql(&self.nf, &self.columns(rows)))
    }

    /// SQL for a `HAVING` or a filter: a pair this keeps shows its target
    /// symbol (`true`) or the held instances (`false`), over the group of
    /// `rows` ([`shows_symbol_sql`]).
    pub fn shows(&self, rows: &str) -> String {
        shows_symbol_sql(&self.nf, self.keep, &self.columns(rows))
    }

    /// The rows a read for this test reads, of `reads` (the rows the pairs
    /// are made of, `EdgeNf::reads`): for what is known true of an
    /// expression that negates nothing, only the rows of its positive words
    /// ([`EdgeNf::true_rows`]: no other row makes a pair true); otherwise
    /// every row, which a role left unknown or a `not` needs.
    pub fn rows(&self, reads: crate::edge::Edge) -> crate::edge::Edge {
        if self.decides_under_a_cut() {
            self.nf.true_rows()
        } else {
            reads
        }
    }

    /// Whether a read cut at its budget may still keep the pairs it read:
    /// only what is known true of an expression that negates nothing stays
    /// true on the lines not read ([`EdgeNf::negates_nothing`]); a cut read
    /// decides nothing else (under `no` its parent is undecided anyway).
    pub fn decides_under_a_cut(&self) -> bool {
        self.keep == PairKeep::Sure && self.nf.negates_nothing()
    }
}

/// SQL: the seven reference columns of a pair's summary, aggregated over
/// its rows of the reference table named `reference` (columns `roles` and
/// `relation`), each with its name from [`SUMMARY_COLUMNS`].  `has` is not
/// among them: containment is no row of that table.
pub fn reference_aggregates(reference: &str) -> [(&'static str, String); 7] {
    let fact = |test: RefTest| {
        let sql = passes(reference, test).expect("a single fact is never every row");
        format!("bool_or({sql})")
    };
    let role = |role: Roles| fact(RefTest::stating(role).expect("one role"));
    [
        (SUMMARY_COLUMNS[1], fact(RefTest::ORDINARY)),
        (
            SUMMARY_COLUMNS[2],
            fact(RefTest::relation(Relation::Declares)),
        ),
        (SUMMARY_COLUMNS[3], fact(RefTest::relation(Relation::Holds))),
        (SUMMARY_COLUMNS[4], role(Roles::CALL)),
        (SUMMARY_COLUMNS[5], role(Roles::WRITE)),
        (SUMMARY_COLUMNS[6], role(Roles::TAKE)),
        (SUMMARY_COLUMNS[7], fact(RefTest::UNSTATED)),
    ]
}

#[cfg(test)]
mod tests;
