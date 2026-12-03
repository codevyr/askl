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
//! | [`build_has_parents_query`] | the has-parents family (`select_has_parents`) and the derive of containers (`find_parent_instance_ids`) | ids bound plainly; no measured reason recorded |
//! | [`build_has_children_query`] | the has-children family, the derive of contained instances, the containment edges among an answer (`find_has_edges_between`) | its source is ids or the rows of [`has_children_candidates`] (below) |
//! | [`has_children_candidates`] | the source of a has-children read as a step of its own | MATERIALIZED, so the planner sees the source's row count: the worst `select_has_children` call ~42 ms to ~20 ms (see below) |
//! | [`has_role_cte_body`] | the probe's `HasChildrenOf` / `HasParentsOf` roles and its walk from a neighbour along containment | only inside a materialised relation: as an IN-subquery the planner mis-drives it (`perf/PROBE_BASELINE.md`, S6/S7; 10,559 ms as an IN-subquery against 0.5 ms as a CTE) |
//! | [`has_pairs_from_rows`] | a compiled core's walk along containment (`read/compiled.rs`) | from the columns of the compiled step it starts from, the step's side of each pair kept; one row per pair as in the role, so the budget counts the same rows (`mod("amdgpu") { some func }`: 46,506 pairs, kernel, A4b). Not joined back to `symbol_instances` by id: that join is estimated at its limit and pushed whole reads past the JIT's optimisation threshold (A4d: 1,062 -> 80 ms on one read) |
//! | [`held_prefix_test`], [`held_hits_from_rows`] | a compiled core's leaf tested per row (unit A4f, `read/compiled.rs`): the first round per row, the second round and the leaf's stream from rows | the statement's predicate a column of the held row (unaliased tables), not an `EXISTS` per held instance: the `asic_reg` files with `{ some func }` 1,192 -> 776 ms; a held row stops its row's test at the first hit (`mod("amdgpu") { some func }`: 12,861 held instances read for 931 rows) |
//! | [`held_test`] | the probe's test of candidates against a neighbour (`Index::drive`) | a join of two sets of extents on their object; the spelling that planned well on the kernel (`perf/PROBE_BASELINE.md`, "Walk and test"); no number recorded for this arm |
//! | [`ask_answer`] | `which_relate`'s containment step | the two statements' extents materialised, then a plain join; no measured reason recorded for this arm |
//! | [`contained_page_sql`], [`contained_count_sql`] | fetch-more: the instances one symbol contains, a page and a capped count | the streaming LATERAL shape of the reference page (`references.rs`: 3 ms against 2.9 s there); not measured for containment itself |
//! | [`instances_under_page_sql`] | fetch-more: a symbol's instances inside a parent symbol | `EXISTS` per instance; no measured reason recorded |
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

use super::fragments::contains;
use super::mixins::{
    EphSqlFragment, EphVisibility, HasChildrenQuery, HasParentsQuery, CONTAINED_INSTANCE_ALIAS,
    CONTAINED_SYMBOL_ALIAS, CONTAINED_TYPE_ALIAS, CONTAINER_INSTANCE_ALIAS, CONTAINER_SYMBOL_ALIAS,
    CONTAINER_TYPE_ALIAS,
};
use super::relation::{InstanceSet, Relation, RelationName};
use super::AskSide;
use crate::models_diesel::{Object, Symbol, SymbolInstance};
use crate::symbols::SymbolInstanceId;

pub(crate) fn build_has_parents_query(
    source_ids: Vec<SymbolInstanceId>,
    vis: &EphVisibility,
) -> HasParentsQuery<'static> {
    use crate::schema_diesel::*;

    let container_instance = CONTAINER_INSTANCE_ALIAS;
    let container_symbol = CONTAINER_SYMBOL_ALIAS;
    let container_type = CONTAINER_TYPE_ALIAS;

    symbol_instances::dsl::symbol_instances
        .inner_join(symbols::dsl::symbols.on(symbol_instances::dsl::symbol.eq(symbols::dsl::id)))
        .inner_join(
            symbol_types::dsl::symbol_types.on(symbols::dsl::symbol_type.eq(symbol_types::dsl::id)),
        )
        .filter(symbol_instances::dsl::id.eq_any(source_ids))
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
        // Ephemeral visibility — source and aliased (container) tables,
        // rendered by the partition token.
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
        .into_boxed::<Pg>()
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

