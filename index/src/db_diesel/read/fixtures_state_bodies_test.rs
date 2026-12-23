//! Every fixture states its bodies: the table of `DECISIONS.md` §4j, as the
//! indexers write it, held over every fixture the suite loads
//! ([`Index::TEST_FIXTURES`]), so that a fixture added later cannot forget
//! them.
//!
//! | instance type                                   | `content_range` |
//! |-------------------------------------------------|-----------------|
//! | definition, expansion, containment, a file's own row (source, header, build, file) | present |
//! | declaration, documentation                      | none            |
//! | sentinel (a directory's own row)                | empty           |
//!
//! and every content range lies within its extent.  Every fixture project
//! states its bodies (`projects.states_bodies`), except the ones a fixture
//! describes as an index that states nothing ([`STATES_NOTHING`]).  A file
//! git lists and no compilation opened has no content range on its own row
//! (§4j, working choice 10): such a row is named in [`UNREAD_FILES`].

use super::Index;
use crate::symbols::InstanceType;
use crate::symbols_test::{start_postgres, wait_for_postgres};
use diesel::pg::PgConnection;
use diesel::sql_types::{BigInt, Integer, Text};
use diesel::{Connection, QueryableByName, RunQueryDsl};

/// (fixture, project): a project its fixture describes as an index that
/// states nothing -- no roles, no relations, not its bodies.  Its rows carry
/// the bodies all the same.
const STATES_NOTHING: &[(&str, &str)] = &[(Index::TEST_INPUT_ROLE_WORDS, "silent")];

/// (fixture, instance id): a row of a project that states nothing, as an
/// indexer before the body rule wrote it: no content range where the table
/// would give one.
/// - `silent`'s `old_type` (1060), a struct's definition, and its field
///   `old_type.old_f` (1070): the case of an index that never said what has
///   a body (unit BN, `not_asked_test.rs`).
const OLD_INDEX_ROWS: &[(&str, i64)] = &[
    (Index::TEST_INPUT_ROLE_WORDS, 1060),
    (Index::TEST_INPUT_ROLE_WORDS, 1070),
];

/// (fixture, instance id): a file's own row that stands for a file git
/// lists and nothing read, so it has no content range.
/// - `/body/unbuilt.c`: the body rule's case of a file that selects no
///   parent (`reference_answer/body_rule.rs`).
const UNREAD_FILES: &[(&str, i64)] = &[(Index::TEST_INPUT_ADVERSARIAL_CASES, 10083)];

#[derive(QueryableByName, Debug)]
struct Wrong {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = Integer)]
    instance_type: i32,
    #[diesel(sql_type = Text)]
    extent: String,
    #[diesel(sql_type = Text)]
    content: String,
}

#[derive(QueryableByName, Debug)]
struct Name {
    #[diesel(sql_type = Text)]
    name: String,
}

/// The instances of the fixture's projects whose content range breaks the
/// table.  An instance type the table does not name breaks it too.
fn wrong_instances(conn: &mut PgConnection) -> Vec<Wrong> {
    diesel::sql_query(
        "SELECT si.id, si.instance_type, si.offset_range::text AS extent, \
                COALESCE(si.content_range::text, 'none') AS content \
         FROM index.symbol_instances si \
         JOIN index.symbols s ON s.id = si.symbol \
         WHERE s.project_id > 0 AND ( \
             NOT CASE \
                 WHEN si.instance_type = ANY($1) THEN si.content_range IS NOT NULL \
                 WHEN si.instance_type = ANY($2) THEN si.content_range IS NULL \
                 WHEN si.instance_type = $3 THEN COALESCE(isempty(si.content_range), FALSE) \
                 ELSE FALSE END \
             OR NOT COALESCE(si.content_range <@ si.offset_range, TRUE)) \
         ORDER BY si.id",
    )
    .bind::<diesel::sql_types::Array<Integer>, _>(
        [
            InstanceType::Definition,
            InstanceType::Expansion,
            InstanceType::Containment,
            InstanceType::Source,
            InstanceType::Header,
            InstanceType::Build,
            InstanceType::File,
        ]
        .map(|t| t as i32)
        .to_vec(),
    )
    .bind::<diesel::sql_types::Array<Integer>, _>(
        [InstanceType::Declaration, InstanceType::Documentation]
            .map(|t| t as i32)
            .to_vec(),
    )
    .bind::<Integer, _>(InstanceType::Sentinel as i32)
    .load(conn)
    .expect("the instances read")
}

