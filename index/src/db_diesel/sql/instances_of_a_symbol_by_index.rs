//! A SYMBOL'S INSTANCES ARE FOUND BY ONE INDEX.
//!
//! Since migration `2026-12-01-000002` the instances of a symbol are read
//! through `symbol_instances_symbol_type_layer_idx (symbol, instance_type,
//! layer)`, which replaced `symbol_instances_symbol_idx (symbol)` and
//! `symbol_instances_instance_type_idx (instance_type)`.  Every read that
//! asks for the instances of a symbol uses its first column as it used the
//! old index; what the two further columns add is that "does this symbol
//! have an instance of this kind" is decided inside the index.  That is the
//! question a body asks (a symbol acts at its definitions, or at its
//! declarations when it has none: `2-algebra.md` §6): with only `(symbol)`
//! indexed, each candidate fetched every instance of its symbol from the
//! table to look at its kind.  On the kernel index (2026-12-01) that test,
//! for the 2,325 instances of `fs.h`, took 71 ms; with the index, 3 ms.
//!
//! The test reads the plan of that question on the agreement fixture with
//! one header added: a symbol declared 4,000 times and never defined, so that
//! reading its instances by `symbol` alone has a cost the planner can see.
//! The scan of the symbol's instances must decide the kind in its index
//! condition, and not be left with it as a filter.

use diesel::sql_types::Text;
use diesel::{Connection, PgConnection, QueryableByName, RunQueryDsl};

use super::agreement::{database, Fixture, ROOT_LAYER};
use crate::db_diesel::{INSTANCE_TYPE_DECLARATION, INSTANCE_TYPE_DEFINITION};

#[derive(QueryableByName)]
struct PlanLine {
    #[diesel(sql_type = Text)]
    #[diesel(column_name = "QUERY PLAN")]
    line: String,
}

/// A header, `/d.h` (object 3): the file, and 4,000 declarations of
/// `declared_only` (symbol 70), which has no definition anywhere; then the
/// statistics.
fn declared_header() -> String {
    format!(
        "SET search_path TO index, public;
         INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash, layer)
         VALUES (3, 1, 'd.h', '/d.h', 'cc', 'hd', {ROOT_LAYER});
         INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope, layer)
         VALUES (70, 'declared_only', 1, 1, 1, {ROOT_LAYER});
         INSERT INTO symbol_instances
             (id, symbol, object_id, offset_range, instance_type, layer, nesting_level, dfs_enter, dfs_exit)
         SELECT 200000 + i, 70, 3, int4range(i * 10, i * 10 + 5), {INSTANCE_TYPE_DECLARATION},
                {ROOT_LAYER}, 1, i * 4096, i * 4096 + 1024
           FROM generate_series(1, 4000) i;
         ANALYZE index.objects, index.symbols, index.symbol_instances;"
    )
}

/// The plan of `select`, as text lines.
fn plan(url: &str, select: &str) -> Vec<String> {
    let mut conn = PgConnection::establish(url).expect("a connection");
    diesel::sql_query(format!("EXPLAIN {select}"))
        .load::<PlanLine>(&mut conn)
        .expect("explain")
        .into_iter()
        .map(|l| l.line)
        .collect()
}

/// The scan of `alias` in `plan`: its node line and every line under it
/// (its conditions, and the bitmap index scan of a bitmap heap scan).
fn scan_of<'p>(plan: &'p [String], alias: &str) -> Vec<&'p str> {
    let at = plan
        .iter()
        .position(|l| l.contains("Scan") && l.contains(&format!(" on symbol_instances {alias} ")))
        .unwrap_or_else(|| panic!("no scan of {alias}:\n{}", plan.join("\n")));
    let indent = |l: &str| l.len() - l.trim_start().len();
    let node = indent(&plan[at]);
    std::iter::once(plan[at].as_str())
        .chain(
            plan[at + 1..]
                .iter()
                .map(String::as_str)
                .take_while(|l| indent(l) > node),
        )
        .collect()
}

#[tokio::test(flavor = "current_thread")]
async fn whether_a_symbol_has_a_definition_is_decided_in_the_index() -> anyhow::Result<()> {
    let docker = testcontainers::clients::Cli::default();
    let (_node, url) = database(&docker).await?;
    let _fixture = Fixture::load(&url).await?;
    {
        use diesel::connection::SimpleConnection;
        PgConnection::establish(&url)?.batch_execute(&declared_header())?;
    }

    // Is one declaration of `declared_only` a body, i.e. does its symbol
    // have no definition?
    let body_test = plan(
        &url,
        &format!(
            "SELECT c.id FROM index.symbol_instances c \
             WHERE c.id = 204000 AND NOT EXISTS ( \
                 SELECT 1 FROM index.symbol_instances d \
                  WHERE d.symbol = c.symbol AND d.instance_type = {INSTANCE_TYPE_DEFINITION} \
                    AND d.layer = ANY('{{{ROOT_LAYER}}}'::bigint[]))"
        ),
    );
    let shown = body_test.join("\n");
    let scan = scan_of(&body_test, "d");
    let cond = scan
        .iter()
        .filter(|l| l.trim_start().starts_with("Index Cond:"))
        .last()
        .unwrap_or_else(|| panic!("the symbol's instances are not read by an index:\n{shown}"));
    assert!(
        cond.contains("symbol") && cond.contains("instance_type"),
        "the kind of the symbol's instances is not decided in the index:\n{shown}"
    );
    assert!(
        !scan
            .iter()
            .any(|l| l.trim_start().starts_with("Filter:") && l.contains("instance_type")),
        "the kind is still a filter on fetched rows:\n{shown}"
    );
    Ok(())
}
