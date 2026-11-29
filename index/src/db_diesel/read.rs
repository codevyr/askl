//! The reads of the index: the [`Index`] handle and the modules that issue
//! its SQL.  This file holds what the modules share: the imports, the handle,
//! the default read cap, the test fixtures' table (its `include_str!` paths
//! are relative to this file) and the builders of a statement's family reads
//! -- its own rows, its parents, its children, its containers -- which the
//! statement, derive, probe and lookup reads all use.  Each module is
//! re-exported, so `read::X` names what `index_impl::X` named before.
//!
//! Made from `index_impl.rs` by `index/tools/split_index_impl.py` (moves
//! only); an item the script did not know is left here with a warning.

use anyhow::Result;
use diesel::connection::SimpleConnection;
use diesel::pg::{Pg, PgConnection};
use diesel::prelude::*;
use diesel_async::pooled_connection::bb8;
use diesel_async::pooled_connection::{
    AsyncDieselConnectionManager, ManagerConfig, RecyclingMethod,
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use diesel_migrations::MigrationHarness;

use crate::models_diesel::{ContentRow, Object, Project, Symbol, SymbolInstance, SymbolRef};
use crate::symbols::FileId;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use super::cte::{
    build_has_children_query, find_edges_relations, has_children_candidates, EdgesBetween,
};
use super::mixins::{
    ChildrenQuery, CompositeFilter, CurrentIdQuery, CurrentQuery, DirectOnlyMixin, EphVisibility,
    HasParentsQuery, ParentsQuery, TraversalMode, CONTAINER_INSTANCE_ALIAS, CONTAINER_SYMBOL_ALIAS,
    CONTAINER_TYPE_ALIAS, INSTANCE_TYPE_DEFINITION, PARENT_DECLS_ALIAS, PARENT_SYMBOLS_ALIAS,
};
use super::selection::{
    is_eph_leak, ChildReference, EphContext, FamilyRead, FamilyReads, HasChildReference,
    HasParentReference, ParentReference, ReferenceRead, RootLayer, Selection, SelectionNode,
    Within,
};

use super::attribution::belongs_to;
use super::mixins::EphSqlFragment;
use super::reference_test::{and_passes, passes};
use super::relation::{InstanceSet, Relation, RelationName, With};
use super::sql_trace::{CacheBranch, SqlPath, Traced};
use crate::edge::{Edge, RefTest};

use super::{cte, mixins, relation, selection, sql_cache, sql_trace, MIGRATIONS};

mod assembly;
mod connect;
mod derive;
mod layers;
mod loader;
mod lookup;
mod populate;
mod probe;
mod search;
mod statement;

pub use assembly::*;
pub use connect::*;
pub use layers::*;
pub use lookup::*;
pub use populate::*;
pub use probe::*;
pub use search::*;
pub use statement::*;

/// Build a base CurrentQuery (symbols ⋈ instances ⋈ projects ⋈ objects).
/// Applies ephemeral visibility filter: only rows in the visible layer set
/// and rows belonging to the given ephemeral layers are returned.
fn build_current_query(vis: &EphVisibility) -> CurrentQuery<'static> {
    use crate::schema_diesel::*;
    let mut query = symbols::dsl::symbols
        .inner_join(
            symbol_instances::dsl::symbol_instances
                .on(symbols::dsl::id.eq(symbol_instances::dsl::symbol)),
        )
        .inner_join(projects::dsl::projects.on(symbols::dsl::project_id.eq(projects::dsl::id)))
        .inner_join(objects::dsl::objects.on(objects::dsl::id.eq(symbol_instances::dsl::object_id)))
        .select((
            Symbol::as_select(),
            SymbolInstance::as_select(),
            Object::as_select(),
            Project::as_select(),
        ))
        .into_boxed::<Pg>();

    // Ephemeral visibility on the selected-row columns, rendered by the
    // partition token (records the columns for the eph-branch guard).
    query = query.filter(vis.pred("symbols.layer"));
    query = query.filter(vis.pred("symbol_instances.layer"));

    query
}

/// [`build_current_query`]'s join tree projected to `symbol_instances.id`
/// — the probe shape (see [`Index::probe_instance_ids`]).
fn build_current_id_query(vis: &EphVisibility) -> CurrentIdQuery<'static> {
    use crate::schema_diesel::*;
    let mut query = symbols::dsl::symbols
        .inner_join(
            symbol_instances::dsl::symbol_instances
                .on(symbols::dsl::id.eq(symbol_instances::dsl::symbol)),
        )
        .inner_join(projects::dsl::projects.on(symbols::dsl::project_id.eq(projects::dsl::id)))
        .inner_join(objects::dsl::objects.on(objects::dsl::id.eq(symbol_instances::dsl::object_id)))
        .select(symbol_instances::dsl::id)
        .into_boxed::<Pg>();

    query = query.filter(vis.pred("symbols.layer"));
    query = query.filter(vis.pred("symbol_instances.layer"));

    query
}

