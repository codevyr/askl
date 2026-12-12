//! Statements built from named steps.
//!
//! Few reads here are one `SELECT`.  The joins that matter are interval joins
//! on DFS numbers, which the planner cannot estimate, so a read is written as
//! steps whose order we choose: a small set is computed first, materialised,
//! and the next step starts from it.  Three pieces say that once:
//!
//! * [`Relation`] is a named step: `name AS MATERIALIZED (body)`, optionally
//!   bounded in the rows it may read.
//! * [`InstanceSet`] is the set of instances a fragment is written against.
//!   It has the two bindings there are: ids already held, bound as an array,
//!   or the rows of a relation of the same statement.  A fragment takes an
//!   `InstanceSet` and does not know which it got.
//! * [`With`] is the statement: `WITH <relations> <outer>`.  It also carries
//!   the one protocol bounded relations need, a row that says "a step ran
//!   past its budget, so this is not an answer".
//!
//! Ids are the cheap binding and stay the default: a set that is already
//! resolved needs no step of its own.

use diesel::pg::Pg;
use diesel::query_builder::{AstPass, Query, QueryFragment, QueryId};
use diesel::sql_types::Bool;

use super::id_set::canonical_ids;
use super::mixins::EphSqlFragment;
use crate::models_diesel::SymbolInstance;
use crate::symbols::{SymbolId, SymbolInstanceId};

/// The name of a [`Relation`], as the rest of its statement refers to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RelationName(String);

impl RelationName {
    /// The name of a step a statement writes itself, by hand.
    pub(crate) fn named(name: &str) -> Self {
        Self(name.to_string())
    }

    /// `<outer> IN (SELECT <columns> FROM <name>)`: the outer row is one of
    /// the relation's.  `outer` and `columns` are a column or a parenthesised
    /// / comma-separated list of the same length.
    pub(crate) fn holds(&self, outer: &str, columns: &str) -> String {
        format!("{outer} IN (SELECT {columns} FROM {})", self.0)
    }

    /// [`Self::holds`] tested by a HASH of the relation's rows, whatever the
    /// planner estimates: `(<outer> IN (SELECT <columns> FROM <name>)) IS
    /// TRUE` ([`hashed_in`]).  For rows of a step tested against a relation
    /// the same statement built (unit Q3, "a core's own sets are joined by
    /// hash").
    pub(crate) fn hashed(&self, outer: &str, columns: &str) -> String {
        hashed_in(outer, &format!("SELECT {columns} FROM {}", self.0))
    }

    fn count_sql(&self, cmp: &str, rows: i64) -> String {
        format!("(SELECT count(*) FROM {}) {cmp} {rows}", self.0)
    }
}

/// THE ROWS A READ KEEPS OF THE SYMBOLS IT COUNTED (unit D2).
///
/// A read kept to the read cap ([`super::read_limit::SymbolCap`]) counts
/// its symbols over some rows (`counted`, read as `c`) and keeps the rows of
/// the symbols it counted (`kept`, a step with a `symbol` column).  When it
/// says NOT EVERY INSTANCE WAS READ ("all N symbols … are here, but not every
/// instance of them was read"), every symbol it counted must have a row
/// kept: the sentence is true only then.  This is the one place that keeps
/// them, so it holds of every read that says it:
///
/// - counted rows WITHIN the budget (a derive's `derived`, a lone
///   statement's `sym_rows`: read to the budget, the symbols counted over
///   them): [`Self::all`], every counted row of a kept symbol.  Each
///   counted symbol has a counted row, so a kept one.  Where an earlier
///   step of a derive read its symbols whole (the held symbols, the
///   symbols referred to), `derived` itself is read through a cover of
///   them (`read::derive::covered`, the same [`cover_gate`] and
///   [`covered_rows`], a row of each symbol by its own `LIMIT 1`), so the
///   symbols counted over it are all of them whatever the order; a lone
///   statement has no such step, and past the budget with a symbol beyond
///   it is cut;
/// - counted rows that may PASS the budget (a compiled core's survivors):
///   [`Self::covered`], the rows to the budget as before (`plain`); and
///   when those ran out with every symbol within the cap and some kept
///   symbol without a row among them (`gate`), in their place ONE ROW OF
///   EACH KEPT SYMBOL (`cover`, `DISTINCT ON (c.symbol)`, no order) and
///   the other rows to the budget, none twice.  The budget stays the
///   budget: the cover's rows (at most `cap + 1`) count against it.
///
/// Every kept row is a counted row that passes `test` (the rows a statement
/// keeps are the rows that witness its lines), so the cover keeps no row
/// the read would not keep.  The cover is read only through the gate (a
/// one-time filter), so a whole read, or one cut in symbols, or one whose
/// rows hold every symbol anyway, keeps what it kept before and reads no
/// cover.  What bounds the cover: the counted rows, read once and sorted
/// by symbol.
pub(crate) struct KeptRows<'a> {
    /// What the symbols were counted over: a step or a subquery, as `c`.
    pub(crate) counted: &'a str,
    /// The select list over `c`, with the columns `symbol` and `id`.
    pub(crate) row: &'a str,
    /// What a kept row passes besides being of a kept symbol.
    pub(crate) test: Option<&'a str>,
    /// The symbols kept (a step with a `symbol` column).
    pub(crate) kept: &'a RelationName,
}

