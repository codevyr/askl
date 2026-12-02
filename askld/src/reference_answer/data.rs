//! What the reference evaluator reads of a fixture: every visible symbol,
//! instance and reference, loaded once into memory by plain uncapped SQL
//! written for the evaluator alone (no read of the engine is used).
//!
//! Visible means: in the root layer of a project (`projects.id > 0`), as the
//! engine's own root resolution (`Index::load_root_layers`) has it.  A shared
//! fixture database also holds the ephemeral layers other tests populate
//! (`search`, `loc`); their rows are left out, since a plain query sees only
//! the root layers.

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Integer, SmallInt, Text};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

/// One symbol row, with the columns a statement's tests read.
#[derive(Debug, Clone, QueryableByName)]
pub(crate) struct Sym {
    #[diesel(sql_type = BigInt)]
    pub(crate) id: i64,
    #[diesel(sql_type = Text)]
    pub(crate) name: String,
    #[diesel(sql_type = Text)]
    pub(crate) leaf_name: String,
    /// `symbol_path` as text: its labels joined by `.`.
    #[diesel(sql_type = Text)]
    pub(crate) path: String,
    #[diesel(sql_type = Integer)]
    pub(crate) symbol_type: i32,
    #[diesel(sql_type = Text)]
    pub(crate) project: String,
    #[diesel(sql_type = Bool)]
    pub(crate) folded: bool,
}

/// One instance row: where it sits in its object's depth-first order.
#[derive(Debug, Clone, QueryableByName)]
pub(crate) struct Inst {
    #[diesel(sql_type = BigInt)]
    pub(crate) id: i64,
    #[diesel(sql_type = BigInt)]
    pub(crate) symbol: i64,
    #[diesel(sql_type = Integer)]
    pub(crate) object: i32,
    #[diesel(sql_type = BigInt)]
    pub(crate) enter: i64,
    #[diesel(sql_type = BigInt)]
    pub(crate) exit: i64,
    #[diesel(sql_type = Integer)]
    pub(crate) level: i32,
}

/// One row of the reference table: a point in its object's depth-first
/// order, what it names, and what it states.
#[derive(Debug, Clone, QueryableByName)]
pub(crate) struct Ref {
    #[diesel(sql_type = BigInt)]
    pub(crate) to_symbol: i64,
    #[diesel(sql_type = Integer)]
    pub(crate) object: i32,
    #[diesel(sql_type = BigInt)]
    pub(crate) enter: i64,
    #[diesel(sql_type = Integer)]
    pub(crate) level: i32,
    #[diesel(sql_type = SmallInt)]
    pub(crate) roles: i16,
    #[diesel(sql_type = SmallInt)]
    pub(crate) relation: i16,
}

/// Everything visible in one fixture.
#[derive(Debug)]
pub(crate) struct FixtureData {
    pub(crate) symbols: HashMap<i64, Sym>,
    /// In id order.
    pub(crate) instances: Vec<Inst>,
    pub(crate) refs_in_object: HashMap<i32, Vec<Ref>>,
}

impl FixtureData {
    pub(crate) fn symbol_of(&self, instance: &Inst) -> &Sym {
        &self.symbols[&instance.symbol]
    }
}

const VISIBLE: &str = "SELECT root_layer_id FROM index.projects WHERE id > 0";

fn load_from(url: &str) -> FixtureData {
    let conn = &mut PgConnection::establish(url).expect("connect to the fixture database");
    let symbols: Vec<Sym> = diesel::sql_query(format!(
        "SELECT s.id, s.name, s.leaf_name, s.symbol_path::text AS path, s.symbol_type, \
                p.project_name AS project, s.folded \
         FROM index.symbols s JOIN index.projects p ON p.id = s.project_id \
         WHERE s.layer IN ({VISIBLE}) ORDER BY s.id"
    ))
    .load(conn)
    .expect("load the symbols");
    let instances: Vec<Inst> = diesel::sql_query(format!(
        "SELECT id, symbol, object_id AS object, dfs_enter AS enter, dfs_exit AS exit, \
                nesting_level AS level \
         FROM index.symbol_instances WHERE layer IN ({VISIBLE}) ORDER BY id"
    ))
    .load(conn)
    .expect("load the instances");
    let refs: Vec<Ref> = diesel::sql_query(format!(
        "SELECT to_symbol, from_object AS object, dfs_enter AS enter, nesting_level AS level, \
                roles, relation \
         FROM index.symbol_refs WHERE layer IN ({VISIBLE}) ORDER BY id"
    ))
    .load(conn)
    .expect("load the references");

    let mut refs_in_object: HashMap<i32, Vec<Ref>> = HashMap::new();
    for r in refs {
        refs_in_object.entry(r.object).or_default().push(r);
    }
    FixtureData {
        symbols: symbols.into_iter().map(|s| (s.id, s)).collect(),
        instances,
        refs_in_object,
    }
}

/// The fixture's visible rows, loaded on first use and kept for the run.
pub(crate) fn fixture_data(fixture: &str) -> Arc<FixtureData> {
    static LOADED: LazyLock<Mutex<HashMap<String, Arc<FixtureData>>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    if let Some(data) = LOADED.lock().unwrap().get(fixture) {
        return data.clone();
    }
    let url = crate::test_util::get_shared_db_url(fixture);
    let data = Arc::new(load_from(url));
    LOADED
        .lock()
        .unwrap()
        .entry(fixture.to_string())
        .or_insert(data)
        .clone()
}
