//! The reads of the index: the [`Index`] handle and the modules that issue
//! its SQL.  This file holds what the modules share: the imports, the handle,
//! the default read cap, the test fixtures' table (its `include_str!` paths
//! are relative to this file) and the builder of a statement's own rows,
//! which the statement, derive and probe reads all use.  Each module is
//! re-exported, so `read::X` names what `index_impl::X` named before.
//!
//! Made from `index_impl.rs` by `index/tools/split_index_impl.py` (moves
//! only); an item the script did not know is left here with a warning.  The
//! builders of the family reads have since moved to `sql/`, one module per
//! relation, and are imported here by name.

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
use crate::symbols::{FileId, RowId, SymbolId, SymbolInstanceId};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

// The family reads and the other builders of `sql/`, by the names the
// modules here call them.
use super::mixins::{
    CurrentIdQuery, CurrentQuery, EphVisibility, NodePredicate, TraversalMode,
    CONTAINER_INSTANCE_ALIAS, INSTANCE_TYPE_DEFINITION, PARENT_DECLS_ALIAS,
};
use super::selection::{
    is_eph_leak, ChildReference, EphContext, FamilyRead, FamilyReads, HasChildReference,
    HasParentReference, ParentReference, ReferenceRead, RootLayer, Selection, SelectionNode,
    Within,
};
use super::sql::containment::{
    build_has_children_query, containers_of, containers_of_rows, has_children_candidates,
    has_edges_relations, has_role_cte_body, HasEdgesBetween, HeldSide,
};
use super::sql::references_in::{
    build_children_query, children_in_scope, find_edges_relations, refs_children_of_expr,
    EdgesBetween,
};
use super::sql::references_to::{build_parents_query, refs_parents_of_expr};
use super::sql::{containment, references_in, references_to};
use super::traversal::{ChildTraversal, Traversal};

use super::id_set::{canonical_ids, Operand, Set, Whole};
use super::mixins::EphSqlFragment;
use super::read_limit::{CapOutcome, OwnRows, ReadBound, ReadLimit, SymbolCap};
use super::relation::{InstanceSet, Relation, RelationName, SymbolsOf, UnionAll, With};
use super::sql_trace::{CacheBranch, SqlPath};
use crate::edge::{Edge, RefTest};

use super::fragments::Bodies;
use super::{fragments, mixins, relation, selection, sql_cache, sql_trace, MIGRATIONS};

mod assembly;
mod compiled;
mod connect;
mod count;
mod derive;
mod drive;
#[cfg(test)]
mod fixtures_state_bodies_test;
mod layers;
mod loader;
mod lookup;
mod populate;
mod probe;
mod search;
mod statement;
mod unasked;

pub use assembly::*;
pub use compiled::*;
pub use connect::*;
pub use count::*;
#[cfg(test)]
pub(crate) use derive::{derived_ids, has_children_derive, has_parents_derive};
pub use derive::{ChildKeeps, DeriveLine, Derived, Drivers};
pub use drive::*;
pub use layers::*;
pub use lookup::*;
pub use populate::*;
pub use probe::*;
pub use search::*;
pub use statement::*;
pub use unasked::*;

/// Build a base CurrentQuery (symbols ⋈ instances ⋈ projects ⋈ objects).
/// Applies ephemeral visibility filter: only rows in the visible layer set
/// and rows belonging to the given ephemeral layers are returned.
pub(crate) fn build_current_query(vis: &EphVisibility) -> CurrentQuery<'static> {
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

    // The layers of every table, rendered by the partition token: the
    // symbol and the instance are its members, the object is at the roots.
    query = query.filter(vis.pred("symbols.layer"));
    query = query.filter(vis.pred("symbol_instances.layer"));
    query = query.filter(vis.object_pred("objects.layer"));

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
    query = query.filter(vis.object_pred("objects.layer"));

    query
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

/// HOW MANY ROWS A STATEMENT KEEPS PER SYMBOL OF ITS READ CAP (unit U2,
/// [`super::read_limit::SymbolCap`]): the read cap counts symbols, every row
/// of each, and the rows a statement keeps are bounded by `read cap ×` this
/// (10,000 at the default cap: `init_module`, one symbol with 9,714 rows,
/// fits).  A budget of its own, not the extent budget: a cut read must not
/// read 500,000 rows to count its symbols (`{ "u32" }`'s parent derive took
/// 1,041 ms under the extent budget on dev), and a statement hands what it
/// keeps to later reads.
pub const KEPT_ROWS_PER_CAP: usize = 10;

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
            "test_input_derive_outcomes.sql",
            include_str!("../../../sql/test_input_derive_outcomes.sql"),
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
        (
            "test_input_adversarial_cases.sql",
            include_str!("../../../sql/test_input_adversarial_cases.sql"),
        ),
        (
            "test_input_exclusions.sql",
            include_str!("../../../sql/test_input_exclusions.sql"),
        ),
        (
            "test_input_slot_chain.sql",
            include_str!("../../../sql/test_input_slot_chain.sql"),
        ),
        (
            "test_input_container_notices.sql",
            include_str!("../../../sql/test_input_container_notices.sql"),
        ),
    ];
}