/// The steps of [`KeptRows::covered`], by name.
pub(crate) struct CoveredNames<'a> {
    pub(crate) plain: &'a str,
    pub(crate) gate: &'a str,
    pub(crate) cover: &'a str,
}

impl KeptRows<'_> {
    fn of_kept(&self) -> String {
        let kept = self.kept.hashed("c.symbol", "symbol");
        match self.test {
            Some(test) => format!("{test} AND {kept}"),
            None => kept,
        }
    }

    /// Counted rows within the budget: every one of a kept symbol.
    pub(crate) fn all(&self) -> String {
        format!(
            "SELECT {} FROM {} c WHERE {}",
            self.row,
            self.counted,
            self.of_kept()
        )
    }

    /// Counted rows that may pass the budget: the bodies of the steps
    /// `names` (`plain`, the rows to the budget, the read's mark of a
    /// budget run out counts them; `gate`; `cover`), and of the rows kept,
    /// at most `rows` (the `LIMIT` of the budget, one more than it) of at
    /// most `symbols` (one more than the cap) symbols.
    pub(crate) fn covered(&self, names: &CoveredNames, symbols: i64, rows: i64) -> [String; 4] {
        let (row, counted, of_kept) = (self.row, self.counted, self.of_kept());
        let CoveredNames { plain, gate, cover } = names;
        let kept = &self.kept.0;
        let plain_body = format!("SELECT {row} FROM {counted} c WHERE {of_kept} LIMIT {rows}");
        let gate_body = cover_gate(kept, plain, symbols, rows);
        let cover_body =
            format!("SELECT DISTINCT ON (c.symbol) {row} FROM {counted} c WHERE {of_kept}");
        let fill = format!(
            "(SELECT {row} FROM {counted} c WHERE {of_kept} \
             AND NOT EXISTS (SELECT 1 FROM {cover} v WHERE v.symbol = c.symbol AND v.id = c.id) \
             LIMIT ({rows} - (SELECT count(*) FROM {cover})))"
        );
        let out_body = covered_rows(plain, gate, cover, &fill);
        [plain_body, gate_body, cover_body, out_body]
    }
}

/// THE GATE OF A COVER ([`KeptRows`]): a step of one column, `covers`,
/// true when the rows read to the budget (`plain`, `LIMIT rows`) reached it
/// with the symbols kept (`kept`) within the cap (`LIMIT symbols`) and some
/// kept symbol without a row among them.  A `CASE`, in that order: the
/// count of distinct symbols is read only past the budget.
pub(crate) fn cover_gate(kept: &str, plain: &str, symbols: i64, rows: i64) -> String {
    format!(
        "SELECT CASE WHEN (SELECT count(*) FROM {kept}) >= {symbols} THEN false \
         WHEN (SELECT count(*) FROM {plain}) < {rows} THEN false \
         ELSE (SELECT count(DISTINCT p.symbol) FROM {plain} p) < (SELECT count(*) FROM {kept}) \
         END AS covers"
    )
}

