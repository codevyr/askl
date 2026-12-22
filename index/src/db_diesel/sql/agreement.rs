//! What the agreement tests of the relation modules share: one fixture
//! database, and a way to run a variant and read its rows.
//!
//! THE FIXTURE.  `test_input_relation_rows.sql` (one header: a struct and its
//! slot, macros that DECLARE, slots that HOLD, a folded symbol) and, added
//! here, a second object written so that the variants' domains overlap where
//! they can differ:
//!
//! ```text
//!   /b.c (file 600)
//!     caller (610)          calls plain twice, names my_read, and in the
//!                           ephemeral layer calls kept
//!       helper (620)        calls lock; HOLDS plain (a relation row: it
//!                           belongs to helper alone)
//!       helper (-620, eph)  calls plain (an ephemeral reference)
//!     plain (41)            a second instance of `plain`
//!     my_read (31)          a second instance of `my_read`
//!     plain (-41, eph)      a third, in the ephemeral layer
//!   and, in the file outside every function, a reference to caller.
//! ```
//!
//! So a symbol has instances in two objects and two layers, a declaration
//! nests in another, a reference sits in several declarations (and a relation
//! row in one), references state a role or none, and the ephemeral layer
//! holds instances and references of persistent symbols.

use std::collections::BTreeSet;

use diesel::pg::Pg;
use diesel::query_builder::{AstPass, Query, QueryFragment, QueryId};
use diesel_async::RunQueryDsl;

use super::super::mixins::{EphSqlFragment, EphVisibility};
use super::super::read::Index;
use super::super::relation::{InstanceSet, Relation, SymbolsOf, With};
use super::super::selection::EphContext;
use crate::roles::Roles;

/// The ephemeral layer the fixture adds.
pub(super) const EPH_LAYER: i64 = -7;
/// The fixture's root layer (`test_input_relation_rows.sql`).
pub(super) const ROOT_LAYER: i64 = 1000001;

/// The rows added to `test_input_relation_rows.sql`.  Depth-first numbers
/// are written out: the fixture loader numbers what it loads, and these come
/// after it.
fn extra_rows() -> String {
    let call = Roles::CALL.bits();
    format!(
        "SET search_path TO index, public;
         INSERT INTO layers (id, parent_id, hash, kind, populated)
         OVERRIDING SYSTEM VALUE
         VALUES ({EPH_LAYER}, {ROOT_LAYER}, decode(md5('r3-agreement-eph'), 'hex'), 'selection', TRUE);
         INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash, layer)
         VALUES (2, 1, 'b.c', '/b.c', 'cc', 'hb', {ROOT_LAYER});
         INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope, layer)
         VALUES (60, '/b.c', 1, 2, NULL, {ROOT_LAYER}),
                (61, 'caller', 1, 1, 1, {ROOT_LAYER}),
                (62, 'helper', 1, 1, 1, {ROOT_LAYER});
         INSERT INTO symbol_instances
             (id, symbol, object_id, offset_range, content_range, instance_type, layer, nesting_level, dfs_enter, dfs_exit)
         VALUES (600, 60, 2, int4range(0, 2000), int4range(0, 2000), 6, {ROOT_LAYER}, 0, 1024, 20480),
                (610, 61, 2, int4range(100, 500), int4range(100, 500), 1, {ROOT_LAYER}, 1, 2048, 8192),
                (620, 62, 2, int4range(200, 300), int4range(200, 300), 1, {ROOT_LAYER}, 2, 3072, 4096),
                (-620, 62, 2, int4range(400, 450), int4range(400, 450), 1, {EPH_LAYER}, 2, 5120, 6144),
                (41, 4, 2, int4range(600, 700), int4range(600, 700), 1, {ROOT_LAYER}, 1, 9216, 10240),
                (31, 3, 2, int4range(800, 850), int4range(800, 850), 1, {ROOT_LAYER}, 1, 11264, 12288),
                (-41, 4, 2, int4range(900, 950), int4range(900, 950), 1, {EPH_LAYER}, 1, 13312, 14336);
         INSERT INTO symbol_refs
             (id, to_symbol, from_object, from_offset_range, layer, nesting_level, dfs_enter, roles, relation)
         OVERRIDING SYSTEM VALUE
         VALUES (1001, 4, 2, int4range(150, 160), {ROOT_LAYER}, 2, 2049, {call}, 0),
                (1002, 4, 2, int4range(170, 180), {ROOT_LAYER}, 2, 2050, {call}, 0),
                (1003, 3, 2, int4range(180, 190), {ROOT_LAYER}, 2, 2051, 0, 0),
                (1004, 6, 2, int4range(210, 220), {ROOT_LAYER}, 3, 3073, {call}, 0),
                (1005, 4, 2, int4range(230, 240), {ROOT_LAYER}, 3, 3074, 0, 2),
                (1006, 61, 2, int4range(550, 560), {ROOT_LAYER}, 1, 8193, 0, 0),
                (-1007, 10, 2, int4range(190, 195), {EPH_LAYER}, 2, 2052, {call}, 0),
                (-1008, 4, 2, int4range(410, 420), {EPH_LAYER}, 3, 5121, {call}, 0);"
    )
}

