//! CONTAINMENT: what contains, or is contained by, these instances.
//!
//! Containment is between instances, by the depth-first numbering of their
//! object ([`contains`]): an instance is inside another when its `dfs_enter`
//! falls strictly inside the other's interval, in the same object.  Ranges
//! cannot answer this, since what a macro generates shares one extent.
//!
//! Every read that walks this relation is here, side by side, each a
//! hand-built variant whose text is part of its plan and of its SQL-cache
//! key.  A variant's text does not change in a refactoring step: the hints
//! below were measured on the kernel and the suite cannot see them.
//!
//! | Variant | For | Hint, and why |
//! |---|---|---|
//! | [`containers_of`] | the has-parents family (`select_has_parents`) | row by row: each given id's containers in a `CROSS JOIN LATERAL ( … LIMIT … )`, so the plan cannot be a hash over every container of a type (unit Q1; 340 ms against 11 ms on the starts that chose it, see there) |
//! | [`containers_of_rows`] | the derive of containers (`find_parent_instance_ids`, `read/derive.rs`): the containers of every instance of the children's symbols (unit W2) | [`containers_of`]'s lateral, the given rows a step of the same statement read by `symbol_instances (symbol, instance_type, layer)`, not joined back by id |
//! | [`build_has_children_query`] | the has-children family, the derive of contained instances | its source is ids or the rows of [`has_children_candidates`] (below) |
//! | [`has_edges_relations`] | the containment edges of an answer (`find_has_edges_between`, unit U5): the instances of the shown symbols that the shown rows hold | the smaller side, decided in the statement by two counts: the held rows of the shown rows' extents, or the instances of the shown symbols (`bt-bmc.c { has }`: 87 against 19,468) |
//! | [`has_children_candidates`] | the source of a has-children read as a step of its own | MATERIALIZED, so the planner sees the source's row count: the worst `select_has_children` call ~42 ms to ~20 ms (see below) |
//! | [`has_role_cte_body`] | the counted walks along containment (`read/count.rs`) | only inside a materialised relation: as an IN-subquery the planner mis-drives it (`perf/PROBE_BASELINE.md`, S6/S7; 10,559 ms as an IN-subquery against 0.5 ms as a CTE) |
//! | [`has_pairs_from_rows`] | a compiled core's walk along containment (`read/compiled.rs`) | from the columns of the compiled step it starts from, the step's side of each pair kept; one row per pair as in the role, so the budget counts the same rows (`mod("amdgpu") { some func }`: 46,506 pairs, kernel, A4b). Not joined back to `symbol_instances` by id: that join is estimated at its limit and pushed whole reads past the JIT's optimisation threshold (A4d: 1,062 -> 80 ms on one read) |
//! | [`held_prefix_test`] | a compiled core's leaf tested per row (unit A4f, `read/compiled.rs`): the first round per row (the second round and the leaf's stream walk [`has_pairs_from_rows`] and test the held SYMBOLS, unit U3) | the statement's predicate a column of the held row (unaliased tables), not an `EXISTS` per held instance: the `asic_reg` files with `{ some func }` 1,192 -> 776 ms; a held row stops its row's test at the first hit (`mod("amdgpu") { some func }`: 12,861 held instances read for 931 rows); a held row that is not the leaf's asks whether its symbol has a row of the leaf (unit U3) |
//! | [`instances_of_symbols`] | every instance of a step's symbols (unit U3): a compiled core's walk up from a child, the count of that walk, the test of a parent against a child read whole | driven from the distinct symbols by a fenced `LATERAL` through `symbol_instances (symbol, instance_type, layer)` |
//! | [`symbols_held_test`] | a compiled core's test of children against a parent read whole, keyed by the child's symbol (unit U3) | per distinct symbol, its instances joined to the parent's extents, `LIMIT 1` |
//! | [`held_test`] | a compiled core's test of parents against a child along containment (`read/compiled.rs`), the child's symbols' instances as its extents (unit U3); the places of a kept container that witness a line (unit W1) | a join of two sets of extents on their object; the spelling that planned well on the kernel (`perf/PROBE_BASELINE.md`, "Walk and test"); no number recorded for this arm |
//! | [`held_by_test`] | a compiled core's leaf reached by `has`: the rows its parent's kept rows hold (unit W1) | the join of [`held_test`] the other way round |
//! | [`ask_answer`] | `which_relate`'s containment step, a parent place against a child by its thing (unit M2; by its symbol where the child says `symbol`) | parents: [`instances_of_things`] (marked: [`instances_of_symbols`]) then [`held_test`]; children: [`instances_of_things`] then [`held_by_test`] (marked: [`symbols_held_test`]) |
//! | [`contained_page_sql`], [`contained_count_sql`] | fetch-more: the instances one symbol contains, a page and a capped count | the streaming LATERAL shape of the reference page (`references.rs`: 3 ms against 2.9 s there); not measured for containment itself |
//! | [`instances_under_page_sql`] | fetch-more: a symbol's instances inside a parent symbol, and its comments | `EXISTS` per instance; no measured reason recorded |
//!
//! Why `has_children` has a step at all.  PG's planner picks a pathological
//! nested-loop join order for it when its `id = ANY($source_ids)` filter is
//! parameterised and the `eph` array is empty: it underestimates the
//! candidate set's cardinality and drives the join from the wrong side,
//! GIST-scanning the 27M-row `symbol_instances` table.  Materialising the
//! source rows first ([`has_children_candidates`]) gives the planner an exact
//! row count, so it picks a from-candidates-driven plan with index lookups.
//! On the user's reference query, the worst-case `select_has_children` call
//! drops from ~42 ms to ~20 ms in PG.
//!
//! The outer query stays a typed Diesel query either way, so results load
//! into the natural tuple `(Symbol, SymbolInstance, Symbol, SymbolInstance,
//! Object)` via the existing `Queryable` impls; only how its source rows are
//! named differs, and that is an [`InstanceSet`].
//!
//! The step is used only when the caller's filter has no
//! `compose_has_children()` expression (the common case).  When a filter is
//! present, the caller binds the ids directly.
//!
//! The agreement test (`tests` below) runs every variant on one fixture and
//! checks that they answer the same pairs wherever their domains overlap.

use diesel::pg::Pg;
use diesel::prelude::*;
use diesel::query_builder::QueryFragment;

use super::fragments::{contains, has_body_column};
use super::mixins::{
    EphSqlFragment, EphVisibility, HasChildrenQuery, HasParentsRowSqlType,
    CONTAINED_INSTANCE_ALIAS, CONTAINED_SYMBOL_ALIAS, CONTAINED_TYPE_ALIAS,
    CONTAINER_INSTANCE_ALIAS, CONTAINER_SYMBOL_ALIAS, CONTAINER_TYPE_ALIAS,
};
use super::relation::{InstanceSet, Relation, RelationName, Spliced};
use super::AskSide;
use crate::db_diesel::ReadLimit;
use crate::models_diesel::{Object, Symbol, SymbolInstance};
use crate::symbols::SymbolInstanceId;

/// THE CONTAINERS OF GIVEN IDS ARE READ ROW BY ROW (unit Q1).  The read of
/// the containers of `source_ids` (the has-parents family,
/// `select_has_parents`, and the derive of containers,
/// `find_parent_instance_ids`), as `(symbol, instance, container symbol,
/// container instance)`, at most `limit` rows: from each given instance, a
/// `CROSS JOIN LATERAL` reads its own containers, the instances of its object
/// whose interval holds it, with their symbols, under the read's tests
/// ([`ContainersOf::filter`]), at most `limit` of them.
///
/// ```sql
/// SELECT containers.* FROM index.symbol_instances CROSS JOIN LATERAL (
///   SELECT <symbols>, <symbol_instances>, <container_symbols>, <container_instances>
///   FROM index.symbols, index.symbol_instances AS container_instances
///   JOIN index.symbols AS container_symbols ON container_symbols.id = container_instances.symbol
///   WHERE symbols.id = symbol_instances.symbol
///     AND container_instances.object_id = symbol_instances.object_id
///     AND container_instances.dfs_enter < symbol_instances.dfs_enter
///     AND symbol_instances.dfs_enter < container_instances.dfs_exit
///     AND <layers> AND (<test>)…
///   LIMIT $limit) AS containers
/// WHERE symbol_instances.id = ANY($ids) AND symbol_instances.layer = ANY(…)
/// LIMIT $limit
/// ```
///
/// WHY ROW BY ROW.  Written as one join (until unit Q1), the planner chose
/// between a nested loop from the given ids and a hash join over EVERY
/// container of the tested type in the visible layers, and the two tied: it
/// expects 112 to 128 containers per id where there are about 3
/// (`symbol_instances.object_id` sampled 17x under its true `n_distinct`),
/// so the read's `LIMIT` made the full scan look cheap, and the random sample
/// of each start's `ANALYZE` picked the plan.  On the kernel the same read
/// took 11 ms or 340 to 400 ms (`data { "mutex" }`, 5 of 21 starts), 14 to
/// 19 ms or 128 to 180 ms (`file { has "init_module" }`, 11 of 21), 2 ms or
/// 36 ms (`file { macro("DEVICE_NAME") }`) (the diagnosis of the plan flips,
/// `15-plan-flips-diagnosis.md`, F3, F4, f5).  A subquery with a `LIMIT` is
/// never pulled up into the outer join, so here the outer level has one
/// join, the lateral, which can only be a nested loop from the given rows,
/// and every join inside it is driven by one given row: the plan over every
/// container of a type is not a plan of this text.
///
/// THE LIMIT OF A ROW IS THE READ'S.  How many containers one instance has is
/// bounded by the nesting of its object, not by the size of the data, and no
/// bound of it is known to the schema, so the lateral's `LIMIT` is the read's
/// own `limit`, and it never cuts an answer silently: every row a lateral
/// returns is a row of the read, so a lateral that stopped at `limit` rows
/// gives the read at least `limit` rows, and the read's own `LIMIT` cuts it
/// and says so ([`ReadLimit::is_cut`]).  A read that is not cut was cut by no
/// lateral.  (`ReadLimit::UNLIMITED` binds `i64::MAX` to both.)
///
/// The layers: every layered table names its own, the partition's members
/// in the order they have always been counted (the given instance's symbol,
/// the given instance, the container's symbol, the container).  The type
/// tables of the joined form are not read: `symbols.symbol_type` is `NOT
/// NULL REFERENCES symbol_types(id)`, so that join kept every row once.
pub(crate) fn containers_of(
    source_ids: Vec<SymbolInstanceId>,
    limit: ReadLimit,
    vis: &EphVisibility,
) -> ContainersOf {
    use crate::schema_diesel::*;
    let symbols_layer = vis.pred("symbols.layer");
    let given_layer = vis.pred("symbol_instances.layer");
    let container_symbols_layer = vis.pred("container_symbols.layer");
    let container_instances_layer = vis.pred("container_instances.layer");
    ContainersOf {
        columns: vec![
            Box::new(Symbol::as_select()),
            Box::new(SymbolInstance::as_select()),
            Box::new(CONTAINER_SYMBOL_ALIAS.fields(symbols::all_columns)),
            Box::new(CONTAINER_INSTANCE_ALIAS.fields(symbol_instances::all_columns)),
        ],
        inner_layers: vec![
            symbols_layer,
            container_symbols_layer,
            container_instances_layer,
        ],
        tests: Vec::new(),
        outer: "index.symbol_instances".to_string(),
        given: Some((
            InstanceSet::Ids(source_ids).holds("symbol_instances.id"),
            given_layer,
        )),
        limit: limit.get(),
    }
}