// ============================================================================
// Shared query builders — used by both find_symbol and find_*_instance_ids
// ============================================================================

fn build_parents_query(
    source_ids: Vec<i64>,
    test: RefTest,
    vis: &EphVisibility,
) -> ParentsQuery<'static> {
    use crate::schema_diesel::*;
    use diesel::sql_types::Bool;

    let parent_decls = PARENT_DECLS_ALIAS;
    let parent_symbols = PARENT_SYMBOLS_ALIAS;

    // This is now the ONLY thing tying the references to the caller's
    // instances: the query no longer joins the referenced symbol's own rows,
    // so `to_symbol ∈ symbols(source_ids)` is load bearing rather than the
    // redundant planner hint it used to be.  It keeps that role too — it is
    // what drives `symbol_refs_to_symbol_idx` from the source symbols
    // (measured 933ms → 10ms when it was introduced).
    let to_symbol_probe = EphSqlFragment::<Bool>::builder()
        .sql(
            "symbol_refs.to_symbol IN (\
                SELECT si2.symbol FROM index.symbol_instances si2 WHERE ",
        )
        .eph_visibility("si2.layer", vis)
        .sql(" AND si2.id = ANY(")
        .bind(source_ids)
        .sql("))")
        .build();

    let query = symbol_refs::dsl::symbol_refs
        .inner_join(
            parent_decls.on(parent_decls
                .field(symbol_instances::dsl::object_id)
                .eq(symbol_refs::dsl::from_object)),
        )
        .inner_join(
            parent_symbols.on(parent_symbols
                .field(symbols::dsl::id)
                .eq(parent_decls.field(symbol_instances::dsl::symbol))),
        )
        // Descendants by DFS interval rather than by range containment: the
        // ranges cannot order what a macro generates, since it all shares one
        // extent.  Both sides are already pinned to the same object above, and
        // the numbering is per object.
        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&belongs_to(
            "symbol_refs",
            "parent_decls",
        )))
        .filter(to_symbol_probe)
        // Ephemeral visibility — canonical and aliased tables, rendered by
        // the partition token (records columns for the eph-branch guard).
        // The referenced symbol's own visibility is not checked here because
        // its rows are not read here: `to_symbol_probe` resolves it through
        // `source_ids`, whose instances passed this same predicate in
        // `select_current`.
        .filter(vis.pred("symbol_refs.layer"))
        .filter(vis.pred("parent_decls.layer"))
        .filter(vis.pred("parent_symbols.layer"))
        .select((
            SymbolRef::as_select(),
            parent_decls.fields(crate::schema_diesel::symbol_instances::all_columns),
        ))
        .into_boxed::<Pg>();
    under_test(query, test)
}

/// A boxed read of `symbol_refs`, narrowed to the references `test` admits:
/// the read itself when every row passes (see `reference_test`).
fn under_test<'a, Q>(query: Q, test: RefTest) -> Q
where
    Q: diesel::query_dsl::methods::FilterDsl<
        diesel::expression::SqlLiteral<diesel::sql_types::Bool>,
        Output = Q,
    >,
{
    match passes("symbol_refs", test) {
        Some(sql) => query.filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&sql)),
        None => query,
    }
}

/// What the `parents` instances refer to: one row per reference and enclosing
/// declaration (see `ChildSelectionTuple`).  Both readers of the relation go
/// through it -- the children family in [`Index::find_symbol`] and the derive
/// read in [`Index::find_child_instance_ids`] -- so what a statement derives
/// and what it is narrowed by cannot disagree, under whatever test they read.
fn build_children_query(
    parents: &InstanceSet,
    test: RefTest,
    vis: &EphVisibility,
) -> ChildrenQuery<'static> {
    use crate::schema_diesel::*;

    let parent_decls = PARENT_DECLS_ALIAS;
    let parent_symbols = PARENT_SYMBOLS_ALIAS;

    let query = symbol_refs::dsl::symbol_refs
        .inner_join(symbols::dsl::symbols.on(symbol_refs::dsl::to_symbol.eq(symbols::id)))
        .inner_join(
            parent_decls.on(parent_decls
                .field(symbol_instances::dsl::object_id)
                .eq(symbol_refs::dsl::from_object)),
        )
        // Descendants by DFS interval; ranges cannot order what a macro
        // generates, since it all shares one extent.
        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&belongs_to(
            "symbol_refs",
            "parent_decls",
        )))
        .filter(parents.holds("parent_decls.id"))
        .inner_join(
            parent_symbols.on(parent_symbols
                .field(symbols::dsl::id)
                .eq(parent_decls.field(symbol_instances::dsl::symbol))),
        )
        .inner_join(
            objects::dsl::objects
                .on(objects::dsl::id.eq(parent_decls.field(symbol_instances::dsl::object_id))),
        )
        // Ephemeral visibility — canonical and aliased tables, rendered by
        // the partition token (records columns for the eph-branch guard).
        .filter(vis.pred("symbol_refs.layer"))
        .filter(vis.pred("symbols.layer"))
        .filter(vis.pred("parent_decls.layer"))
        .filter(vis.pred("parent_symbols.layer"))
        .select((
            parent_symbols.fields(crate::schema_diesel::symbols::all_columns),
            Symbol::as_select(),
            parent_decls.fields(crate::schema_diesel::symbol_instances::all_columns),
            SymbolRef::as_select(),
            Object::as_select(),
        ))
        .into_boxed::<Pg>();
    under_test(query, test)
}

