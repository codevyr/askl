//! THE DECLARATIONS AROUND A PLACE ARE FOUND BY AN INDEX.
//!
//! A reference (or an instance) is a point in its object's depth-first
//! numbering, and the declarations around it are the intervals of that
//! object that hold the point: `d.dfs_enter < p AND p < d.dfs_exit`
//! ([`contains`], [`enclosing_join`]).  Read from the point, both bounds of
//! the interval have to be decided inside the index.  With only
//! `(object_id, dfs_enter)` indexed, the scan entered at the object, kept
//! every declaration that starts before the point, and fetched each one's
//! row to learn where it ends: on the kernel index (2026-12-01) the parents
//! read of `macro { "task_struct" }` read 4.4 million rows from the table to
//! keep 15 600, 276 of its 297 ms, and the join cost about 2.8 s of the
//! 14.6 s of the 72 measured queries.  Since migration `2026-12-01-000001`
//! the index is `symbol_instances_object_dfs_span_idx (object_id, dfs_enter,
//! dfs_exit)`, `dfs_exit` a key column, so the upper bound is an index condition and a declaration that ended
//! before the point costs one index tuple, not a row.
//!
//! The test reads the plans of the two reads written by the fragments
//! themselves, around a reference ([`enclosing_join`]) and around an
//! instance ([`contains`]), on the agreement fixture with one long header
//! added: 4,000 declarations one after the other and a reference after the
//! last, so that the planner has a reason to read the declarations by the
//! index from the point.  The scan of the declarations must decide `dfs_exit`
//! in its index condition, and not be left with it as a filter.

use diesel::sql_types::Text;
use diesel::{Connection, PgConnection, QueryableByName, RunQueryDsl};

use super::agreement::{database, Fixture};
use super::fragments::{contains, enclosing_join, RefRow};

#[derive(QueryableByName)]
struct PlanLine {
    #[diesel(sql_type = Text)]
    #[diesel(column_name = "QUERY PLAN")]
    line: String,
}

/// A long header, `/c.h` (object 3): the file, 4,000 declarations of
/// `plain` one after the other at level 1, and a reference to `plain`
/// (id 3001) inside the last of them; then the statistics.
const LONG_HEADER: &str = "SET search_path TO index, public;
     INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash, layer)
     VALUES (3, 1, 'c.h', '/c.h', 'cc', 'hc', 1000001);
     INSERT INTO symbol_instances
         (id, symbol, object_id, offset_range, content_range, instance_type, layer, nesting_level, dfs_enter, dfs_exit)
     SELECT 100000 + i, 4, 3, int4range(i * 10, i * 10 + 5), int4range(i * 10, i * 10 + 5), 1, 1000001, 1, i * 4096, i * 4096 + 1024
       FROM generate_series(1, 4000) i;
     INSERT INTO symbol_refs
         (id, to_symbol, from_object, from_offset_range, layer, nesting_level, dfs_enter, roles, relation)
     OVERRIDING SYSTEM VALUE
     VALUES (3001, 4, 3, int4range(40001, 40002), 1000001, 2, 4000 * 4096 + 1, 0, 0);
     ANALYZE index.objects, index.symbol_instances, index.symbol_refs;";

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

fn decides_the_end_in_the_index(plan: &[String], alias: &str) {
    let scan = scan_of(plan, alias);
    let shown = plan.join("\n");
    let cond = scan
        .iter()
        .filter(|l| l.trim_start().starts_with("Index Cond:"))
        .last()
        .unwrap_or_else(|| panic!("{alias} is not read by an index:\n{shown}"));
    assert!(
        cond.contains("dfs_exit"),
        "the end of the declarations around the point is not decided in the index:\n{shown}"
    );
    assert!(
        !scan
            .iter()
            .any(|l| l.trim_start().starts_with("Filter:") && l.contains("dfs_exit")),
        "the end is still a filter on fetched rows:\n{shown}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn the_declarations_around_a_place_are_found_by_an_index() -> anyhow::Result<()> {
    let docker = testcontainers::clients::Cli::default();
    let (_node, url) = database(&docker).await?;
    let _fixture = Fixture::load(&url).await?;
    {
        use diesel::connection::SimpleConnection;
        PgConnection::establish(&url)?.batch_execute(LONG_HEADER)?;
    }

    // Around a reference: the parents and the probe's role.
    let around_a_reference = plan(
        &url,
        &format!(
            "SELECT pd.id FROM index.symbol_refs sr {} WHERE sr.id = 3001",
            enclosing_join(RefRow::stored("sr"), "index.symbol_instances", "pd")
        ),
    );
    decides_the_end_in_the_index(&around_a_reference, "pd");

    // Around an instance: the containers.
    let around_an_instance = plan(
        &url,
        &format!(
            "SELECT c.id FROM index.symbol_instances i \
             JOIN index.symbol_instances c ON c.object_id = i.object_id AND {} \
             WHERE i.id = 104000",
            contains("c", "i")
        ),
    );
    decides_the_end_in_the_index(&around_an_instance, "c");
    Ok(())
}