/// The fixture, and the two contexts the tests read it under: the root
/// layer alone, and the root with the ephemeral layer on top.
pub(crate) struct Fixture {
    pub index: Index,
    pub roots: EphContext,
    pub chained: EphContext,
}

impl Fixture {
    pub async fn load(url: &str) -> anyhow::Result<Self> {
        use diesel::connection::SimpleConnection;
        use diesel::Connection;
        let index = Index::connect_with_test_input(url, Index::TEST_INPUT_RELATION_ROWS).await?;
        diesel::pg::PgConnection::establish(url)?.batch_execute(&extra_rows())?;
        let roots = EphContext::rooted(index.load_root_layers().await?);
        let mut chained = roots.clone();
        chained.push_materialisation(&[(ROOT_LAYER, EPH_LAYER)]);
        Ok(Self {
            index,
            roots,
            chained,
        })
    }

    /// Both contexts, named.
    pub fn contexts(&self) -> [(&'static str, &EphContext); 2] {
        [("roots", &self.roots), ("chained", &self.chained)]
    }

    /// Run `query` and return its rows, in no particular order.
    pub async fn rows<Q, T>(&self, query: Q) -> Vec<T>
    where
        Q: diesel_async::methods::LoadQuery<'static, diesel_async::AsyncPgConnection, T> + 'static,
        T: Send + 'static,
    {
        let mut connection = self.index.pool.get().await.expect("a connection");
        query.load(&mut connection).await.expect("the variant runs")
    }

    /// The symbols of the instances `ids`, by the layer of each, whatever
    /// the layer: what a caller holding their rows binds
    /// ([`SymbolsOf`]).  Which of them a read keeps is the read's to decide.
    pub async fn held(&self, ids: &[i64]) -> SymbolsOf {
        use crate::schema_diesel::symbol_instances::dsl::*;
        use diesel::prelude::*;
        let rows: Vec<(i64, i64)> = self
            .rows(
                symbol_instances
                    .filter(id.eq_any(ids.to_vec()))
                    .select((layer, symbol)),
            )
            .await;
        SymbolsOf::from_pairs(
            rows.into_iter()
                .map(|(l, s)| (l, crate::symbols::SymbolId::new(s))),
        )
    }

    /// Every instance visible under `eph`.
    pub async fn instances(&self, eph: &EphContext) -> Vec<(i64, i64)> {
        use crate::schema_diesel::symbol_instances::dsl::*;
        use diesel::prelude::*;
        let visible = eph.visible_ids();
        self.rows(
            symbol_instances
                .filter(layer.eq_any(visible))
                .select((id, symbol))
                .order(id),
        )
        .await
    }
}

/// A raw outer query over the relations of a [`With`], of row type `ST`.
pub(super) struct Raw<ST> {
    sql: String,
    row: std::marker::PhantomData<ST>,
}

impl<ST> Raw<ST> {
    pub fn new(sql: impl Into<String>) -> Self {
        Self {
            sql: sql.into(),
            row: std::marker::PhantomData,
        }
    }
}

impl<ST> QueryId for Raw<ST> {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl<ST: 'static> Query for Raw<ST> {
    type SqlType = ST;
}

impl<ST> QueryFragment<Pg> for Raw<ST> {
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Pg>) -> diesel::QueryResult<()> {
        out.push_sql(&self.sql);
        Ok(())
    }
}

/// `WITH <relations> <sql>`, of row type `ST`.
pub(super) fn with<ST>(relations: Vec<Relation>, sql: &str) -> With<Raw<ST>> {
    With::new(relations, Raw::new(sql))
}

/// A relation of the instances of `set`, under `vis`, with the columns of a
/// compiled core's step: `(id, symbol, thing, object_id, dfs_enter, dfs_exit,
/// nesting_level, body)`.
pub(super) fn extents(name: &str, set: &InstanceSet, vis: &EphVisibility) -> Relation {
    Relation::new(
        name.to_string(),
        EphSqlFragment::<diesel::sql_types::BigInt>::builder()
            .sql("SELECT x.id AS id, x.symbol AS symbol, ")
            .thing("x")
            .sql(format!(
                " AS thing, x.object_id AS object_id, \
                        x.dfs_enter AS dfs_enter, x.dfs_exit AS dfs_exit, \
                        x.nesting_level AS nesting_level, {} AS {} \
                 FROM index.symbol_instances x WHERE ",
                super::super::fragments::has_body("x"),
                super::super::fragments::BODY
            ))
            .eph_visibility("x.layer", vis)
            .sql(" AND ")
            .in_set("x.id", set)
            .build(),
    )
}

/// Instance ids, as a test writes them.
pub(super) fn iids(raw: &[i64]) -> Vec<crate::symbols::SymbolInstanceId> {
    crate::symbols::SymbolInstanceId::all(raw.iter().copied())
}

/// Ids as a sorted set.
pub(super) fn set<I: IntoIterator<Item = i64>>(ids: I) -> BTreeSet<i64> {
    ids.into_iter().collect()
}

/// Start a Postgres for one test.
pub(crate) async fn database(
    docker: &testcontainers::clients::Cli,
) -> anyhow::Result<(
    testcontainers::Container<'_, testcontainers::GenericImage>,
    String,
)> {
    let (node, url) = crate::symbols_test::start_postgres(docker);
    crate::symbols_test::wait_for_postgres(&url).await?;
    Ok((node, url))
}
