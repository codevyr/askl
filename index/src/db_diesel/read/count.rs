//! THE BOUNDED COUNT THAT SAYS WHICH SIDE IS SMALLER (unit A3;
//! `2-algebra.md` §5, `7-ir.md` §4 and §10).
//!
//! When two statements of a core both come back cut from their probes, one
//! of them must drive the read that joins them and the other is tested per
//! row.  Which one is decided by the size of the walk each would drive,
//! found WITHOUT COUNTING A TOTAL: the walk is read to at most its budget
//! plus one row and the rows are counted, so the answer is an exact count
//! up to the budget, or "more than the budget" ([`BoundedCount`]).  The
//! budget is the walk's own (`plan::Budgets` in the engine): about 30,000
//! references for a walk from a target, about 500,000 rows for an extent,
//! counted in the row type the walk visits.
//!
//! A count is a read of its own ([`Index::count_side`]):
//!
//! ```text
//! WITH count_seed AS MATERIALIZED (
//!        <the statement's own rows, as instance ids, under every layer>
//!        LIMIT seed_budget + 1),
//!      count_walk AS MATERIALIZED (
//!        <the walk from them, as the probe walks it> LIMIT budget + 1)
//! SELECT (SELECT count(*) FROM count_walk), (SELECT count(*) FROM count_seed)
//! ```
//!
//! Both steps are bounded: the seed at `seed_budget` instances, the walk at
//! `budget` rows.  A seed that ran past its bound did not see all the
//! statement's rows, so its walk is not all there either and the count is a
//! lower bound ([`BoundedCount::MoreThan`] of what was walked).  The walks
//! are the walks' (`references_in::role_body`, `references_to::walk_points`, `has_role_cte_body`): references to the seed's
//! symbols, references inside the seed's extents, instances its extents
//! hold; their bodies come from the relation modules (`sql/`), so the text
//! of a walk is written once.
//!
//! Called by the engine after wave 0, for a core whose
//! direction is in doubt (unit A4d, `askld/src/statement/compiled.rs`):
//! seeded by the ids a statement was read whole to ([`SideCount::of_ids`]),
//! the rows the compiled read is given.

use super::*;

/// The walk from a statement's rows whose size is counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountedWalk {
    /// A walk FROM A TARGET: the references to the symbols of the rows that
    /// the test admits.  Counted in references.
    ReferencesTo(RefTest),
    /// An extent walk: the references inside the rows' extents that the test
    /// admits.  Counted in references.
    ReferencesIn(RefTest),
    /// An extent walk: the instances the rows' extents hold.  Counted in
    /// instances.
    HeldBy,
    /// An extent walk: the instances whose extents hold the rows (a walk
    /// along containment from a child, unit A4d: a containment row reaches
    /// the held instance, `DECISIONS.md` §4h).  Counted in instances
    /// (pairs).
    Holding,
    /// The same from a child that says `symbol` (§4h): the instances whose
    /// extents hold an instance of the rows' SYMBOLS, from every instance
    /// of them.  Counted in instances (pairs).
    HoldingSymbols,
}

/// The rows a count walks from.
#[derive(Debug, Clone)]
enum CountSeed {
    /// The rows the predicate selects, read to the seed budget.
    Rows(NodePredicate),
    /// Rows already read whole, by id (unit A4d: a statement whose probe
    /// resolved it, the rows a compiled read is given).
    Ids(Vec<SymbolInstanceId>),
}

/// One side to count: the statement's rows (its predicate), the walk from
/// them, and the two bounds.
#[derive(Debug, Clone)]
pub struct SideCount {
    seed: CountSeed,
    walk: CountedWalk,
    /// The walk is read to at most this many rows plus one.
    budget: u64,
    /// The statement's rows are read to at most this many plus one.
    seed_budget: u64,
}

/// A count read to its budget: exact up to it, "more than" past it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundedCount {
    /// Every row was counted: there are exactly this many.
    Exact(u64),
    /// There are more than this many rows.
    MoreThan(u64),
}

/// The outer query of a count: one row, the rows walked and the rows of the
/// seed, each read under its bound.
pub(super) struct CountRow {
    sql: String,
}

impl diesel::query_builder::QueryId for CountRow {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl diesel::query_builder::Query for CountRow {
    type SqlType = (diesel::sql_types::BigInt, diesel::sql_types::BigInt);
}

impl diesel::query_builder::QueryFragment<Pg> for CountRow {
    fn walk_ast<'b>(
        &'b self,
        mut out: diesel::query_builder::AstPass<'_, 'b, Pg>,
    ) -> diesel::QueryResult<()> {
        out.push_sql(&self.sql);
        Ok(())
    }
}