/// A LOOK PAST A READ'S BUDGET (unit H1, [`super::read_limit::SymbolCap::look`]).
///
/// `look` is a step of the rows looked at, with a `symbol` column, read to
/// `limit` (its `LIMIT`, one row past the look's budget); `not_kept` the
/// test of a `symbol` column `o.symbol` that it is not among the symbols the
/// read kept.  [`Look::found`]: SQL that holds when the look read a row of
/// a symbol not kept.  [`Look::cuts`]: when it found one, or read to its
/// limit and so settled nothing; then the read says the coarse outcome,
/// cut.  A `CASE`, in that order, so that a look that finds a row stops at
/// it and the count is read only when it found none (a `WITH` step is read
/// as its reader pulls, and the count reads on from where it stopped).
pub(crate) struct Look<'a> {
    pub(crate) look: &'a str,
    pub(crate) not_kept: &'a str,
    pub(crate) limit: i64,
}

impl Look<'_> {
    /// The look read a row of a symbol not kept.
    pub(crate) fn found(&self) -> String {
        format!(
            "EXISTS (SELECT 1 FROM {} o WHERE {})",
            self.look, self.not_kept
        )
    }

    /// The look found a row of a symbol not kept, or settled nothing.
    pub(crate) fn cuts(&self) -> String {
        format!(
            "CASE WHEN {} THEN true ELSE (SELECT count(*) FROM {}) >= {} END",
            self.found(),
            self.look,
            self.limit
        )
    }
}

/// THE ROWS KEPT THROUGH A COVER ([`KeptRows`]): `plain` when the gate
/// (`gate`, [`cover_gate`]) is false; else a row of each kept symbol
/// (`cover`) and the other rows to the budget (`fill`, a step or a
/// subquery: rows of a kept symbol not in `cover`, at most the budget less
/// the cover's rows).  The gate is a one-time filter of each arm: what an
/// arm reads is read only when its arm is taken.
pub(crate) fn covered_rows(plain: &str, gate: &str, cover: &str, fill: &str) -> String {
    let covers = format!("(SELECT covers FROM {gate})");
    format!(
        "(SELECT * FROM {plain} WHERE NOT {covers}) \
         UNION ALL (SELECT * FROM {cover} WHERE {covers}) \
         UNION ALL (SELECT * FROM {fill} f WHERE {covers})"
    )
}

/// `(<outer> IN (<select>)) IS TRUE`: the outer row is one of `select`'s,
/// tested by a hash of `select`'s rows (unit Q3, "a core's own sets are
/// joined by hash"; `15-plan-flips-diagnosis.md`, F2).
///
/// FOR A STEP'S ROWS TESTED AGAINST A SET THE SAME STATEMENT BUILT.  Both
/// are materialised steps, which carry no statistics: the planner guesses a
/// handful of rows for either.  Spelled bare, as a conjunct of a `WHERE`,
/// the `IN` is pulled up into a semi-join (`pull_up_sublinks`, which looks
/// only at the sub-selects that are conjuncts of a `WHERE` or `ON`), and
/// the join's method is picked from the guess: on the kernel, the kept
/// pairs of `all { some func }` (21,033 rows, guessed at 1 to 8) were
/// hashed after some starts and crossed with a nested loop after others
/// (20.6 million rows compared), 255 ms or 1,000 ms, as the guess crossed
/// 3 to 4.  Wrapped in `IS TRUE`, the sub-select is not a conjunct, so it
/// stays a SubPlan: uncorrelated, of hashable equality, PostgreSQL 16 hashes
/// it whenever the estimated size of its rows fits `hash_mem` (`work_mem` x
/// `hash_mem_multiplier`, 128 MiB on dev: some 3 million rows of two
/// columns, past every budget of a compiled read), and compares no cost;
/// the only other way it runs a SubPlan of this kind is a scan of the
/// whole set per row, never a join.  `IS TRUE` is never folded away over a
/// sub-select, and drops a row exactly where the `IN` would in a `WHERE`
/// (NULL and false alike); it is not written under a `NOT`.
pub(crate) fn hashed_in(outer: &str, select: &str) -> String {
    format!("({outer} IN ({select})) IS TRUE")
}