/// THE CONTAINERS OF THE ROWS OF A STEP (unit W2, after U4a's draft):
/// [`containers_of`], row by row as there, selecting `columns` (the narrow
/// rows of a step's body, not loaded as [`HasParentsRowSqlType`]), with the
/// rows of `rows` (a relation of the same statement with the columns `id`,
/// `symbol`, `object_id`, `dfs_enter`, `nesting_level` and `layer`) as the
/// given instances in place of `symbol_instances` read by id.  The rows
/// passed their layer conditions in their own step (where the instance is a
/// member), so the outer level names no table and no layer: it is the step
/// itself, under the name the lateral reads it by.  The derive of
/// containers reads the containers of every instance of its children's
/// symbols this way (`read/derive.rs`, `has_parents_derive`): not joined
/// back to `symbol_instances` by id, whose join the planner cannot estimate
/// from a step's rows.
pub(crate) fn containers_of_rows(
    rows: &RelationName,
    columns: impl QueryFragment<Pg> + Send + 'static,
    limit: ReadLimit,
    vis: &EphVisibility,
) -> ContainersOf {
    let symbols_layer = vis.pred("symbols.layer");
    let container_symbols_layer = vis.pred("container_symbols.layer");
    let container_instances_layer = vis.pred("container_instances.layer");
    ContainersOf {
        columns: vec![Box::new(columns)],
        inner_layers: vec![
            symbols_layer,
            container_symbols_layer,
            container_instances_layer,
        ],
        tests: Vec::new(),
        outer: format!("{rows} AS symbol_instances"),
        given: None,
        limit: limit.get(),
    }
}

/// The read of [`containers_of`].
pub(crate) struct ContainersOf {
    /// The select list: the given instance's symbol and row, the container's
    /// symbol and row, as Diesel renders their columns.
    columns: Vec<Box<dyn QueryFragment<Pg> + Send>>,
    /// The layers of the tables inside the lateral.
    inner_layers: Vec<EphSqlFragment<diesel::sql_types::Bool>>,
    /// The read's tests, on the container (and the given row).
    tests: Vec<Box<dyn QueryFragment<Pg> + Send>>,
    /// What the given rows are read from, as `symbol_instances`.
    outer: String,
    /// The given instances, by id, and their layers; `None` when `outer` is
    /// a step's rows ([`containers_of_rows`]).
    given: Option<(
        EphSqlFragment<diesel::sql_types::Bool>,
        EphSqlFragment<diesel::sql_types::Bool>,
    )>,
    /// The read's limit, and each row's.
    limit: i64,
}

impl ContainersOf {
    /// Keep only the rows `test` holds for; a test over the container
    /// (`container_symbols`, `container_instances`) and the given instance
    /// (`symbol_instances`), applied inside each row's lateral, before its
    /// limit.
    pub(crate) fn filter(mut self, test: impl QueryFragment<Pg> + Send + 'static) -> Self {
        self.tests.push(Box::new(test));
        self
    }
}

impl diesel::query_builder::QueryId for ContainersOf {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl diesel::query_builder::Query for ContainersOf {
    type SqlType = HasParentsRowSqlType;
}

impl QueryFragment<Pg> for ContainersOf {
    fn walk_ast<'b>(
        &'b self,
        mut out: diesel::query_builder::AstPass<'_, 'b, Pg>,
    ) -> diesel::QueryResult<()> {
        out.push_sql(&format!(
            "SELECT containers.* FROM {} CROSS JOIN LATERAL (SELECT ",
            self.outer
        ));
        for (i, column) in self.columns.iter().enumerate() {
            if i > 0 {
                out.push_sql(", ");
            }
            column.walk_ast(out.reborrow())?;
        }
        out.push_sql(&format!(
            " FROM index.symbols, index.symbol_instances AS container_instances \
             JOIN index.symbols AS container_symbols \
             ON container_symbols.id = container_instances.symbol \
             WHERE symbols.id = symbol_instances.symbol \
             AND container_instances.object_id = symbol_instances.object_id AND {}",
            contains("container_instances", "symbol_instances")
        ));
        for layer in &self.inner_layers {
            out.push_sql(" AND ");
            layer.walk_ast(out.reborrow())?;
        }
        for test in &self.tests {
            out.push_sql(" AND (");
            test.walk_ast(out.reborrow())?;
            out.push_sql(")");
        }
        out.push_sql(" LIMIT ");
        out.push_bind_param::<diesel::sql_types::BigInt, _>(&self.limit)?;
        out.push_sql(") AS containers");
        if let Some((given, given_layer)) = &self.given {
            out.push_sql(" WHERE ");
            given.walk_ast(out.reborrow())?;
            out.push_sql(" AND ");
            given_layer.walk_ast(out.reborrow())?;
        }
        out.push_sql(" LIMIT ");
        out.push_bind_param::<diesel::sql_types::BigInt, _>(&self.limit)?;
        Ok(())
    }
}

/// The `has_children` query: what the `source` instances contain.
///
/// `source` says which `symbol_instances` rows take part in the containment
/// join: ids bound directly, or the rows of [`has_children_candidates`]
/// materialised in the same statement.  The joins, the eph-visibility
/// filters and the projection are the same either way.
///
/// Diesel accumulates `.filter(...)` calls into a single WHERE clause
/// (ANDed together) regardless of their position relative to the joins, so
/// where the source test is applied does not change the SQL's meaning.
pub(crate) fn build_has_children_query(
    source: &InstanceSet,
    vis: &EphVisibility,
) -> HasChildrenQuery<'static> {
    use crate::schema_diesel::*;

    let contained_instance = CONTAINED_INSTANCE_ALIAS;
    let contained_symbol = CONTAINED_SYMBOL_ALIAS;
    let contained_type = CONTAINED_TYPE_ALIAS;

    symbol_instances::dsl::symbol_instances
        .inner_join(symbols::dsl::symbols.on(symbol_instances::dsl::symbol.eq(symbols::dsl::id)))
        .inner_join(
            symbol_types::dsl::symbol_types.on(symbols::dsl::symbol_type.eq(symbol_types::dsl::id)),
        )
        .inner_join(objects::dsl::objects.on(objects::dsl::id.eq(symbol_instances::dsl::object_id)))
        .inner_join(
            contained_instance.on(contained_instance
                .field(symbol_instances::dsl::object_id)
                .eq(symbol_instances::dsl::object_id)),
        )
        .inner_join(
            contained_symbol.on(contained_symbol
                .field(symbols::dsl::id)
                .eq(contained_instance.field(symbol_instances::dsl::symbol))),
        )
        .inner_join(
            contained_type.on(contained_type
                .field(symbol_types::dsl::id)
                .eq(contained_symbol.field(symbols::dsl::symbol_type))),
        )
        .filter(source.holds("symbol_instances.id"))
        // Descendants by DFS interval; see `Traversal::compose_has_children` for why ranges
        // cannot answer this.
        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&contains(
            "symbol_instances",
            "contained_instances",
        )))
        .filter(symbol_instances::dsl::id.ne(contained_instance.field(symbol_instances::dsl::id)))
        // The layers of every table, rendered by the partition token: the
        // source and aliased (contained) tables are its members, the
        // source's object is at the roots.
        .filter(vis.pred("symbols.layer"))
        .filter(vis.pred("symbol_instances.layer"))
        .filter(vis.pred("contained_symbols.layer"))
        .filter(vis.pred("contained_instances.layer"))
        .filter(vis.object_pred("objects.layer"))
        .select((
            Symbol::as_select(),
            SymbolInstance::as_select(),
            contained_symbol.fields(crate::schema_diesel::symbols::all_columns),
            contained_instance.fields(crate::schema_diesel::symbol_instances::all_columns),
            Object::as_select(),
        ))
        .into_boxed::<Pg>()
}

/// The source instances of a `has_children` read as a step of their own:
/// the visible ones among `source_ids`, by id.  Typed Diesel so the binds
/// (`source_ids`, `eph_ids`) are emitted via the normal DSL mechanism.
pub(crate) fn has_children_candidates(
    source_ids: Vec<SymbolInstanceId>,
    vis: &EphVisibility,
) -> Relation {
    use crate::schema_diesel::symbol_instances;
    Relation::new(
        "candidates",
        symbol_instances::table
            .filter(symbol_instances::id.eq_any(source_ids))
            // Subquery position: candidate-set membership, not a selected row.
            .filter(vis.subquery_pred("symbol_instances.layer"))
            .select(symbol_instances::id)
            .into_boxed::<Pg>(),
    )
}