impl SideCount {
    /// Count `walk` from the rows `predicate` selects, to at most `budget`
    /// rows, the rows themselves to at most `seed_budget`.
    pub fn new(predicate: NodePredicate, walk: CountedWalk, budget: u64, seed_budget: u64) -> Self {
        Self {
            seed: CountSeed::Rows(predicate),
            walk,
            budget,
            seed_budget,
        }
    }

    /// Count `walk` from the instances `ids`, read whole, to at most
    /// `budget` rows: the walk a compiled read makes from a statement it is
    /// given by id (unit A4d).  The seed is bound by its own length, so it
    /// is never past its bound.
    pub fn of_ids(ids: Vec<SymbolInstanceId>, walk: CountedWalk, budget: u64) -> Self {
        let seed_budget = ids.len() as u64;
        Self {
            seed: CountSeed::Ids(ids),
            walk,
            budget,
            seed_budget,
        }
    }

    pub fn walk(&self) -> CountedWalk {
        self.walk
    }

    pub fn budget(&self) -> u64 {
        self.budget
    }

    /// The count as SQL under `vis`.
    pub(super) fn render(&self, vis: &EphVisibility) -> With<CountRow> {
        let mut rows = build_current_id_query(vis);
        match &self.seed {
            CountSeed::Rows(predicate) => {
                if let Some(expr) = predicate.compose_current(vis) {
                    rows = rows.filter(expr);
                }
            }
            CountSeed::Ids(ids) => {
                rows = rows.filter(
                    InstanceSet::Ids(canonical_ids(ids.iter().copied()))
                        .holds("symbol_instances.id"),
                );
            }
        }
        let seed = Relation::new("count_seed", rows).bounded(bound(self.seed_budget));
        let seed_set = InstanceSet::Of(seed.name().clone());
        let mut relations = vec![seed];
        let body: Box<dyn diesel::query_builder::QueryFragment<Pg> + Send> = match self.walk {
            CountedWalk::ReferencesTo(test) => {
                Box::new(references_to::walk_points(&seed_set, test, vis))
            }
            CountedWalk::ReferencesIn(test) => references_in::role_body(&seed_set, test, vis),
            CountedWalk::HeldBy => has_role_cte_body(&seed_set, true, vis),
            CountedWalk::Holding => has_role_cte_body(&seed_set, false, vis),
            CountedWalk::HoldingSymbols => {
                // From every instance of the seed's symbols (unit U3), read
                // to the walk's budget: past it, the walk is a lower bound.
                let seed_rows = Relation::new(
                    "count_seed_rows",
                    EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                        .sql("SELECT s.symbol AS symbol FROM index.symbol_instances s WHERE ")
                        .eph_visibility("s.layer", vis)
                        .sql(" AND ")
                        .in_set("s.id", &seed_set)
                        .build(),
                );
                let instances = Relation::new(
                    "count_instances",
                    containment::instances_of_symbols(seed_rows.name(), vis),
                )
                .bounded(bound(self.budget));
                let from = InstanceSet::Of(instances.name().clone());
                relations.push(seed_rows);
                relations.push(instances);
                has_role_cte_body(&from, false, vis)
            }
        };
        let walk = Relation::new("count_walk", body).bounded(bound(self.budget));
        // A walk up starts from every instance of the seed's symbols (unit
        // U3): when those ran past the budget, the walk did not start from
        // all of them, and the seed is reported past its bound.
        let seeded = if self.walk == CountedWalk::HoldingSymbols {
            format!(
                "(SELECT count(*) FROM {seed}) + CASE WHEN (SELECT count(*) FROM count_instances) > {} \
                 THEN {} ELSE 0 END",
                bound(self.budget),
                bound(self.seed_budget).saturating_add(1),
                seed = relations[0].name()
            )
        } else {
            format!("(SELECT count(*) FROM {})", relations[0].name())
        };
        let sql = format!(
            "SELECT (SELECT count(*) FROM {walk}) AS walked, {seeded} AS seeded",
            walk = walk.name(),
        );
        relations.push(walk);
        With::new(relations, CountRow { sql })
    }

    /// The count's SQL under `eph`'s combined visibility, with its binds
    /// written after it (`diesel::debug_query`): what the plan corpus keeps
    /// and explains on the dev database.
    pub fn debug_sql(&self, eph: &EphContext) -> String {
        let vis = EphVisibility::combined(eph);
        format!("{}", diesel::debug_query::<Pg, _>(&self.render(&vis)))
    }