impl std::fmt::Display for RelationName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A named, materialised step of a statement.
///
/// MATERIALIZED always: a relation exists to be computed before what reads
/// it, with a row count the planner can see.  Inlined, the planner is free to
/// drive the join from the other side, which is the failure these steps were
/// introduced for (see `perf/PROBE_BASELINE.md`).
pub(crate) struct Relation {
    name: RelationName,
    body: Box<dyn QueryFragment<Pg> + Send>,
    budget: Option<i64>,
    /// The statement returns the relation's row count itself (see
    /// [`Self::counted`]), so it is left out of the overflow row.
    counted: bool,
}

impl Relation {
    pub(crate) fn new(
        name: impl Into<String>,
        body: impl QueryFragment<Pg> + Send + 'static,
    ) -> Self {
        Self {
            name: RelationName(name.into()),
            body: Box::new(body),
            budget: None,
            counted: false,
        }
    }

    /// Let the relation read at most `budget` rows.
    ///
    /// A materialised step is computed in full before anything after it can
    /// stop it, so an unbounded one makes "too big" the most expensive answer
    /// a statement has.  A bounded one reads `budget + 1` rows; one that read
    /// that many did not see everything, and nothing read through it is an
    /// answer.  The statement says so (see [`With::or_overflow_row`]), and its
    /// outer query should not run at all then (see [`Self::complete_sql`]).
    ///
    /// The bound is on ROWS READ, because rows are what cost.  Which rows a
    /// `LIMIT` without an order returns is arbitrary, but whether there are
    /// more than the budget is not, so the outcome stays deterministic.
    pub(crate) fn bounded(mut self, budget: i64) -> Self {
        self.budget = Some(budget);
        self
    }

    /// Let the relation read at most `budget` rows, as [`Self::bounded`],
    /// where the statement returns how many rows it read as a row of its
    /// own (`count(*)` of the relation): the caller tells "past its budget"
    /// from that count, so the relation is not in the overflow row (whose
    /// test would count its rows a second time).
    pub(crate) fn counted(mut self, budget: i64) -> Self {
        self.budget = Some(budget);
        self.counted = true;
        self
    }

    /// A step whose any row says the statement is not whole: it reads at most
    /// one row, and the statement gives its overflow row when it has one
    /// ([`With::or_overflow_row`]), as it does for a bounded step past its
    /// budget.  A step with no rows to give, read for that one fact (unit
    /// F2, `drivers_elsewhere`).
    pub(crate) fn not_whole_if_any(
        name: impl Into<String>,
        body: impl QueryFragment<Pg> + Send + 'static,
    ) -> Self {
        Self::new(name, body).bounded(0)
    }

    pub(crate) fn name(&self) -> &RelationName {
        &self.name
    }

    /// SQL that holds when the relation was read in full, for the outer
    /// query to guard itself with.  `None` for an unbounded relation, which
    /// always is.
    pub(crate) fn complete_sql(&self) -> Option<String> {
        self.budget.map(|budget| self.name.count_sql("<=", budget))
    }

    fn overflowed_sql(&self) -> Option<String> {
        if self.counted {
            return None;
        }
        self.budget.map(|budget| self.name.count_sql(">", budget))
    }
}

/// The instances a fragment is written against.
#[derive(Debug, Clone)]
pub(crate) enum InstanceSet {
    /// Instances already resolved: their ids, bound as one array in the
    /// order given.  Whole or cut is the caller's to know: this is the
    /// binding, not the value (see [`super::id_set`]).
    Ids(Vec<SymbolInstanceId>),
    /// The rows of a relation of the same statement, by its `id` column.
    Of(RelationName),
}