/// Containment join tree shared by the probe-role CTE bodies: canonical
/// `symbol_instances`/`symbols`/`symbol_types` is the CONTAINED side, the
/// `container_*` aliases the containing side (same object, container's
/// offset range covers the row's, container's type level ≥ the row's).
/// `seed_container` picks which side the bound ids constrain; the returned
/// query selects the OTHER side's instances, as `(symbol, id)` (see
/// `instance_member_sql`).  Emitted only inside a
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
/// (`id`, `object_id`, `dfs_enter`, `dfs_exit`), and each pair keeps the
/// step's row, as `(near, symbol, id)`: `near` the step's instance, `(symbol,
/// id)` the instance on the other side, one row per pair as in the role
/// ([`has_role_cte_body`]), so the walk's budget counts what the role counts.
/// `rows_container`: the step's rows are the containing side.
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
pub(crate) fn has_pairs_from_rows(
    rows: &RelationName,
    rows_container: bool,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::BigInt> {
    let held = if rows_container {
        contains("c", "o")
    } else {
        contains("o", "c")
    };
    EphSqlFragment::<diesel::sql_types::BigInt>::builder()
        .sql(format!(
            "SELECT c.id AS near, o.symbol AS symbol, o.id AS id FROM {rows} c \
             JOIN index.symbol_instances o ON o.object_id = c.object_id AND {held} \
             JOIN index.symbols os ON os.id = o.symbol WHERE "
        ))
        .eph_visibility("o.layer", vis)
        .sql(" AND ")
        .eph_visibility("os.layer", vis)
        .build()
}

/// The probe's test against a neighbour along containment, as the body of a
/// relation: the rows of `candidates` (`symbol, id, object_id, dfs_enter,
/// dfs_exit`) inside the neighbour's extents `extents_name` when the
/// neighbour is the statement's parent (`parent_side`), around them
/// otherwise, as `id`.
pub(crate) fn held_test(
    candidates: &RelationName,
    extents_name: &RelationName,
    parent_side: bool,
) -> EphSqlFragment<diesel::sql_types::BigInt> {
    // Containment either way is a join of two sets of extents on the
    // object they are in.
    let (outer, inner) = if parent_side { ("n", "c") } else { ("c", "n") };
    EphSqlFragment::<diesel::sql_types::BigInt>::builder()
        .sql(format!(
            "SELECT c.id AS id FROM {candidates} c JOIN {extents_name} n \
               ON n.object_id = c.object_id \
              AND {held}",
            held = contains(outer, inner)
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
/// `c` of a step (a `LATERAL` body), whether it holds an instance whose
/// `hit` (the leaf's predicate over the unaliased tables, never NULL) holds,
/// reading at most `per_row + 1` held instances in index order (no `ORDER
/// BY`), as `(held, held_read)`: `held` is 1 (a hit), 0 (every held instance
/// read, none a hit) or -1 (undecided: the prefix ran out first);
/// `held_read` the instances it read.  The first of three rows decides, as
/// they stream: a hit, the `per_row + 1`-th instance, or a sentinel after
/// the last instance; `row_number()` over the stream counts what was read
/// (a row decided by a hit stops at it, which is why a module's 922 rows
/// with a function cost 12,861 held instances, not 500,000).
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
    vis: &EphVisibility,
) -> super::relation::Spliced {
    super::relation::Spliced::new()
        .sql(
            "(SELECT CASE WHEN z.hit THEN 1 WHEN z.hit IS NULL THEN 0 ELSE -1 END AS held, \
             CASE WHEN z.hit IS NULL THEN z.rn - 1 ELSE z.rn END AS held_read \
             FROM (SELECT y.hit AS hit, row_number() OVER () AS rn FROM ((SELECT ",
        )
        .part(hit)
        .sql(" AS hit FROM ")
        .part(held_by_c(vis))
        .sql(format!(
            " LIMIT {}) UNION ALL (SELECT NULL::boolean)) y) z \
             WHERE z.hit IS NOT FALSE OR z.rn > {per_row} LIMIT 1)",
            per_row.saturating_add(1)
        ))
}

/// A compiled core's walk along containment from the rows `rows` (a step
/// with the columns every compiled step has), each held instance with its
/// `hit` (as in [`held_prefix_test`]): `(near, symbol, id, object_id,
/// dfs_enter, dfs_exit, nesting_level, hit)`, one row per pair, so a budget
/// counts what [`has_pairs_from_rows`] counts.  No `LIMIT`: the caller bounds
/// it (unit A4f: the second round of the per-row test, to what the first
/// round left of the budget; the leaf stream, to the extent budget).
pub(crate) fn held_hits_from_rows(
    rows: &RelationName,
    hit: impl diesel::query_builder::QueryFragment<Pg> + Send + 'static,
    vis: &EphVisibility,
) -> super::relation::Spliced {
    super::relation::Spliced::new()
        .sql(
            "SELECT c.id AS near, symbols.id AS symbol, symbol_instances.id AS id, \
             symbol_instances.object_id AS object_id, symbol_instances.dfs_enter AS dfs_enter, \
             symbol_instances.dfs_exit AS dfs_exit, \
             symbol_instances.nesting_level AS nesting_level, ",
        )
        .part(hit)
        .sql(format!(" AS hit FROM {rows} c, "))
        .part(held_by_c(vis))
}

/// The instances the rows `rows` hold, counted (unit A4f, the second round
/// of the per-row test: whether the undecided rows' held instances fit what
/// the first round left of the budget, before they are walked): one row per
/// held instance, no predicate and no join beyond the instance, so the count
/// can be read from the index; at least what [`held_hits_from_rows`] reads
/// (it also asks the symbol and the object to be visible).  No `LIMIT`: the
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

/// `which_relate`'s containment step: the parents (`ask_parents`) that hold
/// a child (`ask_children`), or the children a parent holds.
pub(crate) fn ask_answer(want: AskSide) -> String {
    // A child inside a parent: containment between two instances.
    let held = format!("p.object_id = t.object_id AND {}", contains("p", "t"));
    let wanted = match want {
        AskSide::Parents => "p.id",
        AskSide::Children => "t.id",
    };
    format!("SELECT DISTINCT {wanted} FROM ask_parents p JOIN ask_children t ON {held}")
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
/// symbol (`$1`) inside an instance of another (`$3`), strictly after the
/// display cursor `($4, $5, $6)`, at most `$7`, under the visible layers
/// `$2`, the objects at the visible roots `$8`.
pub(crate) fn instances_under_page_sql() -> String {
    format!(
        "SELECT si.id AS instance_id, si.instance_type, si.object_id, \
                o.filesystem_path AS path, o.project_id::text AS project_id, \
                si.offset_range \
         FROM index.symbol_instances si \
         JOIN index.objects o ON o.id = si.object_id AND o.layer = ANY($8) \
         WHERE si.symbol = $1 AND si.layer = ANY($2) \
           AND (si.object_id, lower(si.offset_range), si.id) > ($4, $5, $6) \
           AND EXISTS ( \
             SELECT 1 FROM index.symbol_instances pi \
             WHERE pi.symbol = $3 AND pi.layer = ANY($2) \
               AND pi.object_id = si.object_id \
               AND {held} \
           ) \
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
            let has_parents: HasParents = f.rows(build_has_parents_query(iids(&all), &vis)).await;
            let parents_pairs: BTreeSet<(i64, i64)> = has_parents
                .iter()
                .map(|(_, x, _, c)| (c.id, x.id))
                .collect();
            assert_eq!(parents_pairs, pairs, "has-parents of everything, {context}");
            compared += 1;

            for seed in seeds() {
                let at = format!("{context}, {seed:?}");
                compared += agree(&f, eph, &seed, &all, &symbol_of, &pairs, &at).await;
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
        let up: HasParents = f.rows(build_has_parents_query(iids(seed), &vis)).await;
        let up: BTreeSet<(i64, i64)> = up.iter().map(|(_, x, _, c)| (c.id, x.id)).collect();
        assert_eq!(up, holding_seed, "has-parents, {at}");
        compared += 3;

        // The probe's roles.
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
                has_pairs_from_rows(rows.name(), seed_container, &vis),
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

        // The probe's test, the neighbour (the seed) on either side.
        for candidates in [all.to_vec(), vec![610, 620, -620, 600, 40, 20]] {
            let candidate_ids = set(candidates.iter().copied());
            for parent_side in [true, false] {
                let cands = extents("cands", &InstanceSet::Ids(iids(&candidates)), &vis);
                let ext = extents("ext", &seed_set, &vis);
                let held = Relation::new("held", held_test(cands.name(), ext.name(), parent_side));
                let tested: Vec<i64> = f
                    .rows(with::<BigInt>(
                        vec![cands, ext, held],
                        "SELECT id FROM held",
                    ))
                    .await;
                let related = if parent_side {
                    set(held_by_seed.iter().map(|p| p.1))
                } else {
                    set(holding_seed.iter().map(|p| p.0))
                };
                let expected: BTreeSet<i64> =
                    related.intersection(&candidate_ids).copied().collect();
                assert_eq!(set(tested), expected, "test {parent_side}, {at}");
                compared += 1;
            }
        }

        // The ask: the seed as the children, against every parent and a few.
        for parents in [all.to_vec(), vec![600, 610, 510]] {
            let parent_ids = set(parents.iter().copied());
            for want in [AskSide::Parents, AskSide::Children] {
                let relations = vec![
                    extents("ask_parents", &InstanceSet::Ids(iids(&parents)), &vis),
                    extents("ask_children", &seed_set, &vis),
                ];
                let asked: Vec<i64> = f.rows(with::<BigInt>(relations, &ask_answer(want))).await;
                let between = holding_seed.iter().filter(|(c, _)| parent_ids.contains(c));
                let expected = match want {
                    AskSide::Parents => set(between.map(|p| p.0)),
                    AskSide::Children => set(between.map(|p| p.1)),
                };
                assert_eq!(set(asked), expected, "ask {want:?}, {at}");
                compared += 1;
            }
        }

        // The containment edges among the seed and what it holds.
        let ids: Vec<i64> = seed_ids
            .iter()
            .copied()
            .chain(held_by_seed.iter().map(|p| p.1))
            .collect();
        let edges = f
            .index
            .find_has_edges_between(&iids(&ids), eph)
            .await
            .unwrap();
        let found = edges
            .iter()
            .map(|e| (e.parent_instance, e.child_instance))
            .collect::<BTreeSet<_>>();
        let ids = set(ids);
        let expected: BTreeSet<(i64, i64)> = pairs
            .iter()
            .copied()
            .filter(|(c, x)| ids.contains(c) && ids.contains(x))
            .collect();
        assert_eq!(found, expected, "containment edges, {at}");
        compared += 1;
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