/// THE CONTAINMENT EDGES OF AN ANSWER (unit U5): the steps of
/// `find_has_edges_between`, whose outer query is [`HasEdgesBetween`] over
/// the step `raw`.
///
/// A `has` line pairs a parent thing with a child SYMBOL (unit U3), so a
/// has-edge is drawn from a shown row `p` (one of `source_ids`, the
/// instances of the shown symbols) to a shown symbol when `p` holds, in its
/// interval, a visible instance `x` of it: any instance, one of
/// `source_ids` or not.  `x` is the edge's witness.  A header that declares
/// a shown function holds its declaration, which the function's statement
/// may not have kept (it keeps the definition its braces hold of).
///
/// There are two ways in, and which visits fewer rows depends on the
/// answer:
///
/// - THE EXTENTS: every instance inside every shown row, by the object's
///   depth-first numbering (`symbol_instances (object_id, dfs_enter, …)`),
///   then kept when its symbol is shown.  A file holds 61,946 rows, the 931
///   places of a module every row of 931 files.
/// - THE SYMBOLS: every instance of each shown symbol
///   (`symbol_instances (symbol, instance_type, layer)`), joined to the
///   shown rows on their object.  A merged name brings all of them
///   (`init_module`: 9,714).
///
/// So the statement counts first, in steps:
///
/// - `tcost` = `T`, the instances of the shown symbols (index only).  Not
///   bounded by a `LIMIT`: it is bounded by the answer, at most the symbol
///   cap of each statement, each with its instances;
/// - `ecost` = `E`, the instances in the extents, counted as the extents
///   arm reads them, up to `T + 1`;
/// - `side`: the extents when `E <= T`, else the symbols.
///
/// The counts are decisions, never cuts: the side taken is read whole, and
/// both arms of `raw` are complete reads of the same pairs behind a one-time
/// filter on `side`.  Each arm is driven from its own side by a fenced
/// `LATERAL` (`OFFSET 0`): written as plain joins, the planner drove the
/// extents arm from the symbols (`bt-bmc.c { has }`: 14.6 ms where the
/// extents read 87 rows).
///
/// THE LAYERS.  The members are the held instance `x` (a table read in
/// `tcost`, `ecost` and both arms, each time under its condition) and the
/// shown row `p` (rows of the step `candidates`,
/// [`EphVisibility::step_member`]).  The shown symbols (`tsyms`) are those
/// of every candidate: the child's end of an edge is a symbol, not a row.
/// No `symbols` or `objects` row is read: a held instance's symbol is one of
/// `tsyms`, and its object is the shown row's.
pub(crate) fn has_edges_relations(
    source_ids: Vec<crate::symbols::SymbolInstanceId>,
    vis: &EphVisibility,
    side: HeldSide,
) -> Vec<Relation> {
    use crate::schema_diesel::symbol_instances;
    type Cond = EphSqlFragment<diesel::sql_types::Bool>;
    // The members, in order: the held instance, the shown row.
    let held: Cond = vis.pred("x.layer");
    let shown: Option<Cond> = vis.step_member("p.layer");
    let and = |s: Spliced, cond: &Option<Cond>| match cond {
        Some(c) => s.sql(" AND ").part(c.clone()),
        None => s,
    };
    let inside = contains("p", "x");
    let HeldSide { extents } = side;

    let candidates = symbol_instances::table
        .filter(symbol_instances::id.eq_any(source_ids))
        // Subquery position: the candidates are both the shown rows and,
        // through their symbols, the child's end; which half an edge is in
        // is decided by the members.
        .filter(vis.subquery_pred("symbol_instances.layer"))
        .select((
            symbol_instances::id,
            symbol_instances::symbol,
            symbol_instances::object_id,
            symbol_instances::offset_range,
            symbol_instances::layer,
            symbol_instances::dfs_enter,
            symbol_instances::dfs_exit,
        ))
        .into_boxed::<Pg>();
    let tcost = Spliced::new()
        .sql(
            "SELECT count(*) AS t FROM tsyms s \
             JOIN index.symbol_instances x ON x.symbol = s.symbol WHERE ",
        )
        .part(held.clone());
    let ecost = and(
        Spliced::new()
            .sql(format!(
                "SELECT count(*) AS e FROM (SELECT 1 FROM candidates p \
                 JOIN index.symbol_instances x ON x.object_id = p.object_id AND {inside} WHERE "
            ))
            .part(held.clone()),
        &shown,
    )
    .sql(" LIMIT (SELECT t FROM tcost) + 1) c");
    let from_extents = Spliced::new()
        .sql(format!(
            "(SELECT {HAS_EDGE_COLUMNS} FROM candidates p CROSS JOIN LATERAL \
             (SELECT x.id, x.symbol, x.layer FROM index.symbol_instances x \
             WHERE x.object_id = p.object_id AND {inside} AND "
        ))
        .part(held.clone())
        .sql(" OFFSET 0) x WHERE x.symbol IN (SELECT symbol FROM tsyms)");
    let from_extents = and(from_extents, &shown).sql(format!(" AND {extents})"));
    let from_symbols = Spliced::new()
        .sql(format!(
            " UNION ALL (SELECT {HAS_EDGE_COLUMNS} FROM tsyms s CROSS JOIN LATERAL \
             (SELECT x.id, x.symbol, x.layer, x.object_id, x.dfs_enter \
             FROM index.symbol_instances x WHERE x.symbol = s.symbol AND "
        ))
        .part(held)
        .sql(format!(
            " OFFSET 0) x JOIN candidates p ON p.object_id = x.object_id AND {inside} \
             WHERE NOT {extents}"
        ));
    let from_symbols = and(from_symbols, &shown).sql(")");

    vec![
        Relation::new("candidates", candidates),
        Relation::new(
            "tsyms",
            Spliced::new().sql("SELECT DISTINCT p.symbol FROM candidates p"),
        ),
        Relation::new("tcost", tcost),
        Relation::new("ecost", ecost),
        Relation::new(
            "side",
            Spliced::new().sql("SELECT (SELECT e FROM ecost) <= (SELECT t FROM tcost) AS extent"),
        ),
        Relation::new("raw", Spliced::new().part(from_extents).part(from_symbols)),
    ]
}

/// The columns of a has-edge row (`raw`), from the shown row `p` and the
/// instance `x` it holds, in the order of [`HasEdgeRowSqlType`].
const HAS_EDGE_COLUMNS: &str = "p.id AS parent_instance, p.symbol AS parent_symbol, \
     p.offset_range AS parent_offset_range, p.layer AS parent_layer, \
     x.id AS child_instance, x.symbol AS child_symbol, x.layer AS child_layer";

/// Which side the has-edge read takes, as the condition its arms are
/// behind: [`Self::DECIDED`] in the engine, a side forced in the tests.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HeldSide {
    /// The extents arm runs (the symbols arm under `NOT`).
    extents: &'static str,
}

impl HeldSide {
    /// The side the counts decide.
    pub(crate) const DECIDED: Self = Self {
        extents: "(SELECT extent FROM side)",
    };
    /// The extents, whatever the counts.
    #[cfg(test)]
    pub(crate) const EXTENTS: Self = Self { extents: "TRUE" };
    /// The symbols, whatever the counts.
    #[cfg(test)]
    pub(crate) const SYMBOLS: Self = Self { extents: "FALSE" };
}

/// Result-row `SqlType` of [`HasEdgesBetween`].
pub(crate) type HasEdgeRowSqlType = (
    diesel::sql_types::BigInt,    // parent_instance
    diesel::sql_types::BigInt,    // parent_symbol
    diesel::sql_types::Int4range, // parent_offset_range
    diesel::sql_types::BigInt,    // parent_layer
    diesel::sql_types::BigInt,    // child_instance
    diesel::sql_types::BigInt,    // child_symbol
    diesel::sql_types::BigInt,    // child_layer
);

/// The outer query of `find_has_edges_between`, over the step `raw` of
/// [`has_edges_relations`]: one row per (shown row, held instance).  Raw
/// SQL with no binds: the layers are the steps'.
pub(crate) struct HasEdgesBetween;

impl diesel::query_builder::QueryId for HasEdgesBetween {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl diesel::query_builder::Query for HasEdgesBetween {
    type SqlType = HasEdgeRowSqlType;
}

impl QueryFragment<Pg> for HasEdgesBetween {
    fn walk_ast<'b>(
        &'b self,
        mut out: diesel::query_builder::AstPass<'_, 'b, Pg>,
    ) -> diesel::QueryResult<()> {
        out.push_sql(
            "SELECT parent_instance, parent_symbol, parent_offset_range, parent_layer, \
             child_instance, child_symbol, child_layer FROM raw",
        );
        Ok(())
    }
}

/// Containment join tree of the containment walks: canonical
/// `symbol_instances`/`symbols`/`symbol_types` is the CONTAINED side, the
/// `container_*` aliases the containing side (same object, container's
/// offset range covers the row's, container's type level ≥ the row's).
/// `seed_container` picks which side the bound ids constrain; the returned
/// query selects the OTHER side's instances, as `(symbol, id)`.  Emitted
/// only inside a
/// materialised relation (see `Relation`) — as a plain IN-subquery the planner
/// mis-drives this shape (perf/PROBE_BASELINE.md, S6/S7).
pub(crate) fn has_role_cte_body(
    seed: &InstanceSet,
    seed_container: bool,
    vis: &EphVisibility,
) -> Box<dyn diesel::query_builder::QueryFragment<Pg> + Send> {
    use crate::schema_diesel::*;

    let container_instance = CONTAINER_INSTANCE_ALIAS;
    let container_symbol = CONTAINER_SYMBOL_ALIAS;
    let container_type = CONTAINER_TYPE_ALIAS;

    let base = symbol_instances::dsl::symbol_instances
        .inner_join(symbols::dsl::symbols.on(symbol_instances::dsl::symbol.eq(symbols::dsl::id)))
        .inner_join(
            symbol_types::dsl::symbol_types.on(symbols::dsl::symbol_type.eq(symbol_types::dsl::id)),
        )
        .inner_join(
            container_instance.on(container_instance
                .field(symbol_instances::dsl::object_id)
                .eq(symbol_instances::dsl::object_id)),
        )
        .inner_join(
            container_symbol.on(container_symbol
                .field(symbols::dsl::id)
                .eq(container_instance.field(symbol_instances::dsl::symbol))),
        )
        .inner_join(
            container_type.on(container_type
                .field(symbol_types::dsl::id)
                .eq(container_symbol.field(symbols::dsl::symbol_type))),
        )
        // Descendants by DFS interval.  The strict `<` on both sides excludes
        // the instance itself, so the old id inequality is redundant, and the
        // symbol_types.level comparison is gone entirely -- depth is carried
        // per instance now, not inferred from what kind of symbol it is.
        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&contains(
            "container_instances",
            "symbol_instances",
        )))
        // Subquery position: candidate-set membership, not selected rows.
        .filter(vis.subquery_pred("symbol_instances.layer"))
        .filter(vis.subquery_pred("symbols.layer"))
        .filter(vis.subquery_pred("container_instances.layer"))
        .filter(vis.subquery_pred("container_symbols.layer"));

    if seed_container {
        // HasChildrenOf: containers are bound, the contained INSTANCES come out.
        Box::new(
            base.filter(seed.holds("container_instances.id"))
                .select((symbol_instances::dsl::symbol, symbol_instances::dsl::id))
                .into_boxed::<Pg>(),
        )
    } else {
        // HasParentsOf: contained rows are bound, the container INSTANCES come out.
        Box::new(
            base.filter(seed.holds("symbol_instances.id"))
                .select((
                    container_instance.field(symbol_instances::dsl::symbol),
                    container_instance.field(symbol_instances::dsl::id),
                ))
                .into_boxed::<Pg>(),
        )
    }
}