impl InstanceSet {
    /// `column` is the id of one of these instances.
    pub(crate) fn holds(&self, column: &str) -> EphSqlFragment<Bool> {
        EphSqlFragment::<Bool>::builder()
            .in_set(column, self)
            .build()
    }
}

/// The symbols of some instances whose rows the caller holds, each with the
/// layer of the instance it came from: what a read of "references to the
/// symbols of S" binds as values when the rows of S are in hand
/// ([`Targets::Symbols`]).
///
/// The layer is kept because the read names the layers of the instances as
/// it would in SQL: a member of a partitioned read takes the symbols of the
/// instances in its layers ([`Self::within`]), and an arm's driver those on
/// the chain that no root instance gives ([`Self::only_chain`]), exactly
/// the rows `si.layer = ANY(…)` would have kept (see
/// [`super::mixins::EphVisibility::witness`]).
///
/// Held sorted and each pair once, and what it binds is sorted and each
/// symbol once: the binds are part of the SQL-cache key, so two sets of
/// instances with the same symbols in the same layers are one key, whatever
/// order or how many instances they came in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SymbolsOf {
    held: Vec<(i64, SymbolId)>,
}

impl SymbolsOf {
    /// The symbols of `instances`, by the layer each instance is in.
    pub(crate) fn of<'a>(instances: impl IntoIterator<Item = &'a SymbolInstance>) -> Self {
        Self::from_pairs(instances.into_iter().map(|i| (i.layer, i.symbol_id())))
    }

    /// `(layer of the instance, its symbol)` pairs.
    pub(crate) fn from_pairs(pairs: impl IntoIterator<Item = (i64, SymbolId)>) -> Self {
        let mut held: Vec<(i64, SymbolId)> = pairs.into_iter().collect();
        held.sort_unstable();
        held.dedup();
        Self { held }
    }

    /// The symbols of the instances in `layers`, sorted, each once.
    pub(crate) fn within(&self, layers: &[i64]) -> Vec<SymbolId> {
        canonical_ids(
            self.held
                .iter()
                .filter(|(layer, _)| layers.contains(layer))
                .map(|(_, symbol)| *symbol),
        )
    }

    /// The symbols of the instances on `chain` that no instance at `roots`
    /// gives, sorted, each once: an arm's driver ([`Witness::OnlyChain`]).
    ///
    /// [`Witness::OnlyChain`]: super::mixins::Witness::OnlyChain
    pub(crate) fn only_chain(&self, chain: &[i64], roots: &[i64]) -> Vec<SymbolId> {
        let at_roots = self.within(roots);
        self.within(chain)
            .into_iter()
            .filter(|symbol| at_roots.binary_search(symbol).is_err())
            .collect()
    }
}

/// What a read of "references to the symbols of S" is given as S
/// ([`super::mixins::EphSqlBuilder::targets_symbols_of`]).
#[derive(Debug, Clone, Copy)]
pub(crate) enum Targets<'a> {
    /// The symbols, held: bound as values, which the planner can look up in
    /// its statistics.
    Symbols(&'a SymbolsOf),
    /// Instances whose symbols the caller does not hold: their symbols are
    /// read in the same statement, by a subquery the planner cannot see into.
    Instances(&'a InstanceSet),
}

impl<'a> From<&'a SymbolsOf> for Targets<'a> {
    fn from(symbols: &'a SymbolsOf) -> Self {
        Targets::Symbols(symbols)
    }
}

impl<'a> From<&'a InstanceSet> for Targets<'a> {
    fn from(set: &'a InstanceSet) -> Self {
        Targets::Instances(set)
    }
}

/// SQL text and fragments, walked in the order given: a relation body that
/// holds a Diesel expression (a statement's predicate, with its binds) inside
/// a hand-built text.
#[derive(Default)]
pub(crate) struct Spliced {
    parts: Vec<Box<dyn QueryFragment<Pg> + Send>>,
}

impl Spliced {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Text, as it is.
    pub(crate) fn sql(self, text: impl Into<String>) -> Self {
        self.part(EphSqlFragment::<Bool>::builder().sql(text).build())
    }