/// The scope of a children read: the referenced symbol has an instance in
/// `scope`.
///
/// A READ OF WHAT THE PARENTS REFERENCE STARTS FROM THE PARENTS.  Said plainly
/// (`symbol_refs.to_symbol IN (…)`), the scope is an index condition, and the
/// planner starts from it: scope instance -> its symbol -> every reference to
/// that symbol anywhere -> is it inside a parent?  `struct device` has 20,906
/// references, and `"schedule" { }` read every reference to `current` and
/// `NULL` in the kernel to keep the 220 written in one function.
///
/// The `+ 0` makes the test a filter and nothing else, so the only place a
/// plan can start is the parents (at most the read cap, by primary key) and
/// the work is bounded by what the parents contain.
///
/// Measured on the Linux index when the hint was introduced: `{ "device" }`
/// 12.9 s -> 25 ms, `macro { "task_struct" }` 89 ms -> 8 ms.
fn children_in_scope(
    scope: &InstanceSet,
    vis: &EphVisibility,
) -> EphSqlFragment<diesel::sql_types::Bool> {
    EphSqlFragment::<diesel::sql_types::Bool>::builder()
        .sql(
            "symbol_refs.to_symbol + 0 IN (\
                SELECT si2.symbol FROM index.symbol_instances si2 WHERE ",
        )
        .eph_visibility("si2.layer", vis)
        .sql(" AND ")
        .in_set("si2.id", scope)
        .sql(")")
        .build()
}

fn build_has_parents_query(source_ids: Vec<i64>, vis: &EphVisibility) -> HasParentsQuery<'static> {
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
        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
            "container_instances.dfs_enter < symbol_instances.dfs_enter \
             AND symbol_instances.dfs_enter < container_instances.dfs_exit",
        ))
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

#[derive(Clone)]
pub struct Index {
    pub(super) pool: bb8::Pool<AsyncPgConnection>,
    /// Stored for test helpers that need sync DDL connections (migrations, batch_execute).
    database_url: Option<String>,
    /// In-RAM SQL result cache; see [`super::sql_cache`] module docs.  All
    /// clones of an `Index` share one cache (Arc), mirroring the shared pool.
    sql_cache: std::sync::Arc<super::sql_cache::SqlResultCache>,
}

/// Default per-read safety cap (rows).  Matches `DEFAULT_PROBE_CAP` in askld so
/// probe and read agree on what "too big" means; see `EphContext::read_cap`.
pub const DEFAULT_READ_CAP: usize = 1000;