/// The names of the fixture's projects that do not state their bodies.
fn silent_projects(conn: &mut PgConnection) -> Vec<String> {
    diesel::sql_query(
        "SELECT project_name AS name FROM index.projects \
         WHERE id > 0 AND NOT states_bodies ORDER BY project_name",
    )
    .load::<Name>(conn)
    .expect("the projects read")
    .into_iter()
    .map(|p| p.name)
    .collect()
}

/// How many definitions of the fixture have an empty body.
fn empty_bodies(conn: &mut PgConnection) -> i64 {
    #[derive(QueryableByName)]
    struct Count {
        #[diesel(sql_type = BigInt)]
        n: i64,
    }
    diesel::sql_query(
        "SELECT count(*) AS n FROM index.symbol_instances \
         WHERE instance_type = $1 AND isempty(content_range)",
    )
    .bind::<Integer, _>(InstanceType::Definition as i32)
    .get_result::<Count>(conn)
    .expect("the count read")
    .n
}

#[tokio::test(flavor = "current_thread")]
async fn every_fixture_states_its_bodies() -> anyhow::Result<()> {
    let docker = testcontainers::clients::Cli::default();
    let (_node, url) = start_postgres(&docker);
    wait_for_postgres(&url).await?;

    let mut broken = Vec::new();
    let mut empty = 0;
    let mut unread_seen = Vec::new();
    let mut old_seen = Vec::new();
    // One database per fixture: a fixture's rows block reverting the
    // migrations, which is how a load starts.
    let server = url.rsplit_once('/').expect("a database url").0.to_string();
    for (n, (fixture, _)) in Index::TEST_FIXTURES.iter().enumerate() {
        diesel::sql_query(format!("CREATE DATABASE fixture_{n}"))
            .execute(&mut PgConnection::establish(&url)?)?;
        let url = format!("{server}/fixture_{n}");
        let _index = Index::connect_with_test_input(&url, fixture).await?;
        let conn = &mut PgConnection::establish(&url)?;
        for w in wrong_instances(conn) {
            let unread_file = w.content == "none"
                && UNREAD_FILES.contains(&(*fixture, w.id))
                && InstanceType::Source as i32 == w.instance_type;
            if unread_file {
                unread_seen.push((*fixture, w.id));
                continue;
            }
            if w.content == "none" && OLD_INDEX_ROWS.contains(&(*fixture, w.id)) {
                old_seen.push((*fixture, w.id));
                continue;
            }
            broken.push(format!(
                "{fixture}: instance {} (type {}) extent {} content {}",
                w.id, w.instance_type, w.extent, w.content
            ));
        }
        let expected: Vec<String> = STATES_NOTHING
            .iter()
            .filter(|(f, _)| f == fixture)
            .map(|(_, p)| p.to_string())
            .collect();
        let silent = silent_projects(conn);
        if silent != expected {
            broken.push(format!(
                "{fixture}: projects that do not state their bodies {silent:?}, expected {expected:?}"
            ));
        }
        empty += empty_bodies(conn);
    }
    assert!(
        broken.is_empty(),
        "fixtures that break the table of bodies:\n{}",
        broken.join("\n")
    );
    assert_eq!(
        unread_seen, UNREAD_FILES,
        "every file named as not read is a file's own row without a content range"
    );
    assert_eq!(
        old_seen, OLD_INDEX_ROWS,
        "every row named as an old index's is one without a content range"
    );
    assert!(
        empty > 0,
        "no fixture has a definition whose body is an empty range"
    );
    Ok(())
}