    /// What the two counts say: exact when neither step ran past its bound
    /// (for a walk up, the seed's past its bound also when the instances of
    /// its symbols were, see [`Self::render`]).
    fn outcome(&self, walked: u64, seeded: u64) -> BoundedCount {
        if walked > self.budget {
            BoundedCount::MoreThan(self.budget)
        } else if seeded > self.seed_budget {
            // The seed was not all read, so neither was its walk.
            BoundedCount::MoreThan(walked)
        } else {
            BoundedCount::Exact(walked)
        }
    }
}

/// A bound as the relation takes it.
fn bound(rows: u64) -> i64 {
    i64::try_from(rows).unwrap_or(i64::MAX - 1)
}

impl Index {
    /// Count one side's walk, bounded ([`SideCount`]).  The read the planner
    /// asks "which side is smaller" with; read under the request's combined
    /// visibility, as the probes are.
    pub async fn count_side(&self, side: &SideCount, eph: &EphContext) -> Result<BoundedCount> {
        let _span = tracing::info_span!(
            "count_side",
            walk = ?side.walk,
            budget = side.budget,
            seed_budget = side.seed_budget
        )
        .entered();
        let vis = EphVisibility::combined(eph);
        let rows: std::sync::Arc<Vec<(i64, i64)>> = self.cached_load(side.render(&vis)).await?;
        let (walked, seeded) = rows.iter().next().copied().unwrap_or((0, 0));
        Ok(side.outcome(
            u64::try_from(walked).unwrap_or(0),
            u64::try_from(seeded).unwrap_or(0),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_diesel::ExactNameMixin;

    fn eph() -> EphContext {
        EphContext::rooted(vec![RootLayer {
            project_id: 1,
            id: 424242,
            name: "p1".to_string(),
            hash: vec![0x42; 32],
        }])
    }

    fn text<Q: diesel::query_builder::QueryFragment<Pg>>(query: &Q) -> String {
        format!("{}", diesel::debug_query::<Pg, _>(query))
    }

    fn every() -> RefTest {
        Edge::EVERY_REFERENCE.refs().expect("references")
    }

    /// Each count is two bounded, materialised steps, the seed and the walk
    /// (a walk up from a child that says `symbol` a third, the instances of
    /// the seed's symbols, `DECISIONS.md` §4h),
    /// and one row of two counts; the bounds are the budgets plus one; the
    /// walk is the probe's.
    #[test]
    fn a_count_reads_its_seed_and_its_walk_each_to_its_bound_plus_one() {
        let eph = eph();
        let vis = EphVisibility::combined(&eph);
        let kfree = || NodePredicate::leaf(ExactNameMixin::new("kfree"));
        for (walk, step) in [
            (
                CountedWalk::ReferencesTo(every()),
                "FROM index.symbol_refs sr WHERE ",
            ),
            (
                CountedWalk::ReferencesIn(every()),
                "FROM index.symbol_refs sr JOIN ",
            ),
            (CountedWalk::HeldBy, "AS \"container_instances\""),
            (CountedWalk::Holding, "AS \"container_instances\""),
            (CountedWalk::HoldingSymbols, "AS \"container_instances\""),
        ] {
            let side = SideCount::new(kfree(), walk, 30_000, 500_000);
            let sql = text(&side.render(&vis));
            assert!(
                sql.starts_with("WITH count_seed AS MATERIALIZED (SELECT "),
                "{walk:?}: {sql}"
            );
            assert!(sql.contains(" LIMIT 500001) "), "{walk:?}: {sql}");
            assert!(
                sql.contains(", count_walk AS MATERIALIZED ("),
                "{walk:?}: {sql}"
            );
            assert!(sql.contains(" LIMIT 30001) "), "{walk:?}: {sql}");
            assert!(sql.contains(step), "{walk:?}: {step}: {sql}");
            assert!(
                sql.contains("IN (SELECT id FROM count_seed)"),
                "the walk starts from the seed: {walk:?}: {sql}"
            );
            assert!(
                sql.contains(
                    "SELECT (SELECT count(*) FROM count_walk) AS walked, \
                     (SELECT count(*) FROM count_seed)"
                ),
                "{walk:?}: {sql}"
            );
            // A walk up from a child that says `symbol` starts from every
            // instance of the seed's symbols, bounded by the walk's budget;
            // any other walk from the seed's rows (§4h).
            assert_eq!(
                sql.contains("count_instances AS MATERIALIZED (") && sql.contains(" LIMIT 30001) "),
                walk == CountedWalk::HoldingSymbols,
                "{walk:?}: {sql}"
            );
            // No order is paid for: a count has none to keep.
            assert!(!sql.contains("ORDER BY"), "{walk:?}: {sql}");
            let binds = sql.split("-- binds: ").nth(1).expect("binds");
            assert!(binds.contains("\"kfree\""), "{binds}");
        }
    }

    /// Every layered table the count reads names its layers.
    #[test]
    fn every_layered_table_of_a_count_names_its_layers() {
        let eph = eph();
        let vis = EphVisibility::combined(&eph);
        for walk in [
            CountedWalk::ReferencesTo(every()),
            CountedWalk::ReferencesIn(every()),
            CountedWalk::HeldBy,
            CountedWalk::Holding,
            CountedWalk::HoldingSymbols,
        ] {
            let sql = text(
                &SideCount::new(
                    NodePredicate::leaf(ExactNameMixin::new("kfree")),
                    walk,
                    3,
                    4,
                )
                .render(&vis),
            );
            let missing = crate::db_diesel::sql::layers_named::unnamed_layers(&sql);
            assert!(missing.is_empty(), "{walk:?}: {missing:?}: {sql}");
        }
    }

    /// A count seeded by ids reads those ids, bound, as its seed (never
    /// past its bound: the bound is their number); a walk along containment
    /// from a child reads what holds the ids (`DECISIONS.md` §4h: a
    /// containment row reaches the held instance), or, from a child that
    /// says `symbol`, what holds an instance of their symbols.
    #[test]
    fn a_count_from_ids_reads_them_as_its_seed() {
        let eph = eph();
        let vis = EphVisibility::combined(&eph);
        let ids = SymbolInstanceId::all([9, 3, 5]);
        let held = SideCount::of_ids(ids.clone(), CountedWalk::Holding, 500_000);
        let sql = text(&held.render(&vis));
        assert!(
            sql.contains("symbol_instances.id IN (SELECT id FROM count_seed)")
                && !sql.contains("count_instances"),
            "the containers of the seed's rows: {sql}"
        );
        assert!(
            sql.contains(
                "SELECT (SELECT count(*) FROM count_walk) AS walked, \
                 (SELECT count(*) FROM count_seed) AS seeded"
            ),
            "{sql}"
        );
        let side = SideCount::of_ids(ids, CountedWalk::HoldingSymbols, 500_000);
        let sql = text(&side.render(&vis));
        assert!(sql.contains(" LIMIT 4) "), "the seed's bound: {sql}");
        assert!(sql.contains(" LIMIT 500001) "), "{sql}");
        assert!(
            sql.contains(
                "SELECT \"container_instances\".\"symbol\", \"container_instances\".\"id\""
            ) && sql.contains("symbol_instances.id IN (SELECT id FROM count_instances)"),
            "the containers of every instance of the seed's symbols (unit U3): {sql}"
        );
        assert!(
            sql.contains("count_seed_rows AS MATERIALIZED (SELECT s.symbol AS symbol")
                && sql
                    .contains("(SELECT DISTINCT symbol FROM count_seed_rows) d CROSS JOIN LATERAL")
                && sql.contains("s.id IN (SELECT id FROM count_seed)"),
            "the instances of the seed's symbols: {sql}"
        );
        // The instances of the seed's symbols past the budget: the seed is
        // past its bound, so the count is a lower bound.
        assert!(
            sql.contains(
                "(SELECT count(*) FROM count_seed) + CASE WHEN (SELECT count(*) FROM count_instances) \
                 > 500000 THEN 4 ELSE 0 END AS seeded"
            ),
            "{sql}"
        );
        let binds = sql.split("-- binds: ").nth(1).expect("binds");
        assert!(binds.contains("[3, 5, 9]"), "{binds}");
        assert_eq!(side.outcome(7, 3), BoundedCount::Exact(7));
        assert_eq!(side.outcome(7, 3 + 4), BoundedCount::MoreThan(7));
    }

    /// Exact up to the budget, "more than the budget" past it, and a lower
    /// bound when the seed was not all read.
    #[test]
    fn a_count_is_exact_to_its_budget_and_more_than_it_past() {
        let side = SideCount::new(
            NodePredicate::and(vec![]),
            CountedWalk::ReferencesTo(every()),
            3,
            5,
        );
        assert_eq!(side.outcome(2, 5), BoundedCount::Exact(2));
        assert_eq!(side.outcome(3, 5), BoundedCount::Exact(3));
        assert_eq!(side.outcome(4, 5), BoundedCount::MoreThan(3));
        assert_eq!(side.outcome(4, 6), BoundedCount::MoreThan(3));
        assert_eq!(side.outcome(2, 6), BoundedCount::MoreThan(2));
        assert_eq!(side.outcome(0, 0), BoundedCount::Exact(0));
    }
}