    /// A fragment, with its binds.
    pub(crate) fn part(mut self, part: impl QueryFragment<Pg> + Send + 'static) -> Self {
        self.parts.push(Box::new(part));
        self
    }
}

impl QueryFragment<Pg> for Spliced {
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Pg>) -> diesel::QueryResult<()> {
        for part in &self.parts {
            part.walk_ast(out.reborrow())?;
        }
        Ok(())
    }
}

/// `(a) UNION (b) UNION …`: the rows of several queries of one shape, each
/// once.  A relation body; the arms are walked as they are.
pub(crate) struct UnionOf {
    arms: Vec<Box<dyn QueryFragment<Pg> + Send>>,
}

impl UnionOf {
    pub(crate) fn new(arms: Vec<Box<dyn QueryFragment<Pg> + Send>>) -> Self {
        Self { arms }
    }
}

impl QueryFragment<Pg> for UnionOf {
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Pg>) -> diesel::QueryResult<()> {
        for (i, arm) in self.arms.iter().enumerate() {
            out.push_sql(if i == 0 { "(" } else { " UNION (" });
            arm.walk_ast(out.reborrow())?;
            out.push_sql(")");
        }
        Ok(())
    }
}

/// `(a) UNION ALL (b) UNION ALL … [LIMIT $n]`: the rows of several queries
/// of one row type, as they come, at most `limit` of them.  The ephemeral
/// half of a partitioned read, one arm per member (see
/// [`super::mixins::EphVisibility`]): the arms are disjoint, so nothing is
/// deduplicated, and the executor stops reading at the limit.
pub(crate) struct UnionAll<Q> {
    arms: Vec<Q>,
    limit: Option<i64>,
}

impl<Q> UnionAll<Q> {
    pub(crate) fn new(arms: Vec<Q>, limit: Option<i64>) -> Self {
        Self { arms, limit }
    }
}

impl<Q> QueryId for UnionAll<Q> {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl<Q: Query> Query for UnionAll<Q> {
    type SqlType = Q::SqlType;
}

impl<Q: QueryFragment<Pg>> QueryFragment<Pg> for UnionAll<Q> {
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Pg>) -> diesel::QueryResult<()> {
        for (i, arm) in self.arms.iter().enumerate() {
            out.push_sql(if i == 0 { "(" } else { " UNION ALL (" });
            arm.walk_ast(out.reborrow())?;
            out.push_sql(")");
        }
        if let Some(limit) = &self.limit {
            out.push_sql(" LIMIT ");
            out.push_bind_param::<diesel::sql_types::BigInt, _>(limit)?;
        }
        Ok(())
    }
}

/// `WITH <relations> <outer>`.
///
/// The relations are written in the order given, so one may read those
/// before it.  The outer query is walked as it is: a typed Diesel query keeps
/// loading into its natural row type.
pub(crate) struct With<Outer> {
    relations: Vec<Relation>,
    outer: Outer,
    overflow_row: Option<String>,
}

impl<Outer> With<Outer> {
    pub(crate) fn new(relations: Vec<Relation>, outer: Outer) -> Self {
        Self {
            relations,
            outer,
            overflow_row: None,
        }
    }

    /// Return `row` as well when any bounded relation ran past its budget.
    ///
    /// `row` is a select list of the outer query's type that no real row can
    /// equal; the caller recognises it and reports "not known" instead of an
    /// answer.
    pub(crate) fn or_overflow_row(mut self, row: impl Into<String>) -> Self {
        self.overflow_row = Some(row.into());
        self
    }
}