impl Index {
    /// Lookup table of test-fixture file name → embedded SQL.  Kept here so
    /// each new fixture only needs to land its file under `askl/sql/` and add
    /// one line to this list (vs. an `include_str!` arm per fixture).
    const TEST_FIXTURES: &'static [(&'static str, &'static str)] = &[
        (
            "test_input_a.sql",
            include_str!("../../../sql/test_input_a.sql"),
        ),
        (
            "test_input_b.sql",
            include_str!("../../../sql/test_input_b.sql"),
        ),
        (
            "test_input_modules.sql",
            include_str!("../../../sql/test_input_modules.sql"),
        ),
        (
            "test_input_symbol_tokens.sql",
            include_str!("../../../sql/test_input_symbol_tokens.sql"),
        ),
        ("verb_test.sql", include_str!("../../../sql/verb_test.sql")),
        (
            "test_input_containment.sql",
            include_str!("../../../sql/test_input_containment.sql"),
        ),
        (
            "test_input_tree_browser.sql",
            include_str!("../../../sql/test_input_tree_browser.sql"),
        ),
        (
            "test_input_nested_func.sql",
            include_str!("../../../sql/test_input_nested_func.sql"),
        ),
        (
            "test_input_struct_fields.sql",
            include_str!("../../../sql/test_input_struct_fields.sql"),
        ),
        (
            "test_input_name_in_many_structs.sql",
            include_str!("../../../sql/test_input_name_in_many_structs.sql"),
        ),
        (
            "test_input_many_occurrences_few_pairs.sql",
            include_str!("../../../sql/test_input_many_occurrences_few_pairs.sql"),
        ),
        (
            "test_input_escalation.sql",
            include_str!("../../../sql/test_input_escalation.sql"),
        ),
        (
            "test_input_ref_identity.sql",
            include_str!("../../../sql/test_input_ref_identity.sql"),
        ),
        (
            "test_input_hidden_children.sql",
            include_str!("../../../sql/test_input_hidden_children.sql"),
        ),
        (
            "test_input_one_name_many_files.sql",
            include_str!("../../../sql/test_input_one_name_many_files.sql"),
        ),
        (
            "test_input_recursive_multi_instance.sql",
            include_str!("../../../sql/test_input_recursive_multi_instance.sql"),
        ),
        (
            "test_input_many_refs_one_target.sql",
            include_str!("../../../sql/test_input_many_refs_one_target.sql"),
        ),
        (
            "test_input_type_filter.sql",
            include_str!("../../../sql/test_input_type_filter.sql"),
        ),
        (
            "test_input_reference_roles.sql",
            include_str!("../../../sql/test_input_reference_roles.sql"),
        ),
        (
            "test_input_witness.sql",
            include_str!("../../../sql/test_input_witness.sql"),
        ),
        (
            "test_input_relation_rows.sql",
            include_str!("../../../sql/test_input_relation_rows.sql"),
        ),
        (
            "test_input_role_words.sql",
            include_str!("../../../sql/test_input_role_words.sql"),
        ),
        (
            "test_input_search.sql",
            include_str!("../../../sql/test_input_search.sql"),
        ),
        (
            "test_input_one_name_two_programs.sql",
            include_str!("../../../sql/test_input_one_name_two_programs.sql"),
        ),
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pins the disjointness property of the partition at the SQL level,
    /// with no database: the eph-branch instantiation must render the
    /// `NOT (...all recorded columns = ANY($roots)...)` guard over every
    /// selected-row eph column, and the persistent instantiation must not
    /// embed the chain ids anywhere (its rendered SQL + binds are the cache
    /// key — chain-freedom IS the sharing guarantee; root ids in the binds
    /// are by design, they scope the key to the visible projects).
    #[test]
    fn branch_sql_renders_guard_and_stays_chain_free() {
        let mut eph = EphContext::rooted(vec![RootLayer {
            project_id: 1,
            id: 424242,
            name: "p1".to_string(),
            hash: vec![0x42; 32],
        }]);
        eph.push_materialisation(&[(424242, -7)]);

        let evis = EphVisibility::eph_touching(&eph);
        let eq = build_parents_query(vec![1, 2], RefTest::EVERY, &evis).filter(evis.guard());
        let esql = format!("{:?}", diesel::debug_query::<Pg, _>(&eq));
        // Three tables, because the query no longer joins the referenced
        // symbol's own rows — `si2` inside the `to_symbol` probe resolves that
        // side instead, and carries its own visibility predicate, so the
        // property is unchanged: every table the query reads is covered.
        for col in [
            "symbol_refs.layer",
            "parent_decls.layer",
            "parent_symbols.layer",
            "si2.layer",
        ] {
            assert!(
                esql.contains(&format!("{col} = ANY(")),
                "eph branch must render visibility for {col}, got: {esql}"
            );
        }
        assert!(
            esql.contains(
                "NOT (symbol_refs.layer > 0 AND parent_decls.layer > 0 AND \
                 parent_symbols.layer > 0)"
            ),
            "eph branch must render the bind-free sign-form disjointness guard \
             over every recorded column, got: {esql}"
        );

        let pvis = EphVisibility::root_only(&eph);
        let pq = build_parents_query(vec![1, 2], RefTest::EVERY, &pvis).filter(pvis.guard());
        let psql = format!("{:?}", diesel::debug_query::<Pg, _>(&pq));
        assert!(
            psql.contains("parent_symbols.layer = ANY("),
            "persistent branch pins columns to the root set, got: {psql}"
        );
        assert!(
            psql.contains("424242"),
            "persistent branch binds the root ids — they scope the cache key \
             to the visible projects, got: {psql}"
        );
        assert!(
            !psql.contains("-7"),
            "persistent branch must not embed chain ids — its rendered SQL is \
             the chain-free cache key, got: {psql}"
        );
    }
}
