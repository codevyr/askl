//! A READ NAMES THE SYMBOLS IT LOOKS FOR.
//!
//! The parents family reads the references whose target is one of the
//! symbols of the statement's instances ([`build_parents_query`]).  Written
//! as a subquery (`to_symbol IN (SELECT si2.symbol … WHERE si2.id =
//! ANY($ids))`), the symbols are a value the planner cannot see: it cannot
//! look them up in the column's most-common-values list and guesses rows /
//! n_distinct.  On the kernel index (2026-12-01) that is about 400
//! references for `kfree`, which has 36,755, and the read of the references
//! to `kfree` from the 829 declarations of `bt-bmc.c` started from `kfree`:
//! 140 ms for no row.  With the symbols bound as values (`to_symbol =
//! ANY($symbols)`) the planner sees the hot target and starts from the
//! declarations: 2 ms.  The caller holds its instances' rows, so it binds
//! their symbols without another read.
//!
//! The test reads the plan of that read on the agreement fixture with a
//! skewed table of references added: one symbol referred to 20,000 times,
//! 20,000 others once each (so the average a hidden value is guessed at is
//! about two references), and a scope of 50 declarations that refer to
//! none of them; then the statistics.  The read must start from the
//! declarations, not from the hot target.

use diesel::sql_types::Text;
use diesel::{PgConnection, RunQueryDsl};

use super::agreement::{database, Fixture, ROOT_LAYER};
use super::mixins::{EphVisibility, PARENT_DECLS_ALIAS};
use super::references_to::build_parents_query;
use crate::edge::RefTest;
use crate::symbols::SymbolInstanceId;

/// The hot symbol, and its one instance.
const HOT: i64 = 80;
const HOT_INSTANCE: i64 = 300_000;
/// The first of the 50 declarations of the scope.
const SCOPE: i64 = 310_000;

/// `/hot.c` (object 4) with an instance of `hot` (80) and 50 declarations
/// of `plain` (4) that refer to nothing; 2,000 files (objects 10,000 ..),
/// each with ten references to `hot` and ten to symbols of their own
/// (90,000 ..), each of those referred to once; then the statistics.
fn skewed_references() -> String {
    format!(
        "SET search_path TO index, public;
         INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash, layer)
         VALUES (4, 1, 'hot.c', '/hot.c', 'cc', 'hh', {ROOT_LAYER});
         INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash, layer)
         SELECT 10000 + f, 1, 'f' || f || '.c', '/f' || f || '.c', 'cc', 'h' || f, {ROOT_LAYER}
           FROM generate_series(0, 1999) f;
         INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope, layer)
         VALUES ({HOT}, 'hot', 1, 1, 1, {ROOT_LAYER});
         INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope, layer)
         SELECT 90000 + s, 'cold' || s, 1, 1, 1, {ROOT_LAYER} FROM generate_series(0, 19999) s;
         INSERT INTO symbol_instances
             (id, symbol, object_id, offset_range, content_range, instance_type, layer, nesting_level, dfs_enter, dfs_exit)
         VALUES ({HOT_INSTANCE}, {HOT}, 4, int4range(0, 5), int4range(0, 5), 1, {ROOT_LAYER}, 1, 1, 2);
         INSERT INTO symbol_instances
             (id, symbol, object_id, offset_range, content_range, instance_type, layer, nesting_level, dfs_enter, dfs_exit)
         SELECT {SCOPE} + i, 4, 4, int4range(10 + i * 10, 15 + i * 10),
                int4range(10 + i * 10, 15 + i * 10), 1, {ROOT_LAYER}, 1,
                100 + i * 10, 105 + i * 10
           FROM generate_series(0, 49) i;
         INSERT INTO symbol_instances
             (id, symbol, object_id, offset_range, content_range, instance_type, layer, nesting_level, dfs_enter, dfs_exit)
         SELECT 320000 + f, 4, 10000 + f, int4range(0, 1000), int4range(0, 1000), 1, {ROOT_LAYER}, 1, 1, 100000
           FROM generate_series(0, 1999) f;
         INSERT INTO symbol_refs
             (id, to_symbol, from_object, from_offset_range, layer, nesting_level, dfs_enter, roles, relation)
         OVERRIDING SYSTEM VALUE
         SELECT 400000 + r,
                CASE WHEN r % 2 = 0 THEN {HOT} ELSE 90000 + r / 2 END,
                10000 + r / 20, int4range(r % 20 * 10, r % 20 * 10 + 5), {ROOT_LAYER}, 2,
                10 + r % 20, 0, 0
           FROM generate_series(0, 39999) r;
         ANALYZE index.objects, index.symbols, index.symbol_instances, index.symbol_refs;"
    )
}

#[derive(diesel::QueryableByName)]
struct PlanLine {
    #[diesel(sql_type = Text)]
    #[diesel(column_name = "QUERY PLAN")]
    line: String,
}

/// `EXPLAIN` of a Diesel query, its binds sent as binds.
struct Explain<Q>(Q);

impl<Q> diesel::query_builder::QueryId for Explain<Q> {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl<Q: diesel::query_builder::QueryFragment<diesel::pg::Pg>>
    diesel::query_builder::QueryFragment<diesel::pg::Pg> for Explain<Q>
{
    fn walk_ast<'b>(
        &'b self,
        mut out: diesel::query_builder::AstPass<'_, 'b, diesel::pg::Pg>,
    ) -> diesel::QueryResult<()> {
        out.push_sql("EXPLAIN ");
        self.0.walk_ast(out.reborrow())
    }
}

impl<Q> diesel::query_builder::Query for Explain<Q> {
    type SqlType = diesel::sql_types::Untyped;
}

impl<Q> RunQueryDsl<PgConnection> for Explain<Q> {}

#[tokio::test(flavor = "current_thread")]
async fn the_parents_read_starts_from_the_declarations_when_the_target_is_hot() -> anyhow::Result<()>
{
    use crate::schema_diesel::symbol_instances;
    use diesel::prelude::*;
    let docker = testcontainers::clients::Cli::default();
    let (_node, url) = database(&docker).await?;
    let fixture = Fixture::load(&url).await?;
    let mut conn = PgConnection::establish(&url)?;
    {
        use diesel::connection::SimpleConnection;
        conn.batch_execute(&skewed_references())?;
    }

    // The statement's own rows, as the parents family is handed them: one
    // instance of the hot symbol, in the root layer.
    let held = fixture.held(&[HOT_INSTANCE]).await;
    let scope: Vec<SymbolInstanceId> = SymbolInstanceId::all(SCOPE..SCOPE + 50);
    let vis = EphVisibility::root_only(&fixture.roots);
    let read = build_parents_query((&held).into(), RefTest::EVERY, &vis)
        .filter(
            PARENT_DECLS_ALIAS
                .field(symbol_instances::dsl::id)
                .eq_any(scope),
        )
        .limit(1001);
    let plan: Vec<String> = Explain(read)
        .load::<PlanLine>(&mut conn)?
        .into_iter()
        .map(|l| l.line)
        .collect();
    let shown = plan.join("\n");
    // The side a join reads first is the one above in the plan's text: the
    // declarations must be read before the references, which are then
    // looked up per declaration.
    let at = |what: &str| {
        plan.iter()
            .position(|l| l.contains(" Scan ") && l.contains(what))
            .unwrap_or_else(|| panic!("no scan of {what}:\n{shown}"))
    };
    assert!(
        at("on symbol_instances parent_decls") < at("on symbol_refs"),
        "the read does not start from the declarations:\n{shown}"
    );
    Ok(())
}