impl<Outer> QueryId for With<Outer> {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl<Outer: Query> Query for With<Outer> {
    type SqlType = Outer::SqlType;
}

impl<Outer: QueryFragment<Pg>> QueryFragment<Pg> for With<Outer> {
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Pg>) -> diesel::QueryResult<()> {
        for (i, relation) in self.relations.iter().enumerate() {
            out.push_sql(if i == 0 { "WITH " } else { ", " });
            out.push_sql(&relation.name.0);
            out.push_sql(" AS MATERIALIZED (");
            relation.body.walk_ast(out.reborrow())?;
            if let Some(budget) = relation.budget {
                out.push_sql(&format!(" LIMIT {}", budget + 1));
            }
            out.push_sql(") ");
        }

        let overflowed: Vec<String> = self
            .relations
            .iter()
            .filter_map(Relation::overflowed_sql)
            .collect();
        match &self.overflow_row {
            Some(row) if !overflowed.is_empty() => {
                out.push_sql("(");
                self.outer.walk_ast(out.reborrow())?;
                out.push_sql(&format!(
                    ") UNION ALL (SELECT {row} WHERE {})",
                    overflowed.join(" OR ")
                ));
            }
            _ => self.outer.walk_ast(out.reborrow())?,
        }
        Ok(())
    }
}

/// The id a probe returns when one of its roles overflowed its budget.
/// Persistent ids are positive and ephemeral ones negative, so no instance
/// has it.
pub(crate) const PROBE_OVERFLOW: i64 = 0;

