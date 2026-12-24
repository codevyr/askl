//! What the reference evaluator reads of a fixture: every visible symbol,
//! instance and reference, loaded once into memory by plain uncapped SQL
//! written for the evaluator alone (no read of the engine is used).
//!
//! Visible means: in the root layer of a project (`projects.id > 0`), as the
//! engine's own root resolution (`Index::load_root_layers`) has it.  A shared
//! fixture database also holds the ephemeral layers other tests populate
//! (`search`, `loc`); their rows are left out, since a plain query sees only
//! the root layers.
//!
//! A query that makes layers (unit L1) is read over those rows PLUS the rows
//! of the layers its statements made, named by id
//! ([`FixtureData::with_layers`]): the symbols, instances and references of
//! those layers, each instance and reference with its place in its object's
//! depth-first order as the layer's populate gave it.  Which rows a layer
//! holds and where they sit is trusted (the materialisation); what they
//! relate to is the evaluator's own reduction.

use diesel::prelude::*;
use diesel::sql_types::{Array, BigInt, Bool, Integer, SmallInt, Text};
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
    #[diesel(sql_type = BigInt)]
    pub(crate) layer: i64,
    /// `instance_type`: a container's row (`InstanceType::Containment`, a
    /// place over a file it holds, or `InstanceType::Sentinel`, a
    /// directory's own row on its own object, as the C indexer writes it)
    /// is one row of its container's one thing.
    #[diesel(sql_type = Integer)]
    pub(crate) kind: i32,
    /// Whether the instance has a body: the index records a content range
    /// for it (`content_range IS NOT NULL`; an empty range is a body).  A
    /// declaration, a comment, a file nothing read and an ephemeral row
    /// have none (`DECISIONS.md` §4j).
    #[diesel(sql_type = Bool)]
    pub(crate) body: bool,
}

impl Inst {
    /// The thing this row is a place of: its symbol, and 0 for a container
    /// row (every row of a container is one thing: its places and its
    /// sentinel) or its own id otherwise.  Instance ids are never 0.
    pub(crate) fn thing(&self) -> (i64, i64) {
        if self.kind == index::symbols::InstanceType::Containment as i32
            || self.kind == index::symbols::InstanceType::Sentinel as i32
        {
            (self.symbol, 0)
        } else {
            (self.symbol, self.id)
        }
    }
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
    #[diesel(sql_type = BigInt)]
    pub(crate) layer: i64,
}

/// Everything visible in one fixture.
#[derive(Debug, Clone)]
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

    /// These rows and the rows of the ephemeral `layers` (unit L1), loaded
    /// from the fixture's database by their layer ids: the instances and
    /// references are appended after the persistent ones, so a persistent
    /// row keeps its position.  An error when an instance of those layers
    /// names a symbol in neither (the evaluator would not know its words).
    pub(crate) fn with_layers(&self, fixture: &str, layers: &[i64]) -> Result<Self, String> {
        let url = crate::test_util::get_shared_db_url(fixture);
        let conn = &mut PgConnection::establish(url).expect("connect to the fixture database");
        let symbols: Vec<Sym> = diesel::sql_query(
            "SELECT s.id, s.name, s.leaf_name, s.symbol_path::text AS path, s.symbol_type, \
                    p.project_name AS project, s.folded \
             FROM index.symbols s JOIN index.projects p ON p.id = s.project_id \
             WHERE s.layer = ANY($1) ORDER BY s.id",
        )
        .bind::<Array<BigInt>, _>(layers)
        .load(conn)
        .expect("load the layers' symbols");
        let instances: Vec<Inst> = diesel::sql_query(
            "SELECT si.id, si.symbol, si.object_id AS object, si.dfs_enter AS enter, \
                    si.dfs_exit AS exit, si.nesting_level AS level, si.layer, \
                    si.instance_type AS kind, si.content_range IS NOT NULL AS body \
             FROM index.symbol_instances si WHERE si.layer = ANY($1) ORDER BY si.id",
        )
        .bind::<Array<BigInt>, _>(layers)
        .load(conn)
        .expect("load the layers' instances");
        let refs: Vec<Ref> = diesel::sql_query(
            "SELECT sr.to_symbol, sr.from_object AS object, sr.dfs_enter AS enter, \
                    sr.nesting_level AS level, sr.roles, sr.relation, sr.layer \
             FROM index.symbol_refs sr WHERE sr.layer = ANY($1) ORDER BY sr.id",
        )
        .bind::<Array<BigInt>, _>(layers)
        .load(conn)
        .expect("load the layers' references");
        let mut out = self.clone();
        out.symbols.extend(symbols.into_iter().map(|s| (s.id, s)));
        if let Some(i) = instances
            .iter()
            .find(|i| !out.symbols.contains_key(&i.symbol))
        {
            return Err(format!(
                "ephemeral instance {} names symbol {}, in no layer the query sees",
                i.id, i.symbol
            ));
        }
        out.instances.extend(instances);
        for r in refs {
            out.refs_in_object.entry(r.object).or_default().push(r);
        }
        Ok(out)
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
                nesting_level AS level, layer, instance_type AS kind, \
                content_range IS NOT NULL AS body \
         FROM index.symbol_instances WHERE layer IN ({VISIBLE}) ORDER BY id"
    ))
    .load(conn)
    .expect("load the instances");
    let refs: Vec<Ref> = diesel::sql_query(format!(
        "SELECT to_symbol, from_object AS object, dfs_enter AS enter, nesting_level AS level, \
                roles, relation, layer \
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