/// A compiled core's walk along containment (units A4b, A4d,
/// `read/compiled.rs`), FROM THE ROWS OF ONE OF ITS OWN STEPS: `rows` is a
/// relation of the same statement with the columns every compiled step has
/// (`symbol`, `id`, `thing`, `object_id`, `dfs_enter`, `dfs_exit`), and each
/// pair keeps both sides, as `(near, near_symbol, near_thing, symbol, id,
/// thing)`: the step's row (its instance, its symbol and its thing) and the
/// instance on the other side with its symbol and thing
/// ([`EphSqlBuilder::thing_in`]: in the sense of the statement on that side,
/// `far_by_symbol` when it says `symbol`, `DECISIONS.md` §4h); one row per
/// pair as in the role ([`has_role_cte_body`]), so the walk's budget counts
/// what the role counts.  `rows_container`: the step's rows are the
/// containing side.
///
/// Why from the step's columns, not joined back to `symbol_instances` by id
/// (as A4b's spelling did, the role's join with the seed bound by id): the
/// planner cannot estimate that join (an interval on both sides) and puts it
/// at its `LIMIT`, 500,001 rows, and that estimate, carried into every step
/// after it, pushed the compiled read's plan past `jit_optimize_above_cost`.
/// Kernel, warm, third run, `"Run" { func { "Errorf" } }` read from `"Run"`
/// (A4d): the walk estimated 500,001 rows for 163, the read's cost 656,146,
/// JIT 1,039 ms of an execution of 1,062 ms; spelled from the step's
/// columns, 219,172, JIT 58 ms (no inlining or optimisation), 80 ms.  The
/// same rows on seven compiled reads; never slower (`mod("amdgpu") { some
/// func }` 715 -> 685 ms, `dir("/linux/mm") { some func { "kfree" } }` read
/// from the directory 260 -> 185 ms).  The step's rows passed their layer
/// conditions in their own step; the instance and symbol walked to name
/// theirs here.
///
/// THE HOLDER STARTS THE LINE ONLY WITH A BODY (unit BE,
/// [`has_body`](super::fragments::has_body)): every walk here is a line of a core, which selects its
/// parent; the holder is the step's row (`rows_container`, by its column
/// [`has_body_column`]) or the instance read here (under `symbol`, when it
/// or its symbol has one: `EphSqlBuilder::starts_line`, unit BS).
///
/// [`EphSqlBuilder::thing_in`]: super::mixins::EphSqlBuilder::thing_in
pub(crate) fn has_pairs_from_rows(
    rows: &RelationName,
    rows_container: bool,
    far_by_symbol: bool,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::BigInt> {
    // The holder is the line's parent end, and starts it only with a body
    // (unit BE): the step's row, by its column, or the instance read here,
    // which under `symbol` starts it when its symbol has one (unit BS).
    let held = if rows_container {
        contains("c", "o")
    } else {
        contains("o", "c")
    };
    let head = EphSqlFragment::<diesel::sql_types::BigInt>::builder()
        .sql(
            "SELECT c.id AS near, c.symbol AS near_symbol, c.thing AS near_thing, \
             o.symbol AS symbol, o.id AS id, ",
        )
        .thing_in("o", far_by_symbol)
        .sql(format!(
            " AS thing FROM {rows} c \
             JOIN index.symbol_instances o ON o.object_id = c.object_id AND {held} \
             JOIN index.symbols os ON os.id = o.symbol WHERE "
        ));
    let head = if rows_container {
        head.sql(has_body_column("c"))
    } else {
        head.starts_line("o", far_by_symbol, vis)
    };
    head.sql(" AND ")
        .eph_visibility("o.layer", vis)
        .sql(" AND ")
        .eph_visibility("os.layer", vis)
        .build()
}

/// The test of PARENTS against a child along containment, as the body of a
/// relation: the rows of `candidates` (`symbol, id, thing, object_id,
/// dfs_enter, dfs_exit`) around one of the extents `extents_name` (the
/// child's instances, each of its things whole: [`instances_of_things`]),
/// as `(id, symbol, thing)`: the caller keys the rows by their thing.  (A
/// child against its parent is [`held_by_test`].)  A parent row relates only
/// with a body (unit BE): `candidates` carry the column [`has_body_column`].
pub(crate) fn held_test(
    candidates: &RelationName,
    extents_name: &RelationName,
) -> EphSqlFragment<diesel::sql_types::BigInt> {
    // Containment is a join of two sets of extents on the object they are
    // in.
    EphSqlFragment::<diesel::sql_types::BigInt>::builder()
        .sql(format!(
            "SELECT c.id AS id, c.symbol AS symbol, c.thing AS thing \
               FROM {candidates} c JOIN {extents_name} n \
               ON n.object_id = c.object_id \
              AND {held} WHERE {body}",
            held = contains("c", "n"),
            body = has_body_column("c")
        ))
        .build()
}

/// The rows of `candidates` (a compiled step's rows) that one of the
/// extents `extents_name` holds, as `(id, symbol, thing)`: the test of
/// CHILDREN against a parent along containment (`DECISIONS.md` §4h: a
/// containment row reaches the held instance, so the caller keys a child by
/// its thing, every instance of a symbol one thing where the child says
/// `symbol`), and the rows that witness a line (unit W1: a statement
/// without children reached by `has` keeps the instances its parent's kept
/// rows hold).  A join of two sets of extents on their object, as
/// [`held_test`], the other way round.  Only an extent with a body holds
/// (unit BE): `extents_name` carries the column [`has_body_column`].
pub(crate) fn held_by_test(
    candidates: &RelationName,
    extents_name: &RelationName,
) -> EphSqlFragment<diesel::sql_types::BigInt> {
    EphSqlFragment::<diesel::sql_types::BigInt>::builder()
        .sql(format!(
            "SELECT c.id AS id, c.symbol AS symbol, c.thing AS thing \
             FROM {candidates} c JOIN {extents_name} n \
             ON n.object_id = c.object_id AND {held} WHERE {body}",
            held = contains("n", "c"),
            body = has_body_column("n")
        ))
        .build()
}

/// The instances a row `c` holds, as the per-row test and the leaf stream of
/// a compiled core read them (unit A4f): `symbol_instances`, `symbols`,
/// `projects` and `objects` UNALIASED, so that a statement's predicate,
/// rendered against those tables (`NodePredicate::compose_current`), is a
/// column of the row (`hit`) and costs no lookup of its own.  Every layered
/// table names its layers.
fn held_by_c(vis: &EphVisibility) -> EphSqlFragment<diesel::sql_types::Bool> {
    EphSqlFragment::<diesel::sql_types::Bool>::builder()
        .sql(format!(
            "index.symbol_instances JOIN index.symbols ON symbols.id = symbol_instances.symbol \
             JOIN index.projects ON projects.id = symbols.project_id \
             JOIN index.objects ON objects.id = symbol_instances.object_id \
             WHERE symbol_instances.object_id = c.object_id AND {} AND ",
            contains("c", "symbol_instances")
        ))
        .eph_visibility("symbol_instances.layer", vis)
        .sql(" AND ")
        .eph_visibility("symbols.layer", vis)
        .sql(" AND ")
        .eph_visibility("objects.layer", vis)
        .build()
}

/// A COMPILED CORE'S PER-ROW TEST ALONG CONTAINMENT (unit A4f,
/// `read/compiled.rs`, "a `some` leaf is tested, not walked"): for ONE row
/// `c` of a step (a `LATERAL` body), whether it holds an instance OF A
/// SYMBOL OF THE LEAF (unit U3: a `has` line reaches the child's symbol),
/// reading at most `per_row + 1` held instances in index order (no `ORDER
/// BY`), as `(held, held_read)`: `held` is 1 (a hit), 0 (every held instance
/// read, none a hit) or -1 (undecided: the prefix ran out first);
/// `held_read` the instances it read.  The first of three rows decides, as
/// they stream: a hit, the `per_row + 1`-th instance, or a sentinel after
/// the last instance; `row_number()` over the stream counts what was read
/// (a row decided by a hit stops at it, which is why a module's 922 rows
/// with a function cost 12,861 held instances, not 500,000).
///
/// A held instance is a hit when it is a row of the leaf (`DECISIONS.md`
/// §4h: a containment row reaches the held instance), or, when the leaf
/// says `symbol`, when its symbol has a row of the leaf: `hit`, the leaf's
/// predicate over the held row itself (the unaliased tables, never NULL),
/// says so at no cost when the held row is one; otherwise `of_symbol`
/// (given only for a leaf that says `symbol`), an `EXISTS` body over the
/// leaf's rows whose symbol is `g.symbol` (the held instance's), asks it.  A
/// `CASE`, so the lookup is made only for a held row that is not itself one
/// of the leaf's.
///
/// Measured (kernel, dev, unit A4f): the whole compiled read in the
/// engine's SQL trace, warm, `mod("amdgpu") { some func }` 63 ms (the walk
/// 0.5 s); the 468 files under `amd/include/asic_reg/` with `{ some func }`,
/// the worst held extents (millions of macro instances), 510 ms.  The
/// predicate as a column of the held row, not an `EXISTS` per row against
/// the statement's rows (hand spelling, third of three `EXPLAIN (ANALYZE,
/// BUFFERS)`, JIT taken out): 1,192 -> 776 ms on the latter (a lookup in
/// four tables per held instance).
pub(crate) fn held_prefix_test(
    per_row: u64,
    hit: impl diesel::query_builder::QueryFragment<Pg> + Send + 'static,
    of_symbol: Option<Box<dyn diesel::query_builder::QueryFragment<Pg> + Send>>,
    vis: &EphVisibility,
) -> super::relation::Spliced {
    let head = super::relation::Spliced::new().sql(
        "(SELECT CASE WHEN z.hit THEN 1 WHEN z.hit IS NULL THEN 0 ELSE -1 END AS held, \
         CASE WHEN z.hit IS NULL THEN z.rn - 1 ELSE z.rn END AS held_read \
         FROM (SELECT y.hit AS hit, row_number() OVER () AS rn FROM ((SELECT ",
    );
    let head = match of_symbol {
        Some(of_symbol) => head
            .sql("CASE WHEN g.own THEN true ELSE EXISTS (")
            .part(of_symbol)
            .sql(") END"),
        None => head.sql("g.own"),
    };
    head.sql(" AS hit FROM (SELECT ")
        .part(hit)
        .sql(" AS own, symbols.id AS symbol FROM ")
        .part(held_by_c(vis))
        .sql(format!(
            " LIMIT {}) g) UNION ALL (SELECT NULL::boolean)) y) z \
             WHERE z.hit IS NOT FALSE OR z.rn > {per_row} LIMIT 1)",
            per_row.saturating_add(1)
        ))
}

/// EVERY INSTANCE OF THE THINGS of `rows` (`DECISIONS.md` §4h), a relation
/// of the same statement with the columns every compiled step's row has: a
/// row that is its own thing (`thing <> 0`) as itself, and of a row whose
/// thing is its symbol (`thing = 0`) every visible instance of the symbol,
/// where the statement says `symbol` (`by_symbol`), or every visible place
/// of the container (type `Containment`, a bind) otherwise.  What a line
/// reaches of a CHILD whose rows are the ones a statement kept (the rows
/// that witness its own lines, unit W1): a parent's `has` line reaches the
/// held instance, and a container or a symbol in any of its places.  The
/// symbols driven from their distinct ids by a fenced `LATERAL` (`OFFSET
/// 0`) through `symbol_instances (symbol, instance_type, layer)`.  No
/// `LIMIT`: read whole, as a compiled core's test is.
pub(crate) fn instances_of_things(
    rows: &RelationName,
    by_symbol: bool,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::BigInt> {
    let b = EphSqlFragment::<diesel::sql_types::BigInt>::builder().sql(format!(
        "(SELECT r.symbol AS symbol, r.id AS id, r.object_id AS object_id, \
         r.dfs_enter AS dfs_enter, r.dfs_exit AS dfs_exit, \
         r.nesting_level AS nesting_level, r.thing AS thing FROM {rows} r WHERE r.thing <> 0) \
         UNION (SELECT x.symbol AS symbol, x.id AS id, x.object_id AS object_id, \
         x.dfs_enter AS dfs_enter, x.dfs_exit AS dfs_exit, \
         x.nesting_level AS nesting_level, 0::bigint AS thing \
         FROM (SELECT DISTINCT symbol FROM {rows} WHERE thing = 0) d CROSS JOIN LATERAL \
         (SELECT x.* FROM index.symbol_instances x WHERE x.symbol = d.symbol AND "
    ));
    let b = if by_symbol {
        b
    } else {
        b.sql("x.instance_type = ")
            .instance_type(crate::symbols::InstanceType::Containment)
            .sql(" AND ")
    };
    b.eph_visibility("x.layer", vis)
        .sql(" OFFSET 0) x)")
        .build()
}

/// THE INSTANCES OF SYMBOLS (unit U3: statements connect through symbols):
/// every visible instance of each distinct symbol of `symbols` (a relation
/// of the same statement with a `symbol` column), with the columns every
/// compiled step's row has (`symbol`, `id`, `object_id`, `dfs_enter`,
/// `dfs_exit`, `nesting_level`, `thing`).  Driven from the distinct symbols
/// by a fenced `LATERAL` (`OFFSET 0`) through `symbol_instances (symbol,
/// instance_type, layer)`, so nothing else drives it.  No `LIMIT`: the
/// caller bounds it (a compiled core's walk up from a child, a count of
/// that walk) or reads it whole (a test against a statement read whole).
pub(crate) fn instances_of_symbols(
    symbols: &RelationName,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::BigInt> {
    EphSqlFragment::<diesel::sql_types::BigInt>::builder()
        .sql(
            "SELECT x.symbol AS symbol, x.id AS id, x.object_id AS object_id, \
             x.dfs_enter AS dfs_enter, x.dfs_exit AS dfs_exit, \
             x.nesting_level AS nesting_level, ",
        )
        .thing("x")
        .sql(format!(
            " AS thing FROM (SELECT DISTINCT symbol FROM {symbols}) d CROSS JOIN LATERAL \
             (SELECT x.* FROM index.symbol_instances x WHERE x.symbol = d.symbol AND "
        ))
        .eph_visibility("x.layer", vis)
        .sql(" OFFSET 0) x")
        .build()
}

/// The test against a PARENT along containment, keyed by the child's
/// SYMBOL (unit U3), as the body of a relation: the symbols of
/// `candidates` (the children) of which some visible instance lies inside
/// one of the parent's extents `extents_name`, as `symbol`.  Per distinct
/// symbol, its instances joined to the extents on their object, stopping
/// at the first held one (`LATERAL … LIMIT 1`).
pub(crate) fn symbols_held_test(
    candidates: &RelationName,
    extents_name: &RelationName,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::BigInt> {
    EphSqlFragment::<diesel::sql_types::BigInt>::builder()
        .sql(format!(
            "SELECT d.symbol AS symbol FROM (SELECT DISTINCT symbol FROM {candidates}) d \
             CROSS JOIN LATERAL (SELECT 1 FROM index.symbol_instances x JOIN {extents_name} n \
             ON n.object_id = x.object_id AND {held} WHERE x.symbol = d.symbol AND {body} AND ",
            held = contains("n", "x"),
            body = has_body_column("n")
        ))
        .eph_visibility("x.layer", vis)
        .sql(" LIMIT 1) hit")
        .build()
}

/// The instances the rows `rows` hold, counted (unit A4f, the second round
/// of the per-row test: whether the undecided rows' held instances fit what
/// the first round left of the budget, before they are walked): one row per
/// held instance, no predicate and no join beyond the instance, so the count
/// can be read from the index; at least what [`has_pairs_from_rows`] reads
/// (it also asks the symbol to be visible).  No `LIMIT`: the
/// caller bounds it.
pub(crate) fn held_count_from_rows(
    rows: &RelationName,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::BigInt> {
    EphSqlFragment::<diesel::sql_types::BigInt>::builder()
        .sql(format!(
            "SELECT 1 FROM {rows} c JOIN index.symbol_instances o \
             ON o.object_id = c.object_id AND {} WHERE ",
            contains("c", "o")
        ))
        .eph_visibility("o.layer", vis)
        .build()
}

/// `which_relate`'s containment step (unit M2, `DECISIONS.md` §4h: a
/// containment row reaches the HELD INSTANCE): the rows of `parents` (the
/// places of the parents' things, columns `id`, `symbol`, `thing`,
/// `object_id`, `dfs_enter`, `dfs_exit`) that hold some visible instance of
/// a thing of `children`; or the rows of `children` (the columns of a
/// compiled step's row, each with its thing in the child's sense) of whose
/// thing some visible instance lies in one of them.  The relations the
/// answer reads, then the answer.  The caller keys the parents by their
/// thing.  `by_symbol`: the children's statement says `symbol`, so a
/// child's thing is its symbol, every instance of it.
///
/// - Parents: every instance of the children's things
///   ([`instances_of_things`]: the row itself, every place of a container;
///   marked, every instance of the symbol, [`instances_of_symbols`]), then
///   the places around one of them ([`held_test`]).
/// - Children: unmarked, the instances of their things held in a place
///   ([`held_by_test`]), and the children of those things; marked, per
///   distinct child symbol, whether one of its instances lies in a place
///   ([`symbols_held_test`], stopping at the first), and the children of
///   those symbols.
///
/// Both read whole, as a compiled core's test against a statement read
/// whole does: the ask is bounded by the rows it is asked about, and only a
/// marked child brings all its symbol's instances (`init_module`: 9,714).
pub(crate) fn ask_answer(
    want: AskSide,
    parents: &RelationName,
    children: &RelationName,
    by_symbol: bool,
    vis: &EphVisibility,
) -> (Vec<Relation>, String) {
    match (want, by_symbol) {
        (AskSide::Parents, _) => {
            let instances = Relation::new(
                "ask_instances",
                if by_symbol {
                    instances_of_symbols(children, vis)
                } else {
                    instances_of_things(children, false, vis)
                },
            );
            let held = Relation::new("ask_held", held_test(parents, instances.name()));
            let sql = format!("SELECT DISTINCT h.id FROM {} h", held.name());
            (vec![instances, held], sql)
        }
        (AskSide::Children, true) => {
            let held = Relation::new("ask_held", symbols_held_test(children, parents, vis));
            let sql = format!(
                "SELECT DISTINCT t.id FROM {children} t WHERE t.symbol IN \
                 (SELECT symbol FROM {})",
                held.name()
            );
            (vec![held], sql)
        }
        (AskSide::Children, false) => {
            let instances =
                Relation::new("ask_instances", instances_of_things(children, false, vis));
            let held = Relation::new("ask_held", held_by_test(instances.name(), parents));
            let sql = format!(
                "SELECT DISTINCT t.id FROM {children} t WHERE (t.symbol, t.thing) IN \
                 (SELECT symbol, thing FROM {})",
                held.name()
            );
            (vec![instances, held], sql)
        }
    }
}

/// The page of `Index::find_symbol_contained`: the instances inside the
/// instances of one symbol (`$1`), strictly after the cursor `($3, $4)`, at
/// most `$5`, under the visible layers `$2`, the objects at the visible
/// roots `$6`; the streaming shape of the reference page.
pub(crate) fn contained_page_sql() -> String {
    format!(
        "SELECT page.parent_instance_id, page.child_instance_id, \
                page.child_symbol, cs.name AS child_symbol_name, \
                page.object_id, o.filesystem_path AS path, \
                o.project_id::text AS project_id, page.offset_range \
         FROM ( \
           SELECT from_inst.id AS parent_instance_id, ci.id AS child_instance_id, \
                  ci.symbol AS child_symbol, ci.object_id, ci.offset_range \
           FROM ( \
             SELECT si.id, si.object_id, si.offset_range, si.dfs_enter, si.dfs_exit \
             FROM index.symbol_instances si \
             WHERE si.symbol = $1 AND si.layer = ANY($2) AND si.id >= $3 \
             ORDER BY si.id \
           ) from_inst \
           CROSS JOIN LATERAL ( \
             SELECT ci.id, ci.symbol, ci.object_id, ci.offset_range, ci.dfs_enter \
             FROM index.symbol_instances ci \
             JOIN index.symbols cs ON ci.symbol = cs.id \
             WHERE ci.object_id = from_inst.object_id \
               AND {held} \
               AND ci.layer = ANY($2) AND cs.layer = ANY($2) \
               AND (from_inst.id > $3 OR ci.id > $4) \
             ORDER BY ci.id \
           ) ci \
           ORDER BY from_inst.id, ci.id \
           LIMIT $5 \
         ) page \
         JOIN index.symbols cs ON cs.id = page.child_symbol AND cs.layer = ANY($2) \
         JOIN index.objects o ON o.id = page.object_id AND o.layer = ANY($6) \
         ORDER BY page.parent_instance_id, page.child_instance_id",
        held = contains("from_inst", "ci"),
    )
}

/// The page of `Index::list_symbol_instances_under`: the instances of one
/// symbol (`$1`) inside an instance of another (`$3`), and the symbol's
/// comments (instance type `$9`) wherever they are, strictly after the
/// display cursor `($4, $5, $6)`, at most `$7`, under the visible layers
/// `$2`, the objects at the visible roots `$8`.
///
/// A node lists the instances its statements kept and the comments of its
/// symbol (unit BC): a node the skeleton placed in a container's context
/// counts its symbol's comments that no container holds, and its page lists
/// them, under each parent.
pub(crate) fn instances_under_page_sql() -> String {
    format!(
        "SELECT si.id AS instance_id, si.instance_type, si.object_id, \
                o.filesystem_path AS path, o.project_id::text AS project_id, \
                si.offset_range \
         FROM index.symbol_instances si \
         JOIN index.objects o ON o.id = si.object_id AND o.layer = ANY($8) \
         WHERE si.symbol = $1 AND si.layer = ANY($2) \
           AND (si.object_id, lower(si.offset_range), si.id) > ($4, $5, $6) \
           AND (si.instance_type = $9 OR EXISTS ( \
             SELECT 1 FROM index.symbol_instances pi \
             WHERE pi.symbol = $3 AND pi.layer = ANY($2) \
               AND pi.object_id = si.object_id \
               AND {held} \
           )) \
         ORDER BY si.object_id, lower(si.offset_range), si.id \
         LIMIT $7",
        held = contains("pi", "si"),
    )
}

/// The capped count of `Index::count_symbol_contained`: the instances
/// inside the instances of one symbol (`$1`), at most `$3`, under the
/// visible layers `$2`; the shape of [`contained_page_sql`].
pub(crate) fn contained_count_sql() -> String {
    format!(
        "SELECT count(*) AS n FROM ( \
           SELECT 1 \
           FROM ( \
             SELECT si.id, si.object_id, si.offset_range, si.dfs_enter, si.dfs_exit \
             FROM index.symbol_instances si \
             WHERE si.symbol = $1 AND si.layer = ANY($2) \
             ORDER BY si.id \
           ) from_inst \
           CROSS JOIN LATERAL ( \
             SELECT ci.id FROM index.symbol_instances ci \
             JOIN index.symbols cs ON ci.symbol = cs.id \
             WHERE ci.object_id = from_inst.object_id \
               AND {held} \
               AND ci.layer = ANY($2) AND cs.layer = ANY($2) \
             ORDER BY ci.id \
           ) ci \
           LIMIT $3 \
         ) c",
        held = contains("from_inst", "ci"),
    )
}

/// THE VARIANTS OF CONTAINMENT AGREE.  On the fixture of
/// [`super::agreement`], for each set of instances, every variant answers
/// the pairs (container, contained) it is about, projected to what they have
/// in common, and the same set: the has-children read of every visible
/// instance is the reference, and each variant is compared with it where
/// their domains overlap.
#[cfg(test)]
mod agreement {
    use super::super::agreement::{database, extents, iids, set, with, Fixture};
    use super::super::relation::With;
    use super::*;
    use crate::db_diesel::selection::EphContext;
    use diesel::sql_types::BigInt;
    use std::collections::{BTreeMap, BTreeSet};

    /// One function, one with duplicates and an unrelated instance, two
    /// ephemeral instances, a function holding another, a file, a header's
    /// directory and file and a struct, none.
    fn seeds() -> Vec<Vec<i64>> {
        vec![
            vec![620],
            vec![41, 620, 620],
            vec![-620, -41],
            vec![610],
            vec![600],
            vec![10, 510, 500],
            vec![],
        ]
    }

    type HasChildren = Vec<(Symbol, SymbolInstance, Symbol, SymbolInstance, Object)>;
    type HasParents = Vec<(Symbol, SymbolInstance, Symbol, SymbolInstance)>;

    fn pairs_of_children(rows: &HasChildren) -> BTreeSet<(i64, i64)> {
        rows.iter().map(|(_, c, _, x, _)| (c.id, x.id)).collect()
    }

    #[tokio::test(flavor = "current_thread")]
    async fn every_variant_of_containment_agrees() -> anyhow::Result<()> {
        let docker = testcontainers::clients::Cli::default();
        let (_node, url) = database(&docker).await?;
        let f = Fixture::load(&url).await?;
        let mut compared = 0;
        for (context, eph) in f.contexts() {
            let instances = f.instances(eph).await;
            let symbol_of: BTreeMap<i64, i64> = instances.iter().copied().collect();
            let all: Vec<i64> = instances.iter().map(|(id, _)| *id).collect();
            let vis = EphVisibility::combined(eph);

            // The reference: what every visible instance contains.
            let pairs = pairs_of_children(
                &f.rows(build_has_children_query(
                    &InstanceSet::Ids(iids(&all)),
                    &vis,
                ))
                .await,
            );
            assert!(pairs.len() > 20, "the fixture nests: {pairs:?}");
            let has_parents: HasParents = f
                .rows(containers_of(iids(&all), ReadLimit::UNLIMITED, &vis))
                .await;
            let parents_pairs: BTreeSet<(i64, i64)> = has_parents
                .iter()
                .map(|(_, x, _, c)| (c.id, x.id))
                .collect();
            assert_eq!(parents_pairs, pairs, "has-parents of everything, {context}");
            compared += 1;
            // The places of containers (type `Containment`): one thing per
            // container, its symbol (`DECISIONS.md` §4h).
            let places: BTreeSet<i64> = has_parents
                .iter()
                .flat_map(|(_, x, _, c)| [x, c])
                .filter(|i| i.instance_type == crate::symbols::InstanceType::Containment as i32)
                .map(|i| i.id)
                .collect();

            for seed in seeds() {
                let at = format!("{context}, {seed:?}");
                compared += agree(&f, eph, &seed, &all, &symbol_of, &places, &pairs, &at).await;
            }
            compared += pages_agree(&f, eph, &symbol_of, &pairs, context).await;
        }
        assert!(compared > 100, "the test compared too little: {compared}");
        Ok(())
    }

    async fn agree(
        f: &Fixture,
        eph: &EphContext,
        seed: &[i64],
        all: &[i64],
        symbol_of: &BTreeMap<i64, i64>,
        places: &BTreeSet<i64>,
        pairs: &BTreeSet<(i64, i64)>,
        at: &str,
    ) -> usize {
        let vis = EphVisibility::combined(eph);
        let seed_set = InstanceSet::Ids(iids(seed));
        let seed_ids = set(seed.iter().copied());
        let held_by_seed: BTreeSet<(i64, i64)> = pairs
            .iter()
            .copied()
            .filter(|(c, _)| seed_ids.contains(c))
            .collect();
        let holding_seed: BTreeSet<(i64, i64)> = pairs
            .iter()
            .copied()
            .filter(|(_, x)| seed_ids.contains(x))
            .collect();
        let mut compared = 0;

        // The has-children read, ids bound and the source as a step.
        let bound: HasChildren = f.rows(build_has_children_query(&seed_set, &vis)).await;
        assert_eq!(
            pairs_of_children(&bound),
            held_by_seed,
            "has-children by ids, {at}"
        );
        let candidates = has_children_candidates(iids(seed), &vis);
        let source = InstanceSet::Of(candidates.name().clone());
        let stepped: HasChildren = f
            .rows(With::new(
                vec![candidates],
                build_has_children_query(&source, &vis),
            ))
            .await;
        assert_eq!(
            pairs_of_children(&stepped),
            held_by_seed,
            "has-children by step, {at}"
        );

        // The has-parents read.
        let up: HasParents = f
            .rows(containers_of(iids(seed), ReadLimit::UNLIMITED, &vis))
            .await;
        let up: BTreeSet<(i64, i64)> = up.iter().map(|(_, x, _, c)| (c.id, x.id)).collect();
        assert_eq!(up, holding_seed, "has-parents, {at}");
        compared += 3;

        // The containment walks.
        for seed_container in [true, false] {
            let role: Vec<(i64, i64)> = f
                .rows(with::<(BigInt, BigInt)>(
                    vec![Relation::new(
                        "role",
                        has_role_cte_body(&seed_set, seed_container, &vis),
                    )],
                    "SELECT symbol, id FROM role",
                ))
                .await;
            let expected = if seed_container {
                set(held_by_seed.iter().map(|p| p.1))
            } else {
                set(holding_seed.iter().map(|p| p.0))
            };
            assert_eq!(
                set(role.iter().map(|r| r.1)),
                expected,
                "role {seed_container}, {at}"
            );
            assert!(role.iter().all(|(s, id)| symbol_of.get(id) == Some(s)));
            compared += 1;

            // A compiled core's walk from the rows of a step: the role's
            // pairs, the step's side kept.
            let rows = extents("rows", &seed_set, &vis);
            let walk = Relation::new(
                "walk",
                has_pairs_from_rows(rows.name(), seed_container, false, &vis),
            );
            let paired: Vec<(i64, i64, i64)> = f
                .rows(with::<(BigInt, BigInt, BigInt)>(
                    vec![rows, walk],
                    "SELECT near, symbol, id FROM walk",
                ))
                .await;
            assert!(paired.iter().all(|(_, s, id)| symbol_of.get(id) == Some(s)));
            let pairs: BTreeSet<(i64, i64)> = paired
                .iter()
                .map(|(near, _, id)| {
                    if seed_container {
                        (*near, *id)
                    } else {
                        (*id, *near)
                    }
                })
                .collect();
            let expected = if seed_container {
                held_by_seed.clone()
            } else {
                holding_seed.clone()
            };
            assert_eq!(pairs, expected, "paired walk {seed_container}, {at}");
            compared += 1;
        }

        // The tests along containment (unit U3): parents around the
        // seed's extents, and the symbols of children of which some
        // instance lies in the seed's extents.
        for candidates in [all.to_vec(), vec![610, 620, -620, 600, 40, 20]] {
            let candidate_ids = set(candidates.iter().copied());
            let cands = extents("cands", &InstanceSet::Ids(iids(&candidates)), &vis);
            let ext = extents("ext", &seed_set, &vis);
            let held = Relation::new("held", held_test(cands.name(), ext.name()));
            let tested: Vec<i64> = f
                .rows(with::<BigInt>(
                    vec![cands, ext, held],
                    "SELECT id FROM held",
                ))
                .await;
            let expected: BTreeSet<i64> = set(holding_seed.iter().map(|p| p.0))
                .intersection(&candidate_ids)
                .copied()
                .collect();
            assert_eq!(set(tested), expected, "test of parents, {at}");
            compared += 1;

            let cands = extents("cands", &InstanceSet::Ids(iids(&candidates)), &vis);
            let ext = extents("ext", &seed_set, &vis);
            let held = Relation::new("held", symbols_held_test(cands.name(), ext.name(), &vis));
            let tested: Vec<i64> = f
                .rows(with::<BigInt>(
                    vec![cands, ext, held],
                    "SELECT symbol FROM held",
                ))
                .await;
            let candidate_symbols: BTreeSet<i64> = candidates
                .iter()
                .filter_map(|c| symbol_of.get(c).copied())
                .collect();
            let expected: BTreeSet<i64> = held_by_seed
                .iter()
                .filter_map(|p| symbol_of.get(&p.1).copied())
                .filter(|s| candidate_symbols.contains(s))
                .collect();
            assert_eq!(set(tested), expected, "test of children by symbol, {at}");
            compared += 1;
        }

        // Every visible instance of the seed's symbols (unit U3).
        let ext = extents("ext", &seed_set, &vis);
        let of = Relation::new("of", instances_of_symbols(ext.name(), &vis));
        let got: Vec<i64> = f
            .rows(with::<BigInt>(vec![ext, of], "SELECT id FROM of"))
            .await;
        let seed_symbols: BTreeSet<i64> = seed
            .iter()
            .filter_map(|c| symbol_of.get(c).copied())
            .collect();
        let expected: BTreeSet<i64> = all
            .iter()
            .copied()
            .filter(|i| symbol_of.get(i).is_some_and(|s| seed_symbols.contains(s)))
            .collect();
        assert_eq!(set(got), expected, "instances of the seed's symbols, {at}");
        compared += 1;

        // The ask: the seed as the children, against every parent and a few;
        // the children marked (`symbol`: by the child's SYMBOL) and not (by
        // its THING: the instance itself, every place of a container; unit
        // M2).
        let thing = |x: i64, by_symbol: bool| -> (i64, i64) {
            let symbol = symbol_of.get(&x).copied().unwrap_or(0);
            if by_symbol || places.contains(&x) {
                (symbol, 0)
            } else {
                (symbol, x)
            }
        };
        for parents in [all.to_vec(), vec![600, 610, 510]] {
            let parent_ids = set(parents.iter().copied());
            for by_symbol in [true, false] {
                // (parent, held instance of a seed thing).
                let seed_things: BTreeSet<(i64, i64)> = seed
                    .iter()
                    .filter(|c| symbol_of.contains_key(c))
                    .map(|&c| thing(c, by_symbol))
                    .collect();
                let between: Vec<(i64, i64)> = pairs
                    .iter()
                    .copied()
                    .filter(|&(p, x)| {
                        parent_ids.contains(&p) && seed_things.contains(&thing(x, by_symbol))
                    })
                    .collect();
                for want in [AskSide::Parents, AskSide::Children] {
                    let parents_rel =
                        extents("ask_parents", &InstanceSet::Ids(iids(&parents)), &vis);
                    let children_rel = extents("ask_children", &seed_set, &vis);
                    let (steps, answer) = ask_answer(
                        want,
                        parents_rel.name(),
                        children_rel.name(),
                        by_symbol,
                        &vis,
                    );
                    let mut relations = vec![parents_rel, children_rel];
                    relations.extend(steps);
                    let asked: Vec<i64> = f.rows(with::<BigInt>(relations, &answer)).await;
                    let expected = match want {
                        AskSide::Parents => set(between.iter().map(|p| p.0)),
                        AskSide::Children => {
                            let held: BTreeSet<(i64, i64)> =
                                between.iter().map(|&(_, x)| thing(x, by_symbol)).collect();
                            set(seed.iter().copied().filter(|&c| {
                                symbol_of.contains_key(&c) && held.contains(&thing(c, by_symbol))
                            }))
                        }
                    };
                    assert_eq!(
                        set(asked),
                        expected,
                        "ask {want:?}, by symbol {by_symbol}, {at}"
                    );
                    compared += 1;
                }
            }
        }

        // The containment edges of the seed alone, and of the seed and what
        // it holds (unit U5): a shown row and every visible instance of a
        // shown symbol that it holds, shown or not; through the engine's
        // read and on each side forced.
        for ids in [
            seed.to_vec(),
            seed_ids
                .iter()
                .copied()
                .chain(held_by_seed.iter().map(|p| p.1))
                .collect::<Vec<i64>>(),
        ] {
            let shown_symbols: BTreeSet<i64> = ids
                .iter()
                .filter_map(|i| symbol_of.get(i).copied())
                .collect();
            let id_set = set(ids.iter().copied());
            let expected: BTreeSet<(i64, i64)> = pairs
                .iter()
                .copied()
                .filter(|(c, x)| {
                    id_set.contains(c)
                        && symbol_of.get(x).is_some_and(|s| shown_symbols.contains(s))
                })
                .collect();
            let edges = f
                .index
                .find_has_edges_between(&iids(&ids), eph)
                .await
                .unwrap();
            assert!(edges.iter().all(|e| symbol_of.get(&e.child_instance)
                == Some(&e.child_symbol)
                && symbol_of.get(&e.parent_instance) == Some(&e.parent_symbol)));
            let found = edges
                .iter()
                .map(|e| (e.parent_instance, e.child_instance))
                .collect::<BTreeSet<_>>();
            assert_eq!(found, expected, "containment edges of {ids:?}, {at}");
            compared += 1;
            for side in [HeldSide::EXTENTS, HeldSide::SYMBOLS] {
                let rows: Vec<crate::db_diesel::read::ContainmentEdge> = f
                    .rows(With::new(
                        has_edges_relations(iids(&ids), &vis, side),
                        HasEdgesBetween,
                    ))
                    .await;
                let found = rows
                    .iter()
                    .map(|e| (e.parent_instance, e.child_instance))
                    .collect::<BTreeSet<_>>();
                assert_eq!(
                    found, expected,
                    "containment edges of {ids:?}, {side:?}, {at}"
                );
                compared += 1;
            }
        }
        compared
    }

    /// The fetch-more reads of one symbol against the reference.
    async fn pages_agree(
        f: &Fixture,
        eph: &EphContext,
        symbol_of: &BTreeMap<i64, i64>,
        pairs: &BTreeSet<(i64, i64)>,
        context: &str,
    ) -> usize {
        let mut compared = 0;
        let symbols = set(symbol_of.values().copied());
        for symbol in &symbols {
            let held: BTreeSet<(i64, i64)> = pairs
                .iter()
                .copied()
                .filter(|(c, _)| symbol_of.get(c) == Some(symbol))
                .collect();
            let (page, more) = f
                .index
                .find_symbol_contained(*symbol, None, 1000, eph)
                .await
                .unwrap();
            assert!(!more);
            let found = set_of_pairs(
                page.iter()
                    .map(|r| (r.parent_instance_id, r.child_instance_id)),
            );
            assert_eq!(found, held, "contained page of {symbol}, {context}");
            let (count, capped) = f
                .index
                .count_symbol_contained(*symbol, 1000, eph)
                .await
                .unwrap();
            assert_eq!(
                (count, capped),
                (held.len(), false),
                "count of {symbol}, {context}"
            );
            compared += 2;
        }
        for (symbol, parent) in [(4, 51), (62, 61), (62, 60), (2, 1), (3, 60), (61, 4)] {
            let (page, more) = f
                .index
                .list_symbol_instances_under(symbol, parent, None, 1000, eph)
                .await
                .unwrap();
            assert!(!more);
            let expected = set(pairs
                .iter()
                .filter(|(c, x)| {
                    symbol_of.get(x) == Some(&symbol) && symbol_of.get(c) == Some(&parent)
                })
                .map(|p| p.1));
            assert_eq!(
                set(page.iter().map(|r| r.instance_id)),
                expected,
                "instances of {symbol} under {parent}, {context}"
            );
            compared += 1;
        }
        compared
    }

    fn set_of_pairs<I: IntoIterator<Item = (i64, i64)>>(pairs: I) -> BTreeSet<(i64, i64)> {
        pairs.into_iter().collect()
    }
}

/// THE CONTAINERS OF GIVEN IDS ARE READ ROW BY ROW (unit Q1): the shape of
/// the statement, and its rows against the statement it replaced.
#[cfg(test)]
mod row_by_row {
    use super::super::agreement::{database, iids, Fixture};
    use super::super::mixins::{HasParentsBoolExpr, OwnedSql, CONTAINER_SYMBOL_ALIAS};
    use super::*;
    use crate::db_diesel::selection::EphContext;
    use crate::db_diesel::{ReadLimit, Traversal, TraversalMode};
    use crate::symbols::SymbolType;
    use diesel::query_builder::QueryFragment;
    use diesel::sql_types::Bool;
    use std::collections::BTreeSet;

    type HasParents = Vec<(Symbol, SymbolInstance, Symbol, SymbolInstance)>;

    /// The tests a read of containers can carry, by name, under `vis`: none,
    /// the listing in each mode and its complement (`Traversal`), a type
    /// test with the listing (the optional statement `file { … }`), a name
    /// test and its negation, an `or` of two.
    fn tests(vis: &EphVisibility) -> Vec<(&'static str, Vec<HasParentsBoolExpr>)> {
        use crate::schema_diesel::symbols;
        let traversal = |t: Traversal| t.compose_has_parents(vis).into_iter().collect::<Vec<_>>();
        let of_type = |t: SymbolType| -> HasParentsBoolExpr {
            Box::new(
                CONTAINER_SYMBOL_ALIAS
                    .field(symbols::symbol_type)
                    .eq(t as i32),
            )
        };
        let named = |n: &str| -> HasParentsBoolExpr {
            Box::new(
                CONTAINER_SYMBOL_ALIAS
                    .field(symbols::leaf_name)
                    .eq(n.to_string()),
            )
        };
        let mut file_unfolded =
            traversal(Traversal::default().innermost_only(TraversalMode::Unfolded));
        file_unfolded.push(of_type(SymbolType::File));
        let mut folded_function = traversal(Traversal::default().folded_only());
        folded_function.push(of_type(SymbolType::Function));
        vec![
            ("none", vec![]),
            (
                "listed",
                traversal(Traversal::default().innermost_only(TraversalMode::Unfolded)),
            ),
            (
                "listed nested",
                traversal(Traversal::default().innermost_only(TraversalMode::Nested)),
            ),
            ("complement", traversal(Traversal::default().folded_only())),
            ("listed file", file_unfolded),
            ("complement function", folded_function),
            ("named", vec![named("ops")]),
            (
                "not named",
                vec![Box::new(OwnedSql::<Bool>::new(
                    "NOT (container_symbols.leaf_name = 'ops')".into(),
                ))],
            ),
            (
                "named or file",
                vec![Box::new(
                    named("caller").or(CONTAINER_SYMBOL_ALIAS
                        .field(symbols::symbol_type)
                        .eq(SymbolType::File as i32)),
                )],
            ),
        ]
    }

    /// The read of the containers of `ids` under `vis`, with `tests` and,
    /// when there is one, the containers held to `within`, at most `limit`
    /// rows.
    fn containers(
        ids: &[i64],
        limit: i64,
        within: Option<&[i64]>,
        tests: Vec<HasParentsBoolExpr>,
        vis: &EphVisibility,
    ) -> impl diesel_async::methods::LoadQuery<
        'static,
        diesel_async::AsyncPgConnection,
        (Symbol, SymbolInstance, Symbol, SymbolInstance),
    > + QueryFragment<Pg>
           + 'static {
        let mut q = containers_of(iids(ids), ReadLimit::rows(limit), vis);
        for test in tests {
            q = q.filter(test);
        }
        if let Some(within) = within {
            q = q.filter(InstanceSet::Ids(iids(within)).holds("container_instances.id"));
        }
        q
    }

    /// The statement the read used to be (up to unit Q1): one join of the
    /// given instances, their containers and the symbols of both, with
    /// `symbol_types` on both sides; kept to compare rows with.
    fn joined(
        ids: &[i64],
        limit: i64,
        within: Option<&[i64]>,
        tests: Vec<HasParentsBoolExpr>,
        vis: &EphVisibility,
    ) -> impl diesel_async::methods::LoadQuery<
        'static,
        diesel_async::AsyncPgConnection,
        (Symbol, SymbolInstance, Symbol, SymbolInstance),
    > + 'static {
        use super::super::mixins::{CONTAINER_INSTANCE_ALIAS, CONTAINER_TYPE_ALIAS};
        use crate::schema_diesel::*;
        let container_instance = CONTAINER_INSTANCE_ALIAS;
        let container_symbol = CONTAINER_SYMBOL_ALIAS;
        let container_type = CONTAINER_TYPE_ALIAS;
        let mut q = symbol_instances::dsl::symbol_instances
            .inner_join(
                symbols::dsl::symbols.on(symbol_instances::dsl::symbol.eq(symbols::dsl::id)),
            )
            .inner_join(
                symbol_types::dsl::symbol_types
                    .on(symbols::dsl::symbol_type.eq(symbol_types::dsl::id)),
            )
            .filter(symbol_instances::dsl::id.eq_any(iids(ids)))
            .inner_join(
                container_instance.on(container_instance
                    .field(symbol_instances::dsl::object_id)
                    .eq(symbol_instances::dsl::object_id)),
            )
            .inner_join(
                container_symbol.on(container_symbol
                    .field(symbols::dsl::id)
                    .eq(container_instance.field(symbol_instances::dsl::symbol))),
            )
            .inner_join(
                container_type.on(container_type
                    .field(symbol_types::dsl::id)
                    .eq(container_symbol.field(symbols::dsl::symbol_type))),
            )
            .filter(diesel::dsl::sql::<Bool>(&contains(
                "container_instances",
                "symbol_instances",
            )))
            .filter(vis.pred("symbols.layer"))
            .filter(vis.pred("symbol_instances.layer"))
            .filter(vis.pred("container_symbols.layer"))
            .filter(vis.pred("container_instances.layer"))
            .select((
                Symbol::as_select(),
                SymbolInstance::as_select(),
                container_symbol.fields(crate::schema_diesel::symbols::all_columns),
                container_instance.fields(crate::schema_diesel::symbol_instances::all_columns),
            ))
            .into_boxed::<Pg>();
        for test in tests {
            q = q.filter(test);
        }
        if let Some(within) = within {
            q = q.filter(InstanceSet::Ids(iids(within)).holds("container_instances.id"));
        }
        q.limit(limit)
    }

    /// The top-level items of a bind list as `debug_query` prints it
    /// (`[[1, 2], [3], 1001]`), as text.
    fn binds(rendered: &str) -> Vec<String> {
        let list = rendered
            .rsplit_once("-- binds: ")
            .map(|(_, b)| b.trim())
            .unwrap_or_else(|| panic!("no binds in {rendered}"));
        let inner = &list[1..list.len() - 1];
        let mut items = Vec::new();
        let (mut depth, mut start) = (0usize, 0usize);
        for (i, c) in inner.char_indices() {
            match c {
                '[' => depth += 1,
                ']' => depth -= 1,
                ',' if depth == 0 => {
                    items.push(inner[start..i].trim().to_string());
                    start = i + 1;
                }
                _ => {}
            }
        }
        items.push(inner[start..].trim().to_string());
        items
    }

    /// The `$n` after the last `LIMIT ` in `text`, as an index into the binds.
    fn limit_bind(text: &str) -> usize {
        let (_, after) = text
            .rsplit_once("LIMIT $")
            .unwrap_or_else(|| panic!("no bound LIMIT at the end of {text}"));
        let n: String = after.chars().take_while(char::is_ascii_digit).collect();
        assert_eq!(after, n, "the LIMIT is the last thing in {text}");
        n.parse::<usize>().unwrap() - 1
    }

    /// The statement drives from the given ids, reads each one's containers
    /// in a `CROSS JOIN LATERAL ( … LIMIT … )`, and joins nothing at its own
    /// level, so the planner has no join to turn around there; the limit of
    /// each row is the read's.
    fn assert_row_by_row(rendered: &str, at: &str) {
        let (sql, _) = rendered.rsplit_once(" -- binds: ").unwrap();
        let head = "SELECT containers.* FROM index.symbol_instances CROSS JOIN LATERAL (SELECT ";
        assert!(
            sql.starts_with(head),
            "not driven from the given ids, {at}:\n{sql}"
        );
        let open = head.len() - "SELECT ".len() - 1;
        let mut depth = 0usize;
        let close = sql[open..]
            .char_indices()
            .find_map(|(i, c)| {
                match c {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(open + i);
                        }
                    }
                    _ => {}
                }
                None
            })
            .unwrap_or_else(|| panic!("the lateral is not closed, {at}:\n{sql}"));
        let body = &sql[open + 1..close];
        let rest = &sql[close + 1..];
        let outer = format!("{}{rest}", &sql[..open]);
        assert!(
            rest.starts_with(" AS containers WHERE symbol_instances.id = ANY($"),
            "the given rows are the ids bound, {at}:\n{sql}"
        );
        assert_eq!(
            outer.matches("JOIN").count(),
            1,
            "the read's own level joins nothing but the lateral, {at}:\n{sql}"
        );
        assert!(!sql.contains("ORDER BY"), "no order, {at}:\n{sql}");
        assert!(!sql.contains("symbol_types"), "no type table, {at}:\n{sql}");
        assert!(
            body.contains("container_instances.object_id = symbol_instances.object_id"),
            "each row's containers are read from the row, {at}:\n{sql}"
        );
        let binds = binds(rendered);
        let (per_row, read) = (limit_bind(body), limit_bind(rest));
        assert_eq!(
            binds[per_row], binds[read],
            "a row reads at most the read's limit, {at}:\n{rendered}"
        );
    }

    /// A context of one root layer, and of the same with an ephemeral layer
    /// on it.
    fn contexts() -> [(&'static str, EphContext); 2] {
        let roots = EphContext::rooted(vec![crate::db_diesel::RootLayer {
            project_id: 1,
            id: 1000001,
            name: "p".to_string(),
            hash: vec![0x42; 32],
        }]);
        let mut chained = roots.clone();
        chained.push_materialisation(&[(1000001, -7)]);
        [("roots", roots), ("chained", chained)]
    }

    /// Every instantiation of a read under `eph`: the persistent half, each
    /// arm of the ephemeral half, the Combined read.
    fn halves(eph: &EphContext) -> Vec<(String, Box<dyn Fn() -> EphVisibility + '_>)> {
        let mut halves: Vec<(String, Box<dyn Fn() -> EphVisibility + '_>)> = vec![
            (
                "persistent".into(),
                Box::new(|| EphVisibility::root_only(eph)),
            ),
            ("combined".into(), Box::new(|| EphVisibility::combined(eph))),
        ];
        if eph.has_chain() {
            for d in 0..4 {
                halves.push((
                    format!("arm {d}"),
                    Box::new(move || EphVisibility::arm(eph, d)),
                ));
            }
        }
        halves
    }

    #[test]
    fn the_containers_of_given_ids_are_read_row_by_row() {
        for (context, eph) in contexts() {
            for (half, vis) in halves(&eph) {
                let names: Vec<&str> = tests(&vis()).into_iter().map(|(n, _)| n).collect();
                for (k, name) in names.into_iter().enumerate() {
                    for within in [None, Some(&[600, 610][..])] {
                        let at = format!("{context}, {half}, {name}, within {within:?}");
                        let vis = vis();
                        let tests = tests(&vis).swap_remove(k).1;
                        let q = containers(&[620, 20], 1001, within, tests, &vis);
                        let rendered = diesel::debug_query::<Pg, _>(&q).to_string();
                        assert_row_by_row(&rendered, &at);
                    }
                }
            }
        }
    }

    /// The ids the rows test reads the containers of, by what they show.
    fn seeds(everything: &[i64]) -> Vec<(&'static str, Vec<i64>)> {
        vec![
            ("no container (the directory)", vec![500]),
            (
                "nested (slot in ops in the file in the directory)",
                vec![20],
            ),
            ("a function in a function in a file", vec![620]),
            ("in the ephemeral layer", vec![-620, -41]),
            ("in an ephemeral symbol's instance", vec![660]),
            ("in a folded symbol's instance", vec![680]),
            (
                "repeated, and one that is no instance",
                vec![620, 620, 41, 999_999],
            ),
            ("every instance", everything.to_vec()),
            ("none", vec![]),
        ]
    }

    /// The pairs `(given, container)` of some rows, sorted, repeats kept.
    fn pairs(rows: &HasParents) -> Vec<(i64, i64)> {
        let mut pairs: Vec<(i64, i64)> = rows.iter().map(|(_, x, _, c)| (x.id, c.id)).collect();
        pairs.sort();
        pairs
    }

    /// The rows of the read are the rows of the joined statement it
    /// replaced: for every seed, every test, with and without `within`, in
    /// every half of both contexts; and where the read limit is reached,
    /// both are cut, to rows of the whole answer.
    #[tokio::test(flavor = "current_thread")]
    async fn the_containers_read_row_by_row_are_the_joined_reads_rows() -> anyhow::Result<()> {
        let docker = testcontainers::clients::Cli::default();
        let (_node, url) = database(&docker).await?;
        let f = Fixture::load(&url).await?;
        {
            use diesel::connection::SimpleConnection;
            use diesel::Connection;
            diesel::pg::PgConnection::establish(&url)?
                .batch_execute(&super::super::partition::single_member_rows())?;
        }
        let (mut compared, mut cut, mut nonempty) = (0, 0, 0);
        for (context, eph) in f.contexts() {
            let everything: Vec<i64> = f.instances(eph).await.iter().map(|(id, _)| *id).collect();
            for (seed_name, seed) in seeds(&everything) {
                for (half, vis) in halves(eph) {
                    let names: Vec<&str> = tests(&vis()).into_iter().map(|(n, _)| n).collect();
                    for (k, name) in names.into_iter().enumerate() {
                        for within in [None, Some(&[600, 610, 510, 10, 630, 670][..])] {
                            let at = format!(
                                "{context}, {seed_name}, {half}, {name}, within {within:?}"
                            );
                            let read = |limit: i64| {
                                let vis = vis();
                                let tests = tests(&vis).swap_remove(k).1;
                                containers(&seed, limit, within, tests, &vis)
                            };
                            let old = |limit: i64| {
                                let vis = vis();
                                let tests = tests(&vis).swap_remove(k).1;
                                joined(&seed, limit, within, tests, &vis)
                            };
                            let whole = pairs(&f.rows(old(100_000)).await);
                            let new = pairs(&f.rows(read(100_000)).await);
                            assert_eq!(new, whole, "the rows, {at}");
                            compared += 1;
                            nonempty += usize::from(!whole.is_empty());
                            if whole.len() > 2 {
                                // The read limit reached: both cut, to rows
                                // of the whole answer, each once.
                                let whole: BTreeSet<(i64, i64)> = whole.into_iter().collect();
                                for (which, rows) in [
                                    ("new", pairs(&f.rows(read(2)).await)),
                                    ("old", pairs(&f.rows(old(2)).await)),
                                ] {
                                    assert_eq!(rows.len(), 2, "{which} is cut at its limit, {at}");
                                    let distinct: BTreeSet<(i64, i64)> =
                                        rows.iter().copied().collect();
                                    assert_eq!(distinct.len(), 2, "{which}, each once, {at}");
                                    assert!(
                                        distinct.is_subset(&whole),
                                        "{which} cut to rows of the answer, {at}: {rows:?}"
                                    );
                                }
                                cut += 1;
                            }
                        }
                    }
                }
            }
            // The answers the seeds are named for, read whole.
            let vis = EphVisibility::combined(eph);
            let some = |ids: &[i64]| containers(ids, 100_000, None, vec![], &vis);
            assert_eq!(pairs(&f.rows(some(&[500])).await), vec![], "{context}");
            assert_eq!(
                pairs(&f.rows(some(&[20])).await),
                vec![(20, 10), (20, 500), (20, 510)],
                "{context}"
            );
        }
        assert!(compared > 1000, "the test compared too little: {compared}");
        assert!(nonempty > 300, "too few reads found containers: {nonempty}");
        assert!(cut > 100, "too few reads reached their limit: {cut}");
        Ok(())
    }
}