// `diesel_async` provides a blanket `impl<T, Conn> RunQueryDsl<Conn> for T`,
// so no explicit `RunQueryDsl` impl is needed here.

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_diesel::mixins::OwnedSql;
    use diesel::sql_types::BigInt;

    fn sql(text: &str) -> OwnedSql<BigInt> {
        OwnedSql::new(text.to_string())
    }

    fn rendered<Q: QueryFragment<Pg>>(query: &Q) -> String {
        diesel::debug_query::<Pg, _>(query).to_string()
    }

    /// THE ROWS KEPT OF THE SYMBOLS COUNTED (unit D2): counted within the
    /// budget, all of them; else the rows to the budget, and in their place,
    /// only through the gate, a row of each kept symbol and the rest to the
    /// budget, none twice; no order.
    #[test]
    fn a_read_keeps_a_row_of_every_symbol_it_counts() {
        let kept = RelationName::named("k");
        let rows = KeptRows {
            counted: "s",
            row: "c.symbol AS symbol, c.id AS id",
            test: Some("c.x = 1"),
            kept: &kept,
        };
        assert_eq!(
            rows.all(),
            "SELECT c.symbol AS symbol, c.id AS id FROM s c WHERE c.x = 1 AND \
             (c.symbol IN (SELECT symbol FROM k)) IS TRUE"
        );
        let [plain, gate, cover, out] = rows.covered(
            &CoveredNames {
                plain: "p",
                gate: "g",
                cover: "v",
            },
            3,
            21,
        );
        assert!(plain.ends_with("IS TRUE LIMIT 21"), "{plain}");
        assert_eq!(
            gate,
            "SELECT CASE WHEN (SELECT count(*) FROM k) >= 3 THEN false \
             WHEN (SELECT count(*) FROM p) < 21 THEN false \
             ELSE (SELECT count(DISTINCT p.symbol) FROM p p) < (SELECT count(*) FROM k) END AS covers"
        );
        assert!(
            cover.starts_with("SELECT DISTINCT ON (c.symbol) "),
            "{cover}"
        );
        for part in [
            "(SELECT * FROM p WHERE NOT (SELECT covers FROM g))",
            "UNION ALL (SELECT * FROM v WHERE (SELECT covers FROM g))",
            "NOT EXISTS (SELECT 1 FROM v v WHERE v.symbol = c.symbol AND v.id = c.id)",
            "LIMIT (21 - (SELECT count(*) FROM v))) f WHERE (SELECT covers FROM g))",
        ] {
            assert!(out.contains(part), "{part}: {out}");
        }
        for sql in [&plain, &gate, &cover, &out] {
            assert!(!sql.contains("ORDER BY"), "{sql}");
        }
    }

    #[test]
    fn a_statement_without_relations_is_its_outer_query() {
        let statement = With::new(vec![], sql("SELECT 2")).or_overflow_row("0::bigint");
        assert_eq!(rendered(&statement), "SELECT 2 -- binds: []");
    }

    #[test]
    fn relations_are_materialised_in_the_order_given() {
        let small = Relation::new("small", sql("SELECT 1"));
        let next = Relation::new("next", sql("SELECT id FROM small"));
        let statement = With::new(vec![small, next], sql("SELECT id FROM next"));
        assert_eq!(
            rendered(&statement),
            "WITH small AS MATERIALIZED (SELECT 1) , \
             next AS MATERIALIZED (SELECT id FROM small) \
             SELECT id FROM next -- binds: []"
        );
    }

    #[test]
    fn a_bounded_relation_reads_one_row_past_its_budget_and_reports_it() {
        let role = Relation::new("role", sql("SELECT 1")).bounded(10);
        assert_eq!(
            role.complete_sql().as_deref(),
            Some("(SELECT count(*) FROM role) <= 10")
        );
        let free = Relation::new("free", sql("SELECT 1"));
        assert_eq!(free.complete_sql(), None, "an unbounded relation is whole");

        let statement = With::new(vec![role, free], sql("SELECT 2")).or_overflow_row("0::bigint");
        assert_eq!(
            rendered(&statement),
            "WITH role AS MATERIALIZED (SELECT 1 LIMIT 11) , \
             free AS MATERIALIZED (SELECT 1) \
             (SELECT 2) UNION ALL \
             (SELECT 0::bigint WHERE (SELECT count(*) FROM role) > 10) -- binds: []"
        );
    }

    #[test]
    fn a_step_that_says_not_whole_reads_one_row_and_reports_any() {
        let elsewhere = Relation::not_whole_if_any("elsewhere", sql("SELECT 1"));
        let statement = With::new(vec![elsewhere], sql("SELECT 2")).or_overflow_row("0::bigint");
        assert_eq!(
            rendered(&statement),
            "WITH elsewhere AS MATERIALIZED (SELECT 1 LIMIT 1) \
             (SELECT 2) UNION ALL \
             (SELECT 0::bigint WHERE (SELECT count(*) FROM elsewhere) > 0) -- binds: []"
        );
    }

    #[test]
    fn a_statement_that_was_not_asked_reports_no_overflow() {
        let role = Relation::new("role", sql("SELECT 1")).bounded(10);
        let statement = With::new(vec![role], sql("SELECT 2"));
        assert_eq!(
            rendered(&statement),
            "WITH role AS MATERIALIZED (SELECT 1 LIMIT 11) SELECT 2 -- binds: []"
        );
    }

    #[test]
    fn a_union_takes_each_arm_in_parentheses() {
        let one = UnionOf::new(vec![Box::new(sql("SELECT 1"))]);
        assert_eq!(rendered(&one), "(SELECT 1) -- binds: []");
        let two = UnionOf::new(vec![Box::new(sql("SELECT 1")), Box::new(sql("SELECT 2"))]);
        assert_eq!(rendered(&two), "(SELECT 1) UNION (SELECT 2) -- binds: []");
    }

    #[test]
    fn an_instance_set_binds_ids_or_reads_a_relation() {
        let held = InstanceSet::Ids(SymbolInstanceId::all([3, 5]));
        assert_eq!(
            rendered(&held.holds("pd.id")),
            "pd.id = ANY($1) -- binds: [[3, 5]]"
        );

        let step = Relation::new("candidates", sql("SELECT 1"));
        let of_step = InstanceSet::Of(step.name().clone());
        assert_eq!(
            rendered(&of_step.holds("pd.id")),
            "pd.id IN (SELECT id FROM candidates) -- binds: []"
        );
    }

    #[test]
    fn a_relation_name_tests_membership_by_the_columns_asked() {
        let role = Relation::new("role", sql("SELECT 1"));
        assert_eq!(
            role.name().holds("symbols.id", "symbol"),
            "symbols.id IN (SELECT symbol FROM role)"
        );
        assert_eq!(
            role.name()
                .holds("(symbols.id, symbol_instances.id)", "symbol, id"),
            "(symbols.id, symbol_instances.id) IN (SELECT symbol, id FROM role)"
        );
    }
}
